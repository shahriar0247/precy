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

pub fn event(name: &str, details: Value) {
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
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Panic payloads can contain configuration or application data.
        let location = info
            .location()
            .map(|loc| format!("{}:{}", loc.file(), loc.line()));
        event("panic", json!({"location": location}));
        previous(info);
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

/// Local, read-only MCP server. stdout carries only protocol messages.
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
                "protocolVersion": match request["params"]["protocolVersion"].as_str() {
                    Some(version @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25")) => version,
                    _ => "2025-11-25",
                },
                "capabilities": {"tools":{}},
                "serverInfo": {"name":"precy","version":env!("CARGO_PKG_VERSION")}
            })),
            Some("ping") => Ok(json!({})),
            Some("tools/list") => Ok(json!({"tools":[
                {"name":"recent_events","description":"Read the latest 100 local Precy diagnostic events","inputSchema":{"type":"object","properties":{}}},
                {"name":"input_permissions","description":"Check current input permission state without prompting","inputSchema":{"type":"object","properties":{}}},
                {"name":"saved_layout","description":"Read the saved monitor layout and shortcut profile","inputSchema":{"type":"object","properties":{}}},
                {"name":"check_loopback","description":"Test the local encrypted UDP receiver, duplicate suppression, timeout release and reconnect without touching desktop input","inputSchema":{"type":"object","properties":{}}}
            ]})),
            Some("tools/call") => {
                let payload = match request["params"]["name"].as_str() {
                    Some("recent_events") => Some(json!(recent())),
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
                    .map(|value| json!({"content":[{"type":"text","text":value.to_string()}]}))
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
