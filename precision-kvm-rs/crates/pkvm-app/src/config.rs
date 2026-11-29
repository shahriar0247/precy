//! `~/.config/pkvm/config.toml` — one file, both roles, same schema on every
//! machine. CLI flags always win over file values so the daemon is testable
//! without touching the persisted config.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 24819;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// "host" | "client" — picked once in the UI, persisted here.
    pub role: Option<String>,
    #[serde(default)]
    pub host: HostSection,
    #[serde(default)]
    pub client: ClientSection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HostSection {
    pub port: u16,
    /// Fallback edge ("left|right|top|bottom") when no peer boxes exist.
    pub side: String,
    /// Pairing token (>=32 chars) — written by the pairing flow.
    pub token: Option<String>,
    /// Expected client address hint (pairing-file default).
    pub peer: String,
    /// SSH target for "Install via SSH…" (M7 deploy).
    pub ssh_target: String,
    /// Layout boxes: peer name -> [x, y, w, h] in the virtual topology.
    pub peers: std::collections::HashMap<String, [i32; 4]>,
    /// Default box size for a newly added client.
    pub peer_size: [i32; 2],
    pub peer_align: f64,
    pub peer_span: f64,
    pub mouse_hz: u32,
    /// Kept for UI parity — the transport is always DTLS; there is no
    /// plaintext mode to toggle.
    pub tls: bool,
    /// mDNS advertise (M7 — persisted now so clients can browse later).
    pub discovery: bool,
    pub emergency_escape_seconds: f64,

    // --- Inputs -------------------------------------------------------------
    pub mouse_mode: String, // "raw" | "system"
    pub gain: f64,
    pub touchpad_gain: f64,
    pub scroll_gain: f64,
    pub scroll_gain_x: f64,
    pub scroll_gain_y: f64,
    pub scroll_invert_x: bool,
    pub scroll_invert_y: bool,
    pub scroll_mode: String, // "pixel" | "line"
    pub gesture_bridge: bool,
    pub native_touchpad: bool,

    // --- Keys ---------------------------------------------------------------
    pub swap_ctrl_cmd: bool,
    pub keymap_preset: Option<String>,
    /// Custom key remaps: PC physical key -> destination key name.
    pub keymap: std::collections::HashMap<String, String>,

    // --- Client-side tweaks (stamped onto Activate) --------------------------
    pub smooth_scroll: bool,
    pub smooth_scroll_ms: u32,
    pub smooth_scroll_hz: u32,
    pub windows_home_end: bool,
    pub windows_word_nav: bool,
    pub win_mouse_accel_off: bool,
    pub win_lock_on_return: bool,

    // --- Sharing -------------------------------------------------------------
    pub clipboard_enabled: bool,
    pub clipboard_max_mb: u32,
    pub mac_mode: bool,
    pub lock_sync: bool,
}

impl Default for HostSection {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            side: "right".into(),
            token: None,
            peer: String::new(),
            ssh_target: String::new(),
            peers: Default::default(),
            peer_size: [1920, 1080],
            peer_align: 0.5,
            peer_span: 0.6,
            mouse_hz: 120,
            tls: true,
            discovery: true,
            emergency_escape_seconds: 1.5,
            mouse_mode: "raw".into(),
            gain: 1.0,
            touchpad_gain: 1.0,
            scroll_gain: 1.0,
            scroll_gain_x: 1.0,
            scroll_gain_y: 1.0,
            scroll_invert_x: false,
            scroll_invert_y: false,
            scroll_mode: "pixel".into(),
            gesture_bridge: true,
            native_touchpad: false,
            swap_ctrl_cmd: false,
            keymap_preset: Some("option_cmd".into()),
            keymap: Default::default(),
            smooth_scroll: true,
            smooth_scroll_ms: 60,
            smooth_scroll_hz: 120,
            windows_home_end: true,
            windows_word_nav: true,
            win_mouse_accel_off: false,
            win_lock_on_return: false,
            clipboard_enabled: true,
            clipboard_max_mb: 128,
            mac_mode: false,
            lock_sync: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientSection {
    pub host: Option<String>,
    pub port: u16,
    pub token: Option<String>,
    /// Pinned host cert fingerprint — learned during pairing.
    pub fingerprint: Option<String>,
    /// Name this machine advertises to the host (peer routing key).
    pub name: Option<String>,
    /// Which edge of *this* machine's screen the host's cursor enters.
    pub side: String,
}

impl Default for ClientSection {
    fn default() -> Self {
        Self {
            host: None,
            port: DEFAULT_PORT,
            token: None,
            fingerprint: None,
            name: None,
            side: "left".into(),
        }
    }
}

pub fn config_path() -> PathBuf {
    dirs_next().join("config.toml")
}

pub fn config_dir() -> PathBuf {
    dirs_next()
}

fn dirs_next() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join("pkvm");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config/pkvm");
    }
    // Windows / fallback
    std::env::var("APPDATA")
        .map(|d| PathBuf::from(d).join("pkvm"))
        .unwrap_or_else(|_| PathBuf::from(".pkvm"))
}

pub fn load() -> Result<Config> {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

#[allow(dead_code)] // the pairing flow (M5) is the first writer
pub fn save(cfg: &Config) -> Result<()> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = config_path();
    let text = toml::to_string_pretty(cfg)?;
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
}

/// Resolve `host[:port]` — accepts IPs, `ip:port`, and DNS/mDNS names.
pub fn client_addr(section: &ClientSection) -> Result<SocketAddr> {
    use std::net::ToSocketAddrs;
    let host = section.host.as_deref().context("client.host not set")?;
    let target = if host.parse::<SocketAddr>().is_ok() || host.contains(':') {
        host.to_string()
    } else {
        format!("{host}:{}", section.port)
    };
    target
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("could not resolve {target}"))
}

/// 64-hex pairing token (same entropy class as Python `secrets.token_hex(32)`).
/// Host-side only — clients receive theirs through pairing.
#[cfg(target_os = "linux")]
pub fn generate_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("system RNG");
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Fold config + overrides into the session-layer `HostConfig`. `token`
/// falls back to a generated ephemeral one — pair against it, then persist.
#[cfg(target_os = "linux")]
pub fn host_session_config(
    cfg: &Config,
    side_override: Option<String>,
    token_override: Option<String>,
    port_override: Option<u16>,
) -> crate::session::HostConfig {
    use pkvm_protocol::PeerSettings;

    let h = &cfg.host;
    let token = token_override
        .or_else(|| h.token.clone())
        .unwrap_or_else(generate_token);
    crate::session::HostConfig {
        listen: SocketAddr::from(([0, 0, 0, 0], port_override.unwrap_or(h.port))),
        token,
        identity_dir: config_dir(),
        edge: pkvm_capture::EdgeConfig {
            peers: h
                .peers
                .iter()
                .map(|(n, r)| (n.clone(), (r[0], r[1], r[2] as u32, r[3] as u32)))
                .collect(),
            side: side_override.unwrap_or_else(|| h.side.clone()),
            peer_align: h.peer_align,
            peer_span: h.peer_span,
            emergency_escape_seconds: h.emergency_escape_seconds,
            touchpad_gain: h.touchpad_gain,
        },
        peer_settings: PeerSettings {
            gain: Some(h.gain),
            scroll_gain: Some(h.scroll_gain),
            scroll_gain_x: Some(h.scroll_gain_x),
            scroll_gain_y: Some(h.scroll_gain_y),
            scroll_invert_x: Some(h.scroll_invert_x),
            scroll_invert_y: Some(h.scroll_invert_y),
            scroll_mode: Some(h.scroll_mode.clone()),
            keymap_preset: h.keymap_preset.clone(),
            smooth_scroll: Some(h.smooth_scroll),
            smooth_scroll_ms: Some(h.smooth_scroll_ms),
            smooth_scroll_hz: Some(h.smooth_scroll_hz),
            windows_home_end: Some(h.windows_home_end),
            windows_word_nav: Some(h.windows_word_nav),
            win_mouse_accel_off: Some(h.win_mouse_accel_off),
            win_lock_on_return: Some(h.win_lock_on_return),
            swap_ctrl_cmd: Some(h.swap_ctrl_cmd),
            ..Default::default()
        },
        buffer_hz: h.mouse_hz,
    }
}

/// Fold config + overrides into the session-layer `ClientConfig`.
pub fn client_session_config(
    cfg: &Config,
    host_override: Option<String>,
    port_override: Option<u16>,
    token_override: Option<String>,
    fingerprint_override: Option<String>,
    name_override: Option<String>,
    side_override: Option<String>,
) -> Result<crate::session::ClientConfig> {
    use pkvm_emulate::Side;
    use std::str::FromStr as _;

    let c = &cfg.client;
    let section = ClientSection {
        host: host_override.or_else(|| c.host.clone()),
        port: port_override.unwrap_or(c.port),
        ..c.clone()
    };
    Ok(crate::session::ClientConfig {
        addr: client_addr(&section)?,
        token: token_override
            .or_else(|| c.token.clone())
            .context("client needs a pairing token")?,
        fingerprint: fingerprint_override
            .or_else(|| c.fingerprint.clone())
            .context("client needs the host fingerprint")?,
        name: name_override.or_else(|| c.name.clone()).unwrap_or_else(|| {
            let h = gethostname::gethostname();
            let h = h.to_string_lossy();
            if h.is_empty() {
                "pkvm-client".into()
            } else {
                h.into_owned()
            }
        }),
        identity_dir: config_dir(),
        side: Side::from_str(side_override.as_deref().unwrap_or(&c.side))
            .map_err(|e| anyhow::anyhow!(e))?,
    })
}
