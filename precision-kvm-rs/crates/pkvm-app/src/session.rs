//! Session orchestration — port of `session.py`'s `HostSession`/`run_client`
//! onto the M1-M3 pieces: `UdpHub` + `Link` (pkvm-net), `LinuxCapture`
//! (pkvm-capture), `uinput` (pkvm-emulate).
//!
//! Threading model (mirrors Python): the hub accept loop, reader and
//! watchdog run on tokio; the EventBuffer pump is a `std::thread` because
//! the buffer's condvar pacing is sync (and shouldn't burn a worker).
//! The capture backend lives on its own thread and reports through a
//! channel — the sink must never block, so all shared state sits behind
//! plain Mutexes inside `Shared`, which tasks own by `Arc`.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::Mutex;
#[cfg(target_os = "linux")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, Result};
#[cfg(target_os = "linux")]
use pkvm_capture::{CaptureEvent, EdgeConfig};
use pkvm_emulate::{ReturnInfo, Side};
#[cfg(target_os = "linux")]
use pkvm_net::PeerHello;
use pkvm_net::{Buffered, EventBuffer};
use pkvm_net::{Identity, Link, LinkConfig};
#[cfg(target_os = "linux")]
use pkvm_net::{PeerDatagrams, UdpHub};
#[cfg(target_os = "linux")]
use pkvm_protocol::PeerSettings;
use pkvm_protocol::{Event, Frame};
use tokio::sync::mpsc;
use tracing::warn;

/// Python `IDLE_FLUSH` — an empty batch check every 250ms keeps the writer
/// responsive without a busy loop.
const IDLE_FLUSH: Duration = Duration::from_millis(250);
/// A link that owns the input grab but has been silent this long is dead —
/// close it so the grab releases. Keepalives arrive ~10x faster than this;
/// 5s felt like a hard freeze, 2.5s is unreachable by jitter alone.
const SILENCE_LIMIT: Duration = Duration::from_millis(2500);
const MAX_BUFFERED: usize = 4096;
const MAX_EVENT_AGE: Duration = Duration::from_millis(100);

// Host-only variants stay dormant on non-Linux targets until M6 lands
// their capture backends — allow(dead_code) there, warn on Linux.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Clone)]
pub enum SessionMsg {
    Status(String),
    PeerConnected {
        name: String,
        addr: SocketAddr,
    },
    PeerDisconnected {
        name: String,
    },
    /// Input grab moved to the named peer, or back to local (None).
    Active(Option<String>),
    /// Periodic snapshot of live links for the UI's client list +
    /// latency graph (host: one per peer; client: the single host link).
    Links(Vec<LinkInfo>),
}

/// One row of the UI's client list.
#[derive(Debug, Clone)]
pub struct LinkInfo {
    pub name: String,
    pub addr: String,
    pub rtt_ms: Option<f64>,
    /// Currently holding the input grab (host-side only).
    pub active: bool,
}

type StatusTx = mpsc::UnboundedSender<SessionMsg>;

fn status(tx: &StatusTx, msg: impl Into<String>) {
    let _ = tx.send(SessionMsg::Status(msg.into()));
}

// ---------------------------------------------------------------------------
// Shared EventBuffer pump — drains batches, groups Events runs into
// Frame::Events, sends control barriers verbatim (ordering preserved).
// ---------------------------------------------------------------------------

fn pump_buffer(link: &Link, buffer: &EventBuffer) {
    let mut seq = 0u64;
    'outer: while let Ok(batch) = buffer.next_batch(IDLE_FLUSH) {
        let mut events: Vec<Event> = Vec::new();
        for item in batch {
            match item {
                Buffered::Event(e) => events.push(e),
                Buffered::Control(f) => {
                    if !events.is_empty() {
                        seq += 1;
                        if link
                            .send_frame_blocking(&Frame::Events {
                                seq,
                                events: std::mem::take(&mut events),
                            })
                            .is_err()
                        {
                            break 'outer;
                        }
                    }
                    if link.send_frame_blocking(&f).is_err() {
                        break 'outer;
                    }
                }
            }
        }
        if !events.is_empty() {
            seq += 1;
            if link
                .send_frame_blocking(&Frame::Events { seq, events })
                .is_err()
            {
                break;
            }
        }
    }
    buffer.close();
}

// ---------------------------------------------------------------------------
// Host session (Linux-first; Win/macOS capture lands in M6)
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
type CaptureImpl = pkvm_capture::LinuxCapture;

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
pub struct HostConfig {
    pub listen: SocketAddr,
    pub token: String,
    pub identity_dir: PathBuf,
    pub edge: EdgeConfig,
    /// Activate-stamp template — per-client settings pushed on take-over.
    pub peer_settings: PeerSettings,
    /// EventBuffer drain rate (Python `mouse_hz`).
    pub buffer_hz: u32,
}

#[cfg(target_os = "linux")]
struct PeerLink {
    id: u64,
    link: Link,
    /// Remote address — layout boxes may be configured by IP, and a client
    /// that hellos with its hostname must still match its box.
    addr: SocketAddr,
    name: Mutex<String>,
    aliases: Mutex<HashSet<String>>,
    /// `None` = unknown (pre-ClientStatus client, or report not yet arrived)
    /// — treat as capable so older clients behave exactly as before.
    /// `Some(false)` = injection is silently dropped: never activate.
    can_inject: Mutex<Option<bool>>,
    buffer: EventBuffer,
}

/// Everything peer tasks and the accept loop share — Python's `self`.
#[cfg(target_os = "linux")]
struct Shared {
    cfg: HostConfig,
    tx: StatusTx,
    stop: AtomicBool,
    next_id: AtomicU64,
    links: Mutex<Vec<Arc<PeerLink>>>,
    active: Mutex<Option<u64>>,
    capture: Mutex<CaptureImpl>,
}

#[cfg(target_os = "linux")]
impl Shared {
    fn status(&self, msg: impl Into<String>) {
        status(&self.tx, msg);
    }

    fn active_link(&self) -> Option<Arc<PeerLink>> {
        let id = (*self.active.lock().unwrap())?;
        self.links
            .lock()
            .unwrap()
            .iter()
            .find(|l| l.id == id)
            .cloned()
    }

    /// Snapshot of live links for the UI's client list + latency graph.
    fn link_infos(&self) -> Vec<LinkInfo> {
        let active = *self.active.lock().unwrap();
        self.links
            .lock()
            .unwrap()
            .iter()
            .map(|l| LinkInfo {
                name: l.name.lock().unwrap().clone(),
                addr: l.addr.to_string(),
                rtt_ms: l.link.rtt().map(|d| d.as_secs_f64() * 1000.0),
                active: active == Some(l.id),
            })
            .collect()
    }

    fn push_links(&self) {
        let _ = self.tx.send(SessionMsg::Links(self.link_infos()));
    }

    /// Route a layout-box name to its link — port of `_link_for`.
    fn link_for(&self, peer_name: &str) -> Option<Arc<PeerLink>> {
        let links = self.links.lock().unwrap();
        for link in links.iter() {
            let name = link.name.lock().unwrap().clone();
            let aliases = link.aliases.lock().unwrap();
            if name == peer_name
                || aliases.contains(peer_name)
                || (!peer_name.is_empty()
                    && (link.addr.ip().to_string() == peer_name
                        || link.addr.to_string() == peer_name))
            {
                return Some(link.clone());
            }
        }
        // A single link not already bound to a different layout box may
        // claim this one — renamed boxes keep routing (Python behavior).
        let layout: HashSet<&str> = self
            .cfg
            .edge
            .peers
            .iter()
            .map(|(n, _)| n.as_str())
            .filter(|n| *n != peer_name)
            .collect();
        let unclaimed: Vec<Arc<PeerLink>> = links
            .iter()
            .filter(|link| {
                let mut bound = link.aliases.lock().unwrap().clone();
                let name = link.name.lock().unwrap();
                if !name.is_empty() {
                    bound.insert(name.clone());
                }
                !bound.iter().any(|b| layout.contains(b.as_str()))
            })
            .cloned()
            .collect();
        if unclaimed.len() == 1 {
            let link = unclaimed.into_iter().next()?;
            link.aliases.lock().unwrap().insert(peer_name.to_string());
            let mut name = link.name.lock().unwrap();
            if name.is_empty() {
                *name = peer_name.to_string();
            }
            return Some(link.clone());
        }
        None
    }

    /// Port of `_emit`: capture-thread events become per-link queue items.
    fn on_capture_event(&self, event: CaptureEvent) {
        match event {
            CaptureEvent::Activate { peer, side, nx, ny } => {
                let mut settings = self.cfg.peer_settings.clone();
                if settings.side.is_none() {
                    settings.side = Some(side.to_string());
                }
                settings.normalized_x = Some(nx);
                settings.normalized_y = Some(ny);
                let Some(link) = self.link_for(&peer) else {
                    self.status(format!(
                        "No client connected for '{peer}' — crossing ignored"
                    ));
                    self.capture.lock().unwrap().release(None, None);
                    return;
                };
                // Never feed a black hole: the client reported it can't
                // inject (macOS Accessibility missing/revoked). Activating
                // would grab the host's devices while every event vanishes
                // on the far side — dead controls on both machines.
                if matches!(*link.can_inject.lock().unwrap(), Some(false)) {
                    let name = link.name.lock().unwrap().clone();
                    self.status(format!(
                        "'{}' can't receive input — grant input permission there first",
                        if name.is_empty() { "client" } else { &name }
                    ));
                    self.capture.lock().unwrap().release(None, None);
                    return;
                }
                *self.active.lock().unwrap() = Some(link.id);
                if link
                    .buffer
                    .put_control(Frame::Activate { peer, settings })
                    .is_err()
                {
                    self.unlink_by_id(link.id);
                    return;
                }
                let name = link.name.lock().unwrap().clone();
                let _ = self.tx.send(SessionMsg::Active(Some(name)));
            }
            CaptureEvent::Input(event) => {
                let Some(link) = self.active_link() else {
                    return;
                };
                if link.buffer.put(event).is_err() {
                    // Fail closed: a saturated queue must never silently eat
                    // a key release — drop the link (Python semantics).
                    self.status("Input queue overflow — dropping client");
                    self.unlink_by_id(link.id);
                }
            }
            CaptureEvent::Deactivate => {
                let Some(link) = self.active_link() else {
                    return;
                };
                *self.active.lock().unwrap() = None;
                let _ = link.buffer.put_control(Frame::Deactivate);
                let _ = self.tx.send(SessionMsg::Active(None));
            }
            CaptureEvent::Emergency(reason) => self.emergency_stop(reason),
            CaptureEvent::Status(msg) | CaptureEvent::Error(msg) => self.status(msg),
        }
    }

    /// Port of `emergency_stop`: release input, drop every link, listener
    /// stays up so clients reconnect into a clean, ungrabbed host.
    fn emergency_stop(&self, reason: &'static str) {
        *self.active.lock().unwrap() = None;
        let links: Vec<Arc<PeerLink>> = self.links.lock().unwrap().clone();
        for link in links {
            link.buffer.close();
            let link = link.clone();
            tokio::spawn(async move { link.link.close().await });
        }
        {
            let mut capture = self.capture.lock().unwrap();
            capture.set_peer_connected(false);
            capture.release(None, None);
            capture.reset_emergency();
        }
        self.status(format!(
            "Emergency STOP: {reason} • input released; clients reconnecting"
        ));
    }

    /// `_serve`'s finally: remove the link, release grab if it was active.
    fn unlink(&self, link: &Arc<PeerLink>) {
        if self.active_link().is_some_and(|l| l.id == link.id) {
            *self.active.lock().unwrap() = None;
            self.capture.lock().unwrap().release(None, None);
            let _ = self.tx.send(SessionMsg::Active(None));
        }
        let still_connected = {
            let mut links = self.links.lock().unwrap();
            links.retain(|l| l.id != link.id);
            !links.is_empty()
        };
        link.buffer.close();
        if !still_connected {
            let mut capture = self.capture.lock().unwrap();
            capture.set_peer_connected(false);
            capture.release(None, None);
        }
        let name = link.name.lock().unwrap().clone();
        let _ = self.tx.send(SessionMsg::PeerDisconnected {
            name: if name.is_empty() {
                "client".into()
            } else {
                name
            },
        });
        self.push_links();
    }

    fn unlink_by_id(&self, id: u64) {
        let link = self
            .links
            .lock()
            .unwrap()
            .iter()
            .find(|l| l.id == id)
            .cloned();
        if let Some(link) = link {
            link.buffer.close();
            let link2 = link.clone();
            tokio::spawn(async move { link2.link.close().await });
            self.unlink(&link);
        }
    }

    /// `_control`: return/hello handling on the reader task.
    fn on_peer_frame(&self, link: &Arc<PeerLink>, frame: Frame) {
        match frame {
            Frame::Return {
                normalized_x,
                normalized_y,
            } => {
                // Ungrab + portal warp are a ctl-byte enqueue in the Rust
                // backend — no thread hop needed (Python threaded it because
                // D-Bus blocked the reader and skewed RTT).
                self.capture
                    .lock()
                    .unwrap()
                    .release(normalized_x, normalized_y);
                let mut active = self.active.lock().unwrap();
                if *active == Some(link.id) {
                    *active = None;
                    let _ = self.tx.send(SessionMsg::Active(None));
                }
            }
            Frame::Hello { name } if !name.is_empty() => {
                link.aliases.lock().unwrap().insert(name.clone());
                let mut link_name = link.name.lock().unwrap();
                if link_name.is_empty() {
                    *link_name = name;
                }
            }
            Frame::ClientStatus { can_inject } => {
                *link.can_inject.lock().unwrap() = Some(can_inject);
                if can_inject {
                    return;
                }
                let name = link.name.lock().unwrap().clone();
                self.status(format!(
                    "'{}' can't inject input (no OS input permission) — sharing to it is disabled",
                    if name.is_empty() { "client" } else { &name }
                ));
                // If input is currently flowing there it's going into a black
                // hole — end it now, same path as a return-edge crossing.
                let mut active = self.active.lock().unwrap();
                if *active == Some(link.id) {
                    *active = None;
                    drop(active);
                    self.capture.lock().unwrap().release(None, None);
                    let _ = link.buffer.put_control(Frame::Deactivate);
                    let _ = self.tx.send(SessionMsg::Active(None));
                }
            }
            _ => {}
        }
    }

    /// `_serve`: register the link, spawn writer thread + reader + watchdog.
    fn register_link(self: &Arc<Self>, link: Link, hello: PeerHello) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let name = hello.name.clone();
        let plink = Arc::new(PeerLink {
            id,
            link,
            addr: hello.addr,
            name: Mutex::new(name.clone()),
            aliases: Mutex::new({
                let mut s = HashSet::new();
                if !name.is_empty() {
                    s.insert(name.clone());
                }
                s
            }),
            can_inject: Mutex::new(None),
            buffer: EventBuffer::new(self.cfg.buffer_hz, MAX_BUFFERED, MAX_EVENT_AGE),
        });
        self.links.lock().unwrap().push(plink.clone());
        self.capture.lock().unwrap().set_peer_connected(true);
        self.status(format!(
            "Connected • {} — cross the configured edge to share",
            if name.is_empty() { "client" } else { &name }
        ));
        let _ = self.tx.send(SessionMsg::PeerConnected {
            name,
            addr: hello.addr,
        });
        self.push_links();

        // Writer thread — EventBuffer pump (sync condvar pacing).
        {
            let wlink = plink.clone();
            thread::Builder::new()
                .name(format!("pkvm-peer-{id}-writer"))
                .spawn(move || pump_buffer(&wlink.link, &wlink.buffer))
                .expect("spawn writer");
        }

        // Reader task — control frames; exits when the driver dies.
        {
            let shared = self.clone();
            let rlink = plink.clone();
            tokio::spawn(async move {
                while let Some(frame) = rlink.link.recv_frame().await {
                    shared.on_peer_frame(&rlink, frame);
                }
                shared.unlink(&rlink);
            });
        }

        // Watchdog task — a dead peer can't FIN; while it owns the grab that
        // leaves the host stuck, so silence on the *active* link drops it.
        {
            let shared = self.clone();
            let wlink = plink.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if shared.stop.load(Ordering::Relaxed)
                        || !shared
                            .links
                            .lock()
                            .unwrap()
                            .iter()
                            .any(|l| l.id == wlink.id)
                    {
                        return;
                    }
                    let active = *shared.active.lock().unwrap();
                    if active == Some(wlink.id) && wlink.link.last_seen().elapsed() > SILENCE_LIMIT
                    {
                        shared.status(format!(
                            "Active client '{}' silent — dropping to release input",
                            wlink.name.lock().unwrap()
                        ));
                        wlink.link.close().await;
                        return;
                    }
                }
            });
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
pub struct HostSession {
    shared: Arc<Shared>,
}

#[cfg(target_os = "linux")]
impl HostSession {
    pub fn new(cfg: HostConfig, tx: StatusTx) -> Result<Self> {
        if cfg.token.len() < 32 {
            anyhow::bail!("pairing token must be at least 32 characters");
        }
        Ok(Self {
            shared: Arc::new(Shared {
                cfg,
                tx,
                stop: AtomicBool::new(false),
                next_id: AtomicU64::new(1),
                links: Mutex::new(Vec::new()),
                active: Mutex::new(None),
                capture: Mutex::new(CaptureImpl::new()),
            }),
        })
    }

    /// Flip from another task/thread — the run loop exits within ~200ms.
    pub fn request_stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }

    /// Re-attempt the InputCapture session — re-triggers the compositor's
    /// consent dialog (the UI's "ask nicely" button).
    pub fn rearm_portal(&self) {
        self.shared.capture.lock().unwrap().rearm_portal();
    }

    /// Main loop: capture events + hub accepts until `request_stop`.
    pub async fn run(&self) -> Result<()> {
        let shared = self.shared.clone();
        let (cap_tx, mut cap_rx) = mpsc::unbounded_channel::<CaptureEvent>();
        // Backend start failures surface through the sink as Error events.
        shared.capture.lock().unwrap().start(
            shared.cfg.edge.clone(),
            Box::new(move |ev| {
                let _ = cap_tx.send(ev);
            }),
        );
        let identity =
            Identity::load_or_generate(&shared.cfg.identity_dir).context("host identity")?;
        let mut hub = UdpHub::bind(shared.cfg.listen)
            .await
            .with_context(|| format!("binding {}", shared.cfg.listen))?;
        shared.status(format!(
            "Listening on {} • fingerprint {} — cross the {} edge to share",
            hub.local_addr(),
            identity.fingerprint(),
            shared.cfg.edge.side
        ));

        let mut tick = 0u32;
        while !shared.stop.load(Ordering::Relaxed) {
            tokio::select! {
                biased;
                _ = tokio::time::sleep(Duration::from_millis(200)) => {
                    tick += 1;
                    if tick.is_multiple_of(5) {
                        shared.push_links();
                    }
                }
                Some(ev) = cap_rx.recv() => shared.on_capture_event(ev),
                pd = hub.accept() => {
                    match pd {
                        Some(pd) => {
                            let shared = shared.clone();
                            let identity = identity.clone();
                            tokio::spawn(async move {
                                handshake_and_register(shared, pd, identity).await;
                            });
                        }
                        None => break,
                    }
                }
            }
        }

        // Shutdown — Python `_run` finally: links, then capture.
        let links: Vec<Arc<PeerLink>> = std::mem::take(&mut *shared.links.lock().unwrap());
        for link in &links {
            link.buffer.close();
            link.link.close().await;
        }
        let mut capture = shared.capture.lock().unwrap();
        capture.stop();
        Ok(())
    }
}

#[cfg(target_os = "linux")]
async fn handshake_and_register(shared: Arc<Shared>, io: PeerDatagrams, identity: Identity) {
    let peer = io.peer();
    let lcfg = LinkConfig::new(shared.cfg.token.clone());
    match Link::accept(io, peer, &identity, lcfg).await {
        Ok((link, hello)) => shared.register_link(link, hello),
        Err(e) => shared.status(format!("Connection rejected from {peer}: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Client session — port of `run_client` + the `run_client_forever` retry loop
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub addr: SocketAddr,
    pub token: String,
    /// Pinned host fingerprint — refuse the handshake without it.
    pub fingerprint: String,
    /// Name advertised to the host (peer routing key / alias).
    pub name: String,
    pub identity_dir: PathBuf,
    /// Which edge of this screen the host's cursor enters by default.
    pub side: Side,
}

/// One connect→serve→disconnect pass. `stop` checked at 50ms granularity.
/// `release` is the client-side escape hatch — the local input devices are
/// never grabbed on a client, so a tray/menu action can always set this;
/// the loop turns it into a `Return` frame and the host hands control back.
/// Returns Err for retryable failures; Ok(()) means clean stop requested.
async fn run_client(
    cfg: &ClientConfig,
    tx: &StatusTx,
    stop: &AtomicBool,
    release: &AtomicBool,
) -> Result<()> {
    let (ret_tx, ret_rx) = std::sync::mpsc::channel::<ReturnInfo>();
    let mut emu = pkvm_emulate::open(cfg.side, ret_tx)
        .map_err(|e| anyhow::anyhow!("input emulation: {e}"))?;
    let identity = Identity::load_or_generate(&cfg.identity_dir).context("client identity")?;
    let link = Arc::new(
        Link::connect(
            cfg.addr,
            &identity,
            &cfg.fingerprint,
            &cfg.name,
            LinkConfig::new(cfg.token.clone()),
        )
        .await?,
    );
    status(tx, format!("Connected to {}", cfg.addr));
    let _ = tx.send(SessionMsg::Links(vec![LinkInfo {
        name: cfg.name.clone(),
        addr: cfg.addr.to_string(),
        rtt_ms: link.rtt().map(|d| d.as_secs_f64() * 1000.0),
        active: false,
    }]));

    // Return path: return-edge pushes + hello ride the client's own buffer.
    let buffer = Arc::new(EventBuffer::new(120, MAX_BUFFERED, MAX_EVENT_AGE));
    let _ = buffer.put_control(Frame::Hello {
        name: cfg.name.clone(),
    });
    // Capability report rides the same ordered queue as Hello — the host
    // learns "can this client inject" before any edge crossing could reach
    // it, so it never feeds a client whose input events vanish silently.
    let mut can_inject = emu.can_inject();
    let _ = buffer.put_control(Frame::ClientStatus { can_inject });
    if !can_inject {
        status(
            tx,
            "This machine can't inject input — grant input permission (Accessibility)".to_string(),
        );
    }
    {
        let wlink = link.clone();
        let wbuf = buffer.clone();
        thread::Builder::new()
            .name("pkvm-client-writer".into())
            .spawn(move || pump_buffer(&wlink, &wbuf))
            .expect("spawn client writer");
    }
    // Forward ReturnInfo → Return frames into the buffer.
    {
        let fbuf = buffer.clone();
        thread::Builder::new()
            .name("pkvm-client-return".into())
            .spawn(move || {
                while let Ok(info) = ret_rx.recv() {
                    if fbuf
                        .put_control(Frame::Return {
                            normalized_x: info.normalized_x,
                            normalized_y: info.normalized_y,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            })
            .expect("spawn return forwarder");
    }

    // Silence watchdog — mirror of the host's: host pings arrive while the
    // session lives; 5s of nothing means dead even if UDP hasn't noticed.
    let watchdog = {
        let wlink = link.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if wlink.last_seen().elapsed() > SILENCE_LIMIT {
                    wlink.close().await;
                    return;
                }
            }
        })
    };

    let mut ignored: HashSet<String> = HashSet::new();
    let mut tick = 0u32;
    loop {
        if stop.load(Ordering::Relaxed) {
            link.close().await;
            break;
        }
        if release.swap(false, Ordering::Relaxed) {
            let _ = buffer.put_control(Frame::Return {
                normalized_x: Some(0.5),
                normalized_y: Some(0.5),
            });
            status(tx, "Control returned to the host".to_string());
        }
        let frame = tokio::select! {
            f = link.recv_frame() => f,
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                tick += 1;
                if tick.is_multiple_of(20) {
                    let _ = tx.send(SessionMsg::Links(vec![LinkInfo {
                        name: cfg.name.clone(),
                        addr: cfg.addr.to_string(),
                        rtt_ms: link.rtt().map(|d| d.as_secs_f64() * 1000.0),
                        active: false,
                    }]));
                    // Injection capability is a runtime property on macOS —
                    // revoking Accessibility flips it mid-session. Report the
                    // transition upstream so the host stops feeding a black
                    // hole and hands control back.
                    let now = emu.can_inject();
                    if now != can_inject {
                        can_inject = now;
                        let _ = buffer.put_control(Frame::ClientStatus { can_inject });
                        if !now {
                            status(
                                tx,
                                "Input permission lost — input returns to the host".to_string(),
                            );
                        }
                    }
                }
                continue;
            }
        };
        let Some(frame) = frame else { break };
        match frame {
            Frame::Events { events, .. } => {
                for event in &events {
                    if let Err(e) = emu.emit(event) {
                        // One malformed event must not kill the client —
                        // report each distinct failure once, keep going.
                        let marker = e.to_string();
                        if ignored.insert(marker.clone()) {
                            status(tx, format!("Ignored invalid input event: {marker}"));
                        }
                    }
                }
            }
            Frame::Activate { settings, .. } => {
                if let Err(e) = emu.activate(&settings) {
                    status(tx, format!("Activate failed: {e}"));
                }
            }
            Frame::Deactivate => emu.deactivate(),
            _ => {}
        }
    }
    watchdog.abort();
    emu.release_all();
    buffer.close();
    let _ = tx.send(SessionMsg::Links(Vec::new()));
    Ok(())
}

/// `run_client_forever` — 1s start-to-start retry cadence, exponential
/// backoff only for non-network errors (matches Python's 1→10s cap).
pub async fn run_client_forever(
    cfg: ClientConfig,
    tx: StatusTx,
    stop: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
) -> Result<()> {
    let mut backoff = 1.0f64;
    while !stop.load(Ordering::Relaxed) {
        let started = std::time::Instant::now();
        match run_client(&cfg, &tx, &stop, &release).await {
            Ok(()) => break,
            Err(e) => {
                warn!(%e, "client run ended");
                status(&tx, format!("Disconnected ({e}); retrying"));
                if started.elapsed() >= Duration::from_secs(10) {
                    backoff = 1.0;
                }
            }
        }
        let delay = backoff;
        backoff = (backoff * 2.0).min(10.0);
        let wait = (delay - started.elapsed().as_secs_f64()).max(0.0);
        tokio::time::sleep(Duration::from_secs_f64(wait)).await;
    }
    Ok(())
}
