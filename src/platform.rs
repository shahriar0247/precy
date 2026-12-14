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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
pub fn input_bounds() -> InputBounds {
    #[cfg(target_os = "linux")]
    if wayland() {
        if let Some(bounds) = crate::wayland_inject::input_bounds() {
            return bounds;
        }
    }
    let displays = crate::capture::displays();
    let rectangles: Vec<_> = displays
        .iter()
        .filter_map(|display| {
            Some((
                display["x"].as_i64()? as i32,
                display["y"].as_i64()? as i32,
                display["logical_width"].as_u64()? as u32,
                display["logical_height"].as_u64()? as u32,
            ))
        })
        .collect();
    bounds_union(&rectangles).unwrap_or_else(|| {
        let (width, height) = rdev::display_size().unwrap_or((1920, 1080));
        InputBounds {
            x: 0,
            y: 0,
            width: width.max(1).min(32768) as u32,
            height: height.max(1).min(32768) as u32,
        }
    })
}
pub fn ad_hoc_signing() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn precy_signing_adhoc() -> i32;
        }
        static STATE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
        return *STATE.get_or_init(|| match unsafe { precy_signing_adhoc() } {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        });
    }
    #[cfg(not(target_os = "macos"))]
    None
}
pub fn bounds_union(rectangles: &[(i32, i32, u32, u32)]) -> Option<InputBounds> {
    let rectangles: Vec<_> = rectangles
        .iter()
        .copied()
        .filter(|(_, _, w, h)| *w > 0 && *h > 0)
        .collect();
    let x = rectangles.iter().map(|rect| rect.0).min()?;
    let y = rectangles.iter().map(|rect| rect.1).min()?;
    let right = rectangles
        .iter()
        .map(|rect| rect.0 as i64 + rect.2 as i64)
        .max()?;
    let bottom = rectangles
        .iter()
        .map(|rect| rect.1 as i64 + rect.3 as i64)
        .max()?;
    Some(InputBounds {
        x,
        y,
        width: (right - x as i64).clamp(1, 32768) as u32,
        height: (bottom - y as i64).clamp(1, 32768) as u32,
    })
}

#[cfg(test)]
mod geometry_tests {
    #[test]
    fn input_desktop_includes_left_and_upper_monitors() {
        assert_eq!(
            super::bounds_union(&[
                (-1920, 0, 1920, 1080),
                (0, 0, 1936, 1210),
                (0, -1080, 1920, 1080)
            ]),
            Some(super::InputBounds {
                x: -1920,
                y: -1080,
                width: 3856,
                height: 2290
            })
        );
        assert_eq!(super::bounds_union(&[]), None);
        assert_eq!(super::bounds_union(&[(0, 0, 0, 1080)]), None);
    }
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
            return format!(
                "Wayland host capture: {} · Client control: {}",
                crate::engine::capture_permission_status(),
                crate::wayland_inject::permission_status()
            );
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
    #[cfg(target_os = "linux")]
    if wayland() {
        return crate::wayland_inject::READY.load(std::sync::atomic::Ordering::Acquire);
    }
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

/// Pointer movement for one native motion event.
pub fn motion_delta(
    x: f64,
    y: f64,
    previous: (f64, f64),
    anchor: Option<(f64, f64)>,
) -> (f64, f64) {
    let _ = (x, y, previous, anchor);
    #[cfg(target_os = "windows")]
    {
        match anchor {
            Some(anchor) => (x - anchor.0, y - anchor.1),
            None => (x - previous.0, y - previous.1),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        rdev::grab_delta()
    }
}

/// Whether native motion deltas bypass the OS pointer acceleration.
pub fn raw_motion() -> bool {
    cfg!(target_os = "linux")
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum RemotePointer {
    Motion(f64, f64),
    Wheel(i64, i64),
    Button(rdev::Button, bool),
}

pub fn remote_pointer_sink(sink: Option<Box<dyn Fn(RemotePointer) + Send>>) {
    #[cfg(target_os = "linux")]
    if !wayland() {
        crate::x11_pointer::set_sink(sink.map(|sink| {
            Box::new(move |event| {
                sink(match event {
                    crate::x11_pointer::Event::Motion(x, y) => RemotePointer::Motion(x, y),
                    crate::x11_pointer::Event::Wheel(x, y) => RemotePointer::Wheel(x, y),
                    crate::x11_pointer::Event::Button(button, pressed) => {
                        RemotePointer::Button(button, pressed)
                    }
                })
            }) as Box<dyn Fn(crate::x11_pointer::Event) + Send>
        }));
        return;
    }
    let _ = sink;
}

/// Control moved to another computer: park and hide the local cursor.
pub fn remote_begin(anchor: (f64, f64)) {
    #[cfg(target_os = "linux")]
    if !wayland() && crate::x11_pointer::grab(anchor) {
        return;
    }
    #[cfg(target_os = "macos")]
    unsafe {
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn CGDisplayHideCursor(display: u32) -> i32;
        }
        CGDisplayHideCursor(0);
    }
    warp(anchor.0, anchor.1);
}

/// Control returned: show the local cursor at `position`.
pub fn remote_end(position: (f64, f64)) {
    #[cfg(target_os = "linux")]
    if !wayland() && crate::x11_pointer::release(Some(position)) {
        rdev::reset_grab_position(position.0, position.1);
        return;
    }
    #[cfg(target_os = "macos")]
    unsafe {
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn CGDisplayShowCursor(display: u32) -> i32;
        }
        CGDisplayShowCursor(0);
    }
    warp(position.0, position.1);
}

/// Make sure no grab outlives a stopped session.
pub fn remote_end_now() {
    #[cfg(target_os = "linux")]
    if !wayland() {
        crate::x11_pointer::release(None);
        crate::x11_pointer::set_sink(None);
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
    #[cfg(target_os = "linux")]
    wayland: Option<crate::wayland_inject::Injector>,
    #[cfg(target_os = "macos")]
    native_mouse: Option<crate::macos_mouse::Mouse>,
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
            #[cfg(target_os = "linux")]
            wayland: wayland().then(crate::wayland_inject::Injector::new),
            #[cfg(target_os = "macos")]
            native_mouse: None,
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
        #[cfg(not(target_os = "windows"))]
        use enigo::Coordinate;
        use enigo::{Axis, Direction, Mouse};
        use rdev::{Button, EventType::*};
        #[cfg(target_os = "linux")]
        if let Some(injector) = &self.wayland {
            injector.apply(*event)?;
            self.remember(event);
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if matches!(event, MouseMove { .. } | ButtonPress(_) | ButtonRelease(_)) {
            if !injection_available() {
                return Err("macOS Accessibility permission is required".into());
            }
            if self.native_mouse.is_none() {
                self.native_mouse = Some(crate::macos_mouse::Mouse::new()?);
            }
            self.native_mouse
                .as_mut()
                .unwrap()
                .apply(event, &self.held)?;
            self.remember(event);
            return Ok(());
        }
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
                    #[cfg(target_os = "windows")]
                    unsafe {
                        windows::Win32::UI::WindowsAndMessaging::SetCursorPos(x as i32, y as i32)
                            .map_err(|error| error.to_string())?;
                    }
                    #[cfg(not(target_os = "windows"))]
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
        self.remember(event);
        Ok(())
    }

    fn remember(&mut self, event: &rdev::EventType) {
        use rdev::EventType::*;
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

fn display_metrics() -> (Option<(f64, f64)>, f64) {
    static METRICS: std::sync::OnceLock<(Option<(f64, f64)>, f64)> = std::sync::OnceLock::new();
    *METRICS.get_or_init(|| {
        #[cfg(target_os = "linux")]
        unsafe {
            use x11::xlib;
            let display = xlib::XOpenDisplay(std::ptr::null());
            if display.is_null() {
                return (None, 1.0);
            }
            let screen = xlib::XDefaultScreen(display);
            let mm = (
                xlib::XDisplayWidthMM(display, screen) as f64,
                xlib::XDisplayHeightMM(display, screen) as f64,
            );
            let px = (
                xlib::XDisplayWidth(display, screen) as f64,
                xlib::XDisplayHeight(display, screen) as f64,
            );
            let resource = xlib::XGetDefault(display, c"Xft".as_ptr(), c"dpi".as_ptr());
            let dpi = if resource.is_null() {
                None
            } else {
                std::ffi::CStr::from_ptr(resource)
                    .to_str()
                    .ok()
                    .and_then(|value| value.parse::<f64>().ok())
            };
            xlib::XCloseDisplay(display);
            // X servers commonly invent a 96 DPI size. Treat that as unknown.
            let invented = mm.0 > 0.0 && (px.0 / (mm.0 / 25.4) - 96.0).abs() < 0.6;
            let physical = (mm.0 > 0.0 && mm.1 > 0.0 && !invented)
                .then_some(mm)
                .or_else(|| xrandr_primary_mm(px));
            (physical, dpi.map_or(1.0, |dpi| (dpi / 96.0).clamp(0.5, 4.0)))
        }
        #[cfg(target_os = "macos")]
        {
            use core_graphics::display::CGDisplay;
            let main = CGDisplay::main();
            let size = main.screen_size();
            let scale = main
                .display_mode()
                .map(|mode| mode.pixel_width() as f64 / mode.width().max(1) as f64)
                .unwrap_or(1.0);
            (
                (size.width > 0.0 && size.height > 0.0).then_some((size.width, size.height)),
                scale,
            )
        }
        #[cfg(target_os = "windows")]
        unsafe {
            use windows::Win32::Graphics::Gdi::{
                GetDC, GetDeviceCaps, ReleaseDC, HORZSIZE, LOGPIXELSX, VERTSIZE,
            };
            let dc = GetDC(None);
            let mm = (
                GetDeviceCaps(Some(dc), HORZSIZE) as f64,
                GetDeviceCaps(Some(dc), VERTSIZE) as f64,
            );
            let dpi = GetDeviceCaps(Some(dc), LOGPIXELSX) as f64;
            ReleaseDC(None, dc);
            (
                (mm.0 > 0.0 && mm.1 > 0.0).then_some(mm),
                if dpi > 0.0 { dpi / 96.0 } else { 1.0 },
            )
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            (None, 1.0)
        }
    })
}

/// Physical size of the main display in millimetres, when the OS knows it.
pub fn physical_size() -> Option<(f64, f64)> {
    display_metrics().0
}

/// Desktop scale factor (1.0 = 96 DPI / non-Retina).
pub fn display_scale() -> f64 {
    display_metrics().1
}

/// Physical size of the primary output from `xrandr`, scaled to the whole
/// root window when several monitors share it.
#[cfg(target_os = "linux")]
fn xrandr_primary_mm(root: (f64, f64)) -> Option<(f64, f64)> {
    let output = std::process::Command::new("xrandr")
        .arg("--query")
        .output()
        .ok()?;
    parse_xrandr_mm(&String::from_utf8_lossy(&output.stdout), root)
}

#[cfg(target_os = "linux")]
fn parse_xrandr_mm(text: &str, root: (f64, f64)) -> Option<(f64, f64)> {
    let line = text
        .lines()
        .find(|line| line.contains(" connected primary"))
        .or_else(|| text.lines().find(|line| line.contains(" connected")))?;
    let words: Vec<&str> = line.split_whitespace().collect();
    let mm = |word: &str| word.strip_suffix("mm")?.parse::<f64>().ok();
    let (w, h) = words
        .windows(3)
        .find_map(|window| (window[1] == "x").then(|| Some((mm(window[0])?, mm(window[2])?))).flatten())?;
    let mode = words.iter().find_map(|word| {
        let (size, _) = word.split_once('+')?;
        let (x, y) = size.split_once('x')?;
        Some((x.parse::<f64>().ok()?, y.parse::<f64>().ok()?))
    })?;
    (w > 0.0 && h > 0.0).then(|| (w * root.0 / mode.0, h * root.1 / mode.1))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn xrandr_physical_size_skips_rotation_words() {
    let text = "Screen 0: minimum 320 x 200\neDP-1 connected primary 1920x1200+0+0 (normal left inverted right x axis y axis) 301mm x 188mm\n";
    assert_eq!(parse_xrandr_mm(text, (1920.0, 1200.0)), Some((301.0, 188.0)));
    assert_eq!(parse_xrandr_mm(text, (3840.0, 1200.0)), Some((602.0, 188.0)));
}
