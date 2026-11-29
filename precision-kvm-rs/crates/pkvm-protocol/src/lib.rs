//! Wire types shared by host, client, and UI.
//!
//! Replaces the Python `precision_kvm` stringly-typed event dicts
//! (`{"type": "move", "dx": ..}`) with a typed enum serialized by postcard.
//! Field names and semantics map 1:1 to the Python events so behavior is
//! portable, not reinvented.

use serde::{Deserialize, Serialize};

pub mod geometry;
pub mod keymap;

/// One captured input event. Discrete events (everything except `Move`)
/// must never be silently dropped — a lost key release is worse than a
/// dropped connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// Relative pointer motion; the only event safe to coalesce/drop.
    Move {
        dx: f64,
        dy: f64,
    },
    Scroll {
        dx: f64,
        dy: f64,
    },
    Button {
        code: u32,
        down: bool,
    },
    /// `vk`/`scan`/`extended` mirror the Windows capture fields; macOS and
    /// evdev producers map into the same space (see `keymap.py`).
    Key {
        vk: u16,
        scan: u16,
        extended: bool,
        down: bool,
    },
    /// Wholesale modifier state — the capture layer can send this alongside
    /// key events so the receiver keeps its modifier model in sync.
    Modifiers {
        mask: u32,
    },
}

/// Per-client tunables pushed with `Frame::Activate` — the same settings the
/// Python host stamps onto every `activate` event (`_emit` in session.py).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PeerSettings {
    pub side: Option<String>,
    pub gain: Option<f64>,
    pub scroll_gain: Option<f64>,
    pub scroll_gain_x: Option<f64>,
    pub scroll_gain_y: Option<f64>,
    pub scroll_invert_x: Option<bool>,
    pub scroll_invert_y: Option<bool>,
    pub scroll_mode: Option<String>,
    pub keymap_preset: Option<String>,
    pub smooth_scroll: Option<bool>,
    pub smooth_scroll_ms: Option<u32>,
    pub smooth_scroll_hz: Option<u32>,
    pub windows_home_end: Option<bool>,
    pub windows_word_nav: Option<bool>,
    pub win_mouse_accel_off: Option<bool>,
    pub win_lock_on_return: Option<bool>,
    /// Raw host deltas pushed into the return edge before control returns
    /// (Python `RETURN_PUSH` = 80; validated 10..=1000).
    pub return_push: Option<f64>,
    pub swap_ctrl_cmd: Option<bool>,
    /// Entry position as a fraction along the client's edge — the host
    /// stamps where the cursor crossed so the receiver starts tracking
    /// from the same spot.
    pub normalized_x: Option<f64>,
    pub normalized_y: Option<f64>,
}

impl PeerSettings {
    /// Entry fraction for a left/right side (y-axis of the client's edge).
    pub fn normalized_y(&self) -> f64 {
        self.normalized_y.unwrap_or(0.5).clamp(0.0, 1.0)
    }

    /// Entry fraction for a top/bottom side.
    pub fn normalized_x(&self) -> f64 {
        self.normalized_x.unwrap_or(0.5).clamp(0.0, 1.0)
    }
}

/// Session-level control frames. `Events` carries the batched output of the
/// send-side `EventBuffer`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Frame {
    /// First client→host frame: pairing token (constant-time compared).
    Auth {
        token: String,
    },
    /// Host→client: auth accepted.
    Ready,
    /// Client→host after auth: hostname used for peer routing.
    ClientReady {
        name: String,
    },
    /// Host→client: take control of this peer with these settings.
    Activate {
        peer: String,
        settings: PeerSettings,
    },
    /// Host→client: release control back to the host.
    Deactivate,
    /// Client→host: user pushed back through the edge — return control.
    /// Carries where the cursor re-entered so the host can warp it there.
    Return {
        normalized_x: Option<f64>,
        normalized_y: Option<f64>,
    },
    /// Client→host: post-handshake name update — the host adds it to the
    /// link's alias set so a renamed layout box still routes to this peer.
    Hello {
        name: String,
    },
    Events {
        seq: u64,
        events: Vec<Event>,
    },
    Ping {
        t: u64,
    },
    Pong {
        t: u64,
    },
    /// Client→host: can this machine actually inject input right now?
    /// `false` means injected events are silently dropped (e.g. macOS
    /// Accessibility revoked) — the host must never activate such a peer,
    /// and must release immediately if it's currently sharing to it:
    /// otherwise the input goes into a black hole with the host's real
    /// devices grabbed — dead controls on both machines.
    ClientStatus {
        can_inject: bool,
    },
}

/// Compact binary framing. Length-prefix handled by the transport layer.
pub fn encode(frame: &Frame) -> Result<Vec<u8>, postcard::Error> {
    postcard::to_allocvec(frame)
}

pub fn decode(bytes: &[u8]) -> Result<Frame, postcard::Error> {
    postcard::from_bytes(bytes)
}
