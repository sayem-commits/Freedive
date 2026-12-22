use crate::perception::geometry::{Rect, VirtualScreen};
use crate::perception::{OcrLine, UiElement};

/// Find the best UIA element matching a natural-language target like "Save", "Search box", "Submit button".
pub fn find_element<'a>(
    elements: &'a [UiElement],
    query: &str,
    screen: VirtualScreen,
) -> Option<&'a UiElement> {
    let q = normalize_query(query);
    if q.is_empty() {
        return None;
    }
    let role_hint = infer_role_hint(&q);
    let screen_area = (screen.width as i64).saturating_mul(screen.height as i64).max(1);

    let mut best: Option<(i64, usize)> = None;
    for (idx, el) in elements.iter().enumerate() {
        if el.rect.is_empty() {
            continue;
        }
        let name_n = normalize_basic(&el.name);
        let auto_n = normalize_basic(&el.automation_id);
        if name_n.is_empty() && auto_n.is_empty() {
            continue;
        }

        let mut score = 0i64;
        if name_n == q {
            score += 1000;
        } else if !name_n.is_empty() && (name_n.starts_with(&format!("{q} ")) || name_n.ends_with(&format!(" {q}"))) {
            score += 560;
        } else if !name_n.is_empty() && name_n.starts_with(&q) {
            score += 620;
        } else if contains_word(&name_n, &q) {
            score += 520;
        } else if name_n.contains(&q) {
            score += 360;
        }

        if !auto_n.is_empty() {
            if auto_n == q {
                score += 780;
            } else if auto_n.contains(&q) {
                score += 260;
            }
        }

        // Partial word matches: count significant query words present in element name.
        let qwords: Vec<&str> = q
            .split_whitespace()
            .filter(|w| w.len() >= 2 && !ROLE_WORDS.contains(w))
            .collect();
        if !qwords.is_empty() && score < 350 {
            let matched = qwords.iter().filter(|w| name_n.contains(**w)).count();
            if matched == qwords.len() {
                score += 420;
            } else if matched > 0 {
                score += (matched as i64) * 95;
            }
        }

        if score < 150 {
            continue;
        }

        if let Some(role) = role_hint {
            if el.role == role {
                score += 130;
            } else if role == "edit" && matches!(el.role.as_str(), "button" | "text") {
                score -= 110;
            }
        }

        if el.enabled {
            score += 30;
        } else {
            score -= 120;
        }
        if el.focused {
            score += 25;
        }
        if matches!(el.role.as_str(), "button" | "edit" | "menu_item" | "hyperlink" | "tab_item" | "combo_box" | "check_box" | "list_item") {
            score += 40;
        }
        // Avoid clicking giant fullscreen containers when a smaller specific control matched.
        if el.rect.area() > screen_area / 3 {
            score -= 350;
        }

        if best.map(|(b, _)| score > b).unwrap_or(true) {
            best = Some((score, idx));
        }
    }

    best.filter(|(s, _)| *s >= 280).map(|(_, i)| &elements[i])
}

fn normalize_basic(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_query(q: &str) -> String {
    let mut n = normalize_basic(q.trim().trim_matches(|c: char| c == '"' || c == '\''));
    for suffix in [" button", " icon", " link", " tab", " item"] {
        if n.ends_with(suffix) && n.len() > suffix.len() + 2 {
            n = n[..n.len() - suffix.len()].trim().to_string();
            break;
        }
    }
    n
}

const ROLE_WORDS: &[&str] = &["button", "the", "box", "field", "link", "menu", "icon", "tab", "button"];

fn infer_role_hint(q: &str) -> Option<&'static str> {
    for word in q.split_whitespace() {
        match word {
            "button" => return Some("button"),
            "field" | "box" | "input" => return Some("edit"),
            "tab" => return Some("tab_item"),
            "menu" => return Some("menu_item"),
            _ => {}
        }
    }
    None
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    haystack
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .any(|w| w == needle)
        || haystack.split(" ").any(|w| w == needle)
}

/// Find matching OCR line or word-group rectangles (supports multi-word phrases and 1-based occurrence).
pub fn find_ocr(ocr: &[OcrLine], query: &str, occurrence: usize) -> Option<(Rect, String)> {
    let q = normalize_basic(query.trim().trim_matches(|c: char| c == '"' || c == '\''));
    if q.is_empty() {
        return None;
    }
    let qwords: Vec<&str> = q.split_whitespace().collect();
    let mut hits: Vec<(Rect, String)> = Vec::new();

    for line in ocr {
        let ln = normalize_basic(&line.text);
        let line_matches = ln == q || ln.contains(&q);
        if line_matches {
            // If the line has more text than the query and word boxes exist, try to isolate the matching words.
            if ln != q && !line.words.is_empty() && qwords.len() < line.words.len() {
                if let Some(r) = sub_words_union(line, &qwords) {
                    hits.push((r, line.text.clone()));
                    continue;
                }
            }
            hits.push((line.rect, line.text.clone()));
            continue;
        }
        if let Some(r) = sub_words_union(line, &qwords) {
            hits.push((r, line.text.clone()));
        }
    }

    let idx = occurrence.max(1) - 1;
    hits.into_iter().nth(idx)
}

fn sub_words_union(line: &OcrLine, qwords: &[&str]) -> Option<Rect> {
    let word_texts: Vec<String> = line.words.iter().map(|w| normalize_basic(&w.text)).collect();
    for start in 0..word_texts.len() {
        if start + qwords.len() > word_texts.len() {
            break;
        }
        let matches_all = qwords
            .iter()
            .enumerate()
            .all(|(offset, qw)| word_texts[start + offset].contains(qw) || *qw == word_texts[start + offset]);
        if matches_all {
            let mut r = line.words[start].rect;
            for w in &line.words[start + 1..start + qwords.len()] {
                r = union_rect(r, w.rect);
            }
            return Some(r);
        }
    }
    // Fallback for lines without accurate per-word boxes: only return whole line when phrase is found.
    let norm = normalize_basic(&line.text);
    if norm.contains(&qwords.join(" ")) {
        return Some(line.rect);
    }
    None
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let x1 = a.x.min(b.x);
    let y1 = a.y.min(b.y);
    let r = a.right().max(b.right());
    let bot = a.bottom().max(b.bottom());
    Rect::new(x1, y1, r - x1, bot - y1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perception::OcrWord;

    fn el(id: u32, name: &str, role: &str, rect: Rect) -> UiElement {
        UiElement {
            id,
            name: name.into(),
            automation_id: String::new(),
            role: role.into(),
            rect,
            enabled: true,
            focused: false,
            patterns: vec![],
        }
    }

    #[test]
    fn prefers_matching_button_over_fullscreen_container() {
        let screen = VirtualScreen::new(0, 0, 1920, 1080);
        let els = vec![
            el(1, "Save", "window", Rect::new(0, 0, 1920, 1080)),
            el(2, "Save As", "button", Rect::new(200, 100, 120, 40)),
            el(3, "Save", "button", Rect::new(500, 100, 80, 40)),
        ];
        assert_eq!(find_element(&els, "Save", screen).unwrap().id, 3);
        assert_eq!(find_element(&els, "Save As", screen).unwrap().id, 2);
    }

    #[test]
    fn clicks_matching_ocr_subwords_not_whole_menubar() {
        let line = OcrLine {
            text: "File Edit View Help".into(),
            rect: Rect::new(0, 0, 400, 30),
            words: vec![
                OcrWord { text: "File".into(), rect: Rect::new(0, 0, 60, 30) },
                OcrWord { text: "Edit".into(), rect: Rect::new(80, 0, 60, 30) },
                OcrWord { text: "View".into(), rect: Rect::new(160, 0, 60, 30) },
                OcrWord { text: "Help".into(), rect: Rect::new(240, 0, 60, 30) },
            ],
        };
        let (r, _) = find_ocr(&[line], "Edit", 1).unwrap();
        assert_eq!(r.center(), (110, 15));
    }
}
