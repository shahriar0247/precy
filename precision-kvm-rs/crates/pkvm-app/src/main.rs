//! PrecisionKVM — one binary, both roles.
//!
//! `pkvm` (or `pkvm gui`) opens the GTK4/libadwaita UI. `pkvm daemon` runs
//! headless using the persisted role. The same app shows a minimal view when
//! acting as a client and the full topology/settings UI when hosting.

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use tracing_subscriber::EnvFilter;

mod config;
mod session;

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
        Commands::Gui => gui::run(),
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

mod gui {
    use adw::prelude::*;
    use anyhow::Result;
    use gtk::glib;

    const APP_ID: &str = "io.github.shahriar0247.PrecisionKVM";

    pub fn run() -> Result<()> {
        let app = adw::Application::builder().application_id(APP_ID).build();
        app.connect_activate(|app| build_window(app).present());
        app.run();
        Ok(())
    }

    fn build_window(app: &adw::Application) -> adw::ApplicationWindow {
        let nav = adw::NavigationView::new();
        nav.push(&page("PrecisionKVM", role_picker(&nav)));

        adw::ApplicationWindow::builder()
            .application(app)
            .default_width(480)
            .default_height(640)
            .content(&nav)
            .build()
    }

    /// NavigationPage = ToolbarView(headerbar) + content, so the NavigationView
    /// gets a free back button when we push pages.
    fn page(title: &str, content: impl IsA<gtk::Widget>) -> adw::NavigationPage {
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&content));
        adw::NavigationPage::new(&toolbar, title)
    }

    fn role_picker(nav: &adw::NavigationView) -> gtk::Widget {
        let status = adw::StatusPage::builder()
            .icon_name("input-mouse-symbolic")
            .title("PrecisionKVM")
            .description("Share this mouse and keyboard with another machine — or let another machine control this one.")
            .build();

        let host_btn = gtk::Button::builder()
            .label("Host — share my input")
            .css_classes(["suggested-action", "pill"])
            .build();
        let client_btn = gtk::Button::builder()
            .label("Client — be controlled")
            .css_classes(["pill"])
            .build();

        host_btn.connect_clicked(glib::clone!(
            #[weak]
            nav,
            move |_| nav.push(&host_page())
        ));
        client_btn.connect_clicked(glib::clone!(
            #[weak]
            nav,
            move |_| nav.push(&client_page())
        ));

        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
        buttons.append(&host_btn);
        buttons.append(&client_btn);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
        content.set_valign(gtk::Align::Center);
        content.append(&status);
        content.append(&buttons);

        let clamp = adw::Clamp::builder()
            .maximum_size(360)
            .child(&content)
            .build();
        clamp.upcast()
    }

    /// Client role: deliberately minimal — pair, see status, that's it.
    fn client_page() -> adw::NavigationPage {
        let status = adw::StatusPage::builder()
            .icon_name("network-receive-symbolic")
            .title("Client")
            .description("Waiting for a paired host. Once connected, this device is controlled over the network — nothing else to do here.")
            .build();
        page("Client", clamp(status))
    }

    /// Host role: the full UI will live here — topology canvas, client list,
    /// settings, latency graph. Placeholder shows the intended surface.
    fn host_page() -> adw::NavigationPage {
        let status = adw::StatusPage::builder()
            .icon_name("computer-symbolic")
            .title("Host")
            .description("Topology canvas + client list + settings land here — milestone M4/M5 in REWRITE_PROMPT.md.")
            .build();
        page("Host", clamp(status))
    }

    fn clamp(child: impl IsA<gtk::Widget>) -> adw::Clamp {
        adw::Clamp::builder()
            .maximum_size(400)
            .child(&child)
            .build()
    }
}

/// Headless runner: merges config.toml with CLI flags, runs the role's
/// session until Ctrl-C. Host on Linux only until M6 lands other captures.
mod daemon {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use anyhow::{Context, Result, bail};
    use tracing::info;

    use crate::DaemonArgs;
    use crate::config;
    use crate::session::{ClientConfig, SessionMsg};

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
                }
            }
        });
    }

    fn gen_token() -> String {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).expect("system RNG");
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[cfg(target_os = "linux")]
    async fn run_host(cfg: &config::Config, args: &DaemonArgs) -> Result<()> {
        use pkvm_capture::EdgeConfig;
        use pkvm_protocol::PeerSettings;
        use std::net::SocketAddr;

        use crate::session::HostSession;

        let h = &cfg.host;
        let token = args
            .token
            .clone()
            .or_else(|| h.token.clone())
            .unwrap_or_else(|| {
                let t = gen_token();
                info!("no pairing token configured — generated ephemeral token: {t}");
                info!(
                    "persist it under [host].token in {}",
                    config::config_path().display()
                );
                t
            });
        let port = args.port.unwrap_or(h.port);
        let edge = EdgeConfig {
            peers: h
                .peers
                .iter()
                .map(|(n, r)| (n.clone(), (r[0], r[1], r[2] as u32, r[3] as u32)))
                .collect(),
            side: args.side.clone().unwrap_or_else(|| h.side.clone()),
            peer_align: h.peer_align,
            peer_span: h.peer_span,
            emergency_escape_seconds: h.emergency_escape_seconds,
            touchpad_gain: h.touchpad_gain,
        };
        let session = HostSession::new(
            crate::session::HostConfig {
                listen: SocketAddr::from(([0, 0, 0, 0], port)),
                token,
                identity_dir: config::config_dir(),
                edge,
                peer_settings: PeerSettings {
                    gain: Some(h.gain),
                    scroll_gain: Some(h.scroll_gain),
                    swap_ctrl_cmd: Some(h.swap_ctrl_cmd),
                    keymap_preset: h.keymap_preset.clone(),
                    ..Default::default()
                },
                buffer_hz: h.mouse_hz,
            },
            {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                print_messages(rx);
                tx
            },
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
        use pkvm_emulate::Side;
        use std::str::FromStr as _;

        use crate::session::run_client_forever;

        let c = &cfg.client;
        let host = args.host.clone().or_else(|| c.host.clone());
        let section = config::ClientSection {
            host,
            port: args.port.unwrap_or(c.port),
            ..c.clone()
        };
        let addr = config::client_addr(&section)?;
        let token = args
            .token
            .clone()
            .or_else(|| c.token.clone())
            .context("client needs a pairing token (--token or [client].token)")?;
        let fingerprint = args
            .fingerprint
            .clone()
            .or_else(|| c.fingerprint.clone())
            .context("client needs the host fingerprint (--fingerprint or [client].fingerprint)")?;
        let name = args
            .name
            .clone()
            .or_else(|| c.name.clone())
            .unwrap_or_else(|| {
                let h = gethostname::gethostname();
                let h = h.to_string_lossy();
                if h.is_empty() {
                    "pkvm-client".into()
                } else {
                    h.into_owned()
                }
            });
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
            ClientConfig {
                addr,
                token,
                fingerprint,
                name,
                identity_dir: config::config_dir(),
                side: Side::from_str(args.side.as_deref().unwrap_or(&c.side))
                    .map_err(|e| anyhow::anyhow!(e))?,
            },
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
