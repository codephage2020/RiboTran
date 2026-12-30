//! Result copy controls and the menu for text or image output.
use super::*;

impl PanelView {
    pub(super) fn copy_controls(
        &self,
        theme: &ui::Theme,
        folded: bool,
        stale: bool,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let state = self.model.read(cx);
        let result = &state.result;
        let copy_feedback = state.copy_feedback;
        let copy_menu_open = state.copy_menu_open;
        let copyable = result.as_ref().is_some_and(|result| result.is_copyable());
        let (copy_label, copy_icon): (String, &str) = match copy_feedback {
            Some(CopyFeedback::Text) => ("已复制".into(), "icons/check.svg"),
            Some(CopyFeedback::Image) => ("已复制图片".into(), "icons/check.svg"),
            Some(CopyFeedback::ImageTooLong) => ("图片过长".into(), "icons/info.svg"),
            None if stale && result.is_some() => ("复制上次结果".into(), "icons/copy.svg"),
            None => (format!("复制 {PRIMARY_MOD}C"), "icons/copy.svg"),
        };
        glass::primary(
            theme,
            if folded {
                ui::BUTTON_HEIGHT * 0.5
            } else {
                RESULT_HEADER_HEIGHT * 0.5
            },
        )
        .flex()
        .items_center()
        .flex_shrink_0()
        .h(px(if folded {
            ui::BUTTON_HEIGHT
        } else {
            RESULT_HEADER_HEIGHT
        }))
        .text_size(px(ui::CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.selected_ink)
        .child(
            div()
                .id("copy-result")
                .h_full()
                .w(px(if folded { 46. } else { 36. }))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(tooltip(copy_label.clone()))
                .when(copyable, |element| {
                    element
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .active(|s| s.opacity(ui::PRESS))
                        .map(|el| {
                            accessible::button(
                                el,
                                copy_label.clone(),
                                cx.listener(|this, _, _window, cx| {
                                    this.model.update(cx, |state, cx| state.copy_result(cx));
                                }),
                            )
                        })
                })
                .child(glyph(copy_icon, 16., theme.selected_ink)),
        )
        .when(copyable && !folded, |row| {
            row.child(
                div()
                    .w(px(1.))
                    .h(px(14.))
                    .bg(theme.selected_ink.alpha(0.32)),
            )
            .child(
                div()
                    .id("copy-menu-toggle")
                    .tooltip(tooltip("更多复制方式"))
                    .h_full()
                    .w(px(26.))
                    .pr(px(2.))
                    .rounded(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(copy_menu_open, |s| s.bg(theme.selected_ink.alpha(0.12)))
                    .hover(|style| style.bg(theme.selected_ink.alpha(0.15)))
                    .map(|el| {
                        accessible::button(
                            el,
                            "更多复制方式",
                            cx.listener(|this, _, _window, cx| {
                                this.model
                                    .update(cx, |state, cx| state.toggle_copy_menu(cx));
                            }),
                        )
                    })
                    .child(glyph(
                        if copy_menu_open {
                            "icons/chevron-up.svg"
                        } else {
                            "icons/chevron-down.svg"
                        },
                        13.,
                        theme.selected_ink,
                    )),
            )
        })
    }

    pub(super) fn copy_menu(
        &self,
        theme: &ui::Theme,
        reader: bool,
        stale: bool,
        result_top: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let menu_backdrop_top = result_top + RESULT_HEADER_HEIGHT;
        let strip = if !reader && self.ai.id.is_some() {
            self.strip_height(cx)
        } else {
            0.
        };
        let menu_row = if reader { 26. } else { 30. };
        let first_row = if stale {
            "复制上次结果"
        } else {
            "复制结果"
        };
        // Draw above the assistant strip as well as the result so the first
        // outside click dismisses the menu without executing another action.
        gpui::deferred(
            div()
                .absolute()
                .top(px(menu_backdrop_top))
                .left(px(-FRAME))
                .right(px(-FRAME))
                .bottom(px(-FRAME - strip))
                .child(
                    div()
                        .id("copy-menu-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.model.update(cx, |state, cx| state.close_copy_menu(cx));
                            }),
                        ),
                )
                .child(
                    glass::pane(theme)
                        .on_children_prepainted(|_, window, cx| {
                            accessible::publish(window, cx, true)
                        })
                        .id("copy-menu")
                        // Keep the dismiss backdrop from consuming presses on menu rows.
                        .occlude()
                        .absolute()
                        .top(px(COPY_MENU_GAP))
                        .right(px(WINDOW_INSET))
                        .w(px(COPY_MENU_WIDTH))
                        .p(px(if reader { 4. } else { 6. }))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .bg(theme.background)
                        .child(
                            div()
                                .id("copy-menu-result")
                                .h(px(menu_row))
                                .pl(px(10.))
                                .pr(px(6.))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .rounded(px(ui::RADIUS))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .hover(|style| style.bg(theme.surface_dim).cursor_pointer())
                                .map(|el| {
                                    accessible::button(
                                        el,
                                        first_row,
                                        cx.listener(|this, _, _, cx| {
                                            this.model
                                                .update(cx, |state, cx| state.copy_result(cx));
                                        }),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(glyph("icons/copy.svg", 15., theme.accent_text))
                                        .child(first_row),
                                )
                                .child(key_cap(format!("{PRIMARY_MOD}C"), theme)),
                        )
                        .child(
                            div()
                                .id("copy-menu-image")
                                .h(px(menu_row))
                                .pl(px(10.))
                                .pr(px(6.))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .rounded(px(ui::RADIUS))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .hover(|style| style.bg(theme.surface_dim).cursor_pointer())
                                .map(|el| {
                                    accessible::button(
                                        el,
                                        "复制图片",
                                        cx.listener(|this, _, _, cx| {
                                            this.model.update(cx, |state, cx| {
                                                state.copy_result_image(cx)
                                            });
                                        }),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(glyph("icons/picture.svg", 15., theme.accent_text))
                                        .child("复制图片"),
                                )
                                .child(key_cap(copy_image_glyphs(), theme)),
                        ),
                ),
        )
        .into_any_element()
    }
}
