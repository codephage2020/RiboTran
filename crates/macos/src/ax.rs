//! Reading another application's selection through Accessibility.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_application_services::{AXError, AXTextMarker, AXTextMarkerRange, AXUIElement};
use objc2_application_services::{AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFRange, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};

pub const AX_FOCUSED_UI_ELEMENT: &str = "AXFocusedUIElement";
pub const AX_SELECTED_TEXT: &str = "AXSelectedText";
pub const AX_SELECTED_TEXT_RANGE: &str = "AXSelectedTextRange";
pub const AX_BOUNDS_FOR_RANGE: &str = "AXBoundsForRange";
pub const AX_VALUE: &str = "AXValue";
pub const AX_SUBROLE: &str = "AXSubrole";
pub const AX_SECURE_TEXT_FIELD: &str = "AXSecureTextField";
pub const AX_MANUAL_ACCESSIBILITY: &str = "AXManualAccessibility";
pub const AX_ENHANCED_USER_INTERFACE: &str = "AXEnhancedUserInterface";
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

#[derive(Clone, Debug, PartialEq)]
pub struct SelectionSnapshot {
    /// The selection, trimmed. Never empty.
    pub text: String,
    /// Plain text for the inexpensive selection liveness check.
    pub flat_text: Option<String>,
    /// Where the selection sits on screen, in Accessibility coordinates. Applications
    /// are free to refuse this, so the bar falls back to the pointer.
    pub rect: Option<AxRect>,
}

/// Ask an application to expose its accessibility tree, so a read that follows is
/// answered. Electron and WebKit applications honor `AXManualAccessibility`; Chromium
/// browsers only build their web tree after `AXEnhancedUserInterface` is set, about
/// two seconds later. Both are cheap and idempotent, so ask for both and let each
/// application take what it supports.
pub fn prepare_accessibility(pid: i32) {
    let application = unsafe { AXUIElement::new_application(pid) };
    unsafe { application.set_messaging_timeout(0.15) };
    enable_accessibility(&application);
}

/// Returns whether the application has one of the accessibility attributes on.
fn enable_accessibility(application: &AXUIElement) -> bool {
    let mut active = false;
    for name in [AX_MANUAL_ACCESSIBILITY, AX_ENHANCED_USER_INTERFACE] {
        // Setting AXEnhancedUserInterface again while Chromium is building its web
        // tree restarts that wait, so leave an attribute that is already true alone.
        if attribute_is_true(application, name) {
            active = true;
            continue;
        }
        let _ = unsafe {
            application.set_attribute_value(&CFString::from_static_str(name), CFBoolean::new(true))
        };
        if attribute_is_true(application, name) {
            active = true;
        }
    }
    active
}

fn attribute_is_true(application: &AXUIElement, name: &'static str) -> bool {
    copy_attribute(application, name).ok().and_then(|value| {
        value
            .downcast_ref::<CFBoolean>()
            .map(|value| value.as_bool())
    }) == Some(true)
}

/// The outcome of one read for the action bar.
#[derive(Clone, Debug, PartialEq)]
pub enum SelectionProbe {
    Selected(SelectionSnapshot),
    /// The application answered, but has no selection to show.
    Empty,
    /// The application is still turning its accessibility tree on. Chromium browsers
    /// answer `AXFocusedUIElement` with `NoValue` while the web tree is being built,
    /// so the action bar waits and asks again instead of giving up.
    Pending,
}

/// The focused element's selection and its on-screen rectangle, read in one pass.
///
/// This is the read-only probe the selection bar polls: unlike `read_selection` it never
/// copies through the pasteboard, and it never falls back to a keystroke.
pub fn selection_snapshot(pid: i32) -> Option<SelectionSnapshot> {
    selection_bar_snapshot(pid, false)
}

pub fn selection_bar_snapshot(pid: i32, restore_paragraphs: bool) -> Option<SelectionSnapshot> {
    match selection_bar_probe(pid, restore_paragraphs) {
        SelectionProbe::Selected(snapshot) => Some(snapshot),
        SelectionProbe::Empty | SelectionProbe::Pending => None,
    }
}

/// Like `selection_bar_snapshot`, but tells a browser that is still enabling its
/// accessibility tree apart from one that simply has nothing selected.
pub fn selection_bar_probe(pid: i32, restore_paragraphs: bool) -> SelectionProbe {
    let application = unsafe { AXUIElement::new_application(pid) };
    unsafe { application.set_messaging_timeout(0.15) };
    let accessibility = enable_accessibility(&application);
    let focused_value = match copy_attribute(&application, AX_FOCUSED_UI_ELEMENT) {
        Ok(value) => value,
        Err(error)
            if accessibility && matches!(error, AXError::NoValue | AXError::CannotComplete) =>
        {
            return SelectionProbe::Pending;
        }
        Err(_) => return SelectionProbe::Empty,
    };
    let Some(focused) = focused_value.downcast_ref::<AXUIElement>() else {
        return SelectionProbe::Empty;
    };
    unsafe { focused.set_messaging_timeout(0.15) };
    if !can_read_text(focused) {
        return SelectionProbe::Empty;
    }
    // WebKit can expose the selection only via text markers. Chromium may
    // supply the string but give a zero-area CGRect for the ordinary range.
    let text = string_attribute(focused, AX_SELECTED_TEXT).and_then(|s| normalize(&s));
    let rect = text.as_ref().and_then(|_| selection_bounds(focused));
    if let Some(rect) = rect {
        let Some(text) = text.as_ref().and_then(|text| selection_bar_text(text)) else {
            return SelectionProbe::Empty;
        };
        return SelectionProbe::Selected(SelectionSnapshot {
            text,
            flat_text: None,
            rect: Some(rect),
        });
    }
    let markers = copy_attribute(focused, "AXSelectedTextMarkerRange").ok();
    let Some(text) = text.or_else(|| {
        let value = parameterized(focused, "AXStringForTextMarkerRange", markers.as_ref()?)?;
        normalize(&value.downcast_ref::<CFString>()?.to_string())
    }) else {
        return SelectionProbe::Empty;
    };
    let Some(plain) = selection_bar_text(&text) else {
        return SelectionProbe::Empty;
    };
    let paragraphs = if restore_paragraphs && text.contains('\u{fffc}') && !text.contains('\n') {
        markers
            .as_ref()
            .and_then(|m| m.downcast_ref::<AXTextMarkerRange>())
            .and_then(|range| selected_paragraphs(focused, range, &text))
    } else {
        None
    };
    let (text, flat_text) = match paragraphs {
        Some(rich) => (rich, Some(plain)),
        None => (plain, None),
    };
    let rect = markers.and_then(|range| {
        let bounds = |range: &CFType| {
            let value = parameterized(focused, "AXBoundsForTextMarkerRange", range)?;
            rect_from_value(value.downcast_ref::<AXValue>()?).filter(valid_selection)
        };
        bounds(&range).or_else(|| {
            // Chromium can return an empty rectangle for a backwards selection.
            // Query the same two markers in document order without moving the caret.
            let range = range.downcast_ref::<AXTextMarkerRange>()?;
            // SAFETY: these retained endpoints come from this exact AX range.
            let reversed =
                unsafe { AXTextMarkerRange::new(None, &range.end_marker(), &range.start_marker()) };
            bounds(&reversed)
        })
    });
    SelectionProbe::Selected(SelectionSnapshot {
        text,
        rect,
        flat_text,
    })
}

// Chromium can concatenate table cells and paragraphs without separators.
// Only accept a complete, exact partition of the selected text. Bound the
// number and duration of AX queries on the mouse-release worker.
fn selected_paragraphs(
    focused: &AXUIElement,
    range: &AXTextMarkerRange,
    raw: &str,
) -> Option<String> {
    let started = std::time::Instant::now();
    // SAFETY: both retained markers belong to this selection. A reverse
    // drag can put the document start at either endpoint.
    let ends = unsafe { [range.start_marker(), range.end_marker()] };
    for mut marker in ends {
        let result = reflow_selection(raw, || {
            if started.elapsed() > std::time::Duration::from_millis(180) {
                return None;
            }
            let next = parameterized(
                focused,
                "AXNextParagraphEndTextMarkerForTextMarker",
                &marker,
            )?
            .downcast::<AXTextMarker>()
            .ok()?;
            // SAFETY: AX returned the next endpoint for this exact marker.
            let part = unsafe { AXTextMarkerRange::new(None, &marker, &next) };
            let value = parameterized(focused, "AXStringForTextMarkerRange", &part)?;
            marker = next;
            Some(value.downcast_ref::<CFString>()?.to_string())
        });
        if result.is_some() {
            return result;
        }
    }
    None
}

fn reflow_selection(
    mut remaining: &str,
    mut next: impl FnMut() -> Option<String>,
) -> Option<String> {
    let mut parts = Vec::new();
    for _ in 0..48 {
        let chunk = next()?;
        if chunk.is_empty() {
            return None;
        }
        let tail = remaining.strip_prefix(&chunk)?;
        parts.push(&remaining[..chunk.len()]);
        if tail.is_empty() {
            return selection_bar_text(&parts.join("\n"));
        }
        remaining = tail;
    }
    None
}

/// Reserve the source app's selection controls on either side of the text.
/// Run the two hit tests on the AX worker only for a fresh mouse selection.
pub fn avoid_selection_controls(pid: i32, mut rect: AxRect) -> AxRect {
    let application = unsafe { AXUIElement::new_application(pid) };
    unsafe { application.set_messaging_timeout(0.05) };
    let x = rect.x + rect.width / 2.;
    let top = rect.y;
    let bottom = top + rect.height;
    for y in [top - 18., bottom + 18.] {
        let Some(hit) = element_at_position(&application, x, y) else {
            continue;
        };
        unsafe { hit.set_messaging_timeout(0.05) };
        let role = string_attribute(&hit, AX_ROLE);
        if !matches!(
            role.as_deref(),
            Some("AXButton" | "AXMenuItem" | "AXToolbar" | "AXMenu")
        ) {
            continue;
        }
        let Some(frame) = element_rect(&hit).filter(valid_selection) else {
            continue;
        };
        // Leave room for the padding of a button's surrounding popover.
        if frame.height <= 80. {
            let end = (rect.y + rect.height).max(frame.y + frame.height + 6.);
            rect.y = rect.y.min(frame.y - 6.);
            rect.height = end - rect.y;
        }
    }
    rect
}

fn valid_selection(r: &AxRect) -> bool {
    r.width > 0.
        && r.height > 0.
        && r.x.is_finite()
        && r.y.is_finite()
        && (r.x + r.width).is_finite()
        && (r.y + r.height).is_finite()
}

fn selection_bounds(element: &AXUIElement) -> Option<AxRect> {
    let range = copy_attribute(element, AX_SELECTED_TEXT_RANGE).ok()?;
    bounds_for_range(element, range.downcast_ref::<AXValue>()?).filter(valid_selection)
}

fn bounds_for_range(element: &AXUIElement, range: &AXValue) -> Option<AxRect> {
    let value = parameterized(element, AX_BOUNDS_FOR_RANGE, range)?;
    rect_from_value(value.downcast_ref::<AXValue>()?)
}

fn parameterized(
    element: &AXUIElement,
    name: &'static str,
    parameter: &CFType,
) -> Option<CFRetained<CFType>> {
    let attribute = CFString::from_static_str(name);
    let mut value: *const CFType = std::ptr::null();
    let slot = NonNull::new(&mut value as *mut *const CFType)?;
    let error = unsafe { element.copy_parameterized_attribute_value(&attribute, parameter, slot) };
    if error != AXError::Success {
        return None;
    }
    let pointer = NonNull::new(value as *mut CFType)?;
    Some(unsafe { CFRetained::from_raw(pointer) })
}

pub fn read_selection(pid: i32) -> SelectionAnswer {
    let application = unsafe { AXUIElement::new_application(pid) };
    unsafe { application.set_messaging_timeout(0.1) };
    enable_accessibility(&application);

    let focused_value = match copy_attribute(&application, AX_FOCUSED_UI_ELEMENT) {
        Ok(value) => value,
        Err(error) => return unreadable(error),
    };
    let Some(focused) = focused_value.downcast_ref::<AXUIElement>() else {
        return SelectionAnswer::Withheld;
    };
    unsafe { focused.set_messaging_timeout(0.1) };

    if !can_read_text(focused) {
        return SelectionAnswer::Withheld;
    }
    match copy_attribute(focused, AX_SELECTED_TEXT) {
        Ok(value) => match value.downcast_ref::<CFString>() {
            Some(text) => {
                let text = text.to_string();
                match normalize(&text) {
                    Some(selection) => SelectionAnswer::Selection(selection),
                    None => SelectionAnswer::NothingSelected(string_attribute(focused, AX_VALUE)),
                }
            }
            None => SelectionAnswer::Withheld,
        },
        Err(error) if error == AXError::NoValue => {
            SelectionAnswer::NothingSelected(string_attribute(focused, AX_VALUE))
        }
        Err(error) => unreadable(error),
    }
}

fn unreadable(error: AXError) -> SelectionAnswer {
    match error {
        AXError::NoValue | AXError::AttributeUnsupported | AXError::NotImplemented => {
            SelectionAnswer::Unreadable(error.0)
        }
        _ => SelectionAnswer::Withheld,
    }
}

// AXSubrole is optional. A failed request or an unexpected type is different
// from an application explicitly reporting that it has no subrole.
fn can_read_text(element: &AXUIElement) -> bool {
    readable_subrole(copy_attribute(element, AX_SUBROLE))
}

fn readable_subrole(value: Result<CFRetained<CFType>, AXError>) -> bool {
    match value {
        Ok(value) => value
            .downcast_ref::<CFString>()
            .is_some_and(|v| v.to_string() != AX_SECURE_TEXT_FIELD),
        Err(AXError::NoValue | AXError::AttributeUnsupported | AXError::NotImplemented) => true,
        Err(_) => false,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Replacement {
    /// The host accepted the write. Verify the buffer separately.
    Written,
    /// No write has been attempted. Use the guarded paste path once.
    NeedsPaste,
    /// The write may have arrived. Never submit a second write.
    Uncertain,
    /// Focus, permissions or target validity changed. Stop here.
    Unavailable,
}

fn write_selection(
    support: Result<bool, AXError>,
    current: impl FnOnce() -> bool,
    write: impl FnOnce() -> AXError,
) -> Replacement {
    let direct = match support {
        Ok(writable) => writable,
        Err(AXError::AttributeUnsupported | AXError::NotImplemented) => false,
        Err(_) => return Replacement::Unavailable,
    };
    if !current() {
        return Replacement::Unavailable;
    }
    if !direct {
        return Replacement::NeedsPaste;
    }
    match write() {
        AXError::Success => Replacement::Written,
        AXError::APIDisabled | AXError::InvalidUIElement | AXError::IllegalArgument => {
            Replacement::Unavailable
        }
        _ => Replacement::Uncertain,
    }
}

fn selected_range(value: &AXValue, text: &str) -> Option<(isize, isize)> {
    let mut range = CFRange {
        location: 0,
        length: 0,
    };
    // SAFETY: AXValue writes a CFRange only if its type matches.
    if !unsafe { value.value(AXValueType::CFRange, NonNull::from(&mut range).cast()) }
        || range.location < 0
        || range.length <= 0
        || range.location.checked_add(range.length).is_none()
        || text.trim().is_empty()
        || text.encode_utf16().count() != range.length as usize
    {
        return None;
    }
    Some((range.location, range.length))
}

fn field_range(field: &AXUIElement, text: &str) -> Option<(isize, isize)> {
    let value = copy_attribute(field, AX_SELECTED_TEXT_RANGE).ok()?;
    selected_range(value.downcast_ref::<AXValue>()?, text)
}

fn settable(element: &AXUIElement, name: &'static str) -> Result<bool, AXError> {
    let mut writable = 0;
    // SAFETY: The local flag lives through the synchronous capability query.
    let status = unsafe {
        element.is_attribute_settable(
            &CFString::from_static_str(name),
            NonNull::from(&mut writable),
        )
    };
    if status == AXError::Success {
        Ok(writable != 0)
    } else {
        Err(status)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldKind {
    Native,
    WebForm,
}

fn web_form(role: &str, enabled: bool, writable: Result<bool, AXError>) -> Option<FieldKind> {
    (matches!(role, AX_TEXT_FIELD | AX_TEXT_AREA) && enabled && writable == Ok(true))
        .then_some(FieldKind::WebForm)
}

/// WebKit can report a successful AXSelectedText write while leaving the DOM
/// unchanged. Identify actual form controls before attempting any write.
fn field_kind(field: &AXUIElement) -> Option<FieldKind> {
    let role = string_attribute(field, AX_ROLE)?;
    if role == "AXWebArea" {
        return None;
    }
    let started = std::time::Instant::now();
    let mut parent = copy_attribute(field, AX_PARENT).ok()?;
    // Deep, cyclic or unresponsive trees leave the draft available for copying.
    for _ in 0..24 {
        if started.elapsed() > std::time::Duration::from_millis(100) {
            return None;
        }
        let node = parent.downcast_ref::<AXUIElement>()?;
        unsafe { node.set_messaging_timeout(0.05) };
        match string_attribute(node, AX_ROLE)?.as_str() {
            "AXWindow" | "AXApplication" => return Some(FieldKind::Native),
            "AXWebArea" => {
                return web_form(
                    &role,
                    attribute_is_true(field, "AXEnabled"),
                    settable(field, AX_VALUE),
                );
            }
            _ => parent = copy_attribute(node, AX_PARENT).ok()?,
        }
    }
    None
}

/// A write is tied to the original field and UTF-16 range. Keep the raw text
/// so boundary whitespace survives a round trip through the writing model.
pub struct SelectionTarget {
    field: CFRetained<CFType>,
    kind: FieldKind,
    range: (isize, isize),
    pub text: String,
    pid: i32,
}

impl SelectionTarget {
    pub fn capture(pid: i32) -> Option<Self> {
        let application = unsafe { AXUIElement::new_application(pid) };
        unsafe { application.set_messaging_timeout(0.1) };
        enable_accessibility(&application);
        let field = copy_attribute(&application, AX_FOCUSED_UI_ELEMENT).ok()?;
        let focused = field.downcast_ref::<AXUIElement>()?;
        unsafe { focused.set_messaging_timeout(0.1) };
        if !can_read_text(focused) {
            return None;
        }
        let text = string_attribute(focused, AX_SELECTED_TEXT)?;
        let range = field_range(focused, &text)?;
        let target = Self {
            kind: field_kind(focused)?,
            field,
            range,
            text,
            pid,
        };
        if target.kind == FieldKind::WebForm {
            target.byte_offset(&target.field_text()?)?;
        }
        // Walking a browser's ancestors and reading its value can cross
        // several process boundaries. Recheck even for identical phrases.
        let focused = target.field.downcast_ref::<AXUIElement>()?;
        if !can_read_text(focused)
            || string_attribute(focused, AX_SELECTED_TEXT)? != target.text
            || field_range(focused, &target.text)? != target.range
            || copy_attribute(&application, AX_FOCUSED_UI_ELEMENT).ok()? != target.field
        {
            return None;
        }
        Some(target)
    }

    pub fn is_current(&self) -> bool {
        Self::capture(self.pid).is_some_and(|now| self.same_selection(&now))
    }

    fn same_selection(&self, now: &Self) -> bool {
        now.pid == self.pid
            && now.kind == self.kind
            && now.field == self.field
            && now.range == self.range
            && now.text == self.text
    }

    /// Read the captured field for both halves of a replacement check.
    pub fn field_text(&self) -> Option<String> {
        field_value(self.field.downcast_ref::<AXUIElement>()?)
    }

    pub fn byte_offset(&self, before: &str) -> Option<usize> {
        let offset = selection_offset(before, self.range.0 as usize)?;
        before[offset..].starts_with(&self.text).then_some(offset)
    }

    /// Write to the original field, never to a newly focused element.
    pub fn replace(&self, text: &str) -> Replacement {
        let Some(focused) = self.field.downcast_ref::<AXUIElement>() else {
            return Replacement::Unavailable;
        };
        let support = match self.kind {
            FieldKind::WebForm => Ok(false),
            FieldKind::Native => settable(focused, AX_SELECTED_TEXT),
        };
        let attribute = CFString::from_static_str(AX_SELECTED_TEXT);
        let value = CFString::from_str(text);
        write_selection(
            support,
            || {
                self.is_current()
                    && !crate::keys::secure_input_enabled()
                    && crate::app::frontmost_pid() == Some(self.pid)
            },
            || {
                // SAFETY: this retained field and the selected string were just rechecked.
                unsafe { focused.set_attribute_value(&attribute, &value) }
            },
        )
    }
}

/// AXSelectedTextRange counts UTF-16 code units. A split surrogate or an
/// out-of-range location cannot identify a selected character.
fn selection_offset(before: &str, mut units: usize) -> Option<usize> {
    for (offset, ch) in before.char_indices() {
        if units == 0 {
            return Some(offset);
        }
        units = units.checked_sub(ch.len_utf16())?;
    }
    None
}

pub fn element_text(pid: i32) -> Option<String> {
    let application = unsafe { AXUIElement::new_application(pid) };
    unsafe { application.set_messaging_timeout(0.15) };
    let focused_value = copy_attribute(&application, AX_FOCUSED_UI_ELEMENT).ok()?;
    let focused = focused_value.downcast_ref::<AXUIElement>()?;
    unsafe { focused.set_messaging_timeout(0.15) };
    field_value(focused)
}

fn field_value(focused: &AXUIElement) -> Option<String> {
    if !can_read_text(focused) {
        return None;
    }
    string_attribute(focused, AX_VALUE)
}

fn string_attribute(element: &AXUIElement, name: &'static str) -> Option<String> {
    let value = copy_attribute(element, name).ok()?;
    Some(value.downcast_ref::<CFString>()?.to_string())
}

fn copy_attribute(
    element: &AXUIElement,
    name: &'static str,
) -> Result<CFRetained<CFType>, AXError> {
    let attribute = CFString::from_static_str(name);
    let mut value: *const CFType = std::ptr::null();
    let slot = NonNull::new(&mut value as *mut *const CFType).expect("stack address");
    let error = unsafe { element.copy_attribute_value(&attribute, slot) };
    if error != AXError::Success {
        return Err(error);
    }
    let Some(pointer) = NonNull::new(value as *mut CFType) else {
        return Err(AXError::NoValue);
    };
    Ok(unsafe { CFRetained::from_raw(pointer) })
}

// Accessibility represents inline icons and attachments as U+FFFC. Keep
// words on either side separate, preserving the host's whitespace. Only
// clean the read-only bar snapshot: replacement checks need the original.
fn selection_bar_text(raw: &str) -> Option<String> {
    const OBJECT: char = '\u{fffc}';
    let raw = raw.trim_matches(|c: char| c == OBJECT || c.is_whitespace());
    let Some((first, rest)) = raw.split_once(OBJECT) else {
        return normalize(raw);
    };
    let mut text = String::with_capacity(raw.len());
    text.push_str(first);
    for part in rest.split(OBJECT).filter(|s| !s.is_empty()) {
        if !text.ends_with(char::is_whitespace) && !part.starts_with(char::is_whitespace) {
            text.push(' ');
        }
        text.push_str(part);
    }
    Some(text)
}

fn normalize(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// AXValue on an editor contains the entire buffer. Use UTF-16 ranges to
// address individual paragraphs and keep offscreen text out of the layer.
fn editor_blocks(
    element: &AXUIElement,
    text: &str,
    frame: AxRect,
    limit: usize,
) -> Vec<AxTextBlock> {
    let mut offset = 0;
    let mut blocks = Vec::new();
    for line in text.split_inclusive('\n').take(400) {
        if blocks.len() >= limit {
            break;
        }
        let length = line.trim_end_matches(['\r', '\n']).encode_utf16().count();
        let mut range = CFRange {
            location: offset,
            length: length as isize,
        };
        offset += line.encode_utf16().count() as isize;
        if line.trim().is_empty() {
            continue;
        }
        // AXValueCreate copies the range synchronously.
        let Some(value) =
            (unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast()) })
        else {
            break;
        };
        let Some(rect) = bounds_for_range(element, &value) else {
            break;
        };
        if rect.y >= frame.y + frame.height {
            break;
        }
        if valid_selection(&rect) && rect.y + rect.height > frame.y {
            blocks.push(AxTextBlock {
                text: line.trim().to_string(),
                rect,
            });
        }
    }
    blocks
}

/// The paragraph under a point and the window that contains it. The overlay must cover
/// that window, which is not necessarily the focused one.
pub fn paragraph_context_at_position(pid: i32, x: f64, y: f64) -> Option<(AxTextBlock, AxRect)> {
    let application = application_element(pid);
    let element = element_at_position(&application, x, y)?;
    let mut current = Some(element);
    let mut block: Option<AxTextBlock> = None;
    let mut window_rect: Option<AxRect> = None;
    for _ in 0..40 {
        let candidate = current.as_ref()?;
        unsafe { candidate.set_messaging_timeout(0.2) };
        let role = string_attribute(candidate, AX_ROLE).unwrap_or_default();
        if role == "AXWindow" {
            window_rect = element_rect(candidate).filter(valid_selection);
        }
        if !can_read_text(candidate) {
            return None;
        }
        if block.is_none()
            && let Some(text) = string_attribute(candidate, AX_VALUE)
            && !text.trim().is_empty()
            && let Some(rect) = element_rect(candidate).filter(valid_selection)
        {
            if role == AX_TEXT_AREA && text.contains('\n') {
                block = editor_blocks(candidate, &text, rect, 400)
                    .into_iter()
                    .find(|b| y >= b.rect.y && y < b.rect.y + b.rect.height);
                block.as_ref()?;
            } else {
                block = Some(AxTextBlock {
                    text: text.trim().to_string(),
                    rect,
                });
            }
        }
        if let Ok(parent) = copy_attribute(candidate, AX_PARENT) {
            current = Some(parent.downcast::<AXUIElement>().ok()?);
        } else {
            break;
        }
    }
    let block = block?;
    let block_rect = block.rect;
    Some((block, window_rect.unwrap_or(block_rect)))
}

pub fn focused_window_rect(pid: i32) -> Option<AxRect> {
    let application = application_element(pid);
    let window = copy_attribute(&application, AX_FOCUSED_WINDOW).ok()?;
    let window = window.downcast_ref::<AXUIElement>()?;
    unsafe { window.set_messaging_timeout(0.2) };
    element_rect(window).filter(valid_selection)
}

pub fn window_text_blocks(pid: i32, limit: usize) -> Vec<AxTextBlock> {
    let application = application_element(pid);
    let Ok(window) = copy_attribute(&application, AX_FOCUSED_WINDOW) else {
        return Vec::new();
    };
    let Some(window) = window.downcast_ref::<AXUIElement>() else {
        return Vec::new();
    };
    let mut blocks = Vec::new();
    let mut visited = 0usize;
    collect_blocks(window, 0, &mut visited, 800, limit, &mut blocks);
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
    blocks
}

fn collect_blocks(
    element: &AXUIElement,
    depth: usize,
    visited: &mut usize,
    node_limit: usize,
    block_limit: usize,
    blocks: &mut Vec<AxTextBlock>,
) {
    if depth > 40 || *visited > node_limit || blocks.len() >= block_limit {
        return;
    }
    *visited += 1;
    unsafe { element.set_messaging_timeout(0.2) };
    if !can_read_text(element) {
        return;
    }
    let role = string_attribute(element, AX_ROLE).unwrap_or_default();
    if matches!(
        role.as_str(),
        AX_STATIC_TEXT | AX_HEADING | AX_LINK | AX_TEXT_AREA | AX_TEXT_FIELD
    ) && let Some(text) = string_attribute(element, AX_VALUE)
    {
        if role == AX_TEXT_AREA
            && text.contains('\n')
            && let Some(rect) = element_rect(element)
        {
            blocks.extend(editor_blocks(
                element,
                &text,
                rect,
                block_limit.saturating_sub(blocks.len()),
            ));
            return;
        }
        let text = text.trim().to_string();
        if !text.is_empty()
            && let Some(rect) = element_rect(element)
            && rect.width >= 4.0
            && rect.height >= 4.0
        {
            blocks.push(AxTextBlock { text, rect });
        }
    }
    if let Ok(children) = copy_attribute(element, AX_CHILDREN)
        && let Some(children) = children.downcast_ref::<CFArray>()
    {
        let children: &CFArray<CFType> =
            unsafe { &*(children as *const CFArray as *const CFArray<CFType>) };
        for index in 0..children.len() as isize {
            if blocks.len() >= block_limit || *visited > node_limit {
                break;
            }
            let child = unsafe { children.get_unchecked(index) };
            if let Some(child) = child.downcast_ref::<AXUIElement>() {
                collect_blocks(child, depth + 1, visited, node_limit, block_limit, blocks);
            }
        }
    }
}

fn application_element(pid: i32) -> CFRetained<AXUIElement> {
    let application = unsafe { AXUIElement::new_application(pid) };
    unsafe { application.set_messaging_timeout(0.2) };
    enable_accessibility(&application);
    application
}

fn element_at_position(
    application: &AXUIElement,
    x: f64,
    y: f64,
) -> Option<CFRetained<AXUIElement>> {
    let mut value: *const AXUIElement = std::ptr::null();
    let slot = NonNull::new(&mut value as *mut *const AXUIElement)?;
    let error = unsafe { application.copy_element_at_position(x as f32, y as f32, slot) };
    if error != AXError::Success {
        return None;
    }
    let pointer = NonNull::new(value as *mut AXUIElement)?;
    Some(unsafe { CFRetained::from_raw(pointer) })
}

fn element_rect(element: &AXUIElement) -> Option<AxRect> {
    if let Ok(value) = copy_attribute(element, AX_FRAME)
        && let Some(value) = value.downcast_ref::<AXValue>()
        && let Some(rect) = rect_from_value(value)
    {
        return Some(rect);
    }
    let position = copy_attribute(element, AX_POSITION).ok()?;
    let position = position.downcast_ref::<AXValue>()?;
    let size = copy_attribute(element, AX_SIZE).ok()?;
    let size = size.downcast_ref::<AXValue>()?;
    let mut point = CGPoint::default();
    let mut dimensions = CGSize::default();
    let point_ok = unsafe {
        position.value(
            AXValueType::CGPoint,
            NonNull::new(&mut point as *mut CGPoint as *mut c_void)?,
        )
    };
    let size_ok = unsafe {
        size.value(
            AXValueType::CGSize,
            NonNull::new(&mut dimensions as *mut CGSize as *mut c_void)?,
        )
    };
    if !point_ok || !size_ok {
        return None;
    }
    Some(AxRect {
        x: point.x,
        y: point.y,
        width: dimensions.width,
        height: dimensions.height,
    })
}

fn rect_from_value(value: &AXValue) -> Option<AxRect> {
    let mut rect = CGRect::default();
    let ok = unsafe {
        value.value(
            AXValueType::CGRect,
            NonNull::new(&mut rect as *mut CGRect as *mut c_void)?,
        )
    };
    if !ok {
        return None;
    }
    Some(AxRect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native_range(location: isize, length: isize) -> CFRetained<AXValue> {
        let mut range = CFRange { location, length };
        // SAFETY: AXValue copies exactly this CFRange before returning.
        unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast()) }.unwrap()
    }

    #[test]
    fn native_selection_range_requires_a_nonempty_exact_utf16_length() {
        assert_eq!(selected_range(&native_range(4, 5), " 来🌏 "), Some((4, 5)));
        for (location, length, text) in [
            (-1, 1, "中"),
            (0, -1, "中"),
            (0, 0, ""),
            (0, 1, " "),
            (0, 1, "🌏"),
            (0, 2, "中"),
            (isize::MAX, 1, "a"),
        ] {
            assert_eq!(selected_range(&native_range(location, length), text), None);
        }
    }

    #[test]
    fn changing_field_process_range_or_content_blocks_even_a_repeated_phrase() {
        let target = |name: &str, pid, start, text: &str| SelectionTarget {
            // Opaque CF objects model stable element identities without
            // targeting a running application or reading any system state.
            field: CFString::from_str(name).into(),
            kind: FieldKind::Native,
            text: text.to_string(),
            range: (start, text.encode_utf16().count() as isize),
            pid,
        };
        let old = target("memo", 1, 6, "go");
        assert!(old.same_selection(&target("memo", 1, 6, "go")));
        assert_eq!(old.byte_offset("会🚆go go"), Some("会🚆go ".len()));
        assert_eq!(old.byte_offset("会🚆go GO"), None);
        assert_eq!(old.byte_offset("会🚆go"), None);
        for changed in [
            SelectionTarget {
                kind: FieldKind::WebForm,
                ..target("memo", 1, 6, "go")
            },
            target("memo", 1, 3, "go"),
            target("memo", 2, 6, "go"),
            target("memo", 1, 6, "GO"),
            target("chat", 1, 6, "go"),
        ] {
            assert_eq!(
                write_selection(
                    Ok(true),
                    || old.same_selection(&changed),
                    || panic!("stale target")
                ),
                Replacement::Unavailable
            );
        }
    }

    #[test]
    fn failed_reads_and_secure_fields_disallow_clipboard_fallback() {
        assert!(!readable_subrole(Ok(CFString::from_static_str(
            AX_SECURE_TEXT_FIELD
        )
        .into())));
        assert!(!readable_subrole(Ok(native_range(0, 1).into())));
        assert!(readable_subrole(Ok(CFString::from_static_str(
            "AXSearchField"
        )
        .into())));
        for error in [
            AXError::NoValue,
            AXError::AttributeUnsupported,
            AXError::NotImplemented,
        ] {
            assert!(readable_subrole(Err(error)));
            assert_eq!(unreadable(error), SelectionAnswer::Unreadable(error.0));
        }
        for error in [
            AXError::APIDisabled,
            AXError::CannotComplete,
            AXError::InvalidUIElement,
            AXError::Failure,
        ] {
            assert!(!readable_subrole(Err(error)));
            assert_eq!(unreadable(error), SelectionAnswer::Withheld);
        }
    }

    #[test]
    fn web_paste_requires_an_enabled_writable_form_control() {
        for role in [AX_TEXT_FIELD, AX_TEXT_AREA] {
            assert_eq!(web_form(role, true, Ok(true)), Some(FieldKind::WebForm));
            assert_eq!(web_form(role, false, Ok(true)), None);
            assert_eq!(web_form(role, true, Ok(false)), None);
            assert_eq!(web_form(role, true, Err(AXError::CannotComplete)), None);
        }
        for role in ["AXWebArea", AX_STATIC_TEXT, AX_SECURE_TEXT_FIELD, AX_LINK] {
            assert_eq!(web_form(role, true, Ok(true)), None);
        }
    }

    #[test]
    fn paste_can_only_be_chosen_before_attempting_a_write() {
        for support in [
            Ok(false),
            Err(AXError::AttributeUnsupported),
            Err(AXError::NotImplemented),
        ] {
            assert_eq!(
                write_selection(support, || true, || panic!("direct write unsupported")),
                Replacement::NeedsPaste
            );
            assert_eq!(
                write_selection(support, || false, || panic!("stale")),
                Replacement::Unavailable
            );
        }
        for error in [
            AXError::APIDisabled,
            AXError::CannotComplete,
            AXError::InvalidUIElement,
            AXError::Failure,
        ] {
            assert_eq!(
                write_selection(Err(error), || true, || panic!("write denied")),
                Replacement::Unavailable
            );
        }
        for (error, result) in [
            (AXError::Success, Replacement::Written),
            (AXError::APIDisabled, Replacement::Unavailable),
            (AXError::InvalidUIElement, Replacement::Unavailable),
            (AXError::CannotComplete, Replacement::Uncertain),
            (AXError::Failure, Replacement::Uncertain),
            (AXError::AttributeUnsupported, Replacement::Uncertain),
        ] {
            assert_eq!(write_selection(Ok(true), || true, || error), result);
        }
    }

    #[test]
    fn selection_offsets_respect_utf16_and_nonempty_ranges() {
        let value = "会🚆go go";
        assert_eq!(selection_offset(value, 0), Some(0));
        assert_eq!(selection_offset(value, 2), None);
        assert_eq!(selection_offset(value, 3), Some("会🚆".len()));
        assert_eq!(selection_offset(value, 6), Some("会🚆go ".len()));
        assert_eq!(selection_offset(value, 8), None);
        assert_eq!(selection_offset(value, usize::MAX), None);
    }

    #[test]
    fn reconstructs_only_complete_selected_cells_in_document_order() {
        let raw = "内建屏 2×虚拟扩展屏 1×\u{fffc}预览 PDF";
        let mut cells = ["内建屏 2×", "虚拟扩展屏 1×", "\u{fffc}预览 PDF"].into_iter();
        assert_eq!(
            reflow_selection(raw, || cells.next().map(str::to_owned)).as_deref(),
            Some("内建屏 2×\n虚拟扩展屏 1×\n预览 PDF")
        );
        for invalid in [
            "",
            "预览 PDF",
            "内建屏 2×",
            "内建屏 2×虚拟扩展屏 1×\u{fffc}预览 PDF后续内容",
        ] {
            assert_eq!(reflow_selection(raw, || Some(invalid.into())), None);
        }
    }

    #[test]
    fn selection_bar_omits_inline_objects_in_rich_conversations() {
        let raw = "✅ 通过\u{fffc}\u{fffc}每个应用\n录像示例　\u{fffc}修复前 · \u{fffc}修复后";
        assert_eq!(
            selection_bar_text(raw).as_deref(),
            Some("✅ 通过 每个应用\n录像示例　修复前 · 修复后")
        );
        assert_eq!(normalize(raw).as_deref(), Some(raw));
    }

    #[test]
    fn selection_bar_ignores_object_only_ranges_and_preserves_text_layout() {
        assert_eq!(selection_bar_text(" \u{fffc}\n\u{fffc} "), None);
        for raw in ["  A\t👩‍💻\nB ", "\u{fffc} A\t👩‍💻\u{fffc}\nB \u{fffc}"] {
            assert_eq!(selection_bar_text(raw).as_deref(), Some("A\t👩‍💻\nB"));
        }
    }

    #[test]
    fn reject_placeholder_bounds_but_accept_displays_left_of_primary() {
        let r = AxRect {
            x: -949.,
            y: -42.,
            width: 423.,
            height: 29.,
        };
        assert!(valid_selection(&r));
        assert!(!valid_selection(&AxRect {
            x: 0.,
            y: 820.,
            width: 0.,
            height: 0.
        }));
        assert!(!valid_selection(&AxRect { height: 0., ..r }));
        assert!(!valid_selection(&AxRect {
            width: f64::INFINITY,
            ..r
        }));
        assert!(!valid_selection(&AxRect { x: f64::NAN, ..r }));
    }
}
