#![recursion_limit = "256"]
mod capture;
#[cfg(target_os = "windows")]
mod capture_windows;
mod clipboard;
mod control;
mod diagnostics;
mod engine;
mod files;
mod input_test_target;
mod layout;
#[cfg(target_os = "macos")]
mod macos_mouse;
mod platform;
mod recording;
mod remote_control;
mod shortcuts;
mod tray;
mod video;
mod video_mux;
mod virtual_display;
#[cfg(target_os = "linux")]
mod wayland_inject;
mod wire;
#[cfg(target_os = "linux")]
mod x11_pointer;
#[cfg(target_os = "linux")]
mod x11_props;

use eframe::egui::{self, Color32, Frame, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use layout::Screen;
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

const INK: Color32 = Color32::from_rgb(224, 233, 246);
const MUTED: Color32 = Color32::from_rgb(152, 169, 194);
const ACCENT: Color32 = Color32::from_rgb(106, 222, 180);

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    port: u16,
    mouse_hz: u16,
    clipboard: clipboard::Settings,
    key: String,
    machine_id: String,
    screens: Vec<Screen>,
    shortcuts: shortcuts::Profile,
    shortcut_rules: Vec<shortcuts::Rule>,
    switching: layout::Switching,
    #[serde(flatten)]
    extra: std::collections::BTreeMap<String, serde_json::Value>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            port: engine::PORT,
            mouse_hz: 1000,
            clipboard: Default::default(),
            key: hex::encode(rand::random::<[u8; 32]>()),
            machine_id: hex::encode(rand::random::<[u8; 16]>()),
            screens: Vec::new(),
            shortcuts: shortcuts::Profile::default(),
            shortcut_rules: Vec::new(),
            switching: Default::default(),
            extra: Default::default(),
        }
    }
}

fn config_path() -> PathBuf {
    if let Some(path) = std::env::var_os("PRECY_CONFIG") {
        return path.into();
    }
    directories::ProjectDirs::from("app", "Precy", "Precy")
        .map(|dirs| dirs.config_dir().join("config.json"))
        .unwrap_or_else(|| "precy.json".into())
}

impl Config {
    fn read() -> Result<Self, String> {
        match std::fs::read(config_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|err| err.to_string()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err.to_string()),
        }
    }
    fn save(&self) -> std::io::Result<()> {
        let path = config_path();
        if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        let mut file = opts.open(&temp)?;
        let result = file
            .write_all(&serde_json::to_vec_pretty(self)?)
            .and_then(|_| std::fs::rename(&temp, path));
        if result.is_err() {
            let _ = std::fs::remove_file(temp);
        }
        result
    }
}

#[derive(Clone, Serialize)]
struct Discovered {
    hostname: String,
    addresses: Vec<String>,
    port: u16,
    width: f64,
    height: f64,
    /// Physical panel size in millimetres, when the client reports it.
    mm: Option<(f64, f64)>,
    scale: Option<f64>,
    platform: Option<String>,
}

#[derive(PartialEq)]
enum Role {
    Choose,
    Host,
    Client,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Connection,
    Displays,
    Settings,
}

struct App {
    role: Role,
    page: Page,
    config: Config,
    worker: Option<engine::Worker>,
    size: (u32, u32),
    zoom: f32,
    pan: Vec2,
    selected: Option<usize>,
    hostname: String,
    port: u16,
    discovered: BTreeMap<String, Discovered>,
    discovery: Option<(ServiceDaemon, mdns_sd::Receiver<ServiceEvent>)>,
    permission: String,
    notice: String,
    prompt: bool,
    restart_after: Option<std::time::Instant>,
    tray_actions: std::sync::Arc<tray::Actions>,
    _tray: Option<tray::Tray>,
    control: Option<control::Server>,
    files: Option<files::Service>,
    files_error: Option<String>,
    video: Option<video::Service>,
    virtual_display: virtual_display::Manager,
    remote_control: Option<remote_control::Controller>,
    clipboard: Option<clipboard::Service>,
    clipboard_error: Option<String>,
    clipboard_reader: Option<clipboard::Reader>,
}

impl App {
    fn new(
        config: Config,
        role: Role,
        autostart: bool,
        context: egui::Context,
        backend: bool,
    ) -> Self {
        let control = control::Server::start(context.clone());
        let file_service = files::Service::start(config.key.clone());
        let files_error = file_service.as_ref().err().cloned();
        let video = Some(video::Service::new(config.key.clone()));
        let discovery = ServiceDaemon::new().ok().and_then(|mdns| {
            let events = mdns.browse(wire::DISCOVERY).ok()?;
            Some((mdns, events))
        });
        let tray_actions = std::sync::Arc::new(tray::Actions::new(context));
        let tray = if backend {
            None
        } else {
            tray::Tray::start(tray_actions.clone())
                .map_err(|error| {
                    eprintln!("Precy: system tray unavailable: {error}");
                })
                .ok()
        };
        let mut app = Self {
            role,
            page: Page::Connection,
            config,
            worker: None,
            size: engine::display(),
            zoom: 1.0,
            pan: Vec2::ZERO,
            selected: None,
            hostname: String::new(),
            port: engine::PORT,
            discovered: BTreeMap::new(),
            discovery,
            permission: platform::permissions(false),
            notice: control.as_ref().err().cloned().unwrap_or_default(),
            prompt: true,
            restart_after: None,
            tray_actions,
            _tray: tray,
            control: control.ok(),
            files: file_service.ok(),
            files_error,
            video,
            virtual_display: virtual_display::Manager::new(),
            remote_control: None,
            clipboard: None,
            clipboard_error: None,
            clipboard_reader: None,
        };
        app.configure_clipboard();
        if autostart {
            app.start();
        }
        app
    }
    fn configure_clipboard(&mut self) {
        self.clipboard = None;
        self.clipboard_reader = None;
        self.clipboard_error = None;
        if self.config.clipboard.enabled {
            match clipboard::Service::start(self.config.clipboard.clone(), self.config.key.clone())
            {
                Ok(service) => self.clipboard = Some(service),
                Err(error) => self.clipboard_error = Some(error),
            }
        }
    }
    fn save(&mut self) {
        if let Err(error) = self.config.save() {
            self.notice = format!("Couldn't save settings. {error}");
        }
    }
    fn start(&mut self) {
        self.notice.clear();
        diagnostics::event(
            "session.start_requested",
            serde_json::json!({
                "role": if self.role == Role::Host { "host" } else { "client" },
                "configured_screens": self.config.screens.len(),
                "port": self.config.port,
            }),
        );
        self.save();
        let key = self.config.key.clone();
        self.worker = match self.role {
            Role::Choose => None,
            Role::Client => Some(engine::client(
                self.config.port,
                key,
                self.config.machine_id.clone(),
                self.config.shortcuts,
                self.config.shortcut_rules.clone(),
            )),
            Role::Host => {
                if self.config.screens.is_empty() {
                    self.notice =
                        "Add a client and place it against this computer’s screen.".into();
                    return;
                }
                let screens = self
                    .config
                    .screens
                    .iter()
                    .cloned()
                    .map(|screen| {
                        let address = self
                            .discovered
                            .values()
                            .find(|item| {
                                item.hostname
                                    .trim_end_matches('.')
                                    .eq_ignore_ascii_case(screen.name.trim_end_matches('.'))
                                    || item.hostname.split('.').next().is_some_and(|label| {
                                        label.eq_ignore_ascii_case(&screen.name)
                                    })
                            })
                            .map(|item| item.addresses.clone())
                            .unwrap_or_default();
                        (screen, address)
                    })
                    .collect();
                Some(engine::host(
                    screens,
                    key,
                    self.size,
                    self.config.mouse_hz,
                    self.config.switching.clone(),
                ))
            }
        };
    }
    fn add(&mut self, hostname: String, port: u16, w: f64, h: f64) {
        if hostname.is_empty() {
            return;
        }
        if let Some(index) = self
            .config
            .screens
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(&hostname) && s.port == port)
        {
            self.selected = Some(index);
            return;
        }
        let y = self
            .config
            .screens
            .iter()
            .filter(|s| s.x == self.size.0 as f64)
            .map(|s| s.y + s.h)
            .fold(0.0, f64::max);
        self.config.screens.push(Screen {
            name: hostname,
            port,
            x: self.size.0 as f64,
            y,
            w,
            h,
            options: Default::default(),
        });
        self.selected = Some(self.config.screens.len() - 1);
        self.save();
    }
    fn choices(&mut self, ui: &mut egui::Ui) {
        ui.add_space(55.0);
        ui.vertical_centered(|ui| {
            ui.heading(RichText::new("Set up Precy").size(38.0).color(INK));
            ui.label(
                RichText::new("Share input across computers on your local network.")
                    .size(16.0)
                    .color(MUTED),
            );
            ui.add_space(30.0);
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - 490.0) / 2.0).max(0.0));
                for (title, detail, role) in [
                    ("Host", "Share this keyboard and mouse", Role::Host),
                    ("Client", "Receive input from a host", Role::Client),
                ] {
                    Frame::new()
                        .fill(Color32::from_rgb(22, 32, 49))
                        .corner_radius(12)
                        .inner_margin(18)
                        .show(ui, |ui| {
                            ui.set_width(200.0);
                            if ui
                                .add_sized(
                                    [200.0, 43.0],
                                    egui::Button::new(
                                        RichText::new(title).size(21.0).color(ACCENT),
                                    ),
                                )
                                .clicked()
                            {
                                self.role = role;
                            }
                            ui.add_space(8.0);
                            ui.label(RichText::new(detail).color(MUTED));
                        });
                }
            });
        });
    }
    fn canvas(&mut self, ui: &mut egui::Ui) {
        let (rect, background) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), ui.available_height().max(290.0)),
            Sense::drag(),
        );
        if background.dragged_by(egui::PointerButton::Middle) {
            self.pan += ui.input(|input| input.pointer.delta());
        }
        let dragging =
            ui.ctx().dragged_id().is_some() || ui.input(|input| input.pointer.any_down());
        if rect.contains(
            ui.input(|input| input.pointer.hover_pos())
                .unwrap_or(Pos2::ZERO),
        ) && !dragging
        {
            let scroll = ui.input(|input| input.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.zoom = (self.zoom * (scroll * 0.003).exp()).clamp(0.22, 4.0);
            }
        }
        let scale = (rect.width() * 0.30 / self.size.0 as f32) * self.zoom;
        let origin = rect.center() + self.pan
            - Vec2::new(
                self.size.0 as f32 * scale * 0.5,
                self.size.1 as f32 * scale * 0.5,
            );
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 13.0, Color32::from_rgb(11, 18, 30));
        let spacing = 22.0;
        for row in 1..(rect.height() / spacing) as usize {
            for col in 1..(rect.width() / spacing) as usize {
                painter.circle_filled(
                    rect.min + Vec2::new(col as f32 * spacing, row as f32 * spacing),
                    1.0,
                    Color32::from_rgb(35, 49, 70),
                );
            }
        }
        let monitor = |x: f64, y: f64, w: f64, h: f64| {
            Rect::from_min_size(
                origin + Vec2::new(x as f32, y as f32) * scale,
                Vec2::new(w as f32, h as f32) * scale,
            )
        };
        let draw = |area: Rect, label: &str, sub: &str, selected: bool| {
            let edge = if selected {
                ACCENT
            } else {
                Color32::from_rgb(86, 112, 151)
            };
            painter.rect(
                area.shrink(2.0),
                6.0,
                Color32::from_rgb(29, 43, 64),
                Stroke::new(1.5_f32, edge),
                StrokeKind::Inside,
            );
            if area.width() > 72.0 && area.height() > 36.0 {
                painter.text(
                    area.center() - Vec2::new(0.0, 8.0),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(14.0),
                    INK,
                );
                painter.text(
                    area.center() + Vec2::new(0.0, 10.0),
                    egui::Align2::CENTER_CENTER,
                    sub,
                    egui::FontId::monospace(10.0),
                    MUTED,
                );
            }
        };
        draw(
            monitor(0.0, 0.0, self.size.0 as f64, self.size.1 as f64),
            "This computer",
            "HOST",
            true,
        );
        let mut save = false;
        for (index, screen) in self.config.screens.iter_mut().enumerate() {
            let area = monitor(screen.x, screen.y, screen.w, screen.h);
            let hit = ui.interact(
                area.intersect(rect),
                ui.id().with(("screen", index)),
                Sense::click_and_drag(),
            );
            if hit.clicked() || hit.drag_started() {
                self.selected = Some(index);
            }
            if hit.dragged_by(egui::PointerButton::Primary) {
                let delta = ui.input(|input| input.pointer.delta()) / scale;
                screen.x += delta.x as f64;
                screen.y += delta.y as f64;
            }
            if hit.drag_stopped_by(egui::PointerButton::Primary) {
                screen.dock(self.size.0 as f64, self.size.1 as f64);
                save = true;
            }
            draw(
                monitor(screen.x, screen.y, screen.w, screen.h),
                &screen.name,
                &screen.port.to_string(),
                self.selected == Some(index),
            );
        }
        if save {
            self.save();
            diagnostics::event(
                "layout.changed",
                serde_json::json!({"screen_count": self.config.screens.len()}),
            );
            if let Some(worker) = &self.worker {
                worker.update_layout(&self.config.screens);
            }
        }
    }
    fn host_ui(&mut self, ui: &mut egui::Ui, editable: bool) {
        ui.heading("Computers");
        if let Some(worker) = &self.worker {
            for peer in worker.connections.lock().unwrap().iter() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if peer.online { "Connected" } else { "Offline" }).color(
                            if peer.online {
                                ACCENT
                            } else {
                                Color32::LIGHT_RED
                            },
                        ),
                    );
                    ui.strong(peer.name.trim_end_matches('.'));
                    if let Some(address) = peer.address {
                        ui.label(RichText::new(address.to_string()).color(MUTED));
                    } else {
                        ui.label("Hostname could not be resolved");
                    }
                });
            }
        } else if self.config.screens.is_empty() {
            ui.label("Start Precy in Client mode on the other computer, then add it below.");
        } else {
            ui.label("Start the host to connect to your saved computers.");
        }
        ui.add_space(8.0);
        ui.heading("Monitor layout");
        ui.label(
            RichText::new("Drag a client to an edge. Scroll to zoom. Middle-drag to pan.")
                .color(MUTED),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled_ui(editable, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.hostname)
                            .hint_text("Hostname or IPv4 address")
                            .desired_width(210.0),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.port)
                            .range(1..=65535)
                            .prefix("UDP "),
                    );
                    ui.button("Add client").clicked()
                })
                .inner
            {
                self.add(
                    self.hostname.trim().to_owned(),
                    self.port,
                    self.size.0 as f64,
                    self.size.1 as f64,
                );
                self.hostname.clear();
            }
            if ui
                .add_enabled(
                    editable && self.selected.is_some(),
                    egui::Button::new("Remove selected"),
                )
                .clicked()
            {
                self.config.screens.remove(self.selected.take().unwrap());
                self.save();
                diagnostics::event(
                    "layout.removed",
                    serde_json::json!({"screen_count": self.config.screens.len()}),
                );
            }
            if ui.button("Reset view").clicked() {
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Discovered").color(MUTED));
            if self.discovered.is_empty() {
                ui.label("Searching the local network…");
            }
            let mut add = None;
            for item in self.discovered.values() {
                if ui
                    .add_enabled(
                        editable,
                        egui::Button::new(format!("＋ {}", item.hostname.trim_end_matches('.'))),
                    )
                    .clicked()
                {
                    add = Some(item.clone());
                }
            }
            if let Some(item) = add {
                self.add(item.hostname, item.port, item.width, item.height);
            }
        });
        if let Some(index) = self.selected {
            let screen = &mut self.config.screens[index];
            let edited = ui
                .add_enabled_ui(editable, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Selected monitor");
                        let p = ui.add(
                            egui::DragValue::new(&mut screen.port)
                                .range(1..=65535)
                                .prefix("UDP "),
                        );
                        let w = ui.add(
                            egui::DragValue::new(&mut screen.w)
                                .range(100.0..=16384.0)
                                .prefix("Width "),
                        );
                        let h = ui.add(
                            egui::DragValue::new(&mut screen.h)
                                .range(100.0..=16384.0)
                                .prefix("Height "),
                        );
                        p.changed() || w.changed() || h.changed()
                    })
                    .inner
                })
                .inner;
            if edited {
                self.save();
            }
        }
        ui.add_space(10.0);
        self.canvas(ui);
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.worker = None;
        self.clipboard = None;
        self.clipboard_reader = None;
        self.files = None;
        self.video = None;
        self.remote_control = None;
        if self.virtual_display.remove().is_err() {
            diagnostics::event(
                "virtual_display.cleanup_failed",
                serde_json::json!({"retry_on_start":true}),
            );
        }
        if let Some((discovery, _)) = self.discovery.take() {
            let _ = discovery.shutdown();
        }
        self._tray = None;
        diagnostics::event("app.exit", serde_json::json!({}));
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
        use std::sync::atomic::Ordering;
        if self.tray_actions.quit.swap(false, Ordering::Acquire) {
            self.worker = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.tray_actions.show.swap(false, Ordering::Acquire) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        self.dashboard(ctx);
    }
}

impl App {
    fn poll(&mut self) {
        if self
            .worker
            .as_ref()
            .is_some_and(engine::Worker::is_finished)
        {
            self.notice = self.worker.as_ref().unwrap().status.lock().unwrap().clone();
            self.worker = None;
        }
        while let Some(request) = self
            .control
            .as_ref()
            .and_then(|server| server.requests.try_recv().ok())
        {
            let response = self.control_command(&request.command, request.arguments);
            let _ = request.response.send(response);
        }
        if self.prompt {
            self.prompt = false;
            self.permission = platform::permissions(true);
            diagnostics::event(
                "permissions.startup",
                serde_json::json!({"status": self.permission}),
            );
        }
        if self
            .restart_after
            .is_some_and(|time| time <= std::time::Instant::now())
        {
            self.restart_after = None;
            self.start();
        }
        if let Some((_, events)) = &self.discovery {
            while let Ok(event) = events.try_recv() {
                match event {
                    ServiceEvent::ServiceResolved(info) => {
                        if info.get_property_val_str("id") == Some(self.config.machine_id.as_str())
                        {
                            continue;
                        }
                        let mut addresses: Vec<_> = info
                            .get_addresses_v4()
                            .into_iter()
                            .map(|address| address.to_string())
                            .collect();
                        addresses.sort();
                        if !addresses.is_empty() {
                            let measure = |name, default| {
                                info.get_property_val_str(name)
                                    .and_then(|v| v.parse::<u32>().ok())
                                    .filter(|value| (100..=16384).contains(value))
                                    .unwrap_or(default) as f64
                            };
                            self.discovered.insert(
                                info.get_fullname().to_owned(),
                                Discovered {
                                    hostname: info.get_hostname().to_owned(),
                                    addresses,
                                    port: info.get_port(),
                                    width: measure("w", 1920),
                                    height: measure("h", 1080),
                                    mm: info
                                        .get_property_val_str("mmw")
                                        .zip(info.get_property_val_str("mmh"))
                                        .and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?)))
                                        .filter(|(w, h)| (50.0..=3000.0).contains(w) && (30.0..=3000.0).contains(h)),
                                    scale: info
                                        .get_property_val_str("scale")
                                        .and_then(|value| value.parse::<f64>().ok())
                                        .filter(|value| (0.5..=4.0).contains(value)),
                                    platform: info.get_property_val_str("os").map(str::to_owned),
                                },
                            );
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, name) => {
                        self.discovered.remove(&name);
                    }
                    _ => {}
                }
            }
        }
    }

    fn control_command(
        &mut self,
        command: &str,
        arguments: serde_json::Value,
    ) -> serde_json::Value {
        use serde_json::json;
        if [
            "start",
            "stop",
            "quit",
            "request_permissions",
            "set_layout",
            "settings",
            "send_file",
            "cancel_file",
        ]
        .contains(&command)
        {
            diagnostics::event("control.command", json!({"command":command}));
        }
        match command {
            "status" => {
                self.permission = platform::permissions(false);
                json!({
                "running": self.worker.is_some(),
                "version":env!("CARGO_PKG_VERSION"),
                "platform":std::env::consts::OS,
                "can_inject":platform::injection_available(),
                "signing_adhoc":platform::ad_hoc_signing(),
                "wayland":cfg!(target_os="linux")&&std::env::var("XDG_SESSION_TYPE").as_deref()==Ok("wayland"),
                "notice": self.notice,
                "role": match self.role { Role::Host => "host", Role::Client => "client", Role::Choose => "choose" },
                "status": self.worker.as_ref().map(|worker| worker.status.lock().unwrap().clone()),
                "permissions": self.permission,
                "local_display": {"w":self.size.0,"h":self.size.1,"mm":platform::physical_size(),"scale":platform::display_scale()},
                "author": "Ahmed Shahriar",
                "switching": self.config.switching,
                "focus": self.worker.as_ref().map(|worker| worker.focus.lock().unwrap().clone()),
                "screens": self.config.screens,
                "discovered": self.discovered.values().collect::<Vec<_>>(),
                "video":self.video.as_ref().map(video::Service::status),
                "virtual_display":self.virtual_display.status(),
                "remote_control":self.remote_control.as_ref().map(remote_control::Controller::status),
                "clipboard": self.config.clipboard,
                "clipboard_status": self.clipboard.as_ref().map(|service| serde_json::to_value(&*service.status.lock().unwrap()).unwrap_or_default()),
                "clipboard_error": self.clipboard_error,
                "mouse_hz": self.config.mouse_hz,
                "shortcuts": self.config.shortcuts,
                "shortcut_rules":self.config.shortcut_rules,
                "file_service_error":self.files_error,
                "connections":self.worker.as_ref().map(|worker| worker.connections.lock().unwrap().clone()).unwrap_or_default(),
                })
            }
            "stop" => {
                self.remote_control = None;
                self.restart_after = None;
                self.worker = None;
                json!({"stopped":true})
            }
            "set_role" => {
                if self.worker.is_some() {
                    return json!({"error":"Stop the session before changing roles"});
                }
                self.role = match arguments["role"].as_str() {
                    Some("host") => Role::Host,
                    Some("client") => Role::Client,
                    Some("choose") => Role::Choose,
                    _ => return json!({"error":"Unknown role"}),
                };
                self.page = Page::Connection;
                json!({"changed":true})
            }
            "quit" => {
                self.worker = None;
                self.clipboard = None;
                self.clipboard_reader = None;
                self.files = None;
                self.video = None;
                self.restart_after = None;
                self.tray_actions
                    .quit
                    .store(true, std::sync::atomic::Ordering::Release);
                json!({"quitting":true})
            }
            "start" => {
                self.remote_control = None;
                let role = match arguments["role"].as_str() {
                    Some("host") => Role::Host,
                    Some("client") => Role::Client,
                    _ => return json!({"error":"role must be host or client"}),
                };
                if self.worker.is_some() {
                    return json!({"error":"Stop the current session first"});
                }
                if role == Role::Host && self.config.screens.is_empty() {
                    return json!({"error":"Add a client screen before starting the host"});
                }
                self.role = role;
                self.start();
                json!({"start_requested":true})
            }
            "permissions" => {
                self.permission = platform::permissions(false);
                json!({"status":self.permission,"process":"gui"})
            }
            "request_permissions" => {
                #[cfg(target_os = "linux")]
                if platform::wayland() && self.worker.is_none() {
                    return json!({"error":"Wayland grants belong to a running session. Start the selected Host or Client role to request access."});
                }
                self.permission = platform::permissions(true);
                platform::show_permission_settings();
                #[cfg(target_os = "linux")]
                if platform::wayland() && self.worker.is_some() {
                    self.worker = None;
                    self.restart_after =
                        Some(std::time::Instant::now() + Duration::from_millis(450));
                }
                diagnostics::event("permissions.requested", json!({"status":self.permission}));
                json!({"status":self.permission,"process":"gui"})
            }
            "layout" => json!({"screens":self.config.screens}),
            "focus" => json!({
                "running": self.worker.is_some(),
                "role": match self.role { Role::Host => "host", Role::Client => "client", Role::Choose => "choose" },
                "focus": self.worker.as_ref().map(|worker| worker.focus.lock().unwrap().clone()),
            }),
            "go_home" | "input_action" => {
                let action = if command == "go_home" {
                    layout::Action::Home
                } else {
                    match serde_json::from_value::<layout::Action>(arguments["action"].clone()) {
                        Ok(action) => action,
                        Err(_) => return json!({"error":"Invalid input action"}),
                    }
                };
                match &self.worker {
                    Some(worker) if self.role == Role::Host => {
                        worker.actions.lock().unwrap().push(action);
                        json!({"queued":true})
                    }
                    _ => json!({"error":"Start this computer as the host first"}),
                }
            }
            "logs" => {
                let after = arguments["after"].as_u64().unwrap_or(0);
                let limit = arguments["limit"].as_u64().unwrap_or(500).min(2000) as usize;
                json!({"logs": diagnostics::logs(after, limit)})
            }
            "clear_logs" => {
                diagnostics::clear_logs();
                json!({"cleared": true})
            }
            "set_switching" => {
                let Ok(switching) = serde_json::from_value::<layout::Switching>(arguments.clone())
                else {
                    return json!({"error":"Invalid switching options"});
                };
                if !switching.valid() {
                    return json!({"error":"Switching options are out of range"});
                }
                let mut changed = self.config.clone();
                changed.switching = switching;
                if let Err(error) = changed.save() {
                    return json!({"error":error.to_string()});
                }
                self.config = changed;
                let live = self.role == Role::Host
                    && self
                        .worker
                        .as_ref()
                        .is_some_and(|worker| worker.update_switching(&self.config.switching));
                let restart = !live && self.worker.is_some() && self.role == Role::Host;
                if restart {
                    self.worker = None;
                    self.start();
                }
                diagnostics::event("switching.updated", json!({"restarted": restart, "live": live}));
                json!({"saved":true,"restarted":restart})
            }
            "pairing_key" => json!({"key":self.config.key}),
            "viewer_control_start" => {
                if self.worker.is_some() {
                    return json!({"error":"Stop the local input session before controlling a stream"});
                }
                let Some(host) = arguments["host"]
                    .as_str()
                    .filter(|host| !host.is_empty() && host.len() <= 253)
                else {
                    return json!({"error":"Provide the remote computer address"});
                };
                self.remote_control = None;
                let region = if arguments["region"].is_null() {
                    None
                } else {
                    match serde_json::from_value::<remote_control::Region>(
                        arguments["region"].clone(),
                    ) {
                        Ok(region) => Some(region),
                        Err(_) => return json!({"error":"Invalid captured display region"}),
                    }
                };
                match remote_control::Controller::start(
                    host,
                    self.config.port,
                    &self.config.key,
                    region,
                ) {
                    Ok(controller) => {
                        self.remote_control = Some(controller);
                        json!({"started":true})
                    }
                    Err(error) => json!({"error":error}),
                }
            }
            "viewer_control_stop" => {
                self.remote_control = None;
                json!({"stopped":true})
            }
            "viewer_input" => {
                let event = if arguments["event"].is_null() {
                    None
                } else {
                    match serde_json::from_value::<rdev::EventType>(arguments["event"].clone()) {
                        Ok(event) => Some(event),
                        Err(_) => return json!({"error":"Invalid viewer input transition"}),
                    }
                };
                let position = if arguments["position"].is_null() {
                    None
                } else {
                    match serde_json::from_value::<(f64, f64)>(arguments["position"].clone()) {
                        Ok(position) => Some(position),
                        Err(_) => return json!({"error":"Invalid viewer pointer position"}),
                    }
                };
                match self
                    .remote_control
                    .as_ref()
                    .ok_or("Viewer control is stopped".into())
                    .and_then(|controller| controller.input(event, position))
                {
                    Ok(()) => json!({"accepted":true}),
                    Err(error) => json!({"error":error}),
                }
            }
            "virtual_display_create" => {
                let values = ["width", "height", "fps"].map(|name| {
                    arguments[name]
                        .as_u64()
                        .and_then(|value| u32::try_from(value).ok())
                });
                let [Some(width), Some(height), Some(fps)] = values else {
                    return json!({"error":"Provide width, height and fps"});
                };
                match self.virtual_display.create(width, height, fps) {
                    Ok(()) => json!({"created":true,"status":self.virtual_display.status()}),
                    Err(error) => json!({"error":error}),
                }
            }
            "virtual_display_remove" => match self.virtual_display.remove() {
                Ok(()) => json!({"removed":true}),
                Err(error) => json!({"error":error}),
            },
            "screen_permissions" | "request_screen_permission" => {
                #[cfg(target_os = "macos")]
                {
                    let granted = capture::permission(command == "request_screen_permission");
                    if !granted && command == "request_screen_permission" {
                        let _=std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture").spawn();
                    }
                    json!({"supported":true,"granted":granted})
                }
                #[cfg(target_os = "linux")]
                {
                    json!({"supported":true,"granted":null,"message":"The desktop portal requests capture access when a viewer connects. The grant lasts for that sharing session."})
                }
                #[cfg(target_os = "windows")]
                {
                    json!({"supported":true,"granted":null,"message":"Windows Graphics Capture availability is checked when sharing begins. Windows privacy or administrator policies may deny capture."})
                }
                #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
                {
                    json!({"supported":false,"message":"Native capture backend unavailable"})
                }
            }
            "video_share" => {
                let fps = arguments["fps"].as_u64().unwrap_or(60);
                let bitrate = arguments["bitrate"].as_u64().unwrap_or(60_000_000);
                let display = arguments["display"].as_u64().unwrap_or(0);
                if fps > 144 || bitrate > 500_000_000 || display > u32::MAX as u64 {
                    return json!({"error":"Invalid display stream configuration"});
                }
                match self
                    .video
                    .as_mut()
                    .ok_or("Video service unavailable".into())
                    .and_then(|video| video.share(fps as u32, bitrate as u32, display as u32))
                {
                    Ok(()) => json!({"sharing_enabled":true}),
                    Err(error) => json!({"error":error}),
                }
            }
            "video_stop_share" => {
                if let Some(video) = &mut self.video {
                    video.stop_share();
                }
                json!({"stopped":true})
            }
            "video_view" => {
                match self
                    .video
                    .as_mut()
                    .ok_or("Video service unavailable".into())
                    .and_then(|video| {
                        let options = serde_json::from_value(arguments.clone())
                            .map_err(|error| error.to_string())?;
                        video.view_with_options(
                            arguments["host"].as_str().unwrap_or("").into(),
                            options,
                        )
                    }) {
                    Ok(()) => json!({"connecting":true}),
                    Err(error) => json!({"error":error}),
                }
            }
            "video_record" => {
                if !self.video.as_ref().is_some_and(|video| video.view_active()) {
                    return json!({"error":"Start viewing a display before recording"});
                }
                match crate::recording::start(arguments["path"].as_str().unwrap_or("")) {
                    Ok(()) => json!({"recording":true}),
                    Err(error) => json!({"error":error}),
                }
            }
            "video_stop_record" => crate::recording::stop(),
            "video_stop_view" => {
                self.remote_control = None;
                if let Some(video) = &mut self.video {
                    video.stop_view();
                }
                json!({"stopped":true})
            }
            "files" => {
                let received = files::received_files();
                let error = self
                    .files_error
                    .clone()
                    .or_else(|| received.as_ref().err().cloned());
                json!({"transfers":self.files.as_ref().map(|files| files.transfers.lock().unwrap().clone()).unwrap_or_default(),"received":received.unwrap_or_default(),"error":error})
            }
            "open_received_folder" => match files::open_received_folder() {
                Ok(()) => json!({"opened":true}),
                Err(error) => json!({"error":error}),
            },
            "send_file" => {
                let Some(path) = arguments["path"].as_str() else {
                    return json!({"error":"path is required"});
                };
                let Some(host) = arguments["host"].as_str() else {
                    return json!({"error":"host is required"});
                };
                match self
                    .files
                    .as_mut()
                    .ok_or("File service is unavailable".to_string())
                    .and_then(|files| files.send(path.into(), host.into()))
                {
                    Ok(id) => json!({"id":id}),
                    Err(error) => json!({"error":error}),
                }
            }
            "cancel_file" => {
                match self
                    .files
                    .as_ref()
                    .ok_or("File service is unavailable".to_string())
                    .and_then(|files| files.cancel(arguments["id"].as_str().unwrap_or("")))
                {
                    Ok(()) => json!({"cancelled":true}),
                    Err(error) => json!({"error":error}),
                }
            }
            "clipboard_files" => {
                let result = if let Some(service) = &self.clipboard {
                    service.copied_files()
                } else {
                    if self.clipboard_reader.is_none() {
                        match clipboard::Reader::new() {
                            Ok(reader) => self.clipboard_reader = Some(reader),
                            Err(error) => return json!({"error":error}),
                        }
                    }
                    self.clipboard_reader.as_mut().unwrap().files()
                };
                if result.is_ok() {
                    self.clipboard_reader = None;
                }
                match result {
                    Ok(paths) => json!({"paths":paths}),
                    Err(error) => json!({"error":error}),
                }
            }
            "clipboard_send" => {
                match self
                    .clipboard
                    .as_ref()
                    .ok_or("Enable clipboard sharing first".to_string())
                    .and_then(|service| service.share_now())
                {
                    Ok(()) => json!({"queued":true}),
                    Err(error) => json!({"error":error}),
                }
            }
            "clipboard_settings" => {
                let Ok(settings) = serde_json::from_value::<clipboard::Settings>(arguments) else {
                    return json!({"error":"Invalid clipboard settings"});
                };
                if let Err(error) = settings.validate() {
                    return json!({"error":error});
                }
                let mut changed = self.config.clone();
                changed.clipboard = settings;
                if let Err(error) = changed.save() {
                    return json!({"error":error.to_string()});
                }
                self.config = changed;
                self.configure_clipboard();
                json!({"saved":true})
            }
            "settings" => {
                if self.worker.is_some() {
                    return json!({"error":"Stop the session before changing settings"});
                }
                let mut changed = self.config.clone();
                if let Some(hz) = arguments.get("mouse_hz") {
                    let Some(hz) = hz.as_u64().filter(|hz| [125, 250, 500, 1000].contains(hz))
                    else {
                        return json!({"error":"Mouse transfer rate must be 125, 250, 500 or 1000 Hz"});
                    };
                    changed.mouse_hz = hz as u16;
                }
                if let Some(profile) = arguments.get("shortcuts") {
                    let Ok(profile) = serde_json::from_value(profile.clone()) else {
                        return json!({"error":"Invalid shortcut profile"});
                    };
                    changed.shortcuts = profile;
                }
                if let Some(rules) = arguments.get("shortcut_rules") {
                    let Ok(rules) = serde_json::from_value::<Vec<shortcuts::Rule>>(rules.clone())
                    else {
                        return json!({"error":"Invalid key overrides"});
                    };
                    let mut sources = Vec::new();
                    if rules.len() > 64
                        || rules.iter().any(|rule| {
                            if sources.contains(&rule.from) {
                                true
                            } else {
                                sources.push(rule.from);
                                false
                            }
                        })
                    {
                        return json!({"error":"Use at most 64 overrides, with one rule per source key"});
                    }
                    changed.shortcut_rules = rules;
                }
                if let Some(key) = arguments.get("key") {
                    let Some(key) = key.as_str() else {
                        return json!({"error":"Invalid pairing key"});
                    };
                    if key.len() != 64 || hex::decode(key).is_err() {
                        return json!({"error":"Pairing key must contain 64 hexadecimal characters"});
                    }
                    changed.key = key.into();
                }
                if let Err(error) = changed.save() {
                    return json!({"error":error.to_string()});
                }
                let key_changed = changed.key != self.config.key;
                self.config = changed;
                if key_changed {
                    self.configure_clipboard();
                    self.remote_control = None;
                    self.video = None;
                    self.video = Some(video::Service::new(self.config.key.clone()));
                    self.files = None;
                    let service = files::Service::start(self.config.key.clone());
                    self.files_error = service.as_ref().err().cloned();
                    self.files = service.ok();
                }
                json!({"saved":true})
            }
            "set_layout" => {
                let Ok(screens) =
                    serde_json::from_value::<Vec<Screen>>(arguments["screens"].clone())
                else {
                    return json!({"error":"screens must be an array of screen objects"});
                };
                if screens.len() > 16
                    || screens.iter().any(|screen| {
                        screen.name.is_empty()
                            || screen.name.len() > 253
                            || screen.port == 0
                            || [screen.x, screen.y, screen.w, screen.h]
                                .iter()
                                .any(|value| !value.is_finite())
                            || !(100.0..=16384.0).contains(&screen.w)
                            || !(100.0..=16384.0).contains(&screen.h)
                            || screen.x.abs() > 65536.0
                            || screen.y.abs() > 65536.0
                            || !screen.options.valid()
                    })
                {
                    return json!({"error":"Invalid screen dimensions, address or port"});
                }
                let mut changed = Config::read().unwrap_or_else(|_| self.config.clone());
                let same_peers = {
                    let key = |list: &[Screen]| {
                        let mut keys: Vec<_> = list.iter().map(|s| (s.name.to_lowercase(), s.port)).collect();
                        keys.sort();
                        keys
                    };
                    key(&changed.screens) == key(&screens)
                };
                changed.screens = screens;
                if let Err(error) = changed.save() {
                    return json!({"error":error.to_string()});
                }
                // Same computers: apply instantly to the running host.
                if same_peers && self.role == Role::Host {
                    if let Some(worker) = self.worker.as_ref().filter(|worker| worker.update_layout(&changed.screens)) {
                        let _ = worker;
                        self.config = changed;
                        return json!({"screens":self.config.screens,"restarted":false,"live":true});
                    }
                }
                let restart = self.worker.is_some() && self.role == Role::Host;
                if restart {
                    self.worker = None;
                }
                self.config = changed;
                self.selected = None;
                if restart && !self.config.screens.is_empty() {
                    self.start();
                }
                diagnostics::event(
                    "layout.control_updated",
                    json!({"screen_count": self.config.screens.len()}),
                );
                json!({"screens":self.config.screens,"restarted":restart})
            }
            _ => json!({"error":"Unknown application command"}),
        }
    }

    fn dashboard(&mut self, ctx: &egui::Context) {
        let reading = self
            .worker
            .as_ref()
            .map(|worker| worker.status.lock().unwrap().clone());
        let online = self.worker.as_ref().map_or(0, |worker| {
            worker
                .connections
                .lock()
                .unwrap()
                .iter()
                .filter(|peer| peer.online)
                .count()
        });
        let role = match self.role {
            Role::Host => "Host",
            Role::Client => "Client",
            Role::Choose => "Setup",
        };
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(168.0)
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(17, 22, 24))
                    .inner_margin(16),
            )
            .show(ctx, |ui| {
                ui.heading(RichText::new("Precy").size(30.0).color(ACCENT));
                ui.label(RichText::new(role).color(MUTED));
                ui.add_space(26.0);
                if self.role != Role::Choose {
                    for (page, title) in [
                        (Page::Connection, "Connection"),
                        (Page::Displays, "Displays"),
                        (Page::Settings, "Settings"),
                    ] {
                        if page == Page::Displays && self.role != Role::Host {
                            continue;
                        }
                        if ui
                            .add_sized(
                                [ui.available_width(), 36.0],
                                egui::Button::new(title).selected(self.page == page),
                            )
                            .clicked()
                        {
                            self.page = page;
                        }
                    }
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                        if ui.button("Change role").clicked() {
                            self.worker = None;
                            self.restart_after = None;
                            self.role = Role::Choose;
                            self.page = Page::Connection;
                        }
                    });
                }
            });
        egui::CentralPanel::default()
            .frame(Frame::new().fill(Color32::from_rgb(23, 30, 31)).inner_margin(26))
            .show(ctx, |ui| {
                if self.role == Role::Choose {
                    self.choices(ui);
                    return;
                }
                if !self.notice.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, &self.notice);
                }
                let editable = self.worker.is_none();
                match self.page {
                    Page::Connection => {
                        ui.heading(RichText::new("Connection").size(34.0));
                        ui.label(RichText::new(engine::hostname()).color(MUTED));
                        ui.add_space(20.0);
                        Frame::new().fill(Color32::from_rgb(34, 45, 44)).corner_radius(12).inner_margin(20).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(RichText::new(match (&self.role, editable, online) {
                                (_, true, _) => "Session stopped".into(),
                                (Role::Host, false, count) => format!("{count} of {} clients connected", self.config.screens.len()),
                                _ => "Client session".into(),
                            }).size(22.0).color(ACCENT));
                            if let Some(status) = reading {
                                ui.label(status);
                            }
                            ui.add_space(12.0);
                            let text = if editable {
                                if self.role == Role::Host { "Start host" } else { "Start client" }
                            } else { "Stop session" };
                            if ui.add_sized([138.0, 34.0], egui::Button::new(text)).clicked() {
                                if editable {
                                    self.notice.clear();
                                    self.start();
                                } else {
                                    self.worker = None;
                                    self.restart_after = None;
                                }
                            }
                        });
                        ui.add_space(20.0);
                        if self.role == Role::Host {
                            ui.heading("Saved computers");
                            if self.config.screens.is_empty() {
                                ui.label("Start a client on the other computer and add it in Displays.");
                            }
                            for screen in &self.config.screens {
                                ui.horizontal(|ui| {
                                    ui.strong(screen.name.trim_end_matches('.'));
                                    ui.label(RichText::new(format!("UDP {}", screen.port)).color(MUTED));
                                });
                            }
                            if ui.button("Manage displays").clicked() { self.page = Page::Displays; }
                        } else {
                            ui.label("Start the client, then add this computer from the host’s Displays page.");
                        }
                    }
                    Page::Displays => {
                        ui.heading(RichText::new("Displays").size(34.0));
                        ui.add_space(10.0);
                        self.host_ui(ui, editable);
                    }
                    Page::Settings => {
                        ui.heading(RichText::new("Settings").size(34.0));
                        egui::ScrollArea::vertical().show(ui, |ui| self.settings_ui(ui, editable));
                    }
                }
            });
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui, editable: bool) {
        ui.add_space(14.0);
        ui.heading("Pairing");
        ui.label("Use the same 64-character pairing key on both computers.");
        if ui
            .add_enabled(
                editable,
                egui::TextEdit::singleline(&mut self.config.key)
                    .password(true)
                    .desired_width(420.0),
            )
            .changed()
        {
            self.save();
        }
        ui.horizontal(|ui| {
            if ui.button("Copy key").clicked() {
                ui.ctx().copy_text(self.config.key.clone());
            }
            if ui
                .add_enabled(editable, egui::Button::new("Generate new key"))
                .clicked()
            {
                self.config.key = hex::encode(rand::random::<[u8; 32]>());
                self.save();
            }
        });
        ui.add_space(18.0);
        ui.heading("Clipboard sharing");
        let previous_clipboard = self.config.clipboard.clone();
        ui.add_enabled_ui(!self.config.clipboard.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label("Other computer's IP address");
                ui.text_edit_singleline(&mut self.config.clipboard.peer);
            });
            ui.checkbox(
                &mut self.config.clipboard.files,
                "Also share copied files (16 files, 1 GiB total)",
            );
        });
        ui.checkbox(
            &mut self.config.clipboard.enabled,
            "Share clipboard with this trusted computer",
        );
        ui.label("Enable on both computers. Wayland requests desktop clipboard permission. Cut files are copied, never deleted.");
        if self.config.clipboard != previous_clipboard {
            if let Err(error) = self.config.clipboard.validate() {
                self.config.clipboard = previous_clipboard.clone();
                self.notice = error;
            } else {
                self.save();
                if previous_clipboard.enabled != self.config.clipboard.enabled {
                    self.configure_clipboard();
                }
            }
        }
        if let Some(error) = &self.clipboard_error {
            ui.label(error);
        }
        if let Some(service) = &self.clipboard {
            if ui.button("Share clipboard now").clicked() {
                if let Err(error) = service.share_now() {
                    self.notice = error;
                }
            }
            let status = service.status.lock().unwrap();
            ui.label(&status.state);
            if let Some(error) = &status.error {
                ui.label(error);
            }
        }
        ui.add_space(18.0);
        ui.heading("Mouse transfer rate");
        let previous_hz = self.config.mouse_hz;
        ui.add_enabled_ui(editable, |ui| {
            egui::ComboBox::from_label("Native edge sharing")
                .selected_text(format!("{} Hz", self.config.mouse_hz))
                .show_ui(ui, |ui| {
                    for hz in [125, 250, 500, 1000] {
                        ui.selectable_value(&mut self.config.mouse_hz, hz, format!("{hz} Hz"));
                    }
                });
        });
        ui.label("Stop the session to change the rate. Actual delivery depends on input capture and system scheduling.");
        if self.config.mouse_hz != previous_hz {
            self.save();
        }
        if self.role == Role::Client {
            ui.add_space(18.0);
            ui.heading("Incoming input");
            let previous = self.config.shortcuts;
            ui.add_enabled_ui(editable, |ui| {
                egui::ComboBox::from_label("Shortcut profile")
                    .selected_text(self.config.shortcuts.label())
                    .show_ui(ui, |ui| {
                        for profile in shortcuts::Profile::ALL {
                            ui.selectable_value(
                                &mut self.config.shortcuts,
                                profile,
                                profile.label(),
                            );
                        }
                    });
            });
            let port_changed = ui
                .add_enabled(
                    editable,
                    egui::DragValue::new(&mut self.config.port)
                        .range(1..=65535)
                        .prefix("UDP port "),
                )
                .changed();
            if port_changed || self.config.shortcuts != previous {
                self.save();
            }
        }
        ui.add_space(18.0);
        ui.heading("Input permissions");
        ui.label(&self.permission);
        if ui.button("Check or request permission").clicked() {
            self.control_command("request_permissions", serde_json::json!({}));
        }
    }
}

fn run(arguments: impl IntoIterator<Item = String>) -> Result<(), String> {
    let mut config = Config::read()?;
    let mut role = Role::Choose;
    let mut args = arguments.into_iter();
    let mut probe = None;
    let mut input_check = None;
    let mut backend = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--client" => role = Role::Client,
            "--host" => role = Role::Host,
            "--mcp" => return diagnostics::serve().map_err(|error| error.to_string()),
            "--backend" => backend = true,
            "--input-test-target" => {
                return input_test_target::run(
                    args.next()
                        .ok_or("Expected a fresh test result path")?
                        .into(),
                );
            }
            "--check-portals" => {
                println!("{}", capture::check_portal_lifecycle()?);
                return Ok(());
            }
            "--probe" => {
                let host = args.next().ok_or("Expected a hostname or IPv4 address")?;
                probe = Some(host);
            }
            "--check-input" => {
                let host = args.next().ok_or("Expected the test target hostname")?;
                let x: u32 = args
                    .next()
                    .and_then(|value| value.parse().ok())
                    .ok_or("Expected test target X coordinate")?;
                let y: u32 = args
                    .next()
                    .and_then(|value| value.parse().ok())
                    .ok_or("Expected test target Y coordinate")?;
                input_check = Some((host, x, y));
            }
            "--port" => {
                config.port = args
                    .next()
                    .and_then(|value| value.parse().ok())
                    .filter(|port| *port != 0)
                    .ok_or("Expected a UDP port between 1 and 65535")?
            }
            "--help" | "-h" => {
                println!("Usage: precy [--client | --host | --probe HOST] [--port PORT]\n       precy --mcp\nSet PRECY_CONFIG to use a separate settings file.");
                return Ok(());
            }
            _ => return Err(format!("Unknown argument {arg}")),
        }
    }
    if let Some(host) = probe {
        return engine::probe(&host, config.port, &config.key);
    }
    if let Some((host, x, y)) = input_check {
        println!(
            "{}",
            engine::check_input(&host, config.port, &config.key, (x, y))?
        );
        return Ok(());
    }
    let autostart = role != Role::Choose;
    let lock_path = config_path().with_file_name("instance.lock");
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let _instance_lock = options.open(lock_path).map_err(|error| error.to_string())?;
    _instance_lock
        .try_lock()
        .map_err(|_| "Precy is already running for this configuration")?;
    if control::call("status", serde_json::json!({})).is_ok() {
        return Err("Precy is already running. Open it from the system tray.".into());
    }
    if backend {
        let mut app = App::new(config, role, autostart, egui::Context::default(), true);
        while !app
            .tray_actions
            .quit
            .load(std::sync::atomic::Ordering::Acquire)
        {
            app.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        eframe::App::on_exit(&mut app, None);
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_visible(!backend)
            .with_app_id("app.precy.kvm")
            .with_icon(egui::IconData {
                rgba: tray::RGBA.to_vec(),
                width: tray::SIZE,
                height: tray::SIZE,
            })
            .with_inner_size([1000.0, 680.0])
            .with_min_inner_size([760.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Precy",
        options,
        Box::new(move |creation| {
            creation.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(App::new(
                config,
                role,
                autostart,
                creation.egui_ctx.clone(),
                backend,
            )))
        }),
    )
    .map_err(|error| error.to_string())
}
pub fn run_backend() -> Result<(), String> {
    diagnostics::install_panic_hook();
    run(["--backend".into()])
}

pub fn take_video_frame() -> Vec<u8> {
    video::take_frame()
}

pub fn cli_main() {
    diagnostics::install_panic_hook();
    if let Err(error) = run(std::env::args().skip(1)) {
        diagnostics::event("app.failed", serde_json::json!({}));
        eprintln!("Precy: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod config_tests {
    #[test]
    fn mouse_rate_defaults_and_persists() {
        let mut config: super::Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.mouse_hz, 1000);
        assert!(!config.clipboard.enabled);
        assert!(!config.clipboard.files);
        config.mouse_hz = 500;
        let restored: super::Config =
            serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(restored.mouse_hz, 500);
    }

    #[test]
    fn settings_round_trip_preserves_extensions() {
        let mut config: super::Config = serde_json::from_value(serde_json::json!({
            "future_setting":{"enabled":true,"values":[1,2,3]},"port":42427
        }))
        .unwrap();
        config.port = 42430;
        let saved = serde_json::to_value(config).unwrap();
        assert_eq!(saved["port"], 42430);
        assert_eq!(
            saved["future_setting"],
            serde_json::json!({"enabled":true,"values":[1,2,3]})
        );
    }
}
