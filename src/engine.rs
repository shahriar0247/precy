use crate::{
    layout::{Screen, Side},
    platform,
    wire::{Packet, Position, Session, Transition, Wire, DISCOVERY},
};
#[cfg(not(target_os = "linux"))]
use enigo::{Enigo, Mouse, Settings};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use rdev::{Event, EventType, Key};
use std::{
    collections::VecDeque,
    net::{SocketAddr, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

pub const PORT: u16 = 42427;
#[cfg(target_os = "linux")]
pub fn capture_permission_status() -> String {
    wayland::permission_status()
}
const TICK: Duration = Duration::from_millis(1);
const TIMEOUT: Duration = Duration::from_millis(350);

pub fn hostname() -> String {
    hostname::get()
        .ok()
        .and_then(|name| name.into_string().ok())
        .unwrap_or_else(|| "precy".into())
}

pub fn display() -> (u32, u32) {
    #[cfg(target_os = "linux")]
    let size = rdev::display_size().ok().map(|(w, h)| (w as u32, h as u32));
    #[cfg(not(target_os = "linux"))]
    let size = Enigo::new(&Settings {
        open_prompt_to_get_permissions: false,
        ..Default::default()
    })
    .ok()
    .and_then(|mouse| mouse.main_display().ok())
    .map(|(w, h)| (w as u32, h as u32))
    .or_else(|| rdev::display_size().ok().map(|(w, h)| (w as u32, h as u32)));
    size.filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((1920, 1080))
}

pub struct Worker {
    pub status: Arc<Mutex<String>>,
    pub stop: Arc<AtomicBool>,
    layout: Option<Arc<Mutex<Option<Vec<Screen>>>>>,
    thread: Option<thread::JoinHandle<()>>,
    pub connections: Arc<Mutex<Vec<Connection>>>,
}

#[derive(Clone, serde::Serialize)]
pub struct Connection {
    pub name: String,
    pub address: Option<SocketAddr>,
    pub online: bool,
    pub can_inject: bool,
}
impl Worker {
    fn new() -> Self {
        Self {
            status: Arc::new(Mutex::new("Starting…".into())),
            stop: Arc::new(AtomicBool::new(false)),
            layout: None,
            thread: None,
            connections: Arc::default(),
        }
    }
}
impl Worker {
    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }

    pub fn update_layout(&self, screens: &[Screen]) {
        if let Some(layout) = &self.layout {
            *layout.lock().unwrap() = Some(screens.to_vec());
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let joined = thread.join().is_ok();
            crate::diagnostics::event("session.stopped", serde_json::json!({"joined": joined}));
        }
    }
}

fn spawn(
    run: impl FnOnce(Arc<AtomicBool>, Arc<Mutex<String>>) -> Result<(), String> + Send + 'static,
) -> Worker {
    let mut worker = Worker::new();
    let status = worker.status.clone();
    let stop = worker.stop.clone();
    worker.thread = Some(thread::spawn(move || {
        if let Err(error) = run(stop, status.clone()) {
            crate::diagnostics::event("session.failed", serde_json::json!({}));
            eprintln!("Precy: {error}");
            *status.lock().unwrap() = error;
        }
    }));
    worker
}

pub fn client(
    port: u16,
    key: String,
    machine_id: String,
    shortcuts: crate::shortcuts::Profile,
    rules: Vec<crate::shortcuts::Rule>,
) -> Worker {
    spawn(move |stop, status| {
        let _activity = platform::latency_activity();
        let wire = Wire::new(port, &key)?;
        let (width, height) = display();
        let permission = platform::permissions(false);
        let mut injector = platform::Injector::new();
        let mut mapper = crate::shortcuts::Mapper::new(shortcuts, rules);
        let mut injection_errors = std::collections::HashSet::new();
        let injection_status = status.clone();
        let mdns = ServiceDaemon::new().map_err(|err| err.to_string())?;
        let host = hostname();
        let label = host.split('.').next().unwrap_or("precy");
        let props = [
            ("w", width.to_string()),
            ("h", height.to_string()),
            ("id", machine_id),
        ];
        let service = ServiceInfo::new(
            DISCOVERY,
            label,
            &format!("{label}.local."),
            "",
            port,
            &props[..],
        )
        .map_err(|err| err.to_string())?
        .enable_addr_auto();
        mdns.register(service).map_err(|err| err.to_string())?;
        let waiting = format!("Advertising {label}.local:{port} · {permission}");
        crate::diagnostics::event(
            "client.listening",
            serde_json::json!({"port": port, "permissions": permission}),
        );
        *status.lock().unwrap() = waiting.clone();
        run_client_link(
            wire,
            platform::input_bounds,
            stop,
            status,
            waiting,
            &permission,
            |event| match event {
                Some(event) => {
                    if let Some(event) = mapper.event(event, cfg!(target_os = "macos")) {
                        if let Err(error) = injector.apply(&event) {
                            if injection_errors.len() < 16 && injection_errors.insert(error.clone())
                            {
                                *injection_status.lock().unwrap() =
                                    format!("Input injection failed. {error}");
                                crate::diagnostics::event(
                                    "injection.failed",
                                    serde_json::json!({}),
                                );
                            }
                        }
                    }
                }
                None => {
                    injector.release();
                    mapper.clear();
                }
            },
        );
        let _ = mdns.shutdown();
        Ok(())
    })
}

fn run_client_link(
    mut wire: Wire,
    mut geometry: impl FnMut() -> platform::InputBounds,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<String>>,
    waiting: String,
    permission: &str,
    mut input: impl FnMut(Option<EventType>),
) {
    let mut bounds = geometry();
    let mut geometry_check = Instant::now();
    let mut challenge: Session = rand::random();
    let mut peer = None;
    let mut last_packet = Instant::now();
    let mut last_seq = 0;
    let mut ack = 0;
    let mut previous_position = None;
    while !stop.load(Ordering::Relaxed) {
        if geometry_check.elapsed() >= Duration::from_millis(250) {
            geometry_check = Instant::now();
            let current = geometry();
            if current != bounds {
                input(None);
                bounds = current;
                peer = None;
                challenge = rand::random();
                last_seq = 0;
                ack = 0;
                previous_position = None;
                crate::diagnostics::event(
                    "client.display_changed",
                    serde_json::json!({"width":bounds.width,"height":bounds.height}),
                );
                *status.lock().unwrap() =
                    "Display configuration changed; released input and waiting to reconnect".into();
            }
        }
        let (width, height) = (bounds.width.max(1), bounds.height.max(1));
        if peer.is_some() && last_packet.elapsed() > TIMEOUT {
            crate::diagnostics::event("client.timed_out", serde_json::json!({}));
            input(None);
            peer = None;
            challenge = rand::random();
            last_seq = 0;
            ack = 0;
            previous_position = None;
            *status.lock().unwrap() = waiting.clone();
        }
        if let Ok(Some((addr, session, seq, packet))) = wire.receive() {
            match packet {
                Packet::Hello if peer.is_none() || peer == Some((addr, session)) => {
                    wire.send(
                        addr,
                        &Packet::Ready {
                            host: session,
                            challenge,
                            width,
                            height,
                            ack,
                            can_inject: platform::injection_available(),
                        },
                    );
                }
                Packet::Input {
                    challenge: response,
                    position,
                    events,
                } if response == challenge
                    && seq > last_seq
                    && (peer.is_none() || peer == Some((addr, session))) =>
                {
                    if peer.is_none() {
                        crate::diagnostics::event(
                            "client.connected",
                            serde_json::json!({"host": addr}),
                        );
                        *status.lock().unwrap() = format!("Connected to {addr} · {permission}");
                    }
                    peer = Some((addr, session));
                    last_packet = Instant::now();
                    last_seq = seq;
                    let mut move_to =
                        |destination: Option<Position>,
                         input: &mut dyn FnMut(Option<EventType>)| {
                            if destination == previous_position {
                                return;
                            }
                            if let Some((x, y)) = destination {
                                input(Some(EventType::MouseMove {
                                    x: x.min(width - 1) as f64 + bounds.x as f64,
                                    y: y.min(height - 1) as f64 + bounds.y as f64,
                                }));
                            }
                            previous_position = destination;
                        };
                    for transition in events {
                        if transition.id == ack + 1 {
                            if transition.position.is_some() {
                                move_to(transition.position, &mut input);
                            }
                            input(Some(transition.event));
                            ack = transition.id;
                        }
                    }
                    move_to(position, &mut input);
                    wire.send(
                        addr,
                        &Packet::Ready {
                            host: session,
                            challenge,
                            width,
                            height,
                            ack,
                            can_inject: platform::injection_available(),
                        },
                    );
                }
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_micros(150));
        }
    }
    input(None);
}

struct Peer {
    screen: Screen,
    addr: SocketAddr,
    candidates: Vec<SocketAddr>,
    challenge: Option<Session>,
    can_inject: bool,
    reply: Option<Instant>,
    seq: u64,
    size: (u32, u32),
    events: VecDeque<Transition>,
    next_event: u64,
    position: Option<Position>,
}

impl Peer {
    fn push(&mut self, event: EventType) {
        self.next_event += 1;
        self.events.push_back(Transition {
            id: self.next_event,
            event,
            position: self.position,
        });
    }
    fn online(&self) -> bool {
        self.reply.is_some_and(|time| time.elapsed() < TIMEOUT)
    }
}

#[derive(Default)]
struct EscapeTaps {
    last: Option<Instant>,
    count: u8,
    down: bool,
}

impl EscapeTaps {
    fn press(&mut self, now: Instant) -> bool {
        if self.down {
            return false;
        }
        self.down = true;
        if self
            .last
            .is_none_or(|last| now.duration_since(last) > Duration::from_millis(350))
        {
            self.count = 0;
        }
        self.last = Some(now);
        self.count += 1;
        self.count == 5
    }

    fn release(&mut self) {
        self.down = false;
    }
}

struct Handoff {
    peer: usize,
    side: Side,
    x: f64,
    y: f64,
    held: Vec<EventType>,
    anchor: (f64, f64),
    warp_pending: bool,
    escape: EscapeTaps,
}

struct Host {
    peers: Vec<Peer>,
    active: Option<Handoff>,
    last: Option<(f64, f64)>,
    size: (f64, f64),
    blocked_until: Instant,
    enabled: bool,
    release_position: Option<(f64, f64)>,
    swallow_escape_release: bool,
}

impl Host {
    fn leave(&mut self) {
        if let Some(active) = self.active.take() {
            let peer = &mut self.peers[active.peer];
            peer.position = None;
            for event in active.held {
                match event {
                    EventType::KeyPress(key) => peer.push(EventType::KeyRelease(key)),
                    EventType::ButtonPress(button) => peer.push(EventType::ButtonRelease(button)),
                    _ => {}
                }
            }
            self.blocked_until = Instant::now() + Duration::from_millis(180);
        }
    }

    fn input(&mut self, event: &Event) -> bool {
        self.handle(event.event_type, None)
    }

    fn handle(&mut self, event: EventType, portal_delta: Option<(f64, f64)>) -> bool {
        let event = platform::wire_event(event);
        if !self.enabled {
            return true;
        }
        if self.swallow_escape_release && self.active.is_none() {
            match event {
                EventType::KeyRelease(Key::Escape) => {
                    self.swallow_escape_release = false;
                    return false;
                }
                EventType::KeyPress(Key::Escape) => return false,
                _ => {}
            }
        }
        let mut warp = None;
        if let EventType::MouseMove { x, y } = event {
            let previous = self.last.replace((x, y)).unwrap_or((x, y));
            let (w, h) = self.size;
            if let Some(active) = &mut self.active {
                if active.warp_pending
                    && (x - active.anchor.0).abs() < 1.0
                    && (y - active.anchor.1).abs() < 1.0
                {
                    active.warp_pending = false;
                    return false;
                }
                let (dx, dy) = portal_delta
                    .unwrap_or_else(|| platform::relative_motion(x, y, previous, active.anchor));
                active.x += dx;
                active.y += dy;
                let peer = &mut self.peers[active.peer];
                let Screen {
                    x: sx,
                    y: sy,
                    w: sw,
                    h: sh,
                    ..
                } = peer.screen;
                let exits = match active.side {
                    Side::Right => active.x < 0.0 && (0.0..h).contains(&(sy + active.y)),
                    Side::Left => active.x >= sw && (0.0..h).contains(&(sy + active.y)),
                    Side::Bottom => active.y < 0.0 && (0.0..w).contains(&(sx + active.x)),
                    Side::Top => active.y >= sh && (0.0..w).contains(&(sx + active.x)),
                };
                if exits {
                    warp = Some(match active.side {
                        Side::Right => (w - 3.0, sy + active.y),
                        Side::Left => (2.0, sy + active.y),
                        Side::Bottom => (sx + active.x, h - 3.0),
                        Side::Top => (sx + active.x, 2.0),
                    });
                    self.leave();
                } else {
                    active.x = active.x.clamp(0.0, sw - 0.01);
                    active.y = active.y.clamp(0.0, sh - 0.01);
                    peer.position = Some((
                        (active.x / sw * peer.size.0 as f64) as u32,
                        (active.y / sh * peer.size.1 as f64) as u32,
                    ));
                    if portal_delta.is_none() && platform::needs_anchor() {
                        warp = Some(active.anchor);
                        active.warp_pending = true;
                    }
                }
            } else if self.blocked_until <= Instant::now() {
                for (index, peer) in self.peers.iter_mut().enumerate() {
                    if !peer.online() || !peer.can_inject {
                        continue;
                    }
                    let Some(side) = peer.screen.portal(
                        w,
                        h,
                        x,
                        y,
                        portal_delta.unwrap_or((x - previous.0, y - previous.1)).0,
                        portal_delta.unwrap_or((x - previous.0, y - previous.1)).1,
                    ) else {
                        continue;
                    };
                    let screen = &peer.screen;
                    let (px, py) = match side {
                        Side::Right => (1.0, y - screen.y),
                        Side::Left => (screen.w - 2.0, y - screen.y),
                        Side::Bottom => (x - screen.x, 1.0),
                        Side::Top => (x - screen.x, screen.h - 2.0),
                    };
                    let anchor = ((w / 2.0).floor(), (h / 2.0).floor());
                    if portal_delta.is_none() {
                        warp = Some(anchor);
                    }
                    peer.position = Some((
                        (px / screen.w * peer.size.0 as f64) as u32,
                        (py / screen.h * peer.size.1 as f64) as u32,
                    ));
                    self.active = Some(Handoff {
                        peer: index,
                        side,
                        x: px,
                        y: py,
                        held: Vec::new(),
                        anchor,
                        warp_pending: platform::needs_anchor(),
                        escape: EscapeTaps::default(),
                    });
                    break;
                }
            }
            if let Some((x, y)) = warp {
                if portal_delta.is_some() {
                    self.release_position = Some((x, y));
                } else {
                    platform::warp(x, y);
                }
                return false;
            }
            return self.active.is_none();
        }

        if let Some(active) = &mut self.active {
            if event == EventType::KeyPress(Key::Escape) && active.escape.press(Instant::now()) {
                let anchor = active.anchor;
                self.leave();
                if portal_delta.is_some() {
                    self.release_position = Some(anchor);
                } else {
                    self.swallow_escape_release = true;
                    platform::warp(anchor.0, anchor.1);
                }
                eprintln!("Precy: control returned after five Escape presses");
                return false;
            }
            if event == EventType::KeyRelease(Key::Escape) {
                active.escape.release();
            }
            match event {
                EventType::KeyPress(_) | EventType::ButtonPress(_) => {
                    if !active.held.contains(&event) {
                        active.held.push(event);
                    }
                }
                EventType::KeyRelease(key) => {
                    active.held.retain(|held| *held != EventType::KeyPress(key))
                }
                EventType::ButtonRelease(button) => active
                    .held
                    .retain(|held| *held != EventType::ButtonPress(button)),
                _ => {}
            }
            self.peers[active.peer].push(event);
            return false;
        }
        true
    }
}

type CaptureSlot = Arc<Mutex<Option<Arc<Mutex<Host>>>>>;

fn capture_slot() -> &'static CaptureSlot {
    static SLOT: std::sync::OnceLock<CaptureSlot> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| Arc::new(Mutex::new(None)))
}

fn capture(status: Arc<Mutex<String>>, stop: Arc<AtomicBool>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let result = platform::grab(
            |event| {
                if let Some(host) = capture_slot().lock().unwrap().as_ref() {
                    if !host.lock().unwrap().input(&event) {
                        return None;
                    }
                }
                Some(event)
            },
            stop,
        );
        if let Err(error) = result {
            crate::diagnostics::event("capture.failed", serde_json::json!({"backend": "native"}));
            eprintln!("Precy: Input capture failed: {error}");
            *status.lock().unwrap() = format!("Input capture failed: {error}");
        }
    })
}

pub fn host(
    screens: Vec<(Screen, Vec<String>)>,
    secret: String,
    size: (u32, u32),
    mouse_hz: u16,
) -> Worker {
    let layout = Arc::new(Mutex::new(None::<Vec<Screen>>));
    let updates = layout.clone();
    let connections = Arc::new(Mutex::new(Vec::new()));
    let reports = connections.clone();
    let mut worker = spawn(move |stop, status| {
        let _activity = platform::latency_activity();
        let mut wire = Wire::new(0, &secret)?;
        let mut peers = Vec::new();
        let mut unresolved = Vec::new();
        for (screen, addresses) in screens {
            // Numeric endpoints and discovery addresses do not depend on a
            // potentially stalled system DNS resolver. Resolve the hostname
            // only when discovery has not supplied a usable interface.
            let mut candidates = Vec::new();
            for name in std::iter::once(&screen.name).chain(&addresses) {
                if let Ok(ip) = name.parse::<std::net::Ipv4Addr>() {
                    let addr = SocketAddr::from((ip, screen.port));
                    if !candidates.contains(&addr) {
                        candidates.push(addr);
                    }
                }
            }
            if candidates.is_empty() {
                if let Ok(addrs) = (screen.name.as_str(), screen.port).to_socket_addrs() {
                    candidates.extend(addrs.filter(SocketAddr::is_ipv4));
                }
            }
            if let Some(&addr) = candidates.first() {
                if peers.iter().any(|peer: &Peer| peer.addr == addr) {
                    continue;
                }
                peers.push(Peer {
                    screen,
                    addr,
                    candidates,
                    challenge: None,
                    can_inject: false,
                    reply: None,
                    seq: 0,
                    size: (1, 1),
                    events: VecDeque::new(),
                    next_event: 0,
                    position: None,
                });
            } else {
                unresolved.push(screen.name);
            }
        }
        if peers.is_empty() {
            return Err(format!(
                "No client address resolved. {}",
                unresolved.join(", ")
            ));
        }
        let host = Arc::new(Mutex::new(Host {
            peers,
            active: None,
            last: None,
            enabled: true,
            release_position: None,
            swallow_escape_release: false,
            size: (size.0 as f64, size.1 as f64),
            blocked_until: Instant::now(),
        }));
        *capture_slot().lock().unwrap() = Some(host.clone());
        *status.lock().unwrap() = "Host running · Esc ×5 returns control".into();
        #[cfg(target_os = "linux")]
        let capture_thread = if platform::wayland() {
            let (h, stop, status) = (host.clone(), stop.clone(), status.clone());
            thread::spawn(move || {
                let result = wayland::capture(h.clone(), stop);
                h.lock().unwrap().leave();
                if let Err(error) = result {
                    crate::diagnostics::event(
                        "capture.failed",
                        serde_json::json!({"backend": "wayland"}),
                    );
                    eprintln!("Precy: Input capture failed: {error}");
                    *status.lock().unwrap() = format!("Input capture failed: {error}");
                }
            })
        } else {
            capture(status.clone(), stop.clone())
        };
        #[cfg(not(target_os = "linux"))]
        let capture_thread = capture(status.clone(), stop.clone());
        let mut tick = Instant::now();
        let transfer_interval = Duration::from_secs_f64(1.0 / mouse_hz.clamp(125, 1000) as f64);
        let mut last_transfer = Instant::now() - transfer_interval;
        let mut ticks: u64 = 0;
        let mut reported = None;
        while !stop.load(Ordering::Relaxed) {
            {
                let mut h = host.lock().unwrap();
                if let Some(screens) = updates.lock().unwrap().take() {
                    h.leave();
                    for peer in &mut h.peers {
                        if let Some(screen) = screens.iter().find(|screen| {
                            screen.name == peer.screen.name && screen.port == peer.screen.port
                        }) {
                            peer.screen = screen.clone();
                        }
                    }
                }
                for _ in 0..128 {
                    let Ok(received) = wire.receive() else {
                        break;
                    };
                    let Some((
                        addr,
                        _,
                        seq,
                        Packet::Ready {
                            host,
                            challenge,
                            width,
                            height,
                            ack,
                            can_inject,
                        },
                    )) = received
                    else {
                        continue;
                    };
                    if host != wire.session || width == 0 || height == 0 {
                        continue;
                    }
                    let Some(peer) = h.peers.iter_mut().find(|peer| {
                        if peer.online() {
                            peer.addr == addr
                        } else {
                            peer.candidates.contains(&addr)
                        }
                    }) else {
                        continue;
                    };
                    if peer.challenge != Some(challenge) {
                        if peer.online() {
                            continue;
                        }
                        peer.challenge = Some(challenge);
                        peer.events.clear();
                        peer.next_event = 0;
                        peer.seq = 0;
                    }
                    if seq > peer.seq {
                        peer.can_inject = can_inject;
                        peer.addr = addr;
                        peer.seq = seq;
                        peer.reply = Some(Instant::now());
                        peer.size = (width, height);
                        while peer
                            .events
                            .front()
                            .is_some_and(|transition| transition.id <= ack)
                        {
                            peer.events.pop_front();
                        }
                    }
                }
                if let Some(active) = &h.active {
                    let peer = &h.peers[active.peer];
                    if !peer.online() || !peer.can_inject || peer.events.len() > 512 {
                        h.release_position = Some(active.anchor);
                        h.leave();
                        eprintln!("Precy: control returned after losing the client connection");
                    }
                }
                if last_transfer.elapsed() >= transfer_interval {
                    last_transfer += transfer_interval;
                    if last_transfer.elapsed() >= transfer_interval {
                        last_transfer = Instant::now();
                    }
                    for peer in &h.peers {
                        if let Some(challenge) = peer.challenge.filter(|_| peer.online()) {
                            wire.send(
                                peer.addr,
                                &Packet::Input {
                                    challenge,
                                    position: peer.position,
                                    events: peer.events.iter().take(32).copied().collect(),
                                },
                            );
                        }
                    }
                }
                for peer in &h.peers {
                    if !peer.online() && ticks.is_multiple_of(100) {
                        let attempt = (ticks / 100) as usize % peer.candidates.len();
                        wire.send(peer.candidates[attempt], &Packet::Hello);
                    }
                }
                if ticks.is_multiple_of(250) {
                    *reports.lock().unwrap() = h
                        .peers
                        .iter()
                        .map(|peer| Connection {
                            name: peer.screen.name.clone(),
                            address: Some(peer.addr),
                            online: peer.online(),
                            can_inject: peer.can_inject,
                        })
                        .chain(unresolved.iter().map(|name| Connection {
                            name: name.clone(),
                            address: None,
                            online: false,
                            can_inject: false,
                        }))
                        .collect();
                    let mut message = status.lock().unwrap();
                    if !message.starts_with("Input capture failed") {
                        let online = h.peers.iter().filter(|p| p.online()).count();
                        if reported != Some(online) {
                            crate::diagnostics::event(
                                "host.connections_changed",
                                serde_json::json!({"online": online, "configured": h.peers.len() + unresolved.len()}),
                            );
                            eprintln!(
                                "Precy: {online}/{} authenticated clients online",
                                h.peers.len()
                            );
                            reported = Some(online);
                        }
                        *message = format!(
                            "{online}/{} clients online · Esc ×5 returns control",
                            h.peers.len()
                        );
                        if !unresolved.is_empty() {
                            message.push_str(&format!(" · Unresolved: {}", unresolved.join(", ")));
                        }
                        if h.peers.len() == 1 && online == 0 {
                            message.push_str(&format!(" · Waiting for {}", h.peers[0].addr));
                        }
                    }
                }
            }
            ticks += 1;
            tick += TICK;
            let now = Instant::now();
            if tick > now {
                thread::sleep(tick - now);
            } else {
                tick = now;
            }
        }
        let mut h = host.lock().unwrap();
        h.enabled = false;
        h.leave();
        drop(h);
        *capture_slot().lock().unwrap() = None;
        drop(wire);
        // A compositor or its desktop portal can stop replying during
        // teardown. The UDP session is already closed at this point.
        let deadline = Instant::now() + Duration::from_millis(800);
        while !capture_thread.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if capture_thread.is_finished() {
            let _ = capture_thread.join();
        } else {
            crate::diagnostics::event("capture.shutdown_timed_out", serde_json::json!({}));
        }
        Ok(())
    });
    worker.layout = Some(layout);
    worker.connections = connections;
    worker
}

#[cfg(target_os = "linux")]
#[path = "wayland.rs"]
mod wayland;

pub fn probe(address: &str, port: u16, secret: &str) -> Result<(), String> {
    let addr = (address, port)
        .to_socket_addrs()
        .map_err(|error| error.to_string())?
        .find(SocketAddr::is_ipv4)
        .ok_or("No IPv4 address resolved")?;
    let mut wire = Wire::new(0, secret)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut attempt = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        if attempt.elapsed() >= Duration::from_millis(50) {
            wire.send(addr, &Packet::Hello);
            attempt = Instant::now();
        }
        if let Ok(Some((
            sender,
            _,
            _,
            Packet::Ready {
                host,
                width,
                height,
                ..
            },
        ))) = wire.receive()
        {
            if sender == addr && host == wire.session {
                println!("Authenticated UDP response from {addr} · {width} × {height}");
                return Ok(());
            }
        }
        thread::sleep(TICK);
    }
    Err(format!("No authenticated UDP response from {addr}"))
}

pub fn benchmark(address: &str, port: u16, secret: &str) -> Result<serde_json::Value, String> {
    let addr = (address, port)
        .to_socket_addrs()
        .map_err(|error| error.to_string())?
        .find(SocketAddr::is_ipv4)
        .ok_or("No IPv4 address resolved")?;
    let mut samples = Vec::new();
    for _ in 0..100 {
        let mut wire = Wire::new(0, secret)?;
        let sent = Instant::now();
        wire.send(addr, &Packet::Hello);
        while sent.elapsed() < Duration::from_millis(100) {
            if let Ok(Some((sender, _, _, Packet::Ready { host, .. }))) = wire.receive() {
                if sender == addr && host == wire.session {
                    samples.push(sent.elapsed().as_secs_f64() * 1000.0);
                    break;
                }
            }
            thread::sleep(Duration::from_micros(100));
        }
        thread::sleep(Duration::from_millis(2));
    }
    if samples.is_empty() {
        return Err(
            "No authenticated response. Stop any active host before benchmarking the idle client."
                .into(),
        );
    }
    samples.sort_by(f64::total_cmp);
    let percentile =
        |fraction: f64| samples[((samples.len() - 1) as f64 * fraction).round() as usize];
    let report = serde_json::json!({
        "measurement":"authenticated UDP ready-response RTT; excludes input injection and video",
        "attempts":100, "responses":samples.len(), "lost":100-samples.len(),
        "median_ms":percentile(0.5), "p95_ms":percentile(0.95), "p99_ms":percentile(0.99),
        "max_ms":samples.last(), "peer":addr.to_string(),
    });
    crate::diagnostics::event("benchmark.completed", report.clone());
    Ok(report)
}

/// Explicit integration test only: point it at the dedicated input test window.
/// Does not capture, inspect or log user input or clipboard data.
pub fn check_input(
    address: &str,
    port: u16,
    secret: &str,
    position: Position,
) -> Result<serde_json::Value, String> {
    if position.0 > 16364 || position.1 > 16364 {
        return Err("Input test coordinates exceed the supported desktop bounds".into());
    }
    let addr = (address, port)
        .to_socket_addrs()
        .map_err(|error| error.to_string())?
        .find(SocketAddr::is_ipv4)
        .ok_or("No IPv4 address resolved")?;
    let mut wire = Wire::new(0, secret)?;
    wire.send(addr, &Packet::Hello);
    let challenge = loopback_ready(&wire, addr, 0, Duration::from_secs(2))?;
    let (x, y) = position;
    let events = [
        (EventType::ButtonPress(rdev::Button::Left), Some((x, y))),
        (
            EventType::MouseMove {
                x: (x + 20) as f64,
                y: (y + 20) as f64,
            },
            Some((x + 20, y + 20)),
        ),
        (
            EventType::ButtonRelease(rdev::Button::Left),
            Some((x + 20, y + 20)),
        ),
        (
            EventType::Wheel {
                delta_x: 0,
                delta_y: 3,
            },
            None,
        ),
        (EventType::KeyPress(Key::ShiftLeft), None),
        (
            EventType::ButtonPress(rdev::Button::Left),
            Some((x + 20, y + 20)),
        ),
        (
            EventType::ButtonRelease(rdev::Button::Left),
            Some((x + 20, y + 20)),
        ),
        (EventType::KeyRelease(Key::ShiftLeft), None),
        (EventType::KeyPress(Key::KeyA), None),
        (EventType::KeyRelease(Key::KeyA), None),
        // Intentionally leave this key held; the receiver must release it
        // after the test socket disappears, without a key-up packet.
        (EventType::KeyPress(Key::KeyA), None),
    ];
    let mut samples = Vec::new();
    for (index, (event, position)) in events.into_iter().enumerate() {
        let id = index as u64 + 1;
        let packet = Packet::Input {
            challenge,
            position,
            events: vec![Transition {
                id,
                event,
                position,
            }],
        };
        let sent = Instant::now();
        // Repeated transitions are safe: the receiver acknowledges each ID
        // once and suppresses duplicates. Bound retries to two seconds.
        loop {
            wire.send(addr, &packet);
            if loopback_ready(&wire, addr, id, Duration::from_millis(100)).is_ok() {
                break;
            }
            if sent.elapsed() > Duration::from_secs(2) {
                return Err("Input test acknowledgment timed out".into());
            }
        }
        samples.push(sent.elapsed().as_secs_f64() * 1000.0);
        thread::sleep(Duration::from_millis(80));
    }
    drop(wire);
    thread::sleep(TIMEOUT + Duration::from_millis(150));
    samples.sort_by(f64::total_cmp);
    Ok(
        serde_json::json!({"measurement":"input transition acknowledgment RTT, including receiver injection calls; not physical presentation latency",
        "transitions":samples.len(),"median_ms":samples[samples.len()/2],"max_ms":samples.last(),"disconnect_release_waited_ms":500}),
    )
}

/// Exercise the production receiver without input injection or LAN discovery.
pub fn check_loopback() -> Result<(), String> {
    let key = hex::encode(rand::random::<[u8; 32]>());
    let receiver = Wire::bind(("127.0.0.1", 0), &key)?;
    let address = receiver
        .socket
        .local_addr()
        .map_err(|error| error.to_string())?;
    let mut sender = Wire::bind(("127.0.0.1", 0), &key)?;
    let (deliver, delivered) = std::sync::mpsc::channel();
    let worker = spawn(move |stop, status| {
        run_client_link(
            receiver,
            || platform::InputBounds {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            stop,
            status,
            "Waiting".into(),
            "Test",
            |event| {
                let _ = deliver.send(event);
            },
        );
        Ok(())
    });
    let wait = Duration::from_secs(2);
    sender.send(address, &Packet::Hello);
    let challenge = loopback_ready(&sender, address, 0, wait)?;
    let transition = Transition {
        id: 1,
        event: EventType::KeyPress(Key::KeyA),
        position: None,
    };
    let packet = Packet::Input {
        challenge,
        position: None,
        events: vec![transition],
    };
    sender.send(address, &packet);
    loopback_ready(&sender, address, 1, wait)?;
    if delivered.recv_timeout(wait).ok() != Some(Some(transition.event)) {
        return Err("Client did not deliver the test transition".into());
    }
    sender.send(address, &packet);
    loopback_ready(&sender, address, 1, wait)?;
    let release = Transition {
        id: 2,
        event: EventType::KeyRelease(Key::KeyA),
        position: None,
    };
    let button = Transition {
        id: 3,
        event: EventType::ButtonPress(rdev::Button::Left),
        position: None,
    };
    // Lose transition 2, deliver 3 out of order, then retransmit the ordered
    // batch including the already acknowledged transition 1.
    sender.send(
        address,
        &Packet::Input {
            challenge,
            position: None,
            events: vec![button],
        },
    );
    loopback_ready(&sender, address, 1, wait)?;
    sender.send(
        address,
        &Packet::Input {
            challenge,
            position: None,
            events: vec![transition, release, button],
        },
    );
    loopback_ready(&sender, address, 3, wait)?;
    if delivered.recv_timeout(wait).ok() != Some(Some(release.event))
        || delivered.recv_timeout(wait).ok() != Some(Some(button.event))
    {
        return Err("Client failed ordered recovery after a lost transition".into());
    }
    if delivered.recv_timeout(wait).ok() != Some(None) {
        return Err("Client repeated the transition or failed to release on timeout".into());
    }
    sender.send(address, &Packet::Hello);
    if loopback_ready(&sender, address, 0, wait)? == challenge {
        return Err("Client reused its session challenge after a timeout".into());
    }
    drop(worker);
    std::net::UdpSocket::bind(address).map_err(|error| error.to_string())?;
    Ok(())
}

fn loopback_ready(
    wire: &Wire,
    address: SocketAddr,
    ack: u64,
    timeout: Duration,
) -> Result<Session, String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(Some((
            peer,
            _,
            _,
            Packet::Ready {
                host,
                challenge,
                ack: got,
                ..
            },
        ))) = wire.receive()
        {
            if peer == address && host == wire.session && got == ack {
                return Ok(challenge);
            }
        }
        thread::sleep(TICK);
    }
    Err(format!(
        "No authenticated loopback reply acknowledging transition {ack}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn client_hotplug_releases_input_and_maps_negative_desktop_origin() {
        let key = hex::encode(rand::random::<[u8; 32]>());
        let receiver = Wire::bind(("127.0.0.1", 0), &key).unwrap();
        let address = receiver.socket.local_addr().unwrap();
        let mut sender = Wire::bind(("127.0.0.1", 0), &key).unwrap();
        let geometry = Arc::new(Mutex::new(platform::InputBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }));
        let (deliver, delivered) = std::sync::mpsc::channel();
        let changed = geometry.clone();
        let worker = spawn(move |stop, status| {
            run_client_link(
                receiver,
                || *changed.lock().unwrap(),
                stop,
                status,
                "Waiting".into(),
                "Test",
                |event| {
                    let _ = deliver.send(event);
                },
            );
            Ok(())
        });
        sender.send(address, &Packet::Hello);
        let challenge = loopback_ready(&sender, address, 0, Duration::from_secs(1)).unwrap();
        sender.send(
            address,
            &Packet::Input {
                challenge,
                position: None,
                events: vec![Transition {
                    id: 1,
                    event: EventType::KeyPress(Key::KeyA),
                    position: None,
                }],
            },
        );
        assert_eq!(
            delivered.recv_timeout(Duration::from_secs(1)).unwrap(),
            Some(EventType::KeyPress(Key::KeyA))
        );
        *geometry.lock().unwrap() = platform::InputBounds {
            x: -1920,
            y: 0,
            width: 3840,
            height: 1080,
        };
        assert_eq!(
            delivered.recv_timeout(Duration::from_secs(1)).unwrap(),
            None,
            "hotplug must release held input"
        );
        sender.send(
            address,
            &Packet::Input {
                challenge,
                position: Some((0, 0)),
                events: Vec::new(),
            },
        );
        assert!(
            delivered.recv_timeout(Duration::from_millis(50)).is_err(),
            "old geometry challenge must not inject"
        );
        sender.send(address, &Packet::Hello);
        let fresh = loopback_ready(&sender, address, 0, Duration::from_secs(1)).unwrap();
        assert_ne!(fresh, challenge);
        sender.send(
            address,
            &Packet::Input {
                challenge: fresh,
                position: Some((0, 0)),
                events: Vec::new(),
            },
        );
        assert_eq!(
            delivered.recv_timeout(Duration::from_secs(1)).unwrap(),
            Some(EventType::MouseMove { x: -1920.0, y: 0.0 })
        );
        drop(worker);
    }

    #[test]
    fn client_link_authenticates_deduplicates_releases_and_reconnects() {
        check_loopback().unwrap();
    }

    #[test]
    fn dropping_worker_releases_its_listener_before_returning() {
        let (ready, listener) = std::sync::mpsc::channel();
        let worker = spawn(move |stop, _| {
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            ready.send(socket.local_addr().unwrap()).unwrap();
            while !stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(1));
            }
            drop(socket);
            Ok(())
        });
        let address = listener.recv_timeout(Duration::from_secs(1)).unwrap();
        drop(worker);
        assert!(std::net::UdpSocket::bind(address).is_ok());
    }

    #[test]
    fn escape_requires_five_fast_distinct_presses() {
        let mut escape = EscapeTaps::default();
        let now = Instant::now();
        assert!(!escape.press(now));
        assert!(!escape.press(now + Duration::from_millis(20)));
        escape.release();
        let restart = now + Duration::from_millis(500);
        for offset in [0, 80, 160, 240] {
            assert!(!escape.press(restart + Duration::from_millis(offset)));
            escape.release();
        }
        assert!(escape.press(restart + Duration::from_millis(320)));
    }
}
