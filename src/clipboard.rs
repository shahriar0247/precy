//! Opt-in, acknowledged clipboard sharing. Clipboard contents never enter IPC
//! status, logs, or config. Each TCP exchange has a fresh authenticated session.
mod access;
use crate::files;
use access::Access;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Seek, SeekFrom},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;
const PORT: u16 = 42431;
const SUPERSEDED: &str =
    "A newer local clipboard copy was kept on the receiver. Copy again to send.";
const MAX_TEXT: usize = 1024 * 1024;
const MAX_FILES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub peer: String,
    pub files: bool,
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        if self.peer.len() > 253 || self.peer.contains(['/', '\\', '\n', '\r', ' ']) {
            return Err("Use the other computer's IPv4 address for clipboard sharing.".into());
        }
        if self.enabled && self.peer.parse::<std::net::Ipv4Addr>().is_err() {
            return Err(
                "Enter the other computer's IPv4 address before enabling clipboard sharing.".into(),
            );
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Files(Vec<PathBuf>),
}
fn session_cipher(key: &str, challenge: &str) -> Result<chacha20poly1305::XChaCha20Poly1305> {
    use chacha20poly1305::KeyInit;
    let key = hex::decode(key).map_err(|_| "Invalid pairing key")?;
    let challenge = hex::decode(challenge).map_err(|_| "Invalid clipboard challenge")?;
    if key.len() != 32 || challenge.len() != 32 {
        return Err("Invalid clipboard session key".into());
    }
    let mut session = [0; 32];
    hkdf::Hkdf::<Sha256>::new(Some(&challenge), &key)
        .expand(b"Precy encrypted clipboard session v1", &mut session)
        .map_err(|_| "Clipboard key derivation failed")?;
    chacha20poly1305::XChaCha20Poly1305::new_from_slice(&session)
        .map_err(|_| "Invalid clipboard session key".into())
}
fn fingerprint(content: &Option<Content>) -> [u8; 32] {
    let mut hash = Sha256::new();
    match content {
        None => hash.update([0]),
        Some(Content::Text(text)) => {
            hash.update([1]);
            hash.update(text.as_bytes());
        }
        Some(Content::Files(paths)) => {
            hash.update([2]);
            for path in paths {
                hash.update(path.as_os_str().as_encoded_bytes());
                hash.update([0]);
            }
        }
    }
    hash.finalize().into()
}
#[derive(Clone)]
struct Pending {
    id: String,
    revision: u64,
    content: Content,
}
#[derive(Debug, PartialEq, Eq)]
enum Delivery {
    Applied,
    Superseded(u64),
}
#[derive(Default)]
struct State {
    initialized: bool,
    clock: u64,
    version: (u64, String),
    observed: [u8; 32],
    pending: Option<Pending>,
    applied: VecDeque<String>,
    rejected: VecDeque<String>,
    received: u64,
}
impl State {
    fn observe(&mut self, content: Option<Content>, allow_files: bool) {
        let hash = fingerprint(&content);
        if !self.initialized {
            self.initialized = true;
            self.observed = hash;
            return;
        }
        if hash == self.observed {
            return;
        }
        self.observed = hash;
        self.clock = self.clock.saturating_add(1);
        let id = hex::encode(rand::random::<[u8; 16]>());
        self.version = (self.clock, id.clone());
        self.pending = content
            .filter(|content| allow_files || matches!(content, Content::Text(_)))
            .map(|content| Pending {
                id,
                revision: self.clock,
                content,
            });
    }
    fn applied(&mut self, id: String, revision: u64, content: Content) {
        self.clock = self.clock.max(revision);
        self.version = (revision, id.clone());
        self.initialized = true;
        self.received += 1;
        self.observed = fingerprint(&Some(content));
        self.pending = None;
        self.applied.push_back(id);
        if self.applied.len() > 64 {
            self.applied.pop_front();
        }
    }
}
#[derive(Default, Serialize)]
pub struct Status {
    pub state: String,
    pub error: Option<String>,
    pub sent: u64,
    pub received: u64,
}
fn status(shared: &Mutex<Status>, state: &str, error: Option<String>) {
    let mut shared = shared.lock().unwrap();
    shared.state = state.into();
    shared.error = error;
}
type Backend = Arc<Mutex<Box<dyn Access>>>;
pub struct Service {
    pub status: Arc<Mutex<Status>>,
    backend: Backend,
    tracker: Arc<Mutex<State>>,
    allow_files: bool,
    stop: Arc<AtomicBool>,
    workers: Vec<thread::JoinHandle<()>>,
}
impl Service {
    pub fn start(settings: Settings, key: String) -> Result<Self> {
        settings.validate()?;
        let listener = TcpListener::bind(("0.0.0.0", PORT)).map_err(|error| {
            format!("Cannot listen for clipboard sharing on TCP {PORT}: {error}")
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "Cannot configure clipboard listener")?;
        let backend = Arc::new(Mutex::new(access::open(true)?));
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Status {
            state: "Starting clipboard access".into(),
            ..Default::default()
        }));
        let tracker = Arc::new(Mutex::new(State::default()));
        // Numeric peer addresses keep shutdown independent of system DNS timeouts.
        let addresses: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
        let sender = {
            let (backend, stop, shared, tracker, addresses, key, settings) = (
                backend.clone(),
                stop.clone(),
                shared.clone(),
                tracker.clone(),
                addresses.clone(),
                key.clone(),
                settings.clone(),
            );
            thread::spawn(move || {
                let mut last_resolve = Instant::now() - Duration::from_secs(60);
                let mut last_attempt = Instant::now() - Duration::from_secs(2);
                while !stop.load(Ordering::Acquire) {
                    if last_resolve.elapsed() >= Duration::from_secs(30) {
                        last_resolve = Instant::now();
                        match resolve(&settings.peer) {
                            Ok(peers) => *addresses.lock().unwrap() = peers,
                            Err(error) => {
                                status(&shared, "Waiting for clipboard peer", Some(error))
                            }
                        }
                    }
                    // Lock ordering is always backend then tracker.
                    match backend.lock().unwrap().read() {
                        Ok(content) => {
                            tracker.lock().unwrap().observe(content, settings.files);
                            let needs_ready = matches!(
                                shared.lock().unwrap().state.as_str(),
                                "Starting clipboard access" | "Clipboard access unavailable"
                            );
                            if needs_ready {
                                status(&shared, "Ready; copy new content to share", None);
                            }
                        }
                        Err(error) => {
                            status(&shared, "Clipboard access unavailable", Some(error));
                            pause(&stop, 250);
                            continue;
                        }
                    }
                    let pending = tracker.lock().unwrap().pending.clone();
                    if let Some(pending) =
                        pending.filter(|_| last_attempt.elapsed() >= Duration::from_secs(1))
                    {
                        last_attempt = Instant::now();
                        status(&shared, "Sending clipboard", None);
                        let peers = addresses.lock().unwrap().clone();
                        let result = send_to(&peers, &key, &pending, &stop);
                        match result {
                            Ok(Delivery::Applied) => {
                                let mut tracker = tracker.lock().unwrap();
                                if tracker
                                    .pending
                                    .as_ref()
                                    .is_some_and(|current| current.id == pending.id)
                                {
                                    tracker.pending = None;
                                }
                                shared.lock().unwrap().sent += 1;
                                status(&shared, "Clipboard delivered", None);
                            }
                            Ok(Delivery::Superseded(clock)) => {
                                let mut tracker = tracker.lock().unwrap();
                                tracker.clock = tracker.clock.max(clock);
                                if tracker
                                    .pending
                                    .as_ref()
                                    .is_some_and(|current| current.id == pending.id)
                                {
                                    tracker.pending = None;
                                }
                                status(
                                    &shared,
                                    "Newer remote clipboard kept",
                                    Some(SUPERSEDED.into()),
                                );
                            }
                            Err(error) => {
                                status(&shared, "Clipboard delivery failed; retrying", Some(error))
                            }
                        }
                    }
                    pause(&stop, 200);
                }
            })
        };
        let receiver = {
            let (backend, stop, shared, tracker, settings) = (
                backend.clone(),
                stop.clone(),
                shared.clone(),
                tracker.clone(),
                settings.clone(),
            );
            thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, peer)) => {
                            if !addresses
                                .lock()
                                .unwrap()
                                .iter()
                                .any(|address| address.ip() == peer.ip())
                            {
                                continue;
                            }
                            if files::configure(&stream).is_err() {
                                continue;
                            }
                            status(&shared, "Receiving clipboard", None);
                            match receive(
                                &mut stream,
                                &key,
                                &backend,
                                &tracker,
                                &stop,
                                settings.files,
                                files::incoming,
                            ) {
                                Ok(()) => {
                                    let received = tracker.lock().unwrap().received;
                                    shared.lock().unwrap().received = received;
                                    status(&shared, "Remote clipboard ready to paste", None);
                                }
                                Err(error) => {
                                    status(&shared, "Clipboard receive failed", Some(error))
                                }
                            }
                        }
                        Err(_) => pause(&stop, 20),
                    }
                }
            })
        };
        Ok(Self {
            status: shared,
            backend,
            tracker,
            allow_files: settings.files,
            stop,
            workers: vec![sender, receiver],
        })
    }
    pub fn share_now(&self) -> Result<()> {
        let mut backend = self.backend.lock().unwrap();
        let content = backend
            .read()?
            .ok_or("Clipboard has no supported text or copied files")?;
        if matches!(content, Content::Files(_)) && !self.allow_files {
            return Err("Enable copied-file sharing before sending copied files".into());
        }
        let mut tracker = self.tracker.lock().unwrap();
        tracker.initialized = true;
        tracker.observed = fingerprint(&Some(content.clone()));
        tracker.clock = tracker.clock.saturating_add(1);
        let id = hex::encode(rand::random::<[u8; 16]>());
        tracker.version = (tracker.clock, id.clone());
        tracker.pending = Some(Pending {
            id,
            revision: tracker.clock,
            content,
        });
        Ok(())
    }
    pub fn copied_files(&self) -> Result<Vec<String>> {
        match self.backend.lock().unwrap().read()? {
            Some(Content::Files(paths)) => Ok(paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()),
            _ => {
                Err("No copied files are available. Copy files in your file manager first.".into())
            }
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}
fn pause(stop: &AtomicBool, ms: u64) {
    for _ in 0..ms.div_ceil(20) {
        if stop.load(Ordering::Acquire) {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
}
fn resolve(peer: &str) -> Result<Vec<SocketAddr>> {
    let ip = peer
        .parse::<std::net::Ipv4Addr>()
        .map_err(|_| "Enter the clipboard peer's IPv4 address")?;
    Ok(vec![SocketAddr::new(IpAddr::V4(ip), PORT)])
}

fn connect(addresses: &[SocketAddr], stop: &AtomicBool) -> Result<TcpStream> {
    for address in addresses {
        if stop.load(Ordering::Acquire) {
            break;
        }
        if let Ok(stream) = TcpStream::connect_timeout(address, Duration::from_secs(1)) {
            files::configure(&stream)?;
            return Ok(stream);
        }
    }
    Err(format!(
        "Cannot reach clipboard peer on TCP {PORT}. Check both apps, peer addresses, and firewall."
    ))
}
fn send_to(
    addresses: &[SocketAddr],
    key: &str,
    pending: &Pending,
    stop: &AtomicBool,
) -> Result<Delivery> {
    let mut stream = connect(addresses, stop)?;
    send(&mut stream, key, pending, stop)
}
fn send(
    stream: &mut TcpStream,
    key: &str,
    pending: &Pending,
    stop: &AtomicBool,
) -> Result<Delivery> {
    let hello = files::read_message(stream, &files::cipher(key)?)?;
    let challenge = hello["challenge"]
        .as_str()
        .ok_or("Missing clipboard challenge")?;
    let encryption = session_cipher(key, challenge)?;
    let (kind, size) = match &pending.content {
        Content::Text(text) => ("text", text.len()),
        Content::Files(paths) => ("files", paths.len()),
    };
    if kind == "text" && size > MAX_TEXT {
        return Err("Clipboard text exceeds 1 MiB".into());
    }
    if kind == "files" && !(1..=16).contains(&size) {
        return Err("Copy between 1 and 16 regular files".into());
    }
    files::message(
        stream,
        &encryption,
        json!({"protocol":1,"challenge":challenge,"id":pending.id,"revision":pending.revision,"kind":kind,"size":size}),
    )?;
    let reply = files::read_message(stream, &encryption)?;
    if reply["superseded"] == true {
        return Ok(Delivery::Superseded(
            reply["clock"].as_u64().unwrap_or(pending.revision),
        ));
    }
    if reply["applied"] == true {
        return Ok(Delivery::Applied);
    }
    if reply["ready"] != true {
        return Err("Peer rejected clipboard sharing; enable it on both computers".into());
    }
    match &pending.content {
        Content::Text(text) => {
            for chunk in text.as_bytes().chunks(65536) {
                if stop.load(Ordering::Acquire) {
                    return Err("Clipboard sharing stopped".into());
                }
                files::write_frame(stream, &encryption, chunk)?;
            }
        }
        Content::Files(paths) => {
            let mut total = 0;
            for path in paths {
                let mut file = File::open(path).map_err(|_| "Cannot open copied file")?;
                let metadata = file.metadata().map_err(|_| "Cannot inspect copied file")?;
                total += metadata.len();
                if !metadata.is_file() || total > MAX_FILES {
                    return Err(
                        "Copy regular files totaling at most 1 GiB; folders are not supported"
                            .into(),
                    );
                }
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or("Invalid copied file name")?;
                let hash = files::digest(&mut file, || stop.load(Ordering::Acquire))?;
                files::message(
                    stream,
                    &encryption,
                    json!({"name":name,"size":metadata.len(),"sha256":hash}),
                )?;
                let ready = files::read_message(stream, &encryption)?;
                let mut offset = ready["offset"]
                    .as_u64()
                    .filter(|offset| *offset <= metadata.len())
                    .ok_or("Peer rejected copied file")?;
                file.seek(SeekFrom::Start(offset))
                    .map_err(|_| "Cannot resume copied file")?;
                let mut chunk = [0; 65536];
                while offset < metadata.len() {
                    if stop.load(Ordering::Acquire) {
                        return Err("Clipboard sharing stopped".into());
                    }
                    let count = file
                        .read(&mut chunk)
                        .map_err(|_| "Cannot read copied file")?;
                    if count == 0 || offset + count as u64 > metadata.len() {
                        return Err("Copied file changed during transfer".into());
                    }
                    let mut payload = offset.to_be_bytes().to_vec();
                    payload.extend_from_slice(&chunk[..count]);
                    files::write_frame(stream, &encryption, &payload)?;
                    offset += count as u64;
                    if files::read_message(stream, &encryption)?["offset"].as_u64() != Some(offset)
                    {
                        return Err("Invalid copied file acknowledgment".into());
                    }
                }
                if files::read_message(stream, &encryption)?["complete"] != true {
                    return Err("Copied file failed integrity verification".into());
                }
            }
        }
    }
    let applied = files::read_message(stream, &encryption)?;
    if applied["superseded"] == true {
        return Ok(Delivery::Superseded(
            applied["clock"].as_u64().unwrap_or(pending.revision),
        ));
    }
    if applied["applied"] != true {
        return Err("Remote clipboard was not updated".into());
    }
    Ok(Delivery::Applied)
}
fn receive(
    stream: &mut TcpStream,
    key: &str,
    backend: &Backend,
    tracker: &Mutex<State>,
    stop: &AtomicBool,
    allow_files: bool,
    download: impl FnOnce() -> Result<PathBuf>,
) -> Result<()> {
    let challenge = hex::encode(rand::random::<[u8; 32]>());
    files::message(stream, &files::cipher(key)?, json!({"challenge":challenge}))?;
    let encryption = session_cipher(key, &challenge)?;
    let header = files::read_message(stream, &encryption)?;
    if header["challenge"] != challenge || header["protocol"] != 1 {
        return Err("Invalid clipboard session".into());
    }
    let id = header["id"]
        .as_str()
        .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("Invalid clipboard identifier")?;
    if tracker
        .lock()
        .unwrap()
        .applied
        .iter()
        .any(|applied| applied == id)
    {
        return files::message(stream, &encryption, json!({"applied":true}));
    }
    let revision = header["revision"]
        .as_u64()
        .filter(|revision| *revision > 0 && *revision < u64::MAX)
        .ok_or("Invalid clipboard revision")?;
    if tracker
        .lock()
        .unwrap()
        .rejected
        .iter()
        .any(|rejected| rejected == id)
    {
        files::message(
            stream,
            &encryption,
            json!({"superseded":true,"clock":tracker.lock().unwrap().clock}),
        )?;
        return Err(SUPERSEDED.into());
    }
    let size = header["size"].as_u64().ok_or("Invalid clipboard size")?;
    let kind = header["kind"].as_str().ok_or("Invalid clipboard format")?;
    if !matches!(kind, "text" | "files")
        || (kind == "text" && size > MAX_TEXT as u64)
        || (kind == "files" && (!allow_files || !(1..=16).contains(&size)))
    {
        return Err("Clipboard format disabled or exceeds limit".into());
    }
    let before = {
        let mut backend = backend.lock().unwrap();
        let content = backend.read()?;
        let before = fingerprint(&content);
        let mut state = tracker.lock().unwrap();
        // Capture a local copy even if it arrived between polling ticks.
        state.observe(content, allow_files);
        state.clock = state.clock.max(revision);
        if (revision, id.to_owned()) <= state.version {
            files::message(
                stream,
                &encryption,
                json!({"superseded":true,"clock":state.clock}),
            )?;
            return Err(SUPERSEDED.into());
        }
        before
    };
    files::message(stream, &encryption, json!({"ready":true}))?;
    let content = if kind == "text" {
        let mut text = Vec::new();
        while text.len() < size as usize {
            if stop.load(Ordering::Acquire) {
                return Err("Clipboard sharing stopped".into());
            }
            let chunk = files::read_frame(stream, &encryption)?;
            if chunk.is_empty() || text.len() + chunk.len() > size as usize {
                return Err("Invalid clipboard text length".into());
            }
            text.extend_from_slice(&chunk);
        }
        Content::Text(String::from_utf8(text).map_err(|_| "Invalid clipboard text encoding")?)
    } else {
        let parent = download()?.join("Clipboard");
        std::fs::create_dir_all(&parent).map_err(|_| "Cannot create clipboard download folder")?;
        if std::fs::symlink_metadata(&parent)
            .map_err(|_| "Cannot inspect clipboard download folder")?
            .file_type()
            .is_symlink()
        {
            return Err("Clipboard download folder cannot be a symlink".into());
        }
        let folder = parent.join(id);
        if !folder.exists() {
            std::fs::create_dir(&folder).map_err(|_| "Cannot create clipboard batch folder")?;
        }
        if std::fs::symlink_metadata(&folder)
            .map_err(|_| "Cannot inspect clipboard batch")?
            .file_type()
            .is_symlink()
        {
            return Err("Invalid clipboard batch folder".into());
        }
        let transfers = Mutex::new(Vec::new());
        let mut paths = Vec::new();
        let mut total = 0;
        for _ in 0..size {
            let file = files::read_message(stream, &encryption)?;
            total += file["size"]
                .as_u64()
                .filter(|size| *size <= MAX_FILES)
                .ok_or("Invalid clipboard file size")?;
            if total > MAX_FILES {
                return Err("Copied files exceed 1 GiB".into());
            }
            // Validate names and digests and verify SHA-256 before publishing.
            files::receive_payload(stream, &encryption, stop, &transfers, &folder, file.clone())?;
            let path = folder.join(file["name"].as_str().ok_or("Invalid clipboard file name")?);
            if paths.contains(&path) {
                return Err("Copied files have duplicate names".into());
            }
            paths.push(path);
        }
        Content::Files(paths)
    };
    let mut backend = backend.lock().unwrap();
    if fingerprint(&backend.read()?) != before
        || (revision, id.to_owned()) < tracker.lock().unwrap().version
    {
        let mut tracker = tracker.lock().unwrap();
        tracker.rejected.push_back(id.into());
        if tracker.rejected.len() > 64 {
            tracker.rejected.pop_front();
        }
        files::message(
            stream,
            &encryption,
            json!({"superseded":true,"clock":tracker.clock}),
        )?;
        return Err(SUPERSEDED.into());
    }
    if stop.load(Ordering::Acquire) {
        return Err("Clipboard sharing stopped".into());
    }
    backend.write(&content)?;
    tracker
        .lock()
        .unwrap()
        .applied(id.into(), revision, content);
    files::message(stream, &encryption, json!({"applied":true}))
}

/// Persistent access for an explicit paste action; keeps a portal permission
/// request alive so a slow human approval cannot time out on the UI thread.
pub struct Reader(Box<dyn Access>);
impl Reader {
    pub fn new() -> Result<Self> {
        access::open(false).map(Self)
    }
    pub fn files(&mut self) -> Result<Vec<String>> {
        self.0.read_files().map(|paths| {
            paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Clone)]
    struct Fake {
        content: Arc<Mutex<Option<Content>>>,
        writes: Arc<Mutex<u32>>,
        fail_write: bool,
        change_on_read: Option<Content>,
        reads: u32,
    }
    impl Fake {
        fn new() -> Self {
            Self {
                content: Arc::default(),
                writes: Arc::default(),
                fail_write: false,
                change_on_read: None,
                reads: 0,
            }
        }
        fn backend(&self) -> Backend {
            Arc::new(Mutex::new(Box::new(self.clone())))
        }
    }
    impl Access for Fake {
        fn read(&mut self) -> Result<Option<Content>> {
            self.reads += 1;
            if self.reads == 2 {
                if let Some(content) = &self.change_on_read {
                    *self.content.lock().unwrap() = Some(content.clone());
                }
            }
            Ok(self.content.lock().unwrap().clone())
        }
        fn write(&mut self, content: &Content) -> Result<()> {
            if self.fail_write {
                return Err("Generated access failure".into());
            }
            *self.content.lock().unwrap() = Some(content.clone());
            *self.writes.lock().unwrap() += 1;
            Ok(())
        }
    }
    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "precy-clipboard-test-{}",
                hex::encode(rand::random::<[u8; 16]>())
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn pending(content: Content) -> Pending {
        Pending {
            id: hex::encode(rand::random::<[u8; 16]>()),
            revision: 1,
            content,
        }
    }
    fn exchange(
        pending: &Pending,
        fake: &Fake,
        tracker: Arc<Mutex<State>>,
        allow_files: bool,
        receiver_key: &str,
        sender_key: &str,
        folder: &Folder,
    ) -> (Result<Delivery>, Result<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (backend, key, folder) = (fake.backend(), receiver_key.to_owned(), folder.0.clone());
        let receiver = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            files::configure(&stream).unwrap();
            receive(
                &mut stream,
                &key,
                &backend,
                &tracker,
                &AtomicBool::new(false),
                allow_files,
                || Ok(folder),
            )
        });
        let mut stream = TcpStream::connect(address).unwrap();
        files::configure(&stream).unwrap();
        let result = send(&mut stream, sender_key, pending, &AtomicBool::new(false));
        drop(stream);
        (result, receiver.join().unwrap())
    }
    fn key() -> String {
        hex::encode(rand::random::<[u8; 32]>())
    }
    #[test]
    fn text_unicode_empty_and_multiframe_round_trip() {
        let key = key();
        let folder = Folder::new();
        for text in [
            "".into(),
            "Hello\r\n✓ 中文 🦀\t\"quoted\"".into(),
            "🦀".repeat(MAX_TEXT / 4),
        ] {
            let fake = Fake::new();
            let pending = pending(Content::Text(text));
            let (sent, received) =
                exchange(&pending, &fake, Arc::default(), true, &key, &key, &folder);
            assert!(sent.is_ok(), "{sent:?}");
            assert!(received.is_ok(), "{received:?}");
            assert_eq!(*fake.content.lock().unwrap(), Some(pending.content));
            assert_eq!(*fake.writes.lock().unwrap(), 1);
        }
    }
    #[test]
    fn wrong_key_and_failed_local_write_never_acknowledge_success() {
        let key = key();
        let folder = Folder::new();
        let mut fake = Fake::new();
        let pending = pending(Content::Text("synthetic fixture".into()));
        let (sent, received) = exchange(
            &pending,
            &fake,
            Arc::default(),
            true,
            &key,
            &hex::encode([91; 32]),
            &folder,
        );
        assert!(sent.is_err());
        assert!(received.is_err());
        assert_eq!(*fake.writes.lock().unwrap(), 0);
        fake.fail_write = true;
        let (sent, received) = exchange(&pending, &fake, Arc::default(), true, &key, &key, &folder);
        assert!(sent.is_err());
        assert!(received.is_err());
        assert_eq!(*fake.writes.lock().unwrap(), 0);
    }
    #[test]
    fn duplicate_retry_is_acknowledged_without_overwriting_a_new_local_copy() {
        let key = key();
        let folder = Folder::new();
        let fake = Fake::new();
        let tracker = Arc::default();
        let pending = pending(Content::Text("first copy".into()));
        let (sent, received) = exchange(
            &pending,
            &fake,
            Arc::clone(&tracker),
            true,
            &key,
            &key,
            &folder,
        );
        assert!(sent.is_ok() && received.is_ok());
        *fake.content.lock().unwrap() = Some(Content::Text("newer local copy".into()));
        let (sent, received) = exchange(&pending, &fake, tracker, true, &key, &key, &folder);
        assert!(sent.is_ok() && received.is_ok());
        assert_eq!(*fake.writes.lock().unwrap(), 1);
        assert_eq!(
            *fake.content.lock().unwrap(),
            Some(Content::Text("newer local copy".into()))
        );
    }
    #[test]
    fn a_local_copy_during_transfer_wins() {
        let key = key();
        let folder = Folder::new();
        let mut fake = Fake::new();
        fake.change_on_read = Some(Content::Text("local change".into()));
        let (sent, received) = exchange(
            &pending(Content::Text("remote".into())),
            &fake,
            Arc::default(),
            true,
            &key,
            &key,
            &folder,
        );
        assert!(matches!(sent, Ok(Delivery::Superseded(_))) && received.is_err());
        assert_eq!(*fake.writes.lock().unwrap(), 0);
        assert_eq!(
            *fake.content.lock().unwrap(),
            Some(Content::Text("local change".into()))
        );
    }
    #[test]
    fn file_clipboard_transfers_bytes_before_publishing_local_paths() {
        let key = key();
        let folder = Folder::new();
        let fake = Fake::new();
        let source = folder.0.join("fixture ✓ with spaces.bin");
        let bytes = vec![0x5a; 180_001];
        std::fs::write(&source, &bytes).unwrap();
        let pending = pending(Content::Files(vec![source.clone()]));
        let (sent, received) = exchange(&pending, &fake, Arc::default(), true, &key, &key, &folder);
        assert!(sent.is_ok(), "{sent:?}");
        assert!(received.is_ok(), "{received:?}");
        let Some(Content::Files(paths)) = fake.content.lock().unwrap().clone() else {
            panic!("Files not published")
        };
        assert_eq!(paths.len(), 1);
        assert_ne!(paths[0], source);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), bytes);
        assert_eq!(*fake.writes.lock().unwrap(), 1);
    }
    #[test]
    fn disabled_files_and_oversized_text_do_not_change_clipboard() {
        let key = key();
        let folder = Folder::new();
        let fake = Fake::new();
        for content in [
            Content::Files(vec![folder.0.join("not read")]),
            Content::Text("x".repeat(MAX_TEXT + 1)),
        ] {
            let (sent, received) = exchange(
                &pending(content),
                &fake,
                Arc::default(),
                false,
                &key,
                &key,
                &folder,
            );
            assert!(sent.is_err() && received.is_err());
            assert_eq!(*fake.writes.lock().unwrap(), 0);
        }
    }
    #[test]
    fn interrupted_file_clipboard_resumes_without_publishing_partial_files() {
        let key = key();
        let folder = Folder::new();
        let fake = Fake::new();
        let source = folder.0.join("resumable.bin");
        let bytes = vec![0xa3; 200_003];
        std::fs::write(&source, &bytes).unwrap();
        let pending = pending(Content::Files(vec![source.clone()]));
        let batch = folder.0.join("Clipboard").join(&pending.id);
        std::fs::create_dir_all(&batch).unwrap();
        let hash = hex::encode(Sha256::digest(&bytes));
        std::fs::write(batch.join(format!(".precy-part-{hash}")), &bytes[..65536]).unwrap();
        assert_eq!(*fake.writes.lock().unwrap(), 0);
        let (sent, received) = exchange(&pending, &fake, Arc::default(), true, &key, &key, &folder);
        assert!(sent.is_ok() && received.is_ok());
        assert_eq!(std::fs::read(batch.join("resumable.bin")).unwrap(), bytes);
        assert!(!batch.join(format!(".precy-part-{hash}")).exists());
        assert_eq!(std::fs::read(source).unwrap(), bytes);
        assert_eq!(*fake.writes.lock().unwrap(), 1);
    }
    #[test]
    fn malformed_text_and_replayed_session_are_rejected() {
        for scenario in [
            "overshoot",
            "invalid_utf8",
            "replayed_session",
            "unsupported_format",
            "truncated",
        ] {
            let fake = Fake::new();
            let backend = fake.backend();
            let folder = Folder::new();
            let download = folder.0.clone();
            let key = key();
            let receiver_key = key.clone();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let address = listener.local_addr().unwrap();
            let receiver = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                files::configure(&stream).unwrap();
                receive(
                    &mut stream,
                    &receiver_key,
                    &backend,
                    &Mutex::new(State::default()),
                    &AtomicBool::new(false),
                    true,
                    || Ok(download),
                )
            });
            let mut stream = TcpStream::connect(address).unwrap();
            files::configure(&stream).unwrap();
            let hello = files::read_message(&mut stream, &files::cipher(&key).unwrap()).unwrap();
            let challenge = hello["challenge"].as_str().unwrap();
            let encryption = session_cipher(
                &key,
                if scenario == "replayed_session" {
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                } else {
                    challenge
                },
            )
            .unwrap();
            files::message(&mut stream, &encryption, json!({"protocol":1,"challenge":challenge,"id":"0123456789abcdef0123456789abcdef","revision":1,"kind":if scenario == "unsupported_format" { "html" } else { "text" },"size":1})).unwrap();
            if !matches!(scenario, "replayed_session" | "unsupported_format") {
                assert_eq!(
                    files::read_message(&mut stream, &encryption).unwrap()["ready"],
                    true
                );
                match scenario {
                    "overshoot" => files::write_frame(&mut stream, &encryption, b"ab").unwrap(),
                    "invalid_utf8" => files::write_frame(&mut stream, &encryption, &[255]).unwrap(),
                    _ => {}
                }
            }
            drop(stream);
            assert!(receiver.join().unwrap().is_err(), "{scenario}");
            assert_eq!(*fake.writes.lock().unwrap(), 0, "{scenario}");
        }
    }
    #[test]
    fn a_conflicting_transfer_cannot_overwrite_the_new_copy_on_retry() {
        let key = key();
        let folder = Folder::new();
        let mut fake = Fake::new();
        fake.change_on_read = Some(Content::Text("new local copy".into()));
        let pending = pending(Content::Text("older remote copy".into()));
        let tracker = Arc::default();
        for _ in 0..2 {
            let (sent, received) = exchange(
                &pending,
                &fake,
                Arc::clone(&tracker),
                true,
                &key,
                &key,
                &folder,
            );
            assert!(matches!(sent, Ok(Delivery::Superseded(_))));
            assert!(received.is_err());
        }
        assert_eq!(*fake.writes.lock().unwrap(), 0);
        assert_eq!(
            *fake.content.lock().unwrap(),
            Some(Content::Text("new local copy".into()))
        );
    }
    #[test]
    fn concurrent_copies_choose_the_same_winner_on_both_computers() {
        let key = key();
        let folder = Folder::new();
        let low = Pending {
            id: "11111111111111111111111111111111".into(),
            revision: 1,
            content: Content::Text("copy A".into()),
        };
        let high = Pending {
            id: "22222222222222222222222222222222".into(),
            revision: 1,
            content: Content::Text("copy B".into()),
        };
        let a = Fake::new();
        *a.content.lock().unwrap() = Some(low.content.clone());
        let b = Fake::new();
        *b.content.lock().unwrap() = Some(high.content.clone());
        let state_a = Arc::new(Mutex::new(State {
            initialized: true,
            clock: 1,
            version: (1, low.id.clone()),
            observed: fingerprint(&Some(low.content.clone())),
            pending: Some(low.clone()),
            ..Default::default()
        }));
        let state_b = Arc::new(Mutex::new(State {
            initialized: true,
            clock: 1,
            version: (1, high.id.clone()),
            observed: fingerprint(&Some(high.content.clone())),
            pending: Some(high.clone()),
            ..Default::default()
        }));
        let (sent, _) = exchange(&low, &b, state_b, true, &key, &key, &folder);
        assert_eq!(sent.unwrap(), Delivery::Superseded(1));
        let (sent, received) = exchange(&high, &a, state_a.clone(), true, &key, &key, &folder);
        assert_eq!(sent.unwrap(), Delivery::Applied);
        assert!(received.is_ok());
        assert_eq!(*a.content.lock().unwrap(), *b.content.lock().unwrap());
        let mut state = state_a.lock().unwrap();
        state.observe(Some(Content::Text("next copy".into())), true);
        assert_eq!(state.pending.as_ref().unwrap().revision, 2);
    }
    #[test]
    fn a_local_copy_between_polling_ticks_is_not_lost() {
        let key = key();
        let folder = Folder::new();
        let fake = Fake::new();
        *fake.content.lock().unwrap() = Some(Content::Text("new local copy".into()));
        let state = Arc::new(Mutex::new(State {
            initialized: true,
            clock: 1,
            version: (1, "old".into()),
            observed: fingerprint(&None),
            ..Default::default()
        }));
        let old_remote = Pending {
            id: "11111111111111111111111111111111".into(),
            revision: 1,
            content: Content::Text("old remote copy".into()),
        };
        let (sent, received) =
            exchange(&old_remote, &fake, state.clone(), true, &key, &key, &folder);
        assert_eq!(sent.unwrap(), Delivery::Superseded(2));
        assert!(received.is_err());
        assert_eq!(*fake.writes.lock().unwrap(), 0);
        assert!(state.lock().unwrap().pending.is_some());
    }
    #[test]
    fn initial_clipboard_is_not_sent_and_remote_updates_do_not_echo() {
        let mut state = State::default();
        state.observe(Some(Content::Text("existing".into())), true);
        assert!(state.pending.is_none());
        state.observe(Some(Content::Text("new copy".into())), true);
        assert!(state.pending.is_some());
        let remote = Content::Text("received".into());
        state.applied("fixture".into(), 10, remote.clone());
        state.observe(Some(remote), true);
        assert!(state.pending.is_none());
        state.observe(
            Some(Content::Files(vec![PathBuf::from("/tmp/synthetic")])),
            false,
        );
        assert!(state.pending.is_none());
        state.observe(None, false);
        assert!(state.pending.is_none());
        state.observe(Some(Content::Text("".into())), false);
        assert!(state.pending.is_some());
    }
}
