//! Native macOS shell — NSApplication + NSStatusItem menu-bar app driving the
//! same session plumbing as the GTK frontend. One binary, one flow:
//! `pkvm` (no args, or `pkvm gui`) → this app; `pkvm daemon` stays headless.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use anyhow::Result;
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::NSTimer;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};

use crate::config::{self, Config};
use crate::icon;
use crate::session::{self, SessionMsg};

const ID_STATUS: &str = "pkvm-status";
const ID_START: &str = "pkvm-start";
const ID_ROLE_CLIENT: &str = "pkvm-role-client";
const ID_ROLE_HOST: &str = "pkvm-role-host";
const ID_QUIT: &str = "pkvm-quit";

struct App {
    mtm: MainThreadMarker,
    status_item: MenuItem,
    start_item: MenuItem,
    role_client: CheckMenuItem,
    role_host: CheckMenuItem,
    cfg: Config,
    rx: tokio::sync::mpsc::UnboundedReceiver<SessionMsg>,
    tx: tokio::sync::mpsc::UnboundedSender<SessionMsg>,
    menu_rx: mpsc::Receiver<MenuEvent>,
    /// (stop flag, ended flag) for the session thread, if running.
    session: Option<(Arc<AtomicBool>, Arc<AtomicBool>)>,
    status: String,
}

impl App {
    fn tick(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                SessionMsg::Status(s) => {
                    self.status = s.clone();
                    self.status_item.set_text(format!("PrecisionKVM — {s}"));
                }
                SessionMsg::PeerConnected { name, .. } => {
                    self.status = format!("Connected • {name}");
                    self.status_item
                        .set_text(format!("PrecisionKVM — {}", self.status));
                }
                SessionMsg::PeerDisconnected { name } => {
                    self.status = format!("{name} disconnected");
                    self.status_item
                        .set_text(format!("PrecisionKVM — {}", self.status));
                }
                SessionMsg::Active(Some(peer)) => {
                    self.status_item
                        .set_text(format!("PrecisionKVM — sharing → {peer}"));
                }
                SessionMsg::Active(None) => self
                    .status_item
                    .set_text(format!("PrecisionKVM — {}", self.status)),
                SessionMsg::Links(links) => {
                    if let Some(l) = links.first() {
                        let rtt = l
                            .rtt_ms
                            .map(|r| format!("{r:.0}ms"))
                            .unwrap_or_else(|| "…".into());
                        let arrow = if l.active { " ⇄" } else { "" };
                        self.status_item.set_text(format!(
                            "PrecisionKVM — {} @ {} ({rtt}){arrow}",
                            l.name, l.addr
                        ));
                    }
                }
            }
        }
        while let Ok(ev) = self.menu_rx.try_recv() {
            match ev.id().0.as_str() {
                ID_START => self.toggle_session(),
                ID_ROLE_CLIENT => self.set_role("client"),
                ID_ROLE_HOST => self.set_role("host"),
                ID_QUIT => {
                    self.stop_session();
                    NSApplication::sharedApplication(self.mtm).terminate(None);
                }
                _ => {}
            }
        }
        if let Some((_, ended)) = &self.session
            && ended.load(Ordering::Relaxed)
        {
            self.session = None;
            self.start_item.set_text("Start sharing");
        }
    }

    fn toggle_session(&mut self) {
        if self.session.is_some() {
            self.stop_session();
            self.start_item.set_text("Start sharing");
            self.status_item.set_text("PrecisionKVM — stopped");
            return;
        }
        match self.cfg.role.as_deref() {
            Some("host") => {
                self.status_item
                    .set_text("PrecisionKVM — host capture isn't available on macOS yet");
            }
            _ => match config::client_session_config(&self.cfg, None, None, None, None, None, None)
            {
                Ok(ccfg) => {
                    let stop = Arc::new(AtomicBool::new(false));
                    let ended = Arc::new(AtomicBool::new(false));
                    let (s2, e2) = (stop.clone(), ended.clone());
                    let tx = self.tx.clone();
                    std::thread::Builder::new()
                        .name("pkvm-session".into())
                        .spawn(move || {
                            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
                            if let Err(e) = rt.block_on(session::run_client_forever(ccfg, tx, s2)) {
                                tracing::warn!(%e, "session ended");
                            }
                            e2.store(true, Ordering::Relaxed);
                        })
                        .expect("spawn session");
                    self.session = Some((stop, ended));
                    self.start_item.set_text("Stop sharing");
                    self.status_item.set_text("PrecisionKVM — connecting…");
                }
                Err(e) => {
                    self.status_item.set_text(format!("PrecisionKVM — {e}"));
                }
            },
        }
    }

    fn stop_session(&mut self) {
        if let Some((stop, _)) = self.session.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn set_role(&mut self, role: &str) {
        self.cfg.role = Some(role.to_string());
        let _ = config::save(&self.cfg);
        self.role_client.set_checked(role == "client");
        self.role_host.set_checked(role == "host");
        if self.session.is_some() {
            // Apply immediately — stop then restart under the new role.
            self.stop_session();
            self.toggle_session();
        }
    }
}

pub fn run() -> Result<()> {
    let mtm = MainThreadMarker::new().expect("pkvm gui must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    // Menu-bar agent — no Dock icon (same as LSUIElement in the bundle).
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let cfg = config::load().unwrap_or_default();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (menu_tx, menu_rx) = mpsc::channel::<MenuEvent>();
    MenuEvent::set_event_handler(Some(move |ev| {
        let _ = menu_tx.send(ev);
    }));

    let status_item = MenuItem::with_id(ID_STATUS, "PrecisionKVM", false, None);
    let role_client = CheckMenuItem::with_id(
        ID_ROLE_CLIENT,
        "Client — receive input from the host",
        true,
        cfg.role.as_deref() == Some("client"),
        None,
    );
    let role_host = CheckMenuItem::with_id(
        ID_ROLE_HOST,
        "Host — share this Mac's input (pending macOS capture)",
        true,
        cfg.role.as_deref() == Some("host"),
        None,
    );
    let start_item = MenuItem::with_id(ID_START, "Start sharing", true, None);
    let quit_item = MenuItem::with_id(ID_QUIT, "Quit PrecisionKVM", true, None);

    let menu = Menu::new();
    menu.append(&status_item)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append_items(&[&role_client, &role_host])?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&start_item)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&quit_item)?;

    let (rgba, w, h) = icon::render_rgba();
    let _tray = TrayIconBuilder::new()
        .with_id("pkvm")
        .with_menu(Box::new(menu))
        .with_tooltip("PrecisionKVM")
        .with_menu_on_left_click(true)
        .with_icon(Icon::from_rgba(rgba, w, h)?)
        .build()?;

    let state = Arc::new(Mutex::new(App {
        mtm,
        status_item,
        start_item,
        role_client,
        role_host,
        cfg,
        rx,
        tx,
        menu_rx,
        session: None,
        status: "idle".into(),
    }));

    // Auto-start when the config already carries a working pairing — the
    // daemon-equivalent behaviour users expect from a menu-bar agent.
    {
        let mut a = state.lock().unwrap();
        if a.cfg.role.as_deref() == Some("client") && a.cfg.client.host.is_some() {
            a.toggle_session();
        }
    }

    // NSApp's run loop stays on the main thread — an NSTimer drains the
    // session/menu channels there (block must be Send; state is Arc<Mutex>).
    let tick_state = Arc::clone(&state);
    let block = RcBlock::new(move |_timer: NonNull<NSTimer>| {
        if let Ok(mut a) = tick_state.lock() {
            a.tick();
        }
    });
    let _timer =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.15, true, &block) };

    app.run();
    Ok(())
}
