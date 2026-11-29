//! Input capture — the host side. Takes local devices over when the cursor
//! crosses a configured edge and produces `Event`s.
//!
//! Backend priority (per platform, mirroring what worked in Python):
//! - Linux/GNOME/KDE: `org.freedesktop.portal.InputCapture` (pointer barriers
//!   give compositor-exact edge crossings — see `portal_bridge.py`) over
//!   `zbus`/`ashpd`, with evdev-grab as the low-level fallback.
//! - Linux/wlroots: `wlr-layer-shell` edge windows (lan-mouse approach).
//! - Windows: `WH_KEYBOARD_LL`/`WH_MOUSE_LL` hooks + raw input.
//! - macOS: Quartz `CGEventTapCreate` (needs Accessibility permission).

use pkvm_protocol::Event;

#[cfg(target_os = "linux")]
mod devices;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod safety;

#[cfg(target_os = "linux")]
pub use linux::LinuxCapture;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("capture backend unavailable: {0}")]
    Unavailable(String),
    #[error("portal error: {0}")]
    Portal(String),
    #[error("device error: {0}")]
    Device(String),
}

/// What the capture layer needs to know about the layout around the host.
#[derive(Debug, Clone)]
pub struct EdgeConfig {
    /// Peer name → rectangle (x, y, w, h) in the virtual topology.
    pub peers: Vec<(String, (i32, i32, u32, u32))>,
    /// Fallback edge when only `side` is configured ("left|right|top|bottom").
    pub side: String,
    /// Fraction along the edge where the crossing zone is centered.
    pub peer_align: f64,
    pub peer_span: f64,
    /// Seconds Esc must be held for the emergency stop.
    pub emergency_escape_seconds: f64,
    /// Multiplier on ABS deltas from REL-less pointers (touchpads).
    pub touchpad_gain: f64,
}

/// Events the capture backend reports — input for the wire plus lifecycle
/// signals the session layer turns into `Frame`s.
#[derive(Debug)]
pub enum CaptureEvent {
    /// A captured input event (only produced while active).
    Input(Event),
    /// The cursor crossed into a peer — grab taken.
    Activate {
        peer: String,
        side: &'static str,
        nx: f64,
        ny: f64,
    },
    /// Control returned to local (release()).
    Deactivate,
    /// Panic gesture fired — the session should tear down, not just release.
    Emergency(&'static str),
    /// Non-fatal progress note for the UI's status line.
    Status(String),
    /// Fatal or advisory error from the backend.
    Error(String),
}

/// Sink for captured events — called from the capture thread, must not block.
pub type EventSink = Box<dyn FnMut(CaptureEvent) + Send>;

pub trait Capture: Send {
    /// Install hooks/barriers. Local input stays local until an edge crossing.
    fn start(&mut self, cfg: EdgeConfig, sink: EventSink) -> Result<(), CaptureError>;
    /// Tear down hooks and force-release any grab.
    fn stop(&mut self) -> Result<(), CaptureError>;
    /// True while a client link exists — capture may prepare the grab early.
    fn set_peer_connected(&mut self, _connected: bool) {}
    /// Release an active grab without stopping the backend (return to local).
    fn release(&mut self, _nx: Option<f64>, _ny: Option<f64>) {}
}

/// Backends available on this build target, best-first.
pub fn available_backends() -> &'static [&'static str] {
    #[cfg(target_os = "linux")]
    {
        &["input-capture-portal", "evdev", "layer-shell"]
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
