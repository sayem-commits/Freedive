use crate::cancel::CancelToken;
use crate::paths::truncate_utf8;
use crate::perception::frame::Frame;
use crate::perception::geometry::{Rect, VirtualScreen};
use crate::perception::{clean_label, OcrLine, OcrWord, UiElement, WindowInfo};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::{lock, Config};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

impl Default for MouseButton {
    fn default() -> Self {
        Self::Left
    }
}

impl std::str::FromStr for MouseButton {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "left" | "l" => Ok(Self::Left),
            "right" | "r" => Ok(Self::Right),
            "middle" | "mid" | "m" => Ok(Self::Middle),
            other => Err(format!("Unknown mouse button '{other}' (left, right, middle)")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

impl std::str::FromStr for ScrollDirection {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "up" | "u" => Ok(Self::Up),
            "down" | "d" => Ok(Self::Down),
            "left" | "l" => Ok(Self::Left),
            "right" | "r" => Ok(Self::Right),
            other => Err(format!("Unknown scroll direction '{other}' (up, down, left, right)")),
        }
    }
}

/// Timing parameters for an action sequence (from SpeedPreset and mouse speed config).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pacing {
    pub pre_ms: u64,
    pub settle_ms: u64,
    pub move_ms: u64,
}

impl Pacing {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            pre_ms: cfg.speed.pre_action_ms(),
            settle_ms: cfg.speed.settle_ms(),
            move_ms: cfg.mouse_move_duration_ms(),
        }
    }

    /// Fast pacing for direct terminal CLI commands (`freedive click ...`).
    pub fn cli() -> Self {
        Self {
            pre_ms: 25,
            settle_ms: 180,
            move_ms: 110,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyCombo {
    pub modifiers: Vec<String>,
    pub key: String,
}

/// Parse key combinations like `ctrl+s`, `Ctrl + Shift + S`, `win+r`, `alt+f4`, `enter`.
pub fn parse_key_combo(combo: &str) -> Result<KeyCombo> {
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        bail!("Key combination cannot be empty");
    }
    let raw_parts: Vec<&str> = trimmed.split('+').collect();
    let mut modifiers = Vec::new();
    for part in &raw_parts[..raw_parts.len() - 1] {
        let m = canonical_modifier(part).with_context(|| {
            format!("Unknown modifier '{part}' in '{combo}'. Use ctrl, alt, shift or win")
        })?;
        if !modifiers.contains(&m) {
            modifiers.push(m);
        }
    }
    let main = canonical_main_key(raw_parts[raw_parts.len() - 1])
        .map_err(|e| anyhow::anyhow!("{e} in '{combo}'"))?;
    Ok(KeyCombo {
        modifiers,
        key: main,
    })
}

fn canonical_modifier(s: &str) -> Result<String> {
    match s.trim().to_ascii_lowercase().replace(' ', "").as_str() {
        "ctrl" | "control" => Ok("ctrl".into()),
        "alt" | "option" => Ok("alt".into()),
        "shift" => Ok("shift".into()),
        "win" | "windows" | "winkey" | "meta" | "super" | "cmd" | "command" => Ok("win".into()),
        other => bail!("Unknown modifier '{other}'"),
    }
}

fn canonical_main_key(s: &str) -> Result<String> {
    let compact: String = s
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| *c != '_' && *c != '-' && *c != ' ')
        .collect();
    let named = match compact.as_str() {
        "enter" | "return" => "enter",
        "esc" | "escape" => "esc",
        "tab" => "tab",
        "space" | "spacebar" => "space",
        "backspace" | "back" => "backspace",
        "delete" | "del" => "delete",
        "insert" | "ins" => "insert",
        "home" => "home",
        "end" => "end",
        "pageup" | "pgup" => "pageup",
        "pagedown" | "pgdn" => "pagedown",
        "up" | "arrowup" => "up",
        "down" | "arrowdown" => "down",
        "left" | "arrowleft" => "left",
        "right" | "arrowright" => "right",
        "win" | "windows" => "win",
        "capslock" => "capslock",
        "numlock" => "numlock",
        "scrolllock" => "scrolllock",
        "printscreen" | "prtsc" => "printscreen",
        "pause" | "break" => "pause",
        "apps" | "menu" | "contextmenu" => "apps",
        "volumeup" | "volup" => "volumeup",
        "volumedown" | "voldown" => "volumedown",
        "volumemute" | "mute" => "volumemute",
        "playpause" | "mediaplaypause" => "mediaplaypause",
        "medianext" | "nexttrack" => "medianext",
        "mediaprev" | "prevtrack" => "mediaprev",
        _ => "",
    };
    if !named.is_empty() {
        return Ok(named.to_string());
    }
    if compact.len() >= 2 && compact.starts_with('f') {
        if let Ok(n) = compact[1..].parse::<u32>() {
            if (1..=24).contains(&n) {
                return Ok(format!("f{n}"));
            }
        }
    }
    // Punctuation keys that had their separators stripped above.
    match s.trim().to_ascii_lowercase().as_str() {
        "-" | "minus" => return Ok("-".into()),
        "=" | "+" => return Ok("=".into()),
        "[" => return Ok("[".into()),
        "]" => return Ok("]".into()),
        "\\" => return Ok("\\".into()),
        ";" => return Ok(";".into()),
        "'" => return Ok("'".into()),
        "," => return Ok(",".into()),
        "." => return Ok(".".into()),
        "/" => return Ok("/".into()),
        "`" => return Ok("`".into()),
        _ => {}
    }
    let raw = s.trim();
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() == 1 && chars[0].is_ascii_alphanumeric() {
        return Ok(chars[0].to_ascii_lowercase().to_string());
    }
    bail!(
        "'{}' is not a single key name. Use key names like enter, tab, esc, f5, a-z, 0-9, or pass text with `type`",
        truncate_utf8(raw, 40)
    )
}

#[derive(Clone, Debug, PartialEq)]
pub enum OpenTarget {
    App(String),
    Uri(String),
    Path(std::path::PathBuf),
}

/// Resolve what the user wants to open: an app name, a website/URI, a file path, or Google search.
pub fn resolve_open_target(raw: &str) -> OpenTarget {
    let cleaned = raw.trim().trim_matches(|c: char| c == '"' || c == '\'').trim();
    let body = cleaned.get(..5).filter(|p| p.eq_ignore_ascii_case("open ")).map(|_| cleaned[5..].trim()).unwrap_or(cleaned);
    let t = body.trim_matches('"').trim_matches('\'').trim();
    let lower = t.to_ascii_lowercase();

    if let Some(idx) = lower.strip_prefix("search ").and_then(|r| r.rfind(" on google")).map(|i| 7 + i) {
        let rest = &t[7..idx];
        return OpenTarget::Uri(format!(
            "https://www.google.com/search?q={}",
            url_encode_component(rest)
        ));
    }
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:") || lower.starts_with("ms-settings:") {
        return OpenTarget::Uri(t.to_string());
    }
    if lower.starts_with("www.") || looks_like_domain(&lower) {
        return OpenTarget::Uri(format!("https://{t}"));
    }

    // Path checks (existing file/folder, or explicit drive/UNC path).
    let p = std::path::Path::new(t);
    if t.starts_with("\\\\") || (t.len() >= 3 && t.as_bytes().get(1) == Some(&b':') && (p.exists() || lower.ends_with(".txt") || lower.ends_with(".pdf") || lower.ends_with(".docx") || lower.ends_with(".png"))) {
        return OpenTarget::Path(p.to_path_buf());
    }
    if p.exists() {
        return OpenTarget::Path(p.to_path_buf());
    }

    let norm = normalize_app_name(t);
    match norm.as_str() {
        "settings" => return OpenTarget::Uri("ms-settings:".into()),
        "wifi settings" | "wi-fi" => return OpenTarget::Uri("ms-settings:network-wifi".into()),
        "bluetooth" | "bluetooth settings" => return OpenTarget::Uri("ms-settings:bluetooth".into()),
        "display settings" => return OpenTarget::Uri("ms-settings:display".into()),
        "sound settings" => return OpenTarget::Uri("ms-settings:sound".into()),
        _ => {}
    }
    if let Some(site) = known_website_url(&lower) {
        return OpenTarget::Uri(site.to_string());
    }
    OpenTarget::App(canonical_app_key(t))
}

fn looks_like_domain(s: &str) -> bool {
    if s.contains(' ') || s.contains('/') {
        return false;
    }
    let tlds = [".com", ".org", ".net", ".io", ".dev", ".bd", ".edu", ".gov", ".ai", ".co", ".me", ".app", ".info", ".xyz"];
    s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
        && tlds.iter().any(|tld| s.ends_with(tld))
        && s.len() > 4
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn known_website_url(lower: &str) -> Option<&'static str> {
    match lower.trim() {
        "youtube" => Some("https://www.youtube.com"),
        "google" => Some("https://www.google.com"),
        "gmail" => Some("https://mail.google.com"),
        "github" => Some("https://github.com"),
        "facebook" => Some("https://www.facebook.com"),
        "wikipedia" => Some("https://www.wikipedia.org"),
        "reddit" => Some("https://www.reddit.com"),
        "maps" | "google maps" => Some("https://maps.google.com"),
        "translate" | "google translate" => Some("https://translate.google.com"),
        _ => None,
    }
}

/// Friendly aliases (English and common Bangla terms) -> canonical app id or executable hint.
pub fn normalize_app_name(name: &str) -> String {
    let raw = name.trim().to_ascii_lowercase();
    let btrim = name.trim();
    match btrim {
        "নোটপ্যাড" => return "notepad".into(),
        "ক্যালকুলেটর" | "ক্যালকুলেটার" => return "calculator".into(),
        "ক্রোম" | "গুগল ক্রোম" => return "chrome".into(),
        "ব্রাউজার" => return "browser".into(),
        "সেটিংস" | "সেটিং" => return "settings".into(),
        "ফাইল এক্সপ্লোরার" => return "explorer".into(),
        _ => {}
    }
    match raw.as_str() {
        "google chrome" | "chrome browser" => "chrome".into(),
        "microsoft edge" | "edge" => "edge".into(),
        "calc" | "calculator app" => "calculator".into(),
        "notepad app" | "text editor" => "notepad".into(),
        "file explorer" | "windows explorer" | "explorer.exe" | "explorer" => "explorer".into(),
        "task manager" | "taskmanager" | "taskmgr" => "taskmgr".into(),
        "vs code" | "vscode" | "visual studio code" => "code".into(),
        "ms paint" => "mspaint".into(),
        "command prompt" | "cmd" | "cmd.exe" => "cmd".into(),
        "powershell" | "pwsh" => "powershell".into(),
        "terminal" | "windows terminal" | "wt" => "wt".into(),
        other => other.to_string(),
    }
}

pub fn canonical_app_key(raw: &str) -> String {
    let norm = normalize_app_name(raw);
    match norm.as_str() {
        "chrome" => "chrome".into(),
        "edge" => "msedge".into(),
        "calculator" => "calc".into(),
        "mspaint" => "mspaint".into(),
        other => other.to_string(),
    }
}

/// Shared abstraction over Windows 10 native control (`WinDesktop`) and Freedive's deterministic
/// in-process simulator used for cross-platform unit tests and `--simulate` demos on Linux.
pub trait DesktopBackend: Send + Sync {
    fn platform_name(&self) -> &'static str;
    fn virtual_screen(&self) -> VirtualScreen;
    fn list_windows(&self) -> Result<Vec<WindowInfo>>;
    fn foreground_window(&self) -> Option<WindowInfo>;
    fn open_app(&self, name: &str) -> Result<String>;
    fn focus_window(&self, query: &str) -> Result<String>;
    fn close_window(&self, query: Option<&str>) -> Result<String>;
    fn mouse_position(&self) -> (i32, i32);
    fn move_mouse(&self, x: i32, y: i32, duration_ms: u64, cancel: &CancelToken) -> Result<()>;
    fn click(&self, x: Option<i32>, y: Option<i32>, button: MouseButton, count: u32) -> Result<()>;
    fn drag(&self, from: (i32, i32), to: (i32, i32), duration_ms: u64, cancel: &CancelToken) -> Result<()>;
    fn scroll(&self, direction: ScrollDirection, amount: i32, at: Option<(i32, i32)>) -> Result<()>;
    fn type_text(&self, text: &str) -> Result<()>;
    fn key(&self, combo: &str) -> Result<()>;
    fn capture_screen(&self) -> Result<Arc<Frame>>;
    fn uia_elements(&self) -> Result<Vec<UiElement>>;
    fn invoke_element(&self, id: u32) -> Result<bool>;
    fn set_element_value(&self, id: u32, text: &str) -> Result<bool>;
    fn ocr(&self, frame: &Frame) -> Result<Vec<OcrLine>>;

    fn show_desktop(&self) -> Result<()> {
        self.key("win+d")
    }
}

/// Deterministic simulated desktop (for cross-platform tests on Linux and `--simulate` mode).
/// Never used by default on Windows 10; on Windows all real actions go through `WinDesktop`.
pub struct SimulatedDesktop {
    state: Mutex<SimState>,
}

struct SimState {
    next_hwnd: u64,
    windows: Vec<WindowInfo>,
    active_hwnd: u64,
    elements: Vec<UiElement>,
    cursor: (i32, i32),
    pub typed_history: Vec<String>,
    pub typed_text: HashMap<u64, String>,
    pub keys: Vec<String>,
    pub clicks: Vec<(i32, i32, MouseButton, u32)>,
    pub scrolls: Vec<(ScrollDirection, i32)>,
    pub opened: Vec<String>,
    pub invoked_ids: Vec<u32>,
}

impl Default for SimulatedDesktop {
    fn default() -> Self {
        Self::new()
    }
}

impl SimulatedDesktop {
    pub fn new() -> Self {
        let sim = Self {
            state: Mutex::new(SimState {
                next_hwnd: 100,
                windows: Vec::new(),
                active_hwnd: 2,
                elements: Vec::new(),
                cursor: (400, 300),
                typed_history: Vec::new(),
                typed_text: HashMap::new(),
                keys: Vec::new(),
                clicks: Vec::new(),
                scrolls: Vec::new(),
                opened: Vec::new(),
                invoked_ids: Vec::new(),
            }),
        };
        {
            let mut s = lock(&sim.state);
            s.windows.push(WindowInfo {
                hwnd: 2,
                title: "File Explorer".into(),
                process_name: "explorer.exe".into(),
                pid: 2002,
                rect: Rect::new(80, 60, 900, 600),
                minimized: false,
            });
            rebuild_sim_elements(&mut s);
        }
        sim
    }

    /// Inspect typed text (e.g., assert that a command typed into Notepad).
    pub fn typed_log(&self) -> Vec<String> {
        lock(&self.state).typed_history.clone()
    }

    pub fn typed_text_in(&self, title_part: &str) -> String {
        let s = lock(&self.state);
        let hwnd = s
            .windows
            .iter()
            .find(|w| w.title.to_ascii_lowercase().contains(&title_part.to_ascii_lowercase()))
            .map(|w| w.hwnd);
        hwnd
            .and_then(|h| s.typed_text.get(&h))
            .cloned()
            .unwrap_or_default()
    }

    pub fn key_log(&self) -> Vec<String> {
        lock(&self.state).keys.clone()
    }

    pub fn click_log(&self) -> Vec<(i32, i32, MouseButton, u32)> {
        lock(&self.state).clicks.clone()
    }

    pub fn opened_apps(&self) -> Vec<String> {
        lock(&self.state).opened.clone()
    }

    pub fn window_exists(&self, title_substring: &str) -> bool {
        lock(&self.state)
            .windows
            .iter()
            .any(|w| w.title.to_ascii_lowercase().contains(&title_substring.to_ascii_lowercase()))
    }
}

fn rebuild_sim_elements(s: &mut SimState) {
    let mut els = Vec::new();
    let mut id = 1u32;
    for w in &s.windows {
        if w.minimized {
            continue;
        }
        let is_fg = w.hwnd == s.active_hwnd;
        els.push(UiElement {
            id: id,
            name: format!("{} close button", w.title),
            automation_id: format!("Close{}", w.hwnd),
            role: "button".into(),
            rect: Rect::new(w.rect.right() - 40, w.rect.y + 4, 32, 24),
            enabled: true,
            focused: false,
            patterns: vec!["Invoke".into()],
        });
        id += 1;

        if w.title.contains("Notepad") {
            els.push(UiElement {
                id,
                name: "Text editor".into(),
                automation_id: "15".into(),
                role: "edit".into(),
                rect: Rect::new(w.rect.x + 16, w.rect.y + 48, w.rect.w - 32, w.rect.h - 80),
                enabled: true,
                focused: is_fg,
                patterns: vec!["Value".into()],
            });
            id += 1;
            for (idx, label) in ["File", "Edit", "Format", "View"].iter().enumerate() {
                els.push(UiElement {
                    id,
                    name: label.to_string(),
                    automation_id: format!("Menu{label}"),
                    role: "menu_item".into(),
                    rect: Rect::new(w.rect.x + 16 + (idx as i32) * 60, w.rect.y + 28, 52, 22),
                    enabled: true,
                    focused: false,
                    patterns: vec![],
                });
                id += 1;
            }
        }
        if w.title.contains("Chrome") || w.title.contains("Edge") {
            els.push(UiElement {
                id,
                name: "Address and search bar".into(),
                automation_id: "addressBar".into(),
                role: "edit".into(),
                rect: Rect::new(w.rect.x + 120, w.rect.y + 40, w.rect.w - 260, 30),
                enabled: true,
                focused: is_fg,
                patterns: vec!["Value".into()],
            });
            id += 1;
        }
    }
    s.elements = els;
}

fn friendly_window_title(app: &str) -> (String, String) {
    match app.trim().to_ascii_lowercase().as_str() {
        "notepad" | "notepad.exe" => ("Untitled - Notepad".into(), "notepad.exe".into()),
        "chrome" | "chrome.exe" | "google chrome" => ("New Tab - Google Chrome".into(), "chrome.exe".into()),
        "calc" | "calculator" | "calc.exe" => ("Calculator".into(), "ApplicationFrameHost.exe".into()),
        "mspaint" | "paint" => ("Untitled - Paint".into(), "mspaint.exe".into()),
        "explorer" | "file explorer" => ("Documents - File Explorer".into(), "explorer.exe".into()),
        "msedge" | "edge" | "microsoft edge" => ("New tab - Microsoft Edge".into(), "msedge.exe".into()),
        "code" | "vscode" | "vs code" => ("Welcome - Visual Studio Code".into(), "Code.exe".into()),
        "taskmgr" | "task manager" => ("Task Manager".into(), "Taskmgr.exe".into()),
        "settings" => ("Settings".into(), "SystemSettings.exe".into()),
        "cmd" | "powershell" | "wt" | "terminal" => ("Windows Terminal".into(), "WindowsTerminal.exe".into()),
        other => {
            let clean = clean_label(other, 60);
            (format!("{clean} - App"), format!("{clean}.exe"))
        }
    }
}

impl DesktopBackend for SimulatedDesktop {
    fn platform_name(&self) -> &'static str {
        "simulated"
    }

    fn virtual_screen(&self) -> VirtualScreen {
        VirtualScreen::new(0, 0, 1280, 720)
    }

    fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(lock(&self.state).windows.clone())
    }

    fn foreground_window(&self) -> Option<WindowInfo> {
        let s = lock(&self.state);
        s.windows.iter().find(|w| w.hwnd == s.active_hwnd).cloned()
    }

    fn open_app(&self, name: &str) -> Result<String> {
        let key = canonical_app_key(name);
        let (title, proc) = friendly_window_title(&key);
        let mut s = lock(&self.state);
        s.opened.push(name.to_string());
        if let Some(existing) = s.windows.iter().find(|w| w.process_name.eq_ignore_ascii_case(&proc)) {
            let hwnd = existing.hwnd;
            s.active_hwnd = hwnd;
        } else {
            let hwnd = s.next_hwnd;
            s.next_hwnd += 1;
            s.windows.push(WindowInfo {
                hwnd,
                title: title.clone(),
                process_name: proc,
                pid: hwnd as u32,
                rect: Rect::new(120, 90, 960, 640),
                minimized: false,
            });
            s.active_hwnd = hwnd;
        }
        rebuild_sim_elements(&mut s);
        Ok(format!("Opened {name}"))
    }

    fn focus_window(&self, query: &str) -> Result<String> {
        let q = query.to_ascii_lowercase();
        let mut s = lock(&self.state);
        let found = s
            .windows
            .iter()
            .find(|w| w.title.to_ascii_lowercase().contains(&q) || w.process_name.to_ascii_lowercase().contains(&q))
            .map(|w| (w.hwnd, w.title.clone()));
        match found {
            Some((hwnd, title)) => {
                s.active_hwnd = hwnd;
                if let Some(w) = s.windows.iter_mut().find(|w| w.hwnd == hwnd) {
                    w.minimized = false;
                }
                rebuild_sim_elements(&mut s);
                Ok(format!("Focused '{title}'"))
            }
            None => bail!("No open window matches '{query}'"),
        }
    }

    fn close_window(&self, query: Option<&str>) -> Result<String> {
        let mut s = lock(&self.state);
        let target_hwnd = match query {
            Some(q) if !q.trim().is_empty() => {
                let ql = q.to_ascii_lowercase();
                s.windows
                    .iter()
                    .find(|w| w.title.to_ascii_lowercase().contains(&ql))
                    .map(|w| w.hwnd)
            }
            _ => Some(s.active_hwnd),
        };
        let hwnd = target_hwnd.context("No matching window to close")?;
        s.windows.retain(|w| w.hwnd != hwnd);
        if s.active_hwnd == hwnd {
            s.active_hwnd = s.windows.last().map(|w| w.hwnd).unwrap_or(0);
        }
        rebuild_sim_elements(&mut s);
        Ok("Window closed".into())
    }

    fn mouse_position(&self) -> (i32, i32) {
        lock(&self.state).cursor
    }

    fn move_mouse(&self, x: i32, y: i32, duration_ms: u64, cancel: &CancelToken) -> Result<()> {
        if !cancel.sleep(std::time::Duration::from_millis(duration_ms.min(120))) {
            return Ok(());
        }
        lock(&self.state).cursor = (x, y);
        Ok(())
    }

    fn click(&self, x: Option<i32>, y: Option<i32>, button: MouseButton, count: u32) -> Result<()> {
        let mut s = lock(&self.state);
        if let (Some(x), Some(y)) = (x, y) {
            s.cursor = (x, y);
        }
        let (cx, cy) = s.cursor;
        s.clicks.push((cx, cy, button, count.max(1)));
        Ok(())
    }

    fn drag(&self, from: (i32, i32), to: (i32, i32), _duration_ms: u64, cancel: &CancelToken) -> Result<()> {
        let mut s = lock(&self.state);
        if cancel.is_cancelled() {
            return Ok(());
        }
        s.cursor = from;
        s.cursor = to;
        s.clicks.push((to.0, to.1, MouseButton::Left, 1));
        Ok(())
    }

    fn scroll(&self, direction: ScrollDirection, amount: i32, at: Option<(i32, i32)>) -> Result<()> {
        let mut s = lock(&self.state);
        if let Some(pt) = at {
            s.cursor = pt;
        }
        s.scrolls.push((direction, amount));
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<()> {
        let mut s = lock(&self.state);
        let active = s.active_hwnd;
        s.typed_history.push(text.to_string());
        s.typed_text.entry(active).or_default().push_str(text);
        Ok(())
    }

    fn key(&self, combo: &str) -> Result<()> {
        let parsed = parse_key_combo(combo)?;
        let norm = {
            let mut m = parsed.modifiers.clone();
            m.push(parsed.key.clone());
            m.join("+")
        };
        let mut s = lock(&self.state);
        s.keys.push(norm.clone());
        if norm == "alt+f4" {
            let hwnd = s.active_hwnd;
            s.windows.retain(|w| w.hwnd != hwnd);
            rebuild_sim_elements(&mut s);
        } else if norm == "win+d" {
            for w in s.windows.iter_mut() {
                w.minimized = true;
            }
            rebuild_sim_elements(&mut s);
        }
        Ok(())
    }

    fn capture_screen(&self) -> Result<Arc<Frame>> {
        let s = lock(&self.state);
        let mut frame = Frame::filled(1280, 720, [28, 24, 20, 255]);
        for w in &s.windows {
            if w.minimized {
                continue;
            }
            let fg = w.hwnd == s.active_hwnd;
            let r = w.rect;
            for y in r.y.max(0) as u32..r.bottom().min(720).max(0) as u32 {
                for x in r.x.max(0) as u32..r.right().min(1280).max(0) as u32 {
                    let px = if y < (r.y + 30).max(0) as u32 {
                        if fg { [95, 130, 45, 255] } else { [70, 70, 70, 255] }
                    } else if fg {
                        [244, 244, 244, 255]
                    } else {
                        [210, 210, 210, 255]
                    };
                    frame.set_pixel_bgra(x, y, px);
                }
            }
        }
        Ok(Arc::new(frame))
    }

    fn uia_elements(&self) -> Result<Vec<UiElement>> {
        Ok(lock(&self.state).elements.clone())
    }

    fn invoke_element(&self, id: u32) -> Result<bool> {
        let mut s = lock(&self.state);
        s.invoked_ids.push(id);
        Ok(true)
    }

    fn set_element_value(&self, id: u32, text: &str) -> Result<bool> {
        let mut s = lock(&self.state);
        if s.elements.iter().any(|e| e.id == id && e.role == "edit") {
            let active = s.active_hwnd;
            s.typed_history.push(text.to_string());
            s.typed_text.insert(active, text.to_string());
            return Ok(true);
        }
        Ok(false)
    }

    fn ocr(&self, _frame: &Frame) -> Result<Vec<OcrLine>> {
        let s = lock(&self.state);
        Ok(s
            .elements
            .iter()
            .filter(|e| !e.name.is_empty())
            .map(|e| OcrLine {
                text: e.name.clone(),
                rect: e.rect,
                words: vec![OcrWord {
                    text: e.name.clone(),
                    rect: e.rect,
                }],
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_combos_parse_modifiers_and_keys() {
        let c = parse_key_combo("Ctrl + Shift + S").unwrap();
        assert_eq!(c.modifiers, vec!["ctrl", "shift"]);
        assert_eq!(c.key, "s");
        let c2 = parse_key_combo("alt+f4").unwrap();
        assert_eq!(c2.modifiers, vec!["alt"]);
        assert_eq!(c2.key, "f4");
        assert!(parse_key_combo("ctrl+hello world").is_err());
        assert!(parse_key_combo("").is_err());
    }

    #[test]
    fn open_targets_distinguish_apps_websites_uris_and_search() {
        assert_eq!(resolve_open_target("open https://example.com"), OpenTarget::Uri("https://example.com".into()));
        assert!(matches!(resolve_open_target("youtube.com"), OpenTarget::Uri(_)));
        assert_eq!(resolve_open_target("notepad"), OpenTarget::App("notepad".into()));
        assert_eq!(resolve_open_target("Calc"), OpenTarget::App("calc".into()));
        assert_eq!(resolve_open_target("নোটপ্যাড"), OpenTarget::App("notepad".into()));
        assert_eq!(
            resolve_open_target("search rain poems on google"),
            OpenTarget::Uri("https://www.google.com/search?q=rain%20poems".into())
        );
        assert_eq!(
            resolve_open_target("Settings"),
            OpenTarget::Uri("ms-settings:".into())
        );
    }

    #[test]
    fn simulator_tracks_windows_typing_and_focus() {
        let sim = SimulatedDesktop::new();
        sim.open_app("notepad").unwrap();
        assert!(sim.window_exists("Notepad"));
        sim.type_text("hello world").unwrap();
        assert_eq!(sim.typed_text_in("Notepad"), "hello world");
        assert!(!sim.typed_text_in("File Explorer").contains("hello"));
        sim.focus_window("File Explorer").unwrap();
        sim.type_text(" in explorer").unwrap();
        assert_eq!(sim.typed_text_in("Notepad"), "hello world");
    }
}
