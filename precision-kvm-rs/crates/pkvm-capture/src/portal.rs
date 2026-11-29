//! `org.freedesktop.portal.InputCapture` over `zbus` — a direct port of
//! `portal_bridge.py` (which ran as a PyGObject subprocess; zbus needs none).
//!
//! Wayland gives clients no global cursor position, so the evdev capture
//! guesses with a virtual cursor that drifts away from the real one. This
//! asks the compositor instead: pointer barriers on the zone boundary emit
//! `Activated` with the true position, so crossings are exact and never
//! phantom. An Activated barrier stays captured until `Release`d or the peer
//! Deactivates; releasing with a cursor position warps the real cursor to
//! the re-entry point.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use pkvm_protocol::geometry::Rect;
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const BUS: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const IFACE: &str = "org.freedesktop.portal.InputCapture";
const REQ_IFACE: &str = "org.freedesktop.portal.Request";
const SES_IFACE: &str = "org.freedesktop.portal.Session";
const DBUS: &str = "org.freedesktop.DBus";

/// A pointer barrier on the zone boundary (portal `(iiii)` position).
#[derive(Debug, Clone)]
pub struct Barrier {
    pub id: u32,
    pub peer: String,
    pub side: &'static str,
    pub rect: (i32, i32, i32, i32), // x1, y1, x2, y2
}

/// Events the portal thread reports back to the capture loop.
#[derive(Debug)]
pub enum PortalEvent {
    /// Session armed — barriers set, compositor will report crossings.
    Ready,
    /// `Activated`: cursor pressed a barrier. `(barrier_id, activation_id, x, y)`.
    Edge {
        barrier_id: u32,
        activation_id: u32,
        x: f64,
        y: f64,
    },
    /// `Deactivated`: a held activation ended compositor-side.
    EdgeEnd {
        activation_id: u32,
    },
    /// Session closed or the call chain failed.
    Closed,
    Error(String),
}

/// Calls the capture loop can make into the portal (D-Bus, ~ms each).
pub struct PortalHandle {
    conn: Connection,
    session: OwnedObjectPath,
}

impl PortalHandle {
    /// Release a held activation, optionally warping the cursor (used to
    /// land the pointer at the re-entry point on return).
    pub fn release(&self, activation_id: u32, pos: Option<(f64, f64)>) {
        let mut opts: HashMap<&str, Value> = HashMap::new();
        opts.insert("activation_id", Value::from(activation_id));
        if let Some((x, y)) = pos {
            opts.insert("cursor_position", Value::from((x, y)));
        }
        let r: zbus::Result<()> = self
            .ic()
            .and_then(|p| p.call("Release", &(&self.session, opts)));
        let _ = r;
    }

    fn ic(&self) -> zbus::Result<Proxy<'_>> {
        Proxy::new(&self.conn, BUS, PATH, IFACE)
    }
}

/// True on Wayland with a portal offering InputCapture (a failed `Get`
/// means the backend — e.g. GNOME — has none, so evdev owns the edges).
pub fn capable() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return false;
    }
    let Ok(conn) = Connection::session() else {
        return false;
    };
    let Ok(props) = Proxy::new(&conn, BUS, PATH, "org.freedesktop.DBus.Properties") else {
        return false;
    };
    props
        .call::<_, _, OwnedValue>("Get", &(IFACE, "version"))
        .is_ok()
}

/// Map each peer's facing edge onto a portal pointer barrier — port of
/// `linux_capture.py::portal_barriers`. Barriers sit exactly on the
/// outside boundary of the zone union and span only the edge segment the
/// peer actually overlaps.
pub fn barriers(peers: &[(String, Rect)], bounds: Rect) -> Vec<Barrier> {
    let (bx, by, bw, bh) = (bounds.x, bounds.y, bounds.w, bounds.h);
    let mut out = Vec::new();
    let mut bid = 0;
    for (name, p) in peers {
        let lo_y = by.max(p.y);
        let hi_y = (by + bh - 1.0).min(p.y + p.h - 1.0);
        let lo_x = bx.max(p.x);
        let hi_x = (bx + bw - 1.0).min(p.x + p.w - 1.0);
        let (cx, cy) = (p.x + p.w / 2.0, p.y + p.h / 2.0);
        let (side, seg) = if cx < bx && lo_y <= hi_y {
            ("left", (bx, lo_y, bx, hi_y))
        } else if cx >= bx + bw && lo_y <= hi_y {
            ("right", (bx + bw, lo_y, bx + bw, hi_y))
        } else if cy < by && lo_x <= hi_x {
            ("top", (lo_x, by, hi_x, by))
        } else if cy >= by + bh && lo_x <= hi_x {
            ("bottom", (lo_x, by + bh, hi_x, by + bh))
        } else {
            continue; // peer isn't flush with any edge — nowhere to cross
        };
        bid += 1;
        out.push(Barrier {
            id: bid,
            peer: name.clone(),
            side,
            rect: (seg.0 as i32, seg.1 as i32, seg.2 as i32, seg.3 as i32),
        });
    }
    out
}

type Opts<'a> = HashMap<&'a str, Value<'a>>;

fn empty_opts<'a>() -> Opts<'a> {
    HashMap::new()
}

fn u32_opt(res: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
    res.get(key)?.downcast_ref::<u32>().ok()
}

fn pair_opt(res: &HashMap<String, OwnedValue>, key: &str) -> Option<(f64, f64)> {
    let v = res.get(key)?;
    let Value::Structure(s) = &**v else {
        return None;
    };
    let f = s.fields();
    let (x, y) = (
        f.first()?.downcast_ref::<f64>().ok()?,
        f.get(1)?.downcast_ref::<f64>().ok()?,
    );
    Some((x, y))
}

fn nonempty_array(res: &HashMap<String, OwnedValue>, key: &str) -> bool {
    match res.get(key).map(|v| &**v) {
        Some(Value::Array(a)) => !a.is_empty(),
        _ => false,
    }
}

/// Arm the InputCapture session on a dedicated thread. Blocks only while
/// the D-Bus connection and `CreateSession2` answer (~ms); the consent
/// dialog delay comes *after*, inside the thread, which reports through
/// `events`.
pub fn spawn(specs: Vec<Barrier>, events: Sender<PortalEvent>) -> Result<PortalHandle, String> {
    if specs.is_empty() {
        return Err("no edge barriers".into());
    }
    let conn = Connection::session().map_err(|e| e.to_string())?;
    let thread_conn = conn.clone();
    let (setup_tx, setup_rx) = std::sync::mpsc::channel();
    thread::Builder::new()
        .name("pkvm-portal".into())
        .spawn(move || run(thread_conn, specs, events, setup_tx))
        .map_err(|e| e.to_string())?;
    let session = setup_rx
        .recv_timeout(Duration::from_secs(15))
        .map_err(|_| "portal session setup timed out".to_string())??;
    Ok(PortalHandle { conn, session })
}

fn run(
    conn: Connection,
    specs: Vec<Barrier>,
    events: Sender<PortalEvent>,
    setup_tx: Sender<Result<OwnedObjectPath, String>>,
) {
    if let Err(e) = session_loop(&conn, specs, &events, setup_tx) {
        let _ = events.send(PortalEvent::Error(e));
    }
    let _ = events.send(PortalEvent::Closed);
}

fn session_loop(
    conn: &Connection,
    specs: Vec<Barrier>,
    events: &Sender<PortalEvent>,
    setup_tx: Sender<Result<OwnedObjectPath, String>>,
) -> Result<(), String> {
    let ic = Proxy::new(conn, BUS, PATH, IFACE).map_err(|e| e.to_string())?;
    let dbus = Proxy::new(conn, DBUS, "/org/freedesktop/DBus", DBUS).map_err(|e| e.to_string())?;

    // Subscribe like the Python bridge's three signal_subscribe calls.
    for rule in [
        "type='signal',interface='org.freedesktop.portal.Request',member='Response'",
        "type='signal',interface='org.freedesktop.portal.InputCapture'",
        "type='signal',interface='org.freedesktop.portal.Session',member='Closed'",
    ] {
        let _: () = dbus.call("AddMatch", &(rule,)).map_err(|e| e.to_string())?;
    }
    let mut iter = MessageIterator::from(conn);

    // --- session negotiation -------------------------------------------
    let mut opts: Opts = HashMap::new();
    opts.insert("session_handle_token", Value::from("pkvmcapture"));
    opts.insert("handle_token", Value::from("pkvmhand"));
    opts.insert("capabilities", Value::from(15u32)); // keyboard+pointer+touch
    let res: HashMap<String, OwnedValue> = ic
        .call("CreateSession2", &opts)
        .map_err(|e| e.to_string())?;
    let session: OwnedObjectPath = res
        .get("session_handle")
        .and_then(|v| v.clone().try_into().ok())
        .ok_or("no session_handle in reply")?;
    let _ = setup_tx.send(Ok(session.clone()));

    let mut start_opts = HashMap::new();
    start_opts.insert("persist_mode", Value::from(2u32));
    let _: () = ic
        .call("Start", &(&session, "", start_opts))
        .map_err(|e| e.to_string())?;

    // --- state machine driven by signals, exactly like req_signal() -----
    let mut started = false;
    let mut zones_ready = false;

    let set_barriers = |zone_set: u32| -> Result<(), String> {
        let specs: Vec<Opts> = specs
            .iter()
            .map(|b| {
                let mut d = HashMap::new();
                d.insert("barrier_id", Value::from(b.id));
                d.insert("position", Value::from(b.rect));
                d
            })
            .collect();
        let _: () = ic
            .call(
                "SetPointerBarriers",
                &(&session, empty_opts(), specs, zone_set),
            )
            .map_err(|e| e.to_string())?;
        ic.call("Enable", &(&session, empty_opts()))
            .map_err(|e| e.to_string())
    };

    for msg in &mut iter {
        let Ok(msg) = msg else { continue };
        let header = msg.header();
        let Some(iface) = header.interface() else {
            continue;
        };
        let iface = iface.as_str();
        let Some(member) = header.member() else {
            continue;
        };
        let member = member.as_str();

        if iface == REQ_IFACE && member == "Response" {
            let Ok((response, results)) = msg
                .body()
                .deserialize::<(u32, HashMap<String, OwnedValue>)>()
            else {
                continue;
            };
            if response != 0 {
                let e = format!("portal request failed ({response})");
                if !started {
                    return Err(e);
                }
                let _ = events.send(PortalEvent::Error(e));
                continue;
            }
            if u32_opt(&results, "capabilities").is_some() && !started {
                started = true;
                let _fd: zbus::zvariant::OwnedFd = ic
                    .call("ConnectToEIS", &(&session, empty_opts()))
                    .map_err(|e| e.to_string())?;
                let _: () = ic
                    .call("GetZones", &(&session, empty_opts()))
                    .map_err(|e| e.to_string())?;
            } else if let Some(zs) = u32_opt(&results, "zone_set") {
                if nonempty_array(&results, "failed_barriers") {
                    let _ = events.send(PortalEvent::Error("barriers rejected".into()));
                    continue;
                }
                set_barriers(zs)?; // also re-arms after layout changes
                if !zones_ready {
                    zones_ready = true;
                    let _ = events.send(PortalEvent::Ready);
                }
            }
        } else if iface == IFACE {
            let Ok((_s, opts)) = msg
                .body()
                .deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>()
            else {
                continue;
            };
            match member {
                "Activated" => {
                    let aid = u32_opt(&opts, "activation_id").unwrap_or(0);
                    let bid = u32_opt(&opts, "barrier_id").unwrap_or(0);
                    let (x, y) = pair_opt(&opts, "cursor_position").unwrap_or((0.0, 0.0));
                    let _ = events.send(PortalEvent::Edge {
                        barrier_id: bid,
                        activation_id: aid,
                        x,
                        y,
                    });
                }
                "Deactivated" => {
                    let _ = events.send(PortalEvent::EdgeEnd {
                        activation_id: u32_opt(&opts, "activation_id").unwrap_or(0),
                    });
                }
                "Disabled" => {
                    // Compositor turned capture off (e.g. shell restart) —
                    // the bridge re-Enabled in place; keep the session alive.
                    let _: zbus::Result<()> = ic.call("Enable", &(&session, empty_opts()));
                }
                _ => {}
            }
        } else if iface == SES_IFACE && member == "Closed" {
            break;
        }
    }
    Ok(())
}
