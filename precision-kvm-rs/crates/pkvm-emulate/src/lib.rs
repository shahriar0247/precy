//! Input emulation — the client side. Injects received `Event`s into the
//! local OS as if they came from real hardware.
//!
//! Backend priority (per platform):
//! - Linux: `uinput` virtual devices (compositor-agnostic — works on Wayland
//!   and X11 alike) or `libei` where a RemoteDesktop session exists.
//! - Windows: `SendInput`.
//! - macOS: `CGEventPost` to the HID tap (needs Accessibility permission).

use std::str::FromStr;
use std::sync::mpsc::Sender;

use pkvm_protocol::{Event, PeerSettings};

#[cfg(target_os = "linux")]
pub use pkvm_protocol::geometry;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod uinput;

#[cfg(target_os = "macos")]
pub use macos::MacEmulate;
#[cfg(target_os = "linux")]
pub use uinput::UinputEmulate;

#[derive(Debug, thiserror::Error)]
pub enum EmulateError {
    #[error("emulation backend unavailable: {0}")]
    Unavailable(String),
    #[error("missing permission: {0}")]
    Permission(String),
    #[error("device error: {0}")]
    Device(String),
}

/// Which edge of *this* machine's screen the host cursor enters through.
/// `Left` = the host sits to the right of this machine (same convention as
/// lan-mouse and the Python app).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}

impl FromStr for Side {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "top" => Ok(Self::Top),
            "bottom" => Ok(Self::Bottom),
            _ => Err(format!("invalid monitor side {s:?}")),
        }
    }
}

/// The user pushed the cursor through the return edge — send upstream so the
/// session layer emits `Frame::Return`.
#[derive(Debug, Clone, Copy)]
pub struct ReturnInfo {
    pub normalized_x: Option<f64>,
    pub normalized_y: Option<f64>,
}

pub trait Emulate: Send {
    /// Take control: apply `PeerSettings`, park the cursor on the entry edge.
    fn activate(&mut self, settings: &PeerSettings) -> Result<(), EmulateError>;
    /// Inject one event immediately — input path must not be queued behind
    /// bulk traffic.
    fn emit(&mut self, event: &Event) -> Result<(), EmulateError>;
    /// Hand control back — releases all held state.
    fn deactivate(&mut self);
    /// Release every held key/button — called on disconnect so the client is
    /// never left with stuck modifiers.
    fn release_all(&mut self);
    /// Would `emit` actually land? macOS `CGEventPost` fails *silently* when
    /// Accessibility is missing/revoked — the session layer polls this and
    /// reports it upstream (`Frame::ClientStatus`) so the host never feeds
    /// a black hole. Default true: uinput either opened or `new` failed.
    fn can_inject(&self) -> bool {
        true
    }
}

/// Backends available on this build target, best-first.
pub fn available_backends() -> &'static [&'static str] {
    #[cfg(target_os = "linux")]
    {
        &["uinput", "libei"]
    }
    #[cfg(target_os = "windows")]
    {
        &["windows"]
    }
    #[cfg(target_os = "macos")]
    {
        &["macos"]
    }
}

/// Open the best backend for this platform.
///
/// `return_tx` receives `ReturnInfo` whenever the user pushes through the
/// return edge. `side` is the default entry edge (overridden per-activate).
pub fn open(side: Side, return_tx: Sender<ReturnInfo>) -> Result<Box<dyn Emulate>, EmulateError> {
    #[cfg(target_os = "linux")]
    {
        return Ok(Box::new(uinput::UinputEmulate::new(side, return_tx)?));
    }
    #[cfg(target_os = "macos")]
    {
        return Ok(Box::new(macos::MacEmulate::new(side, return_tx)?));
    }
    #[allow(unreachable_code)]
    Err(EmulateError::Unavailable(format!(
        "no emulation backend for {}",
        std::env::consts::OS
    )))
}
