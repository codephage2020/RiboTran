//! Reading and replacing another application's selection with UI Automation.
//!
//! UI Automation exposes the same things macOS Accessibility does: the focused element,
//! its selection through `TextPattern`, its value through `ValuePattern`, and a UI tree
//! with physical screen rectangles. The layer and the screenshot path use those
//! rectangles directly; Windows screen coordinates already grow downward.

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    SAFEARRAY,
};
use windows::Win32::System::Ole::{SafeArrayAccessData, SafeArrayDestroy, SafeArrayUnaccessData};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationTextRange, IUIAutomationTreeWalker, IUIAutomationValuePattern, TextUnit_Paragraph,
    UIA_DataItemControlTypeId, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
    UIA_HeaderItemControlTypeId, UIA_HyperlinkControlTypeId, UIA_ListItemControlTypeId,
    UIA_TextControlTypeId, UIA_TextPatternId, UIA_TreeItemControlTypeId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use crate::app::{top_level_window, windows_of_pid};

pub const AX_FOCUSED_UI_ELEMENT: &str = "AXFocusedUIElement";
pub const AX_SELECTED_TEXT: &str = "AXSelectedText";
pub const AX_VALUE: &str = "AXValue";
pub const AX_SUBROLE: &str = "AXSubrole";
pub const AX_SECURE_TEXT_FIELD: &str = "AXSecureTextField";
pub const AX_MANUAL_ACCESSIBILITY: &str = "AXManualAccessibility";
pub const AX_POSITION: &str = "AXPosition";
pub const AX_SIZE: &str = "AXSize";
pub const AX_FRAME: &str = "AXFrame";
pub const AX_ROLE: &str = "AXRole";
pub const AX_PARENT: &str = "AXParent";
pub const AX_CHILDREN: &str = "AXChildren";
pub const AX_FOCUSED_WINDOW: &str = "AXFocusedWindow";
pub const AX_STATIC_TEXT: &str = "AXStaticText";
pub const AX_HEADING: &str = "AXHeading";
pub const AX_LINK: &str = "AXLink";
pub const AX_TEXT_AREA: &str = "AXTextArea";
pub const AX_TEXT_FIELD: &str = "AXTextField";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AxTextBlock {
    pub text: String,
    pub rect: AxRect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectionAnswer {
    /// The focused element's selection, trimmed.
    Selection(String),
    /// The focused element has nothing selected. The selection can still be somewhere
    /// else, so the caller may copy; `element_text` is what the element itself holds.
    NothingSelected(Option<String>),
    /// The focused element does not offer the attribute.
    Unreadable(i32),
    /// A password field, this application, no permission or no answer in time.
    Withheld,
}

struct AutomationSession {
    automation: Option<IUIAutomation>,
    com_initialized: bool,
}

impl AutomationSession {
    fn new() -> Option<Self> {
        // UIA works in an STA or MTA; RPC_E_CHANGED_MODE from a GPUI thread that already
        // initialized COM is expected and does not need a matching CoUninitialize.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com_initialized = hr.is_ok();
        match unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
            Ok(automation) => Some(Self {
                automation: Some(automation),
                com_initialized,
            }),
            Err(_) => {
                if com_initialized {
                    unsafe { CoUninitialize() };
                }
                None
            }
        }
    }
}

impl std::ops::Deref for AutomationSession {
    type Target = IUIAutomation;

    fn deref(&self) -> &Self::Target {
        self.automation.as_ref().expect("live automation session")
    }
}

impl Drop for AutomationSession {
    fn drop(&mut self) {
        // Release the COM interface before uninitializing the apartment.
        self.automation = None;
        if self.com_initialized {
            unsafe { CoUninitialize() };
        }
    }
}

fn automation() -> Option<AutomationSession> {
    AutomationSession::new()
}

fn trim(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn rect_of(element: &IUIAutomationElement) -> Option<AxRect> {
    let rect: RECT = unsafe { element.CurrentBoundingRectangle() }.ok()?;
    let width = (rect.right - rect.left) as f64;
    let height = (rect.bottom - rect.top) as f64;
    (width >= 2.0 && height >= 2.0).then_some(AxRect {
        x: rect.left as f64,
        y: rect.top as f64,
        width,
        height,
    })
}

fn has_keyboard_focus(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentHasKeyboardFocus() }
        .map(|value| value.as_bool())
        .unwrap_or(false)
}

fn is_password(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsPassword() }
        .map(|value| value.as_bool())
        .unwrap_or(false)
}

fn control_type(element: &IUIAutomationElement) -> i32 {
    unsafe { element.CurrentControlType() }
        .map(|value| value.0)
        .unwrap_or(0)
}

fn value_text(element: &IUIAutomationElement) -> Option<String> {
    let pattern =
        unsafe { element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
            .ok()?;
    let value = unsafe { pattern.CurrentValue() }.ok()?;
    trim(&value.to_string())
}

fn name_text(element: &IUIAutomationElement) -> Option<String> {
    let name = unsafe { element.CurrentName() }.ok()?;
    trim(&name.to_string())
}

fn text_of(element: &IUIAutomationElement) -> Option<String> {
    if is_password(element) {
        return None;
    }
    value_text(element).or_else(|| name_text(element))
}

fn text_pattern(element: &IUIAutomationElement) -> Option<IUIAutomationTextPattern> {
    unsafe { element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }.ok()
}

fn range_text(range: &IUIAutomationTextRange) -> Option<String> {
    let text = unsafe { range.GetText(-1) }.ok()?;
    trim(&String::from_utf16_lossy(&text))
}

struct SafeArrayGuard(*mut SAFEARRAY);

impl Drop for SafeArrayGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { SafeArrayDestroy(self.0) };
        }
    }
}

struct SafeArrayAccessGuard(*const SAFEARRAY);

impl Drop for SafeArrayAccessGuard {
    fn drop(&mut self) {
        let _ = unsafe { SafeArrayUnaccessData(self.0) };
    }
}

fn valid_rect(x: f64, y: f64, width: f64, height: f64) -> bool {
    width >= 1.0
        && height >= 1.0
        && x.is_finite()
        && y.is_finite()
        && (x + width).is_finite()
        && (y + height).is_finite()
}

fn range_rect(range: &IUIAutomationTextRange) -> Option<AxRect> {
    let array = unsafe { range.GetBoundingRectangles() }.ok()?;
    if array.is_null() {
        return None;
    }
    let _destroy = SafeArrayGuard(array);
    let (dims, elem_size, count) = unsafe {
        (
            (*array).cDims,
            (*array).cbElements as usize,
            (*array).rgsabound[0].cElements as usize,
        )
    };
    if dims != 1 || elem_size != size_of::<f64>() || count < 4 {
        return None;
    }
    let mut raw = std::ptr::null_mut();
    unsafe { SafeArrayAccessData(array, &mut raw) }.ok()?;
    let _unaccess = SafeArrayAccessGuard(array);
    if raw.is_null() {
        return None;
    }
    let data = raw as *const f64;
    let mut union: Option<AxRect> = None;
    for index in (0..count - 3).step_by(4) {
        let x = unsafe { *data.add(index) };
        let y = unsafe { *data.add(index + 1) };
        let width = unsafe { *data.add(index + 2) };
        let height = unsafe { *data.add(index + 3) };
        if !valid_rect(x, y, width, height) {
            continue;
        }
        union = Some(match union {
            None => AxRect {
                x,
                y,
                width,
                height,
            },
            Some(current) => {
                let left = current.x.min(x);
                let top = current.y.min(y);
                let right = (current.x + current.width).max(x + width);
                let bottom = (current.y + current.height).max(y + height);
                AxRect {
                    x: left,
                    y: top,
                    width: right - left,
                    height: bottom - top,
                }
            }
        });
    }
    union
}

fn paragraph_at_text_point(element: &IUIAutomationElement, point: POINT) -> Option<AxTextBlock> {
    let pattern = text_pattern(element)?;
    let range = unsafe { pattern.RangeFromPoint(point) }.ok()?;
    let _ = unsafe { range.ExpandToEnclosingUnit(TextUnit_Paragraph) };
    let text = range_text(&range)?;
    let rect = range_rect(&range)?;
    Some(AxTextBlock { text, rect })
}

fn find_focused_descendant(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    visited: &mut usize,
) -> Option<IUIAutomationElement> {
    if depth > 12 || *visited > 800 {
        return None;
    }
    *visited += 1;
    if has_keyboard_focus(element) {
        return Some(element.clone());
    }
    let mut child = unsafe { walker.GetFirstChildElement(element) }.ok();
    while let Some(current) = child {
        if let Some(found) = find_focused_descendant(walker, &current, depth + 1, visited) {
            return Some(found);
        }
        child = unsafe { walker.GetNextSiblingElement(&current) }.ok();
    }
    None
}

/// The first element that carries a `TextPattern`, which is where a document keeps its
/// text and its selection.
fn find_text_descendant(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    visited: &mut usize,
) -> Option<IUIAutomationElement> {
    if depth > 12 || *visited > 800 {
        return None;
    }
    *visited += 1;
    if text_pattern(element).is_some() {
        return Some(element.clone());
    }
    let mut child = unsafe { walker.GetFirstChildElement(element) }.ok();
    while let Some(current) = child {
        if let Some(found) = find_text_descendant(walker, &current, depth + 1, visited) {
            return Some(found);
        }
        child = unsafe { walker.GetNextSiblingElement(&current) }.ok();
    }
    None
}

fn focused_element(automation: &IUIAutomation, pid: i32) -> Option<IUIAutomationElement> {
    if let Ok(element) = unsafe { automation.GetFocusedElement() }
        && unsafe { element.CurrentProcessId() }.ok() == Some(pid)
        && text_pattern(&element).is_some()
    {
        return Some(element);
    }
    let walker = unsafe { automation.ControlViewWalker() }.ok();
    for hwnd in windows_of_pid(pid) {
        let Ok(window) = (unsafe { automation.ElementFromHandle(hwnd) }) else {
            continue;
        };
        if let Some(walker) = &walker {
            let mut visited = 0usize;
            let focused = find_focused_descendant(walker, &window, 0, &mut visited);
            // The element that reports focus is often the window or an unnamed pane, and
            // neither carries text. The document does, and it keeps the selection whether
            // or not the application has the keyboard.
            if let Some(focused) = &focused
                && text_pattern(focused).is_some()
            {
                return Some(focused.clone());
            }
            let mut visited = 0usize;
            if let Some(document) = find_text_descendant(walker, &window, 0, &mut visited) {
                return Some(document);
            }
            if let Some(focused) = focused {
                return Some(focused);
            }
        }
        return Some(window);
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectionSnapshot {
    /// The selection, trimmed. Never empty.
    pub text: String,
    /// Where the selection sits on screen, in physical top-left pixels. Applications are
    /// free to refuse this, so the bar falls back to the pointer.
    pub rect: Option<AxRect>,
}

/// The focused element's selection and its on-screen rectangle, read in one pass.
///
/// This is the read-only probe the selection bar polls. It looks only at the focused
/// element: walking the control tree on every poll is far too expensive, and copying
/// through the clipboard would overwrite what the user had.
pub fn selection_snapshot(pid: i32) -> Option<SelectionSnapshot> {
    let automation = automation()?;
    let element = unsafe { automation.GetFocusedElement() }.ok()?;
    if unsafe { element.CurrentProcessId() }.ok() != Some(pid) || is_password(&element) {
        return None;
    }
    let pattern = text_pattern(&element)?;
    let array = unsafe { pattern.GetSelection() }.ok()?;
    let count = unsafe { array.Length() }.unwrap_or(0);
    let mut text = String::new();
    let mut rect: Option<AxRect> = None;
    for index in 0..count {
        let Ok(range) = (unsafe { array.GetElement(index) }) else {
            continue;
        };
        if let Some(part) = range_text(&range) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&part);
        }
        if let Some(found) = range_rect(&range) {
            rect = Some(match rect {
                None => found,
                Some(current) => union(current, found),
            });
        }
    }
    Some(SelectionSnapshot {
        text: trim(&text)?,
        rect,
    })
}

fn union(current: AxRect, found: AxRect) -> AxRect {
    let left = current.x.min(found.x);
    let top = current.y.min(found.y);
    let right = (current.x + current.width).max(found.x + found.width);
    let bottom = (current.y + current.height).max(found.y + found.height);
    AxRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

pub fn read_selection(pid: i32) -> SelectionAnswer {
    let Some(automation) = automation() else {
        return SelectionAnswer::Withheld;
    };
    let Some(element) = focused_element(&automation, pid) else {
        return SelectionAnswer::Withheld;
    };
    if is_password(&element) {
        return SelectionAnswer::Withheld;
    }
    let element_value = value_text(&element).or_else(|| name_text(&element));

    let Some(pattern) = text_pattern(&element) else {
        return SelectionAnswer::NothingSelected(element_value);
    };
    let Ok(array) = (unsafe { pattern.GetSelection() }) else {
        return SelectionAnswer::Unreadable(1);
    };
    let count = unsafe { array.Length() }.unwrap_or(0);
    let mut selected = String::new();
    for index in 0..count {
        let Ok(range) = (unsafe { array.GetElement(index) }) else {
            continue;
        };
        if let Some(text) = range_text(&range) {
            if !selected.is_empty() {
                selected.push('\n');
            }
            selected.push_str(&text);
        }
    }
    match trim(&selected) {
        Some(text) => SelectionAnswer::Selection(text),
        None => SelectionAnswer::NothingSelected(element_value),
    }
}

pub fn element_text(pid: i32) -> Option<String> {
    let automation = automation()?;
    let element = focused_element(&automation, pid)?;
    text_of(&element)
}

/// Keep the UIA client alive until its range and element have been released.
/// Only the exact focused field and a single selection can receive a paste.
pub struct SelectionTarget {
    element: IUIAutomationElement,
    range: IUIAutomationTextRange,
    pub text: String,
    pid: i32,
    session: AutomationSession,
}

impl SelectionTarget {
    fn read(
        session: &IUIAutomation,
        pid: i32,
    ) -> Option<(IUIAutomationElement, IUIAutomationTextRange, String)> {
        let element = unsafe { session.GetFocusedElement() }.ok()?;
        if unsafe { element.CurrentProcessId() }.ok()? != pid
            || unsafe { element.CurrentIsPassword() }.ok()?.as_bool()
        {
            return None;
        }
        let selection = unsafe { text_pattern(&element)?.GetSelection() }.ok()?;
        if unsafe { selection.Length() }.ok()? != 1 {
            return None;
        }
        let range = unsafe { selection.GetElement(0) }.ok()?;
        let text = String::from_utf16(&unsafe { range.GetText(-1) }.ok()?).ok()?;
        (!text.trim().is_empty()).then_some((element, range, text))
    }

    pub fn capture(pid: i32) -> Option<Self> {
        let session = automation()?;
        let (element, range, text) = Self::read(&session, pid)?;
        Some(Self {
            element,
            range,
            text,
            pid,
            session,
        })
    }

    pub fn is_current(&self) -> bool {
        Self::read(&self.session, self.pid).is_some_and(|(element, range, text)| {
            self.text == text
                && unsafe { self.session.CompareElements(&self.element, &element) }
                    .is_ok_and(|v| v.as_bool())
                && unsafe { self.range.Compare(&range) }.is_ok_and(|v| v.as_bool())
        })
    }
}

/// Whether an element's name is content the user could select, rather than a label for a
/// container.
///
/// The walk up the tree needs this: the desktop window answers with the name "Desktop 1"
/// and a screen-sized rectangle, so without the filter the layer opened over the whole
/// screen with one meaningless block — triggered by any click that was not over text,
/// such as the tray menu's own position.
fn carries_text(type_id: i32) -> bool {
    [
        UIA_TextControlTypeId,
        UIA_DocumentControlTypeId,
        UIA_EditControlTypeId,
        UIA_HyperlinkControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_DataItemControlTypeId,
        UIA_HeaderItemControlTypeId,
    ]
    .iter()
    .any(|control| control.0 == type_id)
}

pub fn paragraph_context_at_position(_pid: i32, x: f64, y: f64) -> Option<(AxTextBlock, AxRect)> {
    let automation = automation()?;
    let point = POINT {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    let element = unsafe { automation.ElementFromPoint(point) }.ok()?;
    let walker = unsafe { automation.ControlViewWalker() }.ok();
    let mut current = Some(element);
    let mut block: Option<AxTextBlock> = None;
    let mut window_rect: Option<AxRect> = None;
    for _ in 0..40 {
        let Some(candidate) = current else {
            break;
        };
        if is_password(&candidate) {
            return None;
        }
        let rect = rect_of(&candidate);
        if control_type(&candidate) == windows::Win32::UI::Accessibility::UIA_WindowControlTypeId.0
        {
            window_rect = rect;
        }
        if block.is_none() {
            block = paragraph_at_text_point(&candidate, point).or_else(|| {
                if !carries_text(control_type(&candidate)) {
                    return None;
                }
                let text = text_of(&candidate)?;
                let rect = rect?;
                Some(AxTextBlock { text, rect })
            });
        }
        let Some(walker) = &walker else {
            break;
        };
        current = unsafe { walker.GetParentElement(&candidate) }.ok();
    }
    let block = block?;
    let block_rect = block.rect;
    Some((block, window_rect.unwrap_or(block_rect)))
}

fn window_rect(hwnd: HWND) -> Option<AxRect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    let width = (rect.right - rect.left) as f64;
    let height = (rect.bottom - rect.top) as f64;
    (width >= 2.0 && height >= 2.0).then_some(AxRect {
        x: rect.left as f64,
        y: rect.top as f64,
        width,
        height,
    })
}

pub fn focused_window_rect(pid: i32) -> Option<AxRect> {
    window_rect(top_level_window(pid)?)
}

fn document_paragraphs(pattern: &IUIAutomationTextPattern, limit: usize) -> Vec<AxTextBlock> {
    let mut blocks = Vec::new();
    let Ok(document) = (unsafe { pattern.DocumentRange() }) else {
        return blocks;
    };
    let Ok(cursor) = (unsafe { document.Clone() }) else {
        return blocks;
    };
    // Start with an empty range at the document's start.
    if unsafe {
        cursor.MoveEndpointByRange(
            windows::Win32::UI::Accessibility::TextPatternRangeEndpoint_End,
            &document,
            windows::Win32::UI::Accessibility::TextPatternRangeEndpoint_Start,
        )
    }
    .is_err()
    {
        return blocks;
    }
    for _ in 0..limit.saturating_mul(2).max(limit + 8) {
        let moved = unsafe {
            cursor.MoveEndpointByUnit(
                windows::Win32::UI::Accessibility::TextPatternRangeEndpoint_End,
                TextUnit_Paragraph,
                1,
            )
        }
        .unwrap_or(0);
        if moved == 0 {
            break;
        }
        let _ = unsafe { cursor.ExpandToEnclosingUnit(TextUnit_Paragraph) };
        if let (Some(text), Some(rect)) = (range_text(&cursor), range_rect(&cursor)) {
            blocks.push(AxTextBlock { text, rect });
            if blocks.len() >= limit {
                break;
            }
        }
        if unsafe {
            cursor.MoveEndpointByRange(
                windows::Win32::UI::Accessibility::TextPatternRangeEndpoint_Start,
                &cursor,
                windows::Win32::UI::Accessibility::TextPatternRangeEndpoint_End,
            )
        }
        .is_err()
        {
            break;
        }
        if unsafe {
            cursor.CompareEndpoints(
                windows::Win32::UI::Accessibility::TextPatternRangeEndpoint_Start,
                &document,
                windows::Win32::UI::Accessibility::TextPatternRangeEndpoint_End,
            )
        }
        .unwrap_or(0)
            >= 0
        {
            break;
        }
    }
    blocks
}

fn collect_fallback_blocks(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    visited: &mut usize,
    limit: usize,
    blocks: &mut Vec<AxTextBlock>,
) {
    if depth > 30 || *visited > 800 || blocks.len() >= limit {
        return;
    }
    *visited += 1;
    let kind = control_type(element);
    let wanted = kind == UIA_TextControlTypeId.0
        || kind == UIA_EditControlTypeId.0
        || kind == UIA_HyperlinkControlTypeId.0;
    if wanted
        && !is_password(element)
        && let (Some(text), Some(rect)) = (text_of(element), rect_of(element))
    {
        blocks.push(AxTextBlock { text, rect });
    }
    let mut child = unsafe { walker.GetFirstChildElement(element) }.ok();
    while let Some(current) = child {
        if blocks.len() >= limit || *visited > 800 {
            break;
        }
        collect_fallback_blocks(walker, &current, depth + 1, visited, limit, blocks);
        child = unsafe { walker.GetNextSiblingElement(&current) }.ok();
    }
}

pub fn window_text_blocks(pid: i32, limit: usize) -> Vec<AxTextBlock> {
    let Some(automation) = automation() else {
        return Vec::new();
    };
    let Some(hwnd) = top_level_window(pid) else {
        return Vec::new();
    };
    let Ok(window) = (unsafe { automation.ElementFromHandle(hwnd) }) else {
        return Vec::new();
    };
    if is_password(&window) {
        return Vec::new();
    }
    let mut blocks = match text_pattern(&window) {
        Some(pattern) => document_paragraphs(&pattern, limit),
        None => Vec::new(),
    };
    if blocks.is_empty()
        && let Ok(walker) = unsafe { automation.ControlViewWalker() }
    {
        // The window itself rarely carries the text; the document inside it does.
        let mut visited = 0usize;
        if let Some(document) = find_text_descendant(&walker, &window, 0, &mut visited)
            && !is_password(&document)
            && let Some(pattern) = text_pattern(&document)
        {
            blocks = document_paragraphs(&pattern, limit);
        }
        if blocks.is_empty() {
            let mut visited = 0usize;
            collect_fallback_blocks(&walker, &window, 0, &mut visited, limit, &mut blocks);
        }
    }
    blocks.retain(|block| block.rect.width >= 4.0 && block.rect.height >= 4.0);
    blocks.sort_by(|a, b| {
        a.rect
            .y
            .partial_cmp(&b.rect.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.rect
                    .x
                    .partial_cmp(&b.rect.x)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    blocks.truncate(limit);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_rect_rejects_non_finite_and_tiny_bounds_but_allows_negative_monitors() {
        assert!(valid_rect(-1280.0, -80.0, 200.0, 24.0));
        assert!(!valid_rect(0.0, 0.0, 0.5, 20.0));
        assert!(!valid_rect(f64::NAN, 0.0, 20.0, 20.0));
        assert!(!valid_rect(0.0, 0.0, f64::NAN, 20.0));
        assert!(!valid_rect(0.0, 0.0, f64::INFINITY, 20.0));
    }
}
