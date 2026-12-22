//! Click-through, always-on-top transparent layered overlay for drawing highlights, circles, arrows & banners.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, HWND, LRESULT, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, InvalidateRect, LineTo, MoveToEx, Rectangle, SelectObject, SetBkMode, SetTextColor, HDC,
    HGDIOBJ, PAINTSTRUCT, BLACK_BRUSH, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FW_BOLD, NULL_BRUSH, PS_SOLID,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes, SetTimer, ShowWindow, TranslateMessage,
    LAYERED_WINDOW_ATTRIBUTES_FLAGS, WNDCLASSW, CS_HREDRAW, CS_VREDRAW, LWA_COLORKEY, MSG,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_PAINT, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::overlay::{Color, OverlayShape, OverlaySink};
use crate::{lock, paths};

use super::input::virtual_screen_now;

const WM_OVERLAY_REDRAW: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 7;
const OVERLAY_TIMER_ID: usize = 41;
const LAYERED_FLAG: u32 = LWA_COLORKEY.0;

struct TimedShape {
    shape: OverlayShape,
    expires_at: Instant,
}

#[derive(Default)]
struct OverlayScene {
    items: Vec<TimedShape>,
}

pub struct WinOverlay {
    hwnd: AtomicIsize,
    scene: Arc<Mutex<OverlayScene>>,
}

impl Default for WinOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl WinOverlay {
    pub fn new() -> Self {
        let hwnd_slot = Arc::new(AtomicIsize::new(0));
        let scene = Arc::new(Mutex::new(OverlayScene::default()));
        let slot_clone = hwnd_slot.clone();
        let scene_clone = scene.clone();

        // Create the overlay window on its own message-loop thread so worker threads can PostMessage freely.
        let (tx, rx) = std::sync::mpsc::sync_channel::<usize>(1);
        std::thread::Builder::new()
            .name("freedive-overlay".into())
            .spawn(move || {
                overlay_thread_main(&slot_clone, scene_clone, &tx);
            })
            .expect("spawn overlay thread");

        let hwnd_val = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or(0);
        Self {
            hwnd: AtomicIsize::new(hwnd_val as isize),
            scene,
        }
    }

    fn post_redraw(&self) {
        let h = self.hwnd.load(Ordering::Acquire);
        if h != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    HWND(h as *mut core::ffi::c_void),
                    WM_OVERLAY_REDRAW,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

impl OverlaySink for WinOverlay {
    fn show(&self, items: Vec<OverlayShape>, duration_ms: u64) {
        let now = Instant::now();
        let dur = std::time::Duration::from_millis(duration_ms.clamp(200, 60_000));
        let mut s = lock(&self.scene);
        s.items.extend(items.into_iter().map(|shape| TimedShape {
            shape,
            expires_at: now + dur,
        }));
        if s.items.len() > 80 {
            let drop_n = s.items.len() - 80;
            s.items.drain(..drop_n);
        }
        drop(s);
        self.post_redraw();
    }

    fn banner(&self, text: &str, color: Color) {
        self.show(vec![OverlayShape::Banner { text: text.to_string(), color }], 2800);
    }

    fn clear(&self) {
        lock(&self.scene).items.clear();
        self.post_redraw();
    }
}

fn overlay_thread_main(slot: &Arc<AtomicIsize>, scene: Arc<Mutex<OverlayScene>>, ready: &std::sync::mpsc::SyncSender<usize>) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class_name: Vec<u16> = "FreediveOverlayLayer\0".encode_utf16().collect();

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: windows::Win32::Foundation::HINSTANCE(hinst.0),
            lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        // Pass our state pointer via lpParam? Simpler: store in thread_local!
        OVERLAY_STATE.with(|s| *s.borrow_mut() = Some(scene));

        let vs = virtual_screen_now();
        let ex_style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let hwnd = match CreateWindowExW(
            ex_style,
            windows::core::PCWSTR(class_name.as_ptr()),
            windows::core::PCWSTR::null(),
            WS_POPUP,
            vs.left,
            vs.top,
            vs.width,
            vs.height,
            HWND(std::ptr::null_mut()),
            windows::Win32::UI::WindowsAndMessaging::HMENU(std::ptr::null_mut()),
            hinst,
            None,
        ) {
            Ok(h) => h,
            Err(_) => {
                let _ = ready.send(0);
                return;
            }
        };

        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0x000000), 0, LAYERED_WINDOW_ATTRIBUTES_FLAGS(LAYERED_FLAG));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        slot.store(hwnd.0 as isize, Ordering::Release);
        let _ = ready.send(hwnd.0 as usize);

        let mut msg = MSG::default();
        loop {
            let r = GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0);
            if r.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        OVERLAY_STATE.with(|s| *s.borrow_mut() = None);
        let _ = DestroyWindow(hwnd);
    }
}

thread_local! {
    static OVERLAY_STATE: std::cell::RefCell<Option<Arc<Mutex<OverlayScene>>>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "system" fn overlay_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_OVERLAY_REDRAW => {
            let _ = InvalidateRect(hwnd, None, true);
            let _ = SetTimer(hwnd, OVERLAY_TIMER_ID, 150, None);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == OVERLAY_TIMER_ID {
                OVERLAY_STATE.with(|st| {
                    if let Some(sc) = st.borrow().as_ref() {
                        let mut s = lock(sc);
                        let now = Instant::now();
                        s.items.retain(|it| it.expires_at > now);
                        if s.items.is_empty() {
                            let _ = KillTimer(hwnd, OVERLAY_TIMER_ID);
                        }
                    }
                });
                let _ = InvalidateRect(hwnd, None, true);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            paint_overlay(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn paint_overlay(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.0.is_null() {
        return;
    }

    // Pure black (0,0,0) is the transparent color-key — fill everything black first.
    if let Some(sc) = OVERLAY_STATE.with(|s| s.borrow().clone()) {
        let black_brush = get_stock_object_safe(BLACK_BRUSH.0);
        let items_snapshot: Vec<OverlayShape> = {
            let s = lock(&sc);
            s.items.iter().map(|t| t.shape.clone()).collect()
        };

        // Paint using GDI with a background-filled black rectangle over virtual screen:
        let vs = virtual_screen_now();
        let full = RECT { left: 0, top: 0, right: vs.width, bottom: vs.height };
        FillRect(hdc, &full, black_brush);

        for item in &items_snapshot {
            draw_shape(hdc, &vs, item);
        }
    }

    let _ = EndPaint(hwnd, &ps);
}

unsafe fn get_stock_object_safe(id: i32) -> windows::Win32::Graphics::Gdi::HBRUSH {
    windows::Win32::Graphics::Gdi::HBRUSH(windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::GET_STOCK_OBJECT_FLAGS(id)).0)
}

unsafe fn draw_shape(hdc: HDC, vs: &crate::perception::geometry::VirtualScreen, item: &OverlayShape) {
    match item {
        OverlayShape::Highlight { rect, color, label } => {
            let pen = CreatePen(PS_SOLID, 4, COLORREF(color.to_colorref()));
            let null_br = get_stock_object_safe(NULL_BRUSH.0);
            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
            let old_br = SelectObject(hdc, HGDIOBJ(null_br.0));
            let left = rect.x - vs.left;
            let top = rect.y - vs.top;
            let right = left + rect.w;
            let bottom = top + rect.h;
            let _ = Rectangle(hdc, left, top, right, bottom);
            SelectObject(hdc, old_pen);
            SelectObject(hdc, old_br);
            let _ = DeleteObject(HGDIOBJ(pen.0));

            if let Some(lbl) = label.as_deref().filter(|s| !s.is_empty()) {
                draw_label_box(hdc, left, top, lbl, *color);
            }
        }
        OverlayShape::Circle { center, radius, color, fill } => {
            let r = (*radius).max(6);
            let pen = CreatePen(PS_SOLID, 4, COLORREF(color.to_colorref()));
            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
            let old_br;
            if *fill {
                let br = CreateSolidBrush(COLORREF(color.to_colorref()));
                old_br = SelectObject(hdc, HGDIOBJ(br.0));
                let cx = center.0 - vs.left;
                let cy = center.1 - vs.top;
                let _ = Ellipse(hdc, cx - r, cy - r, cx + r, cy + r);
                SelectObject(hdc, old_br);
                let _ = DeleteObject(HGDIOBJ(br.0));
            } else {
                let null_br = get_stock_object_safe(NULL_BRUSH.0);
                old_br = SelectObject(hdc, HGDIOBJ(null_br.0));
                let cx = center.0 - vs.left;
                let cy = center.1 - vs.top;
                let _ = Ellipse(hdc, cx - r, cy - r, cx + r, cy + r);
                SelectObject(hdc, old_br);
            }
            SelectObject(hdc, old_pen);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
        OverlayShape::Arrow { from, to, color } => {
            let pen = CreatePen(PS_SOLID, 4, COLORREF(color.to_colorref()));
            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
            let fx = from.0 - vs.left;
            let fy = from.1 - vs.top;
            let tx = to.0 - vs.left;
            let ty = to.1 - vs.top;
            let _ = MoveToEx(hdc, fx, fy, None);
            let _ = LineTo(hdc, tx, ty);
            // Arrowhead
            let dx = (fx - tx) as f64;
            let dy = (fy - ty) as f64;
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            let ux = dx / len;
            let uy = dy / len;
            let ah = 22.0;
            let lx = tx as f64 + (ux * 0.7 - uy * 0.7) * ah;
            let ly = ty as f64 + (uy * 0.7 + ux * 0.7) * ah;
            let rx2 = tx as f64 + (ux * 0.7 + uy * 0.7) * ah;
            let ry2 = ty as f64 + (uy * 0.7 - ux * 0.7) * ah;
            let _ = MoveToEx(hdc, lx.round() as i32, ly.round() as i32, None);
            let _ = LineTo(hdc, tx, ty);
            let _ = MoveToEx(hdc, rx2.round() as i32, ry2.round() as i32, None);
            let _ = LineTo(hdc, tx, ty);
            SelectObject(hdc, old_pen);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
        OverlayShape::Text { pos, text, color } => {
            let font = CreateFontW(20, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, 1, 0, 0, 0, 0, windows::core::w!("Segoe UI"));
            let old_f = if !font.0.is_null() { SelectObject(hdc, HGDIOBJ(font.0)) } else { Default::default() };
            SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextColor(hdc, COLORREF(color.to_colorref()));
            let mut w: Vec<u16> = text.encode_utf16().collect();
            let mut rc = RECT { left: pos.0 - vs.left, top: pos.1 - vs.top, right: pos.0 - vs.left + 500, bottom: pos.1 - vs.top + 30 };
            DrawTextW(hdc, &mut w, &mut rc, DT_LEFT | DT_SINGLELINE);
            if !old_f.0.is_null() {
                SelectObject(hdc, old_f);
            }
            if !font.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
        OverlayShape::Banner { text, color } => {
            draw_banner(hdc, vs.width, text, *color);
        }
    }
}

unsafe fn draw_label_box(hdc: HDC, left: i32, top: i32, text: &str, color: Color) {
    let label_top = (top - 30).max(0);
    let rc = RECT { left, top: label_top, right: left + 340, bottom: label_top + 26 };
    let bg = CreateSolidBrush(COLORREF(0x001A1A1A)); // BGR -> dark grey #1A1A1A
    FillRect(hdc, &rc, bg);
    let _ = DeleteObject(HGDIOBJ(bg.0));
    draw_text_on(hdc, &rc, text, color);
}

unsafe fn draw_banner(hdc: HDC, width: i32, text: &str, color: Color) {
    let w = width.min(900).max(260);
    let left = (width - w) / 2;
    let rc = RECT { left, top: 20, right: left + w, bottom: 68 };
    let bg = CreateSolidBrush(COLORREF(0x0022262E)); // dark slate RGB(46,38,34)
    FillRect(hdc, &rc, bg);
    let _ = DeleteObject(HGDIOBJ(bg.0));
    draw_text_on(hdc, &rc, text, color);
}

unsafe fn draw_text_on(hdc: HDC, rc: &RECT, text: &str, color: Color) {
    let font = CreateFontW(18, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, 1, 0, 0, 0, 0, windows::core::w!("Segoe UI"));
    let old_f = if !font.0.is_null() { SelectObject(hdc, HGDIOBJ(font.0)) } else { Default::default() };
    SetBkMode(hdc, TRANSPARENT);
    let _ = SetTextColor(hdc, COLORREF(color.to_colorref()));
    let mut buf: Vec<u16> = paths::truncate_utf8(text, 110).encode_utf16().collect();
    let mut local = *rc;
    DrawTextW(hdc, &mut buf, &mut local, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    if !old_f.0.is_null() {
        SelectObject(hdc, old_f);
    }
    if !font.0.is_null() {
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
}
