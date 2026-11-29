//! App icon assets: the .desktop entry + themed icon the taskbar needs, and
//! a programmatic RGBA render for the tray (StatusNotifierItem wants pixels,
//! not an icon name — same motif rendered at 48px).

#[cfg(target_os = "linux")]
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use anyhow::Result;

#[cfg(target_os = "linux")]
pub const APP_ID: &str = "io.github.shahriar0247.PrecisionKVM";
#[cfg(target_os = "linux")]
const SVG: &str = include_str!("../assets/pkvm.svg");

/// Idempotent user-level install (~/.local/share — no root): the desktop
/// file gives the dock a name+icon for our `application_id`; Exec points at
/// the running binary so the icon actually launches something.
#[cfg(target_os = "linux")]
pub fn ensure_desktop_entry() -> Result<()> {
    let icons = data_dir()?.join("icons/hicolor/scalable/apps");
    std::fs::create_dir_all(&icons)?;
    std::fs::write(icons.join(format!("{APP_ID}.svg")), SVG)?;

    let apps = data_dir()?.join("applications");
    std::fs::create_dir_all(&apps)?;
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "pkvm".into());
    let desktop = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=PrecisionKVM\n\
         Comment=Share mouse and keyboard across machines\n\
         Exec={exe} gui\n\
         Icon={APP_ID}\n\
         StartupWMClass={APP_ID}\n\
         Categories=Utility;\n\
         X-GNOME-UsesNotifications=true\n"
    );
    std::fs::write(apps.join(format!("{APP_ID}.desktop")), desktop)?;

    // Refresh the hicolor cache when the tool exists — without it some
    // shells won't pick up a freshly dropped icon until logout.
    let cache = icons.join("../../hicolor");
    let _ = std::process::Command::new("gtk-update-icon-cache")
        .arg(&cache)
        .output();
    Ok(())
}

#[cfg(target_os = "linux")]
fn data_dir() -> Result<PathBuf> {
    if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var("HOME")?;
    Ok(PathBuf::from(home).join(".local/share"))
}

/// 48×48 RGBA for `tray_icon::Icon::from_rgba` — the same motif as pkvm.svg:
/// blue rounded plate, two white monitors, cursor arrow. Premultiplied
/// straight RGBA (not premultiplied — tray-icon wants straight alpha).
pub fn render_rgba() -> (Vec<u8>, u32, u32) {
    const N: u32 = 48;
    let mut px = vec![0u8; (N * N * 4) as usize];
    let mut put = |x: i32, y: i32, rgba: [u8; 4]| {
        if (0..N as i32).contains(&x) && (0..N as i32).contains(&y) {
            let i = ((y as u32 * N + x as u32) * 4) as usize;
            let a = rgba[3] as f32 / 255.0;
            for c in 0..3 {
                px[i + c] = (rgba[c] as f32 * a + px[i + c] as f32 * (1.0 - a)) as u8;
            }
            px[i + 3] = px[i + 3].max(rgba[3]);
        }
    };
    let in_rrect = |x: i32, y: i32, x0: i32, y0: i32, w: i32, h: i32, r: i32| {
        let cx = (x - x0).clamp(0, w);
        let cx = x0 + cx;
        let cy = (y - y0).clamp(0, h);
        let cy = y0 + cy;
        // inside if within the cross-rect, or inside a corner circle
        if (x0 + r..x0 + w - r).contains(&x) && (y0..y0 + h).contains(&y) {
            return true;
        }
        if (x0..x0 + w).contains(&x) && (y0 + r..y0 + h - r).contains(&y) {
            return true;
        }
        let dx = x - cx;
        let dy = y - cy;
        dx * dx + dy * dy <= r * r
    };
    let in_rect = |x: i32, y: i32, x0: i32, y0: i32, w: i32, h: i32| {
        (x0..x0 + w).contains(&x) && (y0..y0 + h).contains(&y)
    };
    let in_tri = |x: i32, y: i32, p: [(i32, i32); 3]| {
        let s = |a: (i32, i32), b: (i32, i32)| (x - b.0) * (a.1 - b.1) - (a.0 - b.0) * (y - b.1);
        let d1 = s(p[0], p[1]);
        let d2 = s(p[1], p[2]);
        let d3 = s(p[2], p[0]);
        let neg = (d1 < 0) || (d2 < 0) || (d3 < 0);
        let pos = (d1 > 0) || (d2 > 0) || (d3 > 0);
        !(neg && pos)
    };

    let blue = [0x1c, 0x5f, 0xbf, 0xff];
    let white = [0xff, 0xff, 0xff, 0xff];
    let white60 = [0xff, 0xff, 0xff, 0xa0];
    for y in 0..N as i32 {
        for x in 0..N as i32 {
            if in_rrect(x, y, 2, 2, 44, 44, 10) {
                put(x, y, blue);
            }
            if in_rrect(x, y, 8, 13, 14, 10, 2) {
                put(x, y, white);
            }
            if in_rrect(x, y, 26, 13, 14, 10, 2) {
                put(x, y, white60);
            }
            if in_rect(x, y, 13, 24, 4, 3) || in_rect(x, y, 31, 24, 4, 3) {
                put(x, y, white);
            }
            // cursor arrow
            if in_tri(x, y, [(18, 28), (22, 40), (26, 35)])
                || in_tri(x, y, [(22, 40), (26, 35), (29, 40)])
            {
                put(x, y, white);
            }
        }
    }
    (px, N, N)
}
