//! Native GDI screen capture (BGRA -> Frame) and Windows 10 built-in WinRT OCR (no browser capture prompts).

use std::cell::RefCell;
use std::ffi::c_void;

use anyhow::{bail, Context, Result};
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use crate::perception::frame::Frame;
use crate::perception::{OcrLine, OcrWord};

use super::input::virtual_screen_now;

thread_local! {
    static OCR_ENGINE: RefCell<Option<OcrEngine>> = const { RefCell::new(None) };
}

pub fn ensure_com_init() {
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        // S_OK and S_FALSE and RPC_E_CHANGED_MODE are all acceptable for ongoing work in this thread.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// Capture the whole virtual desktop (all monitors, including negative-origin left/top monitors) via GDI BitBlt.
pub fn capture_virtual_screen() -> Result<Frame> {
    let vs = virtual_screen_now();
    capture_region(vs.left, vs.top, vs.width, vs.height)
}

/// Capture a screen-space rectangle (clamped safely to at least 1x1).
pub fn capture_region(x: i32, y: i32, w: i32, h: i32) -> Result<Frame> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::*;

    let w = w.max(1);
    let h = h.max(1);

    struct GdiResources {
        screen_dc: HDC,
        mem_dc: HDC,
        bitmap: HBITMAP,
        old_obj: HGDIOBJ,
    }
    impl Drop for GdiResources {
        fn drop(&mut self) {
            unsafe {
                if !self.old_obj.0.is_null() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                }
                if !self.bitmap.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                }
                if !self.mem_dc.0.is_null() {
                    let _ = DeleteDC(self.mem_dc);
                }
                if !self.screen_dc.0.is_null() {
                    ReleaseDC(HWND(std::ptr::null_mut()), self.screen_dc);
                }
            }
        }
    }

    unsafe {
        let screen_dc = GetDC(HWND(std::ptr::null_mut()));
        if screen_dc.0.is_null() {
            bail!("GetDC(NULL) failed while capturing the screen");
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.0.is_null() {
            ReleaseDC(HWND(std::ptr::null_mut()), screen_dc);
            bail!("CreateCompatibleDC failed");
        }
        let bitmap = CreateCompatibleBitmap(screen_dc, w, h);
        if bitmap.0.is_null() {
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND(std::ptr::null_mut()), screen_dc);
            bail!("CreateCompatibleBitmap failed");
        }
        let old_obj = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
        let g = GdiResources { screen_dc, mem_dc, bitmap, old_obj };

        BitBlt(g.mem_dc, 0, 0, w, h, g.screen_dc, x, y, SRCCOPY | CAPTUREBLT)
            .context("GDI BitBlt screen capture failed")?;

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // negative height -> top-down rows so pixel row 0 is screen top
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: (w as u32).saturating_mul(h as u32).saturating_mul(4),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(
            g.mem_dc,
            g.bitmap,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        if lines == 0 {
            bail!("GetDIBits returned no rows from captured bitmap");
        }
        // Convert BGRA into RGBA? Frame::new expects BGRA (let's use Frame::new directly).
        Frame::new(w as u32, h as u32, x, y, buf)
    }
}

pub fn ocr_frame(frame: &Frame) -> Result<Vec<OcrLine>> {
    ensure_com_init();
    let max_dim = OCR_ENGINE.with(|cell| -> Result<u32> {
        if cell.borrow().is_none() {
            let eng = OcrEngine::TryCreateFromUserProfileLanguages()
                .context("Create WinRT OCR engine from user profile languages (is English or your language's OCR pack installed in Windows Settings?)")?;
            *cell.borrow_mut() = Some(eng);
        }
        let b = cell.borrow();
        let d = OcrEngine::MaxImageDimension().unwrap_or(2600);
        let _ = b.as_ref();
        Ok(d.min(2600).max(256))
    })?;

    // Downscale large (e.g. 4K) captures so OCR finishes quickly and stays under MaxImageDimension.
    let small = frame.downscaled_for_ocr(max_dim)?;
    let width = small.width.max(1);
    let height = small.height.max(1);
    let bgra_bytes: &[u8] = &small.bgra;

    OCR_ENGINE.with(|cell| {
        // Ensure initialized above.
        let mut guard = cell.borrow_mut();
        if guard.is_none() {
            *guard = Some(OcrEngine::TryCreateFromUserProfileLanguages()?);
        }
        let engine = guard.as_ref().unwrap();

        let result = (|| -> Result<Vec<OcrLine>> {
            let writer = DataWriter::new()?;
            writer.WriteBytes(bgra_bytes)?;
            let buffer = writer.DetachBuffer()?;
            let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, width as i32, height as i32)?;
            let async_op = engine.RecognizeAsync(&bitmap)?;
            let ocr_result = async_op.get().map_err(|e| anyhow::anyhow!("WinRT OCR RecognizeAsync failed: {e}"))?;

            let mut out_lines = Vec::new();
            if let Ok(lines) = ocr_result.Lines() {
                for line in lines {
                    let text = line.Text().map(|s| s.to_string_lossy()).unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let mut words = Vec::new();
                    let (lx, ly, lw, lh) = if let Ok(wlist) = line.Words() {
                        let mut rects = Vec::new();
                        for word in wlist {
                            let wt = word.Text().map(|s| s.to_string_lossy()).unwrap_or_default();
                            let r = word.BoundingRect().ok();
                            if let Some(rr) = r {
                                let sr = frame.image_box_to_screen_rect(rr.X as f64, rr.Y as f64, rr.Width as f64, rr.Height as f64, width, height);
                                words.push(OcrWord { text: wt, rect: sr });
                                rects.push((rr.X, rr.Y, rr.X + rr.Width, rr.Y + rr.Height));
                            }
                        }
                        if rects.is_empty() {
                            (0.0, 0.0, 0.0, 0.0)
                        } else {
                            let min_x = rects.iter().fold(f32::MAX, |a, r| a.min(r.0));
                            let min_y = rects.iter().fold(f32::MAX, |a, r| a.min(r.1));
                            let max_x = rects.iter().fold(f32::MIN, |a, r| a.max(r.2));
                            let max_y = rects.iter().fold(f32::MIN, |a, r| a.max(r.3));
                            (min_x, min_y, max_x - min_x, max_y - min_y)
                        }
                    } else {
                        (0.0, 0.0, 0.0, 0.0)
                    };
                    let rect = if lw > 0.0 {
                        frame.image_box_to_screen_rect(lx as f64, ly as f64, lw as f64, lh as f64, width, height)
                    } else {
                        words.first().map(|w| w.rect).unwrap_or(crate::perception::geometry::Rect::new(0, 0, 1, 1))
                    };
                    out_lines.push(OcrLine { text, rect, words });
                    if out_lines.len() >= 220 {
                        break;
                    }
                }
            }
            Ok(out_lines)
        })();

        // Keep writer/bitmap/buffer released promptly (Drop on SoftwareBitmap closes pixel data).
        result
    })
}

/// Helper for click-by-OCR-label callers: captures screen, runs OCR, returns line boxes.
pub fn capture_and_ocr() -> Result<(Frame, Vec<OcrLine>)> {
    let f = capture_virtual_screen()?;
    let lines = ocr_frame(&f).unwrap_or_default();
    Ok((f, lines))
}


