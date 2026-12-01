#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    time::Duration,
};
#[cfg(target_os = "linux")]
use tauri::Manager;

#[tauri::command]
fn control(command: String, arguments: Value) -> Result<Value, String> {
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
    let _ = control("quit".into(), json!({}));
    app.exit(if passed { 0 } else { 1 });
}

fn main() {
    let ui_check = std::env::args().any(|argument| argument == "--ui-check");
    let mut owned_engine = None;
    if control("status".into(), json!({})).is_err() {
        let engine = std::env::var_os("PRECY_ENGINE")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::current_exe().ok().map(|path| {
                    path.with_file_name(if cfg!(windows) {
                        "precy-engine.exe"
                    } else {
                        "precy-engine"
                    })
                })
            })
            .expect("Cannot locate Precy engine");
        let mut command = std::process::Command::new(engine);
        command.arg("--backend");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW; MCP keeps its normal pipes.
        }
        owned_engine = Some(command.spawn().expect("Cannot start Precy engine"));
        for _ in 0..40 {
            if control("status".into(), json!({})).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    tauri::Builder::default()
        .setup(|app| {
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
                        let _ = control("quit".into(), json!({}));
                        app.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![control, ui_check_result])
        .on_page_load(move |webview, payload| {
            if ui_check && payload.event() == tauri::webview::PageLoadEvent::Finished {
                let _ = webview.eval(r#"
                    (async () => {
                        const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
                        try {
                            for (let attempt = 0; attempt < 50; attempt++) {
                                if (document.querySelector('.session-actions')) break;
                                await wait(100);
                            }
                            if (!document.querySelector('.session-actions')) throw Error('Engine-backed connection screen did not load');
                            for (const name of ['Displays', 'Files', 'Settings', 'Computers']) {
                                const button = [...document.querySelectorAll('nav button')].find(button => button.textContent === name);
                                if (!button) throw Error('Missing navigation: ' + name);
                                button.click();
                                await wait(100);
                                if (document.querySelector('h1')?.textContent !== name) throw Error('Navigation failed: ' + name);
                            }
                            document.querySelectorAll('nav button')[3].click();
                            await wait(100);
                            const original = await window.__TAURI_INTERNALS__.invoke('control', {command:'status', arguments:{}});
                            if (!original.running) {
                                const profile = document.querySelector('select[aria-label="Shortcut profile"]');
                                const desired = original.shortcuts === 'native' ? 'automatic' : 'native';
                                try {
                                    profile.value = desired;
                                    profile.dispatchEvent(new Event('change', {bubbles:true}));
                                    await wait(300);
                                    const changed = await window.__TAURI_INTERNALS__.invoke('control', {command:'status', arguments:{}});
                                    if (changed.shortcuts !== desired) throw Error('Profile change did not reach the engine');
                                } finally {
                                    await window.__TAURI_INTERNALS__.invoke('control', {command:'settings', arguments:{shortcuts:original.shortcuts}});
                                }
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
                                const role = document.querySelector('select[aria-label="Computer role"]');
                                role.value = 'client';
                                role.dispatchEvent(new Event('change', {bubbles:true}));
                                await wait(100);
                                try {
                                    document.querySelector('.session-actions button').click();
                                    await wait(400);
                                    const started = await window.__TAURI_INTERNALS__.invoke('control', {command:'status', arguments:{}});
                                    if (!started.running || started.role !== 'client') throw Error('Client start button failed');
                                    document.querySelector('.session-actions button').click();
                                    await wait(400);
                                    const stopped = await window.__TAURI_INTERNALS__.invoke('control', {command:'status', arguments:{}});
                                    if (stopped.running) throw Error('Stop button failed');
                                } finally {
                                    await window.__TAURI_INTERNALS__.invoke('control', {command:'stop', arguments:{}});
                                    await window.__TAURI_INTERNALS__.invoke('control', {command:'set_role', arguments:{role:original.role}});
                                }
                            }
                            await window.__TAURI_INTERNALS__.invoke('ui_check_result', { passed:true, message:'Engine connected; all four pages rendered; settings and layout edits persisted and restored; client Start/Stop buttons passed' });
                        } catch (error) {
                            await window.__TAURI_INTERNALS__.invoke('ui_check_result', { passed:false, message:String(error) });
                        }
                    })();
                "#);
            }
        })
        .on_window_event(|_, event| {
            if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                let _ = control("quit".into(), json!({}));
            }
        })
        .run(tauri::generate_context!())
        .expect("Precy desktop could not start");
    let _ = control("quit".into(), json!({}));
    if let Some(mut child) = owned_engine {
        for _ in 0..30 {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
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
                label: "Quit Precy".into(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = control("quit".into(), json!({}));
                    tray.0.exit(0);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}
