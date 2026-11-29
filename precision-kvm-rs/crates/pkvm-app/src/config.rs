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
    /// Layout boxes: peer name -> [x, y, w, h] in the virtual topology.
    pub peers: std::collections::HashMap<String, [i32; 4]>,
    pub peer_align: f64,
    pub peer_span: f64,
    pub mouse_hz: u32,
    pub emergency_escape_seconds: f64,
    pub touchpad_gain: f64,
    /// Stamped onto every Activate (per-client tuning, keymap preset).
    pub gain: f64,
    pub scroll_gain: f64,
    pub swap_ctrl_cmd: bool,
    pub keymap_preset: Option<String>,
}

impl Default for HostSection {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            side: "right".into(),
            token: None,
            peers: Default::default(),
            peer_align: 0.5,
            peer_span: 0.6,
            mouse_hz: 120,
            emergency_escape_seconds: 1.5,
            touchpad_gain: 1.0,
            gain: 1.0,
            scroll_gain: 1.0,
            swap_ctrl_cmd: false,
            keymap_preset: None,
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
