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
    /// Handshake done — the session handle Release() calls need. Sent as
    /// soon as the session exists so the capture loop never blocks on the
    /// (potentially consent-gated) negotiation.
    Session(OwnedObjectPath),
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

/// Calls the capture loop can make into the portal. The Release call runs
/// on its own thread+connection — a wedged D-Bus can never freeze the
/// capture loop (a grabbed mouse must always be releasable).
pub struct PortalHandle {
    session: OwnedObjectPath,
}

impl PortalHandle {
    pub fn new(session: OwnedObjectPath) -> Self {
        Self { session }
    }

    /// Release a held activation, optionally warping the cursor (used to
    /// land the pointer at the re-entry point on return).
    pub fn release(&self, activation_id: u32, pos: Option<(f64, f64)>) {
        let session = self.session.clone();
        let _ = thread::Builder::new()
            .name("pkvm-portal-release".into())
            .spawn(move || {
                let mut opts: HashMap<&str, Value> = HashMap::new();
                opts.insert("activation_id", Value::from(activation_id));
                if let Some((x, y)) = pos {
                    opts.insert("cursor_position", Value::from((x, y)));
                }
                let r = Connection::session().and_then(|conn| {
                    Proxy::new(&conn, BUS, PATH, IFACE)
                        .and_then(|p| p.call::<_, _, ()>("Release", &(&session, opts)))
                });
                let _ = r;
            });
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

/// Arm the InputCapture session on a dedicated thread — NEVER blocks the
/// caller. The consent dialog can hold the handshake for minutes, so all
/// progress arrives through `events` (Session → Ready → Edge…).
pub fn spawn(specs: Vec<Barrier>, events: Sender<PortalEvent>) -> Result<(), String> {
    if specs.is_empty() {
        return Err("no edge barriers".into());
    }
    let conn = Connection::session().map_err(|e| e.to_string())?;
    thread::Builder::new()
        .name("pkvm-portal".into())
        .spawn(move || run(conn, specs, events))
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn run(conn: Connection, specs: Vec<Barrier>, events: Sender<PortalEvent>) {
    if let Err(e) = session_loop(&conn, specs, &events) {
        let _ = events.send(PortalEvent::Error(e));
    }
    let _ = events.send(PortalEvent::Closed);
}

/// Which in-flight portal Request a `Response` signal answers — matched by
/// the signal's object path (v1 and v2 calls both return request handles).
#[derive(Debug, PartialEq)]
enum Pending {
    CreateSession,
    Start,
    GetZones,
    SetBarriers,
}

/// Call a Request-style method; the returned path is where its `Response`
/// signal lands.
fn request<B>(ic: &Proxy, method: &str, args: &B) -> Result<OwnedObjectPath, String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let r: OwnedObjectPath = ic
        .call(method, args)
        .map_err(|e| format!("{method}: {e}"))?;
    Ok(r)
}

/// Post-start setup shared by v1 and v2: open the EIS channel (its fd must
/// outlive the session or GNOME disables it) and kick off GetZones.
fn connect_eis_and_zones(
    ic: &Proxy,
    session: &OwnedObjectPath,
) -> Result<(OwnedObjectPath, Option<zbus::zvariant::OwnedFd>), String> {
    let eis = ic
        .call::<_, _, zbus::zvariant::OwnedFd>("ConnectToEIS", &(session, empty_opts()))
        .ok();
    let path = request(ic, "GetZones", &(session, empty_opts()))?;
    Ok((path, eis))
}

fn session_loop(
    conn: &Connection,
    specs: Vec<Barrier>,
    events: &Sender<PortalEvent>,
) -> Result<(), String> {
    let ic = Proxy::new(conn, BUS, PATH, IFACE).map_err(|e| e.to_string())?;
    let dbus = Proxy::new(conn, DBUS, "/org/freedesktop/DBus", DBUS).map_err(|e| e.to_string())?;

    for rule in [
        "type='signal',interface='org.freedesktop.portal.Request',member='Response'",
        "type='signal',interface='org.freedesktop.portal.InputCapture'",
        "type='signal',interface='org.freedesktop.portal.Session',member='Closed'",
    ] {
        let _: () = dbus.call("AddMatch", &(rule,)).map_err(|e| e.to_string())?;
    }
    let mut iter = MessageIterator::from(conn);

    // --- session negotiation: v2 direct reply, else v1 Request -----------
    let mut opts: Opts = HashMap::new();
    opts.insert("session_handle_token", Value::from("pkvmcapture"));
    opts.insert("handle_token", Value::from("pkvmhand"));
    // Capability bits are EIS device types (1=keyboard, 2=pointer, 4=touch) —
    // asking for anything outside SupportedCapabilities gets the session
    // rejected; omitting the key leaves the compositor's default.
    let caps: u32 = ic
        .call::<_, _, zbus::zvariant::OwnedValue>(
            "org.freedesktop.DBus.Properties.Get",
            &(IFACE, "SupportedCapabilities"),
        )
        .ok()
        .and_then(|v| v.try_into().ok())
        .unwrap_or(0);
    // Frontend's SupportedCapabilities can read 0 while the backend
    // (mutter) supports 15 — request kb+pointer unconditionally.
    let _ = caps;
    opts.insert("capabilities", Value::from(3u32));

    let mut session: Option<OwnedObjectPath> = None;
    let mut eis: Option<zbus::zvariant::OwnedFd> = None;
    // In-flight request path + what it means.
    let mut pending: Option<(OwnedObjectPath, Pending)> = None;

    match ic.call::<_, _, HashMap<String, OwnedValue>>("CreateSession2", &opts) {
        Ok(res) => {
            let s: OwnedObjectPath = res
                .get("session_handle")
                .and_then(|v| v.clone().try_into().ok())
                .ok_or("no session_handle in reply")?;
            let _ = events.send(PortalEvent::Session(s.clone()));
            session = Some(s);
        }
        Err(e) if e.to_string().contains("UnknownMethod") => {
            // xdg-desktop-portal <1.19-exposed API: every call answers via a
            // Request object's Response signal.
            let path = request(&ic, "CreateSession", &("", &opts))?;
            pending = Some((path, Pending::CreateSession));
        }
        Err(e) => return Err(e.to_string()),
    }
    if let Some(s) = &session {
        let mut start_opts = HashMap::new();
        start_opts.insert("persist_mode", Value::from(2u32));
        let path = request(&ic, "Start", &(s, "", start_opts))?;
        pending = Some((path, Pending::Start));
    }

    let mut zones_ready = false;

    let set_barriers =
        |zone_set: u32, session: &OwnedObjectPath| -> Result<OwnedObjectPath, String> {
            let specs: Vec<Opts> = specs
                .iter()
                .map(|b| {
                    let mut d = HashMap::new();
                    d.insert("barrier_id", Value::from(b.id));
                    d.insert("position", Value::from(b.rect));
                    d
                })
                .collect();
            request(
                &ic,
                "SetPointerBarriers",
                &(session, empty_opts(), specs, zone_set),
            )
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
            let path = header
                .path()
                .map(|p| p.as_str().to_string())
                .unwrap_or_default();
            let Some((pending_path, kind)) = pending.take() else {
                continue;
            };
            if pending_path.as_str() != path {
                // Not our request — put it back and keep listening.
                pending = Some((pending_path, kind));
                continue;
            }
            if response != 0 {
                return Err(format!("portal {kind:?} request denied ({response})"));
            }
            match kind {
                Pending::CreateSession => {
                    let s: OwnedObjectPath = results
                        .get("session_handle")
                        .and_then(|v| v.clone().try_into().ok())
                        .ok_or("no session_handle in CreateSession reply")?;
                    let _ = events.send(PortalEvent::Session(s.clone()));
                    // v1 sessions are started at creation — Start is v2-only.
                    let (path, fd) = connect_eis_and_zones(&ic, &s)?;
                    session = Some(s);
                    eis = fd;
                    pending = Some((path, Pending::GetZones));
                }
                Pending::Start => {
                    // Consent granted — hold the EIS channel open for the
                    // session's life, then fetch zone geometry.
                    let s = session.clone().ok_or("no session")?;
                    let (path, fd) = connect_eis_and_zones(&ic, &s)?;
                    eis = fd;
                    pending = Some((path, Pending::GetZones));
                }
                Pending::GetZones => {
                    let zs = u32_opt(&results, "zone_set").unwrap_or(0);
                    let path = set_barriers(zs, session.as_ref().ok_or("no session")?)?;
                    pending = Some((path, Pending::SetBarriers));
                }
                Pending::SetBarriers => {
                    if nonempty_array(&results, "failed_barriers") {
                        let _ = events.send(PortalEvent::Error("barriers rejected".into()));
                        continue;
                    }
                    let s = session.clone().ok_or("no session")?;
                    let _: () = ic
                        .call("Enable", &(&s, empty_opts()))
                        .map_err(|e| e.to_string())?;
                    if !zones_ready {
                        zones_ready = true;
                        let _ = events.send(PortalEvent::Ready);
                    }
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
                "ZonesChanged" => {
                    // Monitor layout moved — re-fetch zones, re-arm barriers.
                    if pending.is_none()
                        && zones_ready
                        && let Some(s) = &session
                        && let Ok(path) = request(&ic, "GetZones", &(s, empty_opts()))
                    {
                        pending = Some((path, Pending::GetZones));
                    }
                }
                "Disabled" => {
                    // Compositor turned capture off (e.g. shell restart) —
                    // the bridge re-Enabled in place; keep the session alive.
                    if let Some(s) = &session {
                        let _: zbus::Result<()> = ic.call("Enable", &(s, empty_opts()));
                    }
                }
                _ => {}
            }
        } else if iface == SES_IFACE && member == "Closed" {
            break;
        }
    }
    // The EIS fd must outlive the session loop's work — GNOME disables the
    // session the moment the channel closes. Held in scope until we exit.
    let _eis_keepalive = eis;
    Ok(())
}
