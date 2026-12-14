use crate::{
    layout::{Action, Direction, Rect, Screen, Switching},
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
    switching: Option<Arc<Mutex<Option<Switching>>>>,
    thread: Option<thread::JoinHandle<()>>,
    pub connections: Arc<Mutex<Vec<Connection>>>,
    /// Name of the computer that currently has the pointer (host only).
    pub focus: Arc<Mutex<Focus>>,
    /// Actions requested by the UI, run on the host loop.
    pub actions: Arc<Mutex<Vec<Action>>>,
}

#[derive(Clone, Default, serde::Serialize)]
pub struct Focus {
    pub screen: Option<String>,
    pub locked: bool,
    pub switches: u64,
}

#[derive(Clone, serde::Serialize)]
pub struct Connection {
    pub name: String,
    pub address: Option<SocketAddr>,
    pub online: bool,
    pub can_inject: bool,
    pub rtt_ms: Option<f64>,
}
impl Worker {
    fn new() -> Self {
        Self {
            status: Arc::new(Mutex::new("Starting…".into())),
            stop: Arc::new(AtomicBool::new(false)),
            layout: None,
            switching: None,
            thread: None,
            connections: Arc::default(),
            focus: Arc::default(),
            actions: Arc::default(),
        }
    }
}
impl Worker {
    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }

    /// Apply a new layout to a running host without reconnecting. Returns
    /// false when this worker cannot take it live.
    pub fn update_layout(&self, screens: &[Screen]) -> bool {
        match &self.layout {
            Some(layout) if !self.is_finished() => {
                *layout.lock().unwrap() = Some(screens.to_vec());
                true
            }
            _ => false,
        }
    }

    pub fn update_switching(&self, switching: &Switching) -> bool {
        match &self.switching {
            Some(slot) if !self.is_finished() => {
                *slot.lock().unwrap() = Some(switching.clone());
                true
            }
            _ => false,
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
        let mut props = vec![
            ("w", width.to_string()),
            ("h", height.to_string()),
            ("id", machine_id),
            ("os", std::env::consts::OS.to_string()),
            ("v", env!("CARGO_PKG_VERSION").to_string()),
            ("scale", format!("{:.2}", platform::display_scale())),
        ];
        if let Some((mm_w, mm_h)) = platform::physical_size() {
            props.push(("mmw", format!("{mm_w:.0}")));
            props.push(("mmh", format!("{mm_h:.0}")));
        }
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
        // Display geometry queries can take milliseconds (WindowServer, X
        // round trips). Poll them off the input path.
        let bounds = Arc::new(Mutex::new(platform::input_bounds()));
        let watcher = {
            let (bounds, stop) = (bounds.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(500));
                    let current = platform::input_bounds();
                    *bounds.lock().unwrap() = current;
                }
            })
        };
        run_client_link(
            wire,
            move || *bounds.lock().unwrap(),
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
        let _ = watcher.join();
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
    // Block on the socket (with a short timeout) instead of sleep-polling,
    // so each packet is handled the moment it arrives.
    let _ = wire.socket.set_nonblocking(false);
    let _ = wire.socket.set_read_timeout(Some(Duration::from_millis(2)));
    let mut challenge: Session = rand::random();
    let mut peer: Option<(SocketAddr, Session)> = None;
    let mut last_packet = Instant::now();
    let mut last_seq = 0;
    let mut ack = 0;
    let mut previous_position = None;
    while !stop.load(Ordering::Relaxed) {
        if geometry_check.elapsed() >= Duration::from_millis(100) {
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
                Packet::Hello
                    if peer.is_some_and(|(current, old)| {
                        current.ip() == addr.ip() && old != session
                    }) =>
                {
                    // The same host restarted its session: release anything
                    // held for the old one and answer the new one now
                    // instead of waiting for the old session to time out.
                    input(None);
                    peer = None;
                    challenge = rand::random();
                    last_seq = 0;
                    ack = 0;
                    previous_position = None;
                    crate::diagnostics::event("client.host_restarted", serde_json::json!({}));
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
    sent: Option<Instant>,
    rtt_ms: Option<f64>,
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
    fn usable(&self) -> bool {
        self.online() && self.can_inject && self.screen.options.enabled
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

/// Pseudo key codes the Linux grab reports for 3/4-finger touchpad swipes.
const GESTURE_BASE: u32 = 0x20000;

struct Handoff {
    peer: usize,
    /// Pointer position in layout space (host pixels).
    x: f64,
    y: f64,
    held: Vec<EventType>,
    anchor: (f64, f64),
    warp_pending: bool,
    escape: EscapeTaps,
    last_motion: Instant,
    wheel: (f64, f64),
    /// Source keys whose mapped targets are currently held.
    mapped: Vec<(Key, Key)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

struct EdgeContact {
    edge: Edge,
    since: Instant,
    allowed: bool,
}

struct Host {
    peers: Vec<Peer>,
    active: Option<Handoff>,
    last: Option<(f64, f64)>,
    size: (f64, f64),
    enabled: bool,
    /// Wayland portal mode: where the compositor should place the cursor on
    /// release. Native backends warp directly.
    release_position: Option<(f64, f64)>,
    swallow: Vec<Key>,
    switching: Switching,
    locked: bool,
    pressed: Vec<Key>,
    contact: Option<EdgeContact>,
    last_tap: Option<(Edge, Instant)>,
    portal: bool,
    switches: u64,
    waker: Option<thread::Thread>,
}

fn accelerate(delta: (f64, f64), elapsed: Duration, options: &crate::layout::ScreenOptions, raw: bool) -> (f64, f64) {
    let mut factor = options.speed;
    if raw && options.acceleration {
        let ms = (elapsed.as_secs_f64() * 1000.0).clamp(0.5, 16.0);
        let velocity = delta.0.hypot(delta.1) / ms;
        factor *= (0.55 + 0.30 * velocity).clamp(0.55, 3.0);
    }
    (delta.0 * factor, delta.1 * factor)
}

impl Host {
    fn new(peers: Vec<Peer>, size: (f64, f64), switching: Switching, portal: bool) -> Self {
        Self {
            peers,
            active: None,
            last: None,
            size,
            enabled: true,
            release_position: None,
            swallow: Vec::new(),
            switching,
            locked: false,
            pressed: Vec::new(),
            contact: None,
            last_tap: None,
            portal,
            switches: 0,
            waker: None,
        }
    }

    fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker.unpark();
        }
    }

    fn host_rect(&self) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            w: self.size.0,
            h: self.size.1,
        }
    }

    fn active_name(&self) -> Option<String> {
        self.active
            .as_ref()
            .map(|active| self.peers[active.peer].screen.name.clone())
    }

    /// Release everything held on the active computer and forget it.
    fn leave(&mut self) {
        if let Some(active) = self.active.take() {
            let peer = &mut self.peers[active.peer];
            for event in active.held.into_iter().rev() {
                match event {
                    EventType::KeyPress(key) => peer.push(EventType::KeyRelease(key)),
                    EventType::ButtonPress(button) => peer.push(EventType::ButtonRelease(button)),
                    _ => {}
                }
            }
            peer.position = None;
            self.wake();
        }
    }

    /// Return control to this computer with the cursor at `position`.
    fn go_home(&mut self, position: (f64, f64)) {
        if self.active.is_none() {
            return;
        }
        self.leave();
        self.switches += 1;
        let rect = self.host_rect();
        let position = rect.clamp(position);
        let position = (position.0.floor(), position.1.floor());
        if self.portal {
            self.release_position = Some(position);
        } else {
            platform::remote_end(position);
        }
    }

    fn sync_position(&mut self) {
        if let Some(active) = &self.active {
            let peer = &mut self.peers[active.peer];
            let rect = peer.screen.rect();
            peer.position = Some((
                ((active.x - rect.x) / rect.w * peer.size.0 as f64).clamp(0.0, peer.size.0.saturating_sub(1) as f64) as u32,
                ((active.y - rect.y) / rect.h * peer.size.1 as f64).clamp(0.0, peer.size.1.saturating_sub(1) as f64) as u32,
            ));
        }
        self.wake();
    }

    /// Give `index` the pointer at layout position `point`.
    fn enter(&mut self, index: usize, point: (f64, f64)) {
        let from_host = self.active.is_none();
        self.leave();
        let point = self.peers[index].screen.rect().clamp(point);
        let anchor = ((self.size.0 / 2.0).floor(), (self.size.1 / 2.0).floor());
        self.active = Some(Handoff {
            peer: index,
            x: point.0,
            y: point.1,
            held: Vec::new(),
            anchor,
            warp_pending: platform::needs_anchor(),
            escape: EscapeTaps::default(),
            last_motion: Instant::now(),
            wheel: (0.0, 0.0),
            mapped: Vec::new(),
        });
        self.switches += 1;
        self.sync_position();
        if from_host && !self.portal {
            platform::remote_begin(anchor);
        }
    }

    fn at_edge(&self, (x, y): (f64, f64), (dx, dy): (f64, f64)) -> Option<Edge> {
        let (w, h) = self.size;
        if x >= w - 1.5 && dx > 0.0 {
            Some(Edge::Right)
        } else if x <= 0.5 && dx < 0.0 {
            Some(Edge::Left)
        } else if y >= h - 1.5 && dy > 0.0 {
            Some(Edge::Bottom)
        } else if y <= 0.5 && dy < 0.0 {
            Some(Edge::Top)
        } else {
            None
        }
    }

    /// Find the client just beyond `edge` at the host cursor `(x, y)`.
    fn neighbor(&self, edge: Edge, (x, y): (f64, f64)) -> Option<(usize, (f64, f64))> {
        let (w, h) = self.size;
        let point = match edge {
            Edge::Right => (w + 0.5, y),
            Edge::Left => (-0.5, y),
            Edge::Bottom => (x, h + 0.5),
            Edge::Top => (x, -0.5),
        };
        let gap = self.switching.edge_gap;
        let host = self.host_rect();
        self.peers
            .iter()
            .enumerate()
            .filter(|(_, peer)| peer.usable())
            .find(|(_, peer)| {
                let rect = peer.screen.rect();
                // Only screens beside this edge, never ones overlapping the host.
                let beside = match edge {
                    Edge::Right => rect.x >= w - gap,
                    Edge::Left => rect.x + rect.w <= gap,
                    Edge::Bottom => rect.y >= h - gap,
                    Edge::Top => rect.y + rect.h <= gap,
                };
                beside && !rect.overlaps(&host.grown(-gap.min(1.0))) && rect.grown(gap).contains(point)
            })
            .map(|(index, peer)| (index, peer.screen.rect().clamp(point)))
    }

    fn in_dead_corner(&self, (x, y): (f64, f64)) -> bool {
        let corner = self.switching.dead_corner as f64;
        let (w, h) = self.size;
        corner > 0.0 && (x < corner || x > w - 1.0 - corner) && (y < corner || y > h - 1.0 - corner)
    }

    /// Pointer motion while this computer has control. Returns whether the
    /// event should reach local applications.
    fn try_enter(&mut self, position: (f64, f64), delta: (f64, f64)) -> bool {
        let Some(edge) = self.at_edge(position, delta) else {
            self.contact = None;
            return false;
        };
        if self.locked || self.in_dead_corner(position) {
            return false;
        }
        let Some((index, point)) = self.neighbor(edge, position) else {
            return false;
        };
        let now = Instant::now();
        let fresh = self.contact.as_ref().is_none_or(|contact| contact.edge != edge);
        if fresh {
            let mut allowed = true;
            if self.switching.double_tap_ms > 0 {
                let window = Duration::from_millis(self.switching.double_tap_ms as u64);
                allowed = self
                    .last_tap
                    .is_some_and(|(tap, time)| tap == edge && now.duration_since(time) <= window);
                self.last_tap = if allowed { None } else { Some((edge, now)) };
            }
            self.contact = Some(EdgeContact {
                edge,
                since: now,
                allowed,
            });
        }
        let contact = self.contact.as_ref().unwrap();
        if !contact.allowed {
            return false;
        }
        if !self.portal
            && now.duration_since(contact.since) < Duration::from_millis(self.switching.delay_ms as u64)
        {
            return false;
        }
        self.contact = None;
        self.enter(index, point);
        true
    }

    /// Relative pointer motion while a client has control.
    fn move_remote(&mut self, delta: (f64, f64), raw: bool) {
        let Some(active) = &mut self.active else {
            return;
        };
        let now = Instant::now();
        let elapsed = now.duration_since(active.last_motion);
        active.last_motion = now;
        let options = &self.peers[active.peer].screen.options;
        let (dx, dy) = accelerate(delta, elapsed, options, raw);
        let point = (active.x + dx, active.y + dy);
        let current = self.peers[active.peer].screen.rect();
        if current.contains(point) || self.locked {
            let point = current.clamp(point);
            active.x = point.0;
            active.y = point.1;
            self.sync_position();
            return;
        }
        let gap = self.switching.edge_gap;
        let current_index = active.peer;
        // Leaving through an edge: prefer a directly touching computer.
        let exit = |rect: &Rect| rect.grown(gap).contains(point) && !rect.overlaps(&current);
        if self.host_rect().contains(point) || exit(&self.host_rect()) {
            self.go_home(point);
            return;
        }
        if let Some(index) = self
            .peers
            .iter()
            .enumerate()
            .find(|(index, peer)| *index != current_index && peer.usable() && exit(&peer.screen.rect()))
            .map(|(index, _)| index)
        {
            crate::diagnostics::trace("input.switched", serde_json::json!({"to": self.peers[index].screen.name}));
            self.enter(index, point);
            return;
        }
        let active = self.active.as_mut().unwrap();
        let point = current.clamp(point);
        active.x = point.0;
        active.y = point.1;
        self.sync_position();
    }

    /// A pointer move from a native capture backend.
    fn motion(&mut self, position: Option<(f64, f64)>, delta: (f64, f64), raw: bool) -> bool {
        if !self.enabled {
            return true;
        }
        if let Some(active) = &mut self.active {
            if let Some(position) = position {
                if active.warp_pending
                    && (position.0 - active.anchor.0).abs() < 1.0
                    && (position.1 - active.anchor.1).abs() < 1.0
                {
                    active.warp_pending = false;
                    return false;
                }
            }
            self.move_remote(delta, raw);
            if let Some(active) = &mut self.active {
                if platform::needs_anchor() && !self.portal {
                    platform::warp(active.anchor.0, active.anchor.1);
                    active.warp_pending = true;
                }
            }
            return false;
        }
        match position {
            Some(position) => !self.try_enter(position, delta),
            None => true,
        }
    }

    fn cycle(&mut self) {
        let start = self.active.as_ref().map_or(0, |active| active.peer + 1);
        let count = self.peers.len();
        let next = (0..count)
            .map(|offset| (start + offset) % (count + 1))
            .find(|&index| index < count && self.peers[index].usable());
        match next {
            Some(index) if self.active.as_ref().is_none_or(|active| active.peer != index) => {
                let rect = self.peers[index].screen.rect();
                self.enter(index, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
            }
            _ => {
                let center = (self.size.0 / 2.0, self.size.1 / 2.0);
                self.go_home(center);
            }
        }
    }

    fn run(&mut self, action: &Action) {
        crate::diagnostics::trace("input.action", serde_json::json!({"action": action}));
        match action {
            Action::Home => {
                let center = (self.size.0 / 2.0, self.size.1 / 2.0);
                self.go_home(center);
            }
            Action::Lock => self.locked = !self.locked,
            Action::Next if !self.portal => self.cycle(),
            Action::SwitchTo { screen } if !self.portal => {
                if let Some(index) = self
                    .peers
                    .iter()
                    .position(|peer| peer.screen.name == *screen && peer.usable())
                {
                    let rect = self.peers[index].screen.rect();
                    self.enter(index, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
                }
            }
            Action::SendKeys { keys } => {
                if let Some(active) = &self.active {
                    let peer = &mut self.peers[active.peer];
                    for key in keys {
                        peer.push(EventType::KeyPress(*key));
                    }
                    for key in keys.iter().rev() {
                        peer.push(EventType::KeyRelease(*key));
                    }
                }
            }
            _ => {}
        }
    }

    /// Native capture entry point.
    fn input(&mut self, event: &Event) -> bool {
        let event = platform::wire_event(event.event_type);
        if let EventType::MouseMove { x, y } = event {
            let previous = self.last.replace((x, y)).unwrap_or((x, y));
            let anchor = self.active.as_ref().map(|active| active.anchor);
            let delta = platform::motion_delta(x, y, previous, anchor);
            return self.motion(Some((x, y)), delta, platform::raw_motion());
        }
        self.key_or_button(event)
    }

    /// Wayland portal entry point (kept for the input-capture backend).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn handle(&mut self, event: EventType, portal_delta: Option<(f64, f64)>) -> bool {
        let event = platform::wire_event(event);
        match (event, portal_delta) {
            (EventType::MouseMove { x, y }, Some(delta)) => {
                if self.active.is_some() {
                    self.move_remote(delta, false);
                    false
                } else {
                    self.contact = None;
                    !self.try_enter((x, y), delta)
                }
            }
            _ => self.key_or_button(event),
        }
    }

    /// Keys, buttons and wheel. Returns whether the host keeps the event.
    fn key_or_button(&mut self, event: EventType) -> bool {
        if !self.enabled {
            return true;
        }
        if let EventType::KeyRelease(key) = event {
            self.pressed.retain(|held| *held != key);
            if let Some(index) = self.swallow.iter().position(|held| *held == key) {
                self.swallow.remove(index);
                if let Some(active) = &mut self.active {
                    if key == Key::Escape {
                        active.escape.release();
                    }
                }
                return false;
            }
        }
        if let EventType::KeyPress(Key::Unknown(code)) = event {
            if code >= GESTURE_BASE {
                let fingers = ((code - GESTURE_BASE) / 10) as u8;
                let direction = match (code - GESTURE_BASE) % 10 {
                    0 => Direction::Left,
                    1 => Direction::Right,
                    2 => Direction::Up,
                    _ => Direction::Down,
                };
                if let Some(gesture) = self
                    .switching
                    .gestures
                    .iter()
                    .find(|gesture| gesture.fingers == fingers && gesture.direction == direction)
                    .cloned()
                {
                    self.run(&gesture.action);
                }
                return self.active.is_none();
            }
        }
        if let EventType::KeyRelease(Key::Unknown(code)) = event {
            if code >= GESTURE_BASE {
                return self.active.is_none();
            }
        }
        if let EventType::KeyPress(key) = event {
            if !self.pressed.contains(&key) {
                self.pressed.push(key);
                if let Some(hotkey) = self
                    .switching
                    .hotkeys
                    .iter()
                    .find(|hotkey| {
                        hotkey.keys.contains(&key)
                            && hotkey.keys.len() == self.pressed.len()
                            && hotkey.keys.iter().all(|key| self.pressed.contains(key))
                    })
                    .cloned()
                {
                    self.swallow.push(key);
                    self.run(&hotkey.action);
                    return false;
                }
            } else if self.swallow.contains(&key) {
                return false;
            }
        }
        let Some(active) = &mut self.active else {
            return true;
        };
        if self.switching.escape_return
            && event == EventType::KeyPress(Key::Escape)
            && active.escape.press(Instant::now())
        {
            let anchor = active.anchor;
            self.swallow.push(Key::Escape);
            self.go_home(anchor);
            crate::diagnostics::trace("input.escape_return", serde_json::json!({}));
            return false;
        }
        if event == EventType::KeyRelease(Key::Escape) {
            active.escape.release();
        }
        let options = &self.peers[active.peer].screen.options;
        let event = match event {
            EventType::KeyPress(source) => {
                let target = active
                    .mapped
                    .iter()
                    .find(|(from, _)| *from == source)
                    .map(|(_, to)| *to)
                    .or_else(|| options.key_map.iter().find(|rule| rule.from == source).map(|rule| rule.to))
                    .unwrap_or(source);
                if target != source && !active.mapped.contains(&(source, target)) {
                    active.mapped.push((source, target));
                }
                EventType::KeyPress(target)
            }
            EventType::KeyRelease(source) => {
                match active.mapped.iter().position(|(from, _)| *from == source) {
                    Some(index) => EventType::KeyRelease(active.mapped.remove(index).1),
                    None => event,
                }
            }
            EventType::Wheel { delta_x, delta_y } => {
                if delta_x == 0 && delta_y == 0 {
                    return false;
                }
                let sign = |invert: bool| if invert { -1.0 } else { 1.0 };
                active.wheel.0 += delta_x as f64 * options.scroll_speed * sign(options.invert_hscroll);
                active.wheel.1 += delta_y as f64 * options.scroll_speed * sign(options.invert_scroll);
                let (x, y) = (active.wheel.0.trunc(), active.wheel.1.trunc());
                active.wheel.0 -= x;
                active.wheel.1 -= y;
                if x == 0.0 && y == 0.0 {
                    return false;
                }
                EventType::Wheel {
                    delta_x: x as i64,
                    delta_y: y as i64,
                }
            }
            other => other,
        };
        match event {
            EventType::KeyPress(_) | EventType::ButtonPress(_) => {
                if !active.held.contains(&event) {
                    active.held.push(event);
                }
            }
            EventType::KeyRelease(key) => active.held.retain(|held| *held != EventType::KeyPress(key)),
            EventType::ButtonRelease(button) => {
                active.held.retain(|held| *held != EventType::ButtonPress(button))
            }
            _ => {}
        }
        self.peers[active.peer].push(event);
        self.wake();
        false
    }
}

type CaptureSlot = Arc<Mutex<Option<Arc<Mutex<Host>>>>>;

fn capture_slot() -> &'static CaptureSlot {
    static SLOT: std::sync::OnceLock<CaptureSlot> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| Arc::new(Mutex::new(None)))
}

/// Events from secondary capture paths (the X11 pointer grab).
pub(crate) fn remote_pointer(event: platform::RemotePointer) {
    let slot = capture_slot().lock().unwrap().clone();
    let Some(host) = slot else { return };
    let mut host = host.lock().unwrap();
    if host.active.is_none() {
        return;
    }
    match event {
        platform::RemotePointer::Motion(dx, dy) => host.move_remote((dx, dy), false),
        platform::RemotePointer::Wheel(x, y) => {
            host.key_or_button(EventType::Wheel {
                delta_x: x,
                delta_y: y,
            });
        }
        platform::RemotePointer::Button(button, pressed) => {
            host.key_or_button(if pressed {
                EventType::ButtonPress(button)
            } else {
                EventType::ButtonRelease(button)
            });
        }
    }
}

fn capture(status: Arc<Mutex<String>>, stop: Arc<AtomicBool>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        // Recover from transient failures (devices vanishing, interrupted
        // waits) instead of leaving the host without input capture.
        let mut failures = 0u32;
        while !stop.load(Ordering::Relaxed) {
            let started = Instant::now();
            let result = platform::grab(
                |event| {
                    let slot = capture_slot().lock().unwrap().clone();
                    if let Some(host) = slot {
                        if !host.lock().unwrap().input(&event) {
                            return None;
                        }
                    }
                    Some(event)
                },
                stop.clone(),
            );
            let Err(error) = result else { break };
            if started.elapsed() > Duration::from_secs(5) {
                failures = 0;
            }
            failures += 1;
            crate::diagnostics::event(
                "capture.failed",
                serde_json::json!({"backend": "native", "attempt": failures}),
            );
            eprintln!("Precy: Input capture failed: {error}");
            if failures >= 20 {
                *status.lock().unwrap() = format!("Input capture failed: {error}");
                break;
            }
            thread::sleep(Duration::from_millis(100 * failures.min(10) as u64));
        }
    })
}

pub fn host(
    screens: Vec<(Screen, Vec<String>)>,
    secret: String,
    size: (u32, u32),
    mouse_hz: u16,
    switching: Switching,
) -> Worker {
    let layout = Arc::new(Mutex::new(None::<Vec<Screen>>));
    let updates = layout.clone();
    let switching_slot = Arc::new(Mutex::new(None::<Switching>));
    let switching_updates = switching_slot.clone();
    let connections = Arc::new(Mutex::new(Vec::new()));
    let reports = connections.clone();
    let focus = Arc::new(Mutex::new(Focus::default()));
    let focus_report = focus.clone();
    let actions = Arc::new(Mutex::new(Vec::<Action>::new()));
    let requested = actions.clone();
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
                    sent: None,
                    rtt_ms: None,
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
        #[cfg(target_os = "linux")]
        let portal = platform::wayland();
        #[cfg(not(target_os = "linux"))]
        let portal = false;
        let host = Arc::new(Mutex::new(Host::new(
            peers,
            (size.0 as f64, size.1 as f64),
            switching,
            portal,
        )));
        *capture_slot().lock().unwrap() = Some(host.clone());
        *status.lock().unwrap() = "Host running · Esc ×5 returns control".into();
        platform::remote_pointer_sink(Some(Box::new(remote_pointer)));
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
            let thread = capture(status.clone(), stop.clone());
            crate::x11_props::mirror_clone_settings();
            thread
        };
        #[cfg(not(target_os = "linux"))]
        let capture_thread = capture(status.clone(), stop.clone());
        let mut tick = Instant::now();
        let transfer_interval = Duration::from_secs_f64(1.0 / mouse_hz.clamp(125, 1000) as f64);
        let mut last_transfer = Instant::now() - transfer_interval;
        let mut ticks: u64 = 0;
        let mut reported = None;
        host.lock().unwrap().waker = Some(thread::current());
        let mut outgoing: Vec<(SocketAddr, Packet)> = Vec::new();
        let mut incoming = Vec::new();
        let mut last_sent_position: Vec<Option<Position>> = Vec::new();
        let mut last_keepalive = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            // Network I/O and encryption happen outside the host lock so the
            // input path (which takes the same lock per event) never waits.
            incoming.clear();
            for _ in 0..128 {
                match wire.receive() {
                    Ok(Some(packet)) => incoming.push(packet),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
            {
                let mut h = host.lock().unwrap();
                if let Some(screens) = updates.lock().unwrap().take() {
                    // Live update: keep connections and the pointer where it
                    // is unless the screen it is on moved or was resized.
                    let active = h.active.as_ref().map(|active| active.peer);
                    let mut moved = false;
                    for (index, peer) in h.peers.iter_mut().enumerate() {
                        if let Some(screen) = screens.iter().find(|screen| {
                            screen.name == peer.screen.name && screen.port == peer.screen.port
                        }) {
                            if Some(index) == active && screen.rect() != peer.screen.rect() {
                                moved = true;
                            }
                            peer.screen = screen.clone();
                        }
                    }
                    if moved || active.is_some_and(|index| !h.peers[index].screen.options.enabled) {
                        let center = (h.size.0 / 2.0, h.size.1 / 2.0);
                        h.go_home(center);
                    }
                    crate::diagnostics::event("layout.applied_live", serde_json::json!({"screens": screens.len()}));
                }
                if let Some(switching) = switching_updates.lock().unwrap().take() {
                    h.switching = switching;
                    crate::diagnostics::event("switching.applied_live", serde_json::json!({}));
                }
                for received in incoming.drain(..) {
                    let (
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
                    ) = received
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
                        if let Some(sent) = peer.sent.take() {
                            let sample = sent.elapsed().as_secs_f64() * 1000.0;
                            peer.rtt_ms = Some(match peer.rtt_ms {
                                Some(rtt) => rtt * 0.9 + sample * 0.1,
                                None => sample,
                            });
                        }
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
                        let anchor = active.anchor;
                        h.go_home(anchor);
                        eprintln!("Precy: control returned after losing the client connection");
                    }
                }
                if last_transfer.elapsed() >= transfer_interval {
                    let keepalive = last_keepalive.elapsed() >= Duration::from_millis(40);
                    last_sent_position.resize(h.peers.len(), None);
                    let mut sent_any = false;
                    for (index, peer) in h.peers.iter_mut().enumerate() {
                        let Some(challenge) = peer.challenge.filter(|_| peer.online()) else {
                            continue;
                        };
                        // Send on change, while events await acknowledgement,
                        // and as a keepalive; stay quiet otherwise.
                        let changed = peer.position.is_some() && peer.position != last_sent_position[index];
                        if !(changed || !peer.events.is_empty() || keepalive) {
                            continue;
                        }
                        last_sent_position[index] = peer.position;
                        if peer.sent.is_none() {
                            peer.sent = Some(Instant::now());
                        }
                        outgoing.push((
                            peer.addr,
                            Packet::Input {
                                challenge,
                                position: peer.position,
                                events: peer.events.iter().take(32).copied().collect(),
                            },
                        ));
                        sent_any = true;
                    }
                    if sent_any {
                        last_transfer = Instant::now();
                    }
                    if keepalive {
                        last_keepalive = Instant::now();
                    }
                }
                for peer in &h.peers {
                    if !peer.online() && ticks.is_multiple_of(50) {
                        for &candidate in &peer.candidates {
                            outgoing.push((candidate, Packet::Hello));
                        }
                    }
                }
                for action in std::mem::take(&mut *requested.lock().unwrap()) {
                    h.run(&action);
                }
                {
                    let mut focus = focus_report.lock().unwrap();
                    let name = h.active_name();
                    if focus.screen != name {
                        crate::diagnostics::trace(
                            "input.focus",
                            serde_json::json!({"screen": name}),
                        );
                        focus.screen = name;
                    }
                    focus.locked = h.locked;
                    focus.switches = h.switches;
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
                            rtt_ms: peer.rtt_ms,
                        })
                        .chain(unresolved.iter().map(|name| Connection {
                            name: name.clone(),
                            address: None,
                            online: false,
                            can_inject: false,
                            rtt_ms: None,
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
            for (addr, packet) in outgoing.drain(..) {
                wire.send(addr, &packet);
            }
            ticks += 1;
            tick += TICK;
            let now = Instant::now();
            if tick > now {
                // Input wakes this thread immediately (see Host::wake), so a
                // pointer move is sent within microseconds, not on the next tick.
                thread::park_timeout(tick - now);
            } else {
                tick = now;
            }
        }
        let mut h = host.lock().unwrap();
        let center = (h.size.0 / 2.0, h.size.1 / 2.0);
        h.go_home(center);
        h.enabled = false;
        drop(h);
        platform::remote_end_now();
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
    worker.switching = Some(switching_slot);
    worker.connections = connections;
    worker.focus = focus;
    worker.actions = actions;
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

#[cfg(test)]
mod crossing_tests {
    use super::*;

    fn peer(name: &str, x: f64, y: f64, w: f64, h: f64) -> Peer {
        Peer {
            screen: Screen {
                name: name.into(),
                port: PORT,
                x,
                y,
                w,
                h,
                options: Default::default(),
            },
            addr: SocketAddr::from(([127, 0, 0, 1], PORT)),
            candidates: Vec::new(),
            challenge: None,
            can_inject: true,
            reply: Some(Instant::now()),
            seq: 0,
            size: (w as u32, h as u32),
            events: VecDeque::new(),
            next_event: 0,
            position: None,
            sent: None,
            rtt_ms: None,
        }
    }

    /// The user's real layout: a Mac below a 1920 × 1200 host, offset 20 px left.
    fn host(peers: Vec<Peer>) -> Host {
        let mut switching = Switching::default();
        switching.hotkeys.clear();
        Host::new(peers, (1920.0, 1200.0), switching, true)
    }

    fn mac() -> Peer {
        peer("mac", -20.0, 1200.0, 1936.0, 1210.0)
    }

    #[test]
    fn never_crosses_away_from_the_edge_even_when_fast() {
        let mut h = host(vec![mac()]);
        assert!(h.handle(EventType::MouseMove { x: 900.0, y: 1100.0 }, Some((0.0, 400.0))));
        assert!(h.active.is_none());
        assert!(h.handle(EventType::MouseMove { x: 900.0, y: 1198.0 }, Some((0.0, 1.0))));
        assert!(h.active.is_none());
    }

    #[test]
    fn crosses_at_the_shared_edge_and_returns_without_lockout() {
        let mut h = host(vec![mac()]);
        assert!(!h.handle(EventType::MouseMove { x: 900.0, y: 1199.0 }, Some((0.0, 3.0))));
        let active = h.active.as_ref().unwrap();
        assert!((active.x - 900.0).abs() < 1.0 && active.y >= 1200.0);
        // Back up through the shared edge: control returns at the matching x.
        h.handle(EventType::MouseMove { x: 0.0, y: 0.0 }, Some((5.0, -40.0)));
        assert!(h.active.is_none());
        let (x, y) = h.release_position.take().unwrap();
        // The 40 px overshoot carries onto the host for smooth circles.
        assert!((x - 905.0).abs() < 1.0 && (y - 1160.0).abs() < 2.0, "{x},{y}");
        // A fast circle re-enters immediately.
        assert!(!h.handle(EventType::MouseMove { x: 905.0, y: 1199.0 }, Some((4.0, 6.0))));
        assert!(h.active.is_some());
    }

    #[test]
    fn overhanging_client_area_returns_to_nearest_host_column() {
        let mut h = host(vec![mac()]);
        h.handle(EventType::MouseMove { x: 0.0, y: 1199.0 }, Some((0.0, 2.0)));
        h.handle(EventType::MouseMove { x: 0.0, y: 0.0 }, Some((-15.0, 0.0)));
        assert!(h.active.is_some());
        h.handle(EventType::MouseMove { x: 0.0, y: 0.0 }, Some((0.0, -20.0)));
        assert!(h.active.is_none());
        assert_eq!(h.release_position.unwrap().0, 0.0);
    }

    #[test]
    fn switches_directly_between_touching_clients() {
        let mut h = host(vec![
            peer("right", 1920.0, 0.0, 1920.0, 1080.0),
            peer("far", 3840.0, 0.0, 1280.0, 1080.0),
        ]);
        h.handle(EventType::MouseMove { x: 1919.0, y: 500.0 }, Some((2.0, 0.0)));
        assert_eq!(h.active_name().as_deref(), Some("right"));
        h.handle(EventType::MouseMove { x: 0.0, y: 0.0 }, Some((1925.0, 0.0)));
        assert_eq!(h.active_name().as_deref(), Some("far"));
        h.handle(EventType::MouseMove { x: 0.0, y: 0.0 }, Some((-100.0, 0.0)));
        assert_eq!(h.active_name().as_deref(), Some("right"));
        h.handle(EventType::MouseMove { x: 0.0, y: 0.0 }, Some((-3000.0, 0.0)));
        assert!(h.active.is_none());
    }

    #[test]
    fn dead_corners_and_double_tap_gate_switching() {
        let mut h = host(vec![peer("right", 1920.0, 0.0, 1920.0, 1200.0)]);
        h.switching.dead_corner = 40;
        assert!(h.handle(EventType::MouseMove { x: 1919.0, y: 10.0 }, Some((2.0, 0.0))));
        assert!(h.active.is_none());
        h.switching.dead_corner = 0;
        h.switching.double_tap_ms = 400;
        h.handle(EventType::MouseMove { x: 1919.0, y: 600.0 }, Some((2.0, 0.0)));
        assert!(h.active.is_none());
        h.contact = None; // pointer moved away from the edge
        h.handle(EventType::MouseMove { x: 1919.0, y: 600.0 }, Some((2.0, 0.0)));
        assert!(h.active.is_some());
    }

    #[test]
    fn lock_hotkey_keeps_pointer_on_client() {
        let mut h = host(vec![peer("right", 1920.0, 0.0, 1920.0, 1200.0)]);
        h.switching.hotkeys = vec![crate::layout::Hotkey {
            keys: vec![Key::ScrollLock],
            action: Action::Lock,
        }];
        h.handle(EventType::MouseMove { x: 1919.0, y: 600.0 }, Some((2.0, 0.0)));
        assert!(!h.handle(EventType::KeyPress(Key::ScrollLock), None));
        assert!(!h.handle(EventType::KeyRelease(Key::ScrollLock), None));
        h.handle(EventType::MouseMove { x: 0.0, y: 0.0 }, Some((-500.0, 0.0)));
        assert!(h.active.is_some());
        // The hotkey itself never reached the client.
        assert!(h.peers[0].events.iter().all(|t| !matches!(t.event, EventType::KeyPress(Key::ScrollLock) | EventType::KeyRelease(Key::ScrollLock))));
    }

    #[test]
    fn scroll_speed_inversion_and_key_map_apply_per_client() {
        let mut client = peer("right", 1920.0, 0.0, 1920.0, 1200.0);
        client.screen.options.scroll_speed = 0.5;
        client.screen.options.invert_scroll = true;
        client.screen.options.key_map = vec![crate::shortcuts::Rule {
            from: Key::Alt,
            to: Key::MetaLeft,
        }];
        let mut h = host(vec![client]);
        h.handle(EventType::MouseMove { x: 1919.0, y: 600.0 }, Some((2.0, 0.0)));
        for _ in 0..2 {
            h.handle(EventType::Wheel { delta_x: 0, delta_y: 1 }, None);
        }
        h.handle(EventType::KeyPress(Key::Alt), None);
        h.handle(EventType::KeyRelease(Key::Alt), None);
        let events: Vec<_> = h.peers[0].events.iter().map(|t| t.event).collect();
        assert_eq!(
            events,
            vec![
                EventType::Wheel { delta_x: 0, delta_y: -1 },
                EventType::KeyPress(Key::MetaLeft),
                EventType::KeyRelease(Key::MetaLeft),
            ]
        );
    }

    #[test]
    fn returning_home_releases_held_keys_on_client() {
        let mut h = host(vec![peer("right", 1920.0, 0.0, 1920.0, 1200.0)]);
        h.handle(EventType::MouseMove { x: 1919.0, y: 600.0 }, Some((2.0, 0.0)));
        h.handle(EventType::KeyPress(Key::ShiftLeft), None);
        h.handle(EventType::MouseMove { x: 0.0, y: 0.0 }, Some((-50.0, 0.0)));
        assert!(h.active.is_none());
        assert_eq!(
            h.peers[0].events.back().unwrap().event,
            EventType::KeyRelease(Key::ShiftLeft)
        );
    }
}
