//! X11 pointer grab used while control is on another computer.
//!
//! The evdev grab already swallows physical mouse and keyboard events, but
//! touchpads are interpreted by the compositor's libinput (taps, two-finger
//! scrolling, acceleration). An active pointer grab with an invisible cursor
//! hides the host cursor, keeps those synthesized events away from host
//! applications, and reports them here as relative motion around an anchor.

use std::{
    sync::{mpsc, Mutex, OnceLock},
    time::Duration,
};
use x11::xlib;

pub enum Event {
    Motion(f64, f64),
    Wheel(i64, i64),
    Button(rdev::Button, bool),
}

enum Command {
    Grab(i32, i32),
    Release(Option<(i32, i32)>),
}

type Sink = Box<dyn Fn(Event) + Send>;

struct Grabber {
    commands: mpsc::Sender<Command>,
}

static GRABBER: OnceLock<Option<Mutex<Grabber>>> = OnceLock::new();
static SINK: Mutex<Option<Sink>> = Mutex::new(None);

pub fn set_sink(sink: Option<Sink>) {
    let start = sink.is_some();
    *SINK.lock().unwrap() = sink;
    if start {
        // Open the X connection up front so the first crossing is instant.
        let _ = grabber();
    }
}

fn grabber() -> Option<&'static Mutex<Grabber>> {
    GRABBER
        .get_or_init(|| {
            let (commands, receiver) = mpsc::channel();
            let (ready, started) = mpsc::channel();
            std::thread::Builder::new()
                .name("precy-x11-pointer".into())
                .spawn(move || run(receiver, ready))
                .ok()?;
            started
                .recv_timeout(Duration::from_secs(2))
                .ok()
                .filter(|ok| *ok)
                .map(|_| Mutex::new(Grabber { commands }))
        })
        .as_ref()
}

/// Hide the host cursor at `anchor` and capture pointer-derived input.
pub fn grab(anchor: (f64, f64)) -> bool {
    grabber().is_some_and(|grabber| {
        grabber
            .lock()
            .unwrap()
            .commands
            .send(Command::Grab(anchor.0 as i32, anchor.1 as i32))
            .is_ok()
    })
}

/// End the grab and place the visible cursor at `position`.
pub fn release(position: Option<(f64, f64)>) -> bool {
    grabber().is_some_and(|grabber| {
        grabber
            .lock()
            .unwrap()
            .commands
            .send(Command::Release(
                position.map(|(x, y)| (x.round() as i32, y.round() as i32)),
            ))
            .is_ok()
    })
}

fn deliver(event: Event) {
    if let Some(sink) = SINK.lock().unwrap().as_ref() {
        sink(event);
    }
}

fn run(commands: mpsc::Receiver<Command>, ready: mpsc::Sender<bool>) {
    unsafe {
        let display = xlib::XOpenDisplay(std::ptr::null());
        if display.is_null() {
            let _ = ready.send(false);
            return;
        }
        let root = xlib::XDefaultRootWindow(display);
        let empty = [0_i8; 8];
        let bitmap = xlib::XCreateBitmapFromData(display, root, empty.as_ptr(), 1, 1);
        let mut color: xlib::XColor = std::mem::zeroed();
        let blank = xlib::XCreatePixmapCursor(display, bitmap, bitmap, &mut color, &mut color, 0, 0);
        xlib::XFreePixmap(display, bitmap);
        let _ = ready.send(true);
        let fd = xlib::XConnectionNumber(display);
        let mut wanted: Option<(i32, i32)> = None;
        let mut grabbed = false;
        let mut last = (0, 0);
        let mut settling: Option<std::time::Instant> = None;
        loop {
            let command = if wanted.is_some() {
                match commands.try_recv() {
                    Ok(command) => Some(command),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            } else {
                match commands.recv() {
                    Ok(command) => Some(command),
                    Err(_) => break,
                }
            };
            match command {
                Some(Command::Grab(x, y)) => {
                    wanted = Some((x, y));
                    xlib::XWarpPointer(display, 0, root, 0, 0, 0, 0, x, y);
                    last = (x, y);
                    settling = Some(std::time::Instant::now() + Duration::from_millis(40));
                    grabbed = false;
                }
                Some(Command::Release(position)) => {
                    if grabbed {
                        xlib::XUngrabPointer(display, xlib::CurrentTime);
                    }
                    grabbed = false;
                    wanted = None;
                    if let Some((x, y)) = position {
                        xlib::XWarpPointer(display, 0, root, 0, 0, 0, 0, x, y);
                    }
                    xlib::XFlush(display);
                    // Drop anything queued for the old grab.
                    while xlib::XPending(display) > 0 {
                        let mut event: xlib::XEvent = std::mem::zeroed();
                        xlib::XNextEvent(display, &mut event);
                    }
                    continue;
                }
                None => {}
            }
            let Some(anchor) = wanted else { continue };
            if !grabbed {
                let mask = (xlib::PointerMotionMask | xlib::ButtonPressMask | xlib::ButtonReleaseMask)
                    as u32;
                grabbed = xlib::XGrabPointer(
                    display,
                    root,
                    xlib::False,
                    mask,
                    xlib::GrabModeAsync,
                    xlib::GrabModeAsync,
                    0,
                    blank,
                    xlib::CurrentTime,
                ) == xlib::GrabSuccess;
                xlib::XFlush(display);
            }
            let mut poll = libc_poll(fd, if grabbed { 2 } else { 10 });
            while poll || xlib::XPending(display) > 0 {
                poll = false;
                if xlib::XPending(display) == 0 {
                    break;
                }
                let mut event: xlib::XEvent = std::mem::zeroed();
                xlib::XNextEvent(display, &mut event);
                match event.get_type() {
                    xlib::MotionNotify => {
                        let motion = event.motion;
                        let position = (motion.x_root, motion.y_root);
                        if let Some(deadline) = settling {
                            // Ignore motion generated before our anchor warp.
                            if position == anchor || std::time::Instant::now() >= deadline {
                                settling = None;
                                last = position;
                            }
                            continue;
                        }
                        let delta = (position.0 - last.0, position.1 - last.1);
                        last = position;
                        if delta != (0, 0) {
                            deliver(Event::Motion(delta.0 as f64, delta.1 as f64));
                        }
                        if (position.0 - anchor.0).abs() > 120 || (position.1 - anchor.1).abs() > 120 {
                            xlib::XWarpPointer(display, 0, root, 0, 0, 0, 0, anchor.0, anchor.1);
                            xlib::XFlush(display);
                            settling = Some(std::time::Instant::now() + Duration::from_millis(40));
                        }
                    }
                    kind @ (xlib::ButtonPress | xlib::ButtonRelease) => {
                        let pressed = kind == xlib::ButtonPress;
                        match event.button.button {
                            1 => deliver(Event::Button(rdev::Button::Left, pressed)),
                            2 => deliver(Event::Button(rdev::Button::Middle, pressed)),
                            3 => deliver(Event::Button(rdev::Button::Right, pressed)),
                            4 if pressed => deliver(Event::Wheel(0, 1)),
                            5 if pressed => deliver(Event::Wheel(0, -1)),
                            6 if pressed => deliver(Event::Wheel(-1, 0)),
                            7 if pressed => deliver(Event::Wheel(1, 0)),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        if grabbed {
            xlib::XUngrabPointer(display, xlib::CurrentTime);
        }
        xlib::XFreeCursor(display, blank);
        xlib::XCloseDisplay(display);
    }
}

fn libc_poll(fd: i32, timeout_ms: i32) -> bool {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    extern "C" {
        fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
    }
    let mut entry = PollFd {
        fd,
        events: 1,
        revents: 0,
    };
    unsafe { poll(&mut entry, 1, timeout_ms) > 0 }
}
