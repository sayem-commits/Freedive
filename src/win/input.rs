//! Windows 10 SendInput keyboard/mouse control and shell/app launching (pure Win32 — no PowerShell/Python helpers needed).

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_WHEEL,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT, MOUSE_EVENT_FLAGS,
    VIRTUAL_KEY, VK_APPS, VK_BACK, VK_CAPITAL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
    VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MEDIA_NEXT_TRACK,
    VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_NEXT, VK_NUMLOCK, VK_OEM_1, VK_OEM_2,
    VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
    VK_OEM_PLUS, VK_PAUSE, VK_PRIOR, VK_SNAPSHOT, VK_RETURN, VK_RIGHT, VK_SCROLL,
    VK_SPACE, VK_TAB, VK_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, SetForegroundWindow, ShowWindow,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_RESTORE, SW_SHOW, WM_CLOSE,
};

use crate::cancel::CancelToken;
use crate::desktop::{
    canonical_app_key, parse_key_combo, resolve_open_target, MouseButton, OpenTarget, ScrollDirection,
};
use crate::perception::geometry::{Rect, VirtualScreen};
use crate::perception::{clean_label, WindowInfo};

const INJECTED_EXTRA_INFO: usize = 0xF7EED1E0;

pub fn virtual_screen_now() -> VirtualScreen {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        VirtualScreen::new(x, y, w, h)
    }
}

fn send_inputs(inputs: &[INPUT]) -> Result<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        bail!("Windows blocked SendInput (the focused window may be running as Administrator — restart Freedive as Administrator if you need to control elevated apps).");
    }
    Ok(())
}

fn mouse_input(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECTED_EXTRA_INFO,
            },
        },
    }
}

pub fn mouse_position() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

fn send_move_abs(vs: VirtualScreen, x: i32, y: i32) -> Result<()> {
    let (ax, ay) = vs.to_send_input_abs(x, y);
    send_inputs(&[mouse_input(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, ax as i32, ay as i32, 0)])
}

pub fn move_mouse(vs: VirtualScreen, x: i32, y: i32, duration_ms: u64, cancel: &CancelToken) -> Result<()> {
    let (sx, sy) = mouse_position();
    if duration_ms <= 20 {
        send_move_abs(vs, x, y)?;
        let _ = cancel;
        return Ok(());
    }
    let start = Instant::now();
    let total_ms = duration_ms as f64;
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let t = (start.elapsed().as_millis() as f64 / total_ms).min(1.0);
        // Smooth cubic ease-in-out so cursor motion looks natural and is interruptible.
        let ease = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
        let ix = (sx as f64 + (x - sx) as f64 * ease).round() as i32;
        let iy = (sy as f64 + (y - sy) as f64 * ease).round() as i32;
        send_move_abs(vs, ix, iy)?;
        if t >= 1.0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    // Settle exact endpoint.
    send_move_abs(vs, x, y)
}

fn click_flags(button: MouseButton) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS) {
    match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    }
}

pub fn click_at(vs: VirtualScreen, x: Option<i32>, y: Option<i32>, button: MouseButton, count: u32) -> Result<()> {
    if let (Some(x), Some(y)) = (x, y) {
        send_move_abs(vs, x, y)?;
        std::thread::sleep(Duration::from_millis(25));
    }
    let (down, up) = click_flags(button);
    let mut inputs = Vec::new();
    for _ in 0..count.clamp(1, 4) {
        inputs.push(mouse_input(down, 0, 0, 0));
        inputs.push(mouse_input(up, 0, 0, 0));
        send_inputs(&inputs)?; // send each click pair atomically together (double click timing)
        std::thread::sleep(Duration::from_millis(if count > 1 { 70 } else { 30 }));
    }
    Ok(())
}

pub fn drag(vs: VirtualScreen, from: (i32, i32), to: (i32, i32), duration_ms: u64, cancel: &CancelToken) -> Result<()> {
    send_move_abs(vs, from.0, from.1)?;
    std::thread::sleep(Duration::from_millis(40));
    send_inputs(&[mouse_input(MOUSEEVENTF_LEFTDOWN, 0, 0, 0)])?;
    // Move with left button held.
    let start = Instant::now();
    let total = duration_ms.max(100) as f64;
    loop {
        if cancel.is_cancelled() {
            send_inputs(&[mouse_input(MOUSEEVENTF_LEFTUP, 0, 0, 0)])?;
            return Ok(());
        }
        let t = (start.elapsed().as_millis() as f64 / total).min(1.0);
        let x = (from.0 as f64 + (to.0 - from.0) as f64 * t).round() as i32;
        let y = (from.1 as f64 + (to.1 - from.1) as f64 * t).round() as i32;
        send_move_abs(vs, x, y)?;
        if t >= 1.0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    std::thread::sleep(Duration::from_millis(50));
    send_inputs(&[mouse_input(MOUSEEVENTF_LEFTUP, 0, 0, 0)])
}

pub fn scroll(direction: ScrollDirection, amount: i32, at: Option<(i32, i32)>, vs: VirtualScreen) -> Result<()> {
    if let Some((x, y)) = at {
        send_move_abs(vs, x, y)?;
        std::thread::sleep(Duration::from_millis(20));
    }
    let clicks = amount.abs().clamp(1, 40) as u32;
    for _ in 0..clicks {
        let (data, flags): (i32, MOUSE_EVENT_FLAGS) = match direction {
            ScrollDirection::Up => (120, MOUSEEVENTF_WHEEL),
            ScrollDirection::Down => (-120, MOUSEEVENTF_WHEEL),
            ScrollDirection::Left => (-120, MOUSEEVENTF_HWHEEL),
            ScrollDirection::Right => (120, MOUSEEVENTF_HWHEEL),
        };
        send_inputs(&[mouse_input(flags, 0, 0, data as u32)])?;
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn key_event_vk(vk: u16, up: bool, extended: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { Default::default() };
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECTED_EXTRA_INFO,
            },
        },
    }
}

fn key_event_unicode(unit: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE },
                time: 0,
                dwExtraInfo: INJECTED_EXTRA_INFO,
            },
        },
    }
}

fn modifier_vks(modifiers: &[String]) -> Vec<(u16, bool)> {
    let mut out = Vec::new();
    for m in modifiers {
        match m.as_str() {
            "ctrl" => out.push((VK_LCONTROL.0, false)),
            "shift" => out.push((VK_LSHIFT.0, true)),
            "alt" => out.push((VK_LMENU.0, true)),
            "win" => out.push((VK_LWIN.0, false)),
            _ => {}
        }
    }
    out
}

pub fn key_combo(combo: &str) -> Result<()> {
    let parsed = parse_key_combo(combo)?;
    let mods = modifier_vks(&parsed.modifiers);

    // If the main key is a single non-ASCII character (e.g. Bangla letter), send via KEYEVENTF_UNICODE.
    if parsed.key.chars().count() == 1 {
        if let Some(ch) = parsed.key.chars().next() {
            if !ch.is_ascii() {
                return type_text(&ch.to_string());
            }
        }
    }

    let (vk, ext) = main_key_vk(&parsed.key)?;
    let mut inputs = Vec::with_capacity(mods.len() * 2 + 2);
    for (mvk, _) in &mods {
        inputs.push(key_event_vk(*mvk, false, false));
    }
    inputs.push(key_event_vk(vk, false, ext));
    inputs.push(key_event_vk(vk, true, ext));
    for (mvk, _) in mods.iter().rev() {
        inputs.push(key_event_vk(*mvk, true, false));
    }
    send_inputs(&inputs)
}

pub fn type_text(text: &str) -> Result<()> {
    // Send Unicode UTF-16 code units in chunks (handles Bangla, emoji surrogate pairs, Cyrillic, CJK, etc.).
    let units: Vec<u16> = text.encode_utf16().collect();
    for chunk in units.chunks(40) {
        let mut inputs = Vec::with_capacity(chunk.len() * 2);
        for &u in chunk {
            inputs.push(key_event_unicode(u, false));
            inputs.push(key_event_unicode(u, true));
        }
        send_inputs(&inputs)?;
        std::thread::sleep(Duration::from_millis(4));
    }
    Ok(())
}

pub(crate) fn main_key_vk(key: &str) -> Result<(u16, bool)> {
    let k = key.trim().to_ascii_lowercase();
    if let Some(d) = k.strip_prefix('f').and_then(|s| s.parse::<u32>().ok()) {
        if (1..=24).contains(&d) {
            return Ok(((VK_F1.0 as u32 + d - 1) as u16, false));
        }
    }
    if k.len() == 1 {
        let c = k.chars().next().unwrap();
        if c.is_ascii_alphabetic() {
            return Ok((c.to_ascii_uppercase() as u16, false));
        }
        if c.is_ascii_digit() {
            return Ok((c as u16, false));
        }
        let v = match c {
            '-' => VK_OEM_MINUS.0,
            '=' => VK_OEM_PLUS.0,
            '[' => VK_OEM_4.0,
            ']' => VK_OEM_6.0,
            '\\' => VK_OEM_5.0,
            ';' => VK_OEM_1.0,
            '\'' => VK_OEM_7.0,
            ',' => VK_OEM_COMMA.0,
            '.' => VK_OEM_PERIOD.0,
            '/' => VK_OEM_2.0,
            '`' => VK_OEM_3.0,
            _ => bail!("Unsupported key character '{c}'"),
        };
        return Ok((v, false));
    }
    match k.as_str() {
        "enter" => Ok((VK_RETURN.0, false)),
        "esc" => Ok((VK_ESCAPE.0, false)),
        "tab" => Ok((VK_TAB.0, false)),
        "space" => Ok((VK_SPACE.0, false)),
        "backspace" => Ok((VK_BACK.0, false)),
        "delete" => Ok((VK_DELETE.0, true)),
        "insert" => Ok((VK_INSERT.0, true)),
        "home" => Ok((VK_HOME.0, true)),
        "end" => Ok((VK_END.0, true)),
        "pageup" => Ok((VK_PRIOR.0, true)),
        "pagedown" => Ok((VK_NEXT.0, true)),
        "up" => Ok((VK_UP.0, true)),
        "down" => Ok((VK_DOWN.0, true)),
        "left" => Ok((VK_LEFT.0, true)),
        "right" => Ok((VK_RIGHT.0, true)),
        "win" => Ok((VK_LWIN.0, false)),
        "capslock" => Ok((VK_CAPITAL.0, false)),
        "numlock" => Ok((VK_NUMLOCK.0, true)),
        "scrolllock" => Ok((VK_SCROLL.0, false)),
        "printscreen" => Ok((VK_SNAPSHOT.0, true)),
        "pause" => Ok((VK_PAUSE.0, false)),
        "apps" => Ok((VK_APPS.0, true)),
        "volumeup" => Ok((VK_VOLUME_UP.0, false)),
        "volumedown" => Ok((VK_VOLUME_DOWN.0, false)),
        "volumemute" => Ok((VK_VOLUME_MUTE.0, false)),
        "mediaplaypause" => Ok((VK_MEDIA_PLAY_PAUSE.0, false)),
        "medianext" => Ok((VK_MEDIA_NEXT_TRACK.0, false)),
        "mediaprev" => Ok((VK_MEDIA_PREV_TRACK.0, false)),
        _ => bail!("Unknown key '{key}'"),
    }
}


// ============================================================================
// Windows enumeration, focus & open apps
// ============================================================================

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: windows::Win32::Foundation::LPARAM) -> windows::Win32::Foundation::BOOL {
    let out = &mut *(lparam.0 as *mut Vec<HWND>);
    out.push(hwnd);
    windows::Win32::Foundation::BOOL(1)
}

pub fn hwnd_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied.max(0) as usize])
    }
}

pub fn pid_for_hwnd(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
    }
    pid
}

pub fn process_name_for_pid(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        let Ok(h) = h else { return String::new() };
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, windows::Win32::System::Threading::PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut size);
        let _ = windows::Win32::Foundation::CloseHandle(h);
        if ok.is_err() {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..size as usize]);
        path.rsplit('\\').next().unwrap_or(&path).to_string()
    }
}

pub fn window_info(hwnd: HWND) -> WindowInfo {
    let rect = hwnd_rect(hwnd);
    let title = hwnd_title(hwnd);
    let pid = pid_for_hwnd(hwnd);
    WindowInfo {
        hwnd: hwnd.0 as u64,
        title,
        process_name: process_name_for_pid(pid),
        pid,
        rect,
        minimized: unsafe { IsIconic(hwnd).as_bool() },
    }
}

pub fn hwnd_rect(hwnd: HWND) -> Rect {
    let mut r = windows::Win32::Foundation::RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    Rect::new(r.left, r.top, (r.right - r.left).max(0), (r.bottom - r.top).max(0))
}

pub fn list_windows_os() -> Vec<WindowInfo> {
    let mut hwnds = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_proc),
            windows::Win32::Foundation::LPARAM(&mut hwnds as *mut Vec<HWND> as isize),
        );
    }
    hwnds
        .into_iter()
        .filter(|h| unsafe { IsWindowVisible(*h).as_bool() })
        .map(|h| window_info(h))
        .filter(|w| w.hwnd != 0 && !w.title.trim().is_empty() && w.rect.w > 0 && w.rect.h > 0)
        .collect()
}

pub fn foreground_hwnd() -> HWND {
    unsafe { GetForegroundWindow() }
}

pub fn find_window_match(query: &str) -> Option<HWND> {
    let q = query.trim().trim_matches('"').to_ascii_lowercase();
    let norm_app = crate::desktop::normalize_app_name(query).to_ascii_lowercase();
    let wins = list_windows_os();

    // 1. Exact title match (excluding our own HUD title when another matches).
    for w in &wins {
        if w.title.to_ascii_lowercase() == q {
            return Some(HWND(w.hwnd as *mut core::ffi::c_void));
        }
    }
    // 2. Process name match (e.g. "chrome", "notepad", "notepad.exe").
    for w in &wins {
        let p = w.process_name.to_ascii_lowercase();
        let p_stem = p.strip_suffix(".exe").unwrap_or(&p);
        let target_stem = norm_app.as_str();
        let known_exec = match target_stem {
            "chrome" => "chrome",
            "msedge" | "edge" => "msedge",
            "calc" | "calculator" => "calculatorapp",
            "notepad" => "notepad",
            "taskmgr" => "taskmgr",
            _ => target_stem,
        };
        if p_stem == known_exec || p_stem == q || (p_stem.starts_with(known_exec) && known_exec.len() >= 4) {
            return Some(HWND(w.hwnd as *mut core::ffi::c_void));
        }
    }
    // 3. Substring title match.
    for w in &wins {
        let tl = w.title.to_ascii_lowercase();
        if (!q.is_empty() && tl.contains(&q)) || (tl.contains(&norm_app) && norm_app.len() >= 3) {
            return Some(HWND(w.hwnd as *mut core::ffi::c_void));
        }
    }
    None
}

pub fn focus_hwnd(hwnd: HWND) -> Result<String> {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = BringWindowToTop(hwnd);
        if !SetForegroundWindow(hwnd).as_bool() {
            // Windows restricts foreground stealing; simulate Alt press to relax foreground lock.
            send_inputs(&[
                key_event_vk(0x12, false, false), // VK_MENU
                key_event_vk(0x12, true, false),
            ])?;
            let _ = SetForegroundWindow(hwnd);
        }
    }
    std::thread::sleep(Duration::from_millis(150));
    Ok(format!("Focused '{}'", clean_label(&hwnd_title(hwnd), 60)))
}

pub fn close_hwnd(hwnd: HWND) -> Result<String> {
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::PostMessageW(hwnd, WM_CLOSE, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0))
            .context("PostMessage WM_CLOSE")?;
    }
    Ok(format!("Asked '{}' to close", clean_label(&hwnd_title(hwnd), 60)))
}

pub fn focus_window_query(query: &str) -> Result<String> {
    let hwnd = find_window_match(query).ok_or_else(|| anyhow::anyhow!("Couldn't find an open window matching '{query}'. Open windows: {}", list_windows_os().into_iter().map(|w| w.title).take(8).collect::<Vec<_>>().join(", ")))?;
    focus_hwnd(hwnd)
}

pub fn close_window_query(query: Option<&str>) -> Result<String> {
    let hwnd = match query {
        Some(q) if !q.trim().is_empty() => find_window_match(q).ok_or_else(|| anyhow::anyhow!("No open window found for '{q}'"))?,
        _ => foreground_hwnd(),
    };
    if hwnd.0.is_null() {
        bail!("There is no active window to close.");
    }
    close_hwnd(hwnd)
}

/// Open an application, URL, Windows URI (`ms-settings:...`), folder or document on Windows 10.
pub fn open_target_os(raw_target: &str) -> Result<String> {
    let target = raw_target.trim();
    if target.is_empty() {
        bail!("Open target cannot be empty");
    }

    let resolved = resolve_open_target(target);
    match resolved {
        OpenTarget::Uri(u) => {
            shell_open_str(&u)?;
            Ok(format!("Opened {u}"))
        }
        OpenTarget::Path(p) => {
            shell_open_str(&p.to_string_lossy())?;
            Ok(format!("Opened {}", p.display()))
        }
        OpenTarget::App(app) => {
            let key = canonical_app_key(&app);
            // Known UWP / Settings URIs.
            match key.as_str() {
                "calculator" => {
                    if shell_open_str("calculator:").is_ok() {
                        return Ok("Opened Calculator".into());
                    }
                }
                "settings" => {
                    shell_open_str("ms-settings:")?;
                    return Ok("Opened Windows Settings".into());
                }
                _ => {}
            }

            // Known executable names on PATH or standard locations (most reliable).
            let exe_candidates = exe_candidates_for(&key);
            for exe in &exe_candidates {
                if try_spawn_detached(exe, &[]).is_ok() {
                    return Ok(format!("Opened {app}"));
                }
            }

            // Try searching Start Menu shortcuts (.lnk) across per-user and all-users folders.
            if let Some(lnk) = find_start_menu_shortcut(&key) {
                if shell_open_path(&lnk) {
                    return Ok(format!("Opened {app}"));
                }
            }

            // Fallback: ShellExecuteW on the raw name (uses App Paths registry like Chrome -> chrome.exe!).
            if shell_open_str(&app).is_ok() || shell_open_str(&format!("{app}.exe")).is_ok() {
                return Ok(format!("Opened {app}"));
            }

            // Fallback: `cmd /d /s /c start "" "<name>"` (handles shell AppsFolder apps like Store apps).
            if run_start_shell(&app).is_ok() {
                std::thread::sleep(Duration::from_millis(400));
                return Ok(format!("Opened {app}"));
            }

            bail!(
                "Couldn't find an app called '{app}' to open. Is it installed? You can give me its full path or website URL instead."
            );
        }
    }
}

fn exe_candidates_for(key: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    match key {
        "notepad" => v.push("notepad.exe".into()),
        "calc" | "calculator" => {
            v.push("calc.exe".into());
        }
        "chrome" => {
            push_if_exists(&mut v, r"C:\Program Files\Google\Chrome\Application\chrome.exe");
            push_if_exists(&mut v, r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe");
            v.push("chrome.exe".into());
        }
        "msedge" | "edge" => {
            push_if_exists(&mut v, r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe");
            push_if_exists(&mut v, r"C:\Program Files\Microsoft\Edge\Application\msedge.exe");
            v.push("msedge.exe".into());
        }
        "mspaint" => v.push("mspaint.exe".into()),
        "explorer" => v.push("explorer.exe".into()),
        "taskmgr" => v.push("taskmgr.exe".into()),
        "cmd" => v.push("cmd.exe".into()),
        "powershell" => v.push("powershell.exe".into()),
        "wt" => {
            v.push("wt.exe".into());
        }
        "code" => v.push("code.exe".into()),
        other if !other.contains(' ') && !other.contains(':') && other.len() <= 32 => {
            v.push(format!("{other}.exe"));
            if other.chars().all(|c| c.is_ascii_alphanumeric()) {
                v.push(other.to_string());
            }
        }
        _ => {}
    }
    v
}

fn push_if_exists(list: &mut Vec<String>, p: &str) {
    if std::path::Path::new(p).exists() {
        list.push(p.to_string());
    }
}

fn try_spawn_detached(exe: &str, args: &[&str]) -> Result<()> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    cmd.spawn().with_context(|| format!("spawn {exe}"))?;
    Ok(())
}

fn shell_open_str(target: &str) -> Result<()> {
    let wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let r = ShellExecuteW(windows::Win32::Foundation::HWND(std::ptr::null_mut()), PCWSTR(op.as_ptr()), PCWSTR(wide.as_ptr()), PCWSTR(std::ptr::null()), PCWSTR(std::ptr::null()), SW_SHOW);
        // ShellExecuteW returns value > 32 on success.
        if (r.0 as isize) > 32 {
            Ok(())
        } else {
            bail!("ShellExecute failed for '{target}' (code {:?})", r.0)
        }
    }
}

fn shell_open_path(p: &std::path::Path) -> bool {
    shell_open_str(&p.to_string_lossy()).is_ok()
}

fn run_start_shell(app: &str) -> Result<()> {
    // Guard against shell metacharacters in app name.
    if app.contains('&') || app.contains('|') || app.contains('>') || app.contains('<') || app.contains('^') || app.contains('\n') || app.contains('"') {
        bail!("App name has shell metacharacters");
    }
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/d", "/s", "/c", "start", "", &format!("\"{app}\"")]);
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("start shell")?;
    Ok(())
}

fn find_start_menu_shortcut(app_key: &str) -> Option<PathBuf> {
    let app_key = app_key.trim_end_matches(".exe").to_ascii_lowercase();
    if app_key.len() < 2 {
        return None;
    }
    let mut roots = Vec::new();
    if let Ok(a) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(a).join("Microsoft").join("Windows").join("Start Menu").join("Programs"));
    }
    if let Ok(p) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(p).join("Microsoft").join("Windows").join("Start Menu").join("Programs"));
    }
    let mut candidates: Vec<(i32, PathBuf)> = Vec::new();
    for root in roots {
        walk_shortcuts(&root, 0, &app_key, &mut candidates);
    }
    candidates.sort_by_key(|(score, _)| -*score);
    candidates.into_iter().next().map(|(_, p)| p)
}

fn walk_shortcuts(dir: &std::path::Path, depth: usize, needle: &str, out: &mut Vec<(i32, PathBuf)>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_shortcuts(&p, depth + 1, needle, out);
            continue;
        }
        if p.extension().map(|x| x.eq_ignore_ascii_case("lnk")).unwrap_or(false) {
            let stem = p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            let score = if stem == needle {
                Some(100)
            } else if stem.replace(' ', "") == needle.replace(' ', "") {
                Some(90)
            } else if stem.contains(needle) && needle.len() >= 4 {
                Some(60)
            } else {
                None
            };
            if let Some(sc) = score {
                out.push((sc, p));
            }
        }
    }
}
