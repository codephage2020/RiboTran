//! A read-only preview keeps the content on screen identical to the authorized write.
use super::*;
use crate::settings::accessible;

impl PanelView {
    pub(super) fn review_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(window.appearance());
        cx.defer_in(window, move |this, window, cx| {
            this.sync_bounds(None, window, cx)
        });
        let state = self.model.read(cx);
        let review = state.review.as_ref().expect("review is visible");
        let id = review.id();
        let source = review.source().to_owned();
        let draft = review.draft.clone();
        let can_replace = review.can_replace();
        let hint = review.changes.hint.clone();
        let route = state
            .result
            .as_ref()
            .filter(|r| r.id == id)
            .map(|r| r.processing_label.clone());
        let marked = gpui::HighlightStyle {
            color: Some(theme.accent_text),
            background_color: Some(theme.accent_soft),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let copied = state.copy_feedback == Some(CopyFeedback::Text);
        let section =
            |title: &'static str, text: String, emphasis, spans: &[std::ops::Range<usize>]| {
                accessible::description(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(ui::CAPTION))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if emphasis {
                                    theme.accent_text
                                } else {
                                    theme.text_secondary
                                })
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(SOURCE_FONT_SIZE))
                                .line_height(px(SOURCE_LINE_HEIGHT))
                                .child(gpui::StyledText::new(text.clone()).with_highlights(
                                    spans.iter().cloned().map(|range| (range, marked)),
                                )),
                        ),
                    format!("{title}，{text}"),
                )
            };
        let confirm = move |view: &mut PanelView, cx: &mut Context<PanelView>| {
            view.model.update(cx, |s, cx| s.confirm_improvement(id, cx));
        };
        div()
            .key_context("Panel")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(PANEL_RADIUS))
            .overflow_hidden()
            .bg(glass::tint(&theme))
            .font_family(theme.ui_font.clone())
            .text_color(theme.text_primary)
            .on_children_prepainted(|_, window, cx| accessible::publish(window, cx, false))
            // Keep initial focus on the preview. Tab traverses the visible
            // buttons here instead of changing the underlying writing action.
            .on_action(cx.listener(|_, _: &NextAction, window, _| window.focus_next()))
            .on_action(cx.listener(|_, _: &PreviousAction, window, _| window.focus_prev()))
            .on_action(cx.listener(|this, _: &HidePanel, _, cx| {
                this.model.update(cx, |s, cx| s.hide_panel(cx))
            }))
            .on_action(cx.listener(|this, _: &CopyResult, _, cx| {
                this.model.update(cx, |s, cx| s.copy_draft(cx))
            }))
            .on_action(cx.listener(move |this, _: &ConfirmImprovement, _, cx| confirm(this, cx)))
            .child(glass::horizon(&theme, PANEL_RADIUS))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .h(px(44.))
                    .pl(px(18.))
                    .pr(px(10.))
                    .child(
                        div()
                            .text_size(px(ui::ROW_TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if can_replace {
                                "检查改写"
                            } else {
                                "对比改写"
                            }),
                    )
                    .when_some(route, |row, label| {
                        row.child(
                            div()
                                .min_w(px(0.))
                                .flex_1()
                                .truncate()
                                .ml(px(12.))
                                .text_size(px(ui::CAPTION))
                                .text_color(theme.text_secondary)
                                .child(label),
                        )
                    })
                    .child(
                        TextButton::icon_only(
                            "review-close",
                            "icons/close.svg",
                            "关闭并保留原文  Esc",
                        )
                        .keyboard()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |s, cx| s.hide_panel(cx))
                        })),
                    ),
            )
            .child(
                glass::pane(&theme)
                    .mx(px(FRAME))
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(
                        div()
                            .id(("review", id))
                            .h_full()
                            .overflow_y_scroll()
                            .p(px(14.))
                            .child(section("原文", source, false, &review.changes.original))
                            .child(div().my(px(12.)).h(px(1.)).bg(theme.border))
                            .child(section("改写", draft, true, &review.changes.edited)),
                    ),
            )
            .child(accessible::description(
                div()
                    .relative()
                    .px(px(18.))
                    .pt(px(10.))
                    .text_size(px(ui::CAPTION))
                    .text_color(theme.text_secondary)
                    .child(hint.clone()),
                hint,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .h(px(56.))
                    .px(px(FRAME))
                    .child(
                        TextButton::new("review-copy", if copied { "已复制" } else { "复制草稿" })
                            .keyboard()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.model.update(cx, |s, cx| s.copy_draft(cx))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                TextButton::new(
                                    "review-keep",
                                    if can_replace {
                                        "保留原文"
                                    } else {
                                        "返回"
                                    },
                                )
                                .variant(TextButtonVariant::Control)
                                .keyboard()
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.model.update(cx, |s, cx| s.keep_original(cx));
                                        this.editor.read(cx).focus(window);
                                    },
                                )),
                            )
                            .when(can_replace, |row| {
                                row.child(
                                    TextButton::new(
                                        "review-confirm",
                                        format!("替换选区  {PRIMARY_MOD}↵"),
                                    )
                                    .accessible_label(if cfg!(target_os = "macos") {
                                        "替换选区，快捷键 Command 加回车"
                                    } else {
                                        "替换选区，快捷键 Control 加回车"
                                    })
                                    .variant(TextButtonVariant::Primary)
                                    .keyboard()
                                    .on_click(cx.listener(move |this, _, _, cx| confirm(this, cx))),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}
