use crate::perception::geometry::Rect;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

use crate::lock;

/// RGBA color for overlay highlights, circles, arrows and labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    #[serde(default = "opaque_alpha")]
    pub a: u8,
}

fn opaque_alpha() -> u8 {
    255
}

impl Color {
    pub const TEAL: Color = Color { r: 0x2D, g: 0xD4, b: 0xBF, a: 255 };
    pub const AMBER: Color = Color { r: 0xFB, g: 0xBF, b: 0x24, a: 255 };
    pub const RED: Color = Color { r: 0xF8, g: 0x71, b: 0x71, a: 255 };
    pub const GREEN: Color = Color { r: 0x4A, g: 0xDE, b: 0x80, a: 255 };
    pub const WHITE: Color = Color { r: 0xF8, g: 0xFA, b: 0xFC, a: 255 };

    pub fn from_hex(s: &str) -> Result<Self> {
        let s = s.trim().trim_start_matches('#');
        let hex = s;
        let parse_pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16);
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1].repeat(2), 16)?;
                let g = u8::from_str_radix(&hex[1..2].repeat(2), 16)?;
                let b = u8::from_str_radix(&hex[2..3].repeat(2), 16)?;
                Ok(Self { r, g, b, a: 255 })
            }
            6 => Ok(Self { r: parse_pair(0)?, g: parse_pair(2)?, b: parse_pair(4)?, a: 255 }),
            8 => Ok(Self { r: parse_pair(0)?, g: parse_pair(2)?, b: parse_pair(4)?, a: parse_pair(6)? }),
            _ => bail!("Color '{s}' must be #RGB, #RRGGBB or #RRGGBBAA"),
        }
    }

    pub fn to_hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Windows GDI COLORREF (0x00BBGGRR).
    pub fn to_colorref(&self) -> u32 {
        (self.b as u32) << 16 | (self.g as u32) << 8 | self.r as u32
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::TEAL
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OverlayShape {
    Highlight {
        rect: Rect,
        color: Color,
        label: Option<String>,
    },
    Circle {
        center: (i32, i32),
        radius: i32,
        color: Color,
        fill: bool,
    },
    Arrow {
        from: (i32, i32),
        to: (i32, i32),
        color: Color,
    },
    Text {
        pos: (i32, i32),
        text: String,
        color: Color,
    },
    Banner {
        text: String,
        color: Color,
    },
}

impl OverlayShape {
    pub fn highlight_rect(r: Rect, color: Color) -> Self {
        Self::Highlight { rect: r, color, label: None }
    }
}

/// Cross-platform target for floating overlay annotations.
/// On Windows 10 this draws on a click-through transparent layered window.
pub trait OverlaySink: Send + Sync {
    fn show(&self, items: Vec<OverlayShape>, duration_ms: u64);
    fn banner(&self, text: &str, color: Color);
    fn clear(&self);
}

#[derive(Default)]
pub struct NullOverlay;

impl OverlaySink for NullOverlay {
    fn show(&self, _items: Vec<OverlayShape>, _duration_ms: u64) {}
    fn banner(&self, _text: &str, _color: Color) {}
    fn clear(&self) {}
}

/// Overlay sink useful for tests and headless CLI runs: records latest scene and banners.
#[derive(Default)]
pub struct MemoryOverlay {
    state: Mutex<OverlayMemory>,
}

#[derive(Default)]
struct OverlayMemory {
    pub visible_items: Vec<OverlayShape>,
    pub banner_text: Option<String>,
    pub clear_count: usize,
}

impl MemoryOverlay {
    pub fn snapshot(&self) -> (Vec<OverlayShape>, Option<String>) {
        let s = lock(&self.state);
        (s.visible_items.clone(), s.banner_text.clone())
    }

    pub fn clear_count(&self) -> usize {
        lock(&self.state).clear_count
    }
}

impl OverlaySink for MemoryOverlay {
    fn show(&self, items: Vec<OverlayShape>, _duration_ms: u64) {
        lock(&self.state).visible_items = items;
    }

    fn banner(&self, text: &str, _color: Color) {
        let mut s = lock(&self.state);
        s.banner_text = Some(text.to_string());
        s.visible_items.retain(|i| matches!(i, OverlayShape::Banner { .. }));
        s.visible_items.push(OverlayShape::Banner {
            text: text.to_string(),
            color: Color::TEAL,
        });
    }

    fn clear(&self) {
        let mut s = lock(&self.state);
        s.visible_items.clear();
        s.banner_text = None;
        s.clear_count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_parse_and_export_colorref() {
        assert_eq!(Color::from_hex("#2DD4BF").unwrap(), Color::TEAL);
        assert_eq!(Color::from_hex("ff0000").unwrap(), Color { r: 255, g: 0, b: 0, a: 255 });
        assert!(Color::from_hex("#nothex").is_err());
        assert_eq!(Color { r: 255, g: 0, b: 128, a: 255 }.to_colorref(), 0x008000FF);
        assert_eq!(Color::from_hex("#abc").unwrap().to_hex(), "#AABBCC");
    }

    #[test]
    fn memory_overlay_tracks_shapes_and_clear() {
        let m = MemoryOverlay::default();
        m.show(vec![OverlayShape::Circle { center: (10, 20), radius: 30, color: Color::TEAL, fill: false }], 1000);
        assert_eq!(m.snapshot().0.len(), 1);
        m.banner("Working...", Color::TEAL);
        m.clear();
        assert!(m.snapshot().0.is_empty());
        assert_eq!(m.clear_count(), 1);
    }
}
