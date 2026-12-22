use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use crate::cancel::CancelToken;
use crate::desktop::{DesktopBackend, MouseButton, Pacing};
#[cfg(test)]
use crate::desktop::ScrollDirection;
use crate::event::now_unix_ms;
use crate::overlay::{Color, OverlayShape, OverlaySink};
use crate::perception::geometry::Rect;
#[cfg(test)]
use crate::perception::geometry::VirtualScreen;
use crate::perception::{clean_label, OcrLine, UiElement};
use crate::safety::{SafetyPolicy, PolicyDecision};
use crate::speech::SpeechBridge;
use crate::lock;

use super::matcher::{find_element, find_ocr};
use super::Action;

/// Read-only hook reporting physical user mouse/keyboard activity (injected SendInput excluded).
pub trait UserActivity: Send + Sync {
    fn millis_since_last_physical_input(&self) -> u64;
}

pub struct NoUserActivity;

impl UserActivity for NoUserActivity {
    fn millis_since_last_physical_input(&self) -> u64 {
        u64::MAX
    }
}

/// Optional vision-language model used only when explicitly asked for visual descriptions.
pub trait VisionDescriber: Send + Sync {
    fn describe(&self, frame: &crate::perception::frame::Frame, question: &str, cancel: &CancelToken) -> Result<String>;
}

#[derive(Clone, Debug)]
pub struct StepOutcome {
    pub action_label: String,
    pub summary: String,
    pub target_rect: Option<Rect>,
}

/// Executes validated Action values on a DesktopBackend (native Windows 10 or simulator).
pub struct ActionExecutor {
    pub desktop: Arc<dyn DesktopBackend>,
    pub overlay: Arc<dyn OverlaySink>,
    pub speech: Arc<dyn SpeechBridge>,
    pub vision: Mutex<Option<Arc<dyn VisionDescriber>>>,
    pub screenshots_dir: PathBuf,
    confirm_cb: Mutex<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
    require_confirmation: AtomicBool,
    overlay_enabled: AtomicBool,
    overlay_duration_ms: AtomicU64,
    accent: Mutex<Color>,
    user_activity: Mutex<Arc<dyn UserActivity>>,
    user_priority_ms: AtomicU64,
}

impl ActionExecutor {
    pub fn new(
        desktop: Arc<dyn DesktopBackend>,
        overlay: Arc<dyn OverlaySink>,
        speech: Arc<dyn SpeechBridge>,
        screenshots_dir: PathBuf,
        confirm_cb: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    ) -> Self {
        Self {
            desktop,
            overlay,
            speech,
            vision: Mutex::new(None),
            screenshots_dir,
            confirm_cb: Mutex::new(confirm_cb),
            require_confirmation: AtomicBool::new(true),
            overlay_enabled: AtomicBool::new(true),
            overlay_duration_ms: AtomicU64::new(2500),
            accent: Mutex::new(Color::TEAL),
            user_activity: Mutex::new(Arc::new(NoUserActivity)),
            user_priority_ms: AtomicU64::new(2500),
        }
    }

    pub fn configure(
        &self,
        require_confirmation: bool,
        overlay_enabled: bool,
        overlay_duration_ms: u64,
        accent_hex: &str,
        user_priority_ms: u64,
    ) {
        self.require_confirmation.store(require_confirmation, Ordering::Release);
        self.overlay_enabled.store(overlay_enabled, Ordering::Release);
        self.overlay_duration_ms.store(overlay_duration_ms.clamp(500, 30_000), Ordering::Release);
        if let Ok(c) = Color::from_hex(accent_hex) {
            *lock(&self.accent) = c;
        }
        self.user_priority_ms.store(user_priority_ms, Ordering::Release);
    }

    pub fn set_confirm_handler(&self, cb: Arc<dyn Fn(&str) -> bool + Send + Sync>) {
        *lock(&self.confirm_cb) = cb;
    }

    pub fn set_user_activity(&self, source: Arc<dyn UserActivity>) {
        *lock(&self.user_activity) = source;
    }

    pub fn set_vision(&self, v: Arc<dyn VisionDescriber>) {
        *lock(&self.vision) = Some(v);
    }

    /// Pause action injection while the physical user is actively using the keyboard/mouse.
    pub fn wait_for_user_idle(&self, cancel: &CancelToken) -> bool {
        let window_ms = self.user_priority_ms.load(Ordering::Acquire);
        let source = lock(&self.user_activity).clone();
        if source.millis_since_last_physical_input() >= window_ms {
            return true;
        }
        self.overlay.banner("Paused — you're in control. I'll continue when you stop.", Color::AMBER);
        let start = Instant::now();
        while !cancel.is_cancelled() && start.elapsed() < Duration::from_secs(120) {
            if source.millis_since_last_physical_input() >= window_ms {
                self.overlay.clear();
                return true;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        cancel.is_cancelled()
    }

    /// Execute one action with safety policy and overlay annotations. Cancel short-circuits cleanly.
    pub fn execute(&self, action: &Action, pacing: Pacing, cancel: &CancelToken, auto_confirm: bool) -> Result<StepOutcome> {
        if cancel.is_cancelled() {
            bail!("Stopped by user.");
        }
        if !auto_confirm {
            let policy = SafetyPolicy::new(self.require_confirmation.load(Ordering::Acquire));
            match policy.check(action) {
                PolicyDecision::Allow => {}
                PolicyDecision::RequireConfirmation { reason } => {
                    if cancel.is_cancelled() {
                        bail!("Stopped before confirmation.");
                    }
                    self.overlay.banner(&format!("Approval needed: {reason}"), Color::AMBER);
                    let approved = (lock(&self.confirm_cb).clone())(&reason);
                    if !approved || cancel.is_cancelled() {
                        bail!("Action declined by user (confirmation required: {reason}).");
                    }
                }
                PolicyDecision::Deny { reason } => bail!("{reason}"),
            }
        }

        let label = action.short_label();
        match action {
            Action::Open { target } => {
                self.pause(pacing.pre_ms, cancel);
                let msg = self.desktop.open_app(target)?;
                self.finish_sleep(pacing.settle_ms.max(600), cancel);
                Ok(ok(label, msg))
            }
            Action::Focus { window } => {
                self.pause(pacing.pre_ms.min(300), cancel);
                let msg = self.desktop.focus_window(window)?;
                self.finish_sleep(pacing.settle_ms.min(600), cancel);
                Ok(ok(label, msg))
            }
            Action::Close { window } => {
                if window.is_none() {
                    // Soft close via Alt+F4 so unsaved-work dialogs appear naturally.
                    self.pause(pacing.pre_ms.min(400), cancel);
                    self.desktop.key("alt+f4")?;
                    self.finish_sleep(pacing.settle_ms, cancel);
                    Ok(ok(label, "Closed the active window (Alt+F4)".into()))
                } else {
                    self.pause(pacing.pre_ms.min(400), cancel);
                    let msg = self.desktop.close_window(window.as_deref())?;
                    self.finish_sleep(pacing.settle_ms.min(800), cancel);
                    Ok(ok(label, msg))
                }
            }
            Action::Click { x, y, target, element_id, button, count } => {
                let vs = self.desktop.virtual_screen();
                let resolved: Option<(Rect, String, Option<u32>)> = if let Some(id) = element_id {
                    self.elements_now()?
                        .into_iter()
                        .find(|e| e.id == *id)
                        .map(|e| (e.rect, format!("element #{}", id), Some(*id)))
                } else if let Some(t) = target {
                    self.find_target_rect(t, 1)?.map(|r| (r, t.clone(), None))
                } else {
                    None
                };

                let (px, py, matched_rect) = match (x, y, &resolved) {
                    (_, _, Some((r, _, _))) => {
                        let c = r.center();
                        (c.0, c.1, Some(*r))
                    }
                    (Some(px), Some(py), _) => (*px, *py, Some(Rect::new(*px - 16, *py - 16, 32, 32))),
                    _ => {
                        let cur = self.desktop.mouse_position();
                        (cur.0, cur.1, None)
                    }
                };
                // Guard coordinates to virtual screen bounds.
                let b = vs.bounds();
                let cx = px.clamp(b.x, b.right().saturating_sub(1));
                let cy = py.clamp(b.y, b.bottom().saturating_sub(1));

                self.show_click_annot((cx, cy), matched_rect, *button, *count);
                self.wait_for_user_idle(cancel);
                if !cancel.sleep(Duration::from_millis(pacing.move_ms)) {
                    bail!("Stopped.");
                }
                if (self.desktop.mouse_position().0 - cx).abs() + (self.desktop.mouse_position().1 - cy).abs() > 1 {
                    self.desktop.move_mouse(cx, cy, pacing.move_ms, cancel)?;
                }
                self.pause(pacing.pre_ms.min(700), cancel);
                self.desktop.click(Some(cx), Some(cy), *button, (*count).clamp(1, 3))?;
                self.finish_sleep(pacing.settle_ms, cancel);
                let detail = match resolved {
                    Some((_, name, _)) => format!("Clicked '{name}' at ({cx}, {cy})"),
                    None => format!("Clicked ({cx}, {cy})"),
                };
                Ok(StepOutcome { action_label: label, summary: detail, target_rect: matched_rect })
            }
            Action::ClickText { text, occurrence } => {
                let found = self.find_target_rect(text, *occurrence).with_context(|| format!("Locate '{text}'"))?;
                self.click_found(found, text, *occurrence, pacing, cancel, &label)
            }
            Action::SetValue { label: field_label, text } => {
                self.wait_for_user_idle(cancel);
                let elements = self.elements_now()?;
                let matched = if field_label.trim().is_empty() {
                    elements.iter().find(|e| e.role == "edit" && e.focused).or_else(|| elements.iter().find(|e| e.role == "edit"))
                } else {
                    find_element(&elements, field_label, self.desktop.virtual_screen())
                };
                if let Some(el) = matched {
                    self.show_target_highlight(el.rect, Some(field_label));
                    if self.desktop.set_element_value(el.id, text).unwrap_or(false) {
                        self.finish_sleep(pacing.settle_ms.min(500), cancel);
                        return Ok(StepOutcome {
                            action_label: label.clone(),
                            summary: format!("Set '{}' to '{}'", el.name, preview(text)),
                            target_rect: Some(el.rect),
                        });
                    }
                    let (cx, cy) = el.rect.center();
                    self.desktop.move_mouse(cx, cy, pacing.move_ms.min(200), cancel)?;
                    self.desktop.click(Some(cx), Some(cy), MouseButton::Left, 1)?;
                    self.pause(150, cancel);
                    self.desktop.key("ctrl+a")?;
                    self.desktop.type_text(text)?;
                } else {
                    self.desktop.key("ctrl+a")?;
                    self.desktop.type_text(text)?;
                }
                self.finish_sleep(pacing.settle_ms, cancel);
                let summary = format!(
                    "Entered '{}'{}",
                    preview(text),
                    if field_label.is_empty() { String::new() } else { format!(" into '{field_label}'") }
                );
                Ok(ok(label.clone(), summary))
            }
            Action::MoveMouse { x, y } => {
                self.desktop.move_mouse(*x, *y, pacing.move_ms, cancel)?;
                Ok(ok(label, format!("Moved mouse to ({x}, {y})")))
            }
            Action::Drag { x1, y1, x2, y2 } => {
                self.pause(pacing.pre_ms, cancel);
                self.desktop.drag((*x1, *y1), (*x2, *y2), pacing.move_ms.max(200) * 2, cancel)?;
                self.finish_sleep(pacing.settle_ms, cancel);
                Ok(ok(label, format!("Dragged from ({x1}, {y1}) to ({x2}, {y2})")))
            }
            Action::Scroll { direction, amount } => {
                self.pause(pacing.pre_ms.min(200), cancel);
                self.desktop.scroll(*direction, *amount, None)?;
                self.finish_sleep(pacing.settle_ms.min(500), cancel);
                Ok(ok(label, format!("Scrolled {direction:?} {amount} clicks")))
            }
            Action::Type { text, label: target_label } => {
                let mut rect_used = None;
                if let Some(lbl) = target_label.as_deref().filter(|s| !s.trim().is_empty()) {
                    self.wait_for_user_idle(cancel);
                    let vs = self.desktop.virtual_screen();
                    let elements = self.elements_now()?;
                    if let Some(el) = find_element(&elements, lbl, vs) {
                        rect_used = Some(el.rect);
                        self.show_target_highlight(el.rect, Some(lbl));
                        let c = el.rect.center();
                        self.desktop.move_mouse(c.0, c.1, pacing.move_ms.min(180), cancel)?;
                        self.desktop.click(Some(c.0), Some(c.1), MouseButton::Left, 1)?;
                        self.pause(180, cancel);
                    }
                }
                self.pause(pacing.pre_ms.min(500), cancel);
                self.desktop.type_text(text)?;
                self.finish_sleep(pacing.settle_ms, cancel);
                Ok(StepOutcome {
                    action_label: label.clone(),
                    summary: format!("Typed '{}' ({} characters)", preview(text), text.chars().count()),
                    target_rect: rect_used,
                })
            }
            Action::Key { combo } => {
                self.wait_for_user_idle(cancel);
                self.pause(pacing.pre_ms.min(300), cancel);
                self.desktop.key(combo)?;
                self.finish_sleep(pacing.settle_ms, cancel);
                Ok(ok(label.clone(), format!("Pressed {combo}")))
            }
            Action::Shell { command } => {
                self.pause(100, cancel);
                if self.desktop.platform_name() == "simulated" {
                    return Ok(ok(label.clone(), format!("[simulated shell] {command}")));
                }
                let output = run_shell_command(command, cancel)?;
                Ok(ok(label, output))
            }
            Action::Screenshot { path } => {
                let frame = self.desktop.capture_screen()?;
                let dest = match path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(p) => {
                        let mut pb = PathBuf::from(p);
                        if pb.extension().is_none() {
                            pb.set_extension("png");
                        }
                        pb
                    }
                    None => self.screenshots_dir.join(format!("freedive-{}.png", now_unix_ms())),
                };
                frame.save_png(&dest)?;
                Ok(StepOutcome {
                    action_label: label,
                    summary: format!("Saved screenshot to {}", dest.display()),
                    target_rect: None,
                })
            }
            Action::Overlay { text, target } => {
                let color = *lock(&self.accent);
                let mut shapes = Vec::new();
                if !text.trim().is_empty() {
                    shapes.push(OverlayShape::Banner { text: text.clone(), color });
                }
                if let Some(t) = target {
                    if let Ok(Some(r)) = self.find_target_rect(t, 1) {
                        shapes.push(OverlayShape::Highlight { rect: r, color, label: Some(text.clone()) });
                        let vs = self.desktop.virtual_screen();
                        shapes.push(OverlayShape::Arrow {
                            from: (vs.left + vs.width / 2, vs.top + 60),
                            to: r.center(),
                            color,
                        });
                    }
                }
                self.overlay.show(shapes, self.overlay_duration_ms.load(Ordering::Acquire));
                Ok(ok(label, if text.is_empty() { "Showed overlay annotation".into() } else { format!("Showed note: {text}") }))
            }
            Action::Speak { text } => {
                let _ = self.speech.speak(text, cancel);
                Ok(ok(label, format!("Said '{}'", preview(text))))
            }
            Action::Listen { prompt } => {
                let heard = self.speech.listen(prompt.as_deref(), cancel)?;
                Ok(StepOutcome { action_label: label, summary: format!("Heard: \"{heard}\""), target_rect: None })
            }
            Action::DescribeScreen { question } => {
                let frame = self.desktop.capture_screen()?;
                if let Some(v) = lock(&self.vision).as_ref().cloned() {
                    match v.describe(frame.as_ref(), question, cancel) {
                        Ok(ans) if !ans.trim().is_empty() => {
                            return Ok(StepOutcome { action_label: label, summary: ans, target_rect: None });
                        }
                        _ => {} // fall through to UIA + OCR summary
                    }
                }
                let summary = self.describe_screen_non_vlm(frame.as_ref(), question)?;
                Ok(StepOutcome { action_label: label, summary, target_rect: None })
            }
            Action::ReadScreen => {
                let frame = self.desktop.capture_screen()?;
                let lines = self.desktop.ocr(&frame).unwrap_or_default();
                let text = format_ocr_lines(&lines);
                let summary = if text.is_empty() {
                    match self.desktop.foreground_window() {
                        Some(w) => format!("Screen shows window \"{}\", but OCR found no clear text.", clean_label(&w.title, 80)),
                        None => "Screen OCR found no readable text.".into(),
                    }
                } else {
                    text
                };
                Ok(StepOutcome { action_label: label, summary, target_rect: None })
            }
            Action::Wait { ms } => {
                let _ = cancel.sleep(Duration::from_millis(*ms));
                Ok(ok(label, format!("Waited {ms} ms")))
            }
            Action::Done { summary } => Ok(StepOutcome { action_label: label, summary: summary.clone(), target_rect: None }),
        }
    }

    fn elements_now(&self) -> Result<Vec<UiElement>> {
        self.desktop.uia_elements()
    }

    fn find_target_rect(&self, query: &str, occurrence: usize) -> Result<Option<Rect>> {
        let vs = self.desktop.virtual_screen();
        if occurrence <= 1 {
            if let Ok(elements) = self.elements_now() {
                if let Some(el) = find_element(&elements, query, vs) {
                    return Ok(Some(el.rect));
                }
            }
        }
        // Fall back to Windows built-in OCR word boxes when UIA doesn't expose the label.
        let frame = self.desktop.capture_screen()?;
        let lines = self.desktop.ocr(&frame).unwrap_or_default();
        if let Some((r, _)) = find_ocr(&lines, query, occurrence) {
            return Ok(Some(r));
        }
        Ok(None)
    }

    fn click_found(&self, found: Option<Rect>, text: &str, occurrence: usize, pacing: Pacing, cancel: &CancelToken, label: &str) -> Result<StepOutcome> {
        match found {
            Some(r) => {
                let (cx, cy) = r.center();
                self.show_target_highlight(r, Some(text));
                self.wait_for_user_idle(cancel);
                self.desktop.move_mouse(cx, cy, pacing.move_ms, cancel)?;
                self.pause(pacing.pre_ms.min(600), cancel);
                self.desktop.click(Some(cx), Some(cy), MouseButton::Left, 1)?;
                self.finish_sleep(pacing.settle_ms, cancel);
                Ok(StepOutcome {
                    action_label: label.to_string(),
                    summary: format!("Clicked '{text}' at ({cx}, {cy}){}", if occurrence > 1 { format!(" (#{occurrence})") } else { String::new() }),
                    target_rect: Some(r),
                })
            }
            None => {
                let els = self.elements_now()?;
                let n = els.len();
                let sample: Vec<String> = els.iter().filter(|e| !e.name.is_empty()).take(8).map(|e| clean_label(&e.name, 24)).collect();
                bail!(
                    "Couldn't find '{text}' on the screen ({n} controls visible; some labels: {}). Try screenshot/ocr or a different label.",
                    sample.join(", ")
                )
            }
        }
    }

    fn show_click_annot(&self, pos: (i32, i32), rect: Option<Rect>, button: MouseButton, count: u32) {
        if !self.overlay_enabled.load(Ordering::Acquire) {
            return;
        }
        let color = match button {
            MouseButton::Left => *lock(&self.accent),
            MouseButton::Right => Color::AMBER,
            MouseButton::Middle => Color::GREEN,
        };
        let center = match rect {
            Some(r) => {
                let mut s = Vec::new();
                s.push(OverlayShape::Highlight { rect: r.expand(3), color, label: None });
                s.push(OverlayShape::Circle { center: r.center(), radius: (r.w.min(r.h) / 2).max(18), color, fill: false });
                self.overlay.show(s, 900);
                return;
            }
            None => pos,
        };
        self.overlay.show(
            vec![
                OverlayShape::Circle { center, radius: 22, color, fill: false },
                OverlayShape::Circle { center, radius: 9, color, fill: true },
            ],
            900,
        );
        let _ = count;
    }

    fn show_target_highlight(&self, r: Rect, label: Option<&str>) {
        if !self.overlay_enabled.load(Ordering::Acquire) {
            return;
        }
        let color = *lock(&self.accent);
        self.overlay.show(
            vec![OverlayShape::Highlight {
                rect: r.expand(4),
                color,
                label: label.map(|s| crate::paths::truncate_utf8(s, 40).to_string()),
            }],
            self.overlay_duration_ms.load(Ordering::Acquire).min(1800),
        );
    }

    fn describe_screen_non_vlm(&self, _frame: &crate::perception::frame::Frame, question: &str) -> Result<String> {
        let f = self.desktop.capture_screen()?;
        let lines = self.desktop.ocr(f.as_ref()).unwrap_or_default();
        let windows: Vec<String> = self
            .desktop
            .list_windows()?
            .into_iter()
            .take(8)
            .map(|w| clean_label(&w.title, 50))
            .filter(|s| !s.is_empty())
            .collect();
        let mut out = String::new();
        if !windows.is_empty() {
            out.push_str(&format!("Open windows: {}. ", windows.join(", ")));
        }
        let ocr = format_ocr_lines(&lines);
        if !ocr.is_empty() {
            out.push_str(&format!("Visible text: {}", crate::paths::truncate_utf8(&ocr, 900)));
        }
        if out.is_empty() {
            out = format!("Screen appears mostly graphical (question: {question}).");
        }
        Ok(out)
    }

    fn pause(&self, ms: u64, cancel: &CancelToken) {
        if ms > 0 {
            let _ = cancel.sleep(Duration::from_millis(ms));
        }
    }

    fn finish_sleep(&self, ms: u64, cancel: &CancelToken) {
        self.pause(ms, cancel);
    }
}



fn ok(label: String, summary: String) -> StepOutcome {
    StepOutcome { action_label: label, summary, target_rect: None }
}

fn preview(text: &str) -> String {
    crate::paths::truncate_utf8(text, 48).to_string()
}

pub fn format_ocr_lines(lines: &[OcrLine]) -> String {
    let mut out = String::new();
    for l in lines.iter().take(160) {
        if out.len() > 6_000 {
            break;
        }
        let t = l.text.trim();
        if !t.is_empty() {
            out.push_str(t);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

/// Run a shell command non-interactively with bounded output and cancellation/timeouts.
/// Uses hidden console windows on Windows 10 (`CREATE_NO_WINDOW`).
pub fn run_shell_command(command: &str, cancel: &CancelToken) -> Result<String> {
    let mut cmd;
    #[cfg(windows)]
    {
        cmd = Command::new("cmd.exe");
        cmd.args(["/d", "/s", "/c", command]);
        #[allow(unused_imports)]
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        cmd = Command::new("/bin/sh");
        cmd.args(["-c", command]);
    }

    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().with_context(|| format!("Failed to start shell command '{command}'"))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || read_bounded(stdout, 12_000));
    let err_handle = std::thread::spawn(move || read_bounded(stderr, 8_000));

    let start = Instant::now();
    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Shell command cancelled.");
        }
        match child.try_wait()? {
            Some(st) => break st,
            None => {
                if start.elapsed() > Duration::from_secs(25) {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("Shell command timed out after 25 seconds.");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };

    let out_bytes = out_handle.join().unwrap_or_default();
    let err_bytes = err_handle.join().unwrap_or_default();
    let out = String::from_utf8_lossy(&out_bytes).into_owned();
    let err = String::from_utf8_lossy(&err_bytes).into_owned();
    let mut text = String::new();
    if !out.trim().is_empty() {
        text.push_str(&out);
    }
    if !err.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&err);
    }
    if text.trim().is_empty() {
        text = format!("Command finished with exit code {:?}", status.code());
    } else if !status.success() {
        text.push_str(&format!("\n(exit code {:?})", status.code()));
    }
    Ok(crate::paths::truncate_utf8(text.trim(), 5000).to_string())
}

fn read_bounded<R: std::io::Read>(reader: Option<R>, max_bytes: u64) -> Vec<u8> {
    use std::io::Read;
    match reader {
        Some(r) => {
            let mut buf = Vec::new();
            let _ = r.take(max_bytes).read_to_end(&mut buf);
            buf
        }
        None => Vec::new(),
    }
}



#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use crate::desktop::SimulatedDesktop;
    use crate::overlay::MemoryOverlay;
    use crate::speech::NullSpeechBridge;

    fn make_exec(sim: &Arc<SimulatedDesktop>, approve: bool) -> (Arc<ActionExecutor>, Arc<MemoryOverlay>, Arc<NullSpeechBridge>) {
        let ov = Arc::new(MemoryOverlay::default());
        let sp = Arc::new(NullSpeechBridge::default());
        let tmp = std::env::temp_dir().join("freedive-test-shots");
        let ex = Arc::new(ActionExecutor::new(
            sim.clone(),
            ov.clone(),
            sp.clone(),
            tmp,
            Arc::new(move |_| approve),
        ));
        (ex, ov, sp)
    }

    #[test]
    fn executes_open_type_key_end_to_end_on_simulator() {
        let sim = Arc::new(SimulatedDesktop::new());
        let (ex, _ov, _sp) = make_exec(&sim, true);
        let cancel = CancelToken::new();
        let fast = Pacing { pre_ms: 0, settle_ms: 0, move_ms: 0 };
        ex.execute(&Action::Open { target: "notepad".into() }, fast, &cancel, true).unwrap();
        ex.execute(&Action::Type { text: "Hello Freedive".into(), label: Some("Text editor".into()) }, fast, &cancel, true).unwrap();
        ex.execute(&Action::Key { combo: "ctrl+s".into() }, fast, &cancel, true).unwrap();
        assert_eq!(sim.typed_text_in("Notepad"), "Hello Freedive");
        assert!(sim.key_log().contains(&"ctrl+s".to_string()));
    }

    #[test]
    fn click_text_resolves_uia_element_and_draws_highlight() {
        let sim = Arc::new(SimulatedDesktop::new());
        sim.open_app("notepad").unwrap();
        let (ex, ov, _sp) = make_exec(&sim, true);
        let out = ex
            .execute(
                &Action::ClickText { text: "Text editor".into(), occurrence: 1 },
                Pacing { pre_ms: 0, settle_ms: 0, move_ms: 0 },
                &CancelToken::new(),
                true,
            )
            .unwrap();
        assert!(out.summary.contains("Clicked 'Text editor'"));
        assert_eq!(sim.click_log().len(), 1);
        assert!(!ov.snapshot().0.is_empty());
    }

    #[test]
    fn risky_action_requires_confirmation_when_approved_and_skips_when_denied() {
        let sim = Arc::new(SimulatedDesktop::new());
        let (ex_deny, _o, _s) = make_exec(&sim, false);
        let err = ex_deny.execute(
            &Action::Shell { command: "del important.txt".into() },
            Pacing { pre_ms: 0, settle_ms: 0, move_ms: 0 },
            &CancelToken::new(),
            false,
        )
        .unwrap_err();
        assert!(err.to_string().contains("declined"));

        let (ex_ok, _o, _s) = make_exec(&sim, true);
        let res = ex_ok.execute(
            &Action::Shell { command: "del important.txt".into() },
            Pacing { pre_ms: 0, settle_ms: 0, move_ms: 0 },
            &CancelToken::new(),
            false,
        ).unwrap();
        assert!(res.summary.contains("simulated shell"));
    }

    #[test]
    fn screenshot_action_saves_valid_png() {
        let dir = tempfile::tempdir().unwrap();
        let sim = Arc::new(SimulatedDesktop::new());
        let ov = Arc::new(MemoryOverlay::default());
        let sp = Arc::new(NullSpeechBridge::default());
        let ex = ActionExecutor::new(
            sim,
            ov,
            sp,
            dir.path().to_path_buf(),
            Arc::new(|_| true),
        );
        ex.configure(false, false, 1000, "#2DD4BF", 100);
        let out = ex.execute(
            &Action::Screenshot { path: None },
            Pacing { pre_ms: 0, settle_ms: 0, move_ms: 0 },
            &CancelToken::new(),
            true,
        )
        .unwrap();
        let p = out.summary.strip_prefix("Saved screenshot to ").unwrap().to_string();
        assert!(Path::new(&p).exists());
        assert_eq!(&std::fs::read(&p).unwrap()[0..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn real_shell_helper_works_and_respects_cancel() {
        if cfg!(not(windows)) {
            let out = run_shell_command("printf freedive-shell-ok", &CancelToken::new()).unwrap();
            assert!(out.contains("freedive-shell-ok"));
        } else {
            let out = run_shell_command("echo freedive-shell-ok", &CancelToken::new()).unwrap();
            assert!(out.contains("freedive-shell-ok"));
        }
        let t = CancelToken::new();
        t.cancel();
        assert!(run_shell_command("echo hi", &t).is_err());
    }

    #[test]
    fn unused_scroll_enum_reference() {
        let _ = ScrollDirection::Down;
        let vs = VirtualScreen::new(0, 0, 100, 100);
        assert_eq!(vs.bounds().w, 100);
    }
}
