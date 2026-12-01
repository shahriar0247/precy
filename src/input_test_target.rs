//! Explicit full-screen test target; counts generated test transitions only.
use eframe::egui;
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};
struct Target {
    path: PathBuf,
    began: Instant,
    ready: bool,
    counts: BTreeMap<&'static str, u32>,
    pressed: bool,
}
impl Target {
    fn write_result(&self, value: serde_json::Value) {
        let temporary = self.path.with_extension("tmp");
        if let Ok(bytes) = serde_json::to_vec(&value) {
            if std::fs::write(&temporary, bytes).is_ok() {
                let _ = std::fs::rename(temporary, &self.path);
            }
        }
    }
    fn count(&mut self, event: &'static str) {
        *self.counts.entry(event).or_default() += 1;
    }
}
impl eframe::App for Target {
    fn update(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        let events = context.input(|input| input.events.clone());
        if self.ready {
            for event in events {
                match event {
                    egui::Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers,
                        ..
                    } => {
                        self.pressed = pressed;
                        self.count(if pressed { "mouse_down" } else { "mouse_up" });
                        if pressed && modifiers.shift {
                            self.count("shift_mouse_down");
                        }
                    }
                    egui::Event::PointerMoved(_) if self.pressed => self.count("drag"),
                    egui::Event::MouseWheel { .. } => self.count("scroll"),
                    egui::Event::Key {
                        key: egui::Key::A,
                        pressed,
                        repeat: false,
                        ..
                    } => self.count(if pressed {
                        "test_key_down"
                    } else {
                        "test_key_up"
                    }),
                    _ => {}
                }
            }
        }
        egui::CentralPanel::default().show(context,|ui|{
            ui.vertical_centered(|ui|{ui.add_space(100.0);ui.heading("Precy input test");ui.label("Generated click, drag, scroll and key-release test. This window closes automatically.");ui.label("Escape closes the test window.");});
        });
        if !self.ready && self.began.elapsed() > Duration::from_millis(1500) {
            let bounds = crate::platform::input_bounds();
            let primary = crate::engine::display();
            self.write_result(json!({"ready":true,"x":(primary.0 as i64/2-bounds.x as i64).max(0),"y":(primary.1 as i64/2-bounds.y as i64).max(0)}));
            self.ready = true;
        }
        if self.began.elapsed() > Duration::from_secs(14) {
            let key_held = context.input(|input| input.key_down(egui::Key::A));
            let button_held = context.input(|input| input.pointer.any_down());
            let passed = [
                "mouse_down",
                "mouse_up",
                "drag",
                "scroll",
                "shift_mouse_down",
            ]
            .iter()
            .all(|event| self.counts.get(event).copied().unwrap_or(0) > 0)
                && self.counts.get("test_key_down").copied().unwrap_or(0) >= 2
                && self.counts.get("test_key_up").copied().unwrap_or(0) >= 2
                && !key_held
                && !button_held;
            self.write_result(json!({"passed":passed,"counts":self.counts,"key_held":key_held,"button_held":button_held}));
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if context.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.write_result(json!({"passed":false,"cancelled":true}));
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        context.request_repaint_after(Duration::from_millis(16));
    }
}
pub fn run(path: PathBuf) -> Result<(), String> {
    if path.exists() {
        return Err("Test result path already exists".into());
    }
    eframe::run_native(
        "Precy input test",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_fullscreen(true),
            ..Default::default()
        },
        Box::new(move |_| {
            Ok(Box::new(Target {
                path,
                began: Instant::now(),
                ready: false,
                counts: BTreeMap::new(),
                pressed: false,
            }))
        }),
    )
    .map_err(|error| error.to_string())
}
