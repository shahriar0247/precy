//! Topology canvas — port of `ui.py`'s draggable layout editor.
//! Monitors of this machine render as filled boxes; each configured peer is
//! a box that snaps flush to the nearest monitor-union edge on drop. Drag to
//! move, double-click to rename, right-click (or select + Remove) to delete,
//! scroll to zoom, Fit resets the view.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use pkvm_protocol::geometry::{self, Rect};

use crate::config::Config;
use crate::session::LinkInfo;

#[derive(Default)]
struct TopoState {
    selected: Option<String>,
    drag_name: Option<String>,
    drag_off: (f64, f64),
    /// Live dragged rect (world coords, unsnapped until release).
    drag_rect: Option<Rect>,
    zoom: f64,
    pan: (f64, f64),
    links: Vec<LinkInfo>,
    /// Cached fit transform from the last draw (canvas → world math).
    fit: (f64, f64, f64), // scale, off_x, off_y
    counter: u32,
}

/// Shared handle — the Connection page owns the buttons that call in.
#[derive(Clone)]
pub struct Topology {
    pub widget: gtk::DrawingArea,
    cfg: Rc<RefCell<Config>>,
    state: Rc<RefCell<TopoState>>,
}

fn mons() -> Vec<Rect> {
    let m = geometry::monitors();
    if m.is_empty() {
        vec![Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        }]
    } else {
        m
    }
}

fn peer_rects(cfg: &Config) -> Vec<(String, Rect)> {
    cfg.host
        .peers
        .iter()
        .map(|(n, r)| {
            (
                n.clone(),
                Rect {
                    x: r[0] as f64,
                    y: r[1] as f64,
                    w: r[2] as f64,
                    h: r[3] as f64,
                },
            )
        })
        .collect()
}

/// Union of monitors + every peer box — the content to fit on screen.
fn world_bounds(cfg: &Config, st: &TopoState) -> Rect {
    let mut rects = mons();
    for (_, r) in peer_rects(cfg) {
        rects.push(r);
    }
    if let Some(r) = st.drag_rect {
        rects.push(r);
    }
    geometry::union_bounds(&rects)
}

fn world_to_canvas(st: &TopoState, x: f64, y: f64) -> (f64, f64) {
    let (s, ox, oy) = st.fit;
    (
        (x * s * st.zoom) + ox + st.pan.0,
        (y * s * st.zoom) + oy + st.pan.1,
    )
}

fn canvas_to_world(st: &TopoState, x: f64, y: f64) -> (f64, f64) {
    let (s, ox, oy) = st.fit;
    let s = s * st.zoom;
    if s.abs() < 1e-9 {
        return (0.0, 0.0);
    }
    ((x - ox - st.pan.0) / s, (y - oy - st.pan.1) / s)
}

fn hit(peers: &[(String, Rect)], st: &TopoState, wx: f64, wy: f64) -> Option<String> {
    if let (Some(name), Some(r)) = (&st.drag_name, &st.drag_rect)
        && geometry::inside(*r, wx, wy)
    {
        return Some(name.clone());
    }
    peers
        .iter()
        .rev()
        .find(|(_, r)| geometry::inside(*r, wx, wy))
        .map(|(n, _)| n.clone())
}

impl Topology {
    pub fn new(cfg: Rc<RefCell<Config>>) -> Self {
        let state = Rc::new(RefCell::new(TopoState {
            zoom: 1.0,
            ..Default::default()
        }));
        let area = gtk::DrawingArea::builder()
            .content_height(280)
            .vexpand(true)
            .hexpand(true)
            .build();

        // --- painting -------------------------------------------------------
        {
            let cfg = cfg.clone();
            let state = state.clone();
            area.set_draw_func(move |area, cr, w, h| {
                let cfg = cfg.borrow();
                let mut st = state.borrow_mut();
                let bounds = world_bounds(&cfg, &st);
                let margin = 24.0;
                let aw = bounds.w.max(1.0);
                let ah = bounds.h.max(1.0);
                let fit = ((w as f64 - margin * 2.0) / aw)
                    .min((h as f64 - margin * 2.0) / ah)
                    .max(0.01);
                let ox = (w as f64 - aw * fit * st.zoom) / 2.0 - bounds.x * fit * st.zoom;
                let oy = (h as f64 - ah * fit * st.zoom) / 2.0 - bounds.y * fit * st.zoom;
                st.fit = (fit, ox, oy);

                let host_name = gethostname::gethostname().to_string_lossy().into_owned();
                for (i, m) in mons().iter().enumerate() {
                    let (x, y) = world_to_canvas(&st, m.x, m.y);
                    let (x2, y2) = world_to_canvas(&st, m.x + m.w, m.y + m.h);
                    cr.rectangle(x, y, x2 - x, y2 - y);
                    cr.set_source_rgba(0.55, 0.6, 0.7, 0.22);
                    cr.fill_preserve().ok();
                    cr.set_source_rgba(0.55, 0.6, 0.7, 0.7);
                    cr.set_line_width(1.5);
                    cr.stroke().ok();
                    let label = if i == 0 {
                        format!("This machine · {host_name}")
                    } else {
                        format!("Monitor {}", i + 1)
                    };
                    cr.move_to(x + 8.0, y + 18.0);
                    cr.set_source_rgba(0.75, 0.78, 0.85, 0.9);
                    cr.set_font_size(13.0);
                    cr.show_text(&label).ok();
                }

                for (name, r0) in peer_rects(&cfg) {
                    let r = if st.drag_name.as_deref() == Some(name.as_str()) {
                        st.drag_rect.unwrap_or(r0)
                    } else {
                        r0
                    };
                    let (x, y) = world_to_canvas(&st, r.x, r.y);
                    let (x2, y2) = world_to_canvas(&st, r.x + r.w, r.y + r.h);
                    let selected = st.selected.as_deref() == Some(name.as_str());
                    let link = st.links.iter().find(|l| l.name == name);
                    cr.rectangle(x, y, x2 - x, y2 - y);
                    if selected {
                        cr.set_source_rgba(0.25, 0.5, 0.95, 0.4);
                    } else {
                        cr.set_source_rgba(0.25, 0.5, 0.95, 0.18);
                    }
                    cr.fill_preserve().ok();
                    cr.set_source_rgba(0.35, 0.55, 0.95, 0.9);
                    cr.set_line_width(if selected { 2.5 } else { 1.5 });
                    cr.stroke().ok();
                    cr.move_to(x + 8.0, y + 18.0);
                    cr.set_source_rgba(0.8, 0.85, 1.0, 0.95);
                    cr.set_font_size(13.0);
                    cr.show_text(&name).ok();
                    if let Some(l) = link {
                        let sub = if l.active {
                            "● sharing"
                        } else {
                            "● connected"
                        };
                        cr.move_to(x + 8.0, y2 - 8.0);
                        cr.set_source_rgba(0.4, 0.85, 0.45, 0.95);
                        cr.set_font_size(11.0);
                        cr.show_text(sub).ok();
                    }
                }

                if cfg.host.peers.is_empty() {
                    cr.set_font_size(13.0);
                    let hint = "No clients yet — click “Add client”, then drag the box to an edge";
                    let ext = cr.text_extents(hint).map(|e| e.width()).unwrap_or(0.0);
                    cr.move_to((w as f64 - ext) / 2.0, h as f64 - 16.0);
                    cr.set_source_rgba(0.6, 0.65, 0.75, 0.7);
                    cr.show_text(hint).ok();
                }
                area.queue_draw();
            });
        }

        // --- drag (move peer) -------------------------------------------------
        let drag = gtk::GestureDrag::new();
        {
            let cfg = cfg.clone();
            let state = state.clone();
            let area2 = area.clone();
            drag.connect_drag_begin(move |_, sx, sy| {
                let mut st = state.borrow_mut();
                let cfg = cfg.borrow();
                let (wx, wy) = canvas_to_world(&st, sx, sy);
                let peers = peer_rects(&cfg);
                if let Some(name) = hit(&peers, &st, wx, wy) {
                    let r = peers.iter().find(|(n, _)| *n == name).unwrap().1;
                    st.drag_name = Some(name.clone());
                    st.drag_off = (wx - r.x, wy - r.y);
                    st.drag_rect = Some(r);
                    st.selected = Some(name);
                    area2.queue_draw();
                }
            });
        }
        {
            let state = state.clone();
            let area2 = area.clone();
            drag.connect_drag_update(move |_, dx, dy| {
                let mut st = state.borrow_mut();
                let (Some(name), Some(r0)) = (st.drag_name.clone(), st.drag_rect) else {
                    return;
                };
                let _ = name;
                let (fit, _, _) = st.fit;
                let s = fit * st.zoom;
                if s.abs() < 1e-9 {
                    return;
                }
                st.drag_rect = Some(Rect {
                    x: r0.x + dx / s,
                    y: r0.y + dy / s,
                    ..r0
                });
                area2.queue_draw();
            });
        }
        {
            let cfg = cfg.clone();
            let state = state.clone();
            let area2 = area.clone();
            drag.connect_drag_end(move |_, _, _| {
                let mut st = state.borrow_mut();
                let Some(name) = st.drag_name.take() else {
                    return;
                };
                if let Some(r) = st.drag_rect.take() {
                    let snapped = geometry::snap_to_edge(r, &mons());
                    cfg.borrow_mut().host.peers.insert(
                        name,
                        [
                            snapped.x as i32,
                            snapped.y as i32,
                            snapped.w as i32,
                            snapped.h as i32,
                        ],
                    );
                }
                area2.queue_draw();
            });
        }
        area.add_controller(drag);

        // --- click (select / right-click remove / double-click rename) --------
        let click = gtk::GestureClick::new();
        click.set_button(0);
        {
            let cfg = cfg.clone();
            let state = state.clone();
            let area2 = area.clone();
            click.connect_pressed(move |gest, n_press, px, py| {
                let button = gest.current_button();
                let mut st = state.borrow_mut();
                let mut cfgm = cfg.borrow_mut();
                let (wx, wy) = canvas_to_world(&st, px, py);
                let peers = peer_rects(&cfgm);
                let name = hit(&peers, &st, wx, wy);
                match (button, n_press) {
                    (3, 1) => {
                        if let Some(n) = name {
                            cfgm.host.peers.remove(&n);
                            if st.selected.as_deref() == Some(n.as_str()) {
                                st.selected = None;
                            }
                        }
                    }
                    (1, 2) => {
                        if let Some(n) = name.clone() {
                            st.selected = Some(n.clone());
                            drop(cfgm);
                            drop(st);
                            rename_popover(&area2, &cfg, &state, &n, px, py);
                            return;
                        }
                    }
                    (1, _) => {
                        st.selected = name;
                    }
                    _ => {}
                }
                area2.queue_draw();
            });
        }
        area.add_controller(click);

        // --- scroll zoom ------------------------------------------------------
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        {
            let state = state.clone();
            let area2 = area.clone();
            scroll.connect_scroll(move |_, _dx, dy| {
                let mut st = state.borrow_mut();
                st.zoom = (st.zoom * if dy < 0.0 { 1.1 } else { 1.0 / 1.1 }).clamp(0.2, 8.0);
                area2.queue_draw();
                glib::Propagation::Proceed
            });
        }
        area.add_controller(scroll);

        Self {
            widget: area,
            cfg,
            state,
        }
    }

    /// "+ Add client" — a box at the configured default edge, snapped flush.
    pub fn add_peer(&self) {
        let mut cfg = self.cfg.borrow_mut();
        let mut st = self.state.borrow_mut();
        st.counter += 1;
        let mut name = format!("client-{}", st.counter);
        while cfg.host.peers.contains_key(&name) {
            st.counter += 1;
            name = format!("client-{}", st.counter);
        }
        let m = mons();
        let mut r =
            geometry::default_peer(&m, &cfg.host.side, cfg.host.peer_align, cfg.host.peer_span);
        r.w = cfg.host.peer_size[0] as f64;
        r.h = cfg.host.peer_size[1] as f64;
        let r = geometry::snap_to_edge(r, &m);
        cfg.host.peers.insert(
            name.clone(),
            [r.x as i32, r.y as i32, r.w as i32, r.h as i32],
        );
        st.selected = Some(name);
        self.widget.queue_draw();
    }

    pub fn remove_selected(&self) {
        if let Some(name) = self.state.borrow().selected.clone() {
            self.cfg.borrow_mut().host.peers.remove(&name);
            self.state.borrow_mut().selected = None;
            self.widget.queue_draw();
        }
    }

    pub fn zoom_step(&self, dz: f64) {
        let mut st = self.state.borrow_mut();
        st.zoom = (st.zoom + dz).clamp(0.2, 8.0);
        self.widget.queue_draw();
    }

    pub fn zoom_reset(&self) {
        let mut st = self.state.borrow_mut();
        st.zoom = 1.0;
        st.pan = (0.0, 0.0);
        self.widget.queue_draw();
    }

    /// Live link snapshot → connected/sharing badges on the boxes.
    pub fn set_links(&self, links: Vec<LinkInfo>) {
        self.state.borrow_mut().links = links;
        self.widget.queue_draw();
    }
}

fn rename_popover(
    area: &gtk::DrawingArea,
    cfg: &Rc<RefCell<Config>>,
    state: &Rc<RefCell<TopoState>>,
    name: &str,
    px: f64,
    py: f64,
) {
    let entry = gtk::Entry::builder().text(name).build();
    let pop = gtk::Popover::builder().child(&entry).build();
    pop.set_parent(area);
    pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(px as i32, py as i32, 1, 1)));
    {
        let cfg = cfg.clone();
        let state = state.clone();
        let area = area.clone();
        let old = name.to_string();
        let pop2 = pop.clone();
        entry.connect_activate(move |e| {
            let new = e.text().to_string();
            pop2.popdown();
            if !new.is_empty()
                && new != old
                && new
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
                && new.len() <= 32
            {
                let mut cfg = cfg.borrow_mut();
                if let Some(r) = cfg.host.peers.remove(&old) {
                    cfg.host.peers.insert(new.clone(), r);
                }
                if state.borrow().selected.as_deref() == Some(old.as_str()) {
                    state.borrow_mut().selected = Some(new);
                }
            }
            area.queue_draw();
        });
    }
    pop.popup();
}
