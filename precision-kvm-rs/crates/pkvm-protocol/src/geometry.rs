//! Monitor rectangles in compositor coordinates — port of
//! `linux_input.py::linux_monitors`. Best source first:
//! `PKVM_MONITORS` env override → `~/.config/monitors.xml` (GNOME/Mutter)
//! → `xrandr --listmonitors` → a 1920x1080 fallback.

use std::path::PathBuf;
use std::process::Command;

/// Forgiven placement error between a monitor edge and a peer (Python
/// `EDGE_GAP`).
pub const EDGE_GAP: f64 = 8.0;
/// Assumed peer size when deriving a rect from a side description.
pub const PEER_WIDTH: f64 = 1920.0;
pub const PEER_HEIGHT: f64 = 1080.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The primary monitor always owns virtual origin (0, 0) — Python `primary`.
pub fn primary(rects: &[Rect]) -> Rect {
    rects
        .iter()
        .copied()
        .find(|r| inside(*r, 0.0, 0.0))
        .unwrap_or(Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        })
}

pub fn monitors() -> Vec<Rect> {
    if let Some(r) = env_override() {
        return r;
    }
    monitors_xml().or_else(xrandr_monitors).unwrap_or_else(|| {
        vec![Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        }]
    })
}

/// `PKVM_MONITORS="x,y,w,h;x,y,w,h"` overrides every source — escape hatch
/// when the compositor exposes no usable geometry query.
fn env_override() -> Option<Vec<Rect>> {
    let raw = std::env::var("PKVM_MONITORS").ok()?;
    let rects: Vec<Rect> = raw
        .split(';')
        .filter_map(|chunk| {
            let f: Vec<f64> = chunk.split(',').filter_map(|v| v.parse().ok()).collect();
            (f.len() == 4).then(|| Rect {
                x: f[0],
                y: f[1],
                w: f[2],
                h: f[3],
            })
        })
        .collect();
    (!rects.is_empty()).then_some(rects)
}

/// GNOME/Mutter logicalmonitor records; positions are already logical.
fn monitors_xml() -> Option<Vec<Rect>> {
    let path: PathBuf = std::env::var_os("HOME")
        .map(PathBuf::from)?
        .join(".config/monitors.xml");
    let text = std::fs::read_to_string(path).ok()?;
    let doc = roxmltree::Document::parse(&text).ok()?;
    let mut rects = Vec::new();
    for lm in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "logicalmonitor")
    {
        let child = |name: &str| {
            lm.children()
                .find(|c| c.tag_name().name() == name)
                .and_then(|c| c.text())
        };
        let (Ok(x), Ok(y)) = (
            child("x").unwrap_or("0").parse::<f64>(),
            child("y").unwrap_or("0").parse::<f64>(),
        ) else {
            continue;
        };
        let scale = child("scale").unwrap_or("1").parse::<f64>().unwrap_or(1.0);
        let mode = lm.descendants().find(|n| n.tag_name().name() == "mode");
        let (w, h) = match mode {
            Some(m) => (
                m.children()
                    .find(|c| c.tag_name().name() == "width")
                    .and_then(|c| c.text())
                    .and_then(|t| t.parse::<f64>().ok()),
                m.children()
                    .find(|c| c.tag_name().name() == "height")
                    .and_then(|c| c.text())
                    .and_then(|t| t.parse::<f64>().ok()),
            ),
            None => (None, None),
        };
        if let (Some(w), Some(h)) = (w, h)
            && w > 0.0
            && h > 0.0
            && scale > 0.0
        {
            rects.push(Rect {
                x,
                y,
                w: (w / scale).round(),
                h: (h / scale).round(),
            });
        }
    }
    (!rects.is_empty()).then_some(rects)
}

fn xrandr_monitors() -> Option<Vec<Rect>> {
    let out = Command::new("xrandr").arg("--listmonitors").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rects = Vec::new();
    // " 0: +*eDP-1 1920/344x1080/194+0+0  eDP-1" — take mm-split WxH +x+y.
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(geom) = parts.iter().find(|p| p.contains('/') && p.contains('+')) else {
            continue;
        };
        // geom = "1920/344x1080/194+0+0" → w,h after '/', x,y after '+'s
        let plus: Vec<&str> = geom.rsplitn(3, '+').collect();
        if plus.len() != 3 {
            continue;
        }
        let (Ok(x), Ok(y)) = (plus[1].parse::<f64>(), plus[0].parse::<f64>()) else {
            continue;
        };
        let dims: Vec<f64> = plus[2]
            .split('x')
            .map(|d| d.split('/').next().unwrap_or("0").parse().unwrap_or(0.0))
            .collect();
        if dims.len() == 2 && dims[0] > 0.0 && dims[1] > 0.0 {
            rects.push(Rect {
                x,
                y,
                w: dims[0],
                h: dims[1],
            });
        }
    }
    (!rects.is_empty()).then_some(rects)
}

// ---- shared display-layout math (port of geometry.py) --------------------

pub fn inside(rect: Rect, x: f64, y: f64) -> bool {
    rect.x <= x && x < rect.x + rect.w && rect.y <= y && y < rect.y + rect.h
}

pub fn clamp(rect: Rect, x: f64, y: f64) -> (f64, f64) {
    (
        (x.round()).clamp(rect.x, rect.x + rect.w - 1.0),
        (y.round()).clamp(rect.y, rect.y + rect.h - 1.0),
    )
}

pub fn union_bounds(rects: &[Rect]) -> Rect {
    let x0 = rects.iter().map(|r| r.x).fold(f64::INFINITY, f64::min);
    let y0 = rects.iter().map(|r| r.y).fold(f64::INFINITY, f64::min);
    let x1 = rects
        .iter()
        .map(|r| r.x + r.w)
        .fold(f64::NEG_INFINITY, f64::max);
    let y1 = rects
        .iter()
        .map(|r| r.y + r.h)
        .fold(f64::NEG_INFINITY, f64::max);
    Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

/// Rectangle equivalent of the legacy "side + alignment + span" model.
pub fn default_peer(mons: &[Rect], side: &str, align: f64, span: f64) -> Rect {
    let p = primary(mons);
    match side {
        "left" => Rect {
            x: p.x - PEER_WIDTH,
            y: p.y + ((align - span / 2.0) * p.h).round(),
            w: PEER_WIDTH,
            h: (span * p.h).round(),
        },
        "right" => Rect {
            x: p.x + p.w,
            y: p.y + ((align - span / 2.0) * p.h).round(),
            w: PEER_WIDTH,
            h: (span * p.h).round(),
        },
        "top" => Rect {
            x: p.x + ((align - span / 2.0) * p.w).round(),
            y: p.y - PEER_HEIGHT,
            w: (span * p.w).round(),
            h: PEER_HEIGHT,
        },
        _ => Rect {
            x: p.x + ((align - span / 2.0) * p.w).round(),
            y: p.y + p.h,
            w: (span * p.w).round(),
            h: PEER_HEIGHT,
        },
    }
}

/// Resolve a cursor position to a peer crossing — nearest peer wins.
/// Port of `geometry.py::hit`: returns `(name, side, nx, ny)` — the
/// direction the cursor leaves the local desktop and the peer-relative
/// entry position — or `None` inside the desktop union.
pub fn hit<'a>(
    mons: &[Rect],
    peers: &'a [(String, Rect)],
    x: f64,
    y: f64,
    gap: f64,
) -> Option<(&'a str, &'static str, f64, f64)> {
    let (mut x, mut y) = (x, y);
    if !mons.iter().any(|m| inside(*m, x, y)) {
        let b = union_bounds(mons);
        let exits = [
            (b.x - x, "left"),
            (x - (b.x + b.w - 1.0), "right"),
            (b.y - y, "top"),
            (y - (b.y + b.h - 1.0), "bottom"),
        ];
        let (depth, side) = exits
            .into_iter()
            .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))?;
        if depth <= 0.0 {
            return None; // inside the bounding box but in a concave gap
        }
        let (px, py) = match side {
            "left" => (b.x, y),
            "right" => (b.x + b.w - 1.0, y),
            "top" => (x, b.y),
            _ => (x, b.y + b.h - 1.0),
        };
        if !mons.iter().any(|m| inside(*m, px, py)) {
            return None;
        }
        (x, y) = (px, py);
    }
    type Best<'a> = Option<((f64, f64), &'a str, &'static str, f64, f64)>;
    let mut best: Best<'_> = None;
    for (name, rect) in peers {
        let (cx, cy) = clamp(*rect, x, y);
        let (dx, dy) = (cx - x, cy - y);
        let mut candidates = Vec::with_capacity(4);
        if dx < 0.0 {
            candidates.push((-dx, "left", x - 1.0, y));
        }
        if dx > 0.0 {
            candidates.push((dx, "right", x + 1.0, y));
        }
        if dy < 0.0 {
            candidates.push((-dy, "top", x, y - 1.0));
        }
        if dy > 0.0 {
            candidates.push((dy, "bottom", x, y + 1.0));
        }
        for (off, side, sx, sy) in candidates {
            if off > gap || mons.iter().any(|m| inside(*m, sx, sy)) {
                continue;
            }
            let along = if matches!(side, "left" | "right") {
                dy.abs()
            } else {
                dx.abs()
            };
            let score = (along, off);
            if best.is_none_or(|b| score < b.0) {
                let nx = (cx - rect.x) / (rect.w - 1.0).max(1.0);
                let ny = (cy - rect.y) / (rect.h - 1.0).max(1.0);
                best = Some((score, name.as_str(), side, nx, ny));
            }
        }
    }
    best.map(|(_, name, side, nx, ny)| (name, side, nx, ny))
}

/// Map a peer-normalized exit fraction to a local cursor landing point.
/// Landing exactly on the boundary would instantly re-cross; step inward
/// along the axis where the peer actually lies outside the monitor.
pub fn return_point(mons: &[Rect], peer: Rect, nx: f64, ny: f64) -> (f64, f64) {
    let px = peer.x + nx.clamp(0.0, 1.0) * (peer.w - 1.0).max(1.0);
    let py = peer.y + ny.clamp(0.0, 1.0) * (peer.h - 1.0).max(1.0);
    let mut best: Option<(f64, Rect, f64, f64)> = None;
    for m in mons {
        let (cx, cy) = clamp(*m, px, py);
        let d2 = (cx - px).powi(2) + (cy - py).powi(2);
        if best.is_none_or(|b| d2 < b.0) {
            best = Some((d2, *m, cx, cy));
        }
    }
    let Some((_, m, mut x, mut y)) = best else {
        return (px, py);
    };
    if px < m.x {
        x = (x + 2.0).min(m.x + m.w - 2.0);
    } else if px > m.x + m.w - 1.0 {
        x = (x - 2.0).max(m.x + 1.0);
    }
    if py < m.y {
        y = (y + 2.0).min(m.y + m.h - 2.0);
    } else if py > m.y + m.h - 1.0 {
        y = (y - 2.0).max(m.y + 1.0);
    }
    (x, y)
}

/// Axis spans (along an edge) where local monitors actually face outward.
fn edge_spans(mons: &[Rect], side: &str, bounds: Rect) -> Vec<(f64, f64)> {
    mons.iter()
        .filter_map(|m| {
            if side == "left" && m.x == bounds.x
                || side == "right" && m.x + m.w == bounds.x + bounds.w
            {
                Some((m.y, m.y + m.h))
            } else if side == "top" && m.y == bounds.y
                || side == "bottom" && m.y + m.h == bounds.y + bounds.h
            {
                Some((m.x, m.x + m.w))
            } else {
                None
            }
        })
        .collect()
}

/// Keep the peer within the union band on the along-axis, then guarantee
/// real overlap with at least one outward-facing monitor span.
fn fit_along(pos: f64, length: f64, spans: &[(f64, f64)], lo: f64, hi: f64) -> f64 {
    let min_overlap = 0.25;
    let pos = pos.clamp(lo - length * (1.0 - min_overlap), hi - length * min_overlap);
    if spans.is_empty()
        || spans
            .iter()
            .any(|&(s, e)| (pos + length).min(e) - pos.max(s) > 0.0)
    {
        return pos.round();
    }
    let (s, e) = spans
        .iter()
        .copied()
        .min_by(|a, b| {
            let da = (pos - a.0).abs().min((pos + length - a.1).abs());
            let db = (pos - b.0).abs().min((pos + length - b.1).abs());
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or((lo, hi));
    let pos = pos.clamp(s - length * (1.0 - min_overlap), e - length * min_overlap);
    pos.round()
}

/// Magnet-snap a dropped peer flush to the union edge it sits on.
/// The side is chosen by direction, not distance: the peer centre is
/// projected into union-normalized space and the dominant axis wins.
pub fn snap_to_edge(peer: Rect, mons: &[Rect]) -> Rect {
    let b = union_bounds(mons);
    let cx = peer.x + peer.w / 2.0;
    let cy = peer.y + peer.h / 2.0;
    let nx = (cx - (b.x + b.w / 2.0)) / (b.w / 2.0);
    let ny = (cy - (b.y + b.h / 2.0)) / (b.h / 2.0);
    let side = if nx.abs() >= ny.abs() {
        if nx < 0.0 { "left" } else { "right" }
    } else if ny < 0.0 {
        "top"
    } else {
        "bottom"
    };
    let spans = edge_spans(mons, side, b);
    match side {
        "left" => Rect {
            x: b.x - peer.w,
            y: fit_along(peer.y, peer.h, &spans, b.y, b.y + b.h),
            ..peer
        },
        "right" => Rect {
            x: b.x + b.w,
            y: fit_along(peer.y, peer.h, &spans, b.y, b.y + b.h),
            ..peer
        },
        "top" => Rect {
            x: fit_along(peer.x, peer.w, &spans, b.x, b.x + b.w),
            y: b.y - peer.h,
            ..peer
        },
        _ => Rect {
            x: fit_along(peer.x, peer.w, &spans, b.x, b.x + b.w),
            y: b.y + b.h,
            ..peer
        },
    }
}

/// Magnetic snap like the OS display settings: pull a peer edge flush.
pub fn snap(peer: Rect, mons: &[Rect], threshold: f64) -> Rect {
    let mut dx: Option<f64> = None;
    let mut dy: Option<f64> = None;
    for m in mons {
        for edge_x in [m.x, m.x + m.w] {
            for peer_x in [peer.x, peer.x + peer.w] {
                let c = edge_x - peer_x;
                if c.abs() <= threshold && dx.is_none_or(|d| c.abs() < d.abs()) {
                    dx = Some(c);
                }
            }
        }
        for edge_y in [m.y, m.y + m.h] {
            for peer_y in [peer.y, peer.y + peer.h] {
                let c = edge_y - peer_y;
                if c.abs() <= threshold && dy.is_none_or(|d| c.abs() < d.abs()) {
                    dy = Some(c);
                }
            }
        }
    }
    Rect {
        x: peer.x + dx.unwrap_or(0.0),
        y: peer.y + dy.unwrap_or(0.0),
        ..peer
    }
}
