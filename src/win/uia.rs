//! Windows UI Automation (`uiautomationcore.dll`) control discovery, invoke and value setting.
//! Uses `ControlView` / `TrueCondition` walker without `VARIANT` property conditions.

use std::cell::RefCell;
use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use windows::core::{BSTR, Interface, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, IUIAutomationTreeWalker,
    IUIAutomationValuePattern, UIA_ExpandCollapsePatternId, UIA_InvokePatternId,
    UIA_SelectionItemPatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

use crate::perception::geometry::Rect;
use crate::perception::{clean_label, UiElement};

struct UiaThread {
    automation: IUIAutomation,
    walker: IUIAutomationTreeWalker,
    elements: HashMap<u32, IUIAutomationElement>,
}

thread_local! {
    static UIA_CTX: RefCell<Option<UiaThread>> = const { RefCell::new(None) };
}

fn with_uia<R>(f: impl FnOnce(&mut UiaThread) -> Result<R>) -> Result<R> {
    UIA_CTX.with(|cell| {
        // Ensure COM is initialized in this thread.
        unsafe {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if cell.borrow().is_none() {
            let automation: IUIAutomation = unsafe {
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            }
            .context("Create IUIAutomation (CUIAutomation) COM object")?;
            let walker = unsafe { automation.ControlViewWalker() }
                .or_else(|_| unsafe {
                    let cond = automation.CreateTrueCondition()?;
                    automation.CreateTreeWalker(&cond)
                })
                .context("Create UIA ControlView tree walker")?;
            *cell.borrow_mut() = Some(UiaThread {
                automation,
                walker,
                elements: HashMap::new(),
            });
        }
        let mut guard = cell.borrow_mut();
        f(guard.as_mut().unwrap())
    })
}

pub fn control_type_role(ct: i32) -> &'static str {
    match ct {
        50000 => "button",
        50001 => "calendar",
        50002 => "check_box",
        50003 => "combo_box",
        50004 => "edit",
        50005 => "hyperlink",
        50006 => "image",
        50007 => "list_item",
        50008 => "list",
        50009 => "menu",
        50010 => "menu_bar",
        50011 => "menu_item",
        50012 => "progress_bar",
        50013 => "radio_button",
        50014 => "scroll_bar",
        50015 => "slider",
        50016 => "spinner",
        50017 => "status_bar",
        50018 => "tab",
        50019 => "tab_item",
        50020 => "text",
        50021 => "tool_bar",
        50023 => "tree",
        50024 => "tree_item",
        50028 => "data_grid",
        50029 => "data_item",
        50030 => "document",
        50031 => "split_button",
        50032 => "window",
        50033 => "pane",
        50026 => "group",
        _ => "custom",
    }
}

fn element_rect(el: &IUIAutomationElement) -> Option<Rect> {
    let r = unsafe { el.CurrentBoundingRectangle() }.ok()?;
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 0 || h <= 0 || w > 200_000 || h > 200_000 {
        return None;
    }
    Some(Rect::new(r.left, r.top, w, h))
}

fn patterns_for(el: &IUIAutomationElement, role: &str) -> Vec<String> {
    let mut pats = Vec::new();
    unsafe {
        if el.GetCurrentPattern(UIA_InvokePatternId).is_ok() {
            pats.push("invoke".to_string());
        }
        if el.GetCurrentPattern(UIA_ValuePatternId).is_ok() {
            pats.push("set_value".to_string());
        }
        if el.GetCurrentPattern(UIA_SelectionItemPatternId).is_ok() {
            pats.push("select".to_string());
        }
        if el.GetCurrentPattern(UIA_ExpandCollapsePatternId).is_ok() {
            pats.push("expand".to_string());
        }
    }
    if pats.is_empty() && matches!(role, "button" | "menu_item" | "hyperlink" | "tab_item" | "list_item" | "check_box") {
        pats.push("click".to_string());
    }
    pats
}

fn walk_into(
    walker: &IUIAutomationTreeWalker,
    parent: &IUIAutomationElement,
    depth: usize,
    max_depth: usize,
    budget: &mut usize,
    next_id: &mut u32,
    out: &mut Vec<UiElement>,
    map: &mut HashMap<u32, IUIAutomationElement>,
) {
    if depth > max_depth || *budget == 0 {
        return;
    }
    let mut child = unsafe { walker.GetFirstChildElement(parent) }.ok();
    let mut visited_siblings = 0;
    while let Some(el) = child.take() {
        if *budget == 0 || visited_siblings >= 250 {
            break;
        }
        visited_siblings += 1;

        let next_sibling = unsafe { walker.GetNextSiblingElement(&el) }.ok();

        let offscreen = unsafe { el.CurrentIsOffscreen() }.map(|b| b.as_bool()).unwrap_or(false);
        if !offscreen {
            if let Some(rect) = element_rect(&el) {
                let ct = unsafe { el.CurrentControlType() }.map(|c| c.0).unwrap_or(0);
                let role = control_type_role(ct).to_string();
                let name: String = unsafe { el.CurrentName() }.map(|s| s.to_string()).unwrap_or_default();
                let automation_id: String = unsafe { el.CurrentAutomationId() }.map(|s| s.to_string()).unwrap_or_default();

                let interactive_or_text = matches!(
                    role.as_str(),
                    "button" | "edit" | "menu_item" | "hyperlink" | "check_box" | "combo_box" | "list_item"
                        | "tab_item" | "slider" | "split_button" | "radio_button" | "text" | "tree_item"
                        | "data_item" | "document" | "menu_bar" | "tool_bar"
                );
                if !name.trim().is_empty() || !automation_id.is_empty() || interactive_or_text {
                    let id = *next_id;
                    *next_id += 1;
                    *budget -= 1;
                    let enabled = unsafe { el.CurrentIsEnabled() }.map(|b| b.as_bool()).unwrap_or(true);
                    let focused = unsafe { el.CurrentHasKeyboardFocus() }.map(|b| b.as_bool()).unwrap_or(false);
                    let patterns = patterns_for(&el, &role);
                    map.insert(id, el.clone());
                    out.push(UiElement {
                        id,
                        name: clean_label(&name, 120),
                        automation_id: clean_label(&automation_id, 60),
                        role,
                        rect,
                        enabled,
                        focused,
                        patterns,
                    });
                    walk_into(walker, &el, depth + 1, max_depth, budget, next_id, out, map);
                } else {
                    walk_into(walker, &el, depth + 1, max_depth, budget, next_id, out, map);
                }
            } else {
                walk_into(walker, &el, depth + 1, max_depth, budget, next_id, out, map);
            }
        }
        child = next_sibling;
    }
}

/// Snapshot interactive UI elements from the foreground window plus the Windows taskbar (and desktop icons).
pub fn list_uia_elements() -> Result<Vec<UiElement>> {
    with_uia(|ctx| {
        let mut out = Vec::new();
        let mut map = HashMap::new();
        let mut budget = 380;
        let mut next_id = 1u32;

        let fg = super::input::foreground_hwnd();
        if !fg.0.is_null() {
            if let Ok(root) = unsafe { ctx.automation.ElementFromHandle(fg) } {
                walk_into(&ctx.walker, &root, 0, 12, &mut budget, &mut next_id, &mut out, &mut map);
            }
        }

        // Include taskbar controls so 'click Start', Wi-Fi, clock, and taskbar app icons always work.
        if budget > 20 {
            unsafe {
                let cls: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
                let tb = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR(std::ptr::null())).unwrap_or_default();
                if !tb.0.is_null() {
                    if let Ok(root) = ctx.automation.ElementFromHandle(tb) {
                        let mut tb_budget = 60;
                        walk_into(&ctx.walker, &root, 0, 6, &mut tb_budget, &mut next_id, &mut out, &mut map);
                    }
                }
            }
        }

        ctx.elements = map;
        Ok(out)
    })
}

pub fn uia_invoke(id: u32) -> Result<bool> {
    with_uia(|ctx| {
        let el = ctx.elements.get(&id).cloned().or_else(|| find_cached_by_fallback(id, ctx));
        let Some(el) = el else {
            bail!("Control #{id} is no longer on screen (please re-observe).");
        };
        unsafe {
            if let Ok(p) = el.GetCurrentPattern(UIA_InvokePatternId) {
                if let Ok(inv) = p.cast::<IUIAutomationInvokePattern>() {
                    if inv.Invoke().is_ok() {
                        return Ok(true);
                    }
                }
            }
            if let Ok(p) = el.GetCurrentPattern(UIA_SelectionItemPatternId) {
                if let Ok(sel) = p.cast::<IUIAutomationSelectionItemPattern>() {
                    if sel.Select().is_ok() {
                        return Ok(true);
                    }
                }
            }
            if let Ok(p) = el.GetCurrentPattern(UIA_ExpandCollapsePatternId) {
                if let Ok(ex) = p.cast::<IUIAutomationExpandCollapsePattern>() {
                    if ex.Expand().is_ok() {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    })
}

pub fn uia_set_value(id: u32, text: &str) -> Result<bool> {
    with_uia(|ctx| {
        let Some(el) = ctx.elements.get(&id).cloned() else {
            return Ok(false);
        };
        unsafe {
            if let Ok(p) = el.GetCurrentPattern(UIA_ValuePatternId) {
                if let Ok(vp) = p.cast::<IUIAutomationValuePattern>() {
                    if vp.SetValue(&BSTR::from(text)).is_ok() {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    })
}

fn find_cached_by_fallback(_id: u32, _ctx: &UiaThread) -> Option<IUIAutomationElement> {
    None
}

/// Look up an element's center point from cache (if needed).
pub fn cached_center(id: u32) -> Option<(i32, i32)> {
    UIA_CTX.with(|cell| {
        let b = cell.borrow();
        b.as_ref()
            .and_then(|ctx| ctx.elements.get(&id))
            .and_then(element_rect)
            .map(|r| r.center())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uia_control_type_roles_map_common_ids() {
        assert_eq!(control_type_role(50000), "button");
        assert_eq!(control_type_role(50004), "edit");
        assert_eq!(control_type_role(50032), "window");
        assert_eq!(control_type_role(99999), "custom");
    }
}
