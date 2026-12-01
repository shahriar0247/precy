//! Native capture/encode interface. Frame payloads never enter diagnostics.
pub fn check_portal_lifecycle() -> Result<serde_json::Value, String> {
    #[cfg(target_os = "linux")]
    {
        let mut sources = Vec::new();
        for _ in 0..3 {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?;
            let flags = runtime.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(3), async {
                    let connection = ashpd::zbus::Connection::session()
                        .await
                        .map_err(|error| error.to_string())?;
                    let portal =
                        ashpd::desktop::screencast::Screencast::with_connection(connection)
                            .await
                            .map_err(|error| error.to_string())?;
                    portal
                        .available_source_types()
                        .await
                        .map(|sources| sources.bits())
                        .map_err(|error| error.to_string())
                })
                .await
                .map_err(|_| "Portal lifecycle check timed out".to_string())?
            })?;
            sources.push(flags);
            drop(runtime);
        }
        return Ok(
            serde_json::json!({"passed":true,"independent_runtime_cycles":3,"source_capability_bits":sources,"permission_prompt":false}),
        );
    }
    #[cfg(not(target_os = "linux"))]
    Err("Desktop portal lifecycle checks apply to Linux only".into())
}
pub fn displays() -> Vec<serde_json::Value> {
    #[cfg(target_os = "macos")]
    {
        use core_graphics::display::CGDisplay;
        return CGDisplay::active_displays().unwrap_or_default().into_iter().filter_map(|id| {
            let display=CGDisplay::new(id);
            let mode=display.display_mode()?;
            let bounds=display.bounds();
            Some(serde_json::json!({"id":id,"primary":display.is_main(),"refresh_hz":mode.refresh_rate(),"width":mode.pixel_width(),"height":mode.pixel_height(),"logical_width":bounds.size.width as u32,"logical_height":bounds.size.height as u32,"x":bounds.origin.x as i32,"y":bounds.origin.y as i32}))
        }).collect();
    }
    #[cfg(target_os = "windows")]
    return crate::capture_windows::displays();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Vec::new()
}
#[cfg(not(target_os = "linux"))]
pub fn input_region(display_id: u32) -> Option<serde_json::Value> {
    let display = displays().into_iter().find(|display| {
        if display_id == 0 {
            display["primary"] == true
        } else {
            display["id"].as_u64() == Some(display_id as u64)
        }
    })?;
    region_for_rectangle((
        display["x"].as_i64()? as i32,
        display["y"].as_i64()? as i32,
        display["logical_width"].as_u64()? as u32,
        display["logical_height"].as_u64()? as u32,
    ))
}
fn region_for_rectangle((x, y, width, height): (i32, i32, u32, u32)) -> Option<serde_json::Value> {
    let bounds = crate::platform::input_bounds();
    let (x, y) = (x as i64 - bounds.x as i64, y as i64 - bounds.y as i64);
    if x < 0
        || y < 0
        || width == 0
        || height == 0
        || x + width as i64 > bounds.width as i64
        || y + height as i64 > bounds.height as i64
    {
        return None;
    }
    Some(serde_json::json!({"x":x,"y":y,"width":width,"height":height}))
}
pub fn capabilities() -> serde_json::Value {
    #[cfg(target_os = "linux")]
    {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Mutex, OnceLock,
        };
        static VALUE: OnceLock<Mutex<serde_json::Value>> = OnceLock::new();
        static CHECKING: AtomicBool = AtomicBool::new(false);
        static LAST: OnceLock<Mutex<std::time::Instant>> = OnceLock::new();
        let value = VALUE.get_or_init(|| Mutex::new(serde_json::json!({"state":"checking"})));
        let mut last = LAST
            .get_or_init(|| {
                Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(11))
            })
            .lock()
            .unwrap();
        if last.elapsed() >= std::time::Duration::from_secs(10)
            && !CHECKING.swap(true, Ordering::AcqRel)
        {
            *last = std::time::Instant::now();
            std::thread::spawn(move || {
                let result=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|error|error.to_string()).and_then(|runtime|runtime.block_on(async{
                    tokio::time::timeout(std::time::Duration::from_secs(2),async {
                        use ashpd::desktop::screencast::{Screencast,SourceType};
                        let connection=ashpd::zbus::Connection::session().await.map_err(|error|error.to_string())?;
                        let portal=Screencast::with_connection(connection).await.map_err(|error|error.to_string())?;
                        let sources=portal.available_source_types().await.map_err(|error|error.to_string())?;
                        Ok::<_,String>(serde_json::json!({"state":"checked","monitor":sources.contains(SourceType::MONITOR),"virtual_monitor":sources.contains(SourceType::VIRTUAL)}))
                    }).await.map_err(|_|"Desktop portal capability check timed out".to_string())?
                }));
                *value.lock().unwrap() = match result {
                    Ok(value) => value,
                    Err(error) => serde_json::json!({"state":"error","error":error}),
                };
                // Recheck after portal restarts; never retain a stale zero
                // capability result for the life of the desktop application.
                CHECKING.store(false, Ordering::Release);
            });
        }
        return value.lock().unwrap().clone();
    }
    #[cfg(target_os = "macos")]
    return serde_json::json!({"screen_recording":permission(false)});
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    serde_json::json!({"state":"checked_on_start"})
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod native {
    use std::ffi::{c_char, c_int, c_void, CStr};
    #[repr(C)]
    #[derive(Default)]
    struct NativeFrame {
        data: *const u8,
        length: usize,
        captured_us: u64,
        encoded_us: u64,
        keyframe: u32,
        width: u32,
        height: u32,
        display_id: u32,
        owner: *mut c_void,
    }
    extern "C" {
        #[cfg(target_os = "macos")]
        fn precy_capture_permission(request: c_int) -> c_int;
        #[cfg(target_os = "macos")]
        fn precy_capture_start_scaled(
            fps: u32,
            bitrate: u32,
            display: u32,
            width: u32,
            height: u32,
        ) -> *mut c_void;
        fn precy_capture_status(
            capture: *mut c_void,
            error: *mut c_char,
            capacity: usize,
            hardware: *mut c_int,
        ) -> c_int;
        fn precy_capture_take(capture: *mut c_void, frame: *mut NativeFrame) -> c_int;
        fn precy_capture_release(owner: *mut c_void);
        fn precy_capture_stop(capture: *mut c_void);
    }
    pub struct Handle(*mut c_void);
    #[cfg(target_os = "macos")]
    pub fn permission(request: bool) -> bool {
        unsafe { precy_capture_permission(request as c_int) != 0 }
    }
    // The native interface serializes lifecycle and protects its frame queue.
    unsafe impl Send for Handle {}
    pub struct Frame(NativeFrame);
    impl Handle {
        pub fn from_raw(handle: *mut c_void) -> Result<Self, String> {
            if handle.is_null() {
                Err("Cannot create native capture pipeline".into())
            } else {
                Ok(Self(handle))
            }
        }
        #[cfg(target_os = "macos")]
        pub fn start_scaled(
            fps: u32,
            bitrate: u32,
            display: u32,
            width: u32,
            height: u32,
        ) -> Result<Self, String> {
            Self::from_raw(unsafe {
                precy_capture_start_scaled(fps, bitrate, display, width, height)
            })
        }
        pub fn status(&self) -> Result<Option<bool>, String> {
            let mut message = [0i8; 512];
            let mut hardware = 0;
            let status = unsafe {
                precy_capture_status(self.0, message.as_mut_ptr(), message.len(), &mut hardware)
            };
            match status {
                -1 => Err(unsafe { CStr::from_ptr(message.as_ptr()) }
                    .to_string_lossy()
                    .into_owned()),
                0 => Ok(None),
                _ => Ok(Some(hardware != 0)),
            }
        }
        pub fn take(&self) -> Result<Option<Frame>, String> {
            let mut frame = NativeFrame::default();
            if unsafe { precy_capture_take(self.0, &mut frame) } == 0 {
                return Ok(None);
            }
            let frame = Frame(frame);
            if frame.0.data.is_null() || frame.0.length == 0 || frame.0.length > 8 * 1024 * 1024 {
                return Err("Invalid native video frame".into());
            }
            Ok(Some(frame))
        }
    }
    impl Frame {
        pub fn bytes(&self) -> &[u8] {
            unsafe { std::slice::from_raw_parts(self.0.data, self.0.length) }
        }
        pub fn metadata(&self) -> serde_json::Value {
            serde_json::json!({"captured_us":self.0.captured_us,"encode_us":self.0.encoded_us,"keyframe":self.0.keyframe!=0,"width":self.0.width,"height":self.0.height,"display_id":self.0.display_id})
        }
    }
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { precy_capture_stop(self.0) }
        }
    }
    impl Drop for Frame {
        fn drop(&mut self) {
            unsafe { precy_capture_release(self.0.owner) }
        }
    }
}
#[cfg(target_os = "macos")]
pub use native::permission;
#[cfg(target_os = "macos")]
pub use native::Handle as Capture;

#[cfg(target_os = "linux")]
mod linux {
    use super::native::{Frame, Handle};
    use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
    use std::{
        ffi::c_void,
        os::fd::{AsRawFd, OwnedFd},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        },
        thread,
        time::Duration,
    };
    extern "C" {
        fn precy_capture_start_pipewire(fps: u32, bitrate: u32, fd: i32, node: u32) -> *mut c_void;
    }
    struct Resources {
        native: Handle,
        _fd: OwnedFd,
        region: Option<(i32, i32, u32, u32)>,
    }
    pub struct Capture {
        handle: Arc<Mutex<Option<Resources>>>,
        error: Arc<Mutex<Option<String>>>,
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<()>>,
    }
    impl Capture {
        pub fn start(fps: u32, bitrate: u32, display: u32) -> Result<Self, String> {
            if display != 0 && display != u32::MAX {
                return Err("Select the Linux display through the desktop portal".into());
            }
            let handle = Arc::new(Mutex::new(None));
            let error = Arc::new(Mutex::new(None));
            let stop = Arc::new(AtomicBool::new(false));
            let (shared, failed, stopping) = (handle.clone(), error.clone(), stop.clone());
            let worker = thread::spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())
                    .and_then(|runtime| {
                        runtime.block_on(run(fps, bitrate, display == u32::MAX, &stopping, &shared))
                    });
                if let Err(error) = result {
                    *failed.lock().unwrap() = Some(error);
                }
            });
            Ok(Self {
                handle,
                error,
                stop,
                worker: Some(worker),
            })
        }
        pub fn status(&self) -> Result<Option<bool>, String> {
            if let Some(error) = self.error.lock().unwrap().clone() {
                return Err(error);
            }
            match &*self.handle.lock().unwrap() {
                Some(handle) => handle.native.status(),
                None => Ok(None),
            }
        }
        pub fn take(&self) -> Result<Option<Frame>, String> {
            match &*self.handle.lock().unwrap() {
                Some(handle) => handle.native.take(),
                None => Ok(None),
            }
        }
        pub fn input_region(&self) -> Option<serde_json::Value> {
            self.handle
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|resources| resources.region)
                .and_then(super::region_for_rectangle)
        }
    }
    impl Drop for Capture {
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
    async fn run(
        fps: u32,
        bitrate: u32,
        virtual_display: bool,
        stop: &AtomicBool,
        shared: &Mutex<Option<Resources>>,
    ) -> Result<(), String> {
        let connection = tokio::select! {result=ashpd::zbus::Connection::session()=>result.map_err(|error|error.to_string())?,_=stopped(stop)=>return Ok(())};
        let portal = tokio::select! {result=Screencast::with_connection(connection)=>result.map_err(|error|error.to_string())?,_=stopped(stop)=>return Ok(())};
        let session = tokio::select! {result=portal.create_session(Default::default())=>result.map_err(|error|error.to_string())?,_=stopped(stop)=>return Ok(())};
        let activity = async {
            let sources = portal
                .available_source_types()
                .await
                .map_err(|error| error.to_string())?;
            let source = if virtual_display {
                SourceType::VIRTUAL
            } else {
                SourceType::MONITOR
            };
            if !sources.contains(source) {
                return Err(if virtual_display {
                    "This compositor does not advertise virtual-monitor support through the ScreenCast portal. Select a physical monitor or use a compositor with virtual-monitor portal support."
                } else { "The desktop portal reports no monitor capture support. Check the compositor's portal backend. After a backend crash, restarting the user desktop portal may be necessary." }.into());
            }
            let cursors = portal
                .available_cursor_modes()
                .await
                .map_err(|error| error.to_string())?;
            let cursor = if cursors.contains(CursorMode::EMBEDDED) {
                CursorMode::EMBEDDED
            } else {
                CursorMode::HIDDEN
            };
            portal
                .select_sources(
                    &session,
                    SelectSourcesOptions::default()
                        .set_sources(source)
                        .set_multiple(false)
                        .set_cursor_mode(cursor),
                )
                .await
                .map_err(|error| error.to_string())?
                .response()
                .map_err(|error| error.to_string())?;
            let selected = portal
                .start(&session, None, Default::default())
                .await
                .map_err(|error| error.to_string())?
                .response()
                .map_err(|error| error.to_string())?;
            let stream = selected
                .streams()
                .first()
                .ok_or("No display was selected")?;
            let fd = portal
                .open_pipe_wire_remote(&session, Default::default())
                .await
                .map_err(|error| error.to_string())?;
            let handle = Handle::from_raw(unsafe {
                precy_capture_start_pipewire(
                    fps,
                    bitrate,
                    fd.as_raw_fd(),
                    stream.pipe_wire_node_id(),
                )
            })?;
            *shared.lock().unwrap() = Some(Resources {
                native: handle,
                _fd: fd,
                region: stream.position().zip(stream.size()).and_then(
                    |((x, y), (width, height))| {
                        if width > 0 && height > 0 {
                            Some((x, y, width as u32, height as u32))
                        } else {
                            None
                        }
                    },
                ),
            });
            stopped(stop).await;
            drop(shared.lock().unwrap().take());
            Ok(())
        };
        let result = tokio::select! {result=activity=>result,_=stopped(stop)=>Ok(())};
        drop(shared.lock().unwrap().take());
        let _ = tokio::time::timeout(Duration::from_millis(500), session.close()).await;
        result
    }
}
#[cfg(target_os = "windows")]
pub use crate::capture_windows::Capture;
#[cfg(target_os = "linux")]
pub use linux::Capture;
