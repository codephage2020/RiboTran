//! Shared settings controls and field layouts.
use super::*;
use gpui::{MouseButton, RenderOnce};

/// One labelled switch in a settings list.
pub(super) fn settings_row(
    theme: &Theme,
    id: &'static str,
    label: &str,
    detail: &str,
    enabled: bool,
    listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(32.))
        .rounded(px(ui::INNER_RADIUS))
        .cursor_pointer()
        .hover(|style| style.bg(theme.surface_dim))
        .tab_index(0)
        .focus(|s| s.border_2().border_color(theme.accent))
        .map(|el| {
            accessible::button(
                el,
                format!(
                    "{label}，{}，{detail}",
                    if enabled { "已开启" } else { "已关闭" }
                ),
                listener,
            )
        })
        .child(
            div()
                .w(px(123.))
                .flex_shrink_0()
                .text_size(px(ui::ROW_TITLE))
                .text_color(theme.text_primary)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(ui::CAPTION))
                .line_height(px(ui::CAPTION_LINE))
                .text_color(theme.text_secondary)
                .child(detail.to_string()),
        )
        .child(toggle_switch(theme, id, enabled))
        .into_any_element()
}

/// One row of the model form: label, control, and an optional line of help underneath.
pub(super) fn select_control(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    value: impl Into<gpui::SharedString>,
) -> gpui::Stateful<gpui::Div> {
    glass::raised(t, ui::RADIUS)
        .id(id)
        .h(px(ui::BUTTON_HEIGHT))
        .flex()
        .items_center()
        .flex_1()
        .min_w(px(0.))
        .gap_2()
        .px(px(12.))
        .cursor_pointer()
        .hover(|s| s.bg(t.accent_soft))
        .active(|s| s.opacity(ui::PRESS))
        .text_size(px(ui::LABEL))
        .text_color(t.text_primary)
        .child(div().flex_1().min_w(px(0.)).truncate().child(value.into()))
        .child(glyph("icons/chevron-down.svg", 14., t.accent_text))
}

pub(super) fn field_row(
    theme: &Theme,
    label: &str,
    control: impl IntoElement + 'static,
    detail: Option<String>,
) -> gpui::AnyElement {
    field_row_with_width(theme, label, 62., control, detail)
}

pub(super) fn field_row_with_width(
    theme: &Theme,
    label: &str,
    width: f32,
    control: impl IntoElement + 'static,
    detail: Option<String>,
) -> gpui::AnyElement {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap_2()
        .child(
            div()
                .w(px(width))
                .flex_shrink_0()
                .pt(px(5.))
                .text_size(px(ui::LABEL))
                .text_color(theme.text_secondary)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_1()
                .child(control)
                .when_some(detail, |element, detail| {
                    element.child(
                        div()
                            .text_size(px(ui::CAPTION))
                            .line_height(px(ui::CAPTION_LINE))
                            .text_color(theme.text_tertiary)
                            .child(detail),
                    )
                }),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FieldKind {
    Line,
    Search,
    Json,
    Origins,
    Prompt,
}

#[derive(IntoElement)]
pub(super) struct Field {
    pub(super) input: Entity<TextArea>,
    pub(super) kind: FieldKind,
}

impl RenderOnce for Field {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(window.appearance());
        let target = self.input.clone();
        let focused = target.read(cx).focus_handle(cx).is_focused(window);
        let shell = glass::well(&theme, ui::RADIUS, focused)
            .px(px(11.))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                target.read(cx).focus(window)
            });
        match self.kind {
            FieldKind::Json => shell
                .h(px(96.))
                .py(px(6.))
                .font_family(theme.mono_font)
                .text_size(px(ui::CAPTION))
                .line_height(px(ui::CAPTION_LINE)),
            FieldKind::Origins => shell
                .h(px(72.))
                .py(px(6.))
                .font_family(theme.mono_font)
                .text_size(px(ui::CAPTION))
                .line_height(px(ui::CAPTION_LINE)),
            FieldKind::Prompt => shell
                .min_h(px(110.))
                .py(px(6.))
                .text_size(px(14.))
                .line_height(px(22.)),
            FieldKind::Line | FieldKind::Search => shell
                .h(px(ui::BUTTON_HEIGHT))
                .py(px(2.))
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(ui::LABEL))
                .line_height(px(ui::LABEL_LINE))
                .when(self.kind == FieldKind::Search, |el| {
                    el.child(
                        gpui::svg()
                            .path("icons/search.svg")
                            .size(px(13.))
                            .text_color(theme.text_secondary),
                    )
                }),
        }
        .child(self.input)
    }
}

pub(super) fn group_title(theme: &Theme, text: &str) -> impl IntoElement {
    div()
        .text_size(px(14.5))
        .line_height(px(21.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_primary)
        .child(text.to_string())
}

/// The mark on the service that is in use: a check in the accent, the state the button
/// used to toggle. Read-only, so it never looks clickable.
pub(super) fn in_use_mark(theme: &Theme, label: &'static str) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .rounded_full()
        .px(px(9.))
        .py(px(3.))
        .bg(theme.accent_soft)
        .child(
            gpui::svg()
                .path("icons/check.svg")
                .size(px(12.))
                .text_color(theme.accent_text),
        )
        .child(
            div()
                .text_size(px(ui::CAPTION))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent_text)
                .child(label),
        )
}

/// The shared switch for all preference and service rows. The knob slides and the
/// fill fades over `SWITCH`; `key` keeps one switch's motion separate from another's.
pub(super) fn toggle_switch(theme: &Theme, key: &str, enabled: bool) -> impl IntoElement {
    let track = theme.switch_track;
    let thumb = theme.switch_thumb;
    let active_thumb = theme.selected_ink;
    let accent = crate::pine::selected(theme);
    let t = theme.clone();
    Animated::new(
        gpui::ElementId::Name(format!("toggle-{key}").into()),
        enabled,
        SWITCH,
        move |v| {
            div()
                .flex_shrink_0()
                .w(px(36.))
                .h(px(21.))
                .rounded_full()
                .bg(glass::gradient(180., track, track.opacity(0.64)))
                .relative()
                .child(glass::rim(&t, 10.5))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_full()
                        .bg(accent)
                        .opacity(v),
                )
                .child(
                    glass::raised(&t, 8.5)
                        .absolute()
                        .top(px(2.))
                        .left(px(2. + 15.0 * v))
                        .size(px(17.))
                        .bg(if v > 0.5 { active_thumb } else { thumb }),
                )
                .into_any_element()
        },
    )
}
