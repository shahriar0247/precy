use crate::linux::common::Display;
use crate::linux::keyboard::Keyboard;
use crate::rdev::{Button, Event, EventType, GrabError, Key, KeyboardState};
use epoll::ControlOptions::{EPOLL_CTL_ADD, EPOLL_CTL_DEL};
use evdev_rs::{
    enums::{EventCode, EV_KEY, EV_REL},
    Device, InputEvent, UInputDevice,
};
use inotify::{Inotify, WatchMask};
use std::ffi::{OsStr, OsString};
use std::fs::{read_dir, File};
use std::io;
use std::os::unix::{
    ffi::OsStrExt,
    fs::FileTypeExt,
    io::{AsRawFd, IntoRawFd, RawFd},
};
use std::path::Path;
use std::time::SystemTime;

// TODO The x, y coordinates are currently wrong !! Is there mouse acceleration
// to take into account ??

macro_rules! convert_keys {
    ($($ev_key:ident, $rdev_key:ident),*) => {
        //TODO: make const when rust lang issue #49146 is fixed
        #[allow(unreachable_patterns)]
        fn evdev_key_to_rdev_key(key: &EV_KEY) -> Option<Key> {
            match key {
                $(
                    EV_KEY::$ev_key => Some(Key::$rdev_key),
                )*
                EV_KEY::KEY_MUTE | EV_KEY::KEY_VOLUMEDOWN | EV_KEY::KEY_VOLUMEUP
                | EV_KEY::KEY_PLAYPAUSE | EV_KEY::KEY_NEXTSONG | EV_KEY::KEY_PREVIOUSSONG
                | EV_KEY::KEY_BRIGHTNESSDOWN | EV_KEY::KEY_BRIGHTNESSUP => {
                    Some(Key::Unknown(key.clone() as u32 + 8))
                }
                _ => None,
            }
        }

        // //TODO: make const when rust lang issue #49146 is fixed
        // fn rdev_key_to_evdev_key(key: &Key) -> Option<EV_KEY> {
        //     match key {
        //         $(
        //             Key::$rdev_key => Some(EV_KEY::$ev_key),
        //         )*
        //         _ => None
        //     }
        // }
    };
}

macro_rules! convert_buttons {
    ($($ev_key:ident, $rdev_key:ident),*) => {
        //TODO: make const when rust lang issue #49146 is fixed
        fn evdev_key_to_rdev_button(key: &EV_KEY) -> Option<Button> {
            match key {
                $(
                    EV_KEY::$ev_key => Some(Button::$rdev_key),
                )*
                _ => None,
            }
        }

        // //TODO: make const when rust lang issue #49146 is fixed
        // fn rdev_button_to_evdev_key(event: &Button) -> Option<EV_KEY> {
        //     match event {
        //         $(
        //             Button::$rdev_key => Some(EV_KEY::$ev_key),
        //         )*
        //         _ => None
        //     }
        // }
    };
}

#[rustfmt::skip]
convert_buttons!(
    BTN_LEFT, Left,
    BTN_RIGHT, Right,
    BTN_MIDDLE, Middle
);

//TODO: IntlBackslash, kpDelete
#[rustfmt::skip]
convert_keys!(
    KEY_ESC, Escape,
    KEY_1, Num1,
    KEY_2, Num2,
    KEY_3, Num3,
    KEY_4, Num4,
    KEY_5, Num5,
    KEY_6, Num6,
    KEY_7, Num7,
    KEY_8, Num8,
    KEY_9, Num9,
    KEY_0, Num0,
    KEY_MINUS, Minus,
    KEY_EQUAL, Equal,
    KEY_BACKSPACE, Backspace,
    KEY_TAB, Tab,
    KEY_Q, KeyQ,
    KEY_W, KeyW,
    KEY_E, KeyE,
    KEY_R, KeyR,
    KEY_T, KeyT,
    KEY_Y, KeyY,
    KEY_U, KeyU,
    KEY_I, KeyI,
    KEY_O, KeyO,
    KEY_P, KeyP,
    KEY_LEFTBRACE, LeftBracket,
    KEY_RIGHTBRACE, RightBracket,
    KEY_ENTER, Return,
    KEY_LEFTCTRL, ControlLeft,
    KEY_A, KeyA,
    KEY_S, KeyS,
    KEY_D, KeyD,
    KEY_F, KeyF,
    KEY_G, KeyG,
    KEY_H, KeyH,
    KEY_J, KeyJ,
    KEY_K, KeyK,
    KEY_L, KeyL,
    KEY_SEMICOLON, SemiColon,
    KEY_APOSTROPHE, Quote,
    KEY_GRAVE, BackQuote,
    KEY_LEFTSHIFT, ShiftLeft,
    KEY_BACKSLASH, BackSlash,
    KEY_Z, KeyZ,
    KEY_X, KeyX,
    KEY_C, KeyC,
    KEY_V, KeyV,
    KEY_B, KeyB,
    KEY_N, KeyN,
    KEY_M, KeyM,
    KEY_COMMA, Comma,
    KEY_DOT, Dot,
    KEY_SLASH, Slash,
    KEY_RIGHTSHIFT, ShiftRight,
    KEY_KPASTERISK , KpMultiply,
    KEY_LEFTALT, Alt,
    KEY_SPACE, Space,
    KEY_CAPSLOCK, CapsLock,
    KEY_F1, F1,
    KEY_F2, F2,
    KEY_F3, F3,
    KEY_F4, F4,
    KEY_F5, F5,
    KEY_F6, F6,
    KEY_F7, F7,
    KEY_F8, F8,
    KEY_F9, F9,
    KEY_F10, F10,
    KEY_NUMLOCK, NumLock,
    KEY_SCROLLLOCK, ScrollLock,
    KEY_KP7, Kp7,
    KEY_KP8, Kp8,
    KEY_KP9, Kp9,
    KEY_KPMINUS, KpMinus,
    KEY_KP4, Kp4,
    KEY_KP5, Kp5,
    KEY_KP6, Kp6,
    KEY_KPPLUS, KpPlus,
    KEY_KP1, Kp1,
    KEY_KP2, Kp2,
    KEY_KP3, Kp3,
    KEY_KP0, Kp0,
    KEY_F11, F11,
    KEY_F12, F12,
    KEY_KPENTER, KpReturn,
    KEY_RIGHTCTRL, ControlRight,
    KEY_KPSLASH, KpDivide,
    KEY_RIGHTALT, AltGr,
    KEY_HOME , Home,
    KEY_UP, UpArrow,
    KEY_PAGEUP, PageUp,
    KEY_LEFT, LeftArrow,
    KEY_RIGHT, RightArrow,
    KEY_END, End,
    KEY_DOWN, DownArrow,
    KEY_PAGEDOWN, PageDown,
    KEY_INSERT, Insert,
    KEY_DELETE, Delete,
    KEY_PAUSE, Pause,
    KEY_LEFTMETA, MetaLeft,
    KEY_RIGHTMETA, MetaRight,
    KEY_PRINT, PrintScreen,
    // KpDelete behaves like normal Delete most of the time
    KEY_DELETE, KpDelete,
    // Linux doesn't have an IntlBackslash key
    KEY_BACKSLASH, IntlBackslash
);

fn evdev_event_to_rdev_event(
    event: &InputEvent,
    x: &mut f64,
    y: &mut f64,
    w: f64,
    h: f64,
) -> Option<EventType> {
    match &event.event_code {
        EventCode::EV_KEY(key) => {
            if let Some(button) = evdev_key_to_rdev_button(key) {
                // first check if pressed key is a mouse button
                match event.value {
                    0 => Some(EventType::ButtonRelease(button)),
                    _ => Some(EventType::ButtonPress(button)),
                }
            } else if let Some(key) = evdev_key_to_rdev_key(key) {
                // check if pressed key is a keyboard key
                match event.value {
                    0 => Some(EventType::KeyRelease(key)),
                    _ => Some(EventType::KeyPress(key)),
                }
            } else {
                // if neither mouse button nor keyboard key, return none
                None
            }
        }
        EventCode::EV_REL(mouse) => match mouse {
            EV_REL::REL_X => {
                let dx = event.value as f64;
                crate::GRAB_DELTA.with(|value| value.set((dx, 0.0)));
                *x += dx;
                if *x < 0.0 {
                    *x = 0.0;
                }
                if *x > w {
                    *x = w;
                }
                Some(EventType::MouseMove { x: *x, y: *y })
            }
            EV_REL::REL_Y => {
                let dy = event.value as f64;
                crate::GRAB_DELTA.with(|value| value.set((0.0, dy)));
                *y += dy;
                if *y < 0.0 {
                    *y = 0.0;
                }
                if *y > h {
                    *y = h;
                }
                Some(EventType::MouseMove { x: *x, y: *y })
            }
            EV_REL::REL_HWHEEL => Some(EventType::Wheel {
                delta_x: event.value.into(),
                delta_y: 0,
            }),
            EV_REL::REL_WHEEL => Some(EventType::Wheel {
                delta_x: 0,
                delta_y: event.value.into(),
            }),
            // Other EV_REL events cannot be represented by rdev
            _ => None,
        },
        // Other event_codes cannot be represented by rdev,
        // and some never will e.g. EV_SYN
        _ => None,
    }
}

// fn rdev_event_to_evdev_event(event: &EventType, time: &TimeVal) -> Option<InputEvent> {
//     match event {
//         EventType::KeyPress(key) => {
//             let key = rdev_key_to_evdev_key(&key)?;
//             Some(InputEvent::new(&time, &EventCode::EV_KEY(key), 1))
//         }
//         EventType::KeyRelease(key) => {
//             let key = rdev_key_to_evdev_key(&key)?;
//             Some(InputEvent::new(&time, &EventCode::EV_KEY(key), 0))
//         }
//         EventType::ButtonPress(button) => {
//             let button = rdev_button_to_evdev_key(&button)?;
//             Some(InputEvent::new(&time, &EventCode::EV_KEY(button), 1))
//         }
//         EventType::ButtonRelease(button) => {
//             let button = rdev_button_to_evdev_key(&button)?;
//             Some(InputEvent::new(&time, &EventCode::EV_KEY(button), 0))
//         }
//         EventType::MouseMove { x, y } => {
//             let (x, y) = (*x as i32, *y as i32);
//             //TODO allow both x and y movements simultaneously
//             if x != 0 {
//                 Some(InputEvent::new(&time, &EventCode::EV_REL(EV_REL::REL_X), x))
//             } else {
//                 Some(InputEvent::new(&time, &EventCode::EV_REL(EV_REL::REL_Y), y))
//             }
//         }
//         EventType::Wheel { delta_x, delta_y } => {
//             let (x, y) = (*delta_x as i32, *delta_y as i32);
//             //TODO allow both x and y movements simultaneously
//             if x != 0 {
//                 Some(InputEvent::new(
//                     &time,
//                     &EventCode::EV_REL(EV_REL::REL_HWHEEL),
//                     x,
//                 ))
//             } else {
//                 Some(InputEvent::new(
//                     &time,
//                     &EventCode::EV_REL(EV_REL::REL_WHEEL),
//                     y,
//                 ))
//             }
//         }
//     }
// }

pub fn grab<T>(callback: T) -> Result<(), GrabError>
where
    T: Fn(Event) -> Option<Event> + 'static,
{
    grab_while(callback, || true)
}

/// Pseudo key codes reported for multi-finger touchpad swipes:
/// `Key::Unknown(GESTURE_BASE + fingers * 10 + direction)` where direction is
/// 0 left, 1 right, 2 up, 3 down. A press is immediately followed by a release.
pub const GESTURE_BASE: u32 = 0x20000;

/// (original device node, uinput clone node) for every grabbed device.
static CLONES: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

pub fn grab_clones() -> Vec<(String, String)> {
    CLONES.lock().unwrap().clone()
}

fn register_clone(original: &Path, clone: &UInputDevice) {
    if let Some(node) = clone.devnode() {
        CLONES
            .lock()
            .unwrap()
            .push((original.to_string_lossy().into_owned(), node.to_owned()));
    }
}

/// Last known cursor position, refreshed off the input path so forwarding
/// a mouse frame never waits for an X server round trip.
struct PointerTracker {
    position: std::sync::Arc<std::sync::atomic::AtomicU64>,
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl PointerTracker {
    fn start() -> Self {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let position = std::sync::Arc::new(AtomicU64::new(u64::MAX));
        let alive = std::sync::Arc::new(AtomicBool::new(true));
        let (p, a) = (position.clone(), alive.clone());
        let _ = std::thread::Builder::new()
            .name("rdev-pointer".into())
            .spawn(move || {
                let Some(display) = Display::new() else { return };
                let (w, h) = display.get_size().unwrap_or((1920, 1080));
                while a.load(Ordering::Relaxed) {
                    // Poll rapidly only near a screen edge, where crossing
                    // decisions happen; elsewhere stay light so the X server
                    // is never busy answering us instead of moving the cursor.
                    let mut near = true;
                    if let Some((x, y)) = display.get_mouse_pos() {
                        p.store((x << 32) | (y & 0xffff_ffff), Ordering::Relaxed);
                        let margin = 160;
                        near = x < margin || y < margin || x + margin >= w || y + margin >= h;
                    }
                    std::thread::sleep(std::time::Duration::from_micros(if near { 700 } else { 2500 }));
                }
            });
        Self { position, alive }
    }

    fn get(&self) -> Option<(f64, f64)> {
        let value = self.position.load(std::sync::atomic::Ordering::Relaxed);
        (value != u64::MAX).then(|| ((value >> 32) as f64, (value & 0xffff_ffff) as f64))
    }
}

impl Drop for PointerTracker {
    fn drop(&mut self) {
        self.alive.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Frame {
    events: Vec<InputEvent>,
    motion: Vec<InputEvent>,
    wheel: Vec<InputEvent>,
    dx: i64,
    dy: i64,
    wheel_x: i64,
    wheel_y: i64,
    fingers: u8,
    touch: Option<(i32, i32)>,
    gesture_origin: Option<(i32, i32)>,
    gesture_fired: bool,
    range: (f64, f64),
}

fn key_code(event: &InputEvent) -> Option<&EV_KEY> {
    match &event.event_code {
        EventCode::EV_KEY(key) => Some(key),
        _ => None,
    }
}

pub fn grab_while<T>(callback: T, running: impl Fn() -> bool) -> Result<(), GrabError>
where
    T: Fn(Event) -> Option<Event> + 'static,
{
    let mut kb = Keyboard::new().ok_or(GrabError::KeyboardError)?;
    let display = Display::new().ok_or(GrabError::MissingDisplayError)?;
    display.get_size().ok_or(GrabError::MissingDisplayError)?;
    let tracker = PointerTracker::start();
    let mut frames: std::collections::HashMap<usize, Frame> = Default::default();
    let emit = |event_type: EventType, kb: &mut Keyboard| -> bool {
        let name = kb.add(&event_type);
        callback(Event {
            time: SystemTime::now(),
            name,
            event_type,
        })
        .is_some()
    };
    filter_map_events(
        |device: &Device, index, event| {
            let frame = frames.entry(index).or_insert_with(|| {
                let span = |code| {
                    device
                        .abs_info(&code)
                        .map(|info| (info.maximum - info.minimum).max(1) as f64)
                        .unwrap_or(1000.0)
                };
                Frame {
                    range: (
                        span(EventCode::EV_ABS(evdev_rs::enums::EV_ABS::ABS_X)),
                        span(EventCode::EV_ABS(evdev_rs::enums::EV_ABS::ABS_Y)),
                    ),
                    ..Default::default()
                }
            });
            match &event.event_code {
                EventCode::EV_REL(EV_REL::REL_X) => {
                    frame.dx += event.value as i64;
                    frame.motion.push(event);
                    Vec::new()
                }
                EventCode::EV_REL(EV_REL::REL_Y) => {
                    frame.dy += event.value as i64;
                    frame.motion.push(event);
                    Vec::new()
                }
                EventCode::EV_REL(EV_REL::REL_WHEEL) => {
                    frame.wheel_y += event.value as i64;
                    frame.wheel.push(event);
                    Vec::new()
                }
                EventCode::EV_REL(EV_REL::REL_HWHEEL) => {
                    frame.wheel_x += event.value as i64;
                    frame.wheel.push(event);
                    Vec::new()
                }
                EventCode::EV_REL(EV_REL::REL_WHEEL_HI_RES)
                | EventCode::EV_REL(EV_REL::REL_HWHEEL_HI_RES) => {
                    // High-resolution wheel steps travel with (and are decided
                    // together with) the legacy notches. Applications that use
                    // them would otherwise scroll the host while the pointer
                    // is on another computer.
                    frame.wheel.push(event);
                    Vec::new()
                }
                EventCode::EV_ABS(evdev_rs::enums::EV_ABS::ABS_X) => {
                    frame.touch = Some((event.value, frame.touch.map_or(0, |t| t.1)));
                    frame.events.push(event);
                    Vec::new()
                }
                EventCode::EV_ABS(evdev_rs::enums::EV_ABS::ABS_Y) => {
                    frame.touch = Some((frame.touch.map_or(0, |t| t.0), event.value));
                    frame.events.push(event);
                    Vec::new()
                }
                EventCode::EV_KEY(key)
                    if evdev_key_to_rdev_button(key).is_some()
                        || evdev_key_to_rdev_key(key).is_some() =>
                {
                    let mut x = 0.0;
                    let mut y = 0.0;
                    match evdev_event_to_rdev_event(&event, &mut x, &mut y, 1.0, 1.0) {
                        Some(event_type) if event.value == 2 => {
                            // Auto-repeat: forward only if the press was forwarded.
                            if emit(event_type, &mut kb) {
                                vec![event]
                            } else {
                                Vec::new()
                            }
                        }
                        Some(event_type) => {
                            if emit(event_type, &mut kb) {
                                vec![event]
                            } else {
                                Vec::new()
                            }
                        }
                        None => vec![event],
                    }
                }
                EventCode::EV_KEY(_) => {
                    if let Some(key) = key_code(&event) {
                        let fingers = match key {
                            EV_KEY::BTN_TOOL_TRIPLETAP => Some(3),
                            EV_KEY::BTN_TOOL_QUADTAP => Some(4),
                            EV_KEY::BTN_TOOL_QUINTTAP => Some(5),
                            _ => None,
                        };
                        if let Some(count) = fingers {
                            if event.value != 0 {
                                frame.fingers = count;
                                frame.gesture_origin = None;
                                frame.gesture_fired = false;
                            } else if frame.fingers == count {
                                frame.fingers = 0;
                            }
                        }
                    }
                    frame.events.push(event);
                    Vec::new()
                }
                EventCode::EV_SYN(evdev_rs::enums::EV_SYN::SYN_REPORT) => {
                    let mut out = Vec::new();
                    if frame.dx != 0 || frame.dy != 0 {
                        // Report the compositor's real (accelerated) cursor
                        // position. Edge detection must agree with what the
                        // user sees, not with a raw-count estimate.
                        let (x, y) = tracker
                            .get()
                            .or_else(|| {
                                display.get_mouse_pos().map(|(x, y)| (x as f64, y as f64))
                            })
                            .unwrap_or((0.0, 0.0));
                        crate::GRAB_DELTA.with(|value| {
                            value.set((frame.dx as f64, frame.dy as f64))
                        });
                        if emit(EventType::MouseMove { x, y }, &mut kb) {
                            out.append(&mut frame.motion);
                        }
                    }
                    if !frame.wheel.is_empty() {
                        let wheel = EventType::Wheel {
                            delta_x: frame.wheel_x,
                            delta_y: frame.wheel_y,
                        };
                        if emit(wheel, &mut kb) {
                            out.append(&mut frame.wheel);
                        }
                    }
                    if frame.fingers >= 3 {
                        if let Some(point) = frame.touch {
                            let origin = *frame.gesture_origin.get_or_insert(point);
                            let dx = (point.0 - origin.0) as f64 / frame.range.0;
                            let dy = (point.1 - origin.1) as f64 / frame.range.1;
                            if !frame.gesture_fired && (dx.abs() > 0.12 || dy.abs() > 0.12) {
                                frame.gesture_fired = true;
                                let direction = if dx.abs() >= dy.abs() {
                                    if dx < 0.0 { 0 } else { 1 }
                                } else if dy < 0.0 {
                                    2
                                } else {
                                    3
                                };
                                let key = Key::Unknown(
                                    GESTURE_BASE + frame.fingers.min(4) as u32 * 10 + direction,
                                );
                                emit(EventType::KeyPress(key), &mut kb);
                                emit(EventType::KeyRelease(key), &mut kb);
                            }
                        }
                    }
                    out.append(&mut frame.events);
                    frame.motion.clear();
                    frame.wheel.clear();
                    frame.dx = 0;
                    frame.dy = 0;
                    frame.wheel_x = 0;
                    frame.wheel_y = 0;
                    out.push(event);
                    out
                }
                _ => {
                    frame.events.push(event);
                    Vec::new()
                }
            }
        },
        running,
    )?;
    Ok(())
}

pub fn filter_map_events<F>(mut func: F, running: impl Fn() -> bool) -> io::Result<()>
where
    F: FnMut(&Device, usize, InputEvent) -> Vec<InputEvent>,
{
    let (epoll_fd, mut devices, mut output_devices) = setup_devices()?;
    let mut inotify = setup_inotify(epoll_fd, &devices)?;

    let mut grabbed = 0;
    for device in devices.iter_mut() {
        if device.grab(evdev_rs::GrabMode::Grab).is_ok() {
            grabbed += 1;
        }
    }
    if grabbed == 0 {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no input devices could be grabbed"));
    }

    let mut epoll_buffer = [epoll::Event::new(epoll::Events::empty(), 0); 8];
    let mut inotify_buffer = vec![0_u8; 4096];
    while running() {
        let num_events = match epoll::wait(epoll_fd, 100, &mut epoll_buffer) {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        'events: for event in &epoll_buffer[0..num_events] {
            if event.data == INOTIFY_DATA {
                for event in inotify.read_events(&mut inotify_buffer)? {
                    if add_device_to_epoll_from_inotify_event(
                        epoll_fd,
                        event,
                        &mut devices,
                        &mut output_devices,
                    )
                    .is_err()
                    {
                        // Not every node under /dev/input is an evdev device.
                    }
                }
            } else {
                let device_idx = event.data as usize;
                let Some(device) = devices.get(device_idx) else {
                    continue;
                };
                while device.has_event_pending() {
                    let (status, event) = match device.next_event(evdev_rs::ReadFlag::NORMAL) {
                        Ok(event) => event,
                        Err(error) if error.raw_os_error() == Some(libc::EAGAIN) => break,
                        Err(_) => {
                            if let Some(fd) = device.fd() {
                                let empty_event = epoll::Event::new(epoll::Events::empty(), 0);
                                let _ = epoll::ctl(
                                    epoll_fd,
                                    EPOLL_CTL_DEL,
                                    fd.into_raw_fd(),
                                    empty_event,
                                );
                            }
                            continue 'events;
                        }
                    };
                    if status == evdev_rs::ReadStatus::Sync {
                        // The kernel dropped events. Pass the resync through
                        // untouched so the compositor recovers its state.
                        if let Some(out_device) = output_devices.get(device_idx) {
                            let _ = out_device.write_event(&event);
                        }
                        continue;
                    }
                    for event in func(device, device_idx, event) {
                        if let Some(out_device) = output_devices.get(device_idx) {
                            let _ = out_device.write_event(&event);
                        }
                    }
                }
            }
        }
    }

    for device in devices.iter_mut() {
        device.grab(evdev_rs::GrabMode::Ungrab).ok();
    }
    CLONES.lock().unwrap().clear();

    epoll::close(epoll_fd)?;
    Ok(())
}

static DEV_PATH: &str = "/dev/input";

fn sys_name(node: &Path) -> Option<(bool, String)> {
    let event = node.file_name()?.to_str()?;
    let sys = Path::new("/sys/class/input").join(event).join("device");
    let real = std::fs::canonicalize(&sys).ok()?;
    let name = std::fs::read_to_string(sys.join("name")).ok()?;
    Some((
        real.starts_with("/sys/devices/virtual"),
        name.trim().to_owned(),
    ))
}

/// uinput copies made by an rdev grab (this process or an earlier session)
/// carry the same name as a physical device. Grabbing them would duplicate
/// or loop input.
fn is_virtual_clone(node: &Path) -> bool {
    let Some((true, name)) = sys_name(node) else {
        return false;
    };
    let Ok(entries) = read_dir(DEV_PATH) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path != node
            && matches!(sys_name(&path), Some((false, other)) if other == name)
    })
}
const INOTIFY_DATA: u64 = u64::max_value();
const EPOLLIN: epoll::Events = epoll::Events::EPOLLIN;

/// Whether to continue grabbing events or to stop
/// Used in `filter_map_events` (and others)
#[derive(Debug, Eq, PartialEq, Hash)]
#[allow(dead_code)]
pub enum GrabStatus {
    /// Stop grabbing
    Continue,
    /// ungrab events
    Stop,
}

fn get_device_files<T>(path: T) -> io::Result<Vec<(std::path::PathBuf, File)>>
where
    T: AsRef<Path>,
{
    let mut res = Vec::new();
    for entry in read_dir(path)? {
        let entry = entry?;
        // /dev/input files are character devices
        if !entry.file_type()?.is_char_device() {
            continue;
        }

        let path = entry.path();
        let file_name_bytes = match path.file_name() {
            Some(file_name) => file_name.as_bytes(),
            None => continue, // file_name was "..", should be impossible
        };
        // skip filenames matching "mouse.* or mice".
        // these files don't play nice with libevdev, not sure why
        // see: https://askubuntu.com/questions/1043832/difference-between-dev-input-mouse0-and-dev-input-mice
        if file_name_bytes == OsStr::new("mice").as_bytes()
            || file_name_bytes
                .get(0..=1)
                .map(|s| s == OsStr::new("js").as_bytes())
                .unwrap_or(false)
            || file_name_bytes
                .get(0..=4)
                .map(|s| s == OsStr::new("mouse").as_bytes())
                .unwrap_or(false)
        {
            continue;
        }
        if is_virtual_clone(&path) {
            continue;
        }
        let Ok(file) = File::open(&path) else { continue };
        res.push((path, file));
    }
    Ok(res)
}


fn inotify_devices() -> io::Result<Inotify> {
    let mut inotify = Inotify::init()?;
    inotify.add_watch(DEV_PATH, WatchMask::CREATE)?;
    Ok(inotify)
}

fn add_device_to_epoll_from_inotify_event(
    epoll_fd: RawFd,
    event: inotify::Event<&OsStr>,
    devices: &mut Vec<Device>,
    outputs: &mut Vec<UInputDevice>,
) -> io::Result<()> {
    let Some(name) = event.name else {
        return Ok(());
    };
    if !name.as_bytes().starts_with(b"event") {
        return Ok(());
    }
    let mut device_path = OsString::from(DEV_PATH);
    device_path.push(OsString::from("/"));
    device_path.push(name);
    // Our own uinput clones appear here too; never grab them.
    if outputs
        .iter()
        .any(|output| output.devnode().is_some_and(|node| OsStr::new(node) == device_path))
    {
        return Ok(());
    }
    if is_virtual_clone(Path::new(&device_path)) {
        return Ok(());
    }
    // udev applies permissions shortly after the node appears.
    let mut file = None;
    for _ in 0..20 {
        match File::open(&device_path) {
            Ok(opened) => {
                file = Some(opened);
                break;
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(25)),
        }
    }
    let file = file.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "device"))?;
    let fd = file.as_raw_fd();
    let mut device = Device::new_from_fd(file)?;
    let output = UInputDevice::create_from_device(&device)?;
    register_clone(Path::new(&device_path), &output);
    device.grab(evdev_rs::GrabMode::Grab)?;
    let event = epoll::Event::new(EPOLLIN, devices.len() as u64);
    devices.push(device);
    outputs.push(output);
    epoll::ctl(epoll_fd, EPOLL_CTL_ADD, fd, event)?;
    Ok(())
}

/// Returns tuple of epoll_fd, all devices, and uinput devices, where
/// uinputdevices is the same length as devices, and each uinput device is
/// a libevdev copy of its corresponding device.The epoll_fd is level-triggered
/// on any available data in the original devices.
fn setup_devices() -> io::Result<(RawFd, Vec<Device>, Vec<UInputDevice>)> {
    let device_files = get_device_files(DEV_PATH)?;
    let epoll_fd = epoll::create(true)?;
    CLONES.lock().unwrap().clear();
    let mut devices = Vec::new();
    let mut output_devices = Vec::new();
    for (path, file) in device_files {
        // A device can vanish between listing and opening (for example the
        // virtual clones of a session that is shutting down). Skip it rather
        // than failing the whole grab.
        // Take the raw fd before the Device owns the file. evdev_rs'
        // `Device::fd()` returns an owning File, so dropping it would close
        // the device fd (EBADF on the next read or epoll call).
        let fd = file.as_raw_fd();
        let Ok(device) = Device::new_from_fd(file) else { continue };
        let Ok(output) = UInputDevice::create_from_device(&device) else { continue };
        register_clone(&path, &output);
        let event = epoll::Event::new(EPOLLIN, devices.len() as u64);
        if epoll::ctl(epoll_fd, EPOLL_CTL_ADD, fd, event).is_err() {
            continue;
        }
        devices.push(device);
        output_devices.push(output);
    }
    Ok((epoll_fd, devices, output_devices))
}

/// Creates an inotify instance looking at /dev/input and adds it to an epoll instance.
/// Ensures devices isnt too long, which would make the epoll data ambigious.
fn setup_inotify(epoll_fd: RawFd, devices: &[Device]) -> io::Result<Inotify> {
    //Ensure there is space for inotify at last epoll index.
    if devices.len() as u64 >= INOTIFY_DATA {
        eprintln!("number of devices: {}", devices.len());
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "too many device files!",
        ));
    }
    // Set up inotify to listen for new devices being plugged in
    let inotify = inotify_devices()?;
    let epoll_event = epoll::Event::new(EPOLLIN, INOTIFY_DATA);
    epoll::ctl(epoll_fd, EPOLL_CTL_ADD, inotify.as_raw_fd(), epoll_event)?;
    Ok(inotify)
}
