use super::{Content, Result, MAX_TEXT};
use clipboard_rs::{Clipboard, ClipboardContext};
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
mod portal;

pub trait Access: Send {
    fn read(&mut self) -> Result<Option<Content>>;
    fn write(&mut self, content: &Content) -> Result<()>;
    fn read_files(&mut self) -> Result<Vec<PathBuf>> {
        match self.read()? {
            Some(Content::Files(paths)) => Ok(paths),
            _ => Err("No copied files are available.".into()),
        }
    }
}

pub fn open(_watch: bool) -> Result<Box<dyn Access>> {
    // GNOME does not expose data-control. Its clipboard portal is the supported
    // permission-based route; silently falling back to XWayland misses native apps.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        if let Ok(context @ ClipboardContext::Wayland(_)) = ClipboardContext::new() {
            return Ok(Box::new(Native(context)));
        }
        return Ok(Box::new(portal::Portal::new(_watch)));
    }
    Ok(Box::new(Native(ClipboardContext::new().map_err(|_| {
        "Cannot access the system clipboard. Check the desktop session and clipboard permissions."
            .to_string()
    })?)))
}

pub fn local_paths(files: Vec<String>) -> Result<Vec<PathBuf>> {
    if files.is_empty() || files.len() > 16 {
        return Err("Copy between 1 and 16 regular files in your file manager.".into());
    }
    let mut paths = Vec::new();
    for file in files {
        let path = if file.starts_with("file:") {
            // URL conversion checks authority as well as percent decoding.
            let url = url::Url::parse(&file).map_err(|_| "Invalid clipboard file URL")?;
            if url
                .host_str()
                .is_some_and(|host| !host.is_empty() && host != "localhost")
            {
                return Err("Clipboard file references must be local to this computer.".into());
            }
            url.to_file_path()
                .map_err(|_| "Invalid clipboard file URL")?
        } else if Path::new(&file).is_absolute() {
            PathBuf::from(file)
        } else {
            return Err("Clipboard contains a non-local file reference.".into());
        };
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

pub fn parse_file_list(bytes: &[u8], gnome: bool) -> Result<Vec<PathBuf>> {
    if bytes.len() > 64 * 1024 {
        return Err("Copied file list is too large.".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "Invalid clipboard file list encoding")?;
    let mut lines = text.lines();
    if gnome && !matches!(lines.next(), Some("copy" | "cut")) {
        return Err("Invalid file-manager clipboard operation.".into());
    }
    local_paths(
        lines
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect(),
    )
}

#[cfg(any(target_os = "linux", test))]
pub fn file_uris(paths: &[PathBuf]) -> Result<String> {
    paths
        .iter()
        .map(|path| {
            url::Url::from_file_path(path)
                .map(|url| format!("{url}\r\n"))
                .map_err(|_| "Cannot convert clipboard path to a file URL".to_string())
        })
        .collect()
}

struct Native(ClipboardContext);
impl Access for Native {
    fn read(&mut self) -> Result<Option<Content>> {
        let formats = self
            .0
            .available_formats()
            .map_err(|_| "Cannot read clipboard formats")?;
        if self.0.has(clipboard_rs::ContentFormat::Files) {
            return local_paths(self.0.get_files().map_err(|_| "Cannot read copied files")?)
                .map(|files| Some(Content::Files(files)));
        }
        if formats
            .iter()
            .any(|format| format == "x-special/gnome-copied-files")
        {
            return parse_file_list(
                &self
                    .0
                    .get_buffer("x-special/gnome-copied-files")
                    .map_err(|_| "Cannot read copied files")?,
                true,
            )
            .map(|files| Some(Content::Files(files)));
        }
        if self.0.has(clipboard_rs::ContentFormat::Text) {
            let text = self
                .0
                .get_text()
                .map_err(|_| "Cannot read clipboard text")?;
            if text.len() > MAX_TEXT {
                return Err("Clipboard text exceeds 1 MiB.".into());
            }
            return Ok(Some(Content::Text(text)));
        }
        Ok(None)
    }
    fn read_files(&mut self) -> Result<Vec<PathBuf>> {
        if self.0.has(clipboard_rs::ContentFormat::Files) {
            return local_paths(self.0.get_files().map_err(|_| "Cannot read copied files")?);
        }
        if self
            .0
            .available_formats()
            .map_err(|_| "Cannot inspect clipboard formats")?
            .iter()
            .any(|format| format == "x-special/gnome-copied-files")
        {
            return parse_file_list(
                &self
                    .0
                    .get_buffer("x-special/gnome-copied-files")
                    .map_err(|_| "Cannot read copied files")?,
                true,
            );
        }
        Err("No copied files are available. Copy files in your file manager first.".into())
    }
    fn write(&mut self, content: &Content) -> Result<()> {
        match content {
            Content::Text(text) => self.0.set_text(text.clone()),
            Content::Files(paths) => {
                #[cfg(target_os = "linux")]
                let files = file_uris(paths)?.lines().map(str::to_owned).collect();
                #[cfg(not(target_os = "linux"))]
                let files = paths
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect();
                self.0.set_files(files)
            }
        }
        .map_err(|_| "Cannot update the system clipboard".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(not(target_os = "windows"))]
    fn file_formats_decode_unicode_spaces_comments_and_crlf() {
        let files = parse_file_list(
            b"# comment\r\nfile:///tmp/hello%20world\r\nfile:///tmp/%E2%9C%93\r\n",
            false,
        )
        .unwrap();
        assert_eq!(
            files,
            vec![PathBuf::from("/tmp/hello world"), PathBuf::from("/tmp/✓")]
        );
        assert_eq!(
            parse_file_list(b"cut\nfile:///tmp/a\n", true).unwrap(),
            vec![PathBuf::from("/tmp/a")]
        );
        assert!(parse_file_list(b"copy\nfile://other-host/tmp/a", true).is_err());
        assert!(parse_file_list(b"file:///tmp/a", true).is_err());
        assert!(local_paths(vec!["relative".into()]).is_err());
        assert!(local_paths(vec!["file:///tmp/a".into(); 17]).is_err());
        let uris = file_uris(&files).unwrap();
        assert_eq!(parse_file_list(uris.as_bytes(), false).unwrap(), files);
    }
}
