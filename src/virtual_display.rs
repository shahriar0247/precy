//! Optional virtual-display providers. Only Precy-owned display names are removed.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct Owned {
    name: String,
    id: u32,
}
pub struct Manager {
    owned: Option<Owned>,
    error: Option<String>,
}
fn journal() -> PathBuf {
    crate::config_path().with_file_name("virtual-display.json")
}

fn provider() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    for root in [
        PathBuf::from("/Applications"),
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Applications"),
    ] {
        let path = root.join("BetterDisplay.app/Contents/MacOS/BetterDisplay");
        if path.is_file() {
            return Some(path);
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(paths) = std::env::var_os("PATH") {
        for root in std::env::split_paths(&paths) {
            let path = root.join("virtual-display-driver-cli.exe");
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}
fn run(arguments: &[String]) -> Result<String, String> {
    use std::io::Read;
    let path = provider().ok_or("Virtual-display provider is not installed")?;
    let mut child = Command::new(path)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().ok_or("Cannot read provider response")?;
    // Drain concurrently so a verbose helper cannot fill its pipe and stall.
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(65537).read_to_end(&mut bytes);
        bytes
    });
    let began = Instant::now();
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                break if status.success() {
                    Ok(())
                } else {
                    Err("Virtual-display provider rejected the operation; check its driver, license and CLI access settings".into())
                }
            }
            Err(error) => break Err(error.to_string()),
            _ if began.elapsed() > Duration::from_secs(5) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("Virtual-display provider timed out".into());
            }
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let bytes = reader.join().unwrap_or_default();
    result?;
    if bytes.len() > 65536 {
        return Err("Virtual-display provider response exceeded the safety limit".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
impl Manager {
    pub fn new() -> Self {
        let owned = std::fs::read(journal())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Owned>(&bytes).ok())
            .filter(|owned| valid_name(&owned.name));
        let mut manager = Self { owned, error: None };
        if manager.owned.is_some() {
            if let Err(error) = manager.remove() {
                manager.error = Some(error)
            }
        }
        manager
    }
    pub fn status(&self) -> Value {
        json!({"provider_installed":provider().is_some(),"active":self.owned.as_ref().map(|owned|&owned.name),"error":self.error,
            "message":if cfg!(target_os="macos"){ "Install BetterDisplay and enable its CLI integration. Provider licensing and supported refresh rates apply." }
            else if cfg!(target_os="windows"){ "Install the signed virtual-display-rs driver and put virtual-display-driver-cli.exe on PATH. Driver installation requires administrator access." }
            else { "Use the virtual-monitor option in Display streaming. Creation requires ScreenCast portal VIRTUAL support from the compositor." }})
    }
    pub fn create(&mut self, width: u32, height: u32, fps: u32) -> Result<(), String> {
        if self.owned.is_some() {
            return Err("Remove the existing Precy virtual display first".into());
        }
        if !(320..=8192).contains(&width)
            || !(200..=8192).contains(&height)
            || !(1..=144).contains(&fps)
        {
            return Err("Unsupported virtual-display dimensions or refresh rate".into());
        }
        if provider().is_none() {
            return Err("Install the virtual-display provider described in Displays first".into());
        }
        let owned = Owned {
            name: format!("Precy-{}", hex::encode(rand::random::<[u8; 16]>())),
            id: rand::random::<u32>() & 0x7fffffff,
        };
        if cfg!(target_os = "windows") {
            let list: Value = serde_json::from_str(&run(&["--json".into(), "list".into()])?)
                .map_err(|_| "Invalid virtual-display driver response")?;
            let monitors = list.as_array().ok_or("Invalid virtual-display list")?;
            if monitors
                .iter()
                .any(|monitor| monitor["id"].as_u64() == Some(owned.id as u64))
            {
                return Err("Virtual-display identifier collision; retry creation".into());
            }
        }
        // Journal intent before creating anything, so startup can clean up after
        // a crash between the external operation and its response.
        let path = journal();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, serde_json::to_vec(&owned).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        self.owned = Some(owned);
        let owned = self.owned.as_ref().unwrap();
        let args = if cfg!(target_os = "macos") {
            vec![
                "create".into(),
                "-type=VirtualScreen".into(),
                format!("-virtualScreenName={}", owned.name),
                "-connected=on".into(),
            ]
        } else {
            vec![
                "--json".into(),
                "add".into(),
                format!("{width}x{height}@{fps}"),
                "--id".into(),
                owned.id.to_string(),
                "--name".into(),
                owned.name.clone(),
            ]
        };
        if let Err(error) = run(&args) {
            self.error = Some(error.clone());
            let _ = self.remove();
            return Err(error);
        }
        // BetterDisplay's available modes determine actual refresh support.
        if cfg!(target_os = "macos") {
            if let Err(error) = run(&[
                "set".into(),
                format!("-name={}", owned.name),
                format!("-resolution={width}x{height}"),
                format!("-refreshRate={fps}"),
            ]) {
                self.error = Some(error.clone());
                let _ = self.remove();
                return Err(error);
            }
        }
        self.error = None;
        crate::diagnostics::event(
            "virtual_display.created",
            json!({"width":width,"height":height,"requested_fps":fps}),
        );
        Ok(())
    }
    pub fn remove(&mut self) -> Result<(), String> {
        let Some(owned) = self.owned.as_ref() else {
            return Ok(());
        };
        if !valid_name(&owned.name) {
            return Err("Invalid virtual-display ownership record".into());
        }
        if cfg!(target_os = "macos") {
            run(&[
                "discard".into(),
                format!("-name={}", owned.name),
                "-objectType=virtualScreen".into(),
            ])?;
        } else if cfg!(target_os = "windows") {
            let list: Value = serde_json::from_str(&run(&["--json".into(), "list".into()])?)
                .map_err(|_| "Invalid virtual-display driver response")?;
            let monitors = list.as_array().ok_or("Invalid virtual-display list")?;
            if let Some(monitor) = monitors
                .iter()
                .find(|monitor| monitor["id"].as_u64() == Some(owned.id as u64))
            {
                if monitor["name"].as_str() != Some(owned.name.as_str()) {
                    return Err(
                        "Virtual-display ID is now owned by another display; refusing removal"
                            .into(),
                    );
                }
                run(&["--json".into(), "remove".into(), owned.id.to_string()])?;
            }
        } else {
            return Err(
                "Virtual-display ownership provider is unavailable on this platform".into(),
            );
        }
        self.owned = None;
        self.error = None;
        let _ = std::fs::remove_file(journal());
        crate::diagnostics::event("virtual_display.removed", json!({}));
        Ok(())
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        if self.owned.is_some() {
            if self.remove().is_err() {
                crate::diagnostics::event(
                    "virtual_display.cleanup_failed",
                    json!({"retry_on_start":true}),
                );
            }
        }
    }
}
fn valid_name(name: &str) -> bool {
    name.strip_prefix("Precy-").is_some_and(|suffix| {
        suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}
#[cfg(test)]
mod tests {
    #[test]
    fn ownership_selector_rejects_wildcards_and_other_displays() {
        for name in [
            "",
            "Precy-",
            "*",
            "Built-in Display",
            "Precy-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa*",
        ] {
            assert!(!super::valid_name(name));
        }
        assert!(super::valid_name("Precy-1234567890abcdef1234567890abcdef"));
    }
}
