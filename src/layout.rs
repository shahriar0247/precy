use rdev::Key;
use serde::{Deserialize, Serialize};

/// A remote screen placed in the host's layout space. One layout unit equals
/// one host pixel, so `w`/`h` set how far the host pointer travels across the
/// remote screen. They are independent of the remote resolution: a 4K panel
/// at 200 % scaling usually belongs at 1920 × 1080 units.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Screen {
    pub name: String,
    pub port: u16,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub options: ScreenOptions,
}

/// Per-computer input behavior applied on the host before events are sent.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScreenOptions {
    pub enabled: bool,
    pub label: String,
    /// Pointer sensitivity multiplier.
    pub speed: f64,
    /// Adaptive acceleration for raw (unaccelerated) host input.
    pub acceleration: bool,
    pub scroll_speed: f64,
    pub invert_scroll: bool,
    pub invert_hscroll: bool,
    /// Key remapping applied before keys reach this computer.
    pub key_map: Vec<crate::shortcuts::Rule>,
}

impl Default for ScreenOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            label: String::new(),
            speed: 1.0,
            acceleration: true,
            scroll_speed: 1.0,
            invert_scroll: false,
            invert_hscroll: false,
            key_map: Vec::new(),
        }
    }
}

impl ScreenOptions {
    pub fn valid(&self) -> bool {
        (0.05..=8.0).contains(&self.speed)
            && (0.1..=10.0).contains(&self.scroll_speed)
            && self.label.len() <= 64
            && self.key_map.len() <= 64
    }
}

/// What a hotkey or touchpad gesture does.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Move the pointer to the named computer.
    SwitchTo { screen: String },
    /// Return the pointer to this computer.
    Home,
    /// Cycle through this computer and every online client.
    Next,
    /// Toggle keeping the pointer on its current computer.
    Lock,
    /// Send a key combination to the computer that has the pointer.
    SendKeys { keys: Vec<Key> },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Hotkey {
    pub keys: Vec<Key>,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Gesture {
    pub fingers: u8,
    pub direction: Direction,
    pub action: Action,
}

/// Global screen-switching behavior, similar to Input Leap's server options.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Switching {
    /// Hold the pointer against an edge this long before switching.
    pub delay_ms: u32,
    /// Require two edge taps within this window (0 disables).
    pub double_tap_ms: u32,
    /// Corners of this size never switch screens.
    pub dead_corner: u32,
    /// Largest gap between screens that still counts as touching.
    pub edge_gap: f64,
    /// Five quick Escape presses always return control.
    pub escape_return: bool,
    pub hotkeys: Vec<Hotkey>,
    pub gestures: Vec<Gesture>,
}

impl Default for Switching {
    fn default() -> Self {
        Self {
            delay_ms: 0,
            double_tap_ms: 0,
            dead_corner: 0,
            edge_gap: 24.0,
            escape_return: true,
            hotkeys: vec![Hotkey {
                keys: vec![Key::ScrollLock],
                action: Action::Lock,
            }],
            gestures: Vec::new(),
        }
    }
}

impl Switching {
    pub fn valid(&self) -> bool {
        self.delay_ms <= 5000
            && self.double_tap_ms <= 2000
            && self.dead_corner <= 400
            && (0.0..=400.0).contains(&self.edge_gap)
            && self.hotkeys.len() <= 64
            && self.gestures.len() <= 32
            && self
                .hotkeys
                .iter()
                .all(|hotkey| !hotkey.keys.is_empty() && hotkey.keys.len() <= 6)
            && self
                .gestures
                .iter()
                .all(|gesture| (3..=4).contains(&gesture.fingers))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, (x, y): (f64, f64)) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn grown(&self, margin: f64) -> Rect {
        Rect {
            x: self.x - margin,
            y: self.y - margin,
            w: self.w + margin * 2.0,
            h: self.h + margin * 2.0,
        }
    }

    /// Nearest point strictly inside the rectangle.
    pub fn clamp(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            x.clamp(self.x, self.x + self.w - 0.01),
            y.clamp(self.y, self.y + self.h - 0.01),
        )
    }

    /// Whether the two rectangles overlap along the edge `point` crosses.
    pub fn overlaps(&self, other: &Rect) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }
}

impl Screen {
    pub fn rect(&self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
        }
    }

    /// Snap a free-floating screen so one of its edges touches the host.
    pub fn dock(&mut self, w: f64, h: f64) {
        let horizontal = (self.x + self.w / 2.0 - w / 2.0) / w;
        let vertical = (self.y + self.h / 2.0 - h / 2.0) / h;
        let overlap = 32.0;
        if horizontal.abs() >= vertical.abs() {
            self.x = if horizontal < 0.0 { -self.w } else { w };
            self.y = self.y.clamp(overlap - self.h, h - overlap);
        } else {
            self.y = if vertical < 0.0 { -self.h } else { h };
            self.x = self.x.clamp(overlap - self.w, w - overlap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_default_when_missing_from_saved_layouts() {
        let screen: Screen = serde_json::from_str(
            r#"{"name":"mac","port":42427,"x":0,"y":1200,"w":1920,"h":1080}"#,
        )
        .unwrap();
        assert_eq!(screen.options, ScreenOptions::default());
        assert!(screen.options.enabled);
    }

    #[test]
    fn docking_keeps_some_shared_edge() {
        let mut screen = Screen {
            name: "client".into(),
            port: 42427,
            x: 1913.0,
            y: 400.0,
            w: 1920.0,
            h: 1000.0,
            options: Default::default(),
        };
        screen.dock(1920.0, 1080.0);
        assert_eq!(screen.x, 1920.0);
        assert_eq!(screen.y, 400.0);
    }
}
