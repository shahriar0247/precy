//! Quartz mouse injection without AppKit's thread-local cached mouse state.
use core_graphics::{
    event::{CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField},
    event_source::{CGEventSource, CGEventSourceStateID},
    geometry::CGPoint,
};
use rdev::{Button, EventType, Key};
use std::time::{Duration, Instant};

pub struct Mouse {
    source: CGEventSource,
    position: CGPoint,
    click: Option<(Button, CGPoint, Instant, i64)>,
}

impl Mouse {
    pub fn new() -> Result<Self, String> {
        let source = CGEventSource::new(CGEventSourceStateID::Private)
            .map_err(|_| "Cannot create a Quartz input source")?;
        let position = CGEvent::new(source.clone())
            .map_err(|_| "Cannot read the Quartz pointer position")?
            .location();
        Ok(Self {
            source,
            position,
            click: None,
        })
    }

    pub fn apply(&mut self, event: &EventType, held: &[EventType]) -> Result<(), String> {
        let old = self.position;
        let (kind, button) = match *event {
            EventType::MouseMove { x, y } => {
                self.position = CGPoint::new(x, y);
                if held.contains(&EventType::ButtonPress(Button::Left)) {
                    (CGEventType::LeftMouseDragged, CGMouseButton::Left)
                } else if held.contains(&EventType::ButtonPress(Button::Right)) {
                    (CGEventType::RightMouseDragged, CGMouseButton::Right)
                } else if held.contains(&EventType::ButtonPress(Button::Middle)) {
                    (CGEventType::OtherMouseDragged, CGMouseButton::Center)
                } else {
                    (CGEventType::MouseMoved, CGMouseButton::Left)
                }
            }
            EventType::ButtonPress(button) | EventType::ButtonRelease(button) => {
                let down = matches!(event, EventType::ButtonPress(_));
                if down {
                    let now = Instant::now();
                    let count = self
                        .click
                        .filter(|(last, position, time, _)| {
                            *last == button
                                && now.duration_since(*time) < Duration::from_millis(500)
                                && (position.x - self.position.x).abs() < 4.0
                                && (position.y - self.position.y).abs() < 4.0
                        })
                        .map_or(1, |(_, _, _, count)| (count + 1).min(3));
                    self.click = Some((button, self.position, now, count));
                }
                match (button, down) {
                    (Button::Left, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
                    (Button::Left, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
                    (Button::Right, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
                    (Button::Right, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
                    (Button::Middle, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
                    (Button::Middle, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
                    _ => return Err("Unsupported macOS mouse button".into()),
                }
            }
            _ => return Err("Expected a mouse transition".into()),
        };
        let output = CGEvent::new_mouse_event(self.source.clone(), kind, self.position, button)
            .map_err(|_| "Cannot create a Quartz mouse event")?;
        // Include local physical modifiers and the remote session's held keys.
        // Mouse events from a private source otherwise lose Shift-click and
        // Command-click even though the keyboard transition was injected.
        let mut flags = unsafe { CGEventFlags::from_bits_retain(CGEventSourceFlagsState(0)) };
        for event in held {
            if let EventType::KeyPress(key) = event {
                flags |= match key {
                    Key::ShiftLeft | Key::ShiftRight => CGEventFlags::CGEventFlagShift,
                    Key::ControlLeft | Key::ControlRight => CGEventFlags::CGEventFlagControl,
                    Key::Alt | Key::AltGr => CGEventFlags::CGEventFlagAlternate,
                    Key::MetaLeft | Key::MetaRight => CGEventFlags::CGEventFlagCommand,
                    _ => CGEventFlags::empty(),
                };
            }
        }
        output.set_flags(flags);
        output.set_integer_value_field(
            EventField::MOUSE_EVENT_DELTA_X,
            (self.position.x - old.x) as i64,
        );
        output.set_integer_value_field(
            EventField::MOUSE_EVENT_DELTA_Y,
            (self.position.y - old.y) as i64,
        );
        if !matches!(event, EventType::MouseMove { .. }) {
            output.set_integer_value_field(
                EventField::MOUSE_EVENT_CLICK_STATE,
                self.click.map_or(1, |(_, _, _, count)| count),
            );
        }
        output.post(CGEventTapLocation::HID);
        Ok(())
    }
}

unsafe extern "C" {
    fn CGEventSourceFlagsState(state: i32) -> u64;
}
