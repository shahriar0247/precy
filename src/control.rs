//! User-local control channel. Only typed app commands are exposed.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

#[derive(Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
}

pub struct Request {
    pub command: String,
    pub arguments: Value,
    pub response: mpsc::SyncSender<Value>,
}

pub struct Server {
    pub requests: mpsc::Receiver<Request>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    token: String,
}

fn path() -> std::path::PathBuf {
    crate::config_path().with_file_name("control.json")
}

impl Server {
    pub fn start(context: eframe::egui::Context) -> Result<Self, String> {
        if call("status", json!({})).is_ok() {
            return Err("Precy is already running for this configuration".into());
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let token = hex::encode(rand::random::<[u8; 32]>());
        let endpoint = Endpoint {
            port: listener.local_addr().map_err(|e| e.to_string())?.port(),
            token: token.clone(),
        };
        let file = path();
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(file).map_err(|e| e.to_string())?;
        output
            .write_all(
                serde_json::to_string(&endpoint)
                    .map_err(|e| e.to_string())?
                    .as_bytes(),
            )
            .map_err(|e| e.to_string())?;
        let (tx, requests) = mpsc::sync_channel(16);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let secret = token.clone();
        let thread = thread::spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                        let mut line = String::new();
                        let read = BufReader::new((&mut stream).take(65537)).read_line(&mut line);
                        if read.is_err() || line.len() > 65536 {
                            continue;
                        }
                        let Ok(value) = serde_json::from_str::<Value>(&line) else {
                            continue;
                        };
                        if value["token"].as_str() != Some(&secret) {
                            continue;
                        }
                        let Some(command) = value["command"].as_str() else {
                            continue;
                        };
                        let (response, result) = mpsc::sync_channel(1);
                        let request = Request {
                            command: command.into(),
                            arguments: value["arguments"].clone(),
                            response,
                        };
                        let reply = if tx.try_send(request).is_ok() {
                            context.request_repaint();
                            result
                                .recv_timeout(Duration::from_secs(3))
                                .unwrap_or(json!({"error":"Application is busy"}))
                        } else {
                            json!({"error":"Control queue is full"})
                        };
                        let _ = writeln!(stream, "{reply}");
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        Ok(Self {
            requests,
            stop,
            thread: Some(thread),
            token,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if fs::read(path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Endpoint>(&bytes).ok())
            .is_some_and(|endpoint| endpoint.token == self.token)
        {
            let _ = fs::remove_file(path());
        }
    }
}

pub fn call(command: &str, arguments: Value) -> Result<Value, String> {
    let endpoint: Endpoint =
        serde_json::from_slice(&fs::read(path()).map_err(|_| "Precy is closed")?)
            .map_err(|_| "Invalid control endpoint")?;
    let address = ([127, 0, 0, 1], endpoint.port).into();
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(300))
        .map_err(|_| "Precy is closed or unreachable")?;
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|e| e.to_string())?;
    writeln!(
        stream,
        "{}",
        json!({"token":endpoint.token,"command":command,"arguments":arguments})
    )
    .map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream.take(131073))
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if line.len() > 131072 {
        return Err("Control response too large".into());
    }
    serde_json::from_str(&line).map_err(|e| e.to_string())
}
