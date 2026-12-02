use chacha20poly1305::{
    aead::{Aead, KeyInit},
    XChaCha20Poly1305,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    net::{TcpListener, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

const LIMIT: u64 = 1024 * 1024 * 1024;
const FRAME: usize = 70 * 1024;
pub const PORT: u16 = 42428;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, serde::Serialize)]
pub struct Transfer {
    pub id: String,
    pub name: String,
    pub direction: String,
    pub bytes: u64,
    pub total: u64,
    pub state: String,
    pub error: Option<String>,
}

pub struct Service {
    pub transfers: Arc<Mutex<Vec<Transfer>>>,
    stop: Arc<AtomicBool>,
    workers: Vec<(String, Arc<AtomicBool>, thread::JoinHandle<()>)>,
    listener: Option<thread::JoinHandle<()>>,
    key: String,
}

pub(crate) fn cipher(key: &str) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(&hex::decode(key).map_err(|_| "Invalid pairing key")?)
        .map_err(|_| "Invalid pairing key".into())
}

fn session_cipher(key: &str, challenge: &str) -> Result<XChaCha20Poly1305> {
    let key = hex::decode(key).map_err(|_| "Invalid pairing key")?;
    let challenge = hex::decode(challenge).map_err(|_| "Invalid session challenge")?;
    if challenge.len() != 32 {
        return Err("Invalid session challenge".into());
    }
    let derivation = hkdf::Hkdf::<Sha256>::new(Some(&challenge), &key);
    let mut session = [0; 32];
    derivation
        .expand(b"Precy encrypted file session v1", &mut session)
        .map_err(|_| "Session key derivation failed")?;
    XChaCha20Poly1305::new_from_slice(&session).map_err(|_| "Invalid session key".into())
}

pub(crate) fn write_frame(
    stream: &mut TcpStream,
    cipher: &XChaCha20Poly1305,
    bytes: &[u8],
) -> Result<()> {
    if bytes.len() > FRAME {
        return Err("Transfer frame exceeds limit".into());
    }
    let nonce = rand::random::<[u8; 24]>();
    let encrypted = cipher
        .encrypt((&nonce).into(), bytes)
        .map_err(|_| "Encryption failed")?;
    let size = (encrypted.len() + 24) as u32;
    stream
        .write_all(&size.to_be_bytes())
        .and_then(|_| stream.write_all(&nonce))
        .and_then(|_| stream.write_all(&encrypted))
        .map_err(|e| e.to_string())
}

pub(crate) fn read_frame(stream: &mut TcpStream, cipher: &XChaCha20Poly1305) -> Result<Vec<u8>> {
    let mut size = [0; 4];
    stream.read_exact(&mut size).map_err(|e| e.to_string())?;
    let size = u32::from_be_bytes(size) as usize;
    if !(40..=FRAME + 40).contains(&size) {
        return Err("Invalid encrypted frame length".into());
    }
    let mut frame = vec![0; size];
    stream.read_exact(&mut frame).map_err(|e| e.to_string())?;
    cipher
        .decrypt((&frame[..24]).into(), &frame[24..])
        .map_err(|_| {
            "Channel authentication failed. Check the pairing key on both computers.".into()
        })
}

pub(crate) fn message(
    stream: &mut TcpStream,
    cipher: &XChaCha20Poly1305,
    value: Value,
) -> Result<()> {
    write_frame(
        stream,
        cipher,
        &serde_json::to_vec(&value).map_err(|e| e.to_string())?,
    )
}

pub(crate) fn read_message(stream: &mut TcpStream, cipher: &XChaCha20Poly1305) -> Result<Value> {
    serde_json::from_slice(&read_frame(stream, cipher)?)
        .map_err(|_| "Invalid file protocol message".into())
}

pub(crate) fn configure(stream: &TcpStream) -> Result<()> {
    // Accepted sockets inherit nonblocking mode on macOS.
    stream
        .set_nonblocking(false)
        .map_err(|error| error.to_string())?;
    stream
        .set_nodelay(true)
        .map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .and_then(|_| stream.set_write_timeout(Some(Duration::from_secs(2))))
        .map_err(|e| e.to_string())
}

pub(crate) fn incoming() -> Result<PathBuf> {
    let user = directories::UserDirs::new().ok_or("Cannot find Downloads folder")?;
    let folder = user.download_dir().unwrap_or(user.home_dir()).join("Precy");
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    Ok(folder)
}

pub fn received_files() -> Result<Vec<Value>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(incoming()?).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(".precy-part-")
            || !entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_file()
        {
            continue;
        }
        let metadata = entry.metadata().map_err(|error| error.to_string())?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_secs());
        files.push(json!({"name":name,"bytes":metadata.len(),"modified":modified}));
    }
    files.sort_by_key(|entry| std::cmp::Reverse(entry["modified"].as_u64().unwrap_or(0)));
    files.truncate(100);
    Ok(files)
}

pub fn open_received_folder() -> Result<()> {
    let folder = incoming()?;
    #[cfg(target_os = "linux")]
    let mut command = std::process::Command::new("xdg-open");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = std::process::Command::new("explorer");
    command
        .arg(folder)
        .spawn()
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(crate) fn digest(file: &mut File, cancelled: impl Fn() -> bool) -> Result<String> {
    let mut hash = Sha256::new();
    let mut chunk = [0; 65536];
    loop {
        if cancelled() {
            return Err("Transfer cancelled".into());
        }
        let count = file.read(&mut chunk).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        hash.update(&chunk[..count]);
    }
    file.rewind().map_err(|e| e.to_string())?;
    Ok(hex::encode(hash.finalize()))
}

fn update(
    transfers: &Mutex<Vec<Transfer>>,
    id: &str,
    bytes: u64,
    state: &str,
    error: Option<String>,
) {
    if state == "complete" || state == "interrupted" {
        crate::diagnostics::event("file.state", json!({"state":state,"bytes":bytes}));
    }
    if let Some(item) = transfers
        .lock()
        .unwrap()
        .iter_mut()
        .find(|item| item.id == id)
    {
        item.bytes = bytes;
        if item.state != "cancelling" || state != "transferring" {
            item.state = state.into();
        }
        item.error = error;
    }
}

fn record(transfers: &Mutex<Vec<Transfer>>, transfer: Transfer) {
    let mut list = transfers.lock().unwrap();
    if list.len() >= 100 {
        if let Some(index) = list.iter().position(|item| item.state != "transferring") {
            list.remove(index);
        }
    }
    list.push(transfer);
}

impl Service {
    pub fn start(key: String) -> Result<Self> {
        let encryption = cipher(&key)?;
        let socket = TcpListener::bind(("0.0.0.0", PORT)).map_err(|e| e.to_string())?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        let transfers: Arc<Mutex<Vec<Transfer>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let receiving = transfers.clone();
        let receiver_key = key.clone();
        let listener = thread::spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                match socket.accept() {
                    Ok((mut stream, _)) => {
                        if configure(&stream).is_ok() {
                            if let Ok(folder) = incoming() {
                                if receive(
                                    &mut stream,
                                    &encryption,
                                    &stopping,
                                    &receiving,
                                    &folder,
                                    &receiver_key,
                                )
                                .is_err()
                                {
                                    crate::diagnostics::event("file.receive_failed", json!({}));
                                }
                            }
                        }
                    }
                    Err(_) => thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        Ok(Self {
            transfers,
            stop,
            workers: Vec::new(),
            listener: Some(listener),
            key,
        })
    }

    pub fn send(&mut self, path: PathBuf, host: String) -> Result<String> {
        self.workers.retain(|(_, _, worker)| !worker.is_finished());
        if self.workers.len() >= 4 {
            return Err("Four transfers are already running".into());
        }
        let mut file = File::open(&path).map_err(|e| e.to_string())?;
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > LIMIT {
            return Err("Select a regular file of at most 1 GiB".into());
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("Invalid file name")?
            .to_string();
        let id = hex::encode(rand::random::<[u8; 16]>());
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let transfers = self.transfers.clone();
        let encryption = cipher(&self.key)?;
        let pairing_key = self.key.clone();
        record(
            &transfers,
            Transfer {
                id: id.clone(),
                name: name.clone(),
                direction: "send".into(),
                bytes: 0,
                total: metadata.len(),
                state: "preparing".into(),
                error: None,
            },
        );
        let job = id.clone();
        let worker = thread::spawn(move || {
            let result = (|| {
                let hash = digest(&mut file, || cancelled.load(Ordering::Acquire))?;
                if cancelled.load(Ordering::Acquire) {
                    return Err("Cancelled".into());
                }
                let address = if let Ok(address) = host.parse::<std::net::SocketAddr>() {
                    address
                } else {
                    (host.as_str(), PORT)
                        .to_socket_addrs()
                        .map_err(|e| e.to_string())?
                        .find(|address| address.is_ipv4())
                        .ok_or("No IPv4 address found")?
                };
                let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
                    .map_err(|e| e.to_string())?;
                configure(&stream)?;
                let hello = read_message(&mut stream, &encryption)?;
                let challenge = hello["challenge"]
                    .as_str()
                    .ok_or("Missing file-channel challenge")?;
                message(
                    &mut stream,
                    &encryption,
                    json!({"challenge":challenge,"name":name,"size":metadata.len(),"sha256":hash}),
                )?;
                let encryption = session_cipher(&pairing_key, challenge)?;
                let ready = read_message(&mut stream, &encryption)?;
                if let Some(error) = ready["error"].as_str() {
                    return Err(error.into());
                }
                let mut offset = ready["offset"]
                    .as_u64()
                    .ok_or("Receiver rejected the file")?;
                if offset > metadata.len() {
                    return Err("Invalid resume offset".into());
                }
                update(&transfers, &job, offset, "transferring", None);
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| e.to_string())?;
                let mut chunk = [0; 65536];
                while offset < metadata.len() {
                    if cancelled.load(Ordering::Acquire) {
                        return Err("Cancelled".into());
                    }
                    let count = file.read(&mut chunk).map_err(|e| e.to_string())?;
                    if count == 0 {
                        return Err("Source file changed during transfer".into());
                    }
                    let mut payload = offset.to_be_bytes().to_vec();
                    payload.extend_from_slice(&chunk[..count]);
                    write_frame(&mut stream, &encryption, &payload)?;
                    let reply = read_message(&mut stream, &encryption)?;
                    offset += count as u64;
                    if reply["offset"].as_u64() != Some(offset) {
                        return Err("Invalid transfer acknowledgement".into());
                    }
                    update(&transfers, &job, offset, "transferring", None);
                }
                let done = read_message(&mut stream, &encryption)?;
                if let Some(error) = done["error"].as_str() {
                    return Err(error.into());
                }
                if done["complete"] != true {
                    return Err("File integrity verification failed".into());
                }
                Ok(())
            })();
            match result {
                Ok(()) => update(&transfers, &job, metadata.len(), "complete", None),
                Err(error) => {
                    let bytes = transfers
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|transfer| transfer.id == job)
                        .map_or(0, |transfer| transfer.bytes);
                    update(&transfers, &job, bytes, "interrupted", Some(error));
                }
            }
        });
        self.workers.push((id.clone(), cancel, worker));
        Ok(id)
    }

    pub fn cancel(&self, id: &str) -> Result<()> {
        if let Some((_, cancel, _)) = self.workers.iter().find(|(job, _, _)| job == id) {
            cancel.store(true, Ordering::Release);
            return Ok(());
        }
        let mut transfers = self.transfers.lock().unwrap();
        if let Some(transfer) = transfers.iter_mut().find(|transfer| {
            transfer.id == id && matches!(transfer.state.as_str(), "transferring" | "verifying")
        }) {
            transfer.state = "cancelling".into();
            return Ok(());
        }
        Err("No active transfer with that ID".into())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for (_, cancel, _) in &self.workers {
            cancel.store(true, Ordering::Release);
        }
        for (_, _, worker) in self.workers.drain(..) {
            let _ = worker.join();
        }
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

fn receive(
    stream: &mut TcpStream,
    encryption: &XChaCha20Poly1305,
    stop: &AtomicBool,
    transfers: &Mutex<Vec<Transfer>>,
    folder: &Path,
    pairing_key: &str,
) -> Result<()> {
    let challenge = hex::encode(rand::random::<[u8; 32]>());
    message(stream, encryption, json!({"challenge":challenge}))?;
    let header = read_message(stream, encryption)?;
    if header["challenge"] != challenge {
        return Err("Invalid receiver challenge".into());
    }
    let session = session_cipher(pairing_key, &challenge)?;
    let result = receive_payload(stream, &session, stop, transfers, folder, header);
    if let Err(error) = &result {
        let _ = message(stream, &session, json!({"error":error}));
    }
    result
}

pub(crate) fn receive_payload(
    stream: &mut TcpStream,
    encryption: &XChaCha20Poly1305,
    stop: &AtomicBool,
    transfers: &Mutex<Vec<Transfer>>,
    folder: &Path,
    header: Value,
) -> Result<()> {
    let name = header["name"].as_str().ok_or("Missing file name")?;
    if name.is_empty()
        || name.len() > 200
        || name.starts_with(".precy-part-")
        || name.contains(['/', '\\', ':'])
        || Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name)
    {
        return Err("Unsafe file name".into());
    }
    let total = header["size"]
        .as_u64()
        .filter(|size| *size <= LIMIT)
        .ok_or("File exceeds receiver limit")?;
    let hash = header["sha256"]
        .as_str()
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("Invalid digest")?;
    let destination = folder.join(name);
    if destination.exists() {
        if fs::symlink_metadata(&destination)
            .map_err(|e| e.to_string())?
            .is_file()
        {
            let mut existing = File::open(&destination).map_err(|e| e.to_string())?;
            if existing.metadata().map_err(|e| e.to_string())?.len() == total
                && digest(&mut existing, || stop.load(Ordering::Acquire))? == hash.to_lowercase()
            {
                message(stream, encryption, json!({"offset":total}))?;
                return message(stream, encryption, json!({"complete":true}));
            }
        }
        return Err("A different file with that name already exists".into());
    }
    let part = folder.join(format!(".precy-part-{}", hash.to_lowercase()));
    let mut output = if part.exists() {
        if fs::symlink_metadata(&part)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("Invalid partial file".into());
        }
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(&part)
            .map_err(|e| e.to_string())?
    } else {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&part).map_err(|e| e.to_string())?
    };
    let mut offset = output.metadata().map_err(|e| e.to_string())?.len();
    if offset > total {
        return Err("Partial file exceeds announced size".into());
    }
    output
        .seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    let id = hex::encode(rand::random::<[u8; 16]>());
    record(
        transfers,
        Transfer {
            id: id.clone(),
            name: name.into(),
            direction: "receive".into(),
            bytes: offset,
            total,
            state: "transferring".into(),
            error: None,
        },
    );
    let result: Result<()> = (|| {
        message(stream, encryption, json!({"offset":offset}))?;
        while offset < total {
            if stop.load(Ordering::Acquire)
                || transfers
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|transfer| transfer.id == id && transfer.state == "cancelling")
            {
                return Err("Transfer cancelled".into());
            }
            let chunk = read_frame(stream, encryption)?;
            if chunk.len() <= 8
                || u64::from_be_bytes(chunk[..8].try_into().unwrap()) != offset
                || offset + (chunk.len() - 8) as u64 > total
            {
                return Err("Invalid transfer offset or size".into());
            }
            output.write_all(&chunk[8..]).map_err(|e| e.to_string())?;
            offset += (chunk.len() - 8) as u64;
            update(transfers, &id, offset, "transferring", None);
            message(stream, encryption, json!({"offset":offset}))?;
        }
        output.sync_all().map_err(|e| e.to_string())?;
        output.rewind().map_err(|e| e.to_string())?;
        update(transfers, &id, offset, "verifying", None);
        if digest(&mut output, || {
            stop.load(Ordering::Acquire)
                || transfers
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|transfer| transfer.id == id && transfer.state == "cancelling")
        })? != hash.to_lowercase()
        {
            drop(output);
            let _ = fs::remove_file(&part);
            return Err("File integrity verification failed".into());
        }
        fs::hard_link(&part, &destination).map_err(|e| e.to_string())?;
        fs::remove_file(&part).map_err(|e| e.to_string())?;
        message(stream, encryption, json!({"complete":true}))?;
        Ok(())
    })();
    match &result {
        Ok(()) => update(transfers, &id, total, "complete", None),
        Err(error) => update(transfers, &id, offset, "interrupted", Some(error.clone())),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_file_resumes_and_publishes_only_after_integrity_check() {
        let folder = std::env::temp_dir().join(format!(
            "precy-transfer-{}",
            hex::encode(rand::random::<[u8; 16]>())
        ));
        fs::create_dir(&folder).unwrap();
        let source = folder.join("source");
        let destination = folder.join("received");
        fs::create_dir(&destination).unwrap();
        let contents = vec![0x5a; 180_000];
        fs::write(&source, &contents).unwrap();
        let hash = hex::encode(Sha256::digest(&contents));
        fs::write(
            destination.join(format!(".precy-part-{hash}")),
            &contents[..65536],
        )
        .unwrap();
        let key = hex::encode(rand::random::<[u8; 32]>());
        let encryption = cipher(&key).unwrap();
        let receiver_key = key.clone();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let transfers = Arc::new(Mutex::new(Vec::new()));
        let destination2 = destination.clone();
        let receiver = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            configure(&stream).unwrap();
            receive(
                &mut stream,
                &encryption,
                &stop,
                &transfers,
                &destination2,
                &receiver_key,
            )
            .unwrap();
        });
        let mut sender = Service {
            transfers: Arc::default(),
            stop: Arc::new(AtomicBool::new(false)),
            workers: Vec::new(),
            listener: None,
            key,
        };
        let id = sender.send(source, address.to_string()).unwrap();
        let worker = sender.workers.pop().unwrap();
        worker.2.join().unwrap();
        receiver.join().unwrap();
        assert_eq!(
            sender
                .transfers
                .lock()
                .unwrap()
                .iter()
                .find(|item| item.id == id)
                .unwrap()
                .state,
            "complete"
        );
        assert_eq!(fs::read(destination.join("source")).unwrap(), contents);
        assert!(!destination.join(format!(".precy-part-{hash}")).exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn file_frames_reject_wrong_pairing_key() {
        let encryption = cipher(&hex::encode([1u8; 32])).unwrap();
        let wrong = cipher(&hex::encode([2u8; 32])).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let receiver = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_frame(&mut stream, &wrong).is_err());
        });
        let mut stream = TcpStream::connect(address).unwrap();
        write_frame(&mut stream, &encryption, b"test").unwrap();
        receiver.join().unwrap();
    }

    #[test]
    fn file_session_keys_change_with_the_receiver_challenge() {
        let key = hex::encode([1u8; 32]);
        let first = session_cipher(&key, &hex::encode([2u8; 32])).unwrap();
        let second = session_cipher(&key, &hex::encode([3u8; 32])).unwrap();
        let nonce = [4u8; 24];
        let frame = first
            .encrypt((&nonce).into(), b"complete".as_ref())
            .unwrap();
        assert!(second.decrypt((&nonce).into(), frame.as_ref()).is_err());
    }

    #[test]
    fn unsafe_file_names_receive_an_authenticated_actionable_error() {
        for name in ["../escape", "file:stream", "a\\b", ".precy-part-reserved"] {
            let key = hex::encode(rand::random::<[u8; 32]>());
            let receiver_key = key.clone();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let address = listener.local_addr().unwrap();
            let receiver = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                configure(&stream).unwrap();
                let result = receive(
                    &mut stream,
                    &cipher(&receiver_key).unwrap(),
                    &AtomicBool::new(false),
                    &Mutex::new(Vec::new()),
                    &std::env::temp_dir(),
                    &receiver_key,
                );
                assert_eq!(result.unwrap_err(), "Unsafe file name");
            });
            let mut stream = TcpStream::connect(address).unwrap();
            configure(&stream).unwrap();
            let encryption = cipher(&key).unwrap();
            let hello = read_message(&mut stream, &encryption).unwrap();
            let challenge = hello["challenge"].as_str().unwrap();
            message(
                &mut stream,
                &encryption,
                json!({"challenge":challenge,
                "name":name,"size":0,"sha256":hex::encode([0u8;32])}),
            )
            .unwrap();
            let response =
                read_message(&mut stream, &session_cipher(&key, challenge).unwrap()).unwrap();
            assert_eq!(response["error"], "Unsafe file name");
            receiver.join().unwrap();
        }
    }
}
