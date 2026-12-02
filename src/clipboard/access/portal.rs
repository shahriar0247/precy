//! Clipboard portal keeps GNOME access in a cancellable, user-approved session.
use super::{file_uris, parse_file_list, Access, Content, Result, MAX_TEXT};
use ashpd::desktop::{
    clipboard::{Clipboard, SetSelectionOptions},
    remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions},
};
use futures_util::StreamExt;
use std::{
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

type Reply = mpsc::SyncSender<Result<()>>;
pub struct Portal {
    value: Arc<Mutex<Result<Option<Content>>>>,
    requested: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    watch: bool,
    actions: mpsc::SyncSender<(Content, Reply)>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Portal {
    pub fn new(watch: bool) -> Self {
        let value = Arc::new(Mutex::new(Err(
            "Approve clipboard sharing in the desktop permission dialog.".into(),
        )));
        let state = value.clone();
        let requested = Arc::new(AtomicBool::new(false));
        let reading = requested.clone();
        let ready = Arc::new(AtomicBool::new(false));
        let active = ready.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let (actions, receiver) = mpsc::sync_channel(4);
        let worker = thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "Cannot start clipboard portal runtime".to_string())
                .and_then(|runtime| {
                    runtime.block_on(run(
                        state.clone(),
                        receiver,
                        stopping,
                        watch,
                        reading,
                        active.clone(),
                    ))
                });
            active.store(false, Ordering::Release);
            if let Err(error) = result {
                // Only our static, content-free error classification is exposed.
                *state.lock().unwrap() = Err(format!(
                    "Clipboard portal: {error}. Disable and enable sharing to retry."
                ));
            }
        });
        Self {
            value,
            requested,
            ready,
            watch,
            actions,
            stop,
            worker: Some(worker),
        }
    }
}
impl Access for Portal {
    fn read(&mut self) -> Result<Option<Content>> {
        if !self.watch && self.ready.load(Ordering::Acquire) {
            self.requested.store(true, Ordering::Release);
            let deadline = std::time::Instant::now() + Duration::from_millis(2200);
            while self.requested.load(Ordering::Acquire) && self.ready.load(Ordering::Acquire) {
                if std::time::Instant::now() >= deadline {
                    return Err("Clipboard file read timed out. Paste again to retry.".into());
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        self.value.lock().unwrap().clone()
    }
    fn write(&mut self, content: &Content) -> Result<()> {
        let (reply, result) = mpsc::sync_channel(1);
        self.actions
            .try_send((content.clone(), reply))
            .map_err(|_| "Clipboard portal is unavailable or busy")?;
        result
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| "Clipboard portal update timed out")?
    }
}
impl Drop for Portal {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
async fn stopped(stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
async fn read_pipe(fd: ashpd::zbus::wire::OwnedFd, limit: usize) -> Result<Vec<u8>> {
    let file = std::fs::File::from(std::os::fd::OwnedFd::from(fd));
    rustix::fs::fcntl_setfl(&file, rustix::fs::OFlags::NONBLOCK)
        .map_err(|_| "Clipboard pipe unavailable")?;
    // SAFETY: this function exclusively owns the nonblocking file descriptor;
    // it remains open until the AsyncFd (and its registration) is dropped.
    let file = unsafe { tokio::io::unix::AsyncFd::register(file) }
        .map_err(|_| "Clipboard pipe unavailable")?;
    let mut bytes = Vec::new();
    loop {
        let mut ready = file.readable().await.map_err(|_| "Clipboard read failed")?;
        let mut chunk = [0; 8192];
        match ready.try_io(|inner| (&mut inner.get_ref()).read(&mut chunk)) {
            Ok(Ok(0)) => return Ok(bytes),
            Ok(Ok(n)) => {
                if bytes.len() + n > limit {
                    return Err("Clipboard content exceeds the size limit".into());
                }
                bytes.extend_from_slice(&chunk[..n]);
            }
            Ok(Err(_)) => return Err("Clipboard read failed".into()),
            Err(_) => {}
        }
    }
}
async fn write_pipe(fd: ashpd::zbus::wire::OwnedFd, bytes: &[u8]) -> Result<()> {
    let file = std::fs::File::from(std::os::fd::OwnedFd::from(fd));
    rustix::fs::fcntl_setfl(&file, rustix::fs::OFlags::NONBLOCK)
        .map_err(|_| "Clipboard pipe unavailable")?;
    // SAFETY: this function exclusively owns the nonblocking file descriptor;
    // it remains open until the AsyncFd (and its registration) is dropped.
    let file = unsafe { tokio::io::unix::AsyncFd::register(file) }
        .map_err(|_| "Clipboard pipe unavailable")?;
    let mut offset = 0;
    while offset < bytes.len() {
        let mut ready = file
            .writable()
            .await
            .map_err(|_| "Clipboard write failed")?;
        match ready.try_io(|inner| (&mut inner.get_ref()).write(&bytes[offset..])) {
            Ok(Ok(0)) | Ok(Err(_)) => return Err("Clipboard write failed".into()),
            Ok(Ok(n)) => offset += n,
            Err(_) => {}
        }
    }
    Ok(())
}
async fn read_selection(
    clipboard: &Clipboard,
    session: &ashpd::desktop::Session<RemoteDesktop>,
    mime: Option<&str>,
) -> Result<Option<Content>> {
    let Some(mime) = mime else {
        return Ok(None);
    };
    let read = async {
        let fd = clipboard
            .selection_read(session, mime)
            .await
            .map_err(|_| "Clipboard selection is no longer available")?;
        let data = read_pipe(
            fd,
            if mime.contains("files") || mime == "text/uri-list" {
                65536
            } else {
                MAX_TEXT
            },
        )
        .await?;
        if mime == "text/uri-list" || mime.contains("files") {
            parse_file_list(&data, mime.contains("gnome")).map(|files| Some(Content::Files(files)))
        } else {
            String::from_utf8(data)
                .map(|text| Some(Content::Text(text)))
                .map_err(|_| "Clipboard text is not UTF-8".into())
        }
    };
    tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .unwrap_or_else(|_| Err("Clipboard read timed out; copy again to retry.".into()))
}
async fn run(
    state: Arc<Mutex<Result<Option<Content>>>>,
    actions: mpsc::Receiver<(Content, Reply)>,
    stop: Arc<AtomicBool>,
    watch: bool,
    requested: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
) -> Result<()> {
    let setup = async {
        let connection = ashpd::zbus::Connection::session()
            .await
            .map_err(|_| "No session bus")?;
        let desktop = RemoteDesktop::with_connection(connection.clone())
            .await
            .map_err(|_| "No desktop portal")?;
        let clipboard = Clipboard::with_connection(connection)
            .await
            .map_err(|_| "No Clipboard portal")?;
        let session = desktop
            .create_session(Default::default())
            .await
            .map_err(|_| "Cannot create clipboard session")?;
        Ok::<_, String>((desktop, clipboard, session))
    };
    let (desktop, clipboard, session) =
        tokio::select! { result = setup => result?, _ = stopped(&stop) => return Ok(()) };
    let activity = async {
        let mut owners = Box::pin(
            clipboard
                .receive_selection_owner_changed::<RemoteDesktop>()
                .await
                .map_err(|_| "Clipboard notifications unavailable")?,
        );
        let mut transfers = Box::pin(
            clipboard
                .receive_selection_transfer::<RemoteDesktop>()
                .await
                .map_err(|_| "Clipboard transfers unavailable")?,
        );
        let mut closed = session
            .receive_closed()
            .await
            .map_err(|_| "Clipboard session unavailable")?;
        desktop
            .select_devices(
                &session,
                SelectDevicesOptions::default().set_devices(DeviceType::empty()),
            )
            .await
            .map_err(|_| "Clipboard permission request failed")?
            .response()
            .map_err(|_| "Clipboard permission denied")?;
        clipboard
            .request(&session, Default::default())
            .await
            .map_err(|_| "Clipboard permission request failed")?;
        let started = desktop
            .start(&session, None, Default::default())
            .await
            .map_err(|_| "Clipboard session start failed")?
            .response()
            .map_err(|_| "Clipboard permission denied")?;
        if !started.is_clipboard_enabled() {
            return Err("Desktop did not grant clipboard access".into());
        }
        *state.lock().unwrap() = if watch {
            Err("Clipboard permission granted; waiting for the initial selection.".into())
        } else {
            Ok(None)
        };
        ready.store(true, Ordering::Release);
        let own_path = serde_json::to_value(&session).map_err(|_| "Invalid clipboard session")?;
        let mut owned: Option<Content> = None;
        let mut current_mime: Option<String> = None;
        let mut timer = tokio::time::interval(Duration::from_millis(20));
        loop {
            tokio::select! {
                biased;
                _ = closed.next() => return Err("Clipboard permission revoked".into()),
                event = owners.next() => {
                    let Some((event_session, selection)) = event else { return Err("Clipboard notifications stopped".into()); };
                    if serde_json::to_value(&event_session).ok().as_ref() != Some(&own_path) { continue; }
                    if selection.session_is_owner() == Some(true) { continue; }
                    owned = None;
                    let formats = selection.mime_types();
                    let mime = ["text/uri-list", "x-special/gnome-copied-files", "text/plain;charset=utf-8", "text/plain"].into_iter()
                        .find(|mime| formats.iter().any(|format| format == mime));
                    current_mime = mime.map(str::to_owned);
                    if watch {
                        let result = read_selection(&clipboard, &session, current_mime.as_deref()).await;
                        *state.lock().unwrap() = result;
                    } else {
                        *state.lock().unwrap() = Err("Clipboard access is ready. Press Paste copied files again.".into());
                    }
                }
                event = transfers.next() => {
                    let Some((event_session, mime, serial)) = event else { return Err("Clipboard transfers stopped".into()); };
                    if serde_json::to_value(&event_session).ok().as_ref() != Some(&own_path) { continue; }
                    let payload = match (&owned, mime.as_str()) {
                        (Some(Content::Text(text)), "text/plain" | "text/plain;charset=utf-8") => Some(text.as_bytes().to_vec()),
                        (Some(Content::Files(files)), "text/uri-list") => Some(file_uris(files)?.into_bytes()),
                        (Some(Content::Files(files)), "x-special/gnome-copied-files") => Some(format!("copy\n{}", file_uris(files)?).into_bytes()),
                        _ => None,
                    };
                    let write = async {
                        let bytes = payload.ok_or("Clipboard format unavailable")?;
                        let fd = clipboard.selection_write(&session, serial).await.map_err(|_| "Clipboard write request failed")?;
                        write_pipe(fd, &bytes).await
                    };
                    let success = tokio::time::timeout(Duration::from_secs(2), write).await.is_ok_and(|result| result.is_ok());
                    let _ = clipboard.selection_write_done(&session, serial, success).await;
                }
                _ = timer.tick() => {
                    if !watch && requested.load(Ordering::Acquire) {
                        // Explicit file paste reads only a file-list format, never
                        // unrelated text or subsequent clipboard changes.
                        let mime = current_mime.as_deref().filter(|mime| *mime == "text/uri-list" || mime.contains("files"));
                        let result = read_selection(&clipboard, &session, mime).await;
                        *state.lock().unwrap() = result;
                        requested.store(false, Ordering::Release);
                    }
                    if let Ok((content, reply)) = actions.try_recv() {
                        let mimes: &[&str] = match &content {
                            Content::Text(_) => &["text/plain;charset=utf-8", "text/plain"],
                            Content::Files(_) => &["text/uri-list", "x-special/gnome-copied-files"],
                        };
                        let result = clipboard.set_selection(&session, SetSelectionOptions::default().set_mime_types(mimes)).await
                            .map_err(|_| "Cannot set clipboard selection".to_string());
                        if result.is_ok() { owned = Some(content.clone()); *state.lock().unwrap() = Ok(Some(content)); }
                        let _ = reply.send(result);
                    }
                }
            }
        }
    };
    let result = tokio::select! { result = activity => result, _ = stopped(&stop) => Ok(()) };
    let _ = tokio::time::timeout(Duration::from_millis(500), session.close()).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a human to approve the GNOME desktop prompt; never writes clipboard"]
    fn live_portal_permission_and_shutdown() {
        let mut portal = Portal::new(false);
        let deadline = std::time::Instant::now() + Duration::from_secs(55);
        while !portal.ready.load(Ordering::Acquire) {
            assert!(
                !portal.worker.as_ref().unwrap().is_finished(),
                "Clipboard portal setup failed"
            );
            assert!(
                std::time::Instant::now() < deadline,
                "Clipboard approval timed out"
            );
            thread::sleep(Duration::from_millis(50));
        }
        // Read only metadata/readiness here; no selection bytes are requested.
        assert!(portal.ready.load(Ordering::Acquire));
        assert!(!portal.worker.as_ref().unwrap().is_finished());
        let started = std::time::Instant::now();
        portal.stop.store(true, Ordering::Release);
        if let Some(worker) = portal.worker.take() {
            worker.join().unwrap();
        }
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

#[cfg(test)]
mod pipe_tests {
    use super::*;
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    fn fd(stream: UnixStream) -> ashpd::zbus::wire::OwnedFd {
        let fd: OwnedFd = stream.into();
        fd.into()
    }
    #[test]
    fn portal_pipes_transfer_large_payloads_and_bound_stalled_reads() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let bytes = "✓🦀\r\n".repeat(65536).into_bytes();
        let (read, mut write) = UnixStream::pair().unwrap();
        let expected = bytes.clone();
        let producer = thread::spawn(move || write.write_all(&expected).unwrap());
        assert_eq!(
            runtime.block_on(read_pipe(fd(read), MAX_TEXT)).unwrap(),
            bytes
        );
        producer.join().unwrap();
        let (mut read, write) = UnixStream::pair().unwrap();
        let consumer = thread::spawn(move || {
            let mut output = Vec::new();
            read.read_to_end(&mut output).unwrap();
            output
        });
        runtime.block_on(write_pipe(fd(write), &bytes)).unwrap();
        assert_eq!(consumer.join().unwrap(), bytes);
        let (read, mut write) = UnixStream::pair().unwrap();
        write.write_all(b"too large").unwrap();
        assert!(runtime.block_on(read_pipe(fd(read), 2)).is_err());
        let (read, _held_open) = UnixStream::pair().unwrap();
        assert!(runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_millis(30), read_pipe(fd(read), MAX_TEXT)).await
            })
            .is_err());
    }
}
