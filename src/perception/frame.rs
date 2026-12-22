use crate::perception::geometry::Rect;
use anyhow::{bail, Context, Result};
use image::{imageops::FilterType, ImageBuffer, ImageFormat, RgbImage, RgbaImage};
use std::fs;
use std::path::Path;

/// Top-down, unpremultiplied 32-bit BGRA frame with 1:1 physical screen pixels.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct DownscaledBgra {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Map from a 378x378 letterboxed Moondream image back to screen coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct LetterboxMap {
    pub canvas: u32,
    pub drawn_w: u32,
    pub drawn_h: u32,
    pub pad_x: u32,
    pub pad_y: u32,
    pub frame_w: u32,
    pub frame_h: u32,
}

impl LetterboxMap {
    pub fn image_px_to_screen(&self, ix: f32, iy: f32, origin_x: i32, origin_y: i32) -> (i32, i32) {
        let dx = ((ix - self.pad_x as f32) * self.frame_w as f32 / self.drawn_w.max(1) as f32)
            .clamp(0.0, self.frame_w.saturating_sub(1) as f32);
        let dy = ((iy - self.pad_y as f32) * self.frame_h as f32 / self.drawn_h.max(1) as f32)
            .clamp(0.0, self.frame_h.saturating_sub(1) as f32);
        (origin_x.saturating_add(dx.round() as i32), origin_y.saturating_add(dy.round() as i32))
    }
}

impl Frame {
    pub fn new(
        width: u32,
        height: u32,
        origin_x: i32,
        origin_y: i32,
        bgra: Vec<u8>,
    ) -> Result<Self> {
        let expected = (width as u64)
            .checked_mul(height as u64)
            .and_then(|v| v.checked_mul(4))
            .context("frame dimensions overflow")?;
        if expected != bgra.len() as u64 {
            bail!(
                "pixel buffer size mismatch: expected {expected} bytes for {width}x{height}, got {}",
                bgra.len()
            );
        }
        Ok(Self {
            width,
            height,
            origin_x,
            origin_y,
            bgra,
        })
    }

    pub fn filled(width: u32, height: u32, bgra: [u8; 4]) -> Self {
        let mut buf = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..width as usize * height as usize {
            buf.extend_from_slice(&bgra);
        }
        Self {
            width,
            height,
            origin_x: 0,
            origin_y: 0,
            bgra: buf,
        }
    }

    pub fn screen_bounds(&self) -> Rect {
        Rect::new(self.origin_x, self.origin_y, self.width as i32, self.height as i32)
    }

    pub fn get_pixel_bgra(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = ((y as usize) * (self.width as usize) + x as usize) * 4;
        Some([self.bgra[i], self.bgra[i + 1], self.bgra[i + 2], self.bgra[i + 3]])
    }

    pub fn set_pixel_bgra(&mut self, x: u32, y: u32, pixel: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let i = ((y as usize) * (self.width as usize) + x as usize) * 4;
        self.bgra[i..i + 4].copy_from_slice(&pixel);
    }

    /// Fraction of sampled positions whose luma/color changed noticeably (0..=1).
    pub fn diff_ratio(&self, previous: &Frame) -> f32 {
        if self.width != previous.width
            || self.height != previous.height
            || self.origin_x != previous.origin_x
            || self.origin_y != previous.origin_y
            || self.bgra.is_empty()
        {
            return 1.0;
        }
        let mut checked = 0u64;
        let mut changed = 0u64;
        for y in (0..self.height).step_by(4) {
            for x in (0..self.width).step_by(4) {
                let i = ((y as usize) * self.width as usize + x as usize) * 4;
                let d = self.bgra[i] as i32 - previous.bgra[i] as i32;
                let dg = self.bgra[i + 1] as i32 - previous.bgra[i + 1] as i32;
                let db = self.bgra[i + 2] as i32 - previous.bgra[i + 2] as i32;
                if d.abs() + dg.abs() + db.abs() > 42 {
                    changed += 1;
                }
                checked += 1;
            }
        }
        if checked == 0 {
            0.0
        } else {
            changed as f32 / checked as f32
        }
    }

    /// Fast FNV-1a fingerprint over a spatial grid; paired with diff_ratio before skipping OCR.
    pub fn fingerprint(&self) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        let mix = |h: u64, bytes: &[u8]| -> u64 {
            let mut v = h;
            for b in bytes {
                v ^= *b as u64;
                v = v.wrapping_mul(0x100000001b3);
            }
            v
        };
        hash = mix(hash, &self.width.to_le_bytes());
        hash = mix(hash, &self.height.to_le_bytes());
        let step_x = (self.width / 64).max(1);
        let step_y = (self.height / 64).max(1);
        for y in (0..self.height).step_by(step_y as usize) {
            for x in (0..self.width).step_by(step_x as usize) {
                let i = (y as usize * self.width as usize + x as usize) * 4;
                hash = mix(hash, &self.bgra[i..i + 3]);
            }
        }
        hash
    }

    /// Resize (only when larger than `max_dim`) keeping top-down BGRA layout for Windows OCR.
    pub fn downscaled_for_ocr(&self, max_dim: u32) -> Result<DownscaledBgra> {
        let max_dim = max_dim.max(64);
        let longest = self.width.max(self.height);
        if longest <= max_dim || longest == 0 {
            return Ok(DownscaledBgra {
                width: self.width,
                height: self.height,
                bgra: self.bgra.clone(),
            });
        }
        let scale = max_dim as f64 / longest as f64;
        let nw = ((self.width as f64 * scale).round() as u32).clamp(1, max_dim);
        let nh = ((self.height as f64 * scale).round() as u32).clamp(1, max_dim);
        let rgba = self.rgba_image();
        let resized: RgbaImage = image::imageops::resize(&rgba, nw, nh, FilterType::Triangle);
        Ok(DownscaledBgra {
            width: nw,
            height: nh,
            bgra: rgba_to_bgra(resized.as_raw()),
        })
    }

    pub fn image_box_to_screen_rect(&self, img_x: f64, img_y: f64, img_w: f64, img_h: f64, src_w: u32, src_h: u32) -> Rect {
        let sx = self.width as f64 / src_w.max(1) as f64;
        let sy = self.height as f64 / src_h.max(1) as f64;
        let x = (self.origin_x as f64 + img_x * sx).round() as i32;
        let y = (self.origin_y as f64 + img_y * sy).round() as i32;
        let w = (img_w * sx).round().max(1.0) as i32;
        let h = (img_h * sy).round().max(1.0) as i32;
        Rect::new(x, y, w, h)
    }

    /// Encode uncompressed 32-bit BMP (BI_RGB) in memory for WinRT BitmapDecoder.
    /// Uncompressed pixels avoid PNG compression latency in the observe loop.
    pub fn encode_bmp(&self) -> Vec<u8> {
        let row_bytes = self.width as usize * 4;
        let image_bytes = row_bytes * self.height as usize;
        let file_size = 54 + image_bytes;
        let mut out = Vec::with_capacity(file_size);
        let mut header = [0u8; 54];
        header[0] = b'B';
        header[1] = b'M';
        header[2..6].copy_from_slice(&(file_size as u32).to_le_bytes());
        header[10..14].copy_from_slice(&54u32.to_le_bytes());
        header[14..18].copy_from_slice(&40u32.to_le_bytes());
        header[18..22].copy_from_slice(&(self.width as i32).to_le_bytes());
        header[22..26].copy_from_slice(&(self.height as i32).to_le_bytes());
        header[26..28].copy_from_slice(&1u16.to_le_bytes());
        header[28..30].copy_from_slice(&32u16.to_le_bytes());
        header[34..38].copy_from_slice(&(image_bytes as u32).to_le_bytes());
        out.extend_from_slice(&header);
        // BMP rows are stored bottom-to-top in positive-height bitmaps.
        for row in (0..self.height as usize).rev() {
            let start = row * row_bytes;
            out.extend_from_slice(&self.bgra[start..start + row_bytes]);
        }
        out
    }

    pub fn rgba_image(&self) -> RgbaImage {
        ImageBuffer::from_fn(self.width, self.height, |x, y| {
            let p = self.get_pixel_bgra(x, y).unwrap_or([0, 0, 0, 255]);
            image::Rgba([p[2], p[1], p[0], 255])
        })
    }

    pub fn rgb_image(&self) -> RgbImage {
        let raw = bgra_to_rgb(&self.bgra);
        RgbImage::from_raw(self.width, self.height, raw).unwrap_or_else(|| RgbImage::new(self.width, self.height))
    }

    pub fn save_png(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        self.rgba_image()
            .save_with_format(path, ImageFormat::Png)
            .with_context(|| format!("save screenshot {}", path.display()))
    }

    /// Preserve the whole screen aspect ratio in a square 378x378 canvas for Moondream.
    pub fn letterbox_for_vision(&self, canvas: u32) -> (Vec<u8>, LetterboxMap) {
        let canvas = canvas.max(32);
        let ratio = (canvas as f64 / self.width.max(1) as f64).min(canvas as f64 / self.height.max(1) as f64);
        let dw = ((self.width as f64 * ratio).round() as u32).clamp(1, canvas);
        let dh = ((self.height as f64 * ratio).round() as u32).clamp(1, canvas);
        let resized = image::imageops::resize(&self.rgb_image(), dw, dh, FilterType::Triangle);
        let mut out = vec![24u8; (canvas * canvas * 3) as usize];
        let px = (canvas - dw) / 2;
        let py = (canvas - dh) / 2;
        for y in 0..dh {
            for x in 0..dw {
                let src = ((y as usize) * dw as usize + x as usize) * 3;
                let dx = x + px;
                let dy = y + py;
                let dst = ((dy as usize) * canvas as usize + dx as usize) * 3;
                out[dst..dst + 3].copy_from_slice(&resized.as_raw()[src..src + 3]);
            }
        }
        (
            out,
            LetterboxMap {
                canvas,
                drawn_w: dw,
                drawn_h: dh,
                pad_x: px,
                pad_y: py,
                frame_w: self.width,
                frame_h: self.height,
            },
        )
    }
}

pub fn bgra_to_rgb(bgra: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(bgra.len() / 4 * 3);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }
    rgb
}

pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_is_bottom_up_and_well_sized() {
        // Top row red-ish BGRA [30,20,220,255], bottom row blue-ish [200,10,20,255].
        let mut px = vec![0u8; 2 * 2 * 4];
        px[0..4].copy_from_slice(&[30, 20, 220, 255]);
        px[4..8].copy_from_slice(&[31, 21, 221, 255]);
        px[8..12].copy_from_slice(&[200, 10, 20, 255]);
        px[12..16].copy_from_slice(&[201, 11, 21, 255]);
        let f = Frame::new(2, 2, 0, 0, px).unwrap();
        let bmp = f.encode_bmp();
        assert_eq!(bmp.len(), 54 + 16);
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize, bmp.len());
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        // First row in file must be bottom row.
        assert_eq!(&bmp[54..58], &[200, 10, 20, 255]);
        // DIB header fields: size=40, width=2, height=2, planes=1, bitcount=32, compression=0.
        assert_eq!(u32::from_le_bytes(bmp[14..18].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(bmp[28..30].try_into().unwrap()), 32);
        assert_eq!(&bmp[58..62], &[201, 11, 21, 255]);
        assert_eq!(&bmp[62..66], &[30, 20, 220, 255]);
    }

    #[test]
    fn downscale_maps_boxes_back_to_desktop_space() {
        let f = Frame::filled(3200, 1800, [10, 20, 30, 255]);
        let small = f.downscaled_for_ocr(2000).unwrap();
        assert!(small.width <= 2000 && small.height <= 2000);
        let screen = f.image_box_to_screen_rect(100.0, 50.0, 40.0, 20.0, small.width, small.height);
        assert!(screen.x > 0 && screen.y > 0);
        assert!((screen.w as f64 - 40.0 * 3200.0 / small.width as f64).abs() < 3.0);
    }

    #[test]
    fn letterbox_keeps_full_wide_screen() {
        let mut f = Frame::filled(400, 200, [10, 20, 30, 255]);
        f.set_pixel_bgra(0, 100, [0, 0, 255, 255]); // blue on far left edge
        let (rgb, map) = f.letterbox_for_vision(378);
        assert_eq!(rgb.len(), 378 * 378 * 3);
        assert_eq!(map.drawn_w, 378);
        assert_eq!(map.pad_y, (378 - map.drawn_h) / 2);
        let left_x = map.pad_x as f32 + 1.0;
        let mid_y = (map.pad_y as f32 + map.drawn_h as f32 / 2.0) as f32;
        let (sx, _) = map.image_px_to_screen(left_x, mid_y, -1000, 50);
        assert!(sx >= -1000 && sx < -990);
    }

    #[test]
    fn unchanged_frames_have_zero_diff() {
        let a = Frame::filled(200, 100, [5, 6, 7, 255]);
        let b = a.clone();
        assert_eq!(a.diff_ratio(&b), 0.0);
    }
}
