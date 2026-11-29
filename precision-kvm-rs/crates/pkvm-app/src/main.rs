//! PrecisionKVM — one binary, both roles.
//!
//! `pkvm` (or `pkvm gui`) opens the GTK4/libadwaita UI. `pkvm daemon` runs
//! headless using the persisted role. The same app shows a minimal view when
//! acting as a client and the full topology/settings UI when hosting.

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use tracing_subscriber::EnvFilter;

mod config;
#[cfg(target_os = "linux")]
mod gui;
#[cfg(target_os = "linux")]
mod gui_canvas;
#[cfg(target_os = "linux")]
mod gui_pages;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod icon;
#[cfg(target_os = "macos")]
mod macos_app;
mod session;
#[cfg(target_os = "linux")]
mod tray;

#[derive(Parser)]
#[command(name = "pkvm", version, about = "PrecisionKVM — software KVM")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

/// `pkvm daemon` — flags override `~/.config/pkvm/config.toml` so a manual
/// pair works without touching the file.
#[derive(Args, Default)]
struct DaemonArgs {
    /// host | client (default: config's persisted role, else host)
    #[arg(long)]
    role: Option<String>,
    /// Client: host address or host:port to connect to
    #[arg(long)]
    host: Option<String>,
    #[arg(long)]
    port: Option<u16>,
    /// Pairing token (>=32 chars); hosts may omit it to generate one
    #[arg(long)]
    token: Option<String>,
    /// Client: pinned host fingerprint (learn it via pairing/fetch)
    #[arg(long)]
    fingerprint: Option<String>,
    /// Host: fallback edge for input sharing (left|right|top|bottom)
    #[arg(long)]
    side: Option<String>,
    /// Name this machine advertises to the peer
    #[arg(long)]
    name: Option<String>,
}

#[derive(Subcommand)]
enum Commands {
    /// Launch the graphical app (default).
    Gui,
    /// Run headless with the persisted role and config.
    Daemon(DaemonArgs),
    /// Manage clients, pairing and config from the terminal.
    Cli,
    /// Dev tool: inject a canned input sequence through the emulation
    /// backend (like lan-mouse's test-emulation). Watch `evtest` to verify.
    TestEmulation,
    /// Dev tool: print captured input events (stub until M3).
    TestCapture,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "pkvm=info".into()))
        .init();

    match Cli::parse().command.unwrap_or(Commands::Gui) {
        #[cfg(target_os = "linux")]
        Commands::Gui => gui::run(),
        #[cfg(target_os = "macos")]
        Commands::Gui => macos_app::run(),
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        Commands::Gui => {
            anyhow::bail!("the GUI isn't available on this platform yet — use `pkvm daemon`")
        }
        Commands::Daemon(args) => daemon::run(args),
        Commands::Cli => {
            tracing::error!("cli not implemented yet — see REWRITE_PROMPT.md M4");
            Ok(())
        }
        Commands::TestEmulation => test_emulation::run(),
        Commands::TestCapture => test_capture::run(),
    }
}

/// Dev tool: run the capture backend and print every `CaptureEvent` —
/// push the cursor into a configured edge to see the grab take over.
/// Ctrl-C exits.
#[cfg(target_os = "linux")]
mod test_capture {
    use anyhow::Result;
    use pkvm_capture::{CaptureEvent, EdgeConfig, LinuxCapture};

    pub fn run() -> Result<()> {
        let cfg = EdgeConfig {
            peers: Vec::new(), // falls back to a single "peer" on `side`
            side: "left".into(),
            peer_align: 0.5,
            peer_span: 0.6,
            emergency_escape_seconds: 1.5,
            touchpad_gain: 1.0,
        };
        let mut cap = LinuxCapture::new();
        cap.start(
            cfg,
            Box::new(|ev| {
                let line = match &ev {
                    CaptureEvent::Input(e) => format!("event {e:?}"),
                    CaptureEvent::Activate { peer, side, nx, ny } => {
                        format!("ACTIVATE {peer} {side} nx={nx:.2} ny={ny:.2}")
                    }
                    CaptureEvent::Deactivate => "DEACTIVATE".into(),
                    CaptureEvent::Emergency(r) => format!("EMERGENCY {r}"),
                    CaptureEvent::Status(s) => format!("status {s}"),
                    CaptureEvent::Error(e) => format!("ERROR {e}"),
                };
                println!("{line}");
            }),
        );
        // Pretend a peer is connected so edges fire.
        cap.set_peer_connected(true);
        println!("capturing — Ctrl-C to stop");
        loop {
            std::thread::park();
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod test_capture {
    use anyhow::Result;
    pub fn run() -> Result<()> {
        anyhow::bail!("test-capture has no backend on this platform yet (M6)")
    }
}

/// Canned injection sequence for `pkvm test-emulation`: activate, square
/// pointer path, click, scroll, type "PKVM", release, deactivate.
#[cfg(target_os = "linux")]
mod test_emulation {
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::Duration;

    use anyhow::Result;
    use pkvm_emulate::Side;
    use pkvm_protocol::{Event, PeerSettings};

    pub fn run() -> Result<()> {
        let (tx, rx) = channel();
        let mut emu = pkvm_emulate::open(Side::Left, tx)?;
        let mut settings = PeerSettings {
            side: Some("left".into()),
            ..Default::default()
        };
        settings.normalized_y = Some(0.5);
        emu.activate(&settings)?;
        println!("device up — cursor should jump to the right edge in a moment");
        thread::sleep(Duration::from_millis(400));

        // Square path: 4 × 20 deltas of 15 counts.
        for (dx, dy) in [(15.0, 0.0), (0.0, 15.0), (-15.0, 0.0), (0.0, -15.0)] {
            for _ in 0..20 {
                emu.emit(&Event::Move { dx, dy })?;
                thread::sleep(Duration::from_millis(5));
            }
        }

        emu.emit(&Event::Button {
            code: 0x110,
            down: true,
        })?; // BTN_LEFT
        emu.emit(&Event::Button {
            code: 0x110,
            down: false,
        })?;

        emu.emit(&Event::Scroll {
            dx: 0.0,
            dy: -360.0,
        })?; // 3 notches down

        // "PKVM" — wire carries (vk, scan, extended); the emulator maps to
        // evdev: P=25 K=37 V=47 M=50.
        for (vk, scan) in [(0x50u16, 0x19u16), (0x4B, 0x25), (0x56, 0x2F), (0x4D, 0x32)] {
            emu.emit(&Event::Key {
                vk,
                scan,
                extended: false,
                down: true,
            })?;
            emu.emit(&Event::Key {
                vk,
                scan,
                extended: false,
                down: false,
            })?;
        }

        emu.deactivate();
        println!("done — return events seen: {}", rx.try_iter().count());
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
mod test_emulation {
    use anyhow::Result;
    pub fn run() -> Result<()> {
        anyhow::bail!("test-emulation has no backend on this platform yet (M6)")
    }
}

/// Headless runner: merges config.toml with CLI flags, runs the role's
/// session until Ctrl-C. Host on Linux only until M6 lands other captures.
mod daemon {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use anyhow::{Result, bail};
    use tracing::info;

    use crate::DaemonArgs;
    use crate::config;
    use crate::session::SessionMsg;

    /// Session status → log lines (the GUI will turn these into toasts).
    fn print_messages(mut rx: tokio::sync::mpsc::UnboundedReceiver<SessionMsg>) {
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    SessionMsg::Status(s) => info!("{s}"),
                    SessionMsg::PeerConnected { name, addr } => {
                        info!("client connected: {name} @ {addr}")
                    }
                    SessionMsg::PeerDisconnected { name } => info!("client gone: {name}"),
                    SessionMsg::Active(Some(p)) => info!("sharing input → {p}"),
                    SessionMsg::Active(None) => info!("input back to local"),
                    SessionMsg::Links(_) => {}
                }
            }
        });
    }

    #[cfg(target_os = "linux")]
    async fn run_host(cfg: &config::Config, args: &DaemonArgs) -> Result<()> {
        use crate::session::HostSession;

        let token = args
            .token
            .clone()
            .or_else(|| cfg.host.token.clone())
            .or_else(|| {
                let t = config::generate_token();
                info!("no pairing token configured — generated ephemeral token: {t}");
                info!(
                    "persist it under [host].token in {} (or pass --token)",
                    config::config_path().display()
                );
                Some(t)
            });
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        print_messages(rx);
        let session = HostSession::new(
            config::host_session_config(cfg, args.side.clone(), token, args.port),
            tx,
        )?;
        tokio::spawn({
            let session = session.clone();
            async move {
                let _ = tokio::signal::ctrl_c().await;
                session.request_stop();
            }
        });
        session.run().await
    }

    async fn run_client(cfg: &config::Config, args: &DaemonArgs) -> Result<()> {
        use crate::session::run_client_forever;

        let stop = Arc::new(AtomicBool::new(false));
        tokio::spawn({
            let s = stop.clone();
            async move {
                let _ = tokio::signal::ctrl_c().await;
                s.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        print_messages(rx);
        run_client_forever(
            config::client_session_config(
                cfg,
                args.host.clone(),
                args.port,
                args.token.clone(),
                args.fingerprint.clone(),
                args.name.clone(),
                args.side.clone(),
            )?,
            tx,
            stop,
        )
        .await
    }

    pub fn run(args: DaemonArgs) -> Result<()> {
        let cfg = config::load()?;
        let role = args
            .role
            .clone()
            .or_else(|| cfg.role.clone())
            .unwrap_or_else(|| "host".into());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()?;
        rt.block_on(async move {
            match role.as_str() {
                "host" => {
                    #[cfg(target_os = "linux")]
                    {
                        run_host(&cfg, &args).await
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        bail!("host capture is Linux-only until M6 (windows/macos backends)")
                    }
                }
                "client" => run_client(&cfg, &args).await,
                other => bail!("unknown role {other:?} — expected host|client"),
            }
        })
    }
}
