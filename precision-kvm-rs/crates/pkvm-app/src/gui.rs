//! GTK4 + libadwaita UI — one process owning GTK, the tokio runtime, and
//! the session. Closing the window hides it; the tray icon is the real
//! quit path. If this process dies, everything (tray, session, links) dies
//! with it — no daemon subprocess left behind.
//!
//! Threads: GTK main loop owns all widgets (Rc, !Send). A `pkvm-session`
//! thread runs a tokio runtime with the role's session; Start/Stop/Apply
//! spawn/stop it. Two std channels bridge: session status → UI, tray → UI.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use anyhow::Result;
use gtk::glib;

use crate::config::{self, Config};
use crate::gui_pages::{self, Pages};
use crate::icon::{self, APP_ID};
use crate::session::{self, LinkInfo, SessionMsg};
use crate::tray::{Tray, TrayAction};

enum SessionStop {
    #[cfg(target_os = "linux")]
    Host(session::HostSession),
    Client {
        stop: Arc<AtomicBool>,
        release: Arc<AtomicBool>,
    },
}

impl SessionStop {
    fn stop(&self) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Host(s) => s.request_stop(),
            Self::Client { stop, .. } => stop.store(true, Ordering::Relaxed),
        }
    }
}

struct Gui {
    window: adw::ApplicationWindow,
    toast: adw::ToastOverlay,
    quitting: Cell<bool>,
    tray_available: bool,
    tray: Option<Tray>,
    session_stop: Arc<Mutex<Option<SessionStop>>>,
    /// The session thread sets this for its whole lifetime — the UI ticks
    /// it to flip Start/Stop sensitivity and to sequence restarts.
    session_running: Arc<AtomicBool>,
    /// A start that waits for the current session to finish dying.
    pending_start: Cell<bool>,
    status_line: gtk::Label,
    stats_line: gtk::Label,
    latency: gtk::DrawingArea,
    rtt: RefCell<VecDeque<f64>>,
    links: RefCell<Vec<LinkInfo>>,
    cfg: Rc<RefCell<Config>>,
    pages: Pages,
    start_btn: gtk::Button,
    stop_btn: gtk::Button,
    return_btn: gtk::Button,
    apply_btn: gtk::Button,
    ui_tx: mpsc::Sender<SessionMsg>,
}

pub fn run() -> Result<()> {
    #[cfg(target_os = "linux")]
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
    let cfg = Rc::new(RefCell::new(config::load().unwrap_or_default()));

    let header = adw::HeaderBar::new();
    let start_btn = gtk::Button::with_label("Start sharing");
    start_btn.add_css_class("suggested-action");
    let stop_btn = gtk::Button::with_label("Stop");
    stop_btn.set_sensitive(false);
    let return_btn = gtk::Button::with_label("Return control");
    return_btn.set_tooltip_text(Some(
        "Hand input back to the host — clickable because a client's own devices are never grabbed",
    ));
    return_btn.set_sensitive(false);
    let apply_btn = gtk::Button::with_label("Apply & reconnect");
    header.pack_start(&start_btn);
    header.pack_start(&stop_btn);
    header.pack_start(&return_btn);
    header.pack_end(&apply_btn);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);

    let toast = adw::ToastOverlay::new();
    toolbar.set_content(Some(&toast));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("PrecisionKVM")
        .icon_name(APP_ID)
        .default_width(920)
        .default_height(700)
        .content(&toolbar)
        .build();

    // --- content: pages + bottom status strip --------------------------------
    let pages = gui_pages::build(cfg.clone());
    let switcher = adw::ViewSwitcher::builder()
        .stack(&pages.stack)
        .policy(adw::ViewSwitcherPolicy::Wide)
        .build();
    header.set_title_widget(Some(&switcher));

    let status_line = gtk::Label::new(Some("Stopped • local input active"));
    status_line.set_xalign(0.0);
    status_line.add_css_class("dim-label");
    let stats_line = gtk::Label::new(Some("No session measurements yet"));
    stats_line.set_xalign(0.0);
    stats_line.add_css_class("dim-label");
    stats_line.add_css_class("caption");
    let latency = gtk::DrawingArea::builder()
        .content_height(44)
        .hexpand(true)
        .build();
    let status_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    status_box.set_margin_start(12);
    status_box.set_margin_end(12);
    status_box.set_margin_bottom(8);
    status_box.append(&status_line);
    status_box.append(&stats_line);
    status_box.append(&latency);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&pages.stack);
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    content.append(&status_box);
    let switcher_bar = adw::ViewSwitcherBar::builder()
        .stack(&pages.stack)
        .reveal(true)
        .build();
    content.append(&switcher_bar);
    toast.set_child(Some(&content));

    let (tray_tx, tray_rx) = mpsc::channel::<TrayAction>();
    let tray = match Tray::start(tray_tx, icon::render_rgba()) {
        Ok(t) => Some(t),
        Err(e) => {
            tracing::warn!("tray unavailable ({e}) — closing the window quits");
            None
        }
    };

    let (ui_tx, ui_rx) = mpsc::channel::<SessionMsg>();

    let gui = Rc::new(Gui {
        window: window.clone(),
        toast,
        quitting: Cell::new(false),
        tray_available: tray.is_some(),
        tray,
        session_stop: Arc::new(Mutex::new(None)),
        session_running: Arc::new(AtomicBool::new(false)),
        pending_start: Cell::new(false),
        status_line,
        stats_line,
        latency,
        rtt: RefCell::new(VecDeque::with_capacity(240)),
        links: RefCell::new(Vec::new()),
        cfg,
        pages,
        start_btn,
        stop_btn,
        return_btn,
        apply_btn,
        ui_tx,
    });

    draw_latency(&gui);

    // --- window close → hide to tray (or quit when no tray host) --------------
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

    // --- header buttons -------------------------------------------------------
    {
        let start = gui.start_btn.clone();
        let gui2 = gui.clone();
        start.connect_clicked(move |_| {
            gui2.pending_start.set(false);
            apply_and_start(&gui2, false);
        });
        let stop = gui.stop_btn.clone();
        let gui2 = gui.clone();
        stop.connect_clicked(move |_| {
            gui2.pending_start.set(false);
            if let Some(stop) = gui2.session_stop.lock().unwrap().take() {
                stop.stop();
            }
            gui2.status_line.set_text("Stopping…");
        });
        let apply = gui.apply_btn.clone();
        let gui2 = gui.clone();
        apply.connect_clicked(move |_| {
            apply_and_start(&gui2, true);
        });
        let ret = gui.return_btn.clone();
        let gui2 = gui.clone();
        ret.connect_clicked(move |_| {
            let guard = gui2.session_stop.lock().unwrap();
            match guard.as_ref() {
                Some(SessionStop::Client { release, .. }) => {
                    release.store(true, Ordering::Relaxed);
                }
                _ => gui2
                    .toast
                    .add_toast(adw::Toast::new("Return control is for client sessions")),
            }
        });
    }

    // --- role row: switching roles restarts the session ------------------------
    {
        let role_row = gui.pages.fields.role.clone();
        let gui2 = gui.clone();
        role_row.connect_selected_notify(move |row| {
            let is_host = row.selected() == 0;
            gui2.pages.set_role(if is_host { "host" } else { "client" });
            let mut cfg = gui2.cfg.borrow_mut();
            let new = if is_host { "host" } else { "client" };
            if cfg.role.as_deref() != Some(new) {
                cfg.role = Some(new.into());
                drop(cfg);
                apply_and_start(&gui2, true);
            }
        });
    }

    // --- pairing (export on host, import on client) ----------------------------
    wire_pairing(&gui);

    start_poll(gui.clone(), ui_rx, tray_rx);

    // Auto-start when a role is already persisted (tray-first UX like the
    // daemon); a fresh install shows the panel stopped, role on Host.
    {
        let cfg = gui.cfg.borrow();
        if cfg.role.is_some() {
            drop(cfg);
            apply_and_start(&gui, false);
        }
    }

    window.present();
}

/// Persist the widgets' state, (re)start the session for the current role.
/// `restart` stops a live session first; the new one launches once the old
/// thread reports dead (port release) via `pending_start`.
fn apply_and_start(gui: &Rc<Gui>, restart: bool) {
    {
        let mut cfg = gui.cfg.borrow_mut();
        gui.pages.collect(&mut cfg);
        if let Err(e) = config::save(&cfg) {
            gui.toast
                .add_toast(adw::Toast::new(&format!("Could not save settings: {e}")));
        }
    }
    if gui.session_running.load(Ordering::Relaxed) {
        if restart {
            gui.pending_start.set(true);
            if let Some(stop) = gui.session_stop.lock().unwrap().take() {
                stop.stop();
            }
        }
        return;
    }
    start_session(gui.clone());
}

/// One `pkvm-session` thread: fresh tokio runtime + the role's session.
/// `session_running` is its whole lifetime; `session_stop` lets the UI end it.
fn start_session(gui: Rc<Gui>) {
    if gui.session_running.swap(true, Ordering::AcqRel) {
        return;
    }
    gui.start_btn.set_sensitive(false);
    gui.stop_btn.set_sensitive(true);

    let cfg = gui.cfg.borrow().clone();
    let role = cfg.role.clone().unwrap_or_else(|| "host".into());
    let stop_slot = gui.session_stop.clone();
    let running = gui.session_running.clone();
    let ui_tx = gui.ui_tx.clone();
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
                    #[cfg(target_os = "macos")]
                    "host" => {
                        let _ = sess_tx.send(SessionMsg::Status(
                            "Host capture isn't available on macOS yet — pick Client".into(),
                        ));
                    }
                    #[cfg(target_os = "linux")]
                    "host" => {
                        // No persisted token → generate + save so the pairing
                        // file (and a restart) reuse it.
                        let mut cfg = cfg;
                        let mut token_override = None;
                        if cfg.host.token.is_none() {
                            let t = config::generate_token();
                            cfg.host.token = Some(t.clone());
                            if config::save(&cfg).is_ok() {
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
                            let stop = Arc::new(AtomicBool::new(false));
                            let release = Arc::new(AtomicBool::new(false));
                            *stop_slot.lock().unwrap() = Some(SessionStop::Client {
                                stop: stop.clone(),
                                release: release.clone(),
                            });
                            let _ =
                                session::run_client_forever(cc, sess_tx, stop, release).await;
                        }
                        Err(e) => {
                            let _ = sess_tx
                                .send(SessionMsg::Status(format!("Cannot start client: {e}")));
                        }
                    },
                    other => tracing::warn!(%other, "unknown role"),
                }
            });
            running.store(false, Ordering::Release);
        })
        .expect("spawn session thread");
}

// --- pairing (export on host, import on client) ------------------------------

fn pairing_json(cfg: &Config) -> serde_json::Value {
    let local_ip = cfg
        .host
        .peer
        .parse::<std::net::IpAddr>()
        .ok()
        .map(|_| cfg.host.peer.clone())
        .unwrap_or_else(|| {
            std::net::UdpSocket::bind("0.0.0.0:0")
                .and_then(|s| {
                    s.connect("192.168.1.1:80")?;
                    s.local_addr()
                })
                .map(|a| a.ip().to_string())
                .unwrap_or_else(|_| "127.0.0.1".into())
        });
    let fingerprint = pkvm_net::Identity::load_or_generate(&config::config_dir())
        .map(|i| i.fingerprint())
        .unwrap_or_default();
    serde_json::json!({
        "host": local_ip,
        "port": cfg.host.port,
        "tls": true,
        "token": cfg.host.token.clone().unwrap_or_default(),
        "fingerprint": fingerprint,
        "clipboard_enabled": cfg.host.clipboard_enabled,
        "clipboard_max_mb": cfg.host.clipboard_max_mb,
    })
}

fn apply_pairing_json(cfg: &mut Config, text: &str) -> Result<()> {
    let v: serde_json::Value = serde_json::from_str(text)?;
    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    cfg.client.host = get("host");
    cfg.client.port = v
        .get("port")
        .and_then(|x| x.as_u64())
        .map(|p| p as u16)
        .unwrap_or(config::DEFAULT_PORT);
    cfg.client.token = get("token");
    cfg.client.fingerprint = get("fingerprint");
    Ok(())
}

fn wire_pairing(gui: &Rc<Gui>) {
    // Host → export pairing file
    {
        let btn = gui.pages.fields.export_btn.clone();
        let gui = gui.clone();
        btn.connect_clicked(move |_| {
            let json = {
                let mut cfg = gui.cfg.borrow_mut();
                gui.pages.collect(&mut cfg);
                pairing_json(&cfg)
            };
            let dialog = gtk::FileDialog::builder()
                .title("Export client pairing")
                .initial_name("PrecisionKVM-pairing.json")
                .build();
            let gui2 = gui.clone();
            dialog.save(Some(&gui.window), gtk::gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else { return };
                let text = serde_json::to_string_pretty(&json).unwrap_or_else(|_| "{}".into());
                match file.replace_contents(
                    text.as_bytes(),
                    None,
                    false,
                    gtk::gio::FileCreateFlags::NONE,
                    gtk::gio::Cancellable::NONE,
                ) {
                    Ok(_) => gui2.toast.add_toast(adw::Toast::new("Pairing exported")),
                    Err(e) => gui2
                        .toast
                        .add_toast(adw::Toast::new(&format!("Export failed: {e}"))),
                }
            });
        });
    }

    // Client → import from a file
    {
        let btn = gui.pages.fields.import_btn.clone();
        let gui = gui.clone();
        btn.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::builder()
                .title("Import pairing file")
                .build();
            let gui2 = gui.clone();
            dialog.open(Some(&gui.window), gtk::gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else { return };
                let Ok((bytes, _)) = file.load_contents(gtk::gio::Cancellable::NONE) else {
                    gui2.toast.add_toast(adw::Toast::new("Could not read file"));
                    return;
                };
                let text = String::from_utf8_lossy(&bytes).to_string();
                import_pairing(&gui2, &text);
            });
        });
    }

    // Client → import pasted JSON
    {
        let btn = gui.pages.fields.paste_btn.clone();
        let gui = gui.clone();
        btn.connect_clicked(move |_| {
            let buf = gui.pages.fields.pair_text.buffer();
            let text = buf
                .text(&buf.start_iter(), &buf.end_iter(), false)
                .to_string();
            import_pairing(&gui, &text);
        });
    }

    // Host → re-ask the compositor for edge-capture consent
    {
        let btn = gui.pages.fields.portal_btn.clone();
        let gui = gui.clone();
        btn.connect_clicked(move |_| {
            #[cfg(target_os = "linux")]
            {
                let guard = gui.session_stop.lock().unwrap();
                match guard.as_ref() {
                    Some(SessionStop::Host(s)) => {
                        s.rearm_portal();
                        gui.toast.add_toast(adw::Toast::new(
                            "Permission request sent — approve the system dialog",
                        ));
                    }
                    _ => gui.toast.add_toast(adw::Toast::new("Start sharing first")),
                }
            }
            #[cfg(not(target_os = "linux"))]
            gui.toast
                .add_toast(adw::Toast::new("Host capture is Linux-only for now"));
        });
    }
}

fn import_pairing(gui: &Rc<Gui>, text: &str) {
    {
        let mut cfg = gui.cfg.borrow_mut();
        if let Err(e) = apply_pairing_json(&mut cfg, text) {
            gui.toast
                .add_toast(adw::Toast::new(&format!("Bad pairing data: {e}")));
            return;
        }
        if let Err(e) = config::save(&cfg) {
            gui.toast
                .add_toast(adw::Toast::new(&format!("Could not save: {e}")));
            return;
        }
        // Reflect into the widgets.
        let f = &gui.pages.fields;
        f.client_host
            .set_text(cfg.client.host.as_deref().unwrap_or(""));
        f.client_port.set_value(cfg.client.port as f64);
        let host = cfg.client.host.clone().unwrap_or_default();
        drop(cfg);
        gui.toast.add_toast(adw::Toast::new(&format!(
            "Paired with {host} — Start to connect"
        )));
        gui.status_line
            .set_text(&format!("Paired with {host} — press Start sharing"));
    }
}

/// Poll both channels on the GTK loop.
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

        // Session lifecycle → buttons + pending restart.
        let running = gui.session_running.load(Ordering::Acquire);
        gui.start_btn.set_sensitive(!running);
        gui.stop_btn.set_sensitive(running);
        let is_client = matches!(
            gui.session_stop.lock().unwrap().as_ref(),
            Some(SessionStop::Client { .. })
        );
        gui.return_btn.set_sensitive(running && is_client);
        if !running && gui.pending_start.replace(false) {
            start_session(gui.clone());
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
        SessionMsg::Links(links) => {
            update_links(gui, links);
            return;
        }
    };
    gui.status_line.set_text(&text);
    gui.toast.add_toast(adw::Toast::new(&text));
    if let Some(t) = &gui.tray {
        t.set_tooltip(&format!("PrecisionKVM — {text}"));
    }
}

fn update_links(gui: &Rc<Gui>, links: &[LinkInfo]) {
    *gui.links.borrow_mut() = links.to_vec();
    gui.pages.topology.set_links(links.to_vec());

    // Client list rows
    let list = &gui.pages.client_list;
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    if links.is_empty() {
        let row = adw::ActionRow::builder()
            .title("No clients connected")
            .build();
        list.append(&row);
    }
    for l in links {
        let rtt = l
            .rtt_ms
            .map(|r| format!("{r:.1} ms"))
            .unwrap_or_else(|| "—".into());
        let sub = if l.active { "sharing input" } else { &rtt };
        let row = adw::ActionRow::builder()
            .title(if l.name.is_empty() { "client" } else { &l.name })
            .subtitle(format!("{} · {}", l.addr, sub))
            .build();
        list.append(&row);
        if let Some(r) = l.rtt_ms {
            gui.rtt.borrow_mut().push_back(r);
        }
    }
    if !links.is_empty() {
        gui.stats_line.set_text(&format!(
            "{} link{} · latest RTT {}",
            links.len(),
            if links.len() == 1 { "" } else { "s" },
            links
                .iter()
                .filter_map(|l| l.rtt_ms)
                .map(|r| format!("{r:.1} ms"))
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }
    while gui.rtt.borrow().len() >= 240 {
        gui.rtt.borrow_mut().pop_front();
    }
    draw_latency(gui);
}

fn draw_latency(gui: &Rc<Gui>) {
    let rtt_data: Vec<f64> = gui.rtt.borrow().iter().copied().collect();
    gui.latency.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        cr.set_source_rgba(0.5, 0.55, 0.65, 0.08);
        cr.rectangle(0.0, 0.0, w, h);
        cr.fill().ok();
        if rtt_data.len() < 2 {
            cr.set_source_rgba(0.6, 0.65, 0.75, 0.5);
            cr.set_font_size(11.0);
            cr.move_to(8.0, h / 2.0 + 4.0);
            cr.show_text("round-trip latency").ok();
            return;
        }
        let max = rtt_data.iter().cloned().fold(1.0f64, f64::max) * 1.2;
        let n = rtt_data.len() as f64;
        for (i, v) in rtt_data.iter().enumerate() {
            let x = i as f64 / (n - 1.0) * w;
            let y = h - (v / max) * (h - 4.0) - 2.0;
            if i == 0 {
                cr.move_to(x, y);
            } else {
                cr.line_to(x, y);
            }
        }
        cr.set_source_rgba(0.35, 0.6, 1.0, 0.9);
        cr.set_line_width(1.5);
        cr.stroke().ok();
        let last = rtt_data.last().copied().unwrap_or(0.0);
        cr.set_source_rgba(0.7, 0.8, 1.0, 0.9);
        cr.set_font_size(11.0);
        cr.move_to(8.0, 14.0);
        cr.show_text(&format!("{last:.1} ms")).ok();
    });
    gui.latency.queue_draw();
}
