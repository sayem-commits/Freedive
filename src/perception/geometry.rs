use serde::{Deserialize, Serialize};

/// Screen rectangle in physical desktop coordinates. Freedive enables PerMonitorV2 DPI awareness
/// before touching windows, OCR, UIA or input, so all coordinates share this space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn normalized(self) -> Self {
        let (nx, nw) = if self.w < 0 {
            (self.x.saturating_add(self.w), self.w.saturating_neg())
        } else {
            (self.x, self.w)
        };
        let (ny, nh) = if self.h < 0 {
            (self.y.saturating_add(self.h), self.h.saturating_neg())
        } else {
            (self.y, self.h)
        };
        Self {
            x: nx,
            y: ny,
            w: nw,
            h: nh,
        }
    }

    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w.max(0))
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h.max(0))
    }

    pub fn center(&self) -> (i32, i32) {
        let cx = self.x as i64 + self.w as i64 / 2;
        let cy = self.y as i64 + self.h as i64 / 2;
        (
            cx.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            cy.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        )
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn area(&self) -> i64 {
        if self.is_empty() {
            0
        } else {
            self.w as i64 * self.h as i64
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.intersection(other).is_some()
    }

    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = self.right().min(other.right());
        let y2 = self.bottom().min(other.bottom());
        if x2 <= x1 || y2 <= y1 {
            None
        } else {
            Some(Rect::new(x1, y1, x2 - x1, y2 - y1))
        }
    }

    /// Overlap divided by the smaller box's area; ideal when matching a word OCR box
    /// against a larger UIA button container (or vice versa).
    pub fn overlap_of_smaller(&self, other: &Rect) -> f32 {
        let min_area = self.area().min(other.area());
        if min_area <= 0 {
            return 0.0;
        }
        self.intersection(other)
            .map(|r| r.area() as f32 / min_area as f32)
            .unwrap_or(0.0)
    }

    pub fn expand(&self, margin: i32) -> Rect {
        Rect::new(
            self.x.saturating_sub(margin),
            self.y.saturating_sub(margin),
            self.w.saturating_add(margin.saturating_mul(2)),
            self.h.saturating_add(margin.saturating_mul(2)),
        )
    }

    pub fn clamp_size(&self, max_w: i32, max_h: i32) -> Rect {
        Rect::new(
            self.x,
            self.y,
            self.w.clamp(0, max_w.max(1)),
            self.h.clamp(0, max_h.max(1)),
        )
    }
}

/// Physical extents of the virtual screen (multi-monitor desktops may have negative origins).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualScreen {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl VirtualScreen {
    pub fn new(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self {
            left,
            top,
            width: width.max(1),
            height: height.max(1),
        }
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(self.left, self.top, self.width, self.height)
    }

    /// Convert physical desktop pixels into SendInput's 0..=65535 virtual-screen range.
    pub fn to_send_input_abs(&self, x: i32, y: i32) -> (u32, u32) {
        let max_x = self.left.saturating_add(self.width - 1);
        let max_y = self.top.saturating_add(self.height - 1);
        let cx = x.clamp(self.left, max_x) as i64 - self.left as i64;
        let cy = y.clamp(self.top, max_y) as i64 - self.top as i64;
        let denom_x = (self.width - 1).max(1) as f64;
        let denom_y = (self.height - 1).max(1) as f64;
        let nx = (cx as f64 * 65535.0 / denom_x).round() as u32;
        let ny = (cy as f64 * 65535.0 / denom_y).round() as u32;
        (nx.min(65535), ny.min(65535))
    }

    /// Normalized 0..1000 coordinates are useful for compact model outputs; convert both ways.
    pub fn from_norm_1000(&self, nx: f64, ny: f64) -> (i32, i32) {
        let fx = (nx.clamp(0.0, 1000.0) / 1000.0) * (self.width - 1) as f64;
        let fy = (ny.clamp(0.0, 1000.0) / 1000.0) * (self.height - 1) as f64;
        (
            self.left + fx.round() as i32,
            self.top + fy.round() as i32,
        )
    }

    pub fn to_norm_1000(&self, x: i32, y: i32) -> (f64, f64) {
        let dx = (x - self.left).clamp(0, self.width) as f64;
        let dy = (y - self.top).clamp(0, self.height) as f64;
        (
            dx * 1000.0 / self.width.max(1) as f64,
            dy * 1000.0 / self.height.max(1) as f64,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_monitor_origin_maps_correctly() {
        let vs = VirtualScreen::new(-1920, 0, 5760, 1440);
        assert_eq!(vs.to_send_input_abs(-1920, 0), (0, 0));
        assert_eq!(vs.to_send_input_abs(3839, 1439), (65535, 65535));
        let (mx, _) = vs.to_send_input_abs(-960, 0);
        assert!(mx > 10_000 && mx < 12_000);
        // Out-of-bounds coordinates are clamped, never wrap around to another monitor edge.
        assert_eq!(vs.to_send_input_abs(-100_000, -50).0, 0);
    }

    #[test]
    fn word_inside_button_scores_high_overlap() {
        let button = Rect::new(100, 200, 200, 60);
        let word = Rect::new(160, 215, 60, 24);
        assert!((word.overlap_of_smaller(&button) - 1.0).abs() < 1e-6);
        assert_eq!(button.center(), (200, 230));
        assert!(word.intersection(&Rect::new(0, 0, 10, 10)).is_none());
    }

    #[test]
    fn normalized_rect_handles_negative_extent() {
        let r = Rect::new(50, 60, -20, -30).normalized();
        assert_eq!(r, Rect::new(30, 30, 20, 30));
    }
}
