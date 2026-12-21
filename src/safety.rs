use serde::{Deserialize, Serialize};

use crate::commands::Action;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PolicyDecision {
    Allow,
    RequireConfirmation { reason: String },
    Deny { reason: String },
}

/// Checks a proposed action against explicit user-protection rules.
/// Normal everyday actions (opening apps, focusing, typing into notes, saving local files)
/// are allowed immediately; irreversible or externally-visible side effects require a pause.
pub struct SafetyPolicy {
    pub require_confirmation: bool,
}

impl SafetyPolicy {
    pub fn new(require_confirmation: bool) -> Self {
        Self { require_confirmation }
    }

    pub fn check(&self, action: &Action) -> PolicyDecision {
        match action {
            Action::Shell { command } => {
                if contains_destructive_command(command) {
                    return PolicyDecision::RequireConfirmation {
                        reason: format!("Run a shell command that can delete data or modify the system: {command}"),
                    };
                }
                if !self.require_confirmation {
                    return PolicyDecision::Allow;
                }
                PolicyDecision::RequireConfirmation {
                    reason: format!("Run terminal shell command: {command}"),
                }
            }
            Action::Key { combo } => {
                if combo_mentions_shift_delete(combo) {
                    return self.confirm("Permanently delete files with Shift+Delete (bypasses the Recycle Bin)");
                }
                PolicyDecision::Allow
            }
            Action::Click { target, .. } => {
                if let Some(t) = target.as_deref() {
                    return self.check_label(t);
                }
                PolicyDecision::Allow
            }
            Action::ClickText { text, .. } => self.check_label(text),
            Action::SetValue { label, .. } => {
                if label.to_ascii_lowercase().contains("permanently delete") {
                    return self.confirm(&format!("Change value of '{label}'"));
                }
                PolicyDecision::Allow
            }
            _ => PolicyDecision::Allow,
        }
    }

    fn check_label(&self, t: &str) -> PolicyDecision {
        let tl = t.to_ascii_lowercase();
        if is_purchase_label(&tl) {
            return self.confirm(&format!("Confirm a purchase, checkout or payment ('{t}')"));
        }
        if is_send_label(&tl) {
            return self.confirm(&format!("Send or publish a message publicly ('{t}')"));
        }
        if tl.contains("delete permanently")
            || tl.contains("permanently delete")
            || tl == "empty recycle bin"
            || tl == "format"
        {
            return self.confirm(&format!("Permanently delete files using '{t}'"));
        }
        PolicyDecision::Allow
    }

    fn confirm(&self, reason: &str) -> PolicyDecision {
        if self.require_confirmation {
            PolicyDecision::RequireConfirmation {
                reason: reason.to_string(),
            }
        } else {
            PolicyDecision::Allow
        }
    }
}

fn combo_mentions_shift_delete(combo: &str) -> bool {
    let parts: Vec<String> = combo
        .split('+')
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    parts.iter().any(|s| *s == "shift" || *s == "shft")
        && parts
            .iter()
            .any(|s| *s == "delete" || *s == "del")
}

fn is_send_label(t: &str) -> bool {
    let exact = [
        "send", "send now", "send message", "send email", "send reply", "post", "post now", "publish",
        "publish post", "tweet", "tweet now", "reply", "send reply", "share post",
    ];
    let trimmed = t.trim_matches(|c: char| !c.is_alphanumeric());
    exact.contains(&trimmed)
        || trimmed == "submit payment"
        || (trimmed.starts_with("send ") && trimmed.len() < 28 && !trimmed.contains("file"))
}

fn is_purchase_label(t: &str) -> bool {
    let markers = [
        "buy now",
        "place order",
        "pay now",
        "purchase",
        "checkout",
        "check out",
        "complete purchase",
        "confirm order",
        "confirm payment",
        "subscribe now",
        "pay with",
        "place your order",
        "order now",
        "add payment",
    ];
    markers.iter().any(|m| t.contains(m))
}

fn contains_destructive_command(cmd: &str) -> bool {
    let c = cmd.to_ascii_lowercase();
    [
        "del /", "del ", "erase ", "rd /s", "rmdir /s", "remove-item", "format ", "format-volume",
        "clear-disk", "diskpart", "cipher /w", "remove-item", "rm -rf", "rm -fr", "rm -r",
        "takeown", "icacls", "reg delete", "regedit", "bcdedit", "shutdown ", "shutdown.exe", "reboot",
    ]
    .iter()
    .any(|m| c.contains(m))
}

/// Parse a yes/no answer. `None` means the user gave something ambiguous and should be asked again.
pub fn parse_confirmation_answer(input: &str) -> Option<bool> {
    let s = input.trim().to_ascii_lowercase();
    match s.as_str() {
        "y" | "yes" | "ok" | "okay" | "sure" | "approve" | "allow" | "confirm" | "go ahead" | "do it"
        | "yes send" | "ha" | "ji" | "হ্যাঁ" | "হ্যা" => Some(true),
        "n" | "no" | "nope" | "cancel" | "stop" | "dont" | "don't" | "abort" | "never" | "no don't"
        | "না" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{MouseButton, ScrollDirection};

    fn policy() -> SafetyPolicy {
        SafetyPolicy::new(true)
    }

    #[test]
    fn ordinary_pc_actions_run_without_nagging() {
        for a in [
            Action::Open { target: "notepad".into() },
            Action::Click { x: Some(100), y: Some(200), target: Some("Notepad icon".into()), element_id: None, button: MouseButton::Left, count: 1 },
            Action::Type { text: "Shopping list\n- Milk".into(), label: None },
            Action::Key { combo: "ctrl+s".into() },
            Action::Scroll { direction: ScrollDirection::Down, amount: 3 },
        ] {
            assert_eq!(policy().check(&a), PolicyDecision::Allow, "{a:?}");
        }
    }

    #[test]
    fn risky_side_effects_pause_for_confirmation() {
        let cases = [
            Action::Key { combo: "shift+delete".into() },
            Action::Key { combo: "SHIFT + DEL".into() },
            Action::Shell { command: "Remove-Item C:\\Users\\me\\notes.txt".into() },
            Action::Shell { command: "rm -rf /tmp/x".into() },
            Action::Click { x: None, y: None, target: Some("Send".into()), element_id: None, button: MouseButton::Left, count: 1 },
            Action::ClickText { text: "Buy now".into(), occurrence: 1 },
        ];
        for a in &cases {
            assert!(
                matches!(policy().check(a), PolicyDecision::RequireConfirmation { .. }),
                "expected confirmation for {a:?}"
            );
        }
        // Disabling confirmations in config explicitly allows the action.
        assert_eq!(SafetyPolicy::new(false).check(&cases[0]), PolicyDecision::Allow);
        // Plain "Save" is not a send/purchase action.
        let save = Action::ClickText { text: "Save".into(), occurrence: 1 };
        assert_eq!(policy().check(&save), PolicyDecision::Allow);
    }

    #[test]
    fn yes_no_answers_parsed_in_english_and_bangla() {
        assert_eq!(parse_confirmation_answer(" yes "), Some(true));
        assert_eq!(parse_confirmation_answer("না"), Some(false));
        assert_eq!(parse_confirmation_answer("hmm"), None);
    }
}
