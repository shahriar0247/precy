//! Focus-scoped viewer input over the same acknowledged encrypted input protocol.
use crate::wire::{Packet, Position, Transition, Wire};
use rdev::EventType;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    net::{SocketAddr, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
struct State {
    pending: VecDeque<(EventType, Option<(f64, f64)>)>,
    position: Option<(f64, f64)>,
    lease: Instant,
    status: Value,
}
#[derive(Clone, Copy, serde::Deserialize)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
pub struct Controller {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Controller {
    pub fn start(host: &str, port: u16, key: &str, region: Option<Region>) -> Result<Self, String> {
        if region.is_some_and(|region| {
            region.width == 0
                || region.height == 0
                || region.x as u64 + region.width as u64 > 32768
                || region.y as u64 + region.height as u64 > 32768
        }) {
            return Err("Invalid remote display region".into());
        }
        let address = (host, port)
            .to_socket_addrs()
            .map_err(|error| error.to_string())?
            .find(SocketAddr::is_ipv4)
            .ok_or("No IPv4 address for remote input")?;
        let wire = Wire::new(0, key)?;
        let state = Arc::new(Mutex::new(State {
            pending: VecDeque::new(),
            position: None,
            lease: Instant::now(),
            status: json!({"state":"connecting"}),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, stopping) = (state.clone(), stop.clone());
        let worker = thread::spawn(move || run(wire, address, region, &shared, &stopping));
        Ok(Self {
            state,
            stop,
            worker: Some(worker),
        })
    }
    pub fn status(&self) -> Value {
        self.state.lock().unwrap().status.clone()
    }
    pub fn input(
        &self,
        event: Option<EventType>,
        position: Option<(f64, f64)>,
    ) -> Result<(), String> {
        if position.is_some_and(|(x, y)| {
            !x.is_finite()
                || !y.is_finite()
                || !(0.0..=1.0).contains(&x)
                || !(0.0..=1.0).contains(&y)
        }) {
            return Err("Pointer position must be within the viewer".into());
        }
        let mut state = self.state.lock().unwrap();
        if state.status["state"] == "ended" {
            return Err(state.status["error"]
                .as_str()
                .unwrap_or("Remote control ended; enable it again")
                .into());
        }
        state.lease = Instant::now();
        if let Some(position) = position {
            state.position = Some(position)
        }
        if let Some(event) = event {
            if matches!(event, EventType::MouseMove { .. }) {
                return Err("Use normalized position for viewer pointer motion".into());
            }
            if state.pending.len() >= 128 {
                self.stop.store(true, Ordering::Release);
                return Err(
                    "Remote input queue is full; control stopped to release held input".into(),
                );
            }
            let position = state.position;
            state.pending.push_back((event, position));
        }
        Ok(())
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn pixel(
    position: Option<(f64, f64)>,
    size: (u32, u32),
    region: Option<Region>,
) -> Option<Position> {
    let region = region.unwrap_or(Region {
        x: 0,
        y: 0,
        width: size.0,
        height: size.1,
    });
    position.map(|(x, y)| {
        (
            region.x + (x * (region.width.saturating_sub(1)) as f64).round() as u32,
            region.y + (y * (region.height.saturating_sub(1)) as f64).round() as u32,
        )
    })
}
fn run(
    mut wire: Wire,
    address: SocketAddr,
    region: Option<Region>,
    state: &Mutex<State>,
    stop: &AtomicBool,
) {
    let mut challenge = None;
    let mut size = (1, 1);
    let mut events = VecDeque::<Transition>::new();
    let mut next = 0;
    let mut last_reply = Instant::now();
    let mut last_hello = Instant::now() - Duration::from_secs(1);
    let mut last_seq = 0;
    let mut peer_session = None;
    let started = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if state.lock().unwrap().lease.elapsed() > Duration::from_secs(1) {
            break;
        }
        if challenge.is_some() && last_reply.elapsed() > Duration::from_millis(350) {
            // Never carry a held key into a different receiver challenge.
            break;
        }
        if challenge.is_none() && started.elapsed() > Duration::from_secs(3) {
            state.lock().unwrap().status = json!({"state":"ended","error":"Remote input did not answer. Start its Client session and grant input permission."});
            return;
        }
        while let Ok(Some((from, session, seq, packet))) = wire.receive() {
            if from != address {
                continue;
            }
            if let Packet::Ready {
                host,
                challenge: remote,
                width,
                height,
                ack,
                can_inject,
            } = packet
            {
                if host != wire.session
                    || peer_session.is_some_and(|previous| previous != session)
                    || seq <= last_seq
                {
                    continue;
                }
                peer_session = Some(session);
                last_seq = seq;
                if !can_inject {
                    state.lock().unwrap().status = json!({"state":"ended","error":"The remote computer has not granted input injection permission."});
                    return;
                }
                if challenge.is_some_and(|previous| previous != remote) {
                    break;
                }
                if region.is_some_and(|region| {
                    region.x as u64 + region.width as u64 > width as u64
                        || region.y as u64 + region.height as u64 > height as u64
                }) {
                    state.lock().unwrap().status = json!({"state":"ended","error":"Stream and input display geometry differ. Restart the remote Client session and reopen the stream."});
                    return;
                }
                challenge = Some(remote);
                size = (width.max(1), height.max(1));
                last_reply = Instant::now();
                while events.front().is_some_and(|event| event.id <= ack) {
                    events.pop_front();
                }
                state.lock().unwrap().status =
                    json!({"state":"controlling","width":width,"height":height});
            }
        }
        let mut shared = state.lock().unwrap();
        if let Some(challenge) = challenge {
            while let Some((event, position)) = shared.pending.pop_front() {
                next += 1;
                events.push_back(Transition {
                    id: next,
                    event,
                    position: pixel(position, size, region),
                });
            }
            if events.len() > 128 {
                break;
            }
            wire.send(
                address,
                &Packet::Input {
                    challenge,
                    position: pixel(shared.position, size, region),
                    events: events.iter().take(24).copied().collect(),
                },
            );
        } else if last_hello.elapsed() > Duration::from_millis(100) {
            wire.send(address, &Packet::Hello);
            last_hello = Instant::now();
        }
        drop(shared);
        thread::sleep(Duration::from_millis(2));
    }
    // Closing the socket stops heartbeats; the production receiver releases
    // every held input after its bounded disconnect timeout.
    state.lock().unwrap().status = json!({"state":"ended"});
    crate::diagnostics::event("viewer_control.ended", json!({"disconnect_release":true}));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalized_pointer_uses_receiver_logical_dimensions() {
        assert_eq!(
            super::pixel(Some((1.0, 0.5)), (1936, 1210), None),
            Some((1935, 605))
        );
        assert_eq!(super::pixel(Some((0.0, 0.0)), (1, 1), None), Some((0, 0)));
        assert_eq!(
            super::pixel(
                Some((0.5, 0.5)),
                (4000, 2000),
                Some(Region {
                    x: 2000,
                    y: 200,
                    width: 1000,
                    height: 800
                })
            ),
            Some((2500, 600))
        );
    }

    #[test]
    fn viewer_retries_unacknowledged_transitions_and_expires_focus_lease() {
        let key = hex::encode(rand::random::<[u8; 32]>());
        let mut receiver = Wire::bind(("127.0.0.1", 0), &key).unwrap();
        let port = receiver.socket.local_addr().unwrap().port();
        let controller = Controller::start("127.0.0.1", port, &key, None).unwrap();
        let challenge = rand::random();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut deliveries = 0;
        let mut ack = 0;
        let mut queued = false;
        while Instant::now() < deadline {
            if let Ok(Some((address, host, _, packet))) = receiver.receive() {
                match packet {
                    Packet::Hello => receiver.send(
                        address,
                        &Packet::Ready {
                            host,
                            challenge,
                            width: 1936,
                            height: 1210,
                            ack,
                            can_inject: true,
                        },
                    ),
                    Packet::Input {
                        challenge: sent,
                        position,
                        events,
                    } => {
                        assert_eq!(sent, challenge);
                        if !queued {
                            controller
                                .input(
                                    Some(EventType::ButtonPress(rdev::Button::Left)),
                                    Some((1.0, 0.5)),
                                )
                                .unwrap();
                            queued = true;
                        }
                        if let Some(event) = events.first() {
                            assert_eq!(event.id, 1);
                            assert_eq!(event.position, Some((1935, 605)));
                            assert_eq!(position, Some((1935, 605)));
                            deliveries += 1;
                            // Simulate losing the first transition's ACK.
                            if deliveries > 1 {
                                ack = 1;
                            }
                        }
                        receiver.send(
                            address,
                            &Packet::Ready {
                                host,
                                challenge,
                                width: 1936,
                                height: 1210,
                                ack,
                                can_inject: true,
                            },
                        );
                    }
                    _ => {}
                }
            }
            if controller.status()["state"] == "ended" {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        assert!(deliveries >= 2, "lost ACK must cause retransmission");
        assert_eq!(ack, 1);
        assert_eq!(
            controller.status()["state"],
            "ended",
            "webview focus lease must expire without renewal"
        );
        drop(controller);
    }
}
