//! One encrypted link to a peer: DTLS (dimpl, Sans-IO) driven over a
//! `DatagramIo`, with the Python security model on top —
//!
//! 1. cert pinning: client refuses the handshake result unless the peer's
//!    leaf SHA-256 fingerprint matches what it was configured with;
//! 2. pairing token: first application frame must be `Auth { token }`,
//!    compared constant-time;
//! 3. `Ready` → `ClientReady { name }` greeting exchange, then `Link` goes
//!    live with a driver task + ping liveness.
//!
//! `Frame::Ping`/`Pong` are answered inside the driver task — liveness works
//! even if the consumer never calls `recv_frame`, and RTT lands in
//! `Link::rtt()` for the latency graph.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use dimpl::{Config, Dtls, Output};
use pkvm_protocol::{Frame, decode, encode};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::warn;

use crate::datagram::{DatagramIo, SocketIo};
use crate::error::NetError;
use crate::identity::{Identity, fingerprint_hex, fingerprints_match, tokens_match};

/// Largest app-data write we allow — DTLS records top out ~16 KiB; batches
/// of input events are far smaller.
const MAX_APPDATA: usize = 12_000;

#[derive(Debug, Clone)]
pub struct LinkConfig {
    /// Pairing token — ≥32 chars, enforced before any wire traffic.
    pub token: String,
    /// Handshake deadline, and the per-step deadline for the auth exchange.
    pub handshake_timeout: Duration,
    /// Ping cadence; the session watchdog (M4) reads `last_seen`.
    pub ping_interval: Duration,
}

impl LinkConfig {
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            handshake_timeout: Duration::from_secs(3),
            ping_interval: Duration::from_secs(1),
        }
    }

    fn validate(&self) -> Result<(), NetError> {
        if self.token.len() < 32 {
            return Err(NetError::WeakToken);
        }
        Ok(())
    }
}

/// What the server learns about a peer once auth completes.
#[derive(Debug, Clone)]
pub struct PeerHello {
    pub addr: SocketAddr,
    pub name: String,
    pub fingerprint: String,
}

/// Live link to one peer. `Drop` tears down driver + ping tasks. `Arc<Link>`
/// lets a writer thread and a reader task share it — `recv_frame` is `&self`.
pub struct Link {
    peer: SocketAddr,
    peer_fingerprint: String,
    cmd: mpsc::Sender<Cmd>,
    inbound: tokio::sync::Mutex<mpsc::Receiver<Frame>>,
    last_rx: Arc<Mutex<Instant>>,
    rtt_micros: Arc<AtomicU64>,
    driver: JoinHandle<()>,
    pinger: JoinHandle<()>,
}

enum Cmd {
    Send(Vec<u8>),
    Close,
}

/// Events collected out of one `poll_output` drain.
enum DEvent {
    Connected,
    PeerCert(Vec<u8>),
    App(Vec<u8>),
    Closed,
}

/// One micros-since-boot clock so `Ping.t` round-trips give real RTTs.
fn mono_micros() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_micros() as u64
}

fn tokio_at(t: Instant) -> tokio::time::Instant {
    tokio::time::Instant::from_std(t)
}

/// Drain all pending DTLS output; returns the engine's next deadline.
/// Errors from `io.send` are fatal to the link (matches dimpl's model).
async fn drain<I: DatagramIo>(
    dtls: &mut Dtls,
    io: &mut I,
    out: &mut Vec<u8>,
    events: &mut Vec<DEvent>,
) -> Result<Instant, NetError> {
    loop {
        match dtls.poll_output(out) {
            Output::Packet(p) => io.send(p).await?,
            Output::BufferTooSmall { needed } => out.resize(needed, 0),
            Output::Timeout(t) => return Ok(t),
            Output::Connected => events.push(DEvent::Connected),
            Output::PeerCert(d) => events.push(DEvent::PeerCert(d.to_vec())),
            Output::ApplicationData(d) => events.push(DEvent::App(d.to_vec())),
            Output::CloseNotify => events.push(DEvent::Closed),
            _ => {}
        }
    }
}

/// Wait for one engine input: a datagram, the retransmit timer, or the
/// overall deadline. Refreshes dimpl's logical clock before packet input,
/// as its docs require.
async fn pump_wait<I: DatagramIo>(
    dtls: &mut Dtls,
    io: &mut I,
    wake: Instant,
    deadline: Instant,
) -> Result<(), NetError> {
    tokio::select! {
        pkt = io.recv() => {
            let p = pkt.ok_or(NetError::Closed)?;
            dtls.handle_timeout(Instant::now())?;
            dtls.handle_packet(&p)?;
            Ok(())
        }
        _ = tokio::time::sleep_until(tokio_at(wake)) => {
            dtls.handle_timeout(Instant::now())?;
            Ok(())
        }
        _ = tokio::time::sleep_until(tokio_at(deadline)) => Err(NetError::HandshakeTimeout),
    }
}

/// Drive the handshake until `Connected`; returns peer leaf cert DER.
async fn handshake<I: DatagramIo>(
    dtls: &mut Dtls,
    io: &mut I,
    out: &mut Vec<u8>,
    deadline: Instant,
) -> Result<Vec<u8>, NetError> {
    let mut cert = None;
    let mut events = Vec::new();
    loop {
        let wake = drain(dtls, io, out, &mut events).await?;
        for e in events.drain(..) {
            match e {
                DEvent::PeerCert(c) => cert = Some(c),
                DEvent::Connected => {
                    return cert.ok_or(NetError::Protocol("peer sent no certificate"));
                }
                DEvent::Closed => return Err(NetError::Closed),
                DEvent::App(_) => {}
            }
        }
        pump_wait(dtls, io, wake, deadline).await?;
    }
}

/// Send one frame inline (used during the auth phase, before the driver
/// task exists).
async fn send_now<I: DatagramIo>(
    dtls: &mut Dtls,
    io: &mut I,
    out: &mut Vec<u8>,
    frame: &Frame,
) -> Result<(), NetError> {
    let data = encode(frame)?;
    if data.len() > MAX_APPDATA {
        return Err(NetError::FrameTooLarge(data.len()));
    }
    dtls.send_application_data(&data)?;
    let mut discard = Vec::new();
    drain(dtls, io, out, &mut discard).await?;
    Ok(())
}

/// Wait for the next decoded frame during the auth phase.
async fn recv_one<I: DatagramIo>(
    dtls: &mut Dtls,
    io: &mut I,
    out: &mut Vec<u8>,
    deadline: Instant,
) -> Result<Frame, NetError> {
    let mut events = Vec::new();
    loop {
        let wake = drain(dtls, io, out, &mut events).await?;
        for e in events.drain(..) {
            match e {
                DEvent::App(bytes) => return Ok(decode(&bytes)?),
                DEvent::Closed => return Err(NetError::Closed),
                _ => {}
            }
        }
        pump_wait(dtls, io, wake, deadline).await?;
    }
}

impl Link {
    /// Client side: bind an ephemeral socket, handshake, verify the pinned
    /// fingerprint, then run the token auth exchange.
    pub async fn connect(
        peer: SocketAddr,
        identity: &Identity,
        expected_fingerprint: &str,
        client_name: &str,
        cfg: LinkConfig,
    ) -> Result<Self, NetError> {
        if expected_fingerprint.is_empty() {
            return Err(NetError::FingerprintRequired);
        }
        cfg.validate()?;
        let sock = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0))).await?;
        sock.connect(peer).await?;
        let mut io = SocketIo(sock);
        let mut dtls = Dtls::new_auto(
            Arc::new(Config::default()),
            identity.certificate(),
            Instant::now(),
        );
        dtls.set_active(true);

        let mut out = vec![0u8; 2048];
        let deadline = Instant::now() + cfg.handshake_timeout;
        let cert_der = handshake(&mut dtls, &mut io, &mut out, deadline).await?;
        if !fingerprints_match(expected_fingerprint, &cert_der) {
            return Err(NetError::FingerprintMismatch);
        }

        let deadline = Instant::now() + cfg.handshake_timeout;
        send_now(
            &mut dtls,
            &mut io,
            &mut out,
            &Frame::Auth {
                token: cfg.token.clone(),
            },
        )
        .await?;
        match recv_one(&mut dtls, &mut io, &mut out, deadline).await? {
            Frame::Ready => {}
            _ => return Err(NetError::Protocol("expected ready")),
        }
        send_now(
            &mut dtls,
            &mut io,
            &mut out,
            &Frame::ClientReady {
                name: client_name.into(),
            },
        )
        .await?;

        Ok(Self::spawn(
            peer,
            fingerprint_hex(&cert_der),
            dtls,
            io,
            out,
            cfg,
        ))
    }

    /// Server side: run the handshake on a routed datagram endpoint, verify
    /// the peer's first frame is the correct `Auth` token, exchange the
    /// greeting, and return the live link plus who the peer claims to be.
    pub async fn accept<I: DatagramIo>(
        mut io: I,
        peer: SocketAddr,
        identity: &Identity,
        cfg: LinkConfig,
    ) -> Result<(Self, PeerHello), NetError> {
        cfg.validate()?;
        let mut dtls = Dtls::new_auto(
            Arc::new(Config::default()),
            identity.certificate(),
            Instant::now(),
        );
        let mut out = vec![0u8; 2048];
        let deadline = Instant::now() + cfg.handshake_timeout;
        let cert_der = handshake(&mut dtls, &mut io, &mut out, deadline).await?;
        let fingerprint = fingerprint_hex(&cert_der);

        match recv_one(&mut dtls, &mut io, &mut out, deadline).await {
            Ok(Frame::Auth { token }) => {
                if !tokens_match(&cfg.token, &token) {
                    return Err(NetError::AuthRejected);
                }
            }
            Ok(_) => return Err(NetError::Protocol("first frame must be auth")),
            Err(e) => return Err(e),
        }
        send_now(&mut dtls, &mut io, &mut out, &Frame::Ready).await?;
        let name = match recv_one(&mut dtls, &mut io, &mut out, deadline).await? {
            Frame::ClientReady { name } => name,
            _ => return Err(NetError::Protocol("expected client_ready")),
        };

        let link = Self::spawn(peer, fingerprint.clone(), dtls, io, out, cfg);
        Ok((
            link,
            PeerHello {
                addr: peer,
                name,
                fingerprint,
            },
        ))
    }

    /// Pairing helper — perform a handshake, return the peer's fingerprint,
    /// and disconnect. Mirrors Python `fetch_fingerprint`: the UI uses it to
    /// display what the user is about to pin.
    pub async fn fetch_fingerprint(
        peer: SocketAddr,
        timeout: Duration,
    ) -> Result<String, NetError> {
        let identity = Identity::generate()?;
        let sock = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0))).await?;
        sock.connect(peer).await?;
        let mut io = SocketIo(sock);
        let mut dtls = Dtls::new_auto(
            Arc::new(Config::default()),
            identity.certificate(),
            Instant::now(),
        );
        dtls.set_active(true);
        let mut out = vec![0u8; 2048];
        let cert = handshake(&mut dtls, &mut io, &mut out, Instant::now() + timeout).await?;
        Ok(fingerprint_hex(&cert))
    }

    fn spawn<I: DatagramIo>(
        peer: SocketAddr,
        peer_fingerprint: String,
        dtls: Dtls,
        io: I,
        out: Vec<u8>,
        cfg: LinkConfig,
    ) -> Self {
        let (cmd, cmd_rx) = mpsc::channel(256);
        let (in_tx, inbound) = mpsc::channel(1024);
        let last_rx = Arc::new(Mutex::new(Instant::now()));
        let rtt_micros = Arc::new(AtomicU64::new(0));
        let driver = tokio::spawn(drive(
            dtls,
            io,
            out,
            DriveChannels {
                cmd: cmd_rx,
                inbound: in_tx,
                last_rx: last_rx.clone(),
                rtt_micros: rtt_micros.clone(),
                peer,
            },
        ));
        let pinger = tokio::spawn(ping_loop(cmd.clone(), cfg.ping_interval));
        Self {
            peer,
            peer_fingerprint,
            cmd,
            inbound: tokio::sync::Mutex::new(inbound),
            last_rx,
            rtt_micros,
            driver,
            pinger,
        }
    }

    /// Queue a frame for the wire.
    pub async fn send_frame(&self, frame: &Frame) -> Result<(), NetError> {
        let data = encode(frame)?;
        if data.len() > MAX_APPDATA {
            return Err(NetError::FrameTooLarge(data.len()));
        }
        self.cmd
            .send(Cmd::Send(data))
            .await
            .map_err(|_| NetError::Closed)
    }

    /// `send_frame` for a non-async writer thread (the EventBuffer pump runs
    /// on a std::thread like Python's Sender — its condvar pacing doesn't
    /// belong on a tokio worker).
    pub fn send_frame_blocking(&self, frame: &Frame) -> Result<(), NetError> {
        let data = encode(frame)?;
        if data.len() > MAX_APPDATA {
            return Err(NetError::FrameTooLarge(data.len()));
        }
        self.cmd
            .blocking_send(Cmd::Send(data))
            .map_err(|_| NetError::Closed)
    }

    /// Next application frame; `None` when the link is gone. Ping/Pong never
    /// surface here — the driver answers them at transport level.
    pub async fn recv_frame(&self) -> Option<Frame> {
        self.inbound.lock().await.recv().await
    }

    /// Ask the driver to send close_notify and shut down.
    pub async fn close(&self) {
        let _ = self.cmd.send(Cmd::Close).await;
    }

    /// When decrypted data last arrived — the session watchdog's input.
    pub fn last_seen(&self) -> Instant {
        *self.last_rx.lock().unwrap()
    }

    /// Latest measured round-trip time, if a ping has been answered.
    pub fn rtt(&self) -> Option<Duration> {
        let v = self.rtt_micros.load(Ordering::Relaxed);
        (v > 0).then(|| Duration::from_micros(v))
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    pub fn peer_fingerprint(&self) -> &str {
        &self.peer_fingerprint
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.driver.abort();
        self.pinger.abort();
    }
}

/// Channel bundle owned by the steady-state driver task.
struct DriveChannels {
    cmd: mpsc::Receiver<Cmd>,
    inbound: mpsc::Sender<Frame>,
    last_rx: Arc<Mutex<Instant>>,
    rtt_micros: Arc<AtomicU64>,
    peer: SocketAddr,
}

/// Steady-state driver: same pump as the handshake, plus a command channel
/// for outbound data and an inbound queue of decoded frames. Ping/Pong are
/// answered here — liveness belongs to the transport, not the consumer.
async fn drive<I: DatagramIo>(mut dtls: Dtls, mut io: I, mut out: Vec<u8>, ch: DriveChannels) {
    let DriveChannels {
        mut cmd,
        inbound,
        last_rx,
        rtt_micros,
        peer,
    } = ch;
    let mut cmd_open = true;
    let mut events = Vec::new();
    loop {
        // Wake time from this first drain is stale after event processing —
        // the post-processing drain produces the timeout we actually use.
        if drain(&mut dtls, &mut io, &mut out, &mut events)
            .await
            .is_err()
        {
            break;
        }
        for e in events.drain(..) {
            match e {
                DEvent::App(d) => {
                    if !handle_app(&d, &mut dtls, &inbound, &last_rx, &rtt_micros, peer) {
                        return;
                    }
                }
                DEvent::Closed => return,
                _ => {}
            }
        }
        if dtls.is_closed() {
            return;
        }
        // Event processing may have queued data (a Pong reply) — flush it
        // before blocking, or it waits for the next unrelated wake.
        let wake = match drain(&mut dtls, &mut io, &mut out, &mut events).await {
            Ok(w) => w,
            Err(_) => break,
        };
        for e in events.drain(..) {
            match e {
                DEvent::App(d) => {
                    if !handle_app(&d, &mut dtls, &inbound, &last_rx, &rtt_micros, peer) {
                        return;
                    }
                }
                DEvent::Closed => return,
                _ => {}
            }
        }
        tokio::select! {
            c = cmd.recv(), if cmd_open => match c {
                Some(Cmd::Send(d)) => {
                    if dtls.send_application_data(&d).is_err() { return; }
                }
                Some(Cmd::Close) | None => {
                    let _ = dtls.close();
                    cmd_open = false;
                }
            },
            pkt = io.recv() => match pkt {
                Some(p) => {
                    if dtls.handle_timeout(Instant::now()).is_err() { return; }
                    if dtls.handle_packet(&p).is_err() { return; }
                }
                None => return,
            },
            _ = tokio::time::sleep_until(tokio_at(wake)) => {
                if dtls.handle_timeout(Instant::now()).is_err() { return; }
            }
        }
    }
}

/// Handle one decrypted datagram: Ping → queue Pong, Pong → record RTT,
/// other frames → inbound queue (full queue = dead consumer = dead link).
/// Returns false when the link must be torn down.
fn handle_app(
    data: &[u8],
    dtls: &mut Dtls,
    inbound: &mpsc::Sender<Frame>,
    last_rx: &Mutex<Instant>,
    rtt_micros: &AtomicU64,
    peer: SocketAddr,
) -> bool {
    *last_rx.lock().unwrap() = Instant::now();
    match decode(data) {
        Ok(Frame::Ping { t }) => {
            let pong = match encode(&Frame::Pong { t }) {
                Ok(p) => p,
                Err(_) => return false,
            };
            dtls.send_application_data(&pong).is_ok()
        }
        Ok(Frame::Pong { t }) => {
            rtt_micros.store(mono_micros().saturating_sub(t), Ordering::Relaxed);
            true
        }
        // Never silently drop a frame — an overfull inbound queue means the
        // consumer is stalled; kill the link instead (fail-closed, same rule
        // as the EventBuffer overflow).
        Ok(f) => inbound.try_send(f).is_ok(),
        Err(_) => {
            warn!(%peer, "undecodable frame dropped");
            true
        }
    }
}

/// Periodic `Ping`; exits when the link's command channel closes.
async fn ping_loop(cmd: mpsc::Sender<Cmd>, interval: Duration) {
    let mut tick = tokio::time::interval(interval);
    tick.tick().await; // skip the immediate first tick
    loop {
        tick.tick().await;
        let data = match encode(&Frame::Ping { t: mono_micros() }) {
            Ok(d) => d,
            Err(_) => return,
        };
        if cmd.send(Cmd::Send(data)).await.is_err() {
            return;
        }
    }
}
