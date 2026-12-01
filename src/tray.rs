use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub const SIZE: u32 = 128;
pub const RGBA: &[u8] = include_bytes!("../assets/precy.rgba");

pub struct Actions {
    pub show: AtomicBool,
    pub quit: AtomicBool,
    context: eframe::egui::Context,
}

impl Actions {
    pub fn new(context: eframe::egui::Context) -> Self {
        Self {
            show: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            context,
        }
    }

    fn request(&self, quit: bool) {
        let flag = if quit { &self.quit } else { &self.show };
        flag.store(true, Ordering::Release);
        self.context.request_repaint();
    }
}

#[cfg(target_os = "linux")]
pub struct Tray(ksni::blocking::Handle<LinuxTray>);

#[cfg(target_os = "linux")]
struct LinuxTray(Arc<Actions>);

#[cfg(target_os = "linux")]
impl ksni::Tray for LinuxTray {
    fn id(&self) -> String {
        "app.precy.kvm".into()
    }
    fn title(&self) -> String {
        "Precy".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let data = RGBA
            .chunks_exact(4)
            .flat_map(|p| [p[3], p[0], p[1], p[2]])
            .collect();
        vec![ksni::Icon {
            width: SIZE as i32,
            height: SIZE as i32,
            data,
        }]
    }
    fn activate(&mut self, _: i32, _: i32) {
        self.0.request(false);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem {
                label: "Open Precy".into(),
                activate: Box::new(|tray: &mut Self| tray.0.request(false)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit Precy".into(),
                activate: Box::new(|tray: &mut Self| tray.0.request(true)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

#[cfg(target_os = "linux")]
impl Tray {
    pub fn start(actions: Arc<Actions>) -> Result<Self, Box<dyn std::error::Error>> {
        use ksni::blocking::TrayMethods;
        Ok(Self(LinuxTray(actions).assume_sni_available(true).spawn()?))
    }
}

#[cfg(target_os = "linux")]
impl Drop for Tray {
    fn drop(&mut self) {
        // Queue shutdown without blocking the GUI on the desktop D-Bus.
        drop(self.0.shutdown());
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub struct Tray {
    _icon: tray_icon::TrayIcon,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl Tray {
    pub fn start(actions: Arc<Actions>) -> Result<Self, Box<dyn std::error::Error>> {
        use tray_icon::{
            menu::{Menu, MenuEvent, MenuItem},
            Icon, TrayIconBuilder,
        };
        let menu = Menu::new();
        let show = MenuItem::with_id("show", "Open Precy", true, None);
        let quit = MenuItem::with_id("quit", "Quit Precy", true, None);
        menu.append(&show)?;
        menu.append(&quit)?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Precy")
            .with_menu(Box::new(menu))
            .with_icon(Icon::from_rgba(RGBA.to_vec(), SIZE, SIZE)?)
            .build()?;
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            match event.id().0.as_str() {
                "show" => actions.request(false),
                "quit" => actions.request(true),
                _ => {}
            }
        })));
        Ok(Self { _icon: icon })
    }
}
