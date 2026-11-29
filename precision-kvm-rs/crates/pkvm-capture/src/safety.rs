//! Emergency-stop monitor — port of `safety.py::EmergencyMonitor`.
//!
//! Two gestures: hold Escape for `escape_seconds`, or tap it `PRESS_COUNT`
//! times inside `PRESS_WINDOW`. A held key produces no further events, so
//! the hold must also be re-checked on release and on poll ticks — hence
//! `tick()` runs everywhere.

use std::time::Instant;

const PRESS_COUNT: usize = 5; // rapid Escape taps that panic-stop the session
const PRESS_WINDOW: f64 = 2.0; // seconds the taps must fit inside

pub const VK_ESCAPE: u16 = 0x1B;

pub struct EmergencyMonitor {
    escape_seconds: f64,
    escape_down_at: Option<Instant>,
    presses: Vec<Instant>,
    triggered: bool,
}

impl EmergencyMonitor {
    pub fn new(escape_seconds: f64) -> Self {
        assert!(
            escape_seconds.is_finite() && (0.25..=10.0).contains(&escape_seconds),
            "invalid emergency-stop threshold"
        );
        Self {
            escape_seconds,
            escape_down_at: None,
            presses: Vec::new(),
            triggered: false,
        }
    }

    pub fn reset(&mut self) {
        self.escape_down_at = None;
        self.presses.clear();
        self.triggered = false;
    }

    /// Feed a key event (Windows VK — Escape is 0x1B on every platform).
    /// Returns the stop reason once, when a gesture completes.
    pub fn key(&mut self, vk: u16, down: bool) -> Option<&'static str> {
        if vk != VK_ESCAPE {
            return None;
        }
        let now = Instant::now();
        if down && self.escape_down_at.is_none() {
            self.escape_down_at = Some(now);
            self.presses
                .retain(|t| now.duration_since(*t).as_secs_f64() <= PRESS_WINDOW);
            self.presses.push(now);
            if self.presses.len() >= PRESS_COUNT {
                self.triggered = true;
                return Some("Escape-taps emergency stop");
            }
            None
        } else if !down {
            let reason = self.tick();
            self.escape_down_at = None;
            reason
        } else {
            self.tick()
        }
    }

    pub fn tick(&mut self) -> Option<&'static str> {
        if !self.triggered
            && let Some(at) = self.escape_down_at
            && at.elapsed().as_secs_f64() >= self.escape_seconds
        {
            self.triggered = true;
            return Some("Escape-hold emergency stop");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_gesture_fires_on_fifth_press() {
        let mut m = EmergencyMonitor::new(1.5);
        for _ in 0..4 {
            assert_eq!(m.key(VK_ESCAPE, true), None);
            m.key(VK_ESCAPE, false);
        }
        assert_eq!(m.key(VK_ESCAPE, true), Some("Escape-taps emergency stop"));
    }

    #[test]
    fn non_escape_keys_never_fire() {
        let mut m = EmergencyMonitor::new(1.5);
        for _ in 0..10 {
            assert_eq!(m.key(0x41, true), None);
        }
    }
}
