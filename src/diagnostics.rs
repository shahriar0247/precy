use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

static LOCK: Mutex<()> = Mutex::new(());
const MAX_LOG: u64 = 2 * 1024 * 1024;

fn path() -> PathBuf {
    super::config_path().with_file_name("diagnostics.jsonl")
}

static RING: Mutex<std::collections::VecDeque<Value>> = Mutex::new(std::collections::VecDeque::new());
const RING_SIZE: usize = 2000;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn remember(level: &str, name: &str, details: &Value) {
    if let Ok(mut ring) = RING.lock() {
        if ring.len() >= RING_SIZE {
            ring.pop_front();
        }
        ring.push_back(json!({"time_ms": now_ms(), "level": level, "event": name, "details": details}));
    }
}

/// High-frequency, memory-only event for the in-app log viewer.
pub fn trace(name: &str, details: Value) {
    remember("trace", name, &details);
}

/// In-memory events since `after_ms`, newest last.
pub fn logs(after_ms: u64, limit: usize) -> Vec<Value> {
    let ring = RING.lock().unwrap();
    let rows: Vec<Value> = ring
        .iter()
        .filter(|row| row["time_ms"].as_u64().unwrap_or(0) > after_ms)
        .cloned()
        .collect();
    let skip = rows.len().saturating_sub(limit);
    rows.into_iter().skip(skip).collect()
}

pub fn clear_logs() {
    RING.lock().unwrap().clear();
}

pub fn event(name: &str, details: Value) {
    let level = if name.contains("fail") || name == "panic" || name.contains("timed_out") {
        "error"
    } else {
        "info"
    };
    remember(level, name, &details);
    let Ok(_guard) = LOCK.try_lock() else { return };
    let path = path();
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        if fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    if fs::metadata(&path).is_ok_and(|meta| meta.len() >= MAX_LOG) {
        let _ = fs::rename(&path, path.with_extension("previous.jsonl"));
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut file) = options.open(path) {
        let row = json!({
            "time_ms": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
            "pid": std::process::id(),
            "event": name, "details": details,
        });
        let _ = writeln!(file, "{row}");
    }
}

pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(move |info| {
        // Panic payloads can contain configuration or application data.
        let location = info
            .location()
            .map(|loc| format!("{}:{}", loc.file(), loc.line()));
        let trace = std::backtrace::Backtrace::force_capture().to_string();
        event(
            "panic",
            json!({"location": location, "backtrace": trace.chars().take(8192).collect::<String>()}),
        );
        eprintln!("Precy encountered an internal error. See diagnostics for the crash location and stack.");
    }));
}

fn recent() -> Vec<Value> {
    let mut rows = std::collections::VecDeque::with_capacity(100);
    for path in [path().with_extension("previous.jsonl"), path()] {
        let Ok(file) = fs::File::open(path) else {
            continue;
        };
        for line in io::BufReader::new(file).lines().map_while(Result::ok) {
            if let Ok(row) = serde_json::from_str(&line) {
                if rows.len() == 100 {
                    rows.pop_front();
                }
                rows.push_back(row);
            }
        }
    }
    rows.into()
}

/// Local MCP server. stdout carries only protocol messages.
pub fn serve() -> io::Result<()> {
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(request) = serde_json::from_str::<Value>(&line?) else {
            writeln!(
                output,
                "{}",
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
            )?;
            output.flush()?;
            continue;
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        let result = match request["method"].as_str() {
            Some("initialize") => Ok(json!({
                "protocolVersion": request["params"]["protocolVersion"].as_str()
                    .filter(|version| ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"].contains(version))
                    .unwrap_or("2025-11-25"),
                "capabilities": {"tools":{}},
                "serverInfo": {"name":"precy","version":env!("CARGO_PKG_VERSION")}
            })),
            Some("ping") => Ok(json!({})),
            Some("tools/list") => Ok(json!({"tools":[
                {
                    "name":"app_control",
                    "description":"Control the running GUI. Permission prompts run in its desktop session. Stop before changing roles. Layout changes persist and restart an active host.",
                    "inputSchema":{
                        "type":"object",
                        "properties":{
                            "command":{"type":"string","enum":[
                                "status","start","stop","set_role","permissions",
                                "request_permissions","layout","set_layout","settings",
                                "files","send_file","cancel_file","open_received_folder",
                                "clipboard_settings","clipboard_files","clipboard_send",
                                "video_share","video_stop_share","video_view","video_stop_view","video_record","video_stop_record",
                                "virtual_display_create","virtual_display_remove",
                                "viewer_control_start","viewer_control_stop",
                                "screen_permissions","request_screen_permission"
                            ]},
                            "role":{"type":"string","enum":["host","client","choose"]},
                            "path":{"type":"string"},
                            "host":{"type":"string"},
                            "id":{"type":"string"},
                            "fps":{"type":"integer","minimum":1,"maximum":144},
                            "bitrate":{"type":"integer","minimum":1000000,"maximum":500000000},
                            "display":{"type":"integer","minimum":0},
                            "max_width":{"type":"integer","minimum":0,"maximum":8192},
                            "max_height":{"type":"integer","minimum":0,"maximum":8192},
                            "width":{"type":"integer","minimum":320,"maximum":8192},
                            "height":{"type":"integer","minimum":200,"maximum":8192},
                            "region":{"type":"object","properties":{"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}},"required":["x","y","width","height"]},
                            "shortcuts":{"type":"string","enum":["automatic","native","alt_command","alt_control"]},
                            "shortcut_rules":{"type":"array","maxItems":64,"items":{
                                "type":"object","properties":{"from":{"oneOf":[{"type":"string"},{"type":"object","properties":{"Unknown":{"type":"integer","minimum":0,"maximum":4294967295u64}},"required":["Unknown"],"additionalProperties":false}]},"to":{"oneOf":[{"type":"string"},{"type":"object","properties":{"Unknown":{"type":"integer","minimum":0,"maximum":4294967295u64}},"required":["Unknown"],"additionalProperties":false}]}},
                                "required":["from","to"]
                            }},
                            "screens":{"type":"array","maxItems":16,"items":{
                                "type":"object",
                                "properties":{
                                    "name":{"type":"string"},
                                    "port":{"type":"integer","minimum":1,"maximum":65535},
                                    "x":{"type":"number"},"y":{"type":"number"},
                                    "w":{"type":"number"},"h":{"type":"number"}
                                },
                                "required":["name","port","x","y","w","h"]
                            }}
                        },
                        "required":["command"]
                    }
                },
                {"name":"recent_events","description":"Read the latest 100 local Precy diagnostic events","inputSchema":{"type":"object","properties":{}}},
                {"name":"input_permissions","description":"Check current input permission state without prompting","inputSchema":{"type":"object","properties":{}}},
                {"name":"saved_layout","description":"Read the saved monitor layout and shortcut profile","inputSchema":{"type":"object","properties":{}}},
                {"name":"check_portals","description":"Linux only: check ScreenCast capabilities through three independently owned runtime/connection lifecycles, without permission prompts or input injection","inputSchema":{"type":"object","properties":{}}},
                {"name":"check_loopback","description":"Test the local encrypted UDP receiver, duplicate suppression, timeout release and reconnect without touching desktop input","inputSchema":{"type":"object","properties":{}}}
                ,{"name":"benchmark_link","description":"Measure 100 authenticated UDP ready-response round trips to an idle Precy client. Does not inject input. Stop the host first. May take up to 11 seconds.","inputSchema":{"type":"object","properties":{"host":{"type":"string"},"port":{"type":"integer","minimum":1,"maximum":65535}},"required":["host"]}}
            ]})),
            Some("tools/call") => {
                let payload = match request["params"]["name"].as_str() {
                    Some("app_control") => {
                        let args = request["params"]["arguments"].clone();
                        Some(match args["command"].as_str() {
                            Some(command) => super::control::call(command, args.clone())
                                .unwrap_or_else(|error| json!({"error":error})),
                            None => json!({"error":"command is required"}),
                        })
                    }
                    Some("recent_events") => Some(json!(recent())),
                    Some("check_portals") => Some(
                        super::capture::check_portal_lifecycle()
                            .unwrap_or_else(|error| json!({"passed":false,"error":error})),
                    ),
                    Some("benchmark_link") => {
                        let arguments = &request["params"]["arguments"];
                        Some(match (super::Config::read(), arguments["host"].as_str()) {
                            (Ok(config), Some(host)) => {
                                let port = arguments["port"]
                                    .as_u64()
                                    .and_then(|port| u16::try_from(port).ok())
                                    .filter(|port| *port != 0)
                                    .unwrap_or(config.port);
                                super::engine::benchmark(host, port, &config.key)
                                    .unwrap_or_else(|error| json!({"error":error}))
                            }
                            _ => {
                                json!({"error":"A valid host and local pairing configuration are required"})
                            }
                        })
                    }
                    Some("saved_layout") => Some(match super::Config::read() {
                        Ok(config) => {
                            json!({"screens": config.screens, "shortcuts": config.shortcuts})
                        }
                        Err(_) => json!({"error": "Could not read the saved settings"}),
                    }),
                    Some("check_loopback") => Some(match super::engine::check_loopback() {
                        Ok(()) => json!({"passed": true}),
                        Err(error) => json!({"passed": false, "error": error}),
                    }),
                    Some("input_permissions") => Some(json!({
                        "platform": std::env::consts::OS,
                        "permission_check_process": "mcp",
                        "status": super::platform::permissions(false)
                    })),
                    _ => None,
                };
                payload
                    .map(|value| json!({"isError": value.get("error").is_some_and(|error| !error.is_null()), "content":[{"type":"text","text":value.to_string()}]}))
                    .ok_or(json!({"code":-32602,"message":"Unknown tool"}))
            }
            _ => Err(json!({"code":-32601,"message":"Method not found"})),
        };
        let response = match result {
            Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
            Err(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}
