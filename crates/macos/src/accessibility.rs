//! Native semantics for custom-drawn controls, scoped to a single window.
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ops::Range,
    rc::Rc,
};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSAccessibilityElement,
    NSAccessibilityFocusedUIElementChangedNotification, NSAccessibilityLayoutChangedNotification,
    NSAccessibilityPostNotification, NSAccessibilitySecureTextFieldSubrole,
    NSAccessibilitySelectedTextChangedNotification, NSAccessibilityStaticTextRole,
    NSAccessibilityTextAreaRole, NSAccessibilityTextFieldRole,
    NSAccessibilityValueChangedNotification, NSApplication, NSView,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSNotFound, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize,
    NSString,
};

use crate::ax::AxRect;

/// Editors publish only the value the user can read. Credential fields
/// receive no value or caret metadata, even when a screen reader is attached.
pub struct Editor {
    pub multiline: bool,
    pub secure: bool,
    pub content: Option<(String, Range<usize>)>,
    pub layout: Option<Box<dyn TextLayout>>,
    pub edit: Rc<dyn Fn(Edit)>,
}

pub enum Edit {
    Value(String),
    Selection(Range<usize>),
    Replace(String),
}

impl Editor {
    fn editable(&self) -> bool {
        !self.secure && self.content.is_some()
    }
}

/// Layout queries run lazily, after the editor has shaped and scrolled its text.
/// Coordinates are relative to the top left of the GPUI content view. Indexes
/// and ranges use UTF-16 throughout, as required by AppKit.
pub trait TextLayout {
    fn lines(&self, text: &str) -> Option<TextLines>;
    fn frame(&self, text: &str, range: Range<usize>) -> Option<AxRect>;
    fn index(&self, text: &str, x: f64, y: f64) -> Option<usize>;
}

pub struct TextLines {
    starts: Vec<usize>,
    visible: Range<usize>,
}

impl TextLines {
    /// Convert the shaped rows' UTF-8 byte offsets to AppKit's UTF-16 indexes
    /// in a single pass. Both hard and soft line breaks count as rows.
    pub fn from_layout(
        text: &str,
        byte_starts: impl IntoIterator<Item = usize>,
        visible_rows: Range<usize>,
    ) -> Option<Self> {
        let mut starts = Vec::new();
        let mut previous = 0;
        let mut units = 0;
        for index in byte_starts {
            units += text.get(previous..index)?.encode_utf16().count();
            starts.push(units);
            previous = index;
        }
        if starts.first() != Some(&0) || visible_rows.start > visible_rows.end {
            return None;
        }
        units += text.get(previous..)?.encode_utf16().count();
        let visible = *starts.get(visible_rows.start)?
            ..starts.get(visible_rows.end).copied().unwrap_or(units);
        Some(Self { starts, visible })
    }

    fn logical(text: &str) -> Self {
        let mut starts = vec![0];
        let mut units = 0;
        for ch in text.chars() {
            units += ch.len_utf16();
            if ch == '\n' {
                starts.push(units);
            }
        }
        Self {
            starts,
            visible: 0..units,
        }
    }

    fn line_for_index(&self, index: usize) -> isize {
        self.starts.partition_point(|&start| start <= index) as isize - 1
    }
}

// NSRange can come directly from a client. Reject overflowing requests and
// either endpoint landing between the two UTF-16 units of a single scalar.
fn valid_range(text: &NSString, range: NSRange) -> bool {
    let length = text.length();
    let boundary = |index| {
        index == length
            || (index < length && !matches!(text.characterAtIndex(index), 0xdc00..=0xdfff))
    };
    range
        .location
        .checked_add(range.length)
        .is_some_and(|end| boundary(end) && boundary(range.location))
}

const INVALID_RANGE: NSRange = NSRange::new(NSNotFound as usize, 0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Button,
    Label,
    Field,
    Area,
    Secret,
}

pub struct Control {
    pub editor: Option<Editor>,
    pub focused: bool,
    /// Moving focus and pressing a button must remain separate actions.
    pub focus: Option<Rc<dyn Fn()>>,
    pub label: String,
    pub bounds: AxRect,
    pub press: Option<Rc<dyn Fn()>>,
}

struct Properties {
    role: Role,
    focused: Cell<bool>,
    label: String,
    focus: RefCell<Option<Rc<dyn Fn()>>>,
    press: RefCell<Option<Rc<dyn Fn()>>>,
    editor: RefCell<Option<Editor>>,
}

impl Properties {
    fn invoke(&self) -> bool {
        let action = self.press.borrow().clone();
        if let Some(press) = action {
            press();
            true
        } else {
            false
        }
    }
}

define_class!(
    // SAFETY: the element lives entirely on AppKit's main thread and exposes
    // the standard NSAccessibility press and focus actions.
    #[unsafe(super = NSAccessibilityElement)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Properties]
    #[name = "RiboTranAccessibleControl"]
    struct Element;

    unsafe impl NSObjectProtocol for Element {}

    impl Element {
        #[unsafe(method(isAccessibilityFocused))]
        fn is_focused(&self) -> bool { self.ivars().focused.get() }

        #[unsafe(method(setAccessibilityFocused:))]
        fn set_focused(&self, focused: bool) {
            let action = self.ivars().focus.borrow().clone();
            if focused && let Some(focus) = action {
                focus();
            }
        }

        #[unsafe(method(isAccessibilitySelectorAllowed:))]
        fn allows(&self, selector: Sel) -> bool {
            if selector == sel!(setAccessibilityFocused:) {
                self.ivars().focus.borrow().is_some()
            } else if selector == sel!(accessibilityPerformPress) {
                self.ivars().press.borrow().is_some()
            } else if selector == sel!(setAccessibilityValue:)
                || selector == sel!(setAccessibilitySelectedTextRange:)
                || selector == sel!(setAccessibilitySelectedText:)
                || selector == sel!(accessibilityStringForRange:)
                || selector == sel!(accessibilityAttributedStringForRange:)
                || selector == sel!(accessibilityLineForIndex:)
                || selector == sel!(accessibilityRangeForLine:)
                || selector == sel!(accessibilityRangeForIndex:)
                || selector == sel!(accessibilityVisibleCharacterRange)
                || selector == sel!(accessibilityInsertionPointLineNumber)
            {
                self.ivars().editor.borrow().as_ref().is_some_and(Editor::editable)
            } else if selector == sel!(accessibilityFrameForRange:)
                || selector == sel!(accessibilityRangeForPosition:)
            {
                self.ivars().editor.borrow().as_ref().is_some_and(|e| e.editable() && e.layout.is_some())
            } else {
                // SAFETY: AppKit supplies a valid selector. Preserve its ordinary
                // handling of navigation, press and all other attributes.
                unsafe { msg_send![super(self), isAccessibilitySelectorAllowed: selector] }
            }
        }

        #[unsafe(method_id(accessibilityStringForRange:))]
        fn string_for_range(&self, range: NSRange) -> Option<Retained<NSString>> {
            self.substring(range)
        }

        #[unsafe(method_id(accessibilityAttributedStringForRange:))]
        fn attributed_string(&self, range: NSRange) -> Option<Retained<NSAttributedString>> {
            self.substring(range).map(|value| NSAttributedString::initWithString(NSAttributedString::alloc(), &value))
        }

        #[unsafe(method(accessibilityRangeForIndex:))]
        fn range_for_index(&self, index: isize) -> NSRange {
            self.character(index as usize)
        }

        #[unsafe(method(accessibilityRangeForLine:))]
        fn range_for_line(&self, line: isize) -> NSRange {
            let line = line as usize;
            let Some(lines) = self.lines() else { return INVALID_RANGE; };
            let Some(&start) = lines.starts.get(line) else { return INVALID_RANGE; };
            let end = lines.starts.get(line + 1).copied().unwrap_or(self.accessibilityNumberOfCharacters() as usize);
            NSRange::new(start, end.saturating_sub(start))
        }

        #[unsafe(method(accessibilityLineForIndex:))]
        fn line_for_index(&self, index: isize) -> isize {
            if index < 0 || index > self.accessibilityNumberOfCharacters() {
                return NSNotFound;
            }
            self.lines().map_or(NSNotFound, |lines| lines.line_for_index(index as usize))
        }

        #[unsafe(method(accessibilityInsertionPointLineNumber))]
        fn insertion_line(&self) -> isize {
            self.lines().map_or(NSNotFound, |lines| lines.line_for_index(self.accessibilitySelectedTextRange().location))
        }

        #[unsafe(method(accessibilityVisibleCharacterRange))]
        fn visible_characters(&self) -> NSRange {
            self.lines().map(|lines| NSRange::from(lines.visible)).unwrap_or_default()
        }

        #[unsafe(method(accessibilityFrameForRange:))]
        fn frame_for_range(&self, range: NSRange) -> NSRect {
            self.screen_frame(range).unwrap_or_default()
        }

        #[unsafe(method(accessibilityRangeForPosition:))]
        fn range_for_position(&self, point: NSPoint) -> NSRange {
            self.screen_index(point).map_or(INVALID_RANGE, |index| self.character(index))
        }

        // Apply writes to the actual GPUI editor. Updating only AppKit's
        // NSAccessibilityElement would leave a screen reader editing a copy.
        #[unsafe(method(setAccessibilityValue:))]
        fn set_value(&self, value: Option<&AnyObject>) {
            if let Some(edit) = self.edit_action()
                && let Some(text) = value.and_then(|v| v.downcast_ref::<NSString>())
            {
                edit(Edit::Value(text.to_string()));
            }
        }

        #[unsafe(method(setAccessibilitySelectedTextRange:))]
        fn set_selection(&self, range: NSRange) {
            if let Some(edit) = self.edit_action()
                && let Some(value) = self.text()
                && valid_range(&value, range)
            {
                edit(Edit::Selection(range.into()));
            }
        }

        #[unsafe(method(setAccessibilitySelectedText:))]
        fn replace_selection(&self, value: Option<&NSString>) {
            if let Some(edit) = self.edit_action()
                && let Some(text) = value
            {
                edit(Edit::Replace(text.to_string()));
            }
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn press(&self) -> bool {
            self.ivars().invoke()
        }
    }
);

impl Element {
    fn edit_action(&self) -> Option<Rc<dyn Fn(Edit)>> {
        // Release the RefCell before invoking a callback that can repaint.
        self.ivars()
            .editor
            .borrow()
            .as_ref()
            .filter(|field| field.editable())
            .map(|field| field.edit.clone())
    }

    fn text(&self) -> Option<Retained<NSString>> {
        self.accessibilityValue()?.downcast::<NSString>().ok()
    }

    fn substring(&self, range: NSRange) -> Option<Retained<NSString>> {
        let text = self.text()?;
        valid_range(&text, range).then(|| text.substringWithRange(range))
    }

    fn character(&self, index: usize) -> NSRange {
        match self.text() {
            Some(text) if index < text.length() => {
                text.rangeOfComposedCharacterSequenceAtIndex(index)
            }
            Some(text) if index == text.length() => NSRange::new(index, 0),
            _ => INVALID_RANGE,
        }
    }

    fn lines(&self) -> Option<TextLines> {
        let field = self.ivars().editor.borrow();
        let field = field.as_ref()?;
        let (text, _) = field.content.as_ref()?;
        Some(
            field
                .layout
                .as_ref()
                .and_then(|layout| layout.lines(text))
                .unwrap_or_else(|| TextLines::logical(text)),
        )
    }

    fn screen_frame(&self, range: NSRange) -> Option<NSRect> {
        if !valid_range(&*self.text()?, range) {
            return None;
        }
        let view = self.accessibilityParent()?.downcast::<NSView>().ok()?;
        let bounds = {
            let field = self.ivars().editor.borrow();
            let field = field.as_ref()?;
            let (text, _) = field.content.as_ref()?;
            field.layout.as_ref()?.frame(text, range.into())?
        };
        let frame = parent_frame(&view, bounds);
        Some(match view.window() {
            Some(window) => window.convertRectToScreen(view.convertRect_toView(frame, None)),
            None => frame,
        })
    }

    fn screen_index(&self, point: NSPoint) -> Option<usize> {
        if !point.x.is_finite() || !point.y.is_finite() {
            return None;
        }
        let view = self.accessibilityParent()?.downcast::<NSView>().ok()?;
        let point = match view.window() {
            Some(window) => view.convertPoint_fromView(window.convertPointFromScreen(point), None),
            None => point,
        };
        let y = if view.isFlipped() {
            point.y
        } else {
            view.bounds().size.height - point.y
        };
        let field = self.ivars().editor.borrow();
        let field = field.as_ref()?;
        let (text, _) = field.content.as_ref()?;
        field.layout.as_ref()?.index(text, point.x, y)
    }

    fn detach(&self) {
        self.ivars().focus.take();
        self.ivars().press.take();
        self.ivars().focused.set(false);
        if self.ivars().editor.take().is_some() {
            // An AX client may retain a removed field. Clear AppKit's copy
            // as well as the Rust snapshot before publishing the next tree.
            self.setAccessibilityNumberOfCharacters(0);
            // SAFETY: these are the same nullable AppKit setters used by update.
            unsafe {
                let _: () = msg_send![super(self), setAccessibilityValue: None::<&NSString>];
                let _: () = msg_send![super(self), setAccessibilitySelectedText: None::<&NSString>];
                let _: () =
                    msg_send![super(self), setAccessibilitySelectedTextRange: NSRange::default()];
            }
        }
        self.setAccessibilityEnabled(false);
    }
}

fn parent_frame(view: &NSView, bounds: AxRect) -> NSRect {
    let y = if view.isFlipped() {
        bounds.y
    } else {
        view.bounds().size.height - bounds.y - bounds.height
    };
    NSRect::new(
        NSPoint::new(bounds.x, y),
        NSSize::new(bounds.width, bounds.height),
    )
}

#[derive(Default)]
pub struct Tree {
    children: Vec<Retained<Element>>,
    key_control: Option<Retained<Element>>,
}

impl Tree {
    fn clear_focus(&mut self) {
        let Some(old) = self.key_control.take() else {
            return;
        };
        let app = NSApplication::sharedApplication(old.mtm());
        // Another window may have gained focus before this one resigned it.
        if app
            .accessibilityApplicationFocusedUIElement()
            .is_some_and(|current| std::ptr::eq(&*current, &*old as &AnyObject))
        {
            // SAFETY: restore AppKit's normal first responder lookup.
            unsafe { app.setAccessibilityApplicationFocusedUIElement(None) };
        }
    }

    /// Reuse unchanged elements so hovering or repainting doesn't interrupt
    /// navigation. A removed element must never invoke an obsolete action.
    ///
    /// # Safety
    /// `ns_view` must be the live GPUI content view for this tree.
    pub unsafe fn update(&mut self, ns_view: *mut c_void, controls: Vec<Control>) {
        let Some(marker) = MainThreadMarker::new() else {
            return;
        };
        // SAFETY: the caller holds the window alive through this update.
        let view = unsafe { &*ns_view.cast::<NSView>() };
        let mut previous = std::mem::take(&mut self.children);
        let mut changed = previous.len() != controls.len();
        let mut focused = None;
        let window = view.window();
        let key = window.as_ref().is_none_or(|w| w.isKeyWindow());
        for Control {
            label,
            bounds,
            press,
            focus,
            focused: active,
            editor,
        } in controls
        {
            let role = match &editor {
                Some(e) if e.secure => Role::Secret,
                Some(e) if e.multiline => Role::Area,
                Some(_) => Role::Field,
                None if press.is_some() => Role::Button,
                None => Role::Label,
            };
            let same =
                |el: &Retained<Element>| el.ivars().label == label && el.ivars().role == role;
            let element = if let Some(i) = previous.iter().position(same) {
                changed |= i != 0;
                previous.remove(i)
            } else {
                changed = true;
                let label_text = NSString::from_str(&label);
                let obj = Element::alloc(marker).set_ivars(Properties {
                    label,
                    role,
                    focused: Cell::new(false),
                    focus: RefCell::default(),
                    press: RefCell::default(),
                    editor: RefCell::default(),
                });
                // SAFETY: normal superclass initializer. The parent is the
                // NSView containing the control, the role constants are static.
                let element: Retained<Element> = unsafe { msg_send![super(obj), init] };
                unsafe {
                    element.setAccessibilityParent(Some(view));
                    element.setAccessibilityRole(Some(match role {
                        Role::Button => NSAccessibilityButtonRole,
                        Role::Label => NSAccessibilityStaticTextRole,
                        Role::Field | Role::Secret => NSAccessibilityTextFieldRole,
                        Role::Area => NSAccessibilityTextAreaRole,
                    }));
                    if role == Role::Secret {
                        element
                            .setAccessibilitySubrole(Some(NSAccessibilitySecureTextFieldSubrole));
                    }
                }
                element.setAccessibilityElement(true);
                element.setAccessibilityEnabled(true);
                element.setAccessibilityLabel(Some(&label_text));
                element
            };
            element.ivars().press.replace(press);
            element.ivars().focus.replace(focus);
            let active = key && active;
            let gained_focus = !element.ivars().focused.replace(active) && active;
            if let Some(mut field) = editor {
                if field.secure {
                    field.content = None;
                }
                if field.content.is_none() {
                    field.layout = None;
                }
                let old = element.ivars().editor.take();
                let previous_content = old.as_ref().and_then(|e| e.content.as_ref());
                let new_content = field.content.as_ref();
                let text_changed = previous_content.map(|v| &v.0) != new_content.map(|v| &v.0);
                let moved = previous_content.map(|v| &v.1) != new_content.map(|v| &v.1);
                // SAFETY: update the AppKit snapshot through the superclass so
                // these writes never trigger another edit in GPUI.
                unsafe {
                    if text_changed {
                        let value = new_content.map(|(text, _)| NSString::from_str(text));
                        element.setAccessibilityNumberOfCharacters(
                            value.as_ref().map_or(0, |s| s.length() as isize),
                        );
                        let _: () =
                            msg_send![super(&*element), setAccessibilityValue: value.as_deref()];
                    }
                    if moved || text_changed {
                        let value = element
                            .accessibilityValue()
                            .and_then(|s| s.downcast::<NSString>().ok());
                        let range = value
                            .as_ref()
                            .zip(new_content)
                            .filter(|(s, (_, r))| {
                                r.start <= r.end && valid_range(s, NSRange::from(r.clone()))
                            })
                            .map(|(_, (_, r))| NSRange::from(r.clone()))
                            .unwrap_or_default();
                        let selected = value.as_ref().map(|s| s.substringWithRange(range));
                        let _: () = msg_send![super(&*element),
                            setAccessibilitySelectedText: selected.as_deref()];
                        let _: () =
                            msg_send![super(&*element), setAccessibilitySelectedTextRange: range];
                    }
                }
                if active && (gained_focus || text_changed || moved) {
                    focused = Some((element.clone(), gained_focus, text_changed, moved));
                }
                element.ivars().editor.replace(Some(field));
            } else if gained_focus {
                focused = Some((element.clone(), true, false, false));
            }
            element.setAccessibilityFrameInParentSpace(parent_frame(view, bounds));
            self.children.push(element);
        }
        for old in previous {
            old.detach();
        }
        if changed {
            let children = self
                .children
                .iter()
                .map(|el| &***el as &AnyObject)
                .collect::<Vec<_>>();
            let array = NSArray::from_slice(&children);
            // SAFETY: the array contains only accessible children of this view.
            unsafe {
                view.setAccessibilityChildren((!children.is_empty()).then_some(&array));
                NSAccessibilityPostNotification(view, NSAccessibilityLayoutChangedNotification);
            }
        }
        if self
            .key_control
            .as_deref()
            .is_some_and(|e| !e.ivars().focused.get())
        {
            self.clear_focus();
        }
        if let Some((field, gained_focus, text_changed, moved)) = focused {
            // SAFETY: the element is retained and already present in the tree.
            unsafe {
                if gained_focus {
                    // The GPUI content view is AppKit's first responder for
                    // all custom controls. Tell clients which one it owns.
                    if window.is_some() {
                        NSApplication::sharedApplication(marker)
                            .setAccessibilityApplicationFocusedUIElement(Some(&field));
                        self.key_control = Some(field.clone());
                    }
                    NSAccessibilityPostNotification(
                        &field,
                        NSAccessibilityFocusedUIElementChangedNotification,
                    );
                } else {
                    if text_changed {
                        NSAccessibilityPostNotification(
                            &field,
                            NSAccessibilityValueChangedNotification,
                        );
                    }
                    if moved {
                        NSAccessibilityPostNotification(
                            &field,
                            NSAccessibilitySelectedTextChangedNotification,
                        );
                    }
                }
            }
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.clear_focus();
        for element in &self.children {
            element.detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_ranges_respect_utf16_boundaries_and_overflow() {
        let text = NSString::from_str("A🌏中");
        for range in [0..1, 1..3, 3..4, 0..4, 4..4] {
            assert!(valid_range(&text, range.into()));
        }
        for range in [0..2, 2..3, 2..2, 1..5, 5..5] {
            assert!(!valid_range(&text, range.into()));
        }
        assert!(!valid_range(&text, NSRange::new(usize::MAX, 3)));
        assert!(!valid_range(&text, INVALID_RANGE));
    }

    #[test]
    fn logical_lines_keep_blank_lines_and_trailing_caret() {
        let lines = TextLines::logical("A🌏\r\n\n中\n");
        assert_eq!(lines.starts, [0, 5, 6, 8]);
        assert_eq!(lines.visible, 0..8);
        assert_eq!(lines.line_for_index(4), 0);
        assert_eq!(lines.line_for_index(5), 1);
        assert_eq!(lines.line_for_index(6), 2);
        assert_eq!(lines.line_for_index(8), 3);
        assert_eq!(TextLines::logical("").line_for_index(0), 0);
    }

    #[test]
    fn scrolled_wrapped_rows_use_utf16_and_reject_stale_layout_offsets() {
        let text = "A🌏中\nB\n";
        let lines = TextLines::from_layout(text, [0, 1, 9, 11], 1..3).unwrap();
        assert_eq!(lines.starts, [0, 1, 5, 7]);
        assert_eq!(lines.visible, 1..7);
        assert_eq!(lines.line_for_index(2), 1);
        assert_eq!(lines.line_for_index(5), 2);
        assert_eq!(
            TextLines::from_layout(text, [0, 9], 1..8).unwrap().visible,
            5..7
        );
        assert!(TextLines::from_layout(text, [0, 2], 0..1).is_none());
        assert!(TextLines::from_layout(text, [0, 9, 1], 0..1).is_none());
        assert!(TextLines::from_layout(text, [0, 12], 0..2).is_none());
        assert!(TextLines::from_layout(text, [1], 0..1).is_none());
        assert!(TextLines::from_layout(text, [0], 1..2).is_none());
    }
}
