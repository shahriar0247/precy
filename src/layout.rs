use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Screen {
    pub name: String,
    pub port: u16,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Screen {
    pub fn portal(&self, w: f64, h: f64, x: f64, y: f64, dx: f64, dy: f64) -> Option<Side> {
        let vertical = y >= self.y && y < self.y + self.h;
        let horizontal = x >= self.x && x < self.x + self.w;
        let near = 24.0;
        if x <= 1.0 && dx < 0.0 && vertical && (self.x + self.w).abs() <= near {
            Some(Side::Left)
        } else if x >= w - 2.0 && dx > 0.0 && vertical && (self.x - w).abs() <= near {
            Some(Side::Right)
        } else if y <= 1.0 && dy < 0.0 && horizontal && (self.y + self.h).abs() <= near {
            Some(Side::Top)
        } else if y >= h - 2.0 && dy > 0.0 && horizontal && (self.y - h).abs() <= near {
            Some(Side::Bottom)
        } else {
            None
        }
    }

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
    fn vertical_offset_limits_handoff_to_shared_edge() {
        let mut screen = Screen {
            name: "client".into(),
            port: 42427,
            x: 1913.0,
            y: 400.0,
            w: 1920.0,
            h: 1000.0,
        };
        screen.dock(1920.0, 1080.0);
        assert_eq!(screen.x, 1920.0);
        assert_eq!(screen.portal(1920.0, 1080.0, 1919.0, 399.0, 1.0, 0.0), None);
        assert_eq!(
            screen.portal(1920.0, 1080.0, 1919.0, 400.0, 1.0, 0.0),
            Some(Side::Right)
        );
        assert_eq!(
            screen.portal(1920.0, 1080.0, 1919.0, 400.0, -1.0, 0.0),
            None
        );
    }
}
