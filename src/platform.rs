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

pub fn injection_available() -> bool {
    #[cfg(target_os = "macos")]
    unsafe {
        return AXIsProcessTrustedWithOptions(std::ptr::null());
    }
    #[cfg(not(target_os = "macos"))]
    true
}

#[cfg(target_os = "macos")]
pub struct LatencyActivity(
    objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
);
#[cfg(target_os = "windows")]
pub struct LatencyActivity(bool);
#[cfg(target_os = "linux")]
pub struct LatencyActivity;

pub fn latency_activity() -> LatencyActivity {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
        LatencyActivity(
            NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                    | NSActivityOptions::LatencyCritical,
                &NSString::from_str("Precy input sharing"),
            ),
        )
    }
    #[cfg(target_os = "windows")]
    {
        LatencyActivity(unsafe { timeBeginPeriod(1) == 0 })
    }
    #[cfg(target_os = "linux")]
    LatencyActivity
}

#[cfg(target_os = "macos")]
impl Drop for LatencyActivity {
    fn drop(&mut self) {
        unsafe {
            objc2_foundation::NSProcessInfo::processInfo().endActivity(&self.0);
        }
    }
}

#[cfg(target_os = "windows")]
#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
    fn timeEndPeriod(period: u32) -> u32;
}

#[cfg(target_os = "windows")]
impl Drop for LatencyActivity {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}

pub fn show_permission_settings() {
    #[cfg(target_os = "macos")]
    unsafe {
        let section = if !AXIsProcessTrustedWithOptions(std::ptr::null()) {
            Some("Privacy_Accessibility")
        } else if !CGPreflightListenEventAccess() {
            Some("Privacy_ListenEvent")
        } else {
            None
        };
        if let Some(section) = section {
            let _ = std::process::Command::new("open")
                .arg(format!(
                    "x-apple.systempreferences:com.apple.preference.security?{section}"
                ))
                .spawn();
        }
    }
}

pub fn wire_event(event: rdev::EventType) -> rdev::EventType {
    let normalize = |key| {
        let rdev::Key::Unknown(code) = key else {
            return key;
        };
        #[cfg(target_os = "macos")]
        let _ = code;
        #[cfg(target_os = "linux")]
        let media = match code {
            123 => Some(0),
            122 => Some(1),
            233 => Some(2),
            232 => Some(3),
            121 => Some(7),
            172 => Some(16),
            171 => Some(17),
            173 => Some(18),
            _ => None,
        };
        #[cfg(target_os = "windows")]
        let media = match code {
            175 => Some(0),
            174 => Some(1),
            173 => Some(7),
            179 => Some(16),
            176 => Some(17),
            177 => Some(18),
            _ => None,
        };
        #[cfg(target_os = "macos")]
        let media: Option<u32> = None;
        media.map_or(key, |code| rdev::Key::Unknown(0x10000 + code))
    };
    match event {
        rdev::EventType::KeyPress(key) => rdev::EventType::KeyPress(normalize(key)),
        rdev::EventType::KeyRelease(key) => rdev::EventType::KeyRelease(normalize(key)),
        other => other,
    }
}

fn media_key(key: rdev::Key) -> Option<enigo::Key> {
    match key {
        rdev::Key::Unknown(0x10000) => Some(enigo::Key::VolumeUp),
        rdev::Key::Unknown(0x10001) => Some(enigo::Key::VolumeDown),
        #[cfg(target_os = "macos")]
        rdev::Key::Unknown(0x10002) => Some(enigo::Key::BrightnessUp),
        #[cfg(target_os = "macos")]
        rdev::Key::Unknown(0x10003) => Some(enigo::Key::BrightnessDown),
        rdev::Key::Unknown(0x10007) => Some(enigo::Key::VolumeMute),
        rdev::Key::Unknown(0x10010) => Some(enigo::Key::MediaPlayPause),
        rdev::Key::Unknown(0x10011) => Some(enigo::Key::MediaNextTrack),
        rdev::Key::Unknown(0x10012) => Some(enigo::Key::MediaPrevTrack),
        _ => None,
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

fn inject_key(
    mouse: &mut enigo::Enigo,
    key: rdev::Key,
    direction: enigo::Direction,
) -> Result<(), String> {
    use enigo::Keyboard;
    if let Some(media) = media_key(key) {
        return mouse
            .key(media, direction)
            .map_err(|error| error.to_string());
    }
    #[cfg(target_os = "linux")]
    if let rdev::Key::Unknown(code @ (0x10002 | 0x10003)) = key {
        return mouse
            .raw(if code == 0x10002 { 233 } else { 232 }, direction)
            .map_err(|error| error.to_string());
    }
    if matches!(key, rdev::Key::Unknown(_)) {
        return Err("This key has no cross-platform mapping".into());
    }
    #[cfg(target_os = "macos")]
    {
        let code = rdev::mac_keycode(key).ok_or("This key is unsupported on macOS")?;
        mouse
            .raw(code, direction)
            .map_err(|error| error.to_string())
    }
    #[cfg(target_os = "linux")]
    {
        let code = rdev::x11_keycode(key)
            .filter(|code| (8..=255).contains(code))
            .ok_or("This key is unsupported on Linux")?;
        mouse
            .raw(code as u16, direction)
            .map_err(|error| error.to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let event = if direction == enigo::Direction::Press {
            rdev::EventType::KeyPress(key)
        } else {
            rdev::EventType::KeyRelease(key)
        };
        rdev::simulate(&event).map_err(|_| "Windows input injection failed".into())
    }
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

    pub fn apply(&mut self, event: &rdev::EventType) -> Result<(), String> {
        use enigo::{Axis, Coordinate, Direction, Mouse};
        use rdev::{Button, EventType::*};
        self.prepare();
        let Some(mouse) = &mut self.mouse else {
            return Err("Input injection is unavailable. Check input permissions.".into());
        };
        let button = |button| match button {
            Button::Left => Some(enigo::Button::Left),
            Button::Right => Some(enigo::Button::Right),
            Button::Middle => Some(enigo::Button::Middle),
            _ => None,
        };
        let result: Result<(), String> = (|| {
            match *event {
                MouseMove { x, y } => {
                    mouse
                        .move_mouse(x as i32, y as i32, Coordinate::Abs)
                        .map_err(|error| error.to_string())?;
                }
                ButtonPress(b) | ButtonRelease(b) => {
                    if let Some(b) = button(b) {
                        let direction = if matches!(event, ButtonPress(_)) {
                            Direction::Press
                        } else {
                            Direction::Release
                        };
                        mouse
                            .button(b, direction)
                            .map_err(|error| error.to_string())?;
                    } else {
                        return Err("This mouse button is unsupported by the active backend".into());
                    }
                }
                Wheel { delta_x, delta_y } => {
                    mouse
                        .scroll(delta_x.clamp(-120, 120) as i32, Axis::Horizontal)
                        .map_err(|error| error.to_string())?;
                    mouse
                        .scroll((-delta_y.clamp(-120, 120)) as i32, Axis::Vertical)
                        .map_err(|error| error.to_string())?;
                }
                KeyPress(key) | KeyRelease(key) => {
                    let direction = if matches!(event, KeyPress(_)) {
                        Direction::Press
                    } else {
                        Direction::Release
                    };
                    inject_key(mouse, key, direction)?;
                }
            }
            Ok(())
        })();
        result?;
        match *event {
            KeyPress(_) | ButtonPress(_) if !self.held.contains(event) => self.held.push(*event),
            KeyRelease(key) => self.held.retain(|held| *held != KeyPress(key)),
            ButtonRelease(button) => self.held.retain(|held| *held != ButtonPress(button)),
            _ => {}
        }
        Ok(())
    }

    pub fn release(&mut self) {
        use rdev::EventType::*;
        for held in std::mem::take(&mut self.held) {
            match held {
                KeyPress(key) => {
                    let _ = self.apply(&KeyRelease(key));
                }
                ButtonPress(button) => {
                    let _ = self.apply(&ButtonRelease(button));
                }
                _ => {}
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub fn wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn linux_volume_keys_use_portable_media_ids_and_preserve_function_keys() {
        use rdev::{EventType, Key};
        assert_eq!(
            wire_event(EventType::KeyPress(Key::Unknown(123))),
            EventType::KeyPress(Key::Unknown(0x10000))
        );
        assert_eq!(
            wire_event(EventType::KeyRelease(Key::Unknown(122))),
            EventType::KeyRelease(Key::Unknown(0x10001))
        );
        assert_eq!(
            wire_event(EventType::KeyPress(Key::F12)),
            EventType::KeyPress(Key::F12)
        );
        assert_eq!(media_key(Key::Unknown(0x10000)), Some(enigo::Key::VolumeUp));
    }
}
