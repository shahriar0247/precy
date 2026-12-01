//! Encrypted bounded video channel, separate from latency-sensitive input UDP.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
use crate::files::write_frame;
use crate::files::{cipher, configure, message, read_frame, read_message};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    net::{TcpListener, TcpStream, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
const PORT: u16 = 42429;
const MAX_FRAME: usize = 8 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;
static FRAMES: OnceLock<Mutex<VecDeque<Vec<u8>>>> = OnceLock::new();
fn frames() -> &'static Mutex<VecDeque<Vec<u8>>> {
    FRAMES.get_or_init(Default::default)
}
/// Binary IPC to the webview. Video bytes never enter JSON control or MCP logs.
pub fn take_frame() -> Vec<u8> {
    frames().lock().unwrap().pop_front().unwrap_or_default()
}
fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}
fn session(key: &str, challenge: &str) -> Result<XChaCha20Poly1305> {
    let key = hex::decode(key).map_err(|_| "Invalid pairing key")?;
    let salt = hex::decode(challenge).map_err(|_| "Invalid video challenge")?;
    if salt.len() != 32 {
        return Err("Invalid video challenge".into());
    }
    let mut output = [0; 32];
    hkdf::Hkdf::<sha2::Sha256>::new(Some(&salt), &key)
        .expand(b"Precy video session v1", &mut output)
        .map_err(|_| "Cannot derive video session key")?;
    XChaCha20Poly1305::new_from_slice(&output).map_err(|_| "Invalid video key".into())
}
#[derive(Clone, PartialEq)]
struct Share {
    fps: u32,
    bitrate: u32,
    display: u32,
}
/// Viewer requests are bounded by the source's explicit sharing grant.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ViewOptions {
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub bitrate: u32,
    #[serde(default)]
    pub max_width: u32,
    #[serde(default)]
    pub max_height: u32,
}
impl ViewOptions {
    pub fn validate(&self) -> Result<()> {
        if self.fps > 144
            || (self.bitrate != 0 && !(1_000_000..=500_000_000).contains(&self.bitrate))
            || self.max_width > 8192
            || self.max_height > 8192
            || (self.max_width == 0) != (self.max_height == 0)
            || (self.max_width != 0 && (self.max_width < 128 || self.max_height < 128))
        {
            return Err(
                "Use 1–144 fps, 1–500 Mbps, and native resolution or dimensions 128–8192".into(),
            );
        }
        Ok(())
    }
    fn limits(&self, source: &Share) -> (u32, u32) {
        (
            if self.fps == 0 {
                source.fps
            } else {
                self.fps.min(source.fps)
            },
            if self.bitrate == 0 {
                source.bitrate
            } else {
                self.bitrate.min(source.bitrate)
            },
        )
    }
}
struct Job {
    stop: Arc<AtomicBool>,
    worker: thread::JoinHandle<()>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        while !self.worker.is_finished() {
            thread::sleep(Duration::from_millis(5));
        }
    }
}
pub struct Service {
    key: String,
    share: Arc<Mutex<Option<Share>>>,
    sharing: Arc<Mutex<Value>>,
    viewing: Arc<Mutex<Value>>,
    stop: Arc<AtomicBool>,
    listener: Option<thread::JoinHandle<()>>,
    viewer: Option<Job>,
    error: Option<String>,
}
impl Service {
    pub fn new(key: String) -> Self {
        let share: Arc<Mutex<Option<Share>>> = Arc::default();
        let sharing = Arc::new(Mutex::new(json!({"state":"stopped"})));
        let viewing = Arc::new(Mutex::new(json!({"state":"stopped"})));
        let stop = Arc::new(AtomicBool::new(false));
        let mut error = None;
        let listener = match TcpListener::bind(("0.0.0.0", PORT)) {
            Err(failure) => {
                error = Some(failure.to_string());
                None
            }
            Ok(socket) => {
                let _ = socket.set_nonblocking(true);
                let (stop, share, sharing, key) =
                    (stop.clone(), share.clone(), sharing.clone(), key.clone());
                Some(thread::spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        match socket.accept() {
                            Ok((mut stream, _)) => {
                                if configure(&stream).is_err() {
                                    continue;
                                }
                                let result = serve(&mut stream, &key, &share, &sharing, &stop);
                                if let Err(error) = result {
                                    if share.lock().unwrap().is_some() {
                                        let capture_failed = error
                                            .starts_with("Capture unavailable:")
                                            && !error.contains("Display configuration changed");
                                        if capture_failed {
                                            *share.lock().unwrap() = None;
                                        }
                                        *sharing.lock().unwrap() = json!({"state":if capture_failed{"failed"}else{"waiting"},"last_error":error});
                                    }
                                    crate::diagnostics::event(
                                        "video.viewer_disconnected",
                                        json!({}),
                                    );
                                }
                            }
                            Err(_) => thread::sleep(Duration::from_millis(15)),
                        }
                    }
                }))
            }
        };
        Self {
            key,
            share,
            sharing,
            viewing,
            stop,
            listener,
            viewer: None,
            error,
        }
    }
    pub fn status(&self) -> Value {
        json!({"displays":crate::capture::displays(),"capabilities":crate::capture::capabilities(),"capture_supported":cfg!(any(target_os="macos",target_os="linux",target_os="windows")),"capture_backend":if cfg!(target_os="macos"){"ScreenCaptureKit / VideoToolbox"}else if cfg!(target_os="linux"){"Desktop portal / PipeWire / GStreamer"}else if cfg!(target_os="windows"){"Windows Graphics Capture / D3D11 / Media Foundation"}else{"Native capture backend unavailable"},"recording":crate::recording::snapshot(),"share":self.sharing.lock().unwrap().clone(),"view":self.viewing.lock().unwrap().clone(),"error":self.error})
    }
    pub fn share(&mut self, fps: u32, bitrate: u32, display: u32) -> Result<()> {
        if !cfg!(any(
            target_os = "macos",
            target_os = "linux",
            target_os = "windows"
        )) {
            return Err(
                "Native display capture is not yet supported by this platform build".into(),
            );
        }
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if !(1..=144).contains(&fps) || !(1_000_000..=500_000_000).contains(&bitrate) {
            return Err("Use 1–144 fps and 1–500 Mbps".into());
        }
        *self.share.lock().unwrap() = Some(Share {
            fps,
            bitrate,
            display,
        });
        *self.sharing.lock().unwrap() =
            json!({"state":"waiting","requested_fps":fps,"bitrate":bitrate});
        crate::diagnostics::event(
            "video.sharing_enabled",
            json!({"fps":fps,"bitrate":bitrate}),
        );
        Ok(())
    }
    pub fn stop_share(&mut self) {
        *self.share.lock().unwrap() = None;
        *self.sharing.lock().unwrap() = json!({"state":"stopped"});
    }
    pub fn view_with_options(&mut self, host: String, options: ViewOptions) -> Result<()> {
        options.validate()?;
        self.stop_view();
        if host.is_empty() || host.len() > 253 {
            return Err("Enter a valid computer address".into());
        }
        let (status, key) = (self.viewing.clone(), self.key.clone());
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        *status.lock().unwrap() = json!({"state":"connecting"});
        let worker = thread::spawn(move || {
            let mut attempts = 0u64;
            while !stopping.load(Ordering::Acquire) {
                match receive(&host, &key, &stopping, &status, &options) {
                    Ok(()) => break,
                    Err(error) => {
                        crate::recording::stop();
                        if stopping.load(Ordering::Acquire) {
                            break;
                        }
                        attempts = attempts.saturating_add(1);
                        *status.lock().unwrap() =
                            json!({"state":"reconnecting","last_error":error,"attempt":attempts});
                        if attempts == 1 || attempts.is_multiple_of(12) {
                            crate::diagnostics::event(
                                "video.reconnecting",
                                json!({"attempt":attempts}),
                            );
                        }
                        let deadline = Instant::now()
                            + Duration::from_millis(attempts.saturating_mul(250).min(5000));
                        while !stopping.load(Ordering::Acquire) && Instant::now() < deadline {
                            thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
            }
            crate::diagnostics::event("video.view_ended", json!({}));
        });
        self.viewer = Some(Job { stop, worker });
        Ok(())
    }
    pub fn view_active(&self) -> bool {
        self.viewer.is_some()
            && matches!(
                self.viewing.lock().unwrap()["state"].as_str(),
                Some("receiving" | "connecting" | "waiting" | "reconnecting")
            )
    }
    pub fn stop_view(&mut self) {
        crate::recording::stop();
        self.viewer = None;
        frames().lock().unwrap().clear();
        *self.viewing.lock().unwrap() = json!({"state":"stopped"});
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.stop_share();
        self.stop_view();
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}
fn serve(
    stream: &mut TcpStream,
    key: &str,
    settings: &Mutex<Option<Share>>,
    status: &Mutex<Value>,
    stop: &AtomicBool,
) -> Result<()> {
    let encryption = cipher(key)?;
    let challenge = hex::encode(rand::random::<[u8; 32]>());
    message(
        stream,
        &encryption,
        json!({"challenge":challenge,"protocol":"precy-video-1"}),
    )?;
    let request = read_message(stream, &encryption)?;
    let received = now_us();
    if request["challenge"] != challenge || request["protocol"] != "precy-video-1" {
        return Err("Video authentication failed".into());
    }
    let encryption = session(key, &challenge)?;
    let Some(config) = settings.lock().unwrap().clone() else {
        message(
            stream,
            &encryption,
            json!({"error":"Display sharing is stopped on the other computer"}),
        )?;
        return Ok(());
    };
    let options: ViewOptions = if request["options"].is_null() {
        ViewOptions::default()
    } else {
        serde_json::from_value(request["options"].clone()).map_err(|error| error.to_string())?
    };
    options.validate()?;
    #[cfg(not(target_os = "macos"))]
    if options.max_width != 0 {
        message(
            stream,
            &encryption,
            json!({"error":"This source currently supports Native stream resolution only. Choose Native resolution."}),
        )?;
        return Ok(());
    }
    message(
        stream,
        &encryption,
        json!({"ready":true,"received_us":received,"sent_us":now_us()}),
    )?;
    let result = share_stream(
        stream,
        &encryption,
        &config,
        settings,
        status,
        stop,
        &options,
    );
    if let Err(error) = &result {
        let _ = message(stream, &encryption, json!({"error":error}));
    }
    result
}
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn share_stream(
    stream: &mut TcpStream,
    encryption: &XChaCha20Poly1305,
    config: &Share,
    settings: &Mutex<Option<Share>>,
    status: &Mutex<Value>,
    stop: &AtomicBool,
    options: &ViewOptions,
) -> Result<()> {
    let _activity = crate::platform::latency_activity();
    let (fps, bitrate) = options.limits(config);
    #[cfg(target_os = "macos")]
    let capture = crate::capture::Capture::start_scaled(
        fps,
        bitrate,
        config.display,
        options.max_width,
        options.max_height,
    );
    #[cfg(not(target_os = "macos"))]
    let capture = if options.max_width != 0 {
        Err("Source-side resolution scaling is currently supported on macOS. Choose native resolution for this source.".into())
    } else {
        crate::capture::Capture::start(fps, bitrate, config.display)
    };
    let capture = capture.map_err(|error| format!("Capture unavailable: {error}"))?;
    let started = Instant::now();
    let mut first = None;
    let mut count = 0u64;
    let mut heartbeat = Instant::now();
    let mut encoded_us = 0u64;
    let mut timed_frames = 0u64;
    let mut performance_report = Instant::now();
    let mut bytes = 0u64;
    let mut input_region = Value::Null;
    let mut input_display = None;
    let mut region_check = Instant::now() - Duration::from_secs(1);
    while !stop.load(Ordering::Acquire) && settings.lock().unwrap().as_ref() == Some(config) {
        let accelerated = capture
            .status()
            .map_err(|error| format!("Capture unavailable: {error}"))?;
        if accelerated.is_none() && started.elapsed() > Duration::from_secs(60) {
            return Err(
                "Capture unavailable: Screen capture permission or initialization timed out".into(),
            );
        }
        if let Some(frame) = capture
            .take()
            .map_err(|error| format!("Capture unavailable: {error}"))?
        {
            let began = *first.get_or_insert_with(Instant::now);
            count += 1;
            let mut metadata = frame.metadata();
            if region_check.elapsed() >= Duration::from_millis(250)
                || input_display != metadata["display_id"].as_u64()
            {
                region_check = Instant::now();
                input_display = metadata["display_id"].as_u64();
                #[cfg(target_os = "linux")]
                {
                    input_region = capture.input_region().unwrap_or(Value::Null);
                }
                #[cfg(not(target_os = "linux"))]
                {
                    input_region = metadata["display_id"]
                        .as_u64()
                        .and_then(|id| crate::capture::input_region(id as u32))
                        .unwrap_or(Value::Null);
                }
            }
            metadata["input_region"] = input_region.clone();
            metadata["target_fps"] = json!(fps);
            metadata["target_bitrate"] = json!(bitrate);
            metadata["sequence"] = json!(count);
            metadata["length"] = json!(frame.bytes().len());
            message(stream, encryption, metadata.clone())?;
            for (index, chunk) in frame.bytes().chunks(65524).enumerate() {
                let mut data = count.to_be_bytes().to_vec();
                data.extend_from_slice(&((index * 65524) as u32).to_be_bytes());
                data.extend_from_slice(chunk);
                write_frame(stream, encryption, &data)?;
            }
            let timing = metadata["encode_us"].as_u64().unwrap_or(0);
            if timing > 0 {
                encoded_us += timing;
                timed_frames += 1;
            }
            bytes += frame.bytes().len() as u64;
            let elapsed = began.elapsed().as_secs_f64().max(0.001);
            let metrics = json!({"state":"sharing","width":metadata["width"],"height":metadata["height"],"hardware_encoder":accelerated.unwrap_or(false),"frames":count,"changed_frames_fps":count.saturating_sub(1) as f64/elapsed,"average_encode_ms":if timed_frames>0 {Some(encoded_us as f64/timed_frames as f64/1000.0)}else{None},"encoded_mbps":bytes as f64*8.0/elapsed/1e6,"requested_fps":fps,"bitrate":bitrate});
            *status.lock().unwrap() = metrics.clone();
            if performance_report.elapsed() >= Duration::from_secs(10) {
                crate::diagnostics::event("video.performance", metrics);
                performance_report = Instant::now();
            }
            heartbeat = Instant::now();
        } else {
            if heartbeat.elapsed() > Duration::from_millis(500) {
                message(stream, encryption, json!({"waiting":true}))?;
                heartbeat = Instant::now();
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
    message(stream, encryption, json!({"ended":true}))?;
    Ok(())
}
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn share_stream(
    _stream: &mut TcpStream,
    _encryption: &XChaCha20Poly1305,
    _config: &Share,
    _settings: &Mutex<Option<Share>>,
    _status: &Mutex<Value>,
    _stop: &AtomicBool,
    _options: &ViewOptions,
) -> Result<()> {
    Err("Native capture backend unavailable".into())
}

fn receive(
    host: &str,
    key: &str,
    stop: &AtomicBool,
    status: &Mutex<Value>,
    options: &ViewOptions,
) -> Result<()> {
    let address = match host.parse::<std::net::SocketAddr>() {
        Ok(address) => address,
        Err(_) => (host, PORT)
            .to_socket_addrs()
            .map_err(|error| error.to_string())?
            .find(|address| address.is_ipv4())
            .ok_or("No IPv4 address found")?,
    };
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| error.to_string())?;
    configure(&stream)?;
    let encryption = cipher(key)?;
    let hello = read_message(&mut stream, &encryption)?;
    if hello["protocol"] != "precy-video-1" {
        return Err("Unsupported video protocol".into());
    }
    let challenge = hello["challenge"]
        .as_str()
        .ok_or("Missing video challenge")?;
    let sent = now_us();
    message(
        &mut stream,
        &encryption,
        json!({"challenge":challenge,"protocol":"precy-video-1","options":options}),
    )?;
    let encryption = session(key, challenge)?;
    let ready = read_message(&mut stream, &encryption)?;
    let received = now_us();
    if let Some(error) = ready["error"].as_str() {
        return Err(error.into());
    }
    if ready["ready"] != true {
        return Err("Invalid video handshake response".into());
    }
    let remote_received = ready["received_us"]
        .as_i64()
        .ok_or("Missing clock response")?;
    let remote_sent = ready["sent_us"].as_i64().ok_or("Missing clock response")?;
    let offset = ((remote_received - sent as i64) + (remote_sent - received as i64)) / 2;
    let uncertainty = ((received - sent) as i64 - (remote_sent - remote_received)).max(0) / 2;
    let started = Instant::now();
    let mut sequence = 0;
    let mut bytes = 0;
    while !stop.load(Ordering::Acquire) {
        let mut metadata = read_message(&mut stream, &encryption)?;
        if metadata["waiting"] == true {
            let mut state = status.lock().unwrap();
            state["state"] = json!(if sequence > 0 { "receiving" } else { "waiting" });
            state["message"] = json!(if sequence > 0 {
                "Waiting for the next changed frame"
            } else {
                "Waiting for screen recording permission or a changed frame"
            });
            continue;
        }
        if metadata["ended"] == true {
            crate::recording::stop();
            *status.lock().unwrap() = json!({"state":"ended"});
            return Ok(());
        }
        if let Some(error) = metadata["error"].as_str() {
            return Err(error.into());
        }
        let next = metadata["sequence"]
            .as_u64()
            .filter(|next| *next == sequence + 1)
            .ok_or("Invalid video frame sequence")?;
        let length = metadata["length"]
            .as_u64()
            .filter(|length| *length > 0 && *length <= MAX_FRAME as u64)
            .ok_or("Video frame exceeds limit")? as usize;
        let mut data = Vec::with_capacity(length);
        while data.len() < length {
            let chunk = read_frame(&mut stream, &encryption)?;
            if chunk.len() <= 12
                || u64::from_be_bytes(chunk[..8].try_into().unwrap()) != next
                || u32::from_be_bytes(chunk[8..12].try_into().unwrap()) as usize != data.len()
                || data.len() + chunk.len() - 12 > length
            {
                return Err("Invalid video chunk sequence".into());
            }
            data.extend_from_slice(&chunk[12..]);
        }
        crate::recording::frame(&data, &metadata);
        sequence = next;
        bytes += length;
        metadata["local_captured_us"] = metadata["captured_us"]
            .as_i64()
            .map(|time| json!(time - offset))
            .unwrap_or(Value::Null);
        metadata["clock_uncertainty_us"] = json!(uncertainty);
        metadata["stream_id"] = json!(challenge);
        let header = serde_json::to_vec(&metadata).map_err(|error| error.to_string())?;
        let mut binary = (header.len() as u32).to_be_bytes().to_vec();
        binary.extend_from_slice(&header);
        binary.extend_from_slice(&data);
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let mut queue = frames().lock().unwrap();
            if queue.len() < 3 {
                queue.push_back(binary);
                break;
            }
            drop(queue);
            thread::sleep(Duration::from_millis(5));
        }
        *status.lock().unwrap() = json!({"state":"receiving","frames":sequence,"width":metadata["width"],"height":metadata["height"],"clock_uncertainty_ms":uncertainty as f64/1000.0,"target_fps":metadata["target_fps"],"target_bitrate":metadata["target_bitrate"],"received_mbps":bytes as f64*8.0/started.elapsed().as_secs_f64().max(0.001)/1e6});
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewer_settings_cannot_exceed_the_source_grant() {
        let source = Share {
            fps: 60,
            bitrate: 20_000_000,
            display: 3,
        };
        let requested = ViewOptions {
            fps: 144,
            bitrate: 100_000_000,
            max_width: 1920,
            max_height: 1080,
        };
        requested.validate().unwrap();
        assert_eq!(requested.limits(&source), (60, 20_000_000));
        assert_eq!(ViewOptions::default().limits(&source), (60, 20_000_000));
        for invalid in [
            ViewOptions {
                fps: 145,
                ..Default::default()
            },
            ViewOptions {
                max_width: 1920,
                ..Default::default()
            },
            ViewOptions {
                bitrate: 1,
                ..Default::default()
            },
        ] {
            assert!(invalid.validate().is_err());
        }
    }
    #[test]
    fn encrypted_video_reaches_binary_ipc_and_rejects_invalid_chunk_offsets() {
        for valid in [true, false] {
            frames().lock().unwrap().clear();
            let key = hex::encode(rand::random::<[u8; 32]>());
            let sender_key = key.clone();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let address = listener.local_addr().unwrap();
            let sender = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                configure(&stream).unwrap();
                let encryption = cipher(&sender_key).unwrap();
                let challenge = hex::encode(rand::random::<[u8; 32]>());
                message(
                    &mut stream,
                    &encryption,
                    json!({"challenge":challenge,"protocol":"precy-video-1"}),
                )
                .unwrap();
                let request = read_message(&mut stream, &encryption).unwrap();
                assert_eq!(request["challenge"], challenge);
                let encryption = session(&sender_key, &challenge).unwrap();
                message(
                    &mut stream,
                    &encryption,
                    json!({"ready":true,"received_us":now_us(),"sent_us":now_us()}),
                )
                .unwrap();
                message(&mut stream,&encryption,json!({"sequence":1,"length":8,"captured_us":now_us(),"keyframe":true,"width":128,"height":128})).unwrap();
                let mut chunk = 1u64.to_be_bytes().to_vec();
                chunk.extend_from_slice(&(if valid { 0u32 } else { 4 }).to_be_bytes());
                chunk.extend_from_slice(&[0, 0, 0, 1, 0x65, 1, 2, 3]);
                crate::files::write_frame(&mut stream, &encryption, &chunk).unwrap();
                if valid {
                    message(&mut stream, &encryption, json!({"ended":true})).unwrap();
                }
            });
            let status = Mutex::new(json!({}));
            let result = receive(
                &address.to_string(),
                &key,
                &AtomicBool::new(false),
                &status,
                &ViewOptions::default(),
            );
            sender.join().unwrap();
            if valid {
                result.unwrap();
                let binary = take_frame();
                let header = u32::from_be_bytes(binary[..4].try_into().unwrap()) as usize;
                assert_eq!(&binary[header + 4..], &[0, 0, 0, 1, 0x65, 1, 2, 3]);
                assert_eq!(status.lock().unwrap()["state"], "ended");
            } else {
                assert_eq!(result.unwrap_err(), "Invalid video chunk sequence");
                assert!(take_frame().is_empty());
            }
        }
    }
}
