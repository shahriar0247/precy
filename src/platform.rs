#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const std::ffi::c_void) -> bool;
    static kAXTrustedCheckOptionPrompt: *const std::ffi::c_void;
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: *const std::ffi::c_void;
    fn CFDictionaryCreate(
        allocator: *const std::ffi::c_void,
        keys: *const *const std::ffi::c_void,
        values: *const *const std::ffi::c_void,
        count: isize,
        key_callbacks: *const std::ffi::c_void,
        value_callbacks: *const std::ffi::c_void,
    ) -> *const std::ffi::c_void;
    fn CFRelease(value: *const std::ffi::c_void);
}

pub fn permissions(prompt: bool) -> String {
    #[cfg(target_os = "macos")]
    unsafe {
        use std::ptr::null;
        let options = if prompt {
            CFDictionaryCreate(
                null(),
                &kAXTrustedCheckOptionPrompt,
                &kCFBooleanTrue,
                1,
                null(),
                null(),
            )
        } else {
            null()
        };
        let access = AXIsProcessTrustedWithOptions(options);
        if !options.is_null() {
            CFRelease(options);
        }
        let input = if prompt {
            CGRequestListenEventAccess()
        } else {
            CGPreflightListenEventAccess()
        };
        format!(
            "Accessibility: {}  ·  Input Monitoring: {}",
            if access { "granted" } else { "required" },
            if input { "granted" } else { "required" }
        )
    }
    #[cfg(target_os = "linux")]
    {
        let _ = prompt;
        if wayland() {
            return "Wayland requests input access when you start either role.".into();
        }
        if std::env::var_os("DISPLAY").is_none() {
            return "An X11 session is required for desktop input.".into();
        }
        if std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .is_err()
        {
            return "Host needs read/write access to /dev/input/event* and /dev/uinput.".into();
        }
        "X11 and uinput available".into()
    }
    #[cfg(target_os = "windows")]
    {
        let _ = prompt;
        "Desktop input available".into()
    }
}

pub fn to_client(event: rdev::EventType) -> rdev::EventType {
    use rdev::{EventType::*, Key::*};
    if !cfg!(target_os = "macos") {
        return event;
    }
    match event {
        KeyPress(Alt) => KeyPress(MetaLeft),
        KeyRelease(Alt) => KeyRelease(MetaLeft),
        KeyPress(AltGr) => KeyPress(MetaRight),
        KeyRelease(AltGr) => KeyRelease(MetaRight),
        KeyPress(MetaLeft) => KeyPress(Alt),
        KeyRelease(MetaLeft) => KeyRelease(Alt),
        KeyPress(MetaRight) => KeyPress(AltGr),
        KeyRelease(MetaRight) => KeyRelease(AltGr),
        _ => event,
    }
}

pub fn grab(
    callback: impl Fn(rdev::Event) -> Option<rdev::Event> + 'static,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<(), String> {
    let result = rdev::grab_while(callback, || {
        !stop.load(std::sync::atomic::Ordering::Relaxed)
    });
    result.map_err(|error| format!("{error:?}"))
}

pub fn needs_anchor() -> bool {
    cfg!(target_os = "windows")
}

pub fn relative_motion(x: f64, y: f64, previous: (f64, f64), anchor: (f64, f64)) -> (f64, f64) {
    let _ = (x, y, previous, anchor);
    #[cfg(target_os = "windows")]
    {
        (x - anchor.0, y - anchor.1)
    }
    #[cfg(not(target_os = "windows"))]
    {
        rdev::grab_delta()
    }
}

pub fn warp(x: f64, y: f64) {
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        struct Point {
            x: f64,
            y: f64,
        }
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn CGWarpMouseCursorPosition(point: Point) -> i32;
        }
        unsafe {
            CGWarpMouseCursorPosition(Point { x, y });
        }
    }
    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        extern "system" {
            fn SetCursorPos(x: i32, y: i32) -> i32;
        }
        unsafe {
            SetCursorPos(x as i32, y as i32);
        }
    }
    #[cfg(target_os = "linux")]
    {
        rdev::reset_grab_position(x, y);
        let _ = rdev::simulate(&rdev::EventType::MouseMove { x, y });
    }
}

pub struct Injector {
    held: Vec<rdev::EventType>,
    mouse: Option<enigo::Enigo>,
    retry: std::time::Instant,
}

impl Injector {
    pub fn new() -> Self {
        Self {
            held: Vec::new(),
            mouse: None,
            retry: std::time::Instant::now(),
        }
    }

    pub fn prepare(&mut self) {
        if self.mouse.is_none() && std::time::Instant::now() >= self.retry {
            self.mouse = enigo::Enigo::new(&enigo::Settings {
                open_prompt_to_get_permissions: false,
                linux_delay: 0,
                ..Default::default()
            })
            .ok();
            self.retry = std::time::Instant::now() + std::time::Duration::from_secs(1);
        }
    }

    pub fn apply(&mut self, event: &rdev::EventType) {
        use enigo::{Axis, Coordinate, Direction, Mouse};
        use rdev::{Button, EventType::*};
        self.prepare();
        let Some(mouse) = &mut self.mouse else {
            return;
        };
        let button = |button| match button {
            Button::Left => Some(enigo::Button::Left),
            Button::Right => Some(enigo::Button::Right),
            Button::Middle => Some(enigo::Button::Middle),
            _ => None,
        };
        match *event {
            MouseMove { x, y } => {
                let _ = mouse.move_mouse(x as i32, y as i32, Coordinate::Abs);
            }
            ButtonPress(b) | ButtonRelease(b) => {
                if let Some(b) = button(b) {
                    let direction = if matches!(event, ButtonPress(_)) {
                        Direction::Press
                    } else {
                        Direction::Release
                    };
                    let _ = mouse.button(b, direction);
                }
            }
            Wheel { delta_x, delta_y } => {
                let _ = mouse.scroll(delta_x.clamp(-120, 120) as i32, Axis::Horizontal);
                let _ = mouse.scroll((-delta_y.clamp(-120, 120)) as i32, Axis::Vertical);
            }
            KeyPress(key) | KeyRelease(key) => {
                #[cfg(target_os = "macos")]
                {
                    use enigo::Keyboard;
                    let direction = if matches!(event, KeyPress(_)) {
                        Direction::Press
                    } else {
                        Direction::Release
                    };
                    // Linux sends these media keys as XKB codes (evdev + 8).
                    // Posting those numbers as macOS raw keys produces unrelated input.
                    let media = match key {
                        rdev::Key::Unknown(121) => Some(enigo::Key::VolumeMute),
                        rdev::Key::Unknown(122) => Some(enigo::Key::VolumeDown),
                        rdev::Key::Unknown(123) => Some(enigo::Key::VolumeUp),
                        rdev::Key::Unknown(171) => Some(enigo::Key::MediaNextTrack),
                        rdev::Key::Unknown(172) => Some(enigo::Key::MediaPlayPause),
                        rdev::Key::Unknown(173) => Some(enigo::Key::MediaPrevTrack),
                        rdev::Key::Unknown(232) => Some(enigo::Key::BrightnessDown),
                        rdev::Key::Unknown(233) => Some(enigo::Key::BrightnessUp),
                        _ => None,
                    };
                    if let Some(media) = media {
                        let _ = mouse.key(media, direction);
                    } else if !matches!(key, rdev::Key::Unknown(_)) {
                        if let Some(code) = rdev::mac_keycode(key) {
                            let _ = mouse.raw(code, direction);
                        }
                    }
                }
                #[cfg(target_os = "linux")]
                if let Some(code) = rdev::x11_keycode(key).filter(|code| (8..=255).contains(code)) {
                    use enigo::Keyboard;
                    let direction = if matches!(event, KeyPress(_)) {
                        Direction::Press
                    } else {
                        Direction::Release
                    };
                    let _ = mouse.raw(code as u16, direction);
                }
                #[cfg(target_os = "windows")]
                {
                    let _ = key;
                    let _ = rdev::simulate(event);
                }
            }
        }
        match *event {
            KeyPress(_) | ButtonPress(_) if !self.held.contains(event) => self.held.push(*event),
            KeyRelease(key) => self.held.retain(|held| *held != KeyPress(key)),
            ButtonRelease(button) => self.held.retain(|held| *held != ButtonPress(button)),
            _ => {}
        }
    }

    pub fn release(&mut self) {
        use rdev::EventType::*;
        for held in std::mem::take(&mut self.held) {
            match held {
                KeyPress(key) => self.apply(&KeyRelease(key)),
                ButtonPress(button) => self.apply(&ButtonRelease(button)),
                _ => {}
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub fn wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
}
