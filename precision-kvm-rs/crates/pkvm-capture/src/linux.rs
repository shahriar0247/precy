//! Linux capture — port of `linux_capture.py::LinuxCapture`.
//!
//! Devices are read un-grabbed while local — the compositor keeps working
//! and the capture tracks a virtual cursor from REL/ABS deltas. On a
//! peer-edge hit the devices are grabbed (EVIOCGRAB), stealing input from
//! the compositor; `release()` ungrabs so control comes back instantly.
//!
//! Edge mechanism, two tiers (Python keeps them mutually exclusive):
//! 1. `org.freedesktop.portal.InputCapture` — compositor barriers report the
//!    *real* cursor position, so crossings are exact. When the portal can
//!    arm, evdev pressure edges never fire — nothing reaches the peer
//!    before the consent dialog is answered.
//! 2. evdev-only fallback: pressure accumulated against the boundary.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use evdev::{AbsoluteAxisCode, EventSummary, KeyCode, RelativeAxisCode};
use pkvm_protocol::Event;
use pkvm_protocol::geometry::{self, Rect};
use pkvm_protocol::keymap::evdev_to_wire;

use crate::devices::{BUTTON_CODES, InputDevice, input_devices};
use crate::portal::{self, PortalEvent, PortalHandle};
use crate::safety::EmergencyMonitor;
use crate::{CaptureEvent, EdgeConfig};

const PRESS_THRESHOLD: f64 = 240.0; // raw counts pushed into a boundary before it crosses
const PRESS_GAP: Duration = Duration::from_millis(200); // pauses reset the count
const RETURN_GRACE: Duration = Duration::from_millis(400); // the just-exited edge stays quiet
const POLL_MS: u16 = 200;
const MAX_PORTAL_REARMS: u32 = 3;

const VK_CTRL: [u16; 3] = [0x11, 0xA2, 0xA3];
const VK_ALT: [u16; 3] = [0x12, 0xA4, 0xA5];
const VK_F12: u16 = 0x7B;

/// Control messages — the public `Capture` methods marshal onto the poll
/// loop thread so device state is only ever touched there.
enum Ctl {
    Release {
        nx: Option<f64>,
        ny: Option<f64>,
    },
    PeerConnected(bool),
    ResetEmergency,
    Portal(PortalEvent),
    /// UI asked for the compositor consent flow again after give-up.
    RearmPortal,
    Stop,
}

/// Sending side: enqueue + write a wake byte so `poll()` returns now.
#[derive(Clone)]
pub struct CtlTx {
    tx: Sender<Ctl>,
    wake: std::sync::Arc<UnixStream>,
}

/// Shared with the stall-guard thread. The poll loop bumps `ticks` every
/// iteration; if it stops moving *while input is grabbed*, the guard
/// force-closes every /dev/input fd in the process — the kernel revokes
/// EVIOCGRAB on fd close, so controls come back no matter what the loop
/// thread is stuck on (a wedged D-Bus, a deadlock, anything). This is the
/// unconditional escape underneath the Esc gesture: Esc works as long as
/// the loop polls, this works even when it doesn't.
struct StallState {
    ticks: AtomicU64,
    grabbed: AtomicBool,
    done: AtomicBool,
}

/// 2.5s of no poll iterations — 12 missed 200ms polls — while grabbed.
const STALL_LIMIT: Duration = Duration::from_millis(2500);

fn spawn_stall_guard(stall: Arc<StallState>, ctl: CtlTx) {
    thread::Builder::new()
        .name("pkvm-stallguard".into())
        .spawn(move || {
            let mut last = 0u64;
            let mut unchanged_since = Instant::now();
            loop {
                thread::sleep(Duration::from_millis(500));
                if stall.done.load(Ordering::Acquire) {
                    return;
                }
                let ticks = stall.ticks.load(Ordering::Acquire);
                if ticks != last {
                    last = ticks;
                    unchanged_since = Instant::now();
                    continue;
                }
                if unchanged_since.elapsed() < STALL_LIMIT
                    || !stall.grabbed.load(Ordering::Acquire)
                {
                    continue;
                }
                tracing::error!(
                    "capture loop stalled with input grabbed — force-closing input devices"
                );
                // Scan /proc/self/fd and close only fds that still point at
                // /dev/input/event* — symlink targets make fd reuse harmless:
                // a recycled fd number points somewhere else and is skipped.
                if let Ok(dir) = std::fs::read_dir("/proc/self/fd") {
                    for entry in dir.flatten() {
                        let Some(fd) = entry
                            .file_name()
                            .to_str()
                            .and_then(|s| s.parse::<i32>().ok())
                        else {
                            continue;
                        };
                        let is_input = std::fs::read_link(entry.path())
                            .map(|t| {
                                t.to_string_lossy().starts_with("/dev/input/event")
                            })
                            .unwrap_or(false);
                        if is_input {
                            unsafe { nix::libc::close(fd) };
                        }
                    }
                }
                // If the loop ever unwedges it finds dead fds; tell it to
                // exit instead of spinning on POLLNVAL.
                ctl.send(Ctl::Stop);
                return;
            }
        })
        .expect("spawn stall guard");
}

impl CtlTx {
    fn send(&self, ctl: Ctl) {
        if self.tx.send(ctl).is_ok() {
            use std::io::Write;
            let _ = (&*self.wake).write_all(&[1]);
        }
    }
}

pub struct LinuxCapture {
    ctl: Option<CtlTx>,
    thread: Option<thread::JoinHandle<()>>,
}

impl LinuxCapture {
    pub fn new() -> Self {
        Self {
            ctl: None,
            thread: None,
        }
    }

    pub fn start(&mut self, cfg: EdgeConfig, mut sink: Box<dyn FnMut(CaptureEvent) + Send>) {
        if self.thread.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (wake_r, wake_w) = match UnixStream::pair() {
            Ok(p) => p,
            Err(e) => {
                sink(CaptureEvent::Error(format!("wake pipe: {e}")));
                return;
            }
        };
        let _ = wake_r.set_nonblocking(true);
        let ctl = CtlTx {
            tx,
            wake: std::sync::Arc::new(wake_w),
        };
        self.ctl = Some(ctl.clone());
        let stall = Arc::new(StallState {
            ticks: AtomicU64::new(0),
            grabbed: AtomicBool::new(false),
            done: AtomicBool::new(false),
        });
        spawn_stall_guard(stall.clone(), ctl.clone());
        self.thread = Some(
            thread::Builder::new()
                .name("pkvm-evdev".into())
                .spawn(move || Loop::new(cfg, sink, rx, wake_r, ctl, stall).run())
                .expect("spawn capture thread"),
        );
    }

    pub fn stop(&mut self) {
        if let Some(ctl) = self.ctl.take() {
            ctl.send(Ctl::Release { nx: None, ny: None });
            ctl.send(Ctl::Stop);
        }
        if let Some(t) = self.thread.take()
            && t.thread().id() != thread::current().id()
        {
            let _ = t.join();
        }
    }

    /// Release an active grab without stopping (return to local control).
    /// `nx`/`ny` optionally update the re-entry fraction — the portal warp
    /// lands the cursor where the peer reported the exit.
    pub fn release(&mut self, nx: Option<f64>, ny: Option<f64>) {
        if let Some(c) = &self.ctl {
            c.send(Ctl::Release { nx, ny });
        }
    }

    pub fn set_peer_connected(&mut self, connected: bool) {
        if let Some(c) = &self.ctl {
            c.send(Ctl::PeerConnected(connected));
        }
    }

    /// Re-arm the panic gesture after the session handled one.
    pub fn reset_emergency(&mut self) {
        if let Some(c) = &self.ctl {
            c.send(Ctl::ResetEmergency);
        }
    }

    /// Re-attempt the InputCapture session — re-triggers the compositor's
    /// consent dialog. For the UI's "ask nicely" button after give-up.
    pub fn rearm_portal(&mut self) {
        if let Some(c) = &self.ctl {
            c.send(Ctl::RearmPortal);
        }
    }
}

impl Drop for LinuxCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Default for LinuxCapture {
    fn default() -> Self {
        Self::new()
    }
}

struct Loop {
    cfg: EdgeConfig,
    sink: Box<dyn FnMut(CaptureEvent) + Send>,
    rx: Receiver<Ctl>,
    wake: UnixStream,

    monitors: Vec<Rect>,
    bounds: Rect,
    peers: Vec<(String, Rect)>,

    devices: Vec<InputDevice>,
    keyboards: Vec<usize>,
    pointers: Vec<usize>,
    fd_to_dev: HashMap<std::os::fd::RawFd, usize>,

    keys: HashSet<u16>,    // VKs currently held
    buttons: HashSet<u16>, // wire button codes held
    vpos: (f64, f64),
    move_dir: [i8; 2],
    abs_last: HashMap<std::os::fd::RawFd, (Option<i32>, Option<i32>)>,

    peer_connected: bool,
    active: bool,
    stopping: bool,
    peer_rect: Option<Rect>,
    entry: (f64, f64),

    press_side: Option<&'static str>,
    press_amt: f64,
    press_t: Instant,
    grace_until: Instant,

    safety: EmergencyMonitor,
    emergency_requested: bool,

    portal: Option<PortalHandle>,
    portal_possible: bool,
    portal_aid: Option<u32>,
    portal_ids: HashMap<u32, (String, &'static str)>,
    portal_rearms: u32,
    portal_rearm_at: Option<Instant>,
    ctl_replay: CtlTx, // lets the portal thread report back into the loop
    stall: Arc<StallState>,
}

impl Loop {
    fn new(
        cfg: EdgeConfig,
        sink: Box<dyn FnMut(CaptureEvent) + Send>,
        rx: Receiver<Ctl>,
        wake: UnixStream,
        ctl_replay: CtlTx,
        stall: Arc<StallState>,
    ) -> Self {
        Self {
            cfg,
            sink,
            rx,
            wake,
            monitors: Vec::new(),
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1080.0,
            },
            peers: Vec::new(),
            devices: Vec::new(),
            keyboards: Vec::new(),
            pointers: Vec::new(),
            fd_to_dev: HashMap::new(),
            keys: HashSet::new(),
            buttons: HashSet::new(),
            vpos: (0.0, 0.0),
            move_dir: [0, 0],
            abs_last: HashMap::new(),
            peer_connected: false,
            active: false,
            stopping: false,
            peer_rect: None,
            entry: (0.5, 0.5),
            press_side: None,
            press_amt: 0.0,
            press_t: Instant::now(),
            grace_until: Instant::now(),
            safety: EmergencyMonitor::new(1.5),
            emergency_requested: false,
            portal: None,
            portal_possible: false,
            portal_aid: None,
            portal_ids: HashMap::new(),
            portal_rearms: 0,
            portal_rearm_at: None,
            ctl_replay,
            stall,
        }
    }

    fn emit(&mut self, ev: CaptureEvent) {
        (self.sink)(ev);
    }

    fn peer_map(&self) -> Vec<(String, Rect)> {
        if !self.cfg.peers.is_empty() {
            return self
                .cfg
                .peers
                .iter()
                .map(|(name, (x, y, w, h))| {
                    (
                        name.clone(),
                        geometry::snap_to_edge(
                            Rect {
                                x: *x as f64,
                                y: *y as f64,
                                w: *w as f64,
                                h: *h as f64,
                            },
                            &self.monitors,
                        ),
                    )
                })
                .collect();
        }
        vec![(
            "peer".into(),
            geometry::default_peer(
                &self.monitors,
                &self.cfg.side,
                self.cfg.peer_align,
                self.cfg.peer_span,
            ),
        )]
    }

    fn return_point(&self) -> (f64, f64) {
        let peer = self
            .peer_rect
            .filter(|p| self.peers.iter().any(|(_, r)| r == p))
            .or_else(|| self.peers.first().map(|(_, r)| *r));
        peer.map(|p| geometry::return_point(&self.monitors, p, self.entry.0, self.entry.1))
            .unwrap_or(self.vpos)
    }

    fn run(&mut self) {
        self.monitors = geometry::monitors();
        self.bounds = geometry::union_bounds(&self.monitors);
        self.vpos = (
            self.bounds.x + self.bounds.w / 2.0,
            self.bounds.y + self.bounds.h / 2.0,
        );
        self.safety = EmergencyMonitor::new(self.cfg.emergency_escape_seconds);

        self.devices = input_devices();
        for (i, d) in self.devices.iter_mut().enumerate() {
            let _ = nix::fcntl::fcntl(
                d.fd(),
                nix::fcntl::FcntlArg::F_SETFL(nix::fcntl::OFlag::O_NONBLOCK),
            );
            self.fd_to_dev.insert(d.fd(), i);
            if d.is_keyboard {
                self.keyboards.push(i);
            }
            if d.is_pointer {
                self.pointers.push(i);
            }
            tracing::debug!(name = %d.name, kbd = d.is_keyboard, ptr = d.is_pointer, "input device");
        }
        self.peers = self.peer_map();
        if self.keyboards.is_empty() && self.pointers.is_empty() {
            self.emit(CaptureEvent::Error(
                "No readable input devices — join the 'input' group \
                 (sudo usermod -aG input $USER), then re-login"
                    .into(),
            ));
            return;
        }

        // One edge mechanism only: when the portal can arm, the evdev
        // pressure model never crosses — nothing reaches the peer before
        // the consent dialog is answered.
        if portal::capable() {
            self.portal_possible = true;
            self.arm_portal();
        }

        let ids: Vec<usize> = self
            .keyboards
            .iter()
            .chain(&self.pointers)
            .copied()
            .collect();
        while !self.stopping {
            let mut fds: Vec<PollFd> = Vec::with_capacity(ids.len() + 1);
            for &di in &ids {
                fds.push(PollFd::new(
                    unsafe { std::os::fd::BorrowedFd::borrow_raw(self.devices[di].fd()) },
                    PollFlags::POLLIN,
                ));
            }
            fds.push(PollFd::new(
                unsafe { std::os::fd::BorrowedFd::borrow_raw(self.wake.as_raw_fd()) },
                PollFlags::POLLIN,
            ));
            let n = fds.len();
            match poll(&mut fds, PollTimeout::from(POLL_MS)) {
                Ok(0) | Err(_) => {}
                Ok(_) => {
                    for (i, &di) in ids.iter().enumerate() {
                        if fds[i]
                            .revents()
                            .is_some_and(|r| r.contains(PollFlags::POLLIN))
                        {
                            self.drain_device(di);
                        }
                    }
                    if fds[n - 1]
                        .revents()
                        .is_some_and(|r| r.contains(PollFlags::POLLIN))
                    {
                        let mut buf = [0u8; 64];
                        let _ = self.wake.read(&mut buf);
                    }
                }
            }
            while let Ok(ctl) = self.rx.try_recv() {
                self.apply(ctl);
            }
            if let Some(reason) = self.safety.tick()
                && (self.active || self.any_grabbed())
            {
                self.emergency_stop(reason);
            }
            if self.portal.is_none()
                && self.portal_possible
                && !self.stopping
                && self.portal_rearm_at.is_some_and(|t| Instant::now() >= t)
            {
                if self.portal_rearms < MAX_PORTAL_REARMS {
                    self.portal_rearms += 1;
                    self.arm_portal();
                } else {
                    // The portal exists but won't arm (e.g. only legacy
                    // CreateSession) — a portal that cannot run is
                    // effectively absent: hand edges back to evdev.
                    self.emit(CaptureEvent::Error(
                        "Compositor input-capture unavailable — using evdev edges".into(),
                    ));
                    self.portal_possible = false;
                    self.portal_rearm_at = None;
                }
            }
            // Stall-guard heartbeat: last thing in the iteration so any
            // blocking call above (a wedged read, a locked mutex) freezes
            // the count and trips the guard when input is grabbed.
            self.stall
                .grabbed
                .store(self.any_grabbed(), Ordering::Release);
            self.stall.ticks.fetch_add(1, Ordering::Release);
        }

        for d in &mut self.devices {
            d.ungrab();
        }
        self.stall.grabbed.store(false, Ordering::Release);
        self.stall.done.store(true, Ordering::Release);
    }

    fn apply(&mut self, ctl: Ctl) {
        match ctl {
            Ctl::Release { nx, ny } => self.release(nx, ny),
            Ctl::PeerConnected(c) => self.peer_connected = c,
            Ctl::ResetEmergency => {
                self.emergency_requested = false;
                self.safety.reset();
            }
            Ctl::Portal(ev) => self.portal_event(ev),
            Ctl::RearmPortal => {
                self.portal_possible = true;
                self.portal_rearms = 0;
                self.portal = None;
                self.arm_portal();
            }
            Ctl::Stop => self.stopping = true,
        }
    }

    /// Any device currently EVIOCGRAB'd — panic gestures must work whenever
    /// input is held, not only while `active` is set.
    fn any_grabbed(&self) -> bool {
        self.devices.iter().any(|d| d.is_grabbed())
    }

    /// Fail-safe local control: ungrab devices and resume local input.
    fn release(&mut self, nx: Option<f64>, ny: Option<f64>) {
        if let Some(v) = ny {
            self.entry.1 = v.clamp(0.0, 1.0);
        }
        if let Some(v) = nx {
            self.entry.0 = v.clamp(0.0, 1.0);
        }
        let was_active = self.active;
        self.active = false;
        self.safety.reset();
        self.press_side = None;
        self.press_amt = 0.0;
        for d in &mut self.devices {
            d.ungrab();
        }
        if let Some(aid) = self.portal_aid.take()
            && let Some(p) = &self.portal
        {
            if was_active {
                p.release(aid, Some(self.return_point()));
            } else {
                p.release(aid, None);
            }
        }
        if was_active {
            self.grace_until = Instant::now() + RETURN_GRACE;
            self.vpos = self.return_point();
            self.emit(CaptureEvent::Deactivate);
        }
    }

    fn emergency_stop(&mut self, reason: &'static str) {
        if self.emergency_requested {
            return;
        }
        self.emergency_requested = true;
        self.release(None, None);
        self.emit(CaptureEvent::Emergency(reason));
    }

    // ---- device handling --------------------------------------------------

    fn drain_device(&mut self, di: usize) {
        // The iterator refills its buffer until EAGAIN — collect first so
        // the device borrow ends before the state machine borrows `self`.
        let evs: Vec<evdev::InputEvent> = match self.devices[di].dev.fetch_events() {
            Ok(it) => it.collect(),
            Err(_) => return,
        };
        for e in evs {
            self.handle(di, e);
        }
    }

    fn handle(&mut self, di: usize, e: evdev::InputEvent) {
        let fd = self.devices[di].fd();
        match e.destructure() {
            EventSummary::Key(_, k, value) => {
                if k == KeyCode::BTN_TOUCH {
                    // A touchpad reports absolute positions; each contact
                    // must start a fresh baseline or the first event diffs
                    // against the previous touch and teleports the cursor.
                    self.abs_last.remove(&fd);
                } else if BUTTON_CODES.contains(&k.0) {
                    if value != 2 {
                        self.button(k.0, value != 0);
                    }
                } else {
                    // Kernel autorepeat (value 2) forwards like Windows:
                    // the wire has no repeat event — each repeat is another
                    // down, which is what makes remote autorepeat work.
                    self.key(k.0, value != 0);
                }
            }
            EventSummary::RelativeAxis(_, r, value) => self.rel(r.0, value),
            EventSummary::AbsoluteAxis(_, a, value)
                if self.devices[di].is_pointer
                    && !(self.devices[di].rels.contains(&RelativeAxisCode::REL_X.0)
                        || self.devices[di].rels.contains(&RelativeAxisCode::REL_Y.0)) =>
            {
                self.abs(fd, a.0, value);
            }
            _ => {}
        }
    }

    fn key(&mut self, code: u16, down: bool) {
        let Some((vk, scan, extended)) = evdev_to_wire(code) else {
            return;
        };
        if down {
            self.keys.insert(vk);
        } else {
            self.keys.remove(&vk);
        }
        if (self.active || self.any_grabbed())
            && let Some(reason) = self.safety.key(vk, down)
        {
            self.emergency_stop(reason);
            return;
        }
        let ctrl = VK_CTRL.iter().any(|v| self.keys.contains(v));
        let alt = VK_ALT.iter().any(|v| self.keys.contains(v));
        if vk == VK_F12 && down && ctrl && alt {
            self.release(None, None);
            return;
        }
        if self.active {
            self.emit(CaptureEvent::Input(Event::Key {
                vk,
                scan,
                extended,
                down,
            }));
        }
    }

    fn button(&mut self, code: u16, down: bool) {
        if down {
            self.buttons.insert(code);
        } else {
            self.buttons.remove(&code);
        }
        if self.active {
            self.emit(CaptureEvent::Input(Event::Button {
                code: code as u32,
                down,
            }));
        }
    }

    fn rel(&mut self, code: u16, value: i32) {
        if self.active {
            match code {
                c if c == RelativeAxisCode::REL_X.0 => {
                    self.emit(CaptureEvent::Input(Event::Move {
                        dx: value as f64,
                        dy: 0.0,
                    }));
                }
                c if c == RelativeAxisCode::REL_Y.0 => {
                    self.emit(CaptureEvent::Input(Event::Move {
                        dx: 0.0,
                        dy: value as f64,
                    }));
                }
                c if c == RelativeAxisCode::REL_WHEEL.0 => {
                    self.emit(CaptureEvent::Input(Event::Scroll {
                        dx: 0.0,
                        dy: value as f64 * 120.0,
                    }));
                }
                c if c == RelativeAxisCode::REL_HWHEEL.0 => {
                    self.emit(CaptureEvent::Input(Event::Scroll {
                        dx: value as f64 * 120.0,
                        dy: 0.0,
                    }));
                }
                c if c == RelativeAxisCode::REL_WHEEL_HI_RES.0 => {
                    self.emit(CaptureEvent::Input(Event::Scroll {
                        dx: 0.0,
                        dy: value as f64,
                    }));
                }
                c if c == RelativeAxisCode::REL_HWHEEL_HI_RES.0 => {
                    self.emit(CaptureEvent::Input(Event::Scroll {
                        dx: value as f64,
                        dy: 0.0,
                    }));
                }
                _ => {}
            }
            return;
        }
        if code == RelativeAxisCode::REL_X.0 || code == RelativeAxisCode::REL_Y.0 {
            let axis = usize::from(code == RelativeAxisCode::REL_Y.0);
            self.vpos.0 += if axis == 0 { value as f64 } else { 0.0 };
            self.vpos.1 += if axis == 1 { value as f64 } else { 0.0 };
            if value != 0 {
                self.move_dir[axis] = if value > 0 { 1 } else { -1 };
            }
            self.move_inactive(axis, value as f64);
        }
    }

    fn abs(&mut self, fd: std::os::fd::RawFd, code: u16, value: i32) {
        if code != AbsoluteAxisCode::ABS_X.0 && code != AbsoluteAxisCode::ABS_Y.0 {
            return;
        }
        let last = self.abs_last.entry(fd).or_default();
        let axis = usize::from(code == AbsoluteAxisCode::ABS_Y.0);
        let slot = if axis == 0 { &mut last.0 } else { &mut last.1 };
        let delta = value - slot.unwrap_or(value);
        *slot = Some(value);
        if self.active {
            if delta != 0 {
                let d = delta as f64 * self.cfg.touchpad_gain;
                self.emit(CaptureEvent::Input(if axis == 0 {
                    Event::Move { dx: d, dy: 0.0 }
                } else {
                    Event::Move { dx: 0.0, dy: d }
                }));
            }
        } else {
            self.vpos.0 += if axis == 0 { delta as f64 } else { 0.0 };
            self.vpos.1 += if axis == 1 { delta as f64 } else { 0.0 };
            if delta != 0 {
                self.move_dir[axis] = if delta > 0 { 1 } else { -1 };
            }
            self.move_inactive(axis, delta as f64);
        }
    }

    // ---- evdev pressure edges (portal absent) ------------------------------

    fn move_inactive(&mut self, axis: usize, delta: f64) {
        if self.portal.is_some() || self.portal_possible {
            return; // compositor barriers own edges — armed, arming, or re-arming
        }
        if self.stopping
            || !self.peer_connected
            || !self.keys.is_empty()
            || !self.buttons.is_empty()
            || self.active
        {
            self.press_side = None;
            self.press_amt = 0.0;
            return;
        }
        let (x, y) = geometry::clamp(self.bounds, self.vpos.0, self.vpos.1);
        self.vpos = (x, y);
        let Some(hit) = geometry::hit(&self.monitors, &self.peers, x, y, geometry::EDGE_GAP) else {
            self.press_side = None;
            self.press_amt = 0.0;
            return;
        };
        let (name, side, nx, ny) = hit;
        let name = name.to_owned();
        let edge_axis = usize::from(matches!(side, "top" | "bottom"));
        if Some(side) != self.press_side {
            self.press_side = Some(side);
            self.press_amt = 0.0;
        }
        let now = Instant::now();
        if now.duration_since(self.press_t) > PRESS_GAP {
            self.press_amt = 0.0;
        }
        // Crossing needs pressure: motion must push INTO the boundary, and
        // it accumulates until a deliberate press crosses the threshold.
        // A cursor parked at the edge — or one the virtual position drifted
        // to — never builds pressure, and the just-exited edge stays quiet
        // for a beat after returning local.
        let toward = if matches!(side, "left" | "top") {
            self.move_dir[edge_axis] < 0
        } else {
            self.move_dir[edge_axis] > 0
        };
        if now < self.grace_until || !toward {
            self.press_amt = 0.0;
            return;
        }
        self.press_t = now; // tangential slides keep the press alive
        if axis == edge_axis {
            self.press_amt += delta.abs();
        }
        if self.press_amt < PRESS_THRESHOLD {
            return;
        }
        self.press_side = None;
        self.press_amt = 0.0;
        self.cross((name, side, nx, ny));
    }

    fn cross(&mut self, hit: (String, &'static str, f64, f64)) {
        self.entry = (hit.2, hit.3);
        self.peer_rect = self
            .peers
            .iter()
            .find(|(n, _)| n == &hit.0)
            .map(|(_, r)| *r);
        self.active = true;
        // Only devices we actually read: grabbing e.g. a power-button node
        // would eat its presses for the whole shared session.
        for &i in self.keyboards.iter().chain(&self.pointers) {
            self.devices[i].grab();
        }
        // Mid-iteration grab visibility for the stall guard — don't wait
        // for the end-of-iteration update; a wedge right after this point
        // still means input is held.
        self.stall.grabbed.store(true, Ordering::Release);
        self.emit(CaptureEvent::Activate {
            peer: hit.0,
            side: hit.1,
            nx: hit.2,
            ny: hit.3,
        });
    }

    // ---- portal edge detection (Wayland) -----------------------------------

    fn arm_portal(&mut self) {
        let specs = portal::barriers(&self.peers, self.bounds);
        if specs.is_empty() {
            self.portal_possible = false;
            return;
        }
        self.portal_ids = specs
            .iter()
            .map(|b| (b.id, (b.peer.clone(), b.side)))
            .collect();
        let ctl = self.ctl_replay.clone();
        let (ptx, prx) = channel::<PortalEvent>();
        thread::Builder::new()
            .name("pkvm-portal-feed".into())
            .spawn(move || {
                while let Ok(ev) = prx.recv() {
                    let done = matches!(ev, PortalEvent::Closed);
                    ctl.send(Ctl::Portal(ev));
                    if done {
                        break;
                    }
                }
            })
            .ok();
        match portal::spawn(specs, ptx) {
            Ok(()) => {} // fully async — PortalEvent::Session delivers the handle
            Err(e) => {
                // Arm failed — schedule a re-arm; evdev edges stay off.
                self.portal_rearm_at = Some(Instant::now() + Duration::from_secs(1));
                tracing::debug!("portal arm failed: {e}");
            }
        }
    }

    fn portal_event(&mut self, ev: PortalEvent) {
        match ev {
            PortalEvent::Session(s) => {
                self.portal = Some(portal::PortalHandle::new(s));
            }
            PortalEvent::Ready => {
                self.portal_rearms = 0;
                self.portal_rearm_at = None;
                self.emit(CaptureEvent::Status(
                    "Compositor edge capture enabled — crossings are exact".into(),
                ));
            }
            PortalEvent::Edge {
                barrier_id,
                activation_id,
                x,
                y,
            } => {
                let Some((name, side)) = self.portal_ids.get(&barrier_id).cloned() else {
                    if let Some(p) = &self.portal {
                        p.release(activation_id, None); // unknown barrier — free it
                    }
                    return;
                };
                self.portal_edge(name, side, activation_id, x, y);
            }
            PortalEvent::EdgeEnd { activation_id } => {
                if self.portal_aid == Some(activation_id) {
                    self.portal_aid = None;
                }
            }
            PortalEvent::Error(e) => {
                tracing::warn!("portal: {e}");
                self.portal = None;
                if self.portal_possible && !self.stopping {
                    self.portal_rearm_at = Some(Instant::now() + Duration::from_secs(1));
                }
            }
            PortalEvent::Closed => {
                self.portal = None;
                if self.portal_possible && !self.stopping {
                    self.portal_rearm_at = Some(Instant::now() + Duration::from_secs(1));
                }
            }
        }
    }

    fn portal_edge(&mut self, name: String, side: &'static str, aid: u32, x: f64, y: f64) {
        if self.stopping
            || !self.peer_connected
            || !self.keys.is_empty()
            || !self.buttons.is_empty()
            || self.active
            || Instant::now() < self.grace_until
        {
            if let Some(p) = &self.portal {
                p.release(aid, None);
            }
            return;
        }
        let Some(peer) = self.peers.iter().find(|(n, _)| *n == name).map(|(_, r)| *r) else {
            if let Some(p) = &self.portal {
                p.release(aid, None);
            }
            return;
        };
        let (cx, cy) = geometry::clamp(peer, x, y);
        let nx = (cx - peer.x) / (peer.w - 1.0).max(1.0);
        let ny = (cy - peer.y) / (peer.h - 1.0).max(1.0);
        self.portal_aid = Some(aid);
        self.cross((name, side, nx, ny));
    }
}
