use super::Action;
use crate::desktop::{parse_key_combo, resolve_open_target, MouseButton, OpenTarget, ScrollDirection};

/// Fast, zero-model-load natural language command parser for common Windows 10 actions.
/// Supports compound sequences ("open notepad, type hello, then press ctrl+s"), English & Bangla basics.
/// Returns `None` when the request is too open-ended and should go to the local LLM planner instead.
pub fn parse_instant(input: &str) -> Option<Vec<Action>> {
    let trimmed = input.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        return None;
    }
    let clauses = split_compound(trimmed);
    let mut actions = Vec::new();
    for clause in &clauses {
        let (action, _) = parse_single_instant(clause)?;
        actions.push(action);
    }
    if actions.is_empty() {
        None
    } else {
        Some(actions)
    }
}

fn split_compound(s: &str) -> Vec<String> {
    let mut norm = s.to_string();
    for pat in [", and then ", " and then ", ", then ", " then ", "; "] {
        norm = norm.replace(pat, " § ");
    }
    norm = norm.replace(';', " § ");
    let mut parts: Vec<String> = Vec::new();
    for seg in norm.split('§') {
        let seg = seg.trim_matches(|c: char| c == ',' || c.is_whitespace());
        if seg.is_empty() {
            continue;
        }
        let mut rest = seg.to_string();
        loop {
            if let Some(idx) = find_imperative_and(&rest) {
                let left = rest.get(..idx).unwrap_or("").trim_matches(|c: char| c == ',' || c.is_whitespace()).to_string();
                let right = rest.get(idx + 5..).unwrap_or("").trim().to_string();
                if !left.is_empty() {
                    parts.push(left);
                }
                rest = right;
            } else {
                break;
            }
        }
        let cleaned = rest.trim_matches(|c: char| c == ',' || c.is_whitespace()).to_string();
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    parts
}

fn find_imperative_and(s: &str) -> Option<usize> {
    let low = s.to_ascii_lowercase();
    const STARTERS: &[&str] = &[
        "press ", "hit ", "key ", "click ", "double click ", "double-click ", "right click ",
        "right-click ", "scroll ", "open ", "close ", "focus ", "switch to ", "wait ", "sleep ",
        "move mouse ", "move cursor ", "screenshot", "take a screenshot", "type ", "write ",
    ];
    let mut pos = 0;
    while let Some(rel) = low[pos..].find(" and ") {
        let abs = pos + rel;
        let after = low[abs + 5..].trim_start();
        if STARTERS.iter().any(|st| after.starts_with(st)) {
            if !inside_quotes(s, abs) {
                return Some(abs);
            }
        }
        pos = abs + 5;
    }
    None
}

fn inside_quotes(s: &str, byte_idx: usize) -> bool {
    s.get(..byte_idx)
        .unwrap_or("")
        .chars()
        .filter(|&c| c == '"' || c == '\'')
        .count()
        % 2
        == 1
}

/// Parse one atomic command clause. Returns (Action, short human description).
pub fn parse_single_instant(input: &str) -> Option<(Action, String)> {
    let original = input.trim().trim_matches('"').trim();
    if original.is_empty() {
        return None;
    }

    // Bangla fixed common commands first (keep natural script intact).
    if let Some(b) = parse_bangla(original) {
        return Some(b);
    }

    let stripped = strip_politeness(original);
    let command_text: &str = stripped.as_str();
    let low = command_text.to_ascii_lowercase();
    let clean_cmd = low.as_str();

    // 1. Type text
    for prefix in ["type the text ", "type text ", "type out ", "type ", "write out ", "write "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            let rest = rest.trim().trim_matches(|c: char| c == '"' || c == '\'');
            let r_low = rest.to_ascii_lowercase();
            if r_low.starts_with("a poem") || r_low.starts_with("a story") || r_low.starts_with("an essay") || r_low.starts_with("a song") || r_low.starts_with("a joke") {
                return None;
            }
            if rest.is_empty() {
                return None;
            }
            let (text, label) = split_into_label(rest);
            if text.is_empty() {
                return None;
            }
            let summary = format!("Type '{}'", preview(&text));
            return Some((Action::Type { text, label }, summary));
        }
    }

    // 2. Press keys / hotkeys
    for prefix in ["press and hold ", "press key ", "press keys ", "press ", "hit ", "send key ", "hotkey ", "shortcut "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            let phrase = normalize_key_phrase(rest.trim());
            if let Ok(_) = parse_key_combo(&phrase) {
                let disp = phrase.to_ascii_lowercase();
                return Some((Action::Key { combo: phrase }, format!("Press {disp}")));
            }
        }
    }
    if let Some(rest) = strip_case_insensitive_prefix(command_text, "key ") {
        let phrase = normalize_key_phrase(rest.trim());
        if parse_key_combo(&phrase).is_ok() {
            return Some((Action::Key { combo: phrase.clone() }, format!("Press {phrase}")));
        }
    }

    // 3. Direct key phrases without "press"
    if let Some(action) = direct_common_key(clean_cmd) {
        let desc = action.short_label();
        return Some((action, desc));
    }

    // 4. Open / launch
    for prefix in ["open up ", "open the ", "open ", "launch ", "start "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            let target = clean_target(rest);
            if target.is_empty() || is_complex_task_hint(&target) || target.to_ascii_lowercase().contains(" and ") {
                return None;
            }
            let resolved_str = match resolve_open_target(&target) {
                OpenTarget::App(a) => a,
                OpenTarget::Uri(u) => u,
                OpenTarget::Path(p) => p.to_string_lossy().to_string(),
            };
            return Some((
                Action::Open { target: resolved_str },
                format!("Open {target}"),
            ));
        }
    }
    if let Some(rest) = strip_case_insensitive_prefix(command_text, "run ") {
        let target = clean_target(rest);
        let l = target.to_ascii_lowercase();
        let suspicious = l.starts_with("command ")
            || l.starts_with("cmd ")
            || l.starts_with("powershell")
            || l.contains(" del ")
            || l.starts_with("del ")
            || l.contains("://")
            || target.contains("&&")
            || target.contains('|')
            || target.contains(';');
        if target.is_empty() || suspicious || target.split_whitespace().count() > 2 || target.len() > 40 || is_complex_task_hint(&target) {
            return None;
        }
        let resolved_str = match resolve_open_target(&target) {
            OpenTarget::App(a) => a,
            OpenTarget::Uri(u) => u,
            OpenTarget::Path(p) => p.to_string_lossy().to_string(),
        };
        return Some((Action::Open { target: resolved_str }, format!("Run {target}")));
    }

    // 5. Focus / switch window
    for prefix in ["focus on ", "focus window ", "focus ", "switch to window ", "switch window to ", "switch to ", "go to window "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            let w = clean_target(rest);
            if !w.is_empty() {
                return Some((Action::Focus { window: w.clone() }, format!("Focus {w}")));
            }
        }
    }

    // 6. Close window
    if matches!(clean_cmd, "close this window" | "close current window" | "close window" | "close the window" | "close active window") {
        return Some((Action::Close { window: None }, "Close active window".into()));
    }
    for prefix in ["close window ", "close app ", "close "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            let w = clean_target(rest);
            if matches!(w.to_ascii_lowercase().as_str(), "the window" | "current" | "active") {
                return Some((Action::Close { window: None }, "Close active window".into()));
            }
            if !w.is_empty() {
                return Some((Action::Close { window: Some(w.clone()) }, format!("Close {w}")));
            }
        }
    }

    // 7. Double-click & right-click
    for (prefix, btn, count) in [
        ("double-click on ", MouseButton::Left, 2u32),
        ("double click on ", MouseButton::Left, 2),
        ("double-click ", MouseButton::Left, 2),
        ("double click ", MouseButton::Left, 2),
        ("right-click on ", MouseButton::Right, 1),
        ("right click on ", MouseButton::Right, 1),
        ("right-click ", MouseButton::Right, 1),
        ("right click ", MouseButton::Right, 1),
    ] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            return build_click_from_rest(rest, btn, count).map(|a| {
                let s = a.short_label();
                (a, s)
            });
        }
    }

    // 8. Click
    for prefix in ["click on the ", "click on ", "click at ", "click the ", "click "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            return build_click_from_rest(rest, MouseButton::Left, 1).map(|a| {
                let s = a.short_label();
                (a, s)
            });
        }
    }

    // 9. Move mouse
    for prefix in ["move mouse to ", "move cursor to ", "move mouse ", "move cursor "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            if let Some((x, y)) = parse_two_ints(rest) {
                return Some((Action::MoveMouse { x, y }, format!("Move mouse to ({x}, {y})")));
            }
            return None;
        }
    }

    // 10. Scroll
    for (needle, dir) in [
        ("scroll down", ScrollDirection::Down),
        ("scroll up", ScrollDirection::Up),
        ("scroll left", ScrollDirection::Left),
        ("scroll right", ScrollDirection::Right),
    ] {
        if let Some(idx) = clean_cmd.find(needle) {
            if clean_cmd[..idx].trim().is_empty() || clean_cmd.starts_with("please ") {
                let after = clean_cmd[idx + needle.len()..].trim();
                let amount = extract_first_number(after).unwrap_or(3).clamp(1, 50) as i32;
                return Some((
                    Action::Scroll { direction: dir, amount },
                    format!("Scroll {dir:?} {amount}"),
                ));
            }
        }
    }

    // 11. Screenshot
    if matches!(
        clean_cmd,
        "screenshot" | "take a screenshot" | "take screenshot" | "take screenshot of screen" | "capture screen" | "capture the screen" | "save a screenshot"
    ) {
        return Some((Action::Screenshot { path: None }, "Save screenshot".into()));
    }
    for prefix in ["screenshot to ", "save screenshot to ", "take a screenshot to "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            let p = rest.trim().trim_matches('"').to_string();
            if !p.is_empty() {
                return Some((Action::Screenshot { path: Some(p) }, "Save screenshot".into()));
            }
        }
    }

    if matches!(
        clean_cmd,
        "describe screen" | "describe the screen" | "describe my screen" | "describe what is on the screen"
            | "what do you see" | "what do you see on screen" | "what do you see on my screen"
    ) {
        return Some((
            Action::DescribeScreen { question: "Describe what is shown on the screen clearly and briefly.".into() },
            "Describe screen".into(),
        ));
    }

    // 12. Read screen
    if matches!(
        clean_cmd,
        "read screen" | "read the screen" | "read my screen" | "what's on my screen" | "whats on my screen" | "what is on my screen" | "read screen text"
    ) {
        return Some((Action::ReadScreen, "Read screen text".into()));
    }

    // 13. Say / speak
    for prefix in ["speak ", "say "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            let t = rest.trim().trim_matches('"').to_string();
            if !t.is_empty() {
                return Some((Action::Speak { text: t.clone() }, format!("Say {t}")));
            }
        }
    }

    // 14. Wait
    for prefix in ["wait ", "sleep "] {
        if let Some(rest) = strip_case_insensitive_prefix(command_text, prefix) {
            let secs = parse_seconds(rest).unwrap_or(1.0);
            let ms = (secs * 1000.0).round().clamp(50.0, 15_000.0) as u64;
            return Some((Action::Wait { ms }, format!("Wait {ms} ms")));
        }
    }

    None
}

fn build_click_from_rest(rest: &str, button: MouseButton, count: u32) -> Option<Action> {
    let r = rest.trim().trim_matches(|c: char| c == '"' || c == '\'').trim();
    if r.is_empty() {
        return None;
    }
    if let Some((x, y)) = parse_two_ints(r) {
        return Some(Action::Click { x: Some(x), y: Some(y), target: None, element_id: None, button, count });
    }
    // Handle phrases like "the Save button" -> "Save".
    let mut t = r.to_string();
    let tl = t.to_ascii_lowercase();
    if let Some(prefix) = ["the "].iter().find(|p| tl.starts_with(**p)) {
        t = t[prefix.len()..].to_string();
    }
    let cleaned = clean_target(&t);
    if cleaned.is_empty() {
        None
    } else if count == 1 && button == MouseButton::Left {
        Some(Action::ClickText { text: cleaned, occurrence: 1 })
    } else {
        Some(Action::Click {
            x: None,
            y: None,
            target: Some(cleaned),
            element_id: None,
            button,
            count,
        })
    }
}

fn parse_bangla(s: &str) -> Option<(Action, String)> {
    let t = s.trim();
    match t {
        "স্ক্রিনশট নাও" | "স্ক্রিনশট নাও।" | "একটি স্ক্রিনশট নাও" => {
            return Some((Action::Screenshot { path: None }, "Save screenshot".into()))
        }
        "নিচে স্ক্রল করো" | "নিচে স্ক্রল" => {
            return Some((Action::Scroll { direction: ScrollDirection::Down, amount: 3 }, "Scroll down".into()))
        }
        "উপরে স্ক্রল করো" | "উপরে স্ক্রল" => {
            return Some((Action::Scroll { direction: ScrollDirection::Up, amount: 3 }, "Scroll up".into()))
        }
        "ভলিউম বাড়াও" => return Some((Action::Key { combo: "volumeup".into() }, "Volume up".into())),
        "ভলিউম কমাও" => return Some((Action::Key { combo: "volumedown".into() }, "Volume down".into())),
        _ => {}
    }
    for suffix in [" খোলো", " খুলে দাও", " খুলো"] {
        if let Some(app) = t.strip_suffix(suffix) {
            let app = app.trim().to_string();
            if !app.is_empty() {
                let resolved = match resolve_open_target(&app) {
                    OpenTarget::App(a) => a,
                    OpenTarget::Uri(u) => u,
                    OpenTarget::Path(p) => p.to_string_lossy().to_string(),
                };
                return Some((Action::Open { target: resolved }, format!("খুলছি {app}")));
            }
        }
    }
    None
}

fn strip_politeness(input: &str) -> String {
    let mut s = input.trim().to_string();
    const PREFIXES: &[&str] = &[
        "hey freedive, ", "hey freedive ", "hey freedive", "hi freedive, ", "hi freedive",
        "ok freedive, ", "okay freedive, ", "freedive, ", "freedive ", "hey computer, ", "computer, ",
        "please ", "pls ", "can you please ", "can you ", "could you please ", "could you ",
        "would you please ", "would you ", "will you ", "go ahead and ", "kindly ",
    ];
    loop {
        let mut changed = false;
        for p in PREFIXES {
            if s.get(..p.len()).map(|sub| sub.eq_ignore_ascii_case(p)).unwrap_or(false) {
                s = s.get(p.len()..).unwrap_or("").trim_start().to_string();
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    let trimmed = s.trim_end();
    let tl = trimmed.to_ascii_lowercase();
    if tl.ends_with(" please") {
        s = trimmed.get(..trimmed.len() - 7).unwrap_or(trimmed).trim_end().to_string();
    }
    s.trim_end_matches(['.', '?', '!']).trim().to_string()
}

fn strip_case_insensitive_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .and_then(|_| s.get(prefix.len()..))
}

fn clean_target(rest: &str) -> String {
    let t = rest.trim().trim_matches(|c: char| c == '"' || c == '\'' || c == '.' || c == '?').trim();
    let low = t.to_ascii_lowercase();
    for suffix in [" button", " icon", " link", " app", " application", " program"] {
        if low.ends_with(suffix) && low.len() > suffix.len() + 1 {
            let cand = &t[..t.len() - suffix.len()];
            return cand.trim().to_string();
        }
    }
    t.to_string()
}

fn is_complex_task_hint(t: &str) -> bool {
    // Phrases like "open the document I worked on yesterday" need context/planning.
    t.contains(" that ") || t.contains(" i ") || t.len() > 80
}

fn split_into_label(text: &str) -> (String, Option<String>) {
    let low = text.to_ascii_lowercase();
    for marker in [" into the ", " into ", " in the ", " in "] {
        if let Some(idx) = low.rfind(marker) {
            let label = text.get(idx + marker.len()..).unwrap_or("").trim().trim_matches('"');
            let l_low = label.to_ascii_lowercase();
            let is_field = l_low.contains("search")
                || l_low.contains("address bar")
                || l_low == "address"
                || l_low == "url"
                || l_low.contains("url bar")
                || l_low.contains("text box")
                || l_low.contains("text field")
                || l_low.contains("input field");
            if is_field && label.chars().count() <= 48 {
                let body = text.get(..idx).unwrap_or("").trim();
                return (body.to_string(), Some(label.to_string()));
            }
        }
    }
    (text.to_string(), None)
}

fn normalize_key_phrase(raw: &str) -> String {
    let s = raw
        .trim()
        .trim_matches('"')
        .to_ascii_lowercase()
        .replace("control", "ctrl")
        .replace("windows key", "win")
        .replace("windows", "win")
        .replace("escape", "esc");
    let s = s
        .replace(" + ", "+")
        .replace(" plus ", "+")
        .replace(" plus", "+")
        .trim()
        .to_string();
    let phrase = s.replace("  ", " ");
    let named = match phrase.as_str() {
        "volume up" | "vol up" => return "volumeup".into(),
        "volume down" | "vol down" => return "volumedown".into(),
        "page up" => return "pageup".into(),
        "page down" => return "pagedown".into(),
        "caps lock" => return "capslock".into(),
        "win key" => return "win".into(),
        _ => "",
    };
    let _ = named;
    if !phrase.contains('+') {
        let toks: Vec<&str> = phrase.split_whitespace().collect();
        if toks.len() >= 2 && toks.len() <= 4 {
            let valid = toks.iter().all(|t| {
                matches!(*t, "ctrl" | "alt" | "shift" | "win" | "tab" | "enter" | "esc" | "space" | "delete" | "backspace" | "home" | "end" | "up" | "down" | "left" | "right")
                    || t.len() == 1
                    || t.starts_with('f') && t[1..].chars().all(|c| c.is_ascii_digit())
            });
            if valid {
                return toks.join("+");
            }
        }
    }
    phrase
}

fn direct_common_key(clean_cmd: &str) -> Option<Action> {
    let combo = match clean_cmd {
        "enter" | "press enter" => "enter",
        "escape" | "press escape" | "esc" => "esc",
        "tab" => "tab",
        "ctrl s" | "ctrl+s" | "save" | "save file" => "ctrl+s",
        "copy" | "ctrl c" => "ctrl+c",
        "paste" | "ctrl v" => "ctrl+v",
        "undo" | "ctrl z" => "ctrl+z",
        "select all" => "ctrl+a",
        "alt tab" | "switch window" | "next window" => "alt+tab",
        "volume up" | "turn up the volume" | "increase volume" => "volumeup",
        "volume down" | "turn down the volume" | "decrease volume" => "volumedown",
        "mute" | "mute volume" => "volumemute",
        "show desktop" | "minimize all windows" => "win+d",
        "open run" | "run dialog" => "win+r",
        _ => "",
    };
    if combo.is_empty() {
        None
    } else {
        Some(Action::Key { combo: combo.into() })
    }
}

fn parse_two_ints(s: &str) -> Option<(i32, i32)> {
    let cleaned = s.replace(',', " ").replace('(', " ").replace(')', " ");
    let vals: Vec<i32> = cleaned.split_whitespace().filter_map(|t| t.parse::<i32>().ok()).collect();
    if vals.len() == 2 {
        Some((vals[0], vals[1]))
    } else {
        None
    }
}

fn extract_first_number(s: &str) -> Option<u64> {
    s.split_whitespace().find_map(|w| {
        let digits: String = w.chars().filter(|c| c.is_ascii_digit()).collect();
        digits.parse().ok()
    })
}

fn parse_seconds(s: &str) -> Option<f64> {
    let v: f64 = s.trim().split_whitespace().next()?.parse().ok()?;
    Some(v)
}

fn preview(s: &str) -> String {
    crate::paths::truncate_utf8(s, 32).to_string()
}

/// Classify normal questions so the local LLM can answer them conversationally without touching the PC.
pub fn looks_like_question(input: &str) -> bool {
    let s = input.trim().to_ascii_lowercase();
    let has_action_verb = [
        "open ", "launch ", "click ", "type ", "press ", "scroll ", "close ", "screenshot",
        "focus ", "switch to ", "minimize ", "maximize ",
    ]
    .iter()
    .any(|v| s.starts_with(v) || s.contains(&format!(" then {v}")));
    if has_action_verb {
        return false;
    }
    s.ends_with('?')
        || s.starts_with("what ")
        || s.starts_with("who ")
        || s.starts_with("why ")
        || s.starts_with("how ")
        || s.starts_with("can you explain")
        || s.starts_with("explain ")
        || s.starts_with("tell me ")
        || s.starts_with("give me ")
        || s.starts_with("write a ")
        || s.starts_with("compose ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_english_commands_parse_instantly() {
        let a = parse_instant("Open notepad").unwrap();
        assert_eq!(a, vec![Action::Open { target: "notepad".into() }]);

        assert!(parse_instant("Open chrome and search for rust tutorials on google").is_none());

        let steps = parse_instant("Please open notepad, then type 'hello world', then press ctrl+s")
            .expect("compound open/type/key should parse");
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0], Action::Open { target: "notepad".into() });
        assert_eq!(steps[2], Action::Key { combo: "ctrl+s".into() });

        assert_eq!(
            parse_instant("click at 450 320").unwrap(),
            vec![Action::Click { x: Some(450), y: Some(320), target: None, element_id: None, button: MouseButton::Left, count: 1 }]
        );
        assert_eq!(
            parse_instant("type born in Bangladesh").unwrap(),
            vec![Action::Type { text: "born in Bangladesh".into(), label: None }]
        );
        assert_eq!(
            parse_instant("type hello into the search box").unwrap(),
            vec![Action::Type { text: "hello".into(), label: Some("search box".into()) }]
        );
        assert_eq!(
            parse_instant("press volume up").unwrap(),
            vec![Action::Key { combo: "volumeup".into() }] // via direct_common_key or prefix normalize
        );
    }

    #[test]
    fn politeness_and_open_urls_work() {
        let a = parse_instant("Hey Freedive, can you open youtube?").or_else(|| parse_instant("Hey Freedive, can you open youtube")).unwrap();
        assert_eq!(a[0], Action::Open { target: "https://www.youtube.com".into() });
        assert!(parse_instant("can you open youtube").is_some());
    }

    #[test]
    fn bangla_commands_and_questions_classified() {
        assert_eq!(parse_instant("নোটপ্যাড খোলো").unwrap()[0], Action::Open { target: "notepad".into() });
        assert!(looks_like_question("What is the capital of France?"));
        assert!(!looks_like_question("Open notepad and type something"));
        assert!(parse_instant("write a poem about rain in October").is_none());
        assert!(looks_like_question("write a poem about rain"));
    }
}
