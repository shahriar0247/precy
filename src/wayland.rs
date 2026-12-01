use super::Host;
use ashpd::desktop::input_capture::{
    ActivatedBarrier, Barrier, Capabilities, CreateSessionOptions, InputCapture, ReleaseOptions,
};
use futures_util::StreamExt;
use rdev::{Button, EventType};
use reis::{
    ei,
    event::{DeviceCapability, EiEvent},
};
use std::{
    num::NonZeroU32,
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

static PERMISSION: Mutex<String> = Mutex::new(String::new());
pub(super) fn permission_status() -> String {
    let status = PERMISSION.lock().unwrap().clone();
    if status.is_empty() {
        "not requested".into()
    } else {
        status
    }
}
pub(super) fn capture(
    host: Arc<Mutex<Host>>,
    stop: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error>> {
    *PERMISSION.lock().unwrap() = "permission requested".into();
    let result: Result<(), Box<dyn std::error::Error>> =
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error>)
            .and_then(|runtime| runtime.block_on(run(host, stop)));
    *PERMISSION.lock().unwrap() = match &result {
        Ok(()) => "session closed".into(),
        Err(error) => format!("unavailable: {error}"),
    };
    result
}

async fn run(
    host: Arc<Mutex<Host>>,
    stop: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error>> {
    // A portal connection must not outlive the Tokio runtime driving it.
    // ashpd's global connection cache is unsuitable for restartable workers.
    let connection = tokio::select! {result=ashpd::zbus::Connection::session()=>result?,_=stopped(&stop)=>return Ok(())};
    let portal = tokio::select! {result=InputCapture::with_connection(connection)=>result?,_=stopped(&stop)=>return Ok(())};
    let options = CreateSessionOptions::default()
        .set_capabilities(Capabilities::KEYBOARD | Capabilities::POINTER);
    let (session, _) = tokio::select! {
        result = portal.create_session(None, options) => result?,
        _ = stopped(&stop) => return Ok(()),
    };
    let session_path: String = serde_json::from_value(serde_json::to_value(&session)?)?;
    let capture = async {
        let zones = portal
            .zones(&session, Default::default())
            .await?
            .response()?;
        let region = zones
            .regions()
            .iter()
            .find(|r| r.x_offset() == 0 && r.y_offset() == 0)
            .ok_or("The portal did not report a screen at the desktop origin")?;
        let width = region.width() as i32;
        let height = region.height() as i32;
        // Keep all outer edges available while the user rearranges clients.
        // Host::handle checks each activation against the current layout.
        let (w, h) = host.lock().unwrap().size;
        let (scale_x, scale_y) = (width as f64 / w, height as f64 / h);
        let barriers = [
            (0, 0, 0, height - 1),
            (width, 0, width, height - 1),
            (0, 0, width - 1, 0),
            (0, height, width - 1, height),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, edge)| Barrier::new(NonZeroU32::new(index as u32 + 1).unwrap(), edge))
        .collect::<Vec<_>>();
        let response = portal
            .set_pointer_barriers(&session, &barriers, zones.zone_set(), Default::default())
            .await?
            .response()?;
        if response.failed_barriers().len() == barriers.len() {
            return Err("The compositor rejected all monitor edges".into());
        }
        let fd = portal.connect_to_eis(&session, Default::default()).await?;
        let context = ei::Context::new(UnixStream::from(fd))?;
        let (_, mut events) = context
            .handshake_tokio("Precy", ei::handshake::ContextType::Receiver)
            .await?;
        let mut activations = std::pin::pin!(portal.receive_activated().await?);
        let mut deactivations = std::pin::pin!(portal.receive_deactivated().await?);
        let mut disabled = std::pin::pin!(portal.receive_disabled().await?);
        portal.enable(&session, Default::default()).await?;
        *PERMISSION.lock().unwrap() = "granted; edge capture enabled".into();
        crate::diagnostics::event("capture.enabled", serde_json::json!({"backend": "wayland"}));
        eprintln!("Precy: Wayland input capture enabled");
        let mut activation = None;
        let mut timer = tokio::time::interval(Duration::from_millis(15));
        loop {
            tokio::select! {
                signal = disabled.next() => {
                    let signal = signal.ok_or("Input capture signal stream closed")?;
                    if signal.session_handle() == session_path.as_str() {
                        return Err("The desktop ended input capture. Use Input permissions to restart it.".into());
                    }
                }
                signal = activations.next() => {
                    let signal = signal.ok_or("Input capture signal stream closed")?;
                    if signal.session_handle() != session_path.as_str() { continue; }
                    activation = signal.activation_id();
                    let mut h = host.lock().unwrap();
                    h.release_position = None;
                    if let Some((x,y)) = signal.cursor_position() {
                        let side = match signal.barrier_id() {
                            Some(ActivatedBarrier::Barrier(id)) => id.get() % 4,
                            _ => barriers.iter().find(|barrier| {
                                let (x1,y1,x2,y2) = barrier.position().as_tuple();
                                x >= x1 as f32 - 1.0 && x <= x2 as f32 + 1.0
                                    && y >= y1 as f32 - 1.0 && y <= y2 as f32 + 1.0
                            }).map(|barrier| barrier.barrier_id().get() % 4).unwrap_or(0),
                        };
                        let (w,hgt) = h.size;
                        let (x,y) = (x as f64/scale_x,y as f64/scale_y);
                        let (x,y,delta) = match side {
                            1 => (0.0, y, (-1.0,0.0)),
                            2 => (w-1.0, y, (1.0,0.0)),
                            3 => (x, 0.0, (0.0,-1.0)),
                            0 => (x,hgt-1.0,(0.0,1.0)),
                            _ => (x,hgt-1.0,(0.0,1.0)),
                        };
                        h.handle(EventType::MouseMove { x,y }, Some(delta));
                        if h.active.is_none() {
                            h.release_position = Some((x - delta.0, y - delta.1));
                        }
                    }
                }
                signal = deactivations.next() => {
                    let signal = signal.ok_or("Input release signal stream closed")?;
                    if signal.session_handle() == session_path.as_str() {
                        activation = None;
                        host.lock().unwrap().leave();
                    }
                }
                event = events.next() => {
                    let event = event.ok_or("Input capture stream closed")??;
                    if let EiEvent::SeatAdded(event) = event {
                        event.seat.bind_capabilities(DeviceCapability::Pointer | DeviceCapability::Keyboard
                            | DeviceCapability::Button | DeviceCapability::Scroll);
                        context.flush()?;
                    } else if activation.is_some() {
                        let mut h = host.lock().unwrap();
                        if h.active.is_some() {
                            let (input,delta) = match event {
                                EiEvent::PointerMotion(e) => (EventType::MouseMove { x: 0.0, y: 0.0 }, (e.dx as f64 / scale_x,e.dy as f64 / scale_y)),
                                EiEvent::KeyboardKey(e) => {
                                    let key = rdev::x11_key(e.key + 8);
                                    let event = if e.state == ei::keyboard::KeyState::Press { EventType::KeyPress(key) } else { EventType::KeyRelease(key) };
                                    (event,(0.0,0.0))
                                }
                                EiEvent::Button(e) => {
                                    let button = match e.button { 272 => Button::Left, 273 => Button::Right, 274 => Button::Middle, _ => continue };
                                    let event = if e.state == ei::button::ButtonState::Press { EventType::ButtonPress(button) } else { EventType::ButtonRelease(button) };
                                    (event,(0.0,0.0))
                                }
                                EiEvent::ScrollDiscrete(e) => (EventType::Wheel {
                                    delta_x: (e.discrete_dx/120) as i64, delta_y: (-e.discrete_dy/120) as i64 }, (0.0,0.0)),
                                _ => continue,
                            };
                            h.handle(input, Some(delta));
                        }
                    }
                }
                _ = timer.tick() => {},
            }
            if let Some(id) = activation {
                let (active, position) = {
                    let mut h = host.lock().unwrap();
                    (h.active.is_some(), h.release_position.take())
                };
                if !active {
                    let options = ReleaseOptions::default()
                        .set_activation_id(id)
                        .set_cursor_position(position.map(|(x, y)| (x * scale_x, y * scale_y)));
                    portal.release(&session, options).await?;
                    activation = None;
                }
            }
        }
    };
    let result = tokio::select! {
        result = capture => result,
        _ = stopped(&stop) => Ok(()),
    };
    let _ = tokio::time::timeout(Duration::from_millis(500), session.close()).await;
    result
}

async fn stopped(stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
