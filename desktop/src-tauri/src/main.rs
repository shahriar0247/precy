#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod readme_capture;

use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    time::Duration,
};
use tauri::{Emitter, Manager};

#[tauri::command]
async fn control(command: String, arguments: Value) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || control_sync(command, arguments))
        .await
        .map_err(|error| error.to_string())?
}

fn control_sync(command: String, arguments: Value) -> Result<Value, String> {
    let path = std::env::var_os("PRECY_CONFIG")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            directories::ProjectDirs::from("app", "Precy", "Precy")
                .map(|dirs| dirs.config_dir().join("config.json"))
        })
        .ok_or("Cannot locate Precy settings")?
        .with_file_name("control.json");
    let endpoint: Value =
        serde_json::from_slice(&std::fs::read(path).map_err(|_| "Precy engine is closed")?)
            .map_err(|_| "Invalid engine endpoint")?;
    let port = endpoint["port"]
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .ok_or("Invalid port")?;
    let mut stream =
        TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500))
            .map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|e| e.to_string())?;
    writeln!(
        stream,
        "{}",
        json!({"token":endpoint["token"],"command":command,"arguments":arguments})
    )
    .map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream.take(131073))
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if line.len() > 131072 {
        return Err("Response too large".into());
    }
    let value: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if let Some(error) = value["error"].as_str() {
        return Err(error.into());
    }
    Ok(value)
}

#[derive(Default)]
struct ViewerPresentations(std::sync::Mutex<std::collections::HashMap<String, Value>>);

#[tauri::command]
fn viewer_presentation(window: tauri::WebviewWindow, app: tauri::AppHandle, presentation: Value) {
    let state = app.state::<ViewerPresentations>();
    state.0.lock().unwrap().insert(
        window.label().to_owned(),
        json!({
            "width":presentation["width"].as_u64(),"height":presentation["height"].as_u64(),
            "presented":presentation["presented"].as_u64(),
            "recording_supported":presentation["recording_supported"].as_bool()
        }),
    );
}

#[tauri::command]
fn viewer_status(window: tauri::WebviewWindow, app: tauri::AppHandle) -> Value {
    let state = app.state::<ViewerPresentations>();
    json!({"fullscreen":window.is_fullscreen().unwrap_or(false),"detached":app.get_webview_window("feed").is_some(),"presentations":state.0.lock().unwrap().clone()})
}

#[tauri::command]
fn viewer_detached(app: tauri::AppHandle) -> bool {
    app.get_webview_window("feed").is_some()
}

#[tauri::command]
async fn viewer_window(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    action: String,
    fullscreen: bool,
) -> Result<(), String> {
    match action.as_str() {
        "fullscreen" => window
            .set_fullscreen(fullscreen)
            .map_err(|error| error.to_string()),
        "hide" => {
            if let Some(feed) = app.get_webview_window("feed") {
                feed.hide().map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        "open" => {
            if let Some(feed) = app.get_webview_window("feed") {
                feed.show().map_err(|error| error.to_string())?;
                feed.set_fullscreen(fullscreen)
                    .map_err(|error| error.to_string())?;
                return feed.set_focus().map_err(|error| error.to_string());
            }
            tauri::WebviewWindowBuilder::new(
                &app,
                "feed",
                tauri::WebviewUrl::App("index.html?viewer=1".into()),
            )
            .title("Precy · Remote screen")
            .inner_size(1280.0, 800.0)
            .min_inner_size(480.0, 320.0)
            .fullscreen(fullscreen)
            .build()
            .map_err(|error| error.to_string())?;
            Ok(())
        }
        "close" => {
            if let Some(feed) = app.get_webview_window("feed") {
                feed.close().map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        _ => Err("Unknown viewer window action".into()),
    }
}

#[tauri::command]
async fn record_feed(app: tauri::AppHandle) -> Result<Value, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .set_title("Record received H.264 video")
            .set_file_name("Precy-recording.mkv")
            .add_filter("Matroska H.264 video", &["mkv"])
            .blocking_save_file()
        else {
            return Ok(json!({"cancelled":true}));
        };
        let path = file.into_path().map_err(|error| error.to_string())?;
        control_sync(
            "video_record".into(),
            json!({"path":path.to_string_lossy()}),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn video_frame() -> tauri::ipc::Response {
    tauri::ipc::Response::new(precy::take_video_frame())
}

#[tauri::command]
async fn pick_file(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Choose a file to send")
            .blocking_pick_file()
            .map(|file| {
                file.into_path()
                    .map(|path| path.to_string_lossy().into_owned())
                    .map_err(|error| error.to_string())
            })
            .transpose()
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn pasted_files() -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let reply = control_sync("clipboard_files".into(), json!({}))?;
        serde_json::from_value(reply["paths"].clone())
            .map_err(|_| "Invalid copied file response".to_string())
    }).await.map_err(|error| error.to_string())?

}

#[tauri::command]
fn setup_signing(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;
        let script = app
            .path()
            .resource_dir()
            .map_err(|error| error.to_string())?
            .join("Signing/setup-macos-signing.command");
        if !script.is_file() {
            return Err(
                "Reinstall the current desktop build to include local signing setup".into(),
            );
        }
        std::process::Command::new("open")
            .args(["-a", "Terminal"])
            .arg(script)
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err("Local signing setup is specific to macOS".into())
    }
}

#[tauri::command]
fn ui_check_result(app: tauri::AppHandle, passed: bool, message: String) {
    use tauri::Manager;
    eprintln!("Precy UI check: passed={passed} {message}");
    if passed {
        if let Some(window) = app.get_webview_window("main") {
            if window.close().is_ok() {
                return;
            }
        }
    }
    let _ = control_sync("quit".into(), json!({}));
    app.exit(if passed { 0 } else { 1 });
}

fn main() {
    let arguments: Vec<_> = std::env::args().collect();
    let screenshots = arguments
        .iter()
        .position(|argument| argument == "--readme-screenshots")
        .and_then(|index| arguments.get(index + 1))
        .map(std::path::PathBuf::from);
    let screenshots_mode = screenshots.is_some();
    let video_check = arguments
        .iter()
        .position(|argument| {
            argument == "--video-check"
                || argument == "--video-benchmark"
                || argument == "--video-benchmark-scaled"
                || argument == "--feed-check"
        })
        .and_then(|index| arguments.get(index + 1))
        .cloned();
    let video_benchmark = arguments
        .iter()
        .any(|argument| argument == "--video-benchmark" || argument == "--video-benchmark-scaled");
    let arguments_scaled_benchmark = arguments
        .iter()
        .any(|argument| argument == "--video-benchmark-scaled");
    let feed_check = arguments.iter().any(|argument| argument == "--feed-check");
    let ui_check =
        arguments.iter().any(|argument| argument == "--ui-check") || video_check.is_some();
    if screenshots_mode && control_sync("status".into(), json!({})).is_ok() {
        eprintln!("Quit the running Precy instance completely before capturing documentation.");
        std::process::exit(1);
    }
    let mut owned_engine = None;
    let backend_finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    if control_sync("status".into(), json!({})).is_err() {
        let finished = backend_finished.clone();
        owned_engine = Some(std::thread::spawn(move || {
            if let Err(error) = precy::run_backend() {
                eprintln!("Precy engine could not start: {error}");
            }
            finished.store(true, std::sync::atomic::Ordering::Release);
        }));
        for _ in 0..40 {
            if control_sync("status".into(), json!({})).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let owns_engine = owned_engine.is_some();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(ViewerPresentations::default())
        .manage(readme_capture::CaptureDirectory(screenshots))
        .setup(move |app| {
            if screenshots_mode {
                if let Some(window)=app.get_webview_window("main") {
                    window.set_size(tauri::LogicalSize::new(1280.0,880.0))?;
                }
            }
            if owns_engine {
                let finished=backend_finished.clone();
                let handle=app.handle().clone();
                std::thread::spawn(move||{
                    while !finished.load(std::sync::atomic::Ordering::Acquire){std::thread::sleep(Duration::from_millis(100));}
                    handle.exit(0);
                });
            }
            #[cfg(target_os = "linux")]
            {
                use ksni::blocking::TrayMethods;
                let tray = LinuxTray(app.handle().clone()).assume_sni_available(true).spawn()?;
                app.manage(LinuxTrayHandle(std::sync::Mutex::new(tray)));
            }
            #[cfg(not(target_os = "linux"))]
            {
            use tauri::{
                menu::{Menu, MenuItem},
                tray::TrayIconBuilder,
                Manager,
            };
            let open = MenuItem::with_id(app, "open", "Open Precy", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Precy", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let icon = app
                .default_window_icon()
                .cloned()
                .ok_or("Missing Precy icon")?;
            TrayIconBuilder::new()
                .icon(icon)
                .tooltip("Precy")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                        }
                    }
                    "quit" => {
                        let _ = control_sync("quit".into(), json!({}));
                        app.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![readme_capture::capture, control, video_frame, viewer_window, viewer_detached, viewer_status, viewer_presentation, record_feed, pick_file, pasted_files, setup_signing, ui_check_result])
        .on_page_load(move |webview, payload| {
            if screenshots_mode && webview.label()=="main" && payload.event()==tauri::webview::PageLoadEvent::Finished {
                let _=webview.eval(include_str!("readme_capture.js"));
                return;
            }
            if ui_check && webview.label() == "main" && payload.event() == tauri::webview::PageLoadEvent::Finished {
                if let Some(host)=&video_check {
                    let _=webview.eval(format!("window.__PRECY_VIDEO_CHECK_HOST__={};",json!(host)));
                    if video_benchmark {let _=webview.eval("window.__PRECY_VIDEO_BENCHMARK__=true;");}
                }
                if arguments_scaled_benchmark {
                    let _=webview.eval("window.__PRECY_SCALED_BENCHMARK__=true;");
                }
                if feed_check {
                    let recording=std::env::temp_dir().join(format!("precy-feed-check-{}.mkv",std::process::id()));
                    let _=webview.eval(format!("window.__PRECY_FEED_CHECK__={};",json!(recording.to_string_lossy())));
                }
                let _ = webview.eval(r#"
                    (async () => {
                        const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
                        const originalFeedPreferences=localStorage.getItem('precy-feed-preferences');
                        const restoreFeedPreferences=()=>{if(originalFeedPreferences===null)localStorage.removeItem('precy-feed-preferences');else localStorage.setItem('precy-feed-preferences',originalFeedPreferences);};
                        const choose = async (label, value) => {
                            const trigger = document.querySelector(`[role="combobox"][aria-label="${label}"]`);
                            if (!trigger) throw Error('Missing dropdown: ' + label);
                            trigger.click();
                            await wait(150);
                            const option = document.querySelector(`[role="option"][data-value="${value}"]`);
                            if (!option) throw Error('Missing option: ' + value);
                            const style = getComputedStyle(option);
                            const luminance = color => {
                                const values = color.match(/[\d.]+/g).slice(0,3).map(value => {
                                    const s = Number(value)/255;
                                    return s <= 0.04045 ? s/12.92 : ((s+0.055)/1.055)**2.4;
                                });
                                return values[0]*0.2126+values[1]*0.7152+values[2]*0.0722;
                            };
                            const colors = [luminance(style.color),luminance(style.backgroundColor)].sort((a,b)=>a-b);
                            if ((colors[1]+0.05)/(colors[0]+0.05) < 4.5) throw Error('Insufficient dropdown text contrast: ' + label);
                            option.click();
                            await wait(150);
                        };
                        try {
                            for (let attempt = 0; attempt < 50; attempt++) {
                                if (document.querySelector('.session-actions')) break;
                                await wait(100);
                            }
                            if (!document.querySelector('.session-actions')) throw Error('Engine-backed connection screen did not load');
                            if (window.__PRECY_VIDEO_CHECK_HOST__) {
                                [...document.querySelectorAll('nav button')].find(button => button.textContent.endsWith('Remote screen')).click();
                                await wait(200);
                                if(window.__PRECY_VIDEO_BENCHMARK__ || window.__PRECY_FEED_CHECK__) {
                                    await choose('Stream resolution',window.__PRECY_SCALED_BENCHMARK__?'1920x1080':'native');
                                    const fps=document.querySelector('input[aria-label="Requested stream fps"]');
                                    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(fps,'144');
                                    fps.dispatchEvent(new Event('input',{bubbles:true}));await wait(100);
                                }
                                const input=document.querySelector('input[aria-label="Remote computer address"]');
                                Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(input,window.__PRECY_VIDEO_CHECK_HOST__);
                                input.dispatchEvent(new Event('input',{bubbles:true}));
                                await wait(100);
                                [...document.querySelectorAll('button')].find(button=>button.textContent==='View display').click();
                                let rendered;
                                for(let attempt=0;attempt<200;attempt++) {
                                    const error=document.querySelector('.video-error');
                                    if(error) throw Error(error.textContent);
                                    const canvas=document.querySelector('.video-canvas');
                                    if(Number(canvas?.dataset.presented)>=3) {rendered={width:Number(canvas.dataset.sourceWidth),height:Number(canvas.dataset.sourceHeight),presentation_width:canvas.width,presentation_height:canvas.height,renderer:canvas.dataset.renderer,presented:Number(canvas.dataset.presented)};break;}
                                    await wait(150);
                                }
                                if(!rendered) throw Error('No decoded display frames presented within 30 seconds');
                                if(window.__PRECY_FEED_CHECK__) {
                                    await choose('Stream resolution','1920x1080');
                                    const fps=document.querySelector('input[aria-label="Requested stream fps"]');
                                    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(fps,'30');
                                    fps.dispatchEvent(new Event('input',{bubbles:true}));await wait(100);
                                    [...document.querySelectorAll('button')].find(button=>button.textContent==='Apply stream settings').click();
                                    let scaled=false;
                                    for(let attempt=0;attempt<200;attempt++) {
                                        const canvas=document.querySelector('.video-canvas');
                                        if(Number(canvas?.dataset.sourceWidth)>0 && Number(canvas.dataset.sourceWidth)<=1920 && Number(canvas.dataset.sourceHeight)<=1080 && Number(canvas.dataset.presented)>=3){scaled=true;break;}
                                        await wait(100);
                                    }
                                    if(!scaled) throw Error('Source-side stream resolution request did not reach the renderer');
                                    [...document.querySelectorAll('button')].find(button=>button.textContent==='Fullscreen').click();await wait(500);
                                    if(!(await window.__TAURI_INTERNALS__.invoke('viewer_status')).fullscreen) throw Error('Native fullscreen did not activate');
                                    [...document.querySelectorAll('button')].find(button=>button.textContent==='Exit fullscreen · Esc').click();await wait(300);
                                    let initial;
                                    for(let attempt=0;attempt<100;attempt++) {
                                        initial=await window.__TAURI_INTERNALS__.invoke('control',{command:'status',arguments:{}});
                                        if(initial.video.view.target_fps===30)break;
                                        await wait(100);
                                    }
                                    if(initial.video.view.target_fps!==30)throw Error('Frame-rate negotiation was not applied: '+JSON.stringify(initial.video.view));
                                    await window.__TAURI_INTERNALS__.invoke('control',{command:'video_record',arguments:{path:window.__PRECY_FEED_CHECK__}});
                                    await wait(2500);
                                    const recorded=await window.__TAURI_INTERNALS__.invoke('control',{command:'video_stop_record',arguments:{}});
                                    if(recorded.bytes<=0 || recorded.error) throw Error('Native H.264 recording failed: '+JSON.stringify(recorded));
                                    [...document.querySelectorAll('button')].find(button=>button.textContent==='Open separate fullscreen window').click();
                                    let detached;
                                    for(let attempt=0;attempt<200;attempt++) {
                                        detached=await window.__TAURI_INTERNALS__.invoke('viewer_status');
                                        if(detached.presentations.feed?.presented>=3)break;
                                        await wait(100);
                                    }
                                    if(!(detached.presentations.feed?.presented>=3)) throw Error('Detached feed did not present frames');
                                    await window.__TAURI_INTERNALS__.invoke('viewer_window',{action:'close',fullscreen:false});await wait(700);
                                    const returned=await window.__TAURI_INTERNALS__.invoke('control',{command:'status',arguments:{}});
                                    if(returned.running!==initial.running || returned.role!==initial.role) throw Error('Closing the feed changed the input session');
                                    rendered={...rendered,scaled:true,fullscreen:true,detached:detached.presentations.feed,recorded_bytes:recorded.bytes,recording_path:window.__PRECY_FEED_CHECK__,input_session_preserved:true};
                                }
                                if(window.__PRECY_VIDEO_BENCHMARK__) {
                                    [...document.querySelectorAll('button')].find(button=>button.textContent==='Fullscreen').click();
                                    await wait(20000);
                                    const canvas=document.querySelector('.video-canvas');
                                    rendered={width:Number(canvas.dataset.sourceWidth),height:Number(canvas.dataset.sourceHeight),presentation_width:canvas.width,presentation_height:canvas.height,renderer:canvas.dataset.renderer,presented:Number(canvas.dataset.presented),...JSON.parse(canvas.dataset.metrics||'{}')};
                                }
                                await window.__TAURI_INTERNALS__.invoke('control',{command:'video_stop_view',arguments:{}});
                                restoreFeedPreferences();
                                await window.__TAURI_INTERNALS__.invoke('ui_check_result',{passed:true,message:'Encrypted remote video decoded and drawn: '+JSON.stringify(rendered)});
                                return;
                            }
                            for (const name of ['Layout', 'Remote screen', 'Files', 'Input', 'Logs', 'Keyboard', 'Overview']) {
                                const button = [...document.querySelectorAll('nav button')].find(button => button.textContent.endsWith(name));
                                if (!button) throw Error('Missing navigation: ' + name);
                                button.click();
                                await wait(100);
                                if (document.querySelector('h1')?.textContent !== name) throw Error('Navigation failed: ' + name);
                            }
                            [...document.querySelectorAll('nav button')].find(button => button.textContent.endsWith('Keyboard')).click();
                            await wait(100);
                            const original = await window.__TAURI_INTERNALS__.invoke('control', {command:'status', arguments:{}});
                            if (!original.running) {
                                const desired = original.shortcuts === 'native' ? 'automatic' : 'native';
                                try {
                                    await choose('Shortcut profile', desired);
                                    await wait(300);
                                    const changed = await window.__TAURI_INTERNALS__.invoke('control', {command:'status', arguments:{}});
                                    if (changed.shortcuts !== desired) throw Error('Profile change did not reach the engine');
                                } finally {
                                    await window.__TAURI_INTERNALS__.invoke('control', {command:'settings', arguments:{shortcuts:original.shortcuts}});
                                }
                                await choose('Source key', 'VolumeUp');
                                await choose('Target key', 'VolumeDown');
                                document.querySelectorAll('nav button')[1].click();
                                await wait(150);
                                const display = document.querySelector('.map-screen');
                                if (display) {
                                    try {
                                        display.dispatchEvent(new KeyboardEvent('keydown', {key:'ArrowDown', bubbles:true}));
                                        await wait(100);
                                        [...document.querySelectorAll('button')].find(button => button.textContent === 'Save layout').click();
                                        await wait(400);
                                        const layout = await window.__TAURI_INTERNALS__.invoke('control', {command:'layout', arguments:{}});
                                        if (layout.screens[0].y !== Math.round(original.screens[0].y + 10)) throw Error('Display edit did not reach the engine');
                                    } finally {
                                        await window.__TAURI_INTERNALS__.invoke('control', {command:'set_layout', arguments:{screens:original.screens}});
                                    }
                                }
                                document.querySelectorAll('nav button')[0].click();
                                await wait(150);
                                await choose('Computer role', 'client');
                                await wait(100);
                                try {
                                    document.querySelector('.session-actions .primary').click();
                                    await wait(400);
                                    const started = await window.__TAURI_INTERNALS__.invoke('control', {command:'status', arguments:{}});
                                    if (!started.running || started.role !== 'client') throw Error('Client start button failed');
                                    document.querySelector('.session-actions .primary').click();
                                    await wait(400);
                                    const stopped = await window.__TAURI_INTERNALS__.invoke('control', {command:'status', arguments:{}});
                                    if (stopped.running) throw Error('Stop button failed');
                                } finally {
                                    await window.__TAURI_INTERNALS__.invoke('control', {command:'stop', arguments:{}});
                                    await window.__TAURI_INTERNALS__.invoke('control', {command:'set_role', arguments:{role:original.role}});
                                }
                            }
                            restoreFeedPreferences();
                            await window.__TAURI_INTERNALS__.invoke('ui_check_result', { passed:true, message:'Engine connected; navigation, dropdown contrast and selection, settings/layout, and client Start/Stop passed; WebCodecs decoder: ' + Boolean(window.VideoDecoder) });
                        } catch (error) {
                            restoreFeedPreferences();
                            await window.__TAURI_INTERNALS__.invoke('ui_check_result', { passed:false, message:String(error) });
                        }
                    })();
                "#);
            }
        })
        .on_window_event(|window, event| {
            if window.label() == "feed" {
                if matches!(event, tauri::WindowEvent::Destroyed) { let _=window.app_handle().emit("viewer-return",()); }
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Closing the window keeps Precy running in the tray. Use the
                // tray menu's Quit to stop the engine.
                if window.label() == "main" && std::env::var_os("PRECY_QUIT_ON_CLOSE").is_none() {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    let _ = control_sync("quit".into(), json!({}));
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("Precy desktop could not start");
    let _ = control_sync("quit".into(), json!({}));
    if let Some(engine) = owned_engine {
        for _ in 0..30 {
            if engine.is_finished() {
                let _ = engine.join();
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // All engine workers share this process. Exit closes their OS handles
        // even if an external portal failed to acknowledge teardown.
    }
}

#[cfg(target_os = "linux")]
struct LinuxTray(tauri::AppHandle);

#[cfg(target_os = "linux")]
struct LinuxTrayHandle(std::sync::Mutex<ksni::blocking::Handle<LinuxTray>>);

#[cfg(target_os = "linux")]
impl Drop for LinuxTrayHandle {
    fn drop(&mut self) {
        drop(self.0.lock().unwrap().shutdown());
    }
}

#[cfg(target_os = "linux")]
impl ksni::Tray for LinuxTray {
    fn id(&self) -> String {
        "app.precy.kvm".into()
    }
    fn title(&self) -> String {
        "Precy".into()
    }
    fn icon_name(&self) -> String {
        "app.precy.kvm".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let rgba = include_bytes!("../../../assets/precy.rgba");
        let size = ((rgba.len() / 4) as f64).sqrt() as i32;
        // StatusNotifierItem expects ARGB32 in network byte order.
        let data = rgba
            .chunks_exact(4)
            .flat_map(|pixel| [pixel[3], pixel[0], pixel[1], pixel[2]])
            .collect();
        vec![ksni::Icon { width: size, height: size, data }]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Precy virtual KVM".into(),
            description: "Running in the background".into(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        if let Some(window) = self.0.get_webview_window("main") {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem {
                label: "Open Precy".into(),
                activate: Box::new(|tray: &mut Self| {
                    if let Some(window) = tray.0.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.unminimize();
                        let _ = window.set_focus();
                    }
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Return pointer here".into(),
                activate: Box::new(|_: &mut Self| {
                    let _ = control_sync("go_home".into(), json!({}));
                }),
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
            StandardItem {
                label: "Quit Precy".into(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = control_sync("quit".into(), json!({}));
                    tray.0.exit(0);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}
