//! Owned, cancellable portal/EIS session. No synchronous permission wait on the
//! UDP receiver thread, and no environment-wide injection socket overrides.
use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use futures_util::StreamExt;
use rdev::{Button, EventType, Key};
use reis::{
    ei,
    event::{Device, DeviceCapability, EiEvent},
};
use std::{
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

pub static READY: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<String> = Mutex::new(String::new());
static BOUNDS: Mutex<Option<crate::platform::InputBounds>> = Mutex::new(None);
pub fn input_bounds() -> Option<crate::platform::InputBounds> {
    *BOUNDS.lock().unwrap()
}
fn status(message: &str) {
    *STATUS.lock().unwrap() = message.into();
}
pub fn permission_status() -> String {
    let message = STATUS.lock().unwrap().clone();
    if message.is_empty() {
        "Wayland input permissions are requested when starting a session.".into()
    } else {
        message
    }
}
type Action = (EventType, mpsc::SyncSender<Result<(), String>>);
pub struct Injector {
    sender: mpsc::SyncSender<Action>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Injector {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel(32);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        READY.store(false, Ordering::Release);
        *BOUNDS.lock().unwrap() = None;
        status("Wayland control permission requested. Respond to the desktop prompt.");
        let worker = thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())
                .and_then(|runtime| runtime.block_on(run(stopping, receiver)));
            READY.store(false, Ordering::Release);
            *BOUNDS.lock().unwrap() = None;
            if let Err(error) = result {
                status(&format!("Wayland input unavailable: {error}. Restart the client to request access again."));
                crate::diagnostics::event("injection.portal_failed", serde_json::json!({}));
            } else {
                status("Wayland control session closed.");
            }
        });
        Self {
            sender,
            stop,
            worker: Some(worker),
        }
    }
    pub fn apply(&self, event: EventType) -> Result<(), String> {
        if !READY.load(Ordering::Acquire) {
            return Err(permission_status());
        }
        let (reply, result) = mpsc::sync_channel(1);
        self.sender
            .try_send((event, reply))
            .map_err(|_| "Wayland input queue unavailable")?;
        result
            .recv_timeout(Duration::from_millis(200))
            .map_err(|_| "Wayland input acknowledgment timed out")?
    }
}
impl Drop for Injector {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
async fn stopped(stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
async fn run(stop: Arc<AtomicBool>, actions: mpsc::Receiver<Action>) -> Result<(), String> {
    let connection = tokio::select! {result=ashpd::zbus::Connection::session()=>result.map_err(|error|error.to_string())?,_=stopped(&stop)=>return Ok(())};
    let portal = tokio::select! {
        result=RemoteDesktop::with_connection(connection)=>result.map_err(|error|error.to_string())?,
        _=stopped(&stop)=>return Ok(()),
    };
    let session = tokio::select! {
        result=portal.create_session(Default::default())=>result.map_err(|error|error.to_string())?,
        _=stopped(&stop)=>return Ok(()),
    };
    let activity = async {
        portal
            .select_devices(
                &session,
                SelectDevicesOptions::default()
                    .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER),
            )
            .await
            .map_err(|error| error.to_string())?
            .response()
            .map_err(|error| error.to_string())?;
        portal
            .start(&session, None, Default::default())
            .await
            .map_err(|error| error.to_string())?
            .response()
            .map_err(|error| error.to_string())?;
        let fd = portal
            .connect_to_eis(&session, Default::default())
            .await
            .map_err(|error| error.to_string())?;
        let context = ei::Context::new(UnixStream::from(fd)).map_err(|error| error.to_string())?;
        let (_, mut events) = context
            .handshake_tokio("Precy", ei::handshake::ContextType::Sender)
            .await
            .map_err(|error| error.to_string())?;
        let mut devices: Vec<Device> = Vec::new();
        let mut serial = 0;
        let mut sequence: u32 = 0;
        let mut timer = tokio::time::interval(Duration::from_millis(1));
        loop {
            tokio::select! {
                event=events.next()=> {
                    match event.ok_or("Wayland input stream ended")?.map_err(|error|error.to_string())? {
                        EiEvent::SeatAdded(event)=>event.seat.bind_capabilities(DeviceCapability::Keyboard|DeviceCapability::PointerAbsolute|DeviceCapability::Button|DeviceCapability::Scroll),
                        EiEvent::DeviceResumed(event)=>{
                            serial=event.serial;
                            event.device.device().start_emulating(serial,sequence);
                            sequence=sequence.wrapping_add(1);
                            if !devices.contains(&event.device){devices.push(event.device);}
                        },
                        EiEvent::DevicePaused(event)=>{serial=event.serial;devices.retain(|device|device!=&event.device);},
                        EiEvent::DeviceRemoved(event)=>devices.retain(|device|device!=&event.device),
                        EiEvent::KeyboardModifiers(event)=>serial=event.serial,
                        EiEvent::Disconnected(_)=>return Err("Desktop revoked the input connection".into()),
                        _=>{},
                    }
                    context.flush().map_err(|error|error.to_string())?;
                    let ready=devices.iter().any(|device|device.interface::<ei::Keyboard>().is_some())
                        && devices.iter().any(|device|device.interface::<ei::PointerAbsolute>().is_some())
                        && devices.iter().any(|device|device.interface::<ei::Button>().is_some());
                    let rectangles:Vec<_>=devices.iter().flat_map(|device|device.regions()).map(|region|(region.x.min(i32::MAX as u32) as i32,region.y.min(i32::MAX as u32) as i32,region.width,region.height)).collect();
                    *BOUNDS.lock().unwrap()=crate::platform::bounds_union(&rectangles);
                    if READY.swap(ready,Ordering::AcqRel)!=ready {
                        status(if ready {"Wayland keyboard and pointer control granted."} else {"Wayland input devices paused or unavailable."});
                        crate::diagnostics::event("injection.portal_ready",serde_json::json!({"ready":ready}));
                    }
                },
                _=timer.tick()=>{
                    for _ in 0..32 {
                        let Ok((event,reply))=actions.try_recv() else {break;};
                        let now=rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
                        let result=emit(&devices,event,serial,now.tv_sec as u64*1_000_000+now.tv_nsec as u64/1000)
                            .and_then(|_|context.flush().map_err(|error|error.to_string()));
                        let _=reply.send(result);
                    }
                },
            }
        }
    };
    let result = tokio::select! { result=activity=>result, _=stopped(&stop)=>Ok(()) };
    READY.store(false, Ordering::Release);
    let _ = tokio::time::timeout(Duration::from_millis(500), session.close()).await;
    result
}

fn emit(devices: &[Device], event: EventType, serial: u32, time: u64) -> Result<(), String> {
    for device in devices {
        let emitted = match event {
            EventType::MouseMove { x, y } => {
                if !device.regions().is_empty()
                    && !device.regions().iter().any(|region| {
                        x >= region.x as f64
                            && y >= region.y as f64
                            && x < (region.x as f64 + region.width as f64)
                            && y < (region.y as f64 + region.height as f64)
                    })
                {
                    continue;
                }
                if let Some(pointer) = device.interface::<ei::PointerAbsolute>() {
                    pointer.motion_absolute(x as f32, y as f32);
                    true
                } else {
                    false
                }
            }
            EventType::ButtonPress(button) | EventType::ButtonRelease(button) => {
                if let Some(pointer) = device.interface::<ei::Button>() {
                    let button = match button {
                        Button::Left => 272,
                        Button::Right => 273,
                        Button::Middle => 274,
                        _ => return Err("Unsupported Wayland mouse button".into()),
                    };
                    pointer.button(
                        button,
                        if matches!(event, EventType::ButtonPress(_)) {
                            ei::button::ButtonState::Press
                        } else {
                            ei::button::ButtonState::Released
                        },
                    );
                    true
                } else {
                    false
                }
            }
            EventType::Wheel { delta_x, delta_y } => {
                if let Some(scroll) = device.interface::<ei::Scroll>() {
                    scroll.scroll_discrete(
                        delta_x.clamp(-120, 120) as i32 * 120,
                        -delta_y.clamp(-120, 120) as i32 * 120,
                    );
                    true
                } else {
                    false
                }
            }
            EventType::KeyPress(key) | EventType::KeyRelease(key) => {
                if let Some(keyboard) = device.interface::<ei::Keyboard>() {
                    let key = match key {
                        Key::Unknown(0x10000) => 123,
                        Key::Unknown(0x10001) => 122,
                        Key::Unknown(0x10002) => 233,
                        Key::Unknown(0x10003) => 232,
                        Key::Unknown(0x10007) => 121,
                        Key::Unknown(0x10010) => 172,
                        Key::Unknown(0x10011) => 171,
                        Key::Unknown(0x10012) => 173,
                        Key::Unknown(_) => return Err("This key has no Wayland mapping".into()),
                        _ => rdev::x11_keycode(key)
                            .filter(|code| *code >= 8)
                            .ok_or("Unsupported Wayland key")?,
                    };
                    keyboard.key(
                        key - 8,
                        if matches!(event, EventType::KeyPress(_)) {
                            ei::keyboard::KeyState::Press
                        } else {
                            ei::keyboard::KeyState::Released
                        },
                    );
                    true
                } else {
                    false
                }
            }
        };
        if emitted {
            device.device().frame(serial, time);
            return Ok(());
        }
    }
    Err("The desktop did not provide the required input capability".into())
}
