//! Maintainer-only native WebKit snapshots; enabled by --readme-screenshots.
use std::path::PathBuf;
#[derive(Default)]
pub struct CaptureDirectory(pub Option<PathBuf>);

#[tauri::command]
pub async fn capture(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    name: String,
) -> Result<(), String> {
    use tauri::Manager;
    let directory = app
        .state::<CaptureDirectory>()
        .0
        .clone()
        .ok_or("Run with --readme-screenshots DIRECTORY to capture documentation")?;
    if !["computers", "displays", "files", "settings", "video-feed"].contains(&name.as_str()) {
        return Err("Unknown documentation page".into());
    }
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::WebViewExt;
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let path = directory.join(format!("{name}.png"));
        let (sender, receiver) = std::sync::mpsc::channel();
        window
            .with_webview(move |webview| {
                webview.inner().snapshot(
                    webkit2gtk::SnapshotRegion::Visible,
                    webkit2gtk::SnapshotOptions::NONE,
                    None::<&webkit2gtk::gio::Cancellable>,
                    move |result| {
                        let result =
                            result
                                .map_err(|error| error.to_string())
                                .and_then(|surface| {
                                    let mut file = std::fs::File::create(path)
                                        .map_err(|error| error.to_string())?;
                                    surface
                                        .write_to_png(&mut file)
                                        .map_err(|error| error.to_string())
                                });
                        let _ = sender.send(result);
                    },
                );
            })
            .map_err(|error| error.to_string())?;
        tauri::async_runtime::spawn_blocking(move || {
            receiver
                .recv_timeout(std::time::Duration::from_secs(15))
                .map_err(|error| error.to_string())?
        })
        .await
        .map_err(|error| error.to_string())?
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (directory, window);
        Err("Native README screenshot capture is currently supported on Linux".into())
    }
}
