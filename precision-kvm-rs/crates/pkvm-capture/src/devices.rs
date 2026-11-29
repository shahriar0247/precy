//! evdev device enumeration, classification and grabbing — port of the
//! `EvdevDevice`/`input_devices` parts of `linux_input.py`.

use std::os::fd::RawFd;
use std::os::unix::io::AsRawFd;

use evdev::{AbsoluteAxisCode, Device, KeyCode, RelativeAxisCode};

/// Buttons that cross the wire (Python `_BUTTON_NAMES` — everything else,
/// e.g. BTN_TOUCH, stays local bookkeeping).
pub const BUTTON_CODES: [u16; 5] = [
    KeyCode::BTN_LEFT.0,
    KeyCode::BTN_RIGHT.0,
    KeyCode::BTN_MIDDLE.0,
    KeyCode::BTN_SIDE.0,
    KeyCode::BTN_EXTRA.0,
];

pub struct InputDevice {
    pub dev: Device,
    pub name: String,
    pub is_keyboard: bool,
    pub is_pointer: bool,
    /// REL_* codes this device emits — decides whether ABS also feeds the
    /// virtual cursor (hybrids emitting REL+ABS would double-feed; REL wins).
    pub rels: Vec<u16>,
    grabbed: bool,
}

impl InputDevice {
    fn classify(name: String, dev: Device) -> Self {
        let keys = dev.supported_keys();
        let rels: Vec<u16> = dev
            .supported_relative_axes()
            .map(|a| a.iter().map(|r| r.0).collect())
            .unwrap_or_default();
        let abss = dev.supported_absolute_axes();

        // Python: EV_KEY plus any of codes 30..45, 28 (ENTER), 57 (SPACE).
        let is_keyboard =
            keys.is_some_and(|k| (30u16..45).chain([28, 57]).any(|c| k.contains(KeyCode(c))));

        let has_rel_xy =
            rels.contains(&RelativeAxisCode::REL_X.0) && rels.contains(&RelativeAxisCode::REL_Y.0);
        // Touchpads and absolute pointer devices.
        let has_abs_xy = abss.is_some_and(|a| {
            a.contains(AbsoluteAxisCode::ABS_X)
                && a.contains(AbsoluteAxisCode::ABS_Y)
                && keys.is_some_and(|k| {
                    k.contains(KeyCode::BTN_TOUCH) || k.contains(KeyCode::BTN_LEFT)
                })
        });
        InputDevice {
            dev,
            name,
            is_keyboard,
            is_pointer: has_rel_xy || has_abs_xy,
            rels,
            grabbed: false,
        }
    }

    pub fn fd(&self) -> RawFd {
        self.dev.as_raw_fd()
    }

    /// EVIOCGRAB — steal this device from the compositor while captured.
    pub fn is_grabbed(&self) -> bool {
        self.grabbed
    }

    pub fn grab(&mut self) {
        if !self.grabbed && self.dev.grab().is_ok() {
            self.grabbed = true;
        }
    }

    pub fn ungrab(&mut self) {
        if self.grabbed {
            let _ = self.dev.ungrab();
            self.grabbed = false;
        }
    }
}

/// Openable input nodes, excluding our own virtual devices.
pub fn input_devices() -> Vec<InputDevice> {
    evdev::enumerate()
        .filter_map(|(path, dev)| {
            let name = dev
                .name()
                .map(str::to_owned)
                .unwrap_or_else(|| path.display().to_string());
            if name.starts_with("PrecisionKVM") {
                return None;
            }
            Some(InputDevice::classify(name, dev))
        })
        .collect()
}
