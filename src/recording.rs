//! Bounded recording of the received H.264 stream in Matroska; never logs payloads.
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{sync_channel, TrySendError},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
struct Frame {
    data: Vec<u8>,
    key: bool,
    captured: u64,
    width: u32,
    height: u32,
    fps: u32,
}
struct Session {
    sender: std::sync::mpsc::SyncSender<Frame>,
    stop: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
    error: Arc<Mutex<Option<String>>>,
    worker: thread::JoinHandle<()>,
    waiting_keyframe: bool,
}
#[derive(Default)]
struct State {
    active: Option<Session>,
    last: Value,
}
fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State::default()))
}
pub fn start(path: &str) -> Result<(), String> {
    let finished = state()
        .lock()
        .unwrap()
        .active
        .as_ref()
        .is_some_and(|session| session.stop.load(Ordering::Acquire));
    if finished {
        stop();
    }
    start_in(state(), path)
}
fn start_in(storage: &Mutex<State>, path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("Choose a recording file".into());
    }
    let mut state = storage.lock().unwrap();
    if state.active.is_some() {
        return Err("Stop the current recording first".into());
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(path)
        .map_err(|error| format!("Cannot create recording (choose a new filename): {error}"))?;
    let (sender, receiver) = sync_channel::<Frame>(8);
    let stop = Arc::new(AtomicBool::new(false));
    let bytes = Arc::new(AtomicU64::new(0));
    let error = Arc::new(Mutex::new(None));
    let (stopping, written, failure) = (stop.clone(), bytes.clone(), error.clone());
    let worker = thread::spawn(move || {
        let mut writer = BufWriter::with_capacity(256 * 1024, file);
        let started = Instant::now();
        let mut mux: Option<crate::video_mux::Mux> = None;
        loop {
            if started.elapsed() > Duration::from_secs(1800) {
                *failure.lock().unwrap() = Some("Recording reached the 30-minute limit".into());
                break;
            }
            let frame = if stopping.load(Ordering::Acquire) {
                match receiver.try_recv() {
                    Ok(frame) => frame,
                    Err(_) => break,
                }
            } else {
                match receiver.recv_timeout(Duration::from_millis(100)) {
                    Ok(frame) => frame,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            };
            if written.load(Ordering::Relaxed) + frame.data.len() as u64 > 4 * 1024 * 1024 * 1024
                || started.elapsed() > Duration::from_secs(1800)
            {
                *failure.lock().unwrap() =
                    Some("Recording reached the 4 GiB / 30-minute limit".into());
                break;
            }
            let result = (|| {
                let mut header_bytes = 0;
                if mux.is_none() {
                    let (new, header) = crate::video_mux::Mux::new(
                        &frame.data,
                        frame.width,
                        frame.height,
                        frame.fps,
                        frame.captured,
                    )?;
                    writer
                        .write_all(&header)
                        .map_err(|error| error.to_string())?;
                    header_bytes = header.len();
                    mux = Some(new);
                }
                let length = mux.as_mut().unwrap().write(
                    &mut writer,
                    &frame.data,
                    frame.key,
                    frame.captured,
                    frame.width,
                    frame.height,
                )?;
                Ok::<_, String>(length + header_bytes)
            })();
            match result {
                Ok(length) => {
                    written.fetch_add(length as u64, Ordering::Relaxed);
                }
                Err(error) => {
                    *failure.lock().unwrap() = Some(error);
                    break;
                }
            }
        }
        if let Some(mux) = mux {
            if let Err(error) = mux.finish(&mut writer) {
                *failure.lock().unwrap() = Some(format!("Recording finalization failed: {error}"));
            }
        }
        if let Err(error) = writer.flush().and_then(|_| writer.get_ref().sync_all()) {
            *failure.lock().unwrap() = Some(format!("Recording flush failed: {error}"));
        }
        stopping.store(true, Ordering::Release);
    });
    state.active = Some(Session {
        sender,
        stop,
        bytes,
        error,
        worker,
        waiting_keyframe: true,
    });
    state.last = json!({"state":"recording","bytes":0});
    crate::diagnostics::event("video.recording_started", json!({}));
    Ok(())
}
pub fn frame(data: &[u8], metadata: &Value) {
    frame_in(state(), data, metadata)
}
fn frame_in(storage: &Mutex<State>, data: &[u8], metadata: &Value) {
    let keyframe = metadata["keyframe"] == true;
    let mut state = storage.lock().unwrap();
    let Some(session) = state.active.as_mut() else {
        return;
    };
    if session.stop.load(Ordering::Acquire) {
        return;
    }
    if session.waiting_keyframe {
        if !keyframe {
            return;
        }
        session.waiting_keyframe = false;
    }
    match session.sender.try_send(Frame {
        data: data.to_vec(),
        key: keyframe,
        captured: metadata["captured_us"].as_u64().unwrap_or(0),
        width: metadata["width"].as_u64().unwrap_or(0) as u32,
        height: metadata["height"].as_u64().unwrap_or(0) as u32,
        fps: metadata["target_fps"].as_u64().unwrap_or(60) as u32,
    }) {
        Ok(()) => {}
        Err(error) => {
            *session.error.lock().unwrap() = Some(
                match error {
                    TrySendError::Full(_) => "Recording stopped because the disk cannot keep up",
                    TrySendError::Disconnected(_) => "Recording writer stopped",
                }
                .into(),
            );
            session.stop.store(true, Ordering::Release);
        }
    }
}
pub fn stop() -> Value {
    stop_in(state())
}
fn stop_in(storage: &Mutex<State>) -> Value {
    let mut state = storage.lock().unwrap();
    if let Some(session) = state.active.take() {
        session.stop.store(true, Ordering::Release);
        let _ = session.worker.join();
        state.last = json!({"state":"saved","bytes":session.bytes.load(Ordering::Relaxed),"error":session.error.lock().unwrap().clone()});
        crate::diagnostics::event("video.recording_stopped", state.last.clone());
    }
    state.last.clone()
}
pub fn snapshot() -> Value {
    let state = state().lock().unwrap();
    match &state.active {
        Some(session) => {
            json!({"state":if session.stop.load(Ordering::Acquire){"stopped"}else{"recording"},"bytes":session.bytes.load(Ordering::Relaxed),"waiting_keyframe":session.waiting_keyframe,"error":session.error.lock().unwrap().clone()})
        }
        None => state.last.clone(),
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn recording_starts_at_keyframe_and_does_not_overwrite_files() {
        let path = std::env::temp_dir().join(format!("precy-record-{}.mkv", rand::random::<u64>()));
        let storage = std::sync::Mutex::new(super::State::default());
        super::start_in(&storage, path.to_str().unwrap()).unwrap();
        let metadata =
            serde_json::json!({"keyframe":true,"width":1280,"height":720,"target_fps":30});
        super::frame_in(&storage, &[9, 9], &serde_json::json!({"keyframe":false}));
        super::frame_in(
            &storage,
            &[
                0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0xaa, 0, 0, 0, 1, 0x68, 1, 0, 0, 0, 1, 0x65, 1,
            ],
            &metadata,
        );
        let status = super::stop_in(&storage);
        assert!(status["bytes"].as_u64().unwrap() > 100);
        assert!(status["error"].is_null());
        let file = std::fs::read(&path).unwrap();
        assert!(file.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
        assert!(super::start_in(&storage, path.to_str().unwrap()).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
