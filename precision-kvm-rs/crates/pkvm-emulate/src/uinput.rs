//! Linux input injection through a `/dev/uinput` virtual device — port of
//! `linux_inject.py::LinuxInjector`. Works identically on Wayland and X11
//! because the kernel sees a real input device; compositors can't tell our
//! events apart from hardware.
//!
//! The subtle piece is the *return edge*: Wayland gives injectors only
//! relative deltas, so on `activate` the cursor is slammed onto the entry
//! edge and the virtual position is tracked locally. Pushing *through* that
//! edge (accumulated travel, not a jitter) hands control back to the host.

use std::collections::HashSet;
use std::sync::mpsc::Sender;
use std::time::Instant;

use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, BusType, InputEvent, InputId, KeyCode, PropType, RelativeAxisCode};
use pkvm_protocol::keymap::wire_to_evdev;
use pkvm_protocol::{Event, PeerSettings};
use tracing::warn;

use crate::{Emulate, EmulateError, ReturnInfo, Side};
use pkvm_protocol::geometry::{self, Rect};

/// Deltas pushed into the return edge before control returns (Python's
/// `RETURN_PUSH`, in raw host counts — independent of pointer gain).
const RETURN_PUSH: f64 = 80.0;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const REL_WHEEL_HI_RES: u16 = 11;
const REL_HWHEEL_HI_RES: u16 = 12;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const BTN_SIDE: u16 = 0x113;
const BTN_EXTRA: u16 = 0x114;
const KEY_LEFTCTRL: u16 = 29;
const KEY_RIGHTCTRL: u16 = 97;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const SYN_REPORT: u16 = 0;

/// Wire `Button.code` → evdev code. Canonical codes pass through; the small
/// legacy indices (0–4) map like the Python `_BUTTON_CODES` table.
fn button_code(code: u32) -> Option<u16> {
    match code {
        0 => Some(BTN_LEFT),
        1 => Some(BTN_RIGHT),
        2 => Some(BTN_MIDDLE),
        3 => Some(BTN_SIDE),
        4 => Some(BTN_EXTRA),
        c => u16::try_from(c).ok(),
    }
}

/// One uinput virtual device; explicit release on every disconnect.
pub struct UinputEmulate {
    dev: VirtualDevice,
    return_tx: Sender<ReturnInfo>,
    side: Side,
    active: bool,
    gain: f64,
    scroll_gain_x: f64,
    scroll_gain_y: f64,
    scroll_invert_x: bool,
    scroll_invert_y: bool,
    scroll_line_mode: bool,
    keymap_preset: String,
    return_push: f64,
    keys: HashSet<u16>,
    buttons: HashSet<u16>,
    scroll_x: f64,
    scroll_y: f64,
    press: f64,
    press_t: Instant,
    press_first: Instant,
    key_t: Instant,
    bounds: Rect,
    x: f64,
    y: f64,
}

impl UinputEmulate {
    /// Create the virtual device. Fails with `Permission` when /dev/uinput
    /// isn't accessible — same message class as the Python RuntimeError.
    pub fn new(side: Side, return_tx: Sender<ReturnInfo>) -> Result<Self, EmulateError> {
        let mut keys = AttributeSet::<KeyCode>::new();
        for code in 0u16..=767 {
            if pkvm_protocol::keymap::evdev_to_wire(code).is_some() {
                keys.insert(KeyCode(code));
            }
        }
        for code in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE, BTN_SIDE, BTN_EXTRA] {
            keys.insert(KeyCode(code));
        }
        let mut rels = AttributeSet::<RelativeAxisCode>::new();
        for code in [
            REL_X,
            REL_Y,
            REL_WHEEL,
            REL_HWHEEL,
            REL_WHEEL_HI_RES,
            REL_HWHEEL_HI_RES,
        ] {
            rels.insert(RelativeAxisCode(code));
        }
        // Trackpoints skip libinput's pointer-acceleration profile on most
        // stacks, keeping injected deltas close to raw host counts.
        let mut props = AttributeSet::<PropType>::new();
        props.insert(PropType::POINTING_STICK);

        let dev = VirtualDevice::builder()
            .map_err(|e| EmulateError::Permission(format!("cannot open /dev/uinput: {e}")))?
            .name("PrecisionKVM Virtual Input")
            .input_id(InputId::new(BusType::BUS_USB, 0x045A, 0x0001, 1))
            .with_keys(&keys)
            .and_then(|b| b.with_relative_axes(&rels))
            .and_then(|b| b.with_properties(&props))
            .and_then(|b| b.build())
            .map_err(|e| EmulateError::Device(format!("uinput device setup failed: {e}")))?;

        Ok(Self {
            dev,
            return_tx,
            side,
            active: false,
            gain: 1.0,
            scroll_gain_x: 1.0,
            scroll_gain_y: 1.0,
            scroll_invert_x: false,
            scroll_invert_y: false,
            scroll_line_mode: false,
            keymap_preset: "native".into(),
            return_push: RETURN_PUSH,
            keys: HashSet::new(),
            buttons: HashSet::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            press: 0.0,
            press_t: Instant::now(),
            press_first: Instant::now(),
            key_t: Instant::now() - std::time::Duration::from_secs(60),
            bounds: geometry::primary(&geometry::monitors()),
            x: 0.0,
            y: 0.0,
        })
    }

    fn refresh_bounds(&mut self) {
        self.bounds = geometry::primary(&geometry::monitors());
        self.x = self.bounds.x + self.bounds.w / 2.0;
        self.y = self.bounds.y + self.bounds.h / 2.0;
    }

    fn emit_raw(&mut self, ev_type: u16, code: u16, value: i32) {
        let _ = self.dev.emit(&[InputEvent::new(ev_type, code, value)]);
    }

    fn syn(&mut self) {
        self.emit_raw(EV_SYN, SYN_REPORT, 0);
    }

    fn key(&mut self, code: u16, down: bool) {
        self.emit_raw(EV_KEY, code, i32::from(down));
    }

    fn rel(&mut self, code: u16, value: i32) {
        if value != 0 {
            self.emit_raw(EV_REL, code, value);
        }
    }

    /// Park the real cursor on the entry edge; deltas then track truth.
    fn slam(&mut self) {
        let (code, v) = match self.side {
            Side::Left => (REL_X, 100_000),
            Side::Right => (REL_X, -100_000),
            Side::Top => (REL_Y, 100_000),
            Side::Bottom => (REL_Y, -100_000),
        };
        for _ in 0..4 {
            self.emit_raw(EV_REL, code, v);
        }
        self.syn();
    }

    fn on_move(&mut self, dx_in: f64, dy_in: f64) -> Result<(), EmulateError> {
        let dx = dx_in * self.gain;
        let dy = dy_in * self.gain;
        if !dx.is_finite() || !dy.is_finite() {
            return Err(EmulateError::Device("non-finite mouse movement".into()));
        }
        let nx = self.x + dx;
        let ny = self.y + dy;
        let overshoot = match self.side {
            Side::Left => nx - (self.bounds.x + self.bounds.w - 1.0),
            Side::Right => self.bounds.x - nx,
            Side::Top => ny - (self.bounds.y + self.bounds.h - 1.0),
            Side::Bottom => self.bounds.y - ny,
        };
        let now = Instant::now();
        // Returning takes real travel past the return edge — entry parks the
        // cursor on it, so a lone jitter must not bounce back. Typing
        // suppresses the edge entirely (palm-brush while typing).
        if overshoot > 0.0
            && self.buttons.is_empty()
            && now.duration_since(self.key_t).as_secs_f64() > 0.25
        {
            // Overshoot is post-gain; accumulate raw host counts so the
            // threshold means the same physical push at any gain.
            let push = overshoot.min(50.0) / if self.gain > 0.0 { self.gain } else { 1.0 };
            if self.press > 0.0 && now.duration_since(self.press_t).as_secs_f64() <= 0.4 {
                self.press += push;
            } else {
                self.press = push;
                self.press_first = now;
            }
        } else {
            self.press = 0.0;
        }
        self.press_t = now;
        if self.press >= self.return_push
            && now.duration_since(self.press_first).as_secs_f64() >= 0.04
        {
            self.press = 0.0;
            let fraction = match self.side {
                Side::Left | Side::Right => {
                    (self.y - self.bounds.y) / (self.bounds.h - 1.0).max(1.0)
                }
                Side::Top | Side::Bottom => {
                    (self.x - self.bounds.x) / (self.bounds.w - 1.0).max(1.0)
                }
            }
            .clamp(0.0, 1.0);
            self.release_all();
            let info = match self.side {
                Side::Top | Side::Bottom => ReturnInfo {
                    normalized_x: Some(fraction),
                    normalized_y: None,
                },
                _ => ReturnInfo {
                    normalized_x: None,
                    normalized_y: Some(fraction),
                },
            };
            let _ = self.return_tx.send(info);
            return Ok(());
        }
        self.x = nx.clamp(self.bounds.x, self.bounds.x + self.bounds.w - 1.0);
        self.y = ny.clamp(self.bounds.y, self.bounds.y + self.bounds.h - 1.0);
        self.rel(REL_X, dx.round() as i32);
        self.rel(REL_Y, dy.round() as i32);
        self.syn();
        Ok(())
    }

    fn on_key(&mut self, vk: u16, scan: u16, extended: bool, down: bool) {
        self.key_t = Instant::now();
        // Any non-native preset means the host wants shortcut-friendly
        // modifiers — Command (vk 0x5B/0x5C) becomes Ctrl so Cmd+C copies.
        let code = if self.keymap_preset != "native" && (vk == 0x5B || vk == 0x5C) {
            Some(if vk == 0x5B {
                KEY_LEFTCTRL
            } else {
                KEY_RIGHTCTRL
            })
        } else {
            wire_to_evdev(vk, scan, extended)
        };
        let Some(code) = code else { return };
        if down && self.keys.contains(&code) {
            // Held key re-signalled by host autorepeat → evdev repeat.
            self.emit_raw(EV_KEY, code, 2);
        } else {
            self.key(code, down);
        }
        self.syn();
        if down {
            self.keys.insert(code);
        } else {
            self.keys.remove(&code);
        }
    }

    fn on_scroll(&mut self, dx_in: f64, dy_in: f64) -> Result<(), EmulateError> {
        let dx = dx_in * self.scroll_gain_x * if self.scroll_invert_x { -1.0 } else { 1.0 };
        let dy = dy_in * self.scroll_gain_y * if self.scroll_invert_y { -1.0 } else { 1.0 };
        if !dx.is_finite() || !dy.is_finite() {
            return Err(EmulateError::Device("non-finite scroll movement".into()));
        }
        // Wire deltas are already in 1/120-notch units, matching *_HI_RES.
        if self.scroll_line_mode {
            self.scroll_x += dx;
            self.scroll_y += dy;
            let (hx, hy) = (
                (self.scroll_x / 120.0).round() as i32,
                (self.scroll_y / 120.0).round() as i32,
            );
            if hx != 0 || hy != 0 {
                self.scroll_x -= hx as f64 * 120.0;
                self.scroll_y -= hy as f64 * 120.0;
                self.rel(REL_HWHEEL, hx);
                self.rel(REL_WHEEL, hy);
            }
        } else {
            self.rel(REL_HWHEEL_HI_RES, dx.round() as i32);
            self.rel(REL_WHEEL_HI_RES, dy.round() as i32);
        }
        self.syn();
        Ok(())
    }
}

impl Emulate for UinputEmulate {
    fn activate(&mut self, settings: &PeerSettings) -> Result<(), EmulateError> {
        self.release_all();
        self.refresh_bounds();
        if let Some(side) = &settings.side {
            self.side = side.parse().map_err(EmulateError::Device)?;
        }
        self.gain = settings.gain.unwrap_or(1.0);
        let scroll_gain = settings.scroll_gain.unwrap_or(1.0);
        self.scroll_gain_x = settings.scroll_gain_x.unwrap_or(scroll_gain);
        self.scroll_gain_y = settings.scroll_gain_y.unwrap_or(scroll_gain);
        for v in [self.gain, self.scroll_gain_x, self.scroll_gain_y] {
            if !v.is_finite() || !(0.01..=20.0).contains(&v) {
                return Err(EmulateError::Device(format!(
                    "gain {v} out of range 0.01..=20"
                )));
            }
        }
        self.scroll_invert_x = settings.scroll_invert_x.unwrap_or(false);
        self.scroll_invert_y = settings.scroll_invert_y.unwrap_or(false);
        self.scroll_line_mode = settings.scroll_mode.as_deref() == Some("line");
        self.keymap_preset = settings
            .keymap_preset
            .clone()
            .unwrap_or_else(|| "native".into());
        self.return_push = settings.return_push.unwrap_or(RETURN_PUSH);
        if !self.return_push.is_finite() || !(10.0..=1000.0).contains(&self.return_push) {
            return Err(EmulateError::Device(
                "return_push out of range 10..=1000".into(),
            ));
        }
        // Entry position: fraction along the entry edge from the host.
        let fraction = match self.side {
            Side::Top | Side::Bottom => settings.normalized_x(),
            _ => settings.normalized_y(),
        };
        match self.side {
            Side::Left => {
                self.x = self.bounds.x + self.bounds.w - 2.0;
                self.y = self.bounds.y + fraction * (self.bounds.h - 1.0);
            }
            Side::Right => {
                self.x = self.bounds.x + 1.0;
                self.y = self.bounds.y + fraction * (self.bounds.h - 1.0);
            }
            Side::Top => {
                self.x = self.bounds.x + fraction * (self.bounds.w - 1.0);
                self.y = self.bounds.y + self.bounds.h - 2.0;
            }
            Side::Bottom => {
                self.x = self.bounds.x + fraction * (self.bounds.w - 1.0);
                self.y = self.bounds.y + 1.0;
            }
        }
        self.active = true;
        self.slam();
        Ok(())
    }

    fn emit(&mut self, event: &Event) -> Result<(), EmulateError> {
        if !self.active {
            return Ok(());
        }
        match event {
            Event::Move { dx, dy } => self.on_move(*dx, *dy),
            Event::Button { code, down } => {
                if let Some(c) = button_code(*code) {
                    if *down {
                        self.buttons.insert(c);
                    } else {
                        self.buttons.remove(&c);
                    }
                    self.key(c, *down);
                    self.syn();
                }
                Ok(())
            }
            Event::Key {
                vk,
                scan,
                extended,
                down,
            } => {
                self.on_key(*vk, *scan, *extended, *down);
                Ok(())
            }
            Event::Scroll { dx, dy } => self.on_scroll(*dx, *dy),
            Event::Modifiers { .. } => {
                warn!("modifier-sync events not yet implemented (M6)");
                Ok(())
            }
        }
    }

    fn release_all(&mut self) {
        for code in self.keys.drain().collect::<Vec<_>>() {
            self.key(code, false);
        }
        for code in self.buttons.drain().collect::<Vec<_>>() {
            self.key(code, false);
        }
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.press = 0.0;
        self.syn();
        self.active = false;
    }

    fn deactivate(&mut self) {
        self.release_all();
    }
}

impl Drop for UinputEmulate {
    fn drop(&mut self) {
        self.release_all();
    }
}
