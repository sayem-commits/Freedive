//! Global hotkeys and safety hooks on Windows 10:
//! - Configurable voice hotkey (default Ctrl+Shift+Space) toggles voice input.
//! - Esc pressed twice in under 1 second stops the current task (Esc is still passed through to apps).
//! - Tracks physical (non-injected) keyboard/mouse activity so `DesktopBackend` pauses when the user takes control.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
    VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HHOOK, CallNextHookEx, GetMessageW, SetWindowsHookExW, TranslateMessage, DispatchMessageW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
    LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT,
};

use crate::commands::executor::UserActivity;
use crate::desktop::{parse_key_combo, KeyCombo};
use crate::lock;

use crossbeam_channel::{unbounded, Sender};

const VK_ESC_CODE: u32 = 0x1B;

#[derive(Clone, Copy, Default)]
struct ModState {
    ctrl: bool,
    shift: bool,
    alt: bool,
    win: bool,
}

enum HookEvent {
    Hotkey,
    DoubleEsc,
}

struct WatchdogInner {
    last_phys_ms: AtomicU64,
    last_esc_ms: Mutex<Option<u64>>,
    hotkey_vk: u32,
    hotkey_mods: KeyCombo,
    on_double_esc: Mutex<Arc<dyn Fn() + Send + Sync>>,
    on_hotkey: Mutex<Arc<dyn Fn() + Send + Sync>>,
    mod_state: Mutex<ModState>,
}

// RwLock wrapper so state can be swapped at runtime.

static START_INSTANT: OnceLock<Instant> = OnceLock::new();
static SHARED_HOOKS: OnceLock<Arc<WatchdogInner>> = OnceLock::new();

fn monotonic_ms() -> u64 {
    START_INSTANT.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[derive(Clone)]
pub struct WinUserActivity {
    inner: Arc<WatchdogInner>,
}

impl UserActivity for WinUserActivity {
    fn millis_since_last_physical_input(&self) -> u64 {
        let last = self.inner.last_phys_ms.load(Ordering::Acquire);
        monotonic_ms().saturating_sub(last)
    }
}

pub struct InputWatchdog {
    inner: Arc<WatchdogInner>,
    user_activity: WinUserActivity,
    _keep_alive: Option<std::thread::JoinHandle<()>>,
}

impl InputWatchdog {
    /// Install WH_KEYBOARD_LL and WH_MOUSE_LL on a dedicated message-loop thread.
    pub fn start<FStop, FKey>(
        hotkey_combo: &str,
        on_double_esc: FStop,
        on_hotkey: FKey,
    ) -> Arc<Self>
    where
        FStop: Fn() + Send + Sync + 'static,
        FKey: Fn() + Send + Sync + 'static,
    {
        let combo = parse_key_combo(hotkey_combo).unwrap_or_else(|_| parse_key_combo("ctrl+shift+space").unwrap());
        let hotkey_vk = super::input::main_key_vk(&combo.key).map(|(vk, _)| vk as u32).unwrap_or(0x20);

        let shared = Arc::new(WatchdogInner {
            last_phys_ms: AtomicU64::new(0),
            last_esc_ms: Mutex::new(None),
            hotkey_vk,
            hotkey_mods: combo,
            on_double_esc: Mutex::new(Arc::new(on_double_esc)),
            on_hotkey: Mutex::new(Arc::new(on_hotkey)),
            mod_state: Mutex::new(ModState::default()),
        });

        // Dispatch slow callbacks on a worker thread, NEVER inside LL hook callbacks (300 ms hook timeout!).
        let (tx, rx) = unbounded::<HookEvent>();
        {
            let s_cb = shared.clone();
            std::thread::Builder::new()
                .name("freedive-hotkey-events".into())
                .spawn(move || {
                    while let Ok(ev) = rx.recv() {
                        match ev {
                            HookEvent::Hotkey => (lock(&s_cb.on_hotkey).clone())(),
                            HookEvent::DoubleEsc => (lock(&s_cb.on_double_esc).clone())(),
                        }
                    }
                })
                .expect("spawn hotkey dispatch thread");
        }

        let _ = HOOK_EVENT_TX.set(tx.clone());
        let _ = SHARED_HOOKS.set(shared.clone());

        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<u32>(1);
        let s_hook = shared.clone();
        let handle = std::thread::Builder::new()
            .name("freedive-hooks".into())
            .spawn(move || {
                unsafe {
                    let hmod = GetModuleHandleW(windows::core::PCWSTR(std::ptr::null()))
                        .map(|h| HINSTANCE(h.0))
                        .unwrap_or(HINSTANCE(std::ptr::null_mut()));
                    let kb: Result<HHOOK, _> = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_ll_proc), hmod, 0);
                    let ms: Result<HHOOK, _> = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_ll_proc), hmod, 0);
                    let tid = windows::Win32::System::Threading::GetCurrentThreadId();
                    let _ = ready_tx.send(tid);

                    let _keep_kbd = kb.ok();
                    let _keep_ms = ms.ok();
                    // Touch s_hook so reference stays alive for thread scope.
                    let _keep_shared = &s_hook;
                    

                    let mut msg = MSG::default();
                    loop {
                        let r = GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0);
                        if r.0 <= 0 {
                            break;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    if let Some(h) = _keep_kbd {
                        let _ = UnhookWindowsHookEx(h);
                    }
                    if let Some(h) = _keep_ms {
                        let _ = UnhookWindowsHookEx(h);
                    }
                }
            })
            .expect("spawn keyboard hook thread");

        let _tid = ready_rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or(0);
        Arc::new(Self {
            inner: shared,
            user_activity: WinUserActivity { inner: SHARED_HOOKS.get().cloned().expect("shared hooks initialized") },
            _keep_alive: Some(handle),
        })
    }

    pub fn user_activity(&self) -> Arc<dyn UserActivity> {
        Arc::new(self.user_activity.clone())
    }

    pub fn set_double_esc_callback<F>(&self, f: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        *lock(&self.inner.on_double_esc) = Arc::new(f);
    }

    pub fn set_hotkey_callback<F>(&self, f: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        *lock(&self.inner.on_hotkey) = Arc::new(f);
    }
}

/// Milliseconds since the last physical (non-injected) keyboard/mouse press on this PC, or `u64::MAX` if unknown/none.
pub fn millis_since_physical_input() -> u64 {
    match SHARED_HOOKS.get() {
        Some(h) => {
            let last = h.last_phys_ms.load(Ordering::Acquire);
            if last == 0 {
                u64::MAX
            } else {
                monotonic_ms().saturating_sub(last)
            }
        }
        None => u64::MAX,
    }
}

/// Pure decision helper (testable): should Esc presses at `prev_ms` and `now_ms` trigger task stop?
pub fn is_double_esc_within_second(prev_ms: Option<u64>, now_ms: u64) -> bool {
    match prev_ms {
        Some(p) => now_ms.saturating_sub(p) < 1_000,
        None => false,
    }
}

fn modifier_for_vk(vk: u32) -> Option<&'static str> {
    match vk {
        v if v == VK_CONTROL.0 as u32 || v == VK_LCONTROL.0 as u32 || v == VK_RCONTROL.0 as u32 => Some("ctrl"),
        v if v == VK_SHIFT.0 as u32 || v == VK_LSHIFT.0 as u32 || v == VK_RSHIFT.0 as u32 => Some("shift"),
        v if v == VK_MENU.0 as u32 || v == VK_LMENU.0 as u32 || v == VK_RMENU.0 as u32 => Some("alt"),
        v if v == VK_LWIN.0 as u32 || v == VK_RWIN.0 as u32 => Some("win"),
        _ => None,
    }
}

unsafe extern "system" fn kbd_ll_proc(n_code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if n_code >= 0 {
        if let Some(shared) = SHARED_HOOKS.get() {
            let kb = *(lparam.0 as *const KBDLLHOOKSTRUCT);
            let is_injected = (kb.flags.0 & LLKHF_INJECTED.0) != 0;
            if !is_injected {
                let msg = wparam.0 as u32;
                // WM_KEYDOWN=0x100, WM_SYSKEYDOWN=0x104, WM_KEYUP=0x101, WM_SYSKEYUP=0x105
                let is_down = msg == 0x0100 || msg == 0x0104;
                let is_up = msg == 0x0101 || msg == 0x0105;
                let vk = kb.vkCode;

                if is_down || is_up {
                    if let Some(m) = modifier_for_vk(vk) {
                        let mut ms = lock(&shared.mod_state);
                        match m {
                            "ctrl" => ms.ctrl = is_down,
                            "shift" => ms.shift = is_down,
                            "alt" => ms.alt = is_down,
                            "win" => ms.win = is_down,
                            _ => {}
                        }
                    }
                }

                if is_down {
                    shared.last_phys_ms.store(monotonic_ms(), Ordering::Release);

                    if vk == VK_ESC_CODE {
                        let now = monotonic_ms();
                        let mut last = lock(&shared.last_esc_ms);
                        if is_double_esc_within_second(*last, now) {
                            *last = None;
                            drop(last);
                            // Never swallow Esc — pass along so user can still dismiss dialogs too!
                            emit_hook(HookEvent::DoubleEsc);
                            return CallNextHookEx(HHOOK(std::ptr::null_mut()), n_code, wparam, lparam);
                        } else {
                            *last = Some(now);
                        }
                    } else {
                        // Check hotkey match.
                        let ms = *lock(&shared.mod_state);
                        let req = &shared.hotkey_mods;
                        let need_ctrl = req.modifiers.iter().any(|m| m == "ctrl");
                        let need_shift = req.modifiers.iter().any(|m| m == "shift");
                        let need_alt = req.modifiers.iter().any(|m| m == "alt");
                        let need_win = req.modifiers.iter().any(|m| m == "win");
                        if shared.hotkey_vk != 0
                            && vk == shared.hotkey_vk
                            && ms.ctrl == need_ctrl
                            && ms.shift == need_shift
                            && ms.alt == need_alt
                            && ms.win == need_win
                        {
                            emit_hook(HookEvent::Hotkey);
                            return LRESULT(1); // consume hotkey so it doesn't type a space in editors
                        }
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(HHOOK(std::ptr::null_mut()), n_code, wparam, lparam) }
}

static HOOK_EVENT_TX: OnceLock<Sender<HookEvent>> = OnceLock::new();

fn emit_hook(ev: HookEvent) {
    // Fallback sender registered once alongside hooks.
    if let Some(tx) = HOOK_EVENT_TX.get() {
        let _ = tx.send(ev);
    }
}

unsafe extern "system" fn mouse_ll_proc(n_code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if n_code >= 0 {
        if let Some(shared) = SHARED_HOOKS.get() {
            let ms = *(lparam.0 as *const MSLLHOOKSTRUCT);
            if (ms.flags & LLMHF_INJECTED) == 0 {
                let msg = wparam.0 as u32;
                // WM_LBUTTONDOWN 0x201, WM_RBUTTONDOWN 0x204, WM_MBUTTONDOWN 0x207, WM_MOUSEWHEEL 0x20A
                if matches!(msg, 0x0201 | 0x0204 | 0x0207 | 0x020A) {
                    shared.last_phys_ms.store(monotonic_ms(), Ordering::Release);
                }
            }
        }
    }
    unsafe { CallNextHookEx(HHOOK(std::ptr::null_mut()), n_code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_esc_rule_is_strictly_under_one_second() {
        assert!(!is_double_esc_within_second(None, 500));
        assert!(is_double_esc_within_second(Some(1000), 1500));
        assert!(is_double_esc_within_second(Some(1000), 1999));
        assert!(!is_double_esc_within_second(Some(1000), 2000));
        assert!(!is_double_esc_within_second(Some(1000), 2500));
    }
}
