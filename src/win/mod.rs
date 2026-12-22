//! Native Windows 10 backend (`DesktopBackend`), overlay, hooks, audio and HUD.

mod audio;
mod capture;
pub mod hud;
mod hotkeys;
mod input;
mod overlay;
mod uia;

pub use audio::WinAudio;
pub use hotkeys::InputWatchdog;
pub use overlay::WinOverlay;

use std::sync::Arc;

use anyhow::Result;

use crate::cancel::CancelToken;
use crate::desktop::{DesktopBackend, MouseButton, ScrollDirection};
use crate::perception::frame::Frame;
use crate::perception::geometry::VirtualScreen;
use crate::perception::{OcrLine, UiElement, WindowInfo};

/// Windows 10 desktop automation via SendInput, Win32 windows, GDI, UI Automation and WinRT OCR.
#[derive(Default)]
pub struct WinDesktop;

impl WinDesktop {
    pub fn new() -> Arc<Self> {
        // Ensure DPI awareness (PerMonitorV2) so screen pixels, UIA rects and GDI coordinates align on HiDPI displays.
        unsafe {
            use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        Arc::new(WinDesktop)
    }
}

impl DesktopBackend for WinDesktop {
    fn platform_name(&self) -> &'static str {
        "windows"
    }

    fn virtual_screen(&self) -> VirtualScreen {
        input::virtual_screen_now()
    }

    fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(input::list_windows_os())
    }

    fn foreground_window(&self) -> Option<WindowInfo> {
        let h = input::foreground_hwnd();
        if h.0.is_null() {
            None
        } else {
            Some(input::window_info(h))
        }
    }

    fn open_app(&self, name: &str) -> Result<String> {
        input::open_target_os(name)
    }

    fn focus_window(&self, window: &str) -> Result<String> {
        input::focus_window_query(window)
    }

    fn close_window(&self, window: Option<&str>) -> Result<String> {
        input::close_window_query(window)
    }

    fn mouse_position(&self) -> (i32, i32) {
        input::mouse_position()
    }

    fn move_mouse(&self, x: i32, y: i32, duration_ms: u64, cancel: &CancelToken) -> Result<()> {
        input::move_mouse(self.virtual_screen(), x, y, duration_ms, cancel)
    }

    fn click(&self, x: Option<i32>, y: Option<i32>, button: MouseButton, count: u32) -> Result<()> {
        input::click_at(self.virtual_screen(), x, y, button, count)
    }

    fn drag(&self, from: (i32, i32), to: (i32, i32), duration_ms: u64, cancel: &CancelToken) -> Result<()> {
        input::drag(self.virtual_screen(), from, to, duration_ms, cancel)
    }

    fn scroll(&self, direction: ScrollDirection, amount: i32, at: Option<(i32, i32)>) -> Result<()> {
        input::scroll(direction, amount, at, self.virtual_screen())
    }

    fn type_text(&self, text: &str) -> Result<()> {
        input::type_text(text)
    }

    fn key(&self, combo: &str) -> Result<()> {
        input::key_combo(combo)
    }

    fn capture_screen(&self) -> Result<Arc<Frame>> {
        Ok(Arc::new(capture::capture_virtual_screen()?))
    }

    fn uia_elements(&self) -> Result<Vec<UiElement>> {
        uia::list_uia_elements()
    }

    fn invoke_element(&self, id: u32) -> Result<bool> {
        if uia::uia_invoke(id).unwrap_or(false) {
            return Ok(true);
        }
        if let Some((cx, cy)) = uia::cached_center(id) {
            self.click(Some(cx), Some(cy), MouseButton::Left, 1)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn set_element_value(&self, id: u32, text: &str) -> Result<bool> {
        uia::uia_set_value(id, text)
    }

    fn ocr(&self, frame: &Frame) -> Result<Vec<OcrLine>> {
        capture::ocr_frame(frame)
    }
}

impl WinDesktop {
    /// Capture the screen and immediately run built-in WinRT OCR on it.
    pub fn capture_and_ocr(&self) -> Result<Vec<OcrLine>> {
        capture::capture_and_ocr().map(|(_, lines)| lines)
    }
}
