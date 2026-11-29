//! GTK4 + libadwaita UI — one process owning GTK, the tokio runtime, and
//! the session. Closing the window hides it; the tray icon is the real
//! quit path. If this process dies, everything (tray, session, links) dies
//! with it — no daemon subprocess left behind.
//!
//! Threads: GTK main loop owns all widgets (Rc, !Send). A `pkvm-session`
//! thread runs a tokio runtime with the role's session. Two std channels
//! bridge them: session status → UI, tray actions → UI. `session_stop`
//! is the one Arc the session thread shares back so Quit/close can stop it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use anyhow::Result;
use gtk::glib;

use crate::config::{self, Config};
use crate::icon::{self, APP_ID};
use crate::session::{self, SessionMsg};
use crate::tray::{Tray, TrayAction};

/// How the session on the runtime thread is told to stop.
enum SessionStop {
    #[cfg(target_os = "linux")]
    Host(session::HostSession),
    Client(Arc<AtomicBool>),
}

impl SessionStop {
    fn stop(&self) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Host(s) => s.request_stop(),
            Self::Client(flag) => flag.store(true, Ordering::Relaxed),
        }
    }
}

/// Everything GTK callbacks need — Rc because it never leaves the UI thread.
struct Gui {
    window: adw::ApplicationWindow,
    toolbar: adw::ToolbarView,
    quitting: Cell<bool>,
    tray_available: bool,
    tray: Option<Tray>,
    session_stop: Arc<Mutex<Option<SessionStop>>>,
    session_started: Cell<bool>,
    status: std::cell::RefCell<adw::StatusPage>,
}

pub fn run() -> Result<()> {
    if let Err(e) = icon::ensure_desktop_entry() {
        tracing::warn!(%e, "desktop entry install failed");
    }
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_app);
    // Empty argv — GApplication would treat `gui` (our clap arg) as a file.
    app.run_with_args(&[] as &[String]);
    Ok(())
}

fn build_app(app: &adw::Application) {
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("PrecisionKVM")
        .icon_name(APP_ID)
        .default_width(440)
        .default_height(560)
        .content(&toolbar)
        .build();

    let (tray_tx, tray_rx) = mpsc::channel::<TrayAction>();
    let tray = match Tray::start(tray_tx, icon::render_rgba()) {
        Ok(t) => Some(t),
        Err(e) => {
            // No StatusNotifier host (e.g. GNOME without AppIndicator ext)
            // — the window can't hide to the tray, so close must quit.
            tracing::warn!("tray unavailable ({e}) — closing the window quits");
            None
        }
    };

    let gui = Rc::new(Gui {
        window: window.clone(),
        toolbar,
        quitting: Cell::new(false),
        tray_available: tray.is_some(),
        tray,
        session_stop: Arc::new(Mutex::new(None)),
        session_started: Cell::new(false),
        status: std::cell::RefCell::new(adw::StatusPage::new()),
    });

    {
        let gui = gui.clone();
        window.connect_close_request(move |w| {
            if gui.quitting.get() || !gui.tray_available {
                if let Some(stop) = gui.session_stop.lock().unwrap().take() {
                    stop.stop();
                }
                return glib::Propagation::Proceed;
            }
            w.set_visible(false);
            glib::Propagation::Stop
        });
    }

    let (ui_tx, ui_rx) = mpsc::channel::<SessionMsg>();
    start_poll(gui.clone(), ui_rx, tray_rx);
    present_role(gui.clone(), ui_tx);
    window.present();
}

/// Show the role picker, or jump straight into the persisted role.
fn present_role(gui: Rc<Gui>, ui_tx: mpsc::Sender<SessionMsg>) {
    let cfg = config::load().unwrap_or_default();
    match cfg.role.as_deref() {
        Some(role) => {
            show_status(gui.clone(), role);
            start_session(gui, cfg, ui_tx);
        }
        None => show_picker(gui, ui_tx),
    }
}

fn show_picker(gui: Rc<Gui>, ui_tx: mpsc::Sender<SessionMsg>) {
    let page = adw::StatusPage::builder()
        .icon_name(APP_ID)
        .title("PrecisionKVM")
        .description("Share this mouse and keyboard with another machine — or let another machine control this one.")
        .build();

    let buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
    buttons.set_halign(gtk::Align::Center);
    for (label, role, suggested) in [
        ("Host — share my input", "host", true),
        ("Client — be controlled", "client", false),
    ] {
        let btn = gtk::Button::builder()
            .label(label)
            .css_classes(["pill"])
            .build();
        if suggested {
            btn.add_css_class("suggested-action");
        }
        let gui = gui.clone();
        let ui_tx = ui_tx.clone();
        btn.connect_clicked(move |_| {
            let mut cfg = config::load().unwrap_or_default();
            cfg.role = Some(role.into());
            if let Err(e) = config::save(&cfg) {
                tracing::warn!(%e, "could not persist role");
            }
            show_status(gui.clone(), role);
            start_session(gui.clone(), cfg, ui_tx.clone());
        });
        buttons.append(&btn);
    }
    page.set_child(Some(&buttons));

    gui.toolbar.set_content(Some(
        &adw::Clamp::builder().maximum_size(420).child(&page).build(),
    ));
}

fn show_status(gui: Rc<Gui>, role: &str) {
    let status = adw::StatusPage::builder()
        .icon_name(APP_ID)
        .title(if role == "host" { "Hosting" } else { "Client" })
        .description("Starting session…")
        .build();
    *gui.status.borrow_mut() = status.clone();
    gui.toolbar.set_content(Some(
        &adw::Clamp::builder()
            .maximum_size(420)
            .child(&status)
            .build(),
    ));
}

/// Poll both channels on the GTK loop — session status → widgets/tooltip,
/// tray actions → show/hide/quit.
fn start_poll(
    gui: Rc<Gui>,
    ui_rx: mpsc::Receiver<SessionMsg>,
    tray_rx: mpsc::Receiver<TrayAction>,
) {
    glib::timeout_add_local(Duration::from_millis(120), move || {
        while let Ok(msg) = ui_rx.try_recv() {
            apply_session_msg(&gui, msg);
        }
        while let Ok(action) = tray_rx.try_recv() {
            match action {
                TrayAction::ToggleWindow | TrayAction::Show => {
                    if action == TrayAction::ToggleWindow && gui.window.is_visible() {
                        gui.window.set_visible(false);
                    } else {
                        gui.window.present();
                    }
                }
                TrayAction::Quit => {
                    gui.quitting.set(true);
                    if let Some(stop) = gui.session_stop.lock().unwrap().take() {
                        stop.stop();
                    }
                    if let Some(app) = gui.window.application() {
                        app.quit();
                    }
                }
            }
        }
        glib::ControlFlow::Continue
    });
}

fn apply_session_msg(gui: &Rc<Gui>, msg: SessionMsg) {
    let text = match &msg {
        SessionMsg::Status(s) => s.clone(),
        SessionMsg::PeerConnected { name, addr } => format!("Connected • {name} @ {addr}"),
        SessionMsg::PeerDisconnected { name } => format!("Disconnected • {name}"),
        SessionMsg::Active(Some(p)) => format!("Sharing input → {p}"),
        SessionMsg::Active(None) => "Input back to local".into(),
    };
    gui.status.borrow().set_description(Some(&text));
    if let Some(t) = &gui.tray {
        t.set_tooltip(&format!("PrecisionKVM — {text}"));
    }
}

/// One `pkvm-session` thread: tokio runtime + the role's session. `ui_tx`
/// reports status; `session_stop` is filled in so the UI can stop it.
fn start_session(gui: Rc<Gui>, cfg: Config, ui_tx: mpsc::Sender<SessionMsg>) {
    if gui.session_started.replace(true) {
        return;
    }
    let role = cfg.role.clone().unwrap_or_else(|| "host".into());
    let stop_slot = gui.session_stop.clone();
    thread::Builder::new()
        .name("pkvm-session".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let (sess_tx, mut sess_rx) = tokio::sync::mpsc::unbounded_channel();
                tokio::spawn(async move {
                    while let Some(msg) = sess_rx.recv().await {
                        if ui_tx.send(msg).is_err() {
                            return;
                        }
                    }
                });
                match role.as_str() {
                    #[cfg(target_os = "linux")]
                    "host" => {
                        // No persisted token → generate one and save it so
                        // the pairing flow (and a restart) can reuse it.
                        let mut cfg = cfg;
                        let mut token_override = None;
                        if cfg.host.token.is_none() {
                            let t = config::generate_token();
                            cfg.host.token = Some(t.clone());
                            if let Err(e) = config::save(&cfg) {
                                tracing::warn!(%e, "could not persist generated token");
                            } else {
                                token_override = Some(t);
                            }
                        }
                        match session::HostSession::new(
                            config::host_session_config(&cfg, None, token_override, None),
                            sess_tx,
                        ) {
                            Ok(s) => {
                                *stop_slot.lock().unwrap() = Some(SessionStop::Host(s.clone()));
                                if let Err(e) = s.run().await {
                                    tracing::warn!(%e, "host session ended");
                                }
                            }
                            Err(e) => tracing::warn!(%e, "host session failed to start"),
                        }
                    }
                    "client" => match config::client_session_config(
                        &cfg, None, None, None, None, None, None,
                    ) {
                        Ok(cc) => {
                            let flag = Arc::new(AtomicBool::new(false));
                            *stop_slot.lock().unwrap() = Some(SessionStop::Client(flag.clone()));
                            let _ = session::run_client_forever(cc, sess_tx, flag).await;
                        }
                        Err(e) => tracing::warn!(%e, "client session failed to start"),
                    },
                    other => tracing::warn!(%other, "unknown role"),
                }
            });
        })
        .expect("spawn session thread");
}
