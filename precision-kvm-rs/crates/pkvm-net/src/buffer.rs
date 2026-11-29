//! Bounded, coalescing event buffer — the QoS heart of the input path.
//!
//! Semantics ported 1:1 from Python `EventBuffer`:
//! - adjacent `Move` events merge into one accumulated delta;
//! - the writer drains at `rate_hz`; a discrete event wakes it immediately;
//! - moves older than `max_age_ms` are dropped (replayed late, they're junk);
//! - discrete events are never dropped by age — a lost key release hangs the
//!   remote, so overflow of discrete events kills the link instead.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use pkvm_protocol::{Event, Frame};

/// One drained queue item. `Control` frames are barriers — they ride the
/// same FIFO as input so an `Activate`/`Deactivate` can never overtake the
/// events that preceded it (Python put activate dicts into this same queue).
#[derive(Debug, Clone, PartialEq)]
pub enum Buffered {
    Event(Event),
    /// Boxed: `Frame`'s Activate/Events variants are ~10x an `Event`'s size
    /// and controls are rare — keep the queue's inline footprint small.
    Control(Box<Frame>),
}

#[derive(Debug, thiserror::Error)]
pub enum BackpressureError {
    #[error("input queue overflow; release remote keys and reconnect")]
    Overflow,
    #[error("input queue exceeded latency limit")]
    LatencyLimit,
    #[error("input buffer closed")]
    Closed,
}

#[derive(Debug, Default, Clone)]
pub struct Metrics {
    pub sent_events: u64,
    pub sent_frames: u64,
    pub coalesced_moves: u64,
    pub queue_high_water: usize,
    pub max_queue_ms: f64,
    pub dropped_stale_moves: u64,
}

struct State {
    items: VecDeque<(Instant, Buffered)>,
    closed: bool,
    next_due: Instant,
}

pub struct EventBuffer {
    rate_hz: u32,
    max_events: usize,
    max_age: Duration,
    stall_limit: Duration,
    state: Mutex<State>,
    cond: Condvar,
    metrics: Mutex<Metrics>,
}

impl EventBuffer {
    pub fn new(rate_hz: u32, max_events: usize, max_age: Duration) -> Self {
        assert!((30..=1000).contains(&rate_hz) && max_events >= 2 && !max_age.is_zero());
        Self {
            rate_hz,
            max_events,
            max_age,
            stall_limit: Duration::from_secs(2),
            state: Mutex::new(State {
                items: VecDeque::new(),
                closed: false,
                next_due: Instant::now(),
            }),
            cond: Condvar::new(),
            metrics: Mutex::new(Metrics::default()),
        }
    }

    /// Override the discrete-stall limit — how old the oldest *discrete* event
    /// may get before the link fails closed (default 2s, same as Python).
    pub fn with_stall_limit(mut self, limit: Duration) -> Self {
        self.stall_limit = limit;
        self
    }

    fn is_move(item: &Buffered) -> bool {
        matches!(item, Buffered::Event(Event::Move { .. }))
    }

    /// Control barriers have discrete semantics — flush immediately, never
    /// stale-dropped, and a stalled one kills the link like a held key.
    fn is_discrete(item: &Buffered) -> bool {
        !Self::is_move(item)
    }

    /// Queue an event. Merges into a preceding `Move` when possible.
    pub fn put(&self, event: Event) -> Result<(), BackpressureError> {
        self.put_item(Buffered::Event(event))
    }

    /// Queue a session control frame (Activate/Deactivate/Return) in-order.
    pub fn put_control(&self, frame: Frame) -> Result<(), BackpressureError> {
        self.put_item(Buffered::Control(Box::new(frame)))
    }

    fn put_item(&self, item: Buffered) -> Result<(), BackpressureError> {
        let mut s = self.state.lock().unwrap();
        if s.closed {
            return Err(BackpressureError::Closed);
        }
        if let Buffered::Event(Event::Move { dx: nx, dy: ny }) = item
            && let Some((_, Buffered::Event(Event::Move { dx, dy }))) = s.items.back_mut()
        {
            *dx += nx;
            *dy += ny;
            self.metrics.lock().unwrap().coalesced_moves += 1;
            self.cond.notify_all();
            return Ok(());
        }
        if s.items.len() >= self.max_events {
            if Self::is_move(&item) {
                // Queue is full of discrete events — replace the stalest
                // queued move instead of dying, matching the Python version.
                for (_, queued) in s.items.iter_mut() {
                    if Self::is_move(queued) {
                        *queued = item;
                        self.cond.notify_all();
                        return Ok(());
                    }
                }
                self.metrics.lock().unwrap().dropped_stale_moves += 1;
                return Ok(());
            }
            s.closed = true;
            s.items.clear();
            self.cond.notify_all();
            return Err(BackpressureError::Overflow);
        }
        s.items.push_back((Instant::now(), item));
        let mut m = self.metrics.lock().unwrap();
        m.queue_high_water = m.queue_high_water.max(s.items.len());
        self.cond.notify_all();
        Ok(())
    }

    /// Drain one batch, waiting up to `timeout`. Discrete items (incl.
    /// control barriers) flush immediately; moves wait for the rate slot.
    pub fn next_batch(&self, timeout: Duration) -> Result<Vec<Buffered>, BackpressureError> {
        let deadline = Instant::now() + timeout;
        let mut s = self.state.lock().unwrap();
        loop {
            if s.closed {
                return Err(BackpressureError::Closed);
            }
            let now = Instant::now();
            if !s.items.is_empty() {
                let age = now.duration_since(s.items[0].0);
                {
                    let mut m = self.metrics.lock().unwrap();
                    m.max_queue_ms = m.max_queue_ms.max(age.as_secs_f64() * 1000.0);
                }
                if age > self.max_age {
                    s.items.retain(|(stamp, item)| {
                        if Self::is_move(item) && now.duration_since(*stamp) > self.max_age {
                            self.metrics.lock().unwrap().dropped_stale_moves += 1;
                            false
                        } else {
                            true
                        }
                    });
                    if let Some((stamp, _)) = s.items.front()
                        && now.duration_since(*stamp) > self.stall_limit
                    {
                        s.closed = true;
                        s.items.clear();
                        self.cond.notify_all();
                        return Err(BackpressureError::LatencyLimit);
                    }
                }
                let discrete = s.items.iter().any(|(_, e)| Self::is_discrete(e));
                if discrete || now >= s.next_due {
                    let batch: Vec<Buffered> = s.items.drain(..).map(|(_, e)| e).collect();
                    let period = Duration::from_secs_f64(1.0 / self.rate_hz as f64);
                    s.next_due = if now.duration_since(s.next_due) < period {
                        s.next_due + period
                    } else {
                        now + period
                    };
                    return Ok(batch);
                }
                let wait = (s.next_due - now).min(deadline - now);
                s = self.cond.wait_timeout(s, wait).unwrap().0;
            } else {
                s = self.cond.wait_timeout(s, deadline - now).unwrap().0;
            }
            if Instant::now() >= deadline {
                return Ok(Vec::new());
            }
        }
    }

    pub fn close(&self) {
        let mut s = self.state.lock().unwrap();
        s.closed = true;
        s.items.clear();
        self.cond.notify_all();
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    //! Ports of `tests/test_transport.py`'s `EventBuffer` cases — same
    //! invariants: coalescing preserves distance, discrete events never
    //! silently drop, stall kills the link not the keys.

    use super::*;
    use std::thread;

    fn b(event: Event) -> Buffered {
        Buffered::Event(event)
    }

    fn key(down: bool) -> Event {
        Event::Key {
            vk: 0,
            scan: 30,
            extended: false,
            down,
        }
    }

    fn mv(dx: f64, dy: f64) -> Event {
        Event::Move { dx, dy }
    }

    #[test]
    fn adjacent_motion_preserves_distance_and_key_order() {
        let buffer = EventBuffer::new(120, 4096, Duration::from_millis(100));
        for _ in 0..10_000 {
            buffer.put(mv(1.0, -2.0)).unwrap();
        }
        buffer
            .put(Event::Button {
                code: 1,
                down: true,
            })
            .unwrap();
        buffer.put(mv(7.0, 8.0)).unwrap();
        buffer
            .put(Event::Button {
                code: 1,
                down: false,
            })
            .unwrap();
        assert_eq!(
            buffer.next_batch(Duration::ZERO).unwrap(),
            vec![
                b(Event::Move {
                    dx: 10000.0,
                    dy: -20000.0
                }),
                b(Event::Button {
                    code: 1,
                    down: true
                }),
                b(Event::Move { dx: 7.0, dy: 8.0 }),
                b(Event::Button {
                    code: 1,
                    down: false
                }),
            ]
        );
        assert_eq!(buffer.metrics().coalesced_moves, 9999);
        assert_eq!(buffer.metrics().queue_high_water, 4);
    }

    #[test]
    fn overflow_fails_closed() {
        let buffer = EventBuffer::new(120, 2, Duration::from_millis(100));
        buffer.put(key(true)).unwrap();
        buffer.put(key(false)).unwrap();
        assert!(matches!(
            buffer.put(key(true)),
            Err(BackpressureError::Overflow)
        ));
        assert!(matches!(
            buffer.next_batch(Duration::from_millis(10)),
            Err(BackpressureError::Closed)
        ));
    }

    #[test]
    fn stall_drops_stale_moves_but_keeps_discrete() {
        let buffer = EventBuffer::new(120, 4096, Duration::from_millis(1));
        buffer.put(key(true)).unwrap();
        buffer.put(mv(1.0, 0.0)).unwrap();
        thread::sleep(Duration::from_millis(5));
        buffer.put(key(false)).unwrap();
        assert_eq!(
            buffer.next_batch(Duration::from_millis(50)).unwrap(),
            vec![b(key(true)), b(key(false))]
        );
        assert_eq!(buffer.metrics().dropped_stale_moves, 1);
    }

    #[test]
    fn stale_moves_alone_never_close_the_link() {
        // max_age must exceed the 1ms rate slot or a fresh move would stale
        // out while waiting its turn — the Python test mocked perf_counter
        // to avoid this race.
        let buffer = EventBuffer::new(1000, 4096, Duration::from_millis(5));
        buffer.put(mv(1.0, 0.0)).unwrap();
        thread::sleep(Duration::from_millis(10));
        assert_eq!(buffer.next_batch(Duration::ZERO).unwrap(), vec![]);
        buffer.put(mv(2.0, 2.0)).unwrap();
        assert_eq!(
            buffer.next_batch(Duration::from_millis(50)).unwrap(),
            vec![b(mv(2.0, 2.0))]
        );
    }

    #[test]
    fn stale_discrete_event_fails_closed() {
        let buffer = EventBuffer::new(120, 4096, Duration::from_millis(1))
            .with_stall_limit(Duration::from_millis(5));
        buffer.put(key(true)).unwrap();
        thread::sleep(Duration::from_millis(10));
        assert!(matches!(
            buffer.next_batch(Duration::from_millis(50)),
            Err(BackpressureError::LatencyLimit)
        ));
    }

    #[test]
    fn recent_discrete_event_survives_stale_moves() {
        let buffer = EventBuffer::new(120, 4096, Duration::from_millis(1));
        buffer.put(mv(1.0, 0.0)).unwrap();
        thread::sleep(Duration::from_millis(5));
        buffer.put(key(true)).unwrap();
        assert_eq!(
            buffer.next_batch(Duration::from_millis(50)).unwrap(),
            vec![b(key(true))]
        );
        assert_eq!(buffer.metrics().dropped_stale_moves, 1);
    }

    #[test]
    fn overflow_move_replaces_queued_move_not_link() {
        let buffer = EventBuffer::new(120, 2, Duration::from_millis(100));
        buffer.put(mv(1.0, 0.0)).unwrap();
        buffer.put(key(true)).unwrap();
        // Full, and the incoming move can't merge onto a key — replace the
        // stalest queued move rather than disconnecting.
        buffer.put(mv(9.0, 9.0)).unwrap();
        assert_eq!(
            buffer.next_batch(Duration::from_millis(50)).unwrap(),
            vec![b(mv(9.0, 9.0)), b(key(true))]
        );
    }

    #[test]
    fn overflow_discrete_still_fails_closed() {
        let buffer = EventBuffer::new(120, 2, Duration::from_millis(100));
        buffer.put(key(true)).unwrap();
        buffer.put(key(false)).unwrap();
        // An all-discrete full queue drops an incoming move, not the link.
        buffer.put(mv(1.0, 0.0)).unwrap();
        assert_eq!(buffer.metrics().dropped_stale_moves, 1);
        assert!(matches!(
            buffer.put(key(true)),
            Err(BackpressureError::Overflow)
        ));
    }

    #[test]
    fn discrete_event_bypasses_motion_throttle() {
        let buffer = EventBuffer::new(30, 4096, Duration::from_millis(100));
        buffer.put(mv(1.0, 0.0)).unwrap();
        buffer.next_batch(Duration::from_millis(50)).unwrap();
        buffer.put(key(false)).unwrap();
        assert_eq!(
            buffer.next_batch(Duration::ZERO).unwrap(),
            vec![b(key(false))]
        );
    }

    #[test]
    fn pacing_holds_phase_and_skips_stalled_slots() {
        // 30Hz → 33.3ms period. Two quick drains must advance next_due by
        // ~2 periods (phase preserved), not 2×(period + scheduling jitter).
        let buffer = EventBuffer::new(30, 4096, Duration::from_secs(10));
        buffer.put(mv(1.0, 0.0)).unwrap();
        buffer.next_batch(Duration::from_millis(100)).unwrap();
        let first_due = buffer.state.lock().unwrap().next_due;
        buffer.put(mv(1.0, 0.0)).unwrap();
        buffer.next_batch(Duration::from_millis(100)).unwrap();
        let second_due = buffer.state.lock().unwrap().next_due;
        let step = second_due - first_due;
        assert!((Duration::from_millis(30)..=Duration::from_millis(37)).contains(&step));
    }

    #[test]
    fn close_interrupts_pacing_wait() {
        let buffer = EventBuffer::new(30, 4096, Duration::from_millis(100));
        buffer.put(mv(1.0, 0.0)).unwrap();
        buffer.next_batch(Duration::from_millis(100)).unwrap();
        buffer.put(mv(1.0, 0.0)).unwrap();

        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let _ = buffer.next_batch(Duration::from_secs(60));
            });
            thread::sleep(Duration::from_millis(5));
            buffer.close();
            // join completing proves the wait was interrupted.
            worker.join().unwrap();
        });
        // A subsequent batch must report Closed, not Ok.
        assert!(matches!(
            buffer.next_batch(Duration::ZERO),
            Err(BackpressureError::Closed)
        ));
    }

    #[test]
    fn control_barriers_keep_fifo_order_and_flush() {
        // Activate must reach the wire after the moves queued before it —
        // barriers ride the same FIFO, never coalesce, never stale-drop.
        let buffer = EventBuffer::new(30, 4096, Duration::from_secs(10));
        buffer.put(mv(1.0, 0.0)).unwrap();
        buffer
            .put_control(Frame::Activate {
                peer: "mac".into(),
                settings: Default::default(),
            })
            .unwrap();
        buffer.put(mv(2.0, 0.0)).unwrap();
        assert_eq!(
            buffer.next_batch(Duration::from_millis(50)).unwrap(),
            vec![
                b(mv(1.0, 0.0)),
                Buffered::Control(Box::new(Frame::Activate {
                    peer: "mac".into(),
                    settings: Default::default(),
                })),
                b(mv(2.0, 0.0)),
            ]
        );
    }

    #[test]
    fn close_with_multiple_consumers_is_safe() {
        let buffer = EventBuffer::new(30, 4096, Duration::from_millis(100));
        let buffer = &buffer;
        let done = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        thread::scope(|scope| {
            for _ in 0..2 {
                let done = done.clone();
                scope.spawn(move || {
                    if buffer.next_batch(Duration::from_secs(60)).is_err() {
                        done.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                });
            }
            thread::sleep(Duration::from_millis(5));
            buffer.close();
        });
        assert_eq!(done.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
