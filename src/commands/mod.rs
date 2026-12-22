pub mod executor;
pub mod instant;
pub mod matcher;

use crate::desktop::{parse_key_combo, MouseButton, ScrollDirection};
use crate::perception::geometry::{Rect, VirtualScreen};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Open {
        target: String,
    },
    Focus {
        window: String,
    },
    Close {
        window: Option<String>,
    },
    Click {
        x: Option<i32>,
        y: Option<i32>,
        target: Option<String>,
        element_id: Option<u32>,
        button: MouseButton,
        count: u32,
    },
    ClickText {
        text: String,
        occurrence: usize,
    },
    SetValue {
        label: String,
        text: String,
    },
    MoveMouse {
        x: i32,
        y: i32,
    },
    Drag {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
    },
    Scroll {
        direction: ScrollDirection,
        amount: i32,
    },
    Type {
        text: String,
        label: Option<String>,
    },
    Key {
        combo: String,
    },
    Shell {
        command: String,
    },
    Screenshot {
        path: Option<String>,
    },
    Overlay {
        text: String,
        target: Option<String>,
    },
    Speak {
        text: String,
    },
    Listen {
        prompt: Option<String>,
    },
    DescribeScreen {
        question: String,
    },
    ReadScreen,
    Wait {
        ms: u64,
    },
    Done {
        summary: String,
    },
}

impl Action {
    pub fn short_label(&self) -> String {
        match self {
            Self::Open { target } => format!("open {target}"),
            Self::Focus { window } => format!("focus '{window}'"),
            Self::Close { window } => match window {
                Some(w) => format!("close '{w}'"),
                None => "close active window".into(),
            },
            Self::Click { x, y, target, element_id, button, count } => {
                if let Some(id) = element_id {
                    format!("click control #{id}")
                } else if let Some(t) = target {
                    format!("{button:?} click '{}' ({count}x)", trunc(t, 36))
                } else {
                    format!("click ({},{}) {:?} {count}x", x.unwrap_or(0), y.unwrap_or(0), button)
                }
            }
            Self::ClickText { text, occurrence } => {
                if *occurrence > 1 {
                    format!("click '{text}' (#{occurrence})")
                } else {
                    format!("click '{text}'")
                }
            }
            Self::SetValue { label, text } => {
                if label.is_empty() {
                    format!("enter '{text}' into focused field")
                } else {
                    format!("set '{label}' to '{text}'")
                }
            }
            Self::MoveMouse { x, y } => format!("move mouse to ({x}, {y})"),
            Self::Drag { x1, y1, x2, y2 } => format!("drag ({x1},{y1}) -> ({x2},{y2})"),
            Self::Scroll { direction, amount } => format!("scroll {direction:?} {amount}"),
            Self::Type { text, label } => match label {
                Some(l) if !l.is_empty() => format!("type '{}' into '{l}'", trunc(text, 40)),
                _ => format!("type '{}'", trunc(text, 40)),
            },
            Self::Key { combo } => format!("press {combo}"),
            Self::Shell { command } => format!("shell: {}", trunc(command, 60)),
            Self::Screenshot { path } => match path {
                Some(p) => format!("screenshot -> {p}"),
                None => "screenshot".into(),
            },
            Self::Overlay { text, .. } => format!("overlay note '{text}'"),
            Self::Speak { text } => format!("say '{}'", trunc(text, 50)),
            Self::Listen { prompt } => match prompt {
                Some(p) => format!("listen (\"{}\")", trunc(p, 30)),
                None => "listen".into(),
            },
            Self::DescribeScreen { question } => format!("describe screen ({})", trunc(question, 40)),
            Self::ReadScreen => "read screen text".into(),
            Self::Wait { ms } => format!("wait {ms} ms"),
            Self::Done { summary } => format!("done ({})", trunc(summary, 50)),
        }
    }

    pub fn compact_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| format!("{{\"action\":\"unknown\"}}"))
    }
}

fn trunc(s: &str, max: usize) -> String {
    crate::paths::truncate_utf8(s, max).to_string()
}

/// Parse flexible JSON produced by a local LLM into a typed Action.
/// Accepts nested wrappers, common field aliases, pixel coords or normalized 0..1000 coords.
pub fn action_from_value(v: &Value, vs: VirtualScreen) -> anyhow::Result<Action> {
    // Strings like "open notepad" can come straight from small models.
    if let Some(s) = v.as_str() {
        return instant::parse_single_instant(s)
            .map(|(a, _)| a)
            .ok_or_else(|| anyhow::anyhow!("Action must be an object, got string '{s}'"));
    }

    let obj = v
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("Expected JSON object for action"))?;

    // Nested {"action": {...}} wrapper.
    if let Some(inner) = obj.get("action").filter(|x| x.is_object()) {
        return action_from_value(inner, vs);
    }

    // Resolve the action type word.
    let kind_raw = str_at(obj, &["type", "action", "cmd", "command_type", "tool", "kind"])
        .or_else(|| {
            // {"click_text": "Save"} single-key shorthand
            if obj.len() == 1 {
                obj.keys().next().cloned()
            } else {
                None
            }
        })
        .unwrap_or_default();
    let kind_norm: String = kind_raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_");

    // Single-key shorthand {"open": "notepad"} needs the value from that key as default.
    let inner_val = if obj.len() == 1 {
        obj.values().next().cloned().unwrap_or(Value::Null)
    } else if obj.get("value").is_some() && matches!(kind_norm.as_str(), "open" | "launch") {
        obj.get("value").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };

    let open_target = || -> Option<String> {
        str_at(obj, &["target", "app", "program", "url", "name", "window", "path"])
            .or_else(|| {
                obj.get("value")
                    .or_else(|| obj.get("text"))
                    .and_then(|x| x.as_str())
                    .map(str::to_string)
            })
            .or_else(|| inner_val.as_str().map(str::to_string))
    };

    match kind_norm.as_str() {
        "open" | "launch" | "start" | "open_app" | "openapp" | "run_app" | "start_app" => {
            Ok(Action::Open {
                target: open_target().ok_or_else(|| anyhow::anyhow!("open requires target"))?,
            })
        }
        "focus" | "focus_window" | "switch_window" | "switch" | "bring_to_front" => Ok(Action::Focus {
            window: str_at(obj, &["window", "target", "title", "app", "name"])
                .or_else(|| inner_val.as_str().map(str::to_string))
                .ok_or_else(|| anyhow::anyhow!("focus requires a window title or app name"))?,
        }),
        "close" | "close_window" | "close_app" => Ok(Action::Close {
            window: str_at(obj, &["window", "target", "title", "name"]).or_else(|| inner_val.as_str().map(str::to_string)),
        }),
        "click" | "mouse_click" | "left_click" | "double_click" | "doubleclick" | "right_click" | "rightclick" => {
            let mut count = match kind_norm.as_str() {
                "double_click" | "doubleclick" => 2,
                _ => u64_field(obj, &["count", "times", "clicks"]).unwrap_or(1) as u32,
            };
            if obj.get("double").and_then(|b| b.as_bool()).unwrap_or(false) {
                count = 2;
            }
            let mut button = parse_button(obj);
            if matches!(kind_norm.as_str(), "right_click" | "rightclick") {
                button = MouseButton::Right;
            }
            let (x, y) = coords_xy(obj, vs);
            let element_id = u64_field(obj, &["element_id", "elementid", "ui_id", "id"])
                .map(|n| n as u32)
                .or_else(|| str_at(obj, &["element_id", "id"]).and_then(|s| s.parse::<u32>().ok()));
            let target = target_label(obj);
            Ok(Action::Click { x, y, target, element_id, button, count })
        }
        "click_text" | "click_label" | "click_on" | "press_text" | "tap" => Ok(Action::ClickText {
            text: str_at(obj, &["text", "target", "label", "button_text", "name", "value"])
                .or_else(|| inner_val.as_str().map(str::to_string))
                .ok_or_else(|| anyhow::anyhow!("click_text requires text"))?,
            occurrence: u64_field(obj, &["occurrence", "index"]).unwrap_or(1).max(1) as usize,
        }),
        "set_value" | "set" | "fill" | "fill_field" | "set_text" => Ok(Action::SetValue {
            label: str_at(obj, &["label", "field", "into", "name", "target", "element", "in"])
                .unwrap_or_default(),
            text: str_at(obj, &["text", "value", "content"])
                .or_else(|| inner_val.as_str().map(str::to_string))
                .ok_or_else(|| anyhow::anyhow!("set_value requires text"))?,
        }),
        "move" | "move_mouse" | "mouse_move" => {
            let (x, y) = coords_xy(obj, vs);
            Ok(Action::MoveMouse {
                x: x.ok_or_else(|| anyhow::anyhow!("move needs x"))?,
                y: y.ok_or_else(|| anyhow::anyhow!("move needs y"))?,
            })
        }
        "drag" | "drag_mouse" | "drag_to" => {
            if let (Some(from), Some(to)) = (
                obj.get("from").and_then(|v| pair_from_value(v, vs)),
                obj.get("to").and_then(|v| pair_from_value(v, vs)),
            ) {
                return Ok(Action::Drag { x1: from.0, y1: from.1, x2: to.0, y2: to.1 });
            }
            Ok(Action::Drag {
                x1: i32_field(obj, &["x1", "start_x"]).unwrap_or(0),
                y1: i32_field(obj, &["y1", "start_y"]).unwrap_or(0),
                x2: i32_field(obj, &["x2", "end_x", "tx"]).unwrap_or(0),
                y2: i32_field(obj, &["y2", "end_y", "ty"]).unwrap_or(0),
            })
        }
        "scroll" => {
            let dir_s = str_at(obj, &["direction", "dir", "to"]).unwrap_or_else(|| "down".into());
            let direction: ScrollDirection = dir_s.parse().unwrap_or(ScrollDirection::Down);
            let amount = i32_field(obj, &["amount", "times", "clicks", "lines", "count"]).unwrap_or(3).abs().clamp(1, 50);
            Ok(Action::Scroll { direction, amount })
        }
        "type" | "type_text" | "write" | "input" | "enter_text" | "input_text" => {
            Ok(Action::Type {
                text: str_at(obj, &["text", "content", "string", "input", "message"])
                    .or_else(|| obj.get("value").and_then(|v| v.as_str()).map(str::to_string))
                    .or_else(|| inner_val.as_str().map(str::to_string))
                    .ok_or_else(|| anyhow::anyhow!("type requires text"))?,
                label: str_at(obj, &["into", "field", "label", "box", "in", "where"]),
            })
        }
        "key" | "press" | "press_key" | "hotkey" | "shortcut" | "send_keys" | "keys" => {
            let combo = obj
                .get("keys")
                .and_then(|k| k.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("+"))
                .or_else(|| {
                    str_at(obj, &["combo", "keys", "shortcut", "press", "hotkey"])
                })
                .or_else(|| {
                    // {"type":"key","key":"ctrl+s"} — ensure not clashing with type word
                    obj.get("key").and_then(|x| x.as_str()).map(str::to_string)
                })
                .or_else(|| obj.get("text").and_then(|x| x.as_str()).map(str::to_string))
                .or_else(|| inner_val.as_str().map(str::to_string))
                .ok_or_else(|| anyhow::anyhow!("key requires combo like 'ctrl+s' or 'enter'"))?;
            let _ = parse_key_combo(&combo)?;
            Ok(Action::Key { combo })
        }
        "shell" | "run_command" | "command_prompt" | "powershell" | "run_shell" => {
            Ok(Action::Shell {
                command: str_at(obj, &["command", "cmd", "script", "line", "text"])
                    .or_else(|| inner_val.as_str().map(str::to_string))
                    .ok_or_else(|| anyhow::anyhow!("shell requires command string"))?,
            })
        }
        "screenshot" | "capture" | "capture_screen" | "take_screenshot" => Ok(Action::Screenshot {
            path: str_at(obj, &["path", "file", "save_to", "filename"]),
        }),
        "overlay" | "annotate" | "show_overlay" | "point_at" | "explain" => Ok(Action::Overlay {
            text: str_at(obj, &["text", "label", "message", "note", "caption"]).unwrap_or_default(),
            target: str_at(obj, &["target", "point_to", "element"]),
        }),
        "speak" | "say" | "tts" => Ok(Action::Speak {
            text: str_at(obj, &["text", "message", "say"])
                .or_else(|| inner_val.as_str().map(str::to_string))
                .ok_or_else(|| anyhow::anyhow!("speak requires text"))?,
        }),
        "listen" | "mic" | "voice_input" | "listen_once" => Ok(Action::Listen {
            prompt: str_at(obj, &["prompt", "question"]),
        }),
        "describe" | "describe_screen" | "vision" | "look" => Ok(Action::DescribeScreen {
            question: str_at(obj, &["question", "prompt"])
                .or_else(|| inner_val.as_str().map(str::to_string))
                .unwrap_or_else(|| "Describe what is on this computer screen briefly.".into()),
        }),
        "read" | "read_screen" | "read_text" | "ocr" | "read_screen_text" => Ok(Action::ReadScreen),
        "wait" | "sleep" | "pause" => {
            let ms = u64_field(obj, &["ms", "duration_ms", "milliseconds"])
                .or_else(|| obj.get("seconds").and_then(|s| s.as_f64()).map(|s| (s * 1000.0) as u64))
                .or_else(|| obj.get("duration").and_then(|s| s.as_u64()))
                .unwrap_or(800)
                .clamp(10, 15_000);
            Ok(Action::Wait { ms })
        }
        "done" | "finish" | "complete" | "finished" | "success" => Ok(Action::Done {
            summary: str_at(obj, &["summary", "result", "message", "answer", "text"])
                .or_else(|| inner_val.as_str().map(str::to_string))
                .unwrap_or_else(|| "Task complete.".into()),
        }),
        "answer" | "reply" => Ok(Action::Done {
            summary: str_at(obj, &["text", "answer", "message", "summary", "result"])
                .or_else(|| inner_val.as_str().map(str::to_string))
                .unwrap_or_default(),
        }),
        "cannot_do" | "cannot" | "impossible" | "fail" => Ok(Action::Done {
            summary: str_at(obj, &["reason", "summary", "message", "text"])
                .unwrap_or_else(|| "I can't complete that with the current screen.".into()),
        }),
        "" => {
            // Maybe it's an action list or done payload {"summary": "..."}:
            if obj.contains_key("summary") {
                return Ok(Action::Done {
                    summary: str_at(obj, &["summary"]).unwrap_or_default(),
                });
            }
            Err(anyhow::anyhow!("Missing 'type' or 'action' field in action object"))
        }
        other => Err(anyhow::anyhow!("Unknown action type '{other}'")),
    }
}

fn str_at(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            if let Some(s) = v.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

fn u64_field(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<u64> {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            if let Some(n) = v.as_u64() {
                return Some(n);
            }
            if let Some(n) = v.as_f64() {
                if n >= 0.0 {
                    return Some(n as u64);
                }
            }
            if let Some(s) = v.as_str() {
                if let Ok(n) = s.trim().parse::<u64>() {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn i32_field(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<i32> {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            if let Some(n) = v.as_i64() {
                return Some(n.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
            }
            if let Some(n) = v.as_f64() {
                return Some(n.round().clamp(i32::MIN as i32 as f64, i32::MAX as f64) as i32);
            }
            if let Some(s) = v.as_str() {
                if let Ok(n) = s.trim().parse::<f64>() {
                    return Some(n.round() as i32);
                }
            }
        }
    }
    None
}

fn coords_xy(obj: &serde_json::Map<String, Value>, vs: VirtualScreen) -> (Option<i32>, Option<i32>) {
    // Explicit normalized nx/ny (0..1000) or normalized coords flag.
    let nx = i32_field(obj, &["nx", "norm_x"]);
    let ny = i32_field(obj, &["ny", "norm_y"]);
    if let (Some(nx), Some(ny)) = (nx, ny) {
        let (x, y) = vs.from_norm_1000(nx as f64, ny as f64);
        return (Some(x), Some(y));
    }
    if obj.get("normalized").and_then(|b| b.as_bool()).unwrap_or(false) {
        if let (Some(x), Some(y)) = (i32_field(obj, &["x"]), i32_field(obj, &["y"])) {
            let (px, py) = vs.from_norm_1000(x as f64, y as f64);
            return (Some(px), Some(py));
        }
    }
    // point / coords arrays: [x, y] or {x:.., y:..}
    for k in ["point", "coords", "position", "at"] {
        if let Some(p) = obj.get(k).and_then(|v| pair_from_value(v, vs)) {
            return (Some(p.0), Some(p.1));
        }
    }
    (i32_field(obj, &["x"]), i32_field(obj, &["y"]))
}

fn pair_from_value(v: &Value, vs: VirtualScreen) -> Option<(i32, i32)> {
    if let Some(arr) = v.as_array() {
        if arr.len() >= 2 {
            let x = arr[0].as_f64()? as i32;
            let y = arr[1].as_f64()? as i32;
            return Some((x, y));
        }
    }
    if let Some(m) = v.as_object() {
        let x = m.get("x")?.as_f64()? as i32;
        let y = m.get("y")?.as_f64()? as i32;
        if m.get("normalized").and_then(|b| b.as_bool()).unwrap_or(false) {
            return Some(vs.from_norm_1000(x as f64, y as f64));
        }
        return Some((x, y));
    }
    None
}

fn parse_button(obj: &serde_json::Map<String, Value>) -> MouseButton {
    if let Some(s) = obj.get("button").and_then(|b| b.as_str()) {
        if let Ok(mb) = s.parse::<MouseButton>() {
            return mb;
        }
    }
    if let Some(s) = obj.get("mouse_button").and_then(|b| b.as_str()) {
        if let Ok(mb) = s.parse::<MouseButton>() {
            return mb;
        }
    }
    MouseButton::Left
}

fn target_label(obj: &serde_json::Map<String, Value>) -> Option<String> {
    let mut s = str_at(obj, &["target", "label", "element_text", "name"]);
    if s.is_none() {
        if let Some(b) = obj.get("button").and_then(|x| x.as_str()) {
            if !matches!(b.to_ascii_lowercase().as_str(), "left" | "right" | "middle" | "l" | "r" | "m") {
                s = Some(b.to_string());
            }
        }
    }
    s
}

pub fn rect_center(r: Rect) -> (i32, i32) {
    r.center()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vs() -> VirtualScreen {
        VirtualScreen::new(-1920, 0, 5760, 1440)
    }

    #[test]
    fn normalizes_many_model_json_shapes() {
        let vs = vs();
        assert_eq!(
            action_from_value(&json!({"type": "open", "app": "chrome"}), vs).unwrap(),
            Action::Open { target: "chrome".into() }
        );
        assert_eq!(
            action_from_value(&json!({"action": "click_text", "text": "Save"}), vs).unwrap(),
            Action::ClickText { text: "Save".into(), occurrence: 1 }
        );
        assert_eq!(
            action_from_value(&json!({"open": "notepad"}), vs).unwrap(),
            Action::Open { target: "notepad".into() }
        );
        assert_eq!(
            action_from_value(&json!({"type": "type_text", "text": "Hello", "into": "Search"}), vs).unwrap(),
            Action::Type { text: "Hello".into(), label: Some("Search".into()) }
        );
        assert_eq!(
            action_from_value(&json!({"type": "double_click", "x": 100, "y": 200}), vs).unwrap(),
            Action::Click { x: Some(100), y: Some(200), target: None, element_id: None, button: MouseButton::Left, count: 2 }
        );
        // Negative virtual monitor coordinates via nx/ny 0..1000:
        match action_from_value(&json!({"type": "click", "nx": 0, "ny": 500}), vs).unwrap() {
            Action::Click { x: Some(x), y: Some(y), .. } => {
                assert_eq!(x, -1920);
                assert!(y > 700 && y < 740);
            }
            other => panic!("expected click, got {other:?}"),
        }
        assert_eq!(
            action_from_value(&json!({"type": "hotkey", "keys": ["ctrl", "s"]}), vs).unwrap(),
            Action::Key { combo: "ctrl+s".into() }
        );
        assert!(action_from_value(&json!({"type": "fly_to_moon"}), vs).is_err());
    }
}
