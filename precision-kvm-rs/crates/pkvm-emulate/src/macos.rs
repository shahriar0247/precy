//! macOS emulation — `CGEventPost` to the HID tap (port of `mac.py`'s
//! `MacInjector`). Requires Accessibility permission (`AXIsProcessTrusted`);
//! without it macOS silently drops our events, so we refuse to start.
//!
//! Differences from the uinput backend: absolute coordinates, not deltas —
//! we track a virtual cursor (x,y) and post positions. The return edge is
//! the same pressure algorithm: post-gain overshoot past the screen edge
//! accumulates raw host counts; `RETURN_PUSH` within ~40ms sends control
//! back. Held mac keycodes recompute `CGEventFlags` on every post so a
//! held Shift/Option/Command rides on mouse and key events alike.

use std::collections::HashSet;
use std::sync::mpsc::Sender;
use std::time::Instant;

use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use core_graphics::display::{CGDisplay, CGPoint};
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, EventField, ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use foreign_types::ForeignType;

use pkvm_protocol::keymap::{swap_ctrl_cmd_vk, wire_to_mac};
use pkvm_protocol::{Event, PeerSettings};

use crate::{Emulate, EmulateError, ReturnInfo, Side};

const RETURN_PUSH: f64 = 80.0;
/// `kCGEventSourceUserData` marker — tags our injected scroll events so a
/// future capture side can tell them apart from real hardware ("PRKV").
const PRKV_USERDATA: i64 = 0x50524B56;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: core_foundation::dictionary::CFDictionaryRef)
    -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// Raw variant accepting any CGMouseButton index — the safe wrapper's
    /// `CGMouseButton` enum stops at Center, but buttons 3/4 (x1/x2) are
    /// real inputs the host can send.
    fn CGEventCreateMouseEvent(
        source: core_graphics::sys::CGEventSourceRef,
        mouse_type: CGEventType,
        mouse_cursor_position: CGPoint,
        mouse_button: u32,
    ) -> core_graphics::sys::CGEventRef;
}

/// Silent `AXIsProcessTrusted`.
fn ax_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Prompting variant — must be cooldown-gated by the caller.
fn ax_trusted_prompting() -> bool {
    let key = CFString::from_static_string("AXTrustedCheckOptionPrompt");
    let dict =
        CFDictionary::from_CFType_pairs(&[(key.as_CFType(), CFBoolean::true_value().as_CFType())]);
    unsafe { AXIsProcessTrustedWithOptions(dict.as_concrete_TypeRef()) }
}

/// Python `AX_REPROMPT_SECONDS` — the OS prompt may show at most once per
/// week; a launchd respawn or reconnect retry must not re-trigger it.
const AX_REPROMPT_SECONDS: u64 = 7 * 24 * 3600;

fn ax_prompt_stamp() -> Option<std::path::PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(
        std::env::var("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from(home).join(".config"))
            .join("pkvm/ax-requested"),
    )
}

/// Port of `accessibility_request` + the 15s poll from `run_client`:
/// silent preflight first (picks up grants made since the last prompt),
/// then one cooldown-gated OS prompt, then poll silently — TCC can report
/// a fresh grant a beat late.
fn accessibility_trusted() -> bool {
    if ax_trusted() {
        return true;
    }
    let last_prompt = ax_prompt_stamp()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if now.saturating_sub(last_prompt) >= AX_REPROMPT_SECONDS {
        if let Some(p) = ax_prompt_stamp() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&p, now.to_string());
        }
        if ax_trusted_prompting() {
            return true;
        }
    }
    for _ in 0..15 {
        if ax_trusted() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    ax_trusted()
}

/// Held mac keycode → its `CGEventFlags` bit (Python `_flags` mask_map).
const MOD_MASK: &[(u16, CGEventFlags)] = &[
    (56, CGEventFlags::CGEventFlagShift),       // LShift
    (60, CGEventFlags::CGEventFlagShift),       // RShift
    (59, CGEventFlags::CGEventFlagControl),     // LControl
    (62, CGEventFlags::CGEventFlagControl),     // RControl
    (58, CGEventFlags::CGEventFlagAlternate),   // LOption
    (61, CGEventFlags::CGEventFlagAlternate),   // ROption
    (55, CGEventFlags::CGEventFlagCommand),     // LCommand
    (54, CGEventFlags::CGEventFlagCommand),     // RCommand
    (63, CGEventFlags::CGEventFlagSecondaryFn), // Fn
];

pub struct MacEmulate {
    source: CGEventSource,
    return_tx: Sender<ReturnInfo>,
    side: Side,
    // Screen bounds + virtual cursor position.
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    x: f64,
    y: f64,
    active: bool,
    // Per-activate settings.
    gain: f64,
    scroll_gain_x: f64,
    scroll_gain_y: f64,
    scroll_invert_x: bool,
    scroll_invert_y: bool,
    pixel_scroll: bool,
    swap_ctrl_cmd: bool,
    return_push: f64,
    // Live state.
    keys: HashSet<u16>,
    buttons: HashSet<u32>,
    scroll_x: f64,
    scroll_y: f64,
    last_click: (u32, Instant, i64),
    press: f64,
    press_t: Instant,
    press_first: Instant,
    key_t: Instant,
}

impl MacEmulate {
    pub fn new(side: Side, return_tx: Sender<ReturnInfo>) -> Result<Self, EmulateError> {
        if !accessibility_trusted() {
            return Err(EmulateError::Permission(
                "Accessibility permission required — enable this app in \
                 System Settings → Privacy & Security → Accessibility; \
                 the client reconnects on its own once granted"
                    .into(),
            ));
        }
        let source = CGEventSource::new(CGEventSourceStateID::Private)
            .map_err(|_| EmulateError::Unavailable("CGEventSourceCreate failed".into()))?;
        let mut emu = Self {
            source,
            return_tx,
            side,
            left: 0.0,
            top: 0.0,
            width: 0.0,
            height: 0.0,
            x: 0.0,
            y: 0.0,
            active: false,
            gain: 1.0,
            scroll_gain_x: 1.0,
            scroll_gain_y: 1.0,
            scroll_invert_x: false,
            scroll_invert_y: false,
            pixel_scroll: true,
            swap_ctrl_cmd: false,
            return_push: RETURN_PUSH,
            keys: HashSet::new(),
            buttons: HashSet::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            last_click: (0, Instant::now(), 0),
            press: 0.0,
            press_t: Instant::now(),
            press_first: Instant::now(),
            key_t: Instant::now(),
        };
        emu.refresh_bounds();
        Ok(emu)
    }

    /// `CGDisplayBounds(CGMainDisplayID())` + real cursor position.
    fn refresh_bounds(&mut self) {
        let b = CGDisplay::main().bounds();
        self.left = b.origin.x;
        self.top = b.origin.y;
        self.width = b.size.width;
        self.height = b.size.height;
        if let Ok(ev) = CGEvent::new(self.source.clone()) {
            let p = ev.location();
            self.x = p.x;
            self.y = p.y;
        }
    }

    fn flags(&self) -> CGEventFlags {
        let mut flags = CGEventFlags::empty();
        for (code, bit) in MOD_MASK {
            if self.keys.contains(code) {
                flags |= *bit;
            }
        }
        flags
    }

    fn post(&self, ev: &CGEvent) {
        ev.set_flags(self.flags());
        ev.post(CGEventTapLocation::HID);
    }

    /// Create + post a mouse event at the tracked position. `button` is a
    /// CGMouseButton index (0..=4); dx/dy fill the delta fields.
    fn mouse(
        &self,
        kind: CGEventType,
        button: u32,
        dx: f64,
        dy: f64,
        click_count: i64,
    ) -> Result<(), EmulateError> {
        let raw = unsafe {
            CGEventCreateMouseEvent(
                self.source.as_ptr(),
                kind,
                CGPoint::new(self.x, self.y),
                button,
            )
        };
        if raw.is_null() {
            return Err(EmulateError::Device(
                "CGEventCreateMouseEvent failed".into(),
            ));
        }
        let ev = unsafe { CGEvent::from_ptr(raw) };
        ev.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_X, dx.round() as i64);
        ev.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y, dy.round() as i64);
        if click_count != 0 {
            ev.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, click_count);
        }
        self.post(&ev);
        Ok(())
    }

    fn key(&mut self, code: u16, down: bool) -> Result<(), EmulateError> {
        self.key_t = Instant::now();
        let repeat = down && self.keys.contains(&code);
        if down {
            self.keys.insert(code);
        } else {
            self.keys.remove(&code);
        }
        let ev = CGEvent::new_keyboard_event(self.source.clone(), code, down)
            .map_err(|_| EmulateError::Device("CGEventCreateKeyboardEvent failed".into()))?;
        ev.set_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT, repeat as i64);
        self.post(&ev);
        Ok(())
    }

    fn scroll_step(&mut self, dx: f64, dy: f64) -> Result<(), EmulateError> {
        if !self.active {
            return Ok(());
        }
        self.scroll_x += dx;
        self.scroll_y += dy;
        let x = self.scroll_x.trunc();
        let y = self.scroll_y.trunc();
        self.scroll_x -= x;
        self.scroll_y -= y;
        if x == 0.0 && y == 0.0 {
            return Ok(());
        }
        let unit = if self.pixel_scroll {
            ScrollEventUnit::PIXEL
        } else {
            ScrollEventUnit::LINE
        };
        let ev = CGEvent::new_scroll_event(self.source.clone(), unit, 2, y as i32, -x as i32, 0)
            .map_err(|_| EmulateError::Device("CGEventCreateScrollWheelEvent failed".into()))?;
        ev.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, PRKV_USERDATA);
        self.post(&ev);
        Ok(())
    }

    /// Port of `MacInjector.handle` move arm — including the return-edge
    /// pressure logic verbatim: overshoot is post-gain, but the threshold
    /// accumulates raw counts so it means the same physical push.
    fn on_move(&mut self, dx: f64, dy: f64) -> Result<(), EmulateError> {
        let (dx, dy) = (dx * self.gain, dy * self.gain);
        if !dx.is_finite() || !dy.is_finite() {
            return Ok(());
        }
        let (nx, ny) = (self.x + dx, self.y + dy);
        let overshoot = match self.side {
            Side::Left => nx - (self.left + self.width - 1.0),
            Side::Right => self.left - nx,
            Side::Top => ny - (self.top + self.height - 1.0),
            Side::Bottom => self.top - ny,
        };
        let now = Instant::now();
        if overshoot > 0.0
            && self.buttons.is_empty()
            && now.duration_since(self.key_t).as_secs_f64() > 0.25
        {
            let push = (overshoot.min(50.0)) / if self.gain > 0.0 { self.gain } else { 1.0 };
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
                Side::Left | Side::Right => (self.y - self.top) / (self.height - 1.0).max(1.0),
                Side::Top | Side::Bottom => (self.x - self.left) / (self.width - 1.0).max(1.0),
            };
            let fraction = fraction.clamp(0.0, 1.0);
            self.release_all();
            let (nx_out, ny_out) = match self.side {
                Side::Top | Side::Bottom => (Some(fraction), None),
                _ => (None, Some(fraction)),
            };
            let _ = self.return_tx.send(ReturnInfo {
                normalized_x: nx_out,
                normalized_y: ny_out,
            });
            return Ok(());
        }
        self.x = nx.clamp(self.left, self.left + self.width - 1.0);
        self.y = ny.clamp(self.top, self.top + self.height - 1.0);
        let kind = if self.buttons.is_empty() {
            CGEventType::MouseMoved
        } else {
            match self.buttons.iter().min().copied().unwrap_or(0) {
                0 => CGEventType::LeftMouseDragged,
                1 => CGEventType::RightMouseDragged,
                _ => CGEventType::OtherMouseDragged,
            }
        };
        let button = self.buttons.iter().min().copied().unwrap_or(0);
        self.mouse(kind, button, dx, dy, 0)
    }

    /// evdev button code → CG button index (left/right/middle/x1/x2 = 0..4).
    fn on_button(&mut self, code: u32, down: bool) -> Result<(), EmulateError> {
        // evdev: 0x110 left, 0x111 right, 0x112 middle, 0x113 side, 0x114 extra
        let button = match code {
            0x110 => 0,
            0x111 => 1,
            0x112 => 2,
            0x113 => 3,
            0x114 => 4,
            _ => return Ok(()),
        };
        let count = if down {
            self.buttons.insert(button);
            let (old, when, count) = self.last_click;
            let count = if old == button && when.elapsed().as_secs_f64() < 0.45 {
                count + 1
            } else {
                1
            };
            self.last_click = (button, Instant::now(), count);
            count
        } else {
            self.buttons.remove(&button);
            self.last_click.2
        };
        let kind = match (button, down) {
            (0, true) => CGEventType::LeftMouseDown,
            (0, false) => CGEventType::LeftMouseUp,
            (1, true) => CGEventType::RightMouseDown,
            (1, false) => CGEventType::RightMouseUp,
            (_, true) => CGEventType::OtherMouseDown,
            (_, false) => CGEventType::OtherMouseUp,
        };
        self.mouse(kind, button, 0.0, 0.0, count)
    }

    fn on_scroll(&mut self, dx: f64, dy: f64) -> Result<(), EmulateError> {
        if !dx.is_finite() || !dy.is_finite() {
            return Ok(());
        }
        // Windows WHEEL_DELTA=120 → 30px or 3 lines per notch.
        let factor = if self.pixel_scroll { 30.0 } else { 3.0 };
        let dx = dx / 120.0
            * factor
            * self.scroll_gain_x
            * if self.scroll_invert_x { -1.0 } else { 1.0 };
        let dy = dy / 120.0
            * factor
            * self.scroll_gain_y
            * if self.scroll_invert_y { -1.0 } else { 1.0 };
        self.scroll_step(dx, dy)
    }
}

impl Emulate for MacEmulate {
    /// Port of `handle("activate")`: apply settings, park the cursor on the
    /// entry edge at the stamped fraction, post one move so it lands.
    fn activate(&mut self, settings: &PeerSettings) -> Result<(), EmulateError> {
        self.release_all();
        self.refresh_bounds();
        if let Some(s) = &settings.side {
            self.side = s.parse().map_err(EmulateError::Device)?;
        }
        self.gain = settings.gain.unwrap_or(1.0);
        let scroll_gain = settings.scroll_gain.unwrap_or(1.0);
        self.scroll_gain_x = settings.scroll_gain_x.unwrap_or(scroll_gain);
        self.scroll_gain_y = settings.scroll_gain_y.unwrap_or(scroll_gain);
        self.scroll_invert_x = settings.scroll_invert_x.unwrap_or(false);
        self.scroll_invert_y = settings.scroll_invert_y.unwrap_or(false);
        self.pixel_scroll = settings.scroll_mode.as_deref().unwrap_or("pixel") == "pixel";
        self.swap_ctrl_cmd = settings.swap_ctrl_cmd.unwrap_or(false)
            || settings.keymap_preset.as_deref() == Some("ctrl_cmd");
        self.return_push = settings.return_push.unwrap_or(RETURN_PUSH);
        for (name, v) in [
            ("gain", self.gain),
            ("scroll_gain_x", self.scroll_gain_x),
            ("scroll_gain_y", self.scroll_gain_y),
            ("return_push", self.return_push),
        ] {
            let (lo, hi) = if name == "return_push" {
                (10.0, 1000.0)
            } else {
                (0.01, 20.0)
            };
            if !v.is_finite() || v < lo || v > hi {
                return Err(EmulateError::Device(format!("invalid {name} {v}")));
            }
        }
        let fraction = match self.side {
            Side::Top | Side::Bottom => settings.normalized_x(),
            _ => settings.normalized_y(),
        };
        self.x = self.left
            + if self.side == Side::Left {
                self.width - 2.0
            } else {
                1.0
            };
        self.y = self.top + fraction * (self.height - 1.0);
        if matches!(self.side, Side::Top | Side::Bottom) {
            self.x = self.left + fraction * (self.width - 1.0);
            self.y = self.top
                + if self.side == Side::Top {
                    self.height - 2.0
                } else {
                    1.0
                };
        }
        self.active = true;
        self.mouse(CGEventType::MouseMoved, 0, 0.0, 0.0, 0)
    }

    fn emit(&mut self, event: &Event) -> Result<(), EmulateError> {
        if !self.active {
            return Ok(());
        }
        match event {
            Event::Move { dx, dy } => self.on_move(*dx, *dy),
            Event::Scroll { dx, dy } => self.on_scroll(*dx, *dy),
            Event::Button { code, down } => self.on_button(*code, *down),
            Event::Key {
                vk,
                scan,
                extended,
                down,
            } => {
                let vk = if self.swap_ctrl_cmd {
                    swap_ctrl_cmd_vk(*vk)
                } else {
                    *vk
                };
                match wire_to_mac(vk, *scan, *extended) {
                    Some(code) => self.key(code, *down),
                    None => Ok(()), // unmapped (e.g. media keys need AppKit)
                }
            }
            // Modifier mask is for receivers that can't track held keys —
            // we track ours, so nothing to do.
            Event::Modifiers { .. } => Ok(()),
        }
    }

    fn deactivate(&mut self) {
        self.release_all();
    }

    /// Port of `release_all` — held keys and buttons are always released,
    /// even if this session is already inactive (never leave stuck keys).
    fn release_all(&mut self) {
        self.active = false;
        for code in std::mem::take(&mut self.keys) {
            if let Ok(ev) = CGEvent::new_keyboard_event(self.source.clone(), code, false) {
                self.post(&ev);
            }
        }
        for button in std::mem::take(&mut self.buttons) {
            let kind = match button {
                0 => CGEventType::LeftMouseUp,
                1 => CGEventType::RightMouseUp,
                _ => CGEventType::OtherMouseUp,
            };
            let _ = self.mouse(kind, button, 0.0, 0.0, 0);
        }
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.press = 0.0;
    }

    /// `CGEventPost` never reports failure — when Accessibility is revoked
    /// events vanish silently. This is the only honest signal: TCC itself.
    fn can_inject(&self) -> bool {
        ax_trusted()
    }
}

impl Drop for MacEmulate {
    fn drop(&mut self) {
        self.release_all();
    }
}

// SAFETY: every touch of the CGEventSource/CF objects is under `&mut self`
// (no aliasing), and CGEventPost is documented as callable from any
// thread — Send is only needed so the session can move the emulator to its
// reader thread once.
unsafe impl Send for MacEmulate {}
