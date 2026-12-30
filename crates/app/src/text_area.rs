//! A wrapped, multiline text editor with selection, IME and scrolling.
//!
//! GPUI ships a single-line example but no editor component, so this builds one from the
//! text system: `shape_text` gives wrapped lines, and the editor paints its own selection
//! and caret while `EntityInputHandler` routes text and marked-text input from AppKit.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClipboardItem, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, Hsla, InspectorElementId,
    IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, Render, ScrollDelta, ScrollWheelEvent, SharedString, Style, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative,
    size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::theme;

actions!(
    text_area,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        Up,
        Down,
        SelectUp,
        SelectDown,
        Home,
        End,
        SelectAll,
        InsertNewline,
        Paste,
        Cut,
    ]
);

#[derive(Clone, Debug)]
struct EditorLayout {
    text: SharedString,
    // Secret fields shape bullets only. Their byte offsets differ from the originals.
    secret_boundaries: Vec<usize>,
    lines: Vec<gpui::WrappedLine>,
    line_starts: Vec<usize>,
    line_height: Pixels,
    width: Pixels,
    content_height: Pixels,
    viewport_height: Pixels,
    bounds: Option<Bounds<Pixels>>,
}

impl EditorLayout {
    fn display_offset(&self, index: usize) -> usize {
        if self.secret_boundaries.is_empty() {
            return index;
        }
        self.secret_boundaries
            .partition_point(|offset| *offset <= index)
            .saturating_sub(1)
            * '•'.len_utf8()
    }

    fn source_offset(&self, index: usize) -> usize {
        if self.secret_boundaries.is_empty() {
            return index;
        }
        self.secret_boundaries[(index / '•'.len_utf8()).min(self.secret_boundaries.len() - 1)]
    }

    fn line_for_index(&self, index: usize) -> (usize, usize) {
        let mut line_index = 0;
        for (candidate, start) in self.line_starts.iter().enumerate() {
            if *start <= index {
                line_index = candidate;
            } else {
                break;
            }
        }
        let start = self.line_starts.get(line_index).copied().unwrap_or(0);
        (line_index, index.saturating_sub(start))
    }

    fn line_top(&self, line_index: usize) -> Pixels {
        let mut top = px(0.);
        for line in self.lines.iter().take(line_index) {
            top += line.size(self.line_height).height;
        }
        top
    }

    fn point_for_index(&self, index: usize) -> Point<Pixels> {
        let (line_index, within) = self.line_for_index(self.display_offset(index));
        let Some(line) = self.lines.get(line_index) else {
            return point(px(0.), px(0.));
        };
        let within = within.min(line.len());
        let local = line
            .position_for_index(within, self.line_height)
            .unwrap_or(point(px(0.), px(0.)));
        point(local.x, self.line_top(line_index) + local.y)
    }

    fn index_for_point(&self, position: Point<Pixels>) -> usize {
        self.index_at(position, true)
    }

    fn index_at(&self, position: Point<Pixels>, nearest_caret: bool) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let mut top = px(0.);
        for (line_index, line) in self.lines.iter().enumerate() {
            let line_height = line.size(self.line_height).height;
            let bottom = top + line_height;
            if position.y < bottom || line_index + 1 == self.lines.len() {
                let within = if position.y < top {
                    point(position.x, px(0.))
                } else {
                    point(position.x, (position.y - top).max(px(0.)))
                };
                let index = if nearest_caret {
                    line.closest_index_for_position(within, self.line_height)
                } else {
                    line.index_for_position(within, self.line_height)
                }
                // GPUI returns the nearest line edge in Err when the point
                // falls outside the glyphs. The right margin means line end.
                .unwrap_or_else(std::convert::identity);
                return self.source_offset(self.line_starts[line_index] + index.min(line.len()));
            }
            top = bottom;
        }
        self.source_offset(self.text.len())
    }

    fn selection_rects(
        &self,
        selection: &Range<usize>,
        scroll_offset: Pixels,
        color: Hsla,
    ) -> Vec<PaintQuad> {
        let mut quads = Vec::new();
        if selection.is_empty() {
            return quads;
        }
        let selection = self.display_offset(selection.start)..self.display_offset(selection.end);
        let mut top = px(0.);
        for (line_index, line) in self.lines.iter().enumerate() {
            let line_start = self.line_starts[line_index];
            let line_end = line_start + line.len();
            let line_height = line.size(self.line_height).height;
            let covers_line = selection.start <= line_start && selection.end > line_end;
            let a = selection.start.max(line_start).min(line_end);
            let b = selection.end.min(line_end).max(a);
            if a == b && !covers_line {
                top += line_height;
                continue;
            }
            let start_point = line
                .position_for_index(a - line_start, self.line_height)
                .unwrap_or(point(px(0.), px(0.)));
            let end_point = line
                .position_for_index(b - line_start, self.line_height)
                .unwrap_or_else(|| point(self.width, line_height - self.line_height));
            let sublines = ((line_height / self.line_height).round() as usize).max(1);
            for subline in 0..sublines {
                let subline_top = self.line_height * subline as f32;
                let subline_bottom = subline_top + self.line_height;
                if start_point.y >= subline_bottom {
                    continue;
                }
                if end_point.y < subline_top {
                    break;
                }
                let start_x = if covers_line || start_point.y < subline_top {
                    px(0.)
                } else {
                    start_point.x
                };
                let end_x = if covers_line || end_point.y >= subline_bottom {
                    self.width
                } else {
                    end_point.x
                };
                if end_x <= start_x {
                    continue;
                }
                quads.push(fill(
                    Bounds::new(
                        point(start_x, top + subline_top - scroll_offset),
                        size(end_x - start_x, self.line_height),
                    ),
                    color,
                ));
            }
            top += line_height;
        }
        quads
    }
}

#[cfg(target_os = "macos")]
struct AccessibleLayout {
    layout: Rc<RefCell<Option<EditorLayout>>>,
    scroll_offset: Pixels,
}

#[cfg(target_os = "macos")]
impl AccessibleLayout {
    fn current(&self, text: &str) -> Option<std::cell::Ref<'_, EditorLayout>> {
        let value = self.layout.try_borrow().ok()?;
        std::cell::Ref::filter_map(value, |v| {
            v.as_ref().filter(|l| {
                l.secret_boundaries.is_empty() && l.bounds.is_some() && l.text.as_ref() == text
            })
        })
        .ok()
    }
}

#[cfg(target_os = "macos")]
impl crate::platform::accessibility::TextLayout for AccessibleLayout {
    fn lines(&self, text: &str) -> Option<crate::platform::accessibility::TextLines> {
        let layout = self.current(text)?;
        let starts = layout
            .lines
            .iter()
            .zip(&layout.line_starts)
            .flat_map(|(line, &base)| {
                let wraps = line
                    .wrap_boundaries()
                    .iter()
                    .map(move |b| base + line.runs()[b.run_ix].glyphs[b.glyph_ix].index);
                std::iter::once(base).chain(wraps)
            });
        let first = (self.scroll_offset / layout.line_height).floor() as usize;
        let after =
            ((self.scroll_offset + layout.viewport_height) / layout.line_height).ceil() as usize;
        crate::platform::accessibility::TextLines::from_layout(text, starts, first..after)
    }

    fn frame(&self, text: &str, range: Range<usize>) -> Option<crate::platform::ax::AxRect> {
        let layout = self.current(text)?;
        let bounds = layout.bounds?;
        let range = range_from_utf16(text, &range);
        let mut start = layout.point_for_index(range.start);
        let end = layout.point_for_index(range.end);
        // At a wrap GPUI's caret belongs to the previous row. A character
        // starting there belongs to the next row.
        if start.y < end.y {
            let (line, within) = layout.line_for_index(range.start);
            let line = layout.lines.get(line)?;
            if line
                .wrap_boundaries()
                .iter()
                .any(|b| line.runs()[b.run_ix].glyphs[b.glyph_ix].index == within)
            {
                start = point(px(0.), start.y + layout.line_height);
            }
        }
        let (x, width) = if start.y == end.y {
            (start.x.min(end.x), (end.x - start.x).abs().max(px(1.)))
        } else {
            (px(0.), bounds.size.width)
        };
        Some(crate::platform::ax::AxRect {
            x: f32::from(bounds.left() + x).into(),
            y: f32::from(bounds.top() + start.y - self.scroll_offset).into(),
            width: f32::from(width).into(),
            height: f32::from(end.y - start.y + layout.line_height).into(),
        })
    }

    fn index(&self, text: &str, x: f64, y: f64) -> Option<usize> {
        let layout = self.current(text)?;
        let bounds = layout.bounds?;
        let position = point(px(x as f32), px(y as f32));
        if !bounds.contains(&position) {
            return None;
        }
        let local = point(
            position.x - bounds.left(),
            position.y - bounds.top() + self.scroll_offset,
        );
        Some(offset_to_utf16(text, layout.index_at(local, false)))
    }
}

pub struct TextArea {
    focus_handle: FocusHandle,
    secret: bool,
    #[cfg(target_os = "macos")]
    ax_label: Option<&'static str>,
    #[cfg(target_os = "macos")]
    hide_value: bool,
    text: String,
    selection: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    placeholder: SharedString,
    layout: Rc<RefCell<Option<EditorLayout>>>,
    scroll_offset: Pixels,
    max_height: Pixels,
    is_selecting: bool,
    highlight: Option<Range<usize>>,
}

impl TextArea {
    pub fn new(
        placeholder: impl Into<SharedString>,
        max_height: Pixels,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            secret: false,
            #[cfg(target_os = "macos")]
            ax_label: None,
            #[cfg(target_os = "macos")]
            hide_value: false,
            text: String::new(),
            selection: 0..0,
            selection_reversed: false,
            marked_range: None,
            placeholder: placeholder.into(),
            layout: Rc::new(RefCell::new(None)),
            scroll_offset: px(0.),
            max_height,
            is_selecting: false,
            highlight: None,
        }
    }

    pub fn accessibility(self, name: &'static str, hide_value: bool) -> Self {
        #[cfg(target_os = "macos")]
        {
            let mut input = self;
            input.ax_label = Some(name);
            input.hide_value = hide_value;
            input
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (name, hide_value);
            self
        }
    }

    pub fn secret(mut self, secret: bool) -> Self {
        self.secret = secret;
        self
    }

    pub fn set_max_height(&mut self, height: Pixels, cx: &mut gpui::Context<Self>) {
        if self.max_height != height {
            self.max_height = height;
            self.scroll_offset = px(0.);
            cx.notify();
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// While an input method is composing, the visible text is still a candidate.
    pub fn is_composing(&self) -> bool {
        self.marked_range.is_some()
    }

    pub fn set_placeholder(&mut self, hint: &'static str, cx: &mut gpui::Context<Self>) {
        if self.placeholder.as_ref() != hint {
            self.placeholder = hint.into();
            cx.notify();
        }
    }

    pub fn highlight(&mut self, phrase: Option<&str>, cx: &mut gpui::Context<Self>) {
        self.highlight = phrase
            .filter(|s| !s.is_empty())
            .and_then(|s| self.text.find(s).map(|i| i..i + s.len()));
        cx.notify();
    }

    pub fn selected_text(&self) -> Option<String> {
        if self.secret || self.selection.is_empty() {
            return None;
        }
        let start = self.selection.start.min(self.text.len());
        let end = self.selection.end.min(self.text.len());
        let start = floor_char_boundary(&self.text, start);
        let end = floor_char_boundary(&self.text, end);
        if start >= end {
            None
        } else {
            Some(self.text[start..end].to_string())
        }
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut gpui::Context<Self>) {
        self.highlight = None;
        self.text = text.into();
        self.selection = self.text.len()..self.text.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.scroll_offset = px(0.);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut gpui::Context<Self>) {
        self.set_text(String::new(), cx);
    }

    pub fn select_all(&mut self, cx: &mut gpui::Context<Self>) {
        self.selection = 0..self.text.len();
        self.selection_reversed = false;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    #[cfg(target_os = "macos")]
    fn accessible_edit(
        &mut self,
        edit: crate::platform::accessibility::Edit,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::platform::accessibility::Edit;
        if self.secret || self.hide_value {
            return;
        }
        self.focus(window);
        match edit {
            Edit::Value(text) => self.set_text(text, cx),
            Edit::Replace(text) => self.replace_selection(&text, cx),
            Edit::Selection(range) => {
                self.selection = range_from_utf16(&self.text, &range);
                self.selection_reversed = false;
                self.marked_range = None;
                self.ensure_cursor_visible();
                cx.notify();
            }
        }
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selection.start
        } else {
            self.selection.end
        }
    }

    fn viewport_height(&self) -> Pixels {
        let layout = self.layout.borrow();
        layout
            .as_ref()
            .map(|layout| layout.viewport_height)
            .unwrap_or(self.max_height)
    }

    fn content_height(&self) -> Pixels {
        let layout = self.layout.borrow();
        layout
            .as_ref()
            .map(|layout| layout.content_height)
            .unwrap_or(px(0.))
    }

    fn ensure_cursor_visible(&mut self) {
        let cursor = self.cursor_offset();
        let point = {
            let layout = self.layout.borrow();
            let Some(layout) = layout.as_ref() else {
                return;
            };
            layout.point_for_index(cursor)
        };
        let viewport = self.viewport_height();
        if point.y < self.scroll_offset {
            self.scroll_offset = point.y;
        } else if point.y + self.max_line_height() > self.scroll_offset + viewport {
            self.scroll_offset = point.y + self.max_line_height() - viewport;
        }
        self.clamp_scroll();
    }

    fn max_line_height(&self) -> Pixels {
        self.layout
            .borrow()
            .as_ref()
            .map(|layout| layout.line_height)
            .unwrap_or(px(26.))
    }

    fn clamp_scroll(&mut self) {
        let maximum = (self.content_height() - self.viewport_height()).max(px(0.));
        self.scroll_offset = self.scroll_offset.clamp(px(0.), maximum);
    }

    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return 0;
        };
        let Some(bounds) = layout.bounds else {
            return 0;
        };
        if self.text.is_empty() {
            return 0;
        }
        let local = point(
            position.x - bounds.left(),
            position.y - bounds.top() + self.scroll_offset,
        );
        layout.index_for_point(local).min(self.text.len())
    }

    fn move_to(&mut self, offset: usize, extend: bool, cx: &mut gpui::Context<Self>) {
        let offset = floor_char_boundary(&self.text, offset.min(self.text.len()));
        if extend {
            (self.selection, self.selection_reversed) =
                extend_selection(&self.selection, self.selection_reversed, offset);
        } else {
            self.selection = offset..offset;
            self.selection_reversed = false;
        }
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn replace_selection(&mut self, text: &str, cx: &mut gpui::Context<Self>) {
        let start = self.selection.start.min(self.text.len());
        let end = self.selection.end.min(self.text.len());
        let start = floor_char_boundary(&self.text, start);
        let end = floor_char_boundary(&self.text, end);
        self.highlight = None;
        self.text.replace_range(start..end, text);
        let cursor = start + text.len();
        self.selection = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.text.len())
    }

    fn line_bounds_at(&self, offset: usize) -> (usize, usize) {
        let start = self.text[..offset]
            .rfind('\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let end = self.text[offset..]
            .find('\n')
            .map(|index| offset + index)
            .unwrap_or(self.text.len());
        (start, end)
    }

    fn move_vertically(&mut self, down: bool, extend: bool, cx: &mut gpui::Context<Self>) {
        let cursor = self.cursor_offset();
        let (x, y) = {
            let layout = self.layout.borrow();
            let Some(layout) = layout.as_ref() else {
                return;
            };
            let point = layout.point_for_index(cursor);
            (point.x, point.y)
        };
        let line_height = self.max_line_height();
        let target = if down {
            y + line_height
        } else {
            (y - line_height).max(px(0.))
        };
        let index = {
            let layout = self.layout.borrow();
            let Some(layout) = layout.as_ref() else {
                return;
            };
            layout.index_for_point(point(x, target))
        };
        self.move_to(index, extend, cx);
    }

    fn insert_newline(&mut self, _: &InsertNewline, _: &mut Window, cx: &mut gpui::Context<Self>) {
        if !self.secret && self.marked_range.is_none() {
            self.replace_selection("\n", cx);
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut gpui::Context<Self>) {
        if !self.selection.is_empty() {
            self.replace_selection("", cx);
        } else {
            let cursor = self.cursor_offset();
            if cursor > 0 {
                let previous = self.previous_boundary(cursor);
                self.selection = previous..cursor;
                self.replace_selection("", cx);
            }
        }
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut gpui::Context<Self>) {
        if !self.selection.is_empty() {
            self.replace_selection("", cx);
        } else {
            let cursor = self.cursor_offset();
            if cursor < self.text.len() {
                let next = self.next_boundary(cursor);
                self.selection = cursor..next;
                self.replace_selection("", cx);
            }
        }
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut gpui::Context<Self>) {
        let cursor = self.cursor_offset();
        let offset = if self.selection.is_empty() {
            self.previous_boundary(cursor)
        } else {
            self.selection.start
        };
        self.move_to(offset, false, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut gpui::Context<Self>) {
        let cursor = self.cursor_offset();
        let offset = if self.selection.is_empty() {
            self.next_boundary(cursor)
        } else {
            self.selection.end
        };
        self.move_to(offset, false, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut gpui::Context<Self>) {
        let cursor = self.cursor_offset();
        let offset = self.previous_boundary(cursor);
        self.move_to(offset, true, cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut gpui::Context<Self>) {
        let cursor = self.cursor_offset();
        let offset = self.next_boundary(cursor);
        self.move_to(offset, true, cx);
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut gpui::Context<Self>) {
        self.move_vertically(false, false, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut gpui::Context<Self>) {
        self.move_vertically(true, false, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut gpui::Context<Self>) {
        self.move_vertically(false, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut gpui::Context<Self>) {
        self.move_vertically(true, true, cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut gpui::Context<Self>) {
        let (start, _) = self.line_bounds_at(self.cursor_offset());
        self.move_to(start, false, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut gpui::Context<Self>) {
        let (_, end) = self.line_bounds_at(self.cursor_offset());
        self.move_to(end, false, cx);
    }

    fn select_all_action(&mut self, _: &SelectAll, _: &mut Window, cx: &mut gpui::Context<Self>) {
        self.select_all(cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut gpui::Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_selection(&text, cx);
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut gpui::Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.replace_selection("", cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.is_selecting = true;
        let offset = self.index_for_position(event.position);
        if event.modifiers.shift {
            self.move_to(offset, true, cx);
        } else {
            self.move_to(offset, false, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut gpui::Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.is_selecting {
            let offset = self.index_for_position(event.position);
            self.move_to(offset, true, cx);
        }
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y,
            ScrollDelta::Lines(delta) => self.max_line_height() * delta.y,
        };
        let before = self.scroll_offset;
        self.scroll_offset -= delta;
        self.clamp_scroll();
        if self.scroll_offset != before {
            // Let the outer pane take over only at the end of the editor.
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl Focusable for TextArea {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TextArea {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<String> {
        let range = range_from_utf16(&self.text, &range_utf16);
        actual_range.replace(range_to_utf16(&self.text, &range));
        if self.secret {
            return Some("•".repeat(self.text[range].encode_utf16().count()));
        }
        Some(self.text[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: range_to_utf16(&self.text, &self.selection),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| range_to_utf16(&self.text, range))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.marked_range.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(&self.text, range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selection.clone());
        let start = floor_char_boundary(&self.text, range.start.min(self.text.len()));
        let end = floor_char_boundary(&self.text, range.end.min(self.text.len()));
        self.highlight = None;
        self.text.replace_range(start..end, new_text);
        let cursor = start + new_text.len();
        self.selection = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(&self.text, range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selection.clone());
        let start = floor_char_boundary(&self.text, range.start.min(self.text.len()));
        let end = floor_char_boundary(&self.text, range.end.min(self.text.len()));
        self.highlight = None;
        self.text.replace_range(start..end, new_text);
        self.marked_range = if new_text.is_empty() {
            None
        } else {
            Some(start..start + new_text.len())
        };
        self.selection = new_selected_range_utf16
            .as_ref()
            .map(|range| {
                let range = range_from_utf16(new_text, range);
                start + range.start..start + range.end
            })
            .unwrap_or_else(|| {
                let cursor = start + new_text.len();
                cursor..cursor
            });
        self.selection_reversed = false;
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = range_from_utf16(&self.text, &range_utf16);
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        let start = layout.point_for_index(range.start);
        let end = layout.point_for_index(range.end);
        let line_height = layout.line_height;
        Some(Bounds::from_corners(
            point(
                bounds.left() + start.x,
                bounds.top() + start.y - self.scroll_offset,
            ),
            point(
                bounds.left() + end.x,
                bounds.top() + end.y - self.scroll_offset + line_height,
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<usize> {
        let index = self.index_for_position(point);
        Some(range_to_utf16(&self.text, &(index..index)).start)
    }
}

struct TextAreaElement {
    input: Entity<TextArea>,
}

struct PrepaintState {
    selection: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
}

impl IntoElement for TextAreaElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextAreaElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style
            .line_height
            .to_pixels(font_size.into(), window.rem_size());
        let mut secret_boundaries = Vec::new();
        let (display_text, placeholder) = if input.text.is_empty() {
            (input.placeholder.to_string(), true)
        } else if input.secret {
            secret_boundaries.extend(input.text.grapheme_indices(true).map(|(i, _)| i));
            secret_boundaries.push(input.text.len());
            ("•".repeat(secret_boundaries.len() - 1), false)
        } else {
            (input.text.clone(), false)
        };
        let runs = text_runs(
            &style,
            &display_text,
            input.marked_range.as_ref().filter(|_| !input.secret),
            theme(window.appearance()).text_tertiary,
            placeholder,
        );
        let line_starts = line_starts(&display_text);
        let layout_store = input.layout.clone();
        let max_height = input.max_height;
        let layout_text = display_text.clone();
        let layout_line_starts = line_starts.clone();

        let mut layout_style = Style::default();
        layout_style.size.width = relative(1.0).into();

        let layout_id =
            window.request_measured_layout(layout_style, move |known, available, window, _cx| {
                let width = known.width.or(match available.width {
                    gpui::AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                });
                let lines: Vec<gpui::WrappedLine> = window
                    .text_system()
                    .shape_text(
                        SharedString::from(layout_text.clone()),
                        font_size,
                        &runs,
                        width,
                        None,
                    )
                    .unwrap_or_default()
                    .into_vec();
                let content_height = lines
                    .iter()
                    .fold(px(0.), |total, line| total + line.size(line_height).height)
                    .max(line_height);
                let viewport_height = content_height.min(max_height);
                let width = width.unwrap_or(px(0.));
                *layout_store.borrow_mut() = Some(EditorLayout {
                    text: SharedString::from(layout_text.clone()),
                    secret_boundaries: secret_boundaries.clone(),
                    lines,
                    line_starts: layout_line_starts.clone(),
                    line_height,
                    width,
                    content_height,
                    viewport_height,
                    bounds: None,
                });
                size(width, viewport_height)
            });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(_cx);
        let theme = theme(window.appearance());
        let mut layout = input.layout.borrow_mut();
        let Some(layout) = layout.as_mut() else {
            return PrepaintState {
                selection: Vec::new(),
                cursor: None,
            };
        };
        layout.bounds = Some(bounds);
        layout.viewport_height = bounds.size.height;
        let selection = layout.selection_rects(
            if input.selection.is_empty() {
                input
                    .highlight
                    .as_ref()
                    .filter(|r| {
                        r.end <= input.text.len()
                            && input.text.is_char_boundary(r.start)
                            && input.text.is_char_boundary(r.end)
                    })
                    .unwrap_or(&input.selection)
            } else {
                &input.selection
            },
            input.scroll_offset,
            theme.accent_soft,
        );
        let cursor = if input.marked_range.is_none() {
            Some(fill(
                Bounds::new(
                    point(
                        bounds.left() + layout.point_for_index(input.cursor_offset()).x,
                        bounds.top() + layout.point_for_index(input.cursor_offset()).y
                            - input.scroll_offset,
                    ),
                    size(px(2.), layout.line_height),
                ),
                theme.accent,
            ))
        } else {
            None
        };
        let selection = selection
            .into_iter()
            .map(|mut quad| {
                quad.bounds.origin.x += bounds.left();
                quad.bounds.origin.y += bounds.top();
                quad
            })
            .collect();
        PrepaintState { selection, cursor }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        window.paint_layer(bounds, |window| {
            for quad in prepaint.selection.drain(..) {
                window.paint_quad(quad);
            }
            let (lines, line_height, scroll_offset) = {
                let input = self.input.read(cx);
                let layout = input.layout.borrow();
                let Some(layout) = layout.as_ref() else {
                    return;
                };
                (
                    layout.lines.clone(),
                    layout.line_height,
                    input.scroll_offset,
                )
            };
            let mut top = px(0.);
            for line in &lines {
                let origin = point(bounds.left(), bounds.top() + top - scroll_offset);
                let _ = line.paint(
                    origin,
                    line_height,
                    TextAlign::Left,
                    Some(bounds),
                    window,
                    cx,
                );
                top += line.size(line_height).height;
            }
        });

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }
    }
}

fn text_runs(
    style: &gpui::TextStyle,
    text: &str,
    marked: Option<&Range<usize>>,
    placeholder_color: Hsla,
    placeholder: bool,
) -> Vec<TextRun> {
    let mut base = style.to_run(text.len());
    if placeholder {
        base.color = placeholder_color;
    }
    let Some(marked) = marked else {
        return vec![base];
    };
    let start = floor_char_boundary(text, marked.start.min(text.len()));
    let end = floor_char_boundary(text, marked.end.min(text.len()));
    let underline = UnderlineStyle {
        color: Some(base.color),
        thickness: px(1.0),
        wavy: false,
    };
    let mut runs = Vec::new();
    if start > 0 {
        runs.push(TextRun {
            len: start,
            ..base.clone()
        });
    }
    if end > start {
        runs.push(TextRun {
            len: end - start,
            underline: Some(underline),
            ..base.clone()
        });
    }
    if end < text.len() {
        runs.push(TextRun {
            len: text.len() - end,
            ..base
        });
    }
    runs.into_iter().filter(|run| run.len > 0).collect()
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

fn extend_selection(
    selection: &Range<usize>,
    reversed: bool,
    cursor: usize,
) -> (Range<usize>, bool) {
    let anchor = if reversed {
        selection.end
    } else {
        selection.start
    };
    (anchor.min(cursor)..anchor.max(cursor), cursor < anchor)
}

fn floor_char_boundary(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn offset_to_utf16(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    let mut utf8 = 0;
    for ch in text.chars() {
        if utf8 >= offset {
            break;
        }
        utf8 += ch.len_utf8();
        utf16 += ch.len_utf16();
    }
    utf16
}

fn offset_from_utf16(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    let mut utf8 = 0;
    for ch in text.chars() {
        if utf16 >= offset {
            break;
        }
        utf16 += ch.len_utf16();
        utf8 += ch.len_utf8();
    }
    utf8
}

fn range_to_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    offset_to_utf16(text, range.start)..offset_to_utf16(text, range.end)
}

fn range_from_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    offset_from_utf16(text, range.start)..offset_from_utf16(text, range.end)
}

impl Render for TextArea {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let input = div()
            .relative()
            .key_context("TextInput")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::insert_newline))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all_action))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            // Clip scrolled glyphs, the caret and highlights to this editor.
            .overflow_hidden()
            .w_full()
            .child(TextAreaElement { input: cx.entity() });
        #[cfg(target_os = "macos")]
        let input = {
            let app = _window.to_async(cx);
            let editor = cx.weak_entity();
            let readable = !self.secret && !self.hide_value;
            let field = crate::platform::accessibility::Editor {
                multiline: self.max_height > px(30.),
                secure: self.secret,
                content: readable.then(|| {
                    (
                        self.text.clone(),
                        range_to_utf16(&self.text, &self.selection),
                    )
                }),
                layout: readable.then(|| {
                    Box::new(AccessibleLayout {
                        layout: self.layout.clone(),
                        scroll_offset: self.scroll_offset,
                    }) as Box<dyn crate::platform::accessibility::TextLayout>
                }),
                edit: Rc::new(move |edit| {
                    let editor = editor.clone();
                    app.spawn(async move |cx| {
                        let _ = cx.update(|window, cx| {
                            let _ = editor
                                .update(cx, |this, cx| this.accessible_edit(edit, window, cx));
                        });
                    })
                    .detach();
                }),
            };
            let label = self.ax_label.unwrap_or(&self.placeholder).to_owned();
            input.child(crate::settings::accessible::editor(
                label,
                field,
                self.focus_handle.clone(),
            ))
        };
        input
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_selection_keeps_its_anchor_when_shrinking_and_crossing_it() {
        let mut span = 5..5;
        let mut reversed = false;
        for offset in [4, 3, 2] {
            (span, reversed) = extend_selection(&span, reversed, offset);
        }
        assert_eq!(span, 2..5);
        assert!(reversed);
        (span, reversed) = extend_selection(&span, reversed, 3);
        assert_eq!(span, 3..5);
        (span, reversed) = extend_selection(&span, reversed, 6);
        assert_eq!(span, 5..6);
        assert!(!reversed);
    }

    #[test]
    fn masked_fields_map_the_display_caret_back_to_the_original_utf8() {
        let text = "x文💬e\u{301}";
        let layout = EditorLayout {
            text: "••••".into(),
            secret_boundaries: text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain(std::iter::once(text.len()))
                .collect(),
            lines: vec![],
            line_starts: vec![0],
            line_height: px(18.),
            width: px(100.),
            content_height: px(18.),
            viewport_height: px(18.),
            bounds: None,
        };
        for (i, original) in [0, 1, 4, 8, text.len()].into_iter().enumerate() {
            let displayed = i * '•'.len_utf8();
            assert_eq!(layout.display_offset(original), displayed);
            assert_eq!(layout.source_offset(displayed), original);
        }
    }
}
