//! The source editor, action picker and translation controls.
use super::*;

impl PanelView {
    pub(super) fn speak_button(&self, copyable: bool, cx: &Context<Self>) -> Option<TextButton> {
        let settings = &self.model.read(cx).settings;
        copyable.then(|| {
            TextButton::icon_only(
                "speak-result",
                "icons/listen.svg",
                format!(
                    "朗读结果 · {}",
                    destination(settings, ServiceKind::Tts, &settings.tts_service)
                ),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.model.update(cx, |state, cx| state.speak_result(cx));
            }))
        })
    }

    pub(super) fn collect_button(&self, copyable: bool, cx: &Context<Self>) -> Option<TextButton> {
        let settings = &self.model.read(cx).settings;
        (copyable && !settings.local_only && !settings.collection_service.is_empty()).then(|| {
            TextButton::icon_only(
                "collect-result",
                "icons/bookmark.svg",
                format!(
                    "收藏原文和结果 · {}",
                    destination(
                        settings,
                        ServiceKind::Collection,
                        &settings.collection_service
                    )
                ),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.model.update(cx, |state, cx| state.collect_result(cx));
            }))
        })
    }

    pub(super) fn failure_button(
        &self,
        theme: &ui::Theme,
        stale: bool,
        cx: &Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let result = &self.model.read(cx).result;
        let failures = result.as_ref().and_then(|r| {
            let mut errors = r.alternatives.iter().filter(|a| a.error.is_some());
            let first = errors.next()?;
            let label = match errors.count() {
                0 => format!("{} 异常", first.label),
                n => format!("{} 等 {} 项异常", first.label, n + 1),
            };
            (r.phase == ResultPhase::Completed && !stale).then_some((r.id, label))
        });
        let expanded = self.expanded_errors;
        failures.map(|(id, label)| {
            let open = expanded == Some(id);
            let marker = if open {
                "icons/chevron-up.svg"
            } else {
                "icons/chevron-down.svg"
            };
            div()
                .id("service-failures")
                .cursor_pointer()
                .text_size(px(ui::CAPTION))
                .text_color(theme.text_secondary)
                .rounded(px(ui::INNER_RADIUS))
                .px(px(5.))
                .hover(|s| s.bg(theme.surface_dim))
                .flex()
                .items_center()
                .gap_1()
                .min_w(px(0.))
                .child(div().truncate().child(label))
                .child(glyph(marker, 13., theme.text_secondary))
                .map(|element| {
                    accessible::button(
                        element,
                        if open {
                            "收起异常详情"
                        } else {
                            "展开异常详情"
                        },
                        cx.listener(move |this, _, _, cx| {
                            this.expanded_errors = (!open).then_some(id);
                            cx.notify();
                        }),
                    )
                })
        })
    }

    pub(super) fn control_button(
        &self,
        folded: bool,
        stale: bool,
        cx: &Context<Self>,
    ) -> TextButton {
        let state = self.model.read(cx);
        let result = &state.result;
        let source = self.editor.read(cx).text();
        let streaming = state.is_streaming();
        let active_id = state
            .active_action()
            .map(|a| a.id.as_str())
            .unwrap_or(TRANSLATE_ID);
        let configuration_failed = result.as_ref().is_some_and(|result| {
            matches!(
                &result.phase,
                ResultPhase::Failed(error) if error.is_configuration_error()
            )
        });
        let (control_label, control_icon) = if streaming {
            (format!("停止 {PRIMARY_MOD}."), "icons/stop.svg")
        } else if configuration_failed {
            (format!("模型设置 {PRIMARY_MOD},"), "icons/settings.svg")
        } else if result.is_some() && !stale {
            let label = if active_id == TRANSLATE_ID {
                "重新翻译"
            } else {
                "重新执行"
            };
            (format!("{label}  ↵"), "icons/retry.svg")
        } else {
            let label = if active_id == TRANSLATE_ID {
                "翻译"
            } else {
                "执行"
            };
            (format!("{label}  ↵"), "icons/arrow-right.svg")
        };
        let control_enabled = streaming || configuration_failed || !source.trim().is_empty();
        let variant = if configuration_failed || (control_enabled && !streaming && result.is_none())
        {
            TextButtonVariant::Primary
        } else if folded {
            TextButtonVariant::Plain
        } else {
            TextButtonVariant::Control
        };
        TextButton::icon_only("control", control_icon, control_label)
            .variant(variant)
            .disabled(!control_enabled)
            .on_click(cx.listener(|this, _, window, cx| {
                let model = this.model.read(cx);
                let configuration_failed = model.result.as_ref().is_some_and(|result| {
                    matches!(&result.phase, ResultPhase::Failed(error) if error.is_configuration_error())
                });
                if model.is_streaming() {
                    this.model.update(cx, |state, cx| state.stop(cx));
                } else if configuration_failed {
                    this.model.update(cx, |state, cx| state.open_settings(cx));
                } else {
                    this.submit_current(window, cx);
                }
            }))
    }

    pub(super) fn more_button(&self, cx: &Context<Self>) -> TextButton {
        TextButton::icon_only(
            if self.show_options {
                "hide-options"
            } else {
                "more"
            },
            "icons/more.svg",
            "语言、引擎与设置",
        )
        .selected(self.show_options)
        .on_click(cx.listener(|this, _, window, cx| {
            this.show_options = !this.show_options;
            this.foreign_editing = false;
            this.custom_instruction = false;
            this.ai.reply = false;
            window.focus(&this.focus_handle);
            this.model.update(cx, |s, cx| s.close_copy_menu(cx));
            cx.notify();
        }))
    }

    pub(super) fn fold_source_button(&self, folded: bool, cx: &Context<Self>) -> TextButton {
        TextButton::icon_only(
            "fold-source",
            if folded {
                "icons/pen.svg"
            } else {
                "icons/chevron-up.svg"
            },
            if folded {
                "编辑原文"
            } else {
                "收起原文"
            },
        )
        .on_click(cx.listener(|this, _, window, cx| {
            this.source_folded = !this.source_folded;
            this.ai_started = true;
            this.show_tools = !this.source_folded;
            this.foreign_editing = false;
            this.show_options = false;
            this.model.update(cx, |s, cx| s.close_copy_menu(cx));
            if this.source_folded {
                window.focus(&this.focus_handle);
            } else {
                this.editor.read(cx).focus(window);
            }
            cx.notify();
        }))
    }

    pub(super) fn source_pane(
        &self,
        theme: &ui::Theme,
        editor_focus: bool,
        compact: bool,
        stale: bool,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let state = self.model.read(cx);
        let settings = &state.settings;
        let result = &state.result;
        let active_id = state
            .active_action()
            .map(|a| a.id.as_str())
            .unwrap_or(TRANSLATE_ID);
        let source = self.editor.read(cx).text();
        let streaming = state.is_streaming();
        let actions = &settings.actions;
        glass::pane(theme)
            .mt(px(DRAG_STRIP_HEIGHT))
            .mx(px(FRAME))
            .mb(px(SOURCE_GAP))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .when(editor_focus, |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(ui::PANE_RADIUS))
                        .border_1()
                        .border_color(theme.accent.opacity(0.32)),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .pl(px(WINDOW_INSET - FRAME))
                    .pr(px(CLOSE_SPACE - FRAME))
                    .pt(px(if compact {
                        COMPACT_EDITOR_TOP
                    } else {
                        EDITOR_TOP
                    }))
                    .text_size(px(SOURCE_FONT_SIZE))
                    .line_height(px(SOURCE_LINE_HEIGHT))
                    .font_family(theme.ui_font.clone())
                    .text_color(theme.text_primary)
                    .relative()
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.editor.read(cx).focus(window);
                            this.model.update(cx, |state, cx| state.close_copy_menu(cx));
                        }),
                    )
                    .child(self.editor.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(CONTROL_HEIGHT))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        glass::rail(theme).min_w(px(0.)).child(
                            div()
                                .id("panel-actions")
                                .track_scroll(&self.action_scroll)
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .overflow_x_scroll()
                                .children(actions.iter().map(|action| {
                                    let id = action.id.clone();
                                    action_button(action)
                                        .variant(TextButtonVariant::Segment)
                                        .selected(action.id == active_id)
                                        .disabled(streaming)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_action(id.clone(), window, cx)
                                        }))
                                })),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(5.))
                            .when(!source.is_empty(), |row| {
                                row.child(
                                    TextButton::icon_only(
                                        "listen-original",
                                        "icons/listen.svg",
                                        format!(
                                            "朗读原文 · {}",
                                            destination(
                                                settings,
                                                ServiceKind::Tts,
                                                &settings.tts_service
                                            )
                                        ),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            let text = this.source_text(cx);
                                            this.model.update(cx, |s, cx| s.speak_text(text, cx));
                                        },
                                    )),
                                )
                                .when(result.is_some(), |row| {
                                    row.child(self.fold_source_button(false, cx))
                                })
                            })
                            .child(self.more_button(cx))
                            .child(self.control_button(false, stale, cx)),
                    ),
            )
    }
}
