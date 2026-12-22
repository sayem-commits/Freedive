//! Native Win32 HUD window for Freedive on Windows 10 (pure Rust `windows` crate — no webview, no browser, no Electron).

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::agent::Agent;
use crate::cancel::CancelToken;
use crate::config::SpeedPreset;
use crate::event::{AgentEvent, EventBus};
use crate::models::catalog::{
    brain_bundle, human_bytes, stt_bundle, vision_bundle, voice_bundle, BrainPreset, SttPreset,
};
use crate::models::downloader::{bundle_ready, download_bundles};
use crate::overlay::OverlaySink;
use crate::paths::Paths;
use crate::speech::SpeechBridge;
use crate::win::{InputWatchdog, WinDesktop, WinOverlay};
use crate::{lock, read};

use super::audio::WinAudio;

const ID_INPUT: i32 = 101;
const ID_SEND: i32 = 102;
const ID_VOICE: i32 = 103;
const ID_STOP: i32 = 104;
const ID_MODELS: i32 = 105;
const ID_SPEED: i32 = 106;
const ID_LOG: i32 = 107;
const ID_STATUS: i32 = 108;
const ID_DOWNLOAD_VOICE: i32 = 109;

const WM_USER_APPEND: u32 = WM_APP + 20;
fn cref(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(((b as u32) << 16) | ((g as u32) << 8) | (r as u32))
}

struct HudShared {
    agent: Arc<Agent>,
    paths: Paths,
    status: Arc<Mutex<String>>,
    log: Arc<Mutex<Vec<String>>>,
    listening: Arc<AtomicBool>,
    downloading: Arc<AtomicBool>,
    cancel_dl: Arc<Mutex<CancelToken>>,
    hwnd_slot: Arc<AtomicIsize>,
}

unsafe extern "system" fn input_subclass_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_KEYDOWN && (wparam.0 as u32) == VK_RETURN.0 as u32 {
        let ctrl_held = (windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(
            windows::Win32::UI::Input::KeyboardAndMouse::VK_CONTROL.0 as i32,
        ) as u16 & 0x8000) != 0;
        if !ctrl_held {
            // Submit Enter without inserting newline.
            let parent = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd).unwrap_or_default();
            let _ = PostMessageW(parent, WM_COMMAND, WPARAM(ID_SEND as usize), LPARAM(0));
            return LRESULT(0);
        }
    }
    let old = INPUT_OLD_PROC.with(|p| p.get());
    CallWindowProcW(old, hwnd, msg, wparam, lparam)
}

thread_local! {
    static INPUT_OLD_PROC: std::cell::Cell<windows::Win32::UI::WindowsAndMessaging::WNDPROC> = const { std::cell::Cell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn append_log_now(shared: &HudShared, text: &str) {
    {
        let mut log = lock(&shared.log);
        for line in text.lines() {
            let l = line.trim();
            if !l.is_empty() {
                log.push(l.to_string());
            }
        }
        if log.len() > 400 {
            let n = log.len() - 400;
            log.drain(..n);
        }
    }
    let h = shared.hwnd_slot.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut core::ffi::c_void), WM_USER_APPEND, WPARAM(0), LPARAM(0));
        }
    }
}

fn set_status_now(shared: &HudShared, status: String) {
    *lock(&shared.status) = status;
    let h = shared.hwnd_slot.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut core::ffi::c_void), WM_USER_APPEND, WPARAM(1), LPARAM(0));
        }
    }
}

/// Launch the standalone Windows HUD and block on its message loop until closed.
pub fn run_hud(paths: Paths) -> anyhow::Result<()> {
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }

    paths.ensure_all()?;
    let cfg = crate::Config::load_from_paths(&paths);
    let events = EventBus::new();

    let desktop = WinDesktop::new();
    let overlay: Arc<WinOverlay> = Arc::new(WinOverlay::new());
    let overlay_sink: Arc<dyn OverlaySink> = overlay;

    // SpeechManager is the live SpeechBridge (lazy-loads Whisper STT and Kokoro TTS).
    let audio = Arc::new(WinAudio);
    let speech_mgr = Arc::new(crate::speech::SpeechManager::new(audio));
    speech_mgr.set_voice(&cfg.voice, cfg.voice_speed);

    #[cfg(feature = "local-brain")]
    {
        let models_root = paths.models_dir.clone();
        let hud_paths = paths.clone();
        speech_mgr.set_stt_factory(move || {
            let cur = crate::Config::load_from_paths(&hud_paths);
            Ok(Box::new(crate::speech::engines::WhisperStt::new(&models_root, cur.stt_preset())))
        });
    }
    #[cfg(feature = "local-ai")]
    {
        let models_root = paths.models_dir.clone();
        speech_mgr.set_tts_factory(move || {
            Ok(Box::new(crate::speech::engines::KokoroTts::new(&models_root)))
        });
    }

    let speech_bridge: Arc<dyn SpeechBridge> = speech_mgr;

    let agent = Arc::new(Agent::new(
        desktop,
        overlay_sink,
        speech_bridge,
        paths.clone(),
        cfg.clone(),
        events.clone(),
    ));
    agent.apply_config(&cfg);
    agent.start_worker();

    // Confirm callback uses native Windows MessageBox Yes/No so risky actions always get human approval.
    let hwnd_for_confirm = Arc::new(AtomicIsize::new(0));
    {
        let hslot = hwnd_for_confirm.clone();
        agent.executor.set_confirm_handler(Arc::new(move |reason| {
            let text = format!("{reason}\n\nDo you want Freedive to do this? Click Yes to allow or No to cancel.");
            let wtext = wide(&text);
            let wtitle = wide("Freedive - Confirmation required");
            let parent = HWND(hslot.load(Ordering::Acquire) as *mut core::ffi::c_void);
            let r = unsafe {
                MessageBoxW(parent, PCWSTR(wtext.as_ptr()), PCWSTR(wtitle.as_ptr()), MB_YESNO | MB_ICONWARNING | MB_TOPMOST)
            };
            r == IDYES
        }));
    }

    // Watchdog: Esc twice <1s -> stop task; hotkey -> voice input toggle.
    let voice_listening = Arc::new(AtomicBool::new(false));
    let agent_weak: Weak<Agent> = Arc::downgrade(&agent);
    let agent_weak_hk: Weak<Agent> = Arc::downgrade(&agent);
    let vlisten_hk = voice_listening.clone();
    let watchdog = InputWatchdog::start(&cfg.hotkey_combo, move || {
        if let Some(a) = agent_weak.upgrade() {
            a.stop_current_task();
        }
    }, move || {
        if let Some(a) = agent_weak_hk.upgrade() {
            if vlisten_hk.load(Ordering::Acquire) {
                a.stop_current_task();
                vlisten_hk.store(false, Ordering::Release);
            } else {
                a.stop_current_task();
                vlisten_hk.store(true, Ordering::Release);
                a.enqueue_voice(None);
            }
        }
    });
    agent.executor.set_user_activity(watchdog.user_activity());
    agent.confirming_with_dialogs.store(true, Ordering::Release);

    // Subscribe to events for HUD log updates.
    let sub = agent.events.subscribe();
    let shared = Arc::new(HudShared {
        agent: agent.clone(),
        paths: paths.clone(),
        status: Arc::new(Mutex::new("Ready".into())),
        log: Arc::new(Mutex::new(Vec::new())),
        listening: voice_listening,
        downloading: Arc::new(AtomicBool::new(false)),
        cancel_dl: Arc::new(Mutex::new(CancelToken::new())),
        hwnd_slot: hwnd_for_confirm,
    });

    {
        let mut lg = lock(&shared.log);
        lg.push("Welcome to Freedive — running 100% locally on your Windows 10 PC.".into());
        lg.push("No Python, no Ollama, no ChatGPT, no cloud APIs.".into());
        if !agent.neural_brain_ready() {
            lg.push("Quick start: type a command below (e.g. 'open notepad and type hello', 'screenshot', 'open youtube') and press Enter.".into());
            lg.push("For full local AI autonomy (Qwen brain) + natural voice (Kokoro + Whisper), click [Models] to download from Hugging Face.".into());
        }
        lg.push(format!("Voice hotkey: {} (press to talk, press again to stop). Press Esc twice quickly to stop the current task.", cfg.hotkey_combo));
    }

    let shared_for_wnd = shared.clone();
    let shared_ptr = Box::into_raw(Box::new(HudRunState {
        shared: shared_for_wnd,
        sub: Mutex::new(Some(sub)),
    })) as isize;

    unsafe {
        let hinst = GetModuleHandleW(PCWSTR(std::ptr::null()))?;
        let class = wide("FreediveNativeHUDClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(hud_wnd_proc),
            hInstance: HINSTANCE(hinst.0),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(CreateSolidBrush(cref(18, 23, 34)).0),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let title = wide("Freedive - Local Voice & Command Agent");
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_SIZEBOX | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            760,
            760,
            HWND(std::ptr::null_mut()),
            HMENU(std::ptr::null_mut()),
            hinst,
            Some(shared_ptr as *const core::ffi::c_void),
        )?;

        shared.hwnd_slot.store(hwnd.0 as isize, Ordering::Release);
        show_children(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = windows::Win32::Graphics::Gdi::UpdateWindow(hwnd);

        // Event polling timer on the HUD thread.
        SetTimer(hwnd, 55, 120, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    Ok(())
}

struct HudRunState {
    shared: Arc<HudShared>,
    sub: Mutex<Option<crate::event::EventSubscription>>,
}

fn show_children(_hwnd: HWND) {}

fn dlg_item(hwnd: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(hwnd, id).unwrap_or_default() }
}

fn make_child(parent: HWND, class: &str, text: &str, id: i32, style: WINDOW_STYLE, x: i32, y: i32, w: i32, h: i32) -> HWND {
    unsafe {
        let cls = wide(class);
        let txt = wide(text);
        let hinst = GetModuleHandleW(PCWSTR(std::ptr::null())).unwrap_or_default();
        CreateWindowExW(
            WS_EX_CLIENTEDGE,
            PCWSTR(cls.as_ptr()),
            PCWSTR(txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            parent,
            HMENU(id as *mut core::ffi::c_void),
            hinst,
            None,
        )
        .unwrap_or_default()
    }
}

unsafe fn layout_children(hwnd: HWND, client: RECT) {
    let w = (client.right - client.left).max(460);
    let h = (client.bottom - client.top).max(400);
    let pad = 14;

    let status_hwnd = dlg_item(hwnd, ID_STATUS);
    if !status_hwnd.0.is_null() {
        let _ = MoveWindow(status_hwnd, pad, 12, w - 2 * pad, 34, true);
    }

    let log_hwnd = dlg_item(hwnd, ID_LOG);
    if !log_hwnd.0.is_null() {
        let _ = MoveWindow(log_hwnd, pad, 52, w - 2 * pad, (h - 195).max(80), true);
    }

    let btn_bar_y = (h - 136).max(170);
    let btn_w = ((w - 2 * pad - 40) / 5).max(56);
    let mut bx = pad;
    for id in [ID_VOICE, ID_STOP, ID_MODELS, ID_SPEED] {
        let b = dlg_item(hwnd, id);
        if !b.0.is_null() {
            let _ = MoveWindow(b, bx, btn_bar_y, btn_w, 34, true);
        }
        bx += btn_w + 10;
    }
    let more_b = dlg_item(hwnd, ID_DOWNLOAD_VOICE);
    if !more_b.0.is_null() {
        let _ = MoveWindow(more_b, bx, btn_bar_y, (w - pad - bx).max(50), 34, true);
    }

    let in_y = btn_bar_y + 44;
    let in_w = (w - 2 * pad - 100).max(120);
    let input_h = dlg_item(hwnd, ID_INPUT);
    if !input_h.0.is_null() {
        let _ = MoveWindow(input_h, pad, in_y, in_w, 50, true);
    }
    let send_h = dlg_item(hwnd, ID_SEND);
    if !send_h.0.is_null() {
        let _ = MoveWindow(send_h, pad + in_w + 8, in_y, (w - (pad + in_w + 8) - pad).max(60), 50, true);
    }
}

fn refresh_log_into_box(hwnd: HWND, lines: &[String]) {
    unsafe {
        let log_hwnd = dlg_item(hwnd, ID_LOG);
        if log_hwnd.0.is_null() {
            return;
        }
        let joined = lines.join("\r\n");
        let w = wide(&joined);
        let cur_len = SendMessageW(log_hwnd, WM_GETTEXTLENGTH, WPARAM(0), LPARAM(0)).0;
        if (cur_len as usize) != w.len() - 1 {
            // Check only whether string changed by replacing if last line differs — simplest cheap way: set text.
            SetWindowTextW(log_hwnd, PCWSTR(w.as_ptr())).ok();
            let txt_len = joined.encode_utf16().count();
            SendMessageW(log_hwnd, windows::Win32::UI::Controls::EM_SETSEL, WPARAM(txt_len), LPARAM(txt_len as isize));
            SendMessageW(log_hwnd, windows::Win32::UI::Controls::EM_SCROLLCARET, WPARAM(0), LPARAM(0));
        }
    }
}

fn refresh_status_label(hwnd: HWND, status: &str, listening: bool) {
    unsafe {
        let sh = dlg_item(hwnd, ID_STATUS);
        if !sh.0.is_null() {
            let label = if listening { format!("● Listening — speak now   |   {status}") } else { format!("{status}") };
            let w = wide(&label);
            let _ = SetWindowTextW(sh, PCWSTR(w.as_ptr()));
        }
    }
}

fn poll_events(hwnd: HWND, st: &HudRunState) {
    let mut lines_added = Vec::new();
    if let Some(sub) = lock(&st.sub).as_ref() {
        for item in sub.receiver.try_iter() {
            match &item.event {
                AgentEvent::TaskStarted { goal } => {
                    lines_added.push(format!("You: {goal}"));
                    set_status_now(&st.shared, format!("Working on: {goal}"));
                }
                AgentEvent::StepStarted { description, .. } => {
                    lines_added.push(format!("  -> {description}"));
                    set_status_now(&st.shared, description.clone());
                }
                AgentEvent::StepFinished { ok, detail, .. } => {
                    if !*ok {
                        lines_added.push(format!("     x {detail}"));
                    }
                }
                AgentEvent::AssistantText { text } => lines_added.push(format!("Freedive: {text}")),
                AgentEvent::TaskFinished { summary } => {
                    lines_added.push(format!("Done: {summary}"));
                    set_status_now(&st.shared, "Ready".into());
                    st.shared.listening.store(false, Ordering::Release);
                }
                AgentEvent::TaskStopped => {
                    lines_added.push("■ Task stopped (Freedive is still running).".into());
                    set_status_now(&st.shared, "Task stopped — Ready".into());
                    st.shared.listening.store(false, Ordering::Release);
                }
                AgentEvent::Transcript { text } => {
                    st.shared.listening.store(false, Ordering::Release);
                    lines_added.push(format!("Heard: \"{text}\""));
                }
                AgentEvent::Listening { hint } => {
                    st.shared.listening.store(true, Ordering::Release);
                    set_status_now(&st.shared, hint.clone());
                }
                AgentEvent::Progress(p) => {
                    if !p.finished || p.file_index == 1 {
                        set_status_now(&st.shared, format!("Downloading {}: {}%", p.bundle_label, (p.fraction() * 100.0).round() as i32));
                    }
                }
                AgentEvent::ModelsChanged => {
                    lines_added.push("Models downloaded and verified! Local brain and voice features are now ready.".into());
                    set_status_now(&st.shared, "Models ready".into());
                }
                AgentEvent::Error { message } => {
                    lines_added.push(format!("Notice: {message}"));
                    st.shared.listening.store(false, Ordering::Release);
                }
                AgentEvent::Status { text } => {
                    set_status_now(&st.shared, text.clone());
                }
                _ => {}
            }
        }
    }

    if !lines_added.is_empty() {
        append_log_now(&st.shared, &lines_added.join("\n"));
        let l = lock(&st.shared.log);
        refresh_log_into_box(hwnd, &l);
    }
    let status_txt = lock(&st.shared.status).clone();
    refresh_status_label(hwnd, &status_txt, st.shared.listening.load(Ordering::Acquire));
}

fn submit_input_text(hwnd: HWND, st: &HudRunState) {
    unsafe {
        let h = dlg_item(hwnd, ID_INPUT);
        if h.0.is_null() {
            return;
        }
        let len = GetWindowTextLengthW(h);
        if len <= 0 {
            return;
        }
        let mut buf = vec![0u16; (len + 2) as usize];
        let n = GetWindowTextW(h, &mut buf);
        let text = String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string();
        if text.is_empty() {
            return;
        }
        let empty = wide("");
        let _ = SetWindowTextW(h, PCWSTR(empty.as_ptr()));
        st.shared.listening.store(false, Ordering::Release);

        // Handle simple HUD-local commands for convenience ("/models", "/voice", "/stop", "/speed fast").
        let low = text.to_ascii_lowercase();
        if low == "/models" {
            start_model_download(hwnd, st, DownloadChoice::BilingualPack);
            return;
        }
        if low == "/bn" || low == "/en" || low == "/auto" {
            let cur_cfg = crate::Config::load_from_paths(&st.shared.paths);
            if matches!(low.as_str(), "/bn" | "/auto") && !cur_cfg.stt_preset().multilingual() {
                let multi_ready = crate::speech::engines::WhisperStt::is_ready(
                    &st.shared.paths.models_dir,
                    SttPreset::SmallMulti,
                );
                if !multi_ready {
                    append_log_now(
                        &st.shared,
                        "Bangla (`/bn` or `/auto`) needs our ONE bilingual Whisper model (~261 MB). You currently have the tiny English-only model (~44 MB) selected. Download the Bangla+English model once with: freedive models download multilingual  (or HUD Models -> Yes). After that, switching between /bn, /en and /auto costs 0 MB forever!",
                    );
                    return;
                }
                let lang = low.trim_start_matches('/').to_string();
                let _ = st.shared.agent.update_config(move |c| {
                    c.speech_model = "multilingual".into();
                    c.stt_language = lang;
                });
            } else {
                let lang = low.trim_start_matches('/').to_string();
                let _ = st.shared.agent.update_config(move |c| {
                    c.stt_language = lang;
                });
            }
            let msg = match low.as_str() {
                "/bn" => "Listening mode: Bangla (বাংলা) only. Switched on the ONE shared bilingual Whisper model — 0 MB extra download.",
                "/en" => "Listening mode: English only. Switched `stt_language=en` on your current installed Whisper model — 0 MB downloaded!",
                _ => "Listening mode: auto (detects Bangla or English only). 0 MB downloaded on your current installed bilingual Whisper model.",
            };
            append_log_now(&st.shared, msg);
            return;
        }
        if low == "/stop" {
            st.shared.agent.stop_current_task();
            return;
        }
        if let Some(sp) = low.strip_prefix("/speed ") {
            if let Ok(p) = sp.trim().parse::<SpeedPreset>() {
                let _ = st.shared.agent.update_config(|c| c.speed = p);
                append_log_now(&st.shared, &format!("Speed set to {}", p.label()));
                update_speed_button(hwnd, st.shared.agent.clone());
            }
            return;
        }

        st.shared.agent.enqueue_text(text);
    }
}

fn update_speed_button(hwnd: HWND, agent: Arc<Agent>) {
    unsafe {
        let label = format!("Speed: {}", agent_config_speed(agent).label());
        let w = wide(&label);
        let b = dlg_item(hwnd, ID_SPEED);
        if !b.0.is_null() {
            let _ = SetWindowTextW(b, PCWSTR(w.as_ptr()));
        }
    }
}

fn agent_config_speed(agent: Arc<Agent>) -> SpeedPreset {
    read(&agent.config).speed
}

#[derive(Clone, Copy)]
enum DownloadChoice {
    /// One-time Bangla + English pack: Qwen 0.5B + Whisper small Q8 (bn/en) + Kokoro (~1.09 GB).
    BilingualPack,
    /// One-time English-only pack: Qwen 0.5B + tiny.en Q8 (~44 MB) + Kokoro (~875 MB).
    EnglishOnlyPack,
    /// Just the 261 MB Whisper small Q8 (Bangla + English) ears pack.
    MultiSpeech,
    /// Optional Moondream vision (~1.52 GB).
    Vision,
}

fn start_model_download(hwnd: HWND, st: &HudRunState, choice: DownloadChoice) {
    if st.shared.downloading.swap(true, Ordering::AcqRel) {
        append_log_now(&st.shared, "A model download is already in progress...");
        return;
    }
    let cfg = read(&st.shared.agent.config).clone();
    let bundles = match choice {
        DownloadChoice::BilingualPack => crate::models::default_setup_bundles(),
        DownloadChoice::EnglishOnlyPack => {
            crate::models::resolve_bundle_selector("english", cfg.brain_preset(), cfg.stt_preset()).unwrap_or_default()
        }
        DownloadChoice::MultiSpeech => vec![stt_bundle(SttPreset::SmallMulti)],
        DownloadChoice::Vision => vec![vision_bundle()],
    };
    let total_bytes: u64 = bundles.iter().map(|b| b.total_bytes()).sum();
    let cancel = CancelToken::new();
    *lock(&st.shared.cancel_dl) = cancel.clone();

    append_log_now(
        &st.shared,
        &format!(
            "Downloading models ({} pack size; already-verified files are skipped automatically — 1-time download) from Hugging Face into {} — SHA-256 verified. Runs 100% offline afterwards. Your mouse/keyboard stays free while this runs.",
            human_bytes(total_bytes),
            st.shared.paths.models_dir.display()
        ),
    );

    let models_root = st.shared.paths.models_dir.clone();
    let events = st.shared.agent.events.clone();
    let shared = st.shared.clone();
    let hwnd_i = hwnd.0 as usize;

    std::thread::Builder::new()
        .name("freedive-model-download".into())
        .spawn(move || {
            let hwnd = HWND(hwnd_i as *mut core::ffi::c_void);
            let r = download_bundles(&bundles, &models_root, &cancel, {
                let ev = events.clone();
                move |p| ev.emit(AgentEvent::Progress(p))
            });
            shared.downloading.store(false, Ordering::Release);
            match r {
                Ok(()) => {
                    match choice {
                        DownloadChoice::BilingualPack => {
                            let _ = shared.agent.update_config(|c| {
                                c.brain = "fast".into();
                                c.speech_model = "multilingual".into();
                                c.stt_language = "auto".into();
                            });
                            append_log_now(&shared, "One-time Bangla + English setup complete! Press Ctrl+Shift+Space and speak in Bangla OR English. Type /bn (Bangla only), /en (English only), or /auto (both) to switch anytime — zero extra download! Example Bangla commands: 'নোটপ্যাড খোলো', 'স্ক্রিনশট নাও', 'ভলিউম বাড়াও'. (Spoken replies use English Kokoro voices.)");
                        }
                        DownloadChoice::EnglishOnlyPack => {
                            let _ = shared.agent.update_config(|c| {
                                c.brain = "fast".into();
                                c.speech_model = "tiny-en".into();
                                c.stt_language = "en".into();
                            });
                            append_log_now(&shared, "English-only pack installed and enabled (tiny English Whisper Q8, 0.5B brain, Kokoro voice)! Want Bangla later? 'More AI packs' -> [No] adds just the ~261 MB Bangla+English ears.");
                        }
                        DownloadChoice::MultiSpeech => {
                            let _ = shared.agent.update_config(|c| {
                                c.speech_model = "multilingual".into();
                                c.stt_language = "auto".into();
                            });
                            append_log_now(&shared, "Bangla + English speech recognition enabled (one Whisper model for both, stt_language auto-detects Bangla/English). Type /bn for Bangla only or /en for English only — 0 MB extra download. (Spoken replies use Kokoro English voices.)");
                        }
                        DownloadChoice::Vision => {
                            let _ = shared.agent.update_config(|c| {
                                c.vision_enabled = true;
                            });
                            append_log_now(&shared, "Moondream local vision is installed and enabled! Ask \"describe screen\" or \"what do you see on my screen\" to get a local AI description.");
                        }
                    }
                    shared.agent.apply_config(&read(&shared.agent.config).clone());
                    events.emit(AgentEvent::ModelsChanged);
                }
                Err(e) => {
                    let msg = format!("Model download stopped: {e}");
                    events.emit(AgentEvent::Status { text: msg.clone() });
                    append_log_now(&shared, &msg);
                    unsafe {
                        let m = wide(&msg);
                        let t = wide("Freedive Models");
                        let _ = MessageBoxW(hwnd, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONINFORMATION);
                    }
                }
            }
        })
        .expect("spawn model downloader");
}

unsafe extern "system" fn hud_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = lparam.0 as *const CREATESTRUCTW;
            if !cs.is_null() {
                let ptr = (*cs).lpCreateParams as isize;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CREATE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HudRunState;
            if !ptr.is_null() {
                // Status static (no ES border look)
                let st_hwnd = make_child(hwnd, "STATIC", "Ready — type a command or press Ctrl+Shift+Space to talk", ID_STATUS, WINDOW_STYLE(0), 14, 12, 600, 34);
                let _ = st_hwnd;

                // Read-only multiline log
                let log_hwnd = make_child(
                    hwnd,
                    "EDIT",
                    "",
                    ID_LOG,
                    WINDOW_STYLE(WS_VSCROLL.0) | WINDOW_STYLE(ES_MULTILINE as u32) | WINDOW_STYLE(ES_READONLY as u32) | WINDOW_STYLE(ES_AUTOVSCROLL as u32),
                    14,
                    52,
                    600,
                    300,
                );

                // Buttons (explicit BM text via label)
                let btn_style = WINDOW_STYLE(BS_PUSHBUTTON as u32);
                make_child(hwnd, "BUTTON", "Mic", ID_VOICE, btn_style, 14, 350, 100, 34);
                make_child(hwnd, "BUTTON", "Stop", ID_STOP, btn_style, 124, 350, 100, 34);
                make_child(hwnd, "BUTTON", "Models", ID_MODELS, btn_style, 234, 350, 100, 34);
                let sp_label = {
                    let st_ref = &(*ptr).shared;
                    format!("Speed: {}", read(&st_ref.agent.config).speed.label())
                };
                make_child(hwnd, "BUTTON", &sp_label, ID_SPEED, btn_style, 344, 350, 110, 34);
                make_child(hwnd, "BUTTON", "More AI packs", ID_DOWNLOAD_VOICE, btn_style, 464, 350, 120, 34);

                // Input edit box (multiline with subclassed Enter key)
                let input_h = make_child(
                    hwnd,
                    "EDIT",
                    "",
                    ID_INPUT,
                    WINDOW_STYLE(WS_VSCROLL.0) | WINDOW_STYLE(ES_MULTILINE as u32) | WINDOW_STYLE(ES_AUTOVSCROLL as u32),
                    14,
                    394,
                    500,
                    50,
                );
                let old_proc = GetWindowLongPtrW(input_h, GWLP_WNDPROC);
                if old_proc != 0 {
                    let old_proc_usize = old_proc as usize;
                    INPUT_OLD_PROC.with(|c| {
                        if c.get().is_none() {
                            c.set(std::mem::transmute::<usize, windows::Win32::UI::WindowsAndMessaging::WNDPROC>(old_proc_usize));
                        }
                    });
                }
                SetWindowLongPtrW(input_h, GWLP_WNDPROC, input_subclass_proc as *const () as usize as isize);

                make_child(hwnd, "BUTTON", "Send", ID_SEND, btn_style, 600, 394, 110, 50);
                let _ = log_hwnd;
            }

            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            layout_children(hwnd, rc);
            LRESULT(0)
        }
        WM_SIZE => {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            layout_children(hwnd, rc);
            LRESULT(0)
        }
        WM_TIMER => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HudRunState;
            if !ptr.is_null() && wparam.0 == 55 {
                poll_events(hwnd, &*ptr);
            }
            LRESULT(0)
        }
        WM_USER_APPEND => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HudRunState;
            if !ptr.is_null() {
                let st = &*ptr;
                let l = lock(&st.shared.log);
                refresh_log_into_box(hwnd, &l);
                let s = lock(&st.shared.status).clone();
                refresh_status_label(hwnd, &s, st.shared.listening.load(Ordering::Acquire));
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HudRunState;
            if !ptr.is_null() {
                let id = (wparam.0 & 0xFFFF) as i32;
                let st = &*ptr;
                match id {
                    ID_SEND => submit_input_text(hwnd, st),
                    ID_VOICE => {
                        if st.shared.listening.load(Ordering::Acquire) {
                            st.shared.agent.stop_current_task();
                            st.shared.listening.store(false, Ordering::Release);
                        } else {
                            st.shared.listening.store(true, Ordering::Release);
                            st.shared.agent.enqueue_voice(None);
                        }
                    }
                    ID_STOP => st.shared.agent.stop_current_task(),
                    ID_SPEED => {
                        let cur = read(&st.shared.agent.config).speed;
                        let next = match cur {
                            SpeedPreset::Balanced => SpeedPreset::Deliberate,
                            SpeedPreset::Deliberate => SpeedPreset::Fast,
                            SpeedPreset::Fast => SpeedPreset::Balanced,
                        };
                        let _ = st.shared.agent.update_config(|c| c.speed = next);
                        update_speed_button(hwnd, st.shared.agent.clone());
                        let msg = format!("Speed preset: {} (pauses before actions: {} ms)", next.label(), next.pre_action_ms());
                        append_log_now(&st.shared, &msg);
                    }
                    ID_MODELS => {
                        // One-time language-focused download: Yes = Bangla + English, No = English-only, Cancel = close.
                        let b_bi = crate::models::default_setup_bundles();
                        let b_en = crate::models::resolve_bundle_selector("english", BrainPreset::Fast, SttPreset::TinyEn).unwrap_or_default();
                        let total_bi: u64 = b_bi.iter().map(|b| b.total_bytes()).sum();
                        let total_en: u64 = b_en.iter().map(|b| b.total_bytes()).sum();
                        let text = format!(
                            "Download local AI models from Hugging Face ONCE, then run 100% offline.\n\
                             Only Bangla and English are enabled (not 99 languages). Already-downloaded files are never re-downloaded.\n\n\
                             [Yes] Bangla + English — ONE-TIME pack (~{})\n\
                                 • Qwen 0.5B fast brain (~498 MB) + ONE Whisper small Q8 model that understands BOTH Bangla and English (~261 MB) + Kokoro voice (~332 MB)\n\
                                 • Switch later between Bangla-only, English-only, and Bangla+English auto for 0 MB extra download (/bn, /en, /auto)\n\n\
                             [No] English ONLY — smallest & fastest pack (~{})\n\
                                 • Qwen 0.5B brain (~498 MB) + tiny English-only Whisper Q8 (only ~44 MB ears!) + Kokoro voice (~332 MB)\n\
                                 • Understands English speech only (no Bangla)\n\n\
                             [Cancel] Close",
                            human_bytes(total_bi),
                            human_bytes(total_en)
                        );
                        let wt = wide(&text);
                        let wtitle = wide("Freedive — One-time AI model download (Bangla & English)");
                        let r = MessageBoxW(hwnd, PCWSTR(wt.as_ptr()), PCWSTR(wtitle.as_ptr()), MB_YESNOCANCEL | MB_ICONQUESTION);
                        if r == IDYES {
                            start_model_download(hwnd, st, DownloadChoice::BilingualPack);
                        } else if r == IDNO {
                            start_model_download(hwnd, st, DownloadChoice::EnglishOnlyPack);
                        }
                    }
                    ID_DOWNLOAD_VOICE => {
                        let cfg = read(&st.shared.agent.config).clone();
                        let brain_ok = bundle_ready(&st.shared.paths.models_dir, &brain_bundle(cfg.brain_preset()));
                        let stt_ok = bundle_ready(&st.shared.paths.models_dir, &stt_bundle(cfg.stt_preset()));
                        let v_ok = bundle_ready(&st.shared.paths.models_dir, &voice_bundle());
                        let vi_ok = crate::vision::vision_ready(&st.shared.paths.models_dir);
                        let vision_size = human_bytes(vision_bundle().total_bytes());
                        let multi_size = human_bytes(stt_bundle(SttPreset::SmallMulti).total_bytes());
                        let info = format!(
                            "Local models status (language scope: Bangla & English):\n- Brain (Qwen2.5): {}\n- Ears (Whisper STT): {}\n- Voice (Kokoro TTS): {}\n- Vision (Moondream, optional): {}\n\nOptional extras (NOT needed for normal Bangla+English use — pick these only if you want them):\n\n[Yes] Optional Moondream vision (~{}) — describe what is on screen in plain words (\"describe screen\")\n\n[No] Bangla + English ears only (~{}) — ONE Whisper small Q8 model for Bangla AND English (replaces tiny English-only ears without re-downloading brain or voice; enables auto bn/en)\n\n[Cancel] Close (models folder: {})",
                            if brain_ok { "installed" } else { "not downloaded yet" },
                            if stt_ok { "installed" } else { "not downloaded yet" },
                            if v_ok { "installed" } else { "not downloaded yet" },
                            if vi_ok { "installed" } else { "not downloaded yet" },
                            vision_size,
                            multi_size,
                            st.shared.paths.models_dir.display(),
                        );
                        let wi = wide(&info);
                        let wt = wide("Freedive - More AI packs (local models)");
                        let r = MessageBoxW(hwnd, PCWSTR(wi.as_ptr()), PCWSTR(wt.as_ptr()), MB_YESNOCANCEL | MB_ICONQUESTION);
                        if r == IDYES {
                            start_model_download(hwnd, st, DownloadChoice::Vision);
                        } else if r == IDNO {
                            start_model_download(hwnd, st, DownloadChoice::MultiSpeech);
                        }
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // Stop active tasks and exit HUD cleanly (user's opened apps are left alone!).
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HudRunState;
            if !ptr.is_null() {
                (&*ptr).shared.agent.stop_current_task();
            }
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, 55);
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HudRunState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
