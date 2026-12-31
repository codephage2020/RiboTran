//! The empty state, primary result, notes and parallel answers.
use super::*;

pub(super) struct ResultContent<'a> {
    pub body: Option<String>,
    pub width: f32,
    pub stale: bool,
    pub route: &'a str,
}

impl PanelView {
    fn empty_result(&self, theme: &ui::Theme, cx: &Context<Self>) -> gpui::Div {
        let state = self.model.read(cx);
        let settings = &state.settings;
        let source = self.editor.read(cx).text();
        let active_id = state
            .active_action()
            .map(|a| a.id.as_str())
            .unwrap_or(TRANSLATE_ID);
        let action_engine =
            crate::writing::for_action(settings, !state.api_key.is_empty(), active_id);
        let selected = self
            .options
            .engine
            .as_deref()
            .unwrap_or(&settings.translate_service);
        let configured = if active_id == TRANSLATE_ID && selected != MODEL_SERVICE {
            settings.permits_service(ServiceKind::Translate, selected)
                && ribotran_core::service::definition(ServiceKind::Translate, selected).is_some()
        } else {
            action_engine.is_some()
        };
        let offline_sample = !configured
            || ribotran_core::service::definition(ServiceKind::Translate, selected)
                .is_some_and(|d| d.is_dictionary());
        let translate_shortcut = settings.shortcut.as_ref().map(shortcut_glyphs);
        div()
            .font_family(theme.ui_font.clone())
            .text_size(px(13.))
            .line_height(px(21.))
            .text_color(theme.text_secondary)
            .child({
                let hint = if !configured && active_id == TRANSLATE_ID {
                    format!("内置离线英汉词典。按 {PRIMARY_MOD}, 设置整句翻译。")
                } else if active_id != TRANSLATE_ID {
                    "在上方输入文字，按回车生成草稿。".into()
                } else if let Some(keys) = &translate_shortcut {
                    format!("选中文字后按 {keys}，或在上方输入并按回车。")
                } else {
                    "在上方输入要翻译的文字，按回车。".into()
                };
                accessible::description(div().relative().child(hint.clone()), hint)
            })
            .when(source.is_empty() && active_id == TRANSLATE_ID, |el| {
                let label = if offline_sample {
                    "离线试查   code review".to_string()
                } else if crate::writing::resolve(settings, !state.api_key.is_empty(), true)
                    .is_some()
                {
                    format!("试译周五的邀请，再按 {PRIMARY_MOD}R 帮我回")
                } else {
                    "试译一句   Can you join us on Friday?".to_string()
                };
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .mt(px(4.))
                        .child(accessible::button(
                            div()
                                .relative()
                                .text_color(theme.accent_text)
                                .id("try-sample")
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(glyph("icons/play.svg", 12., theme.accent_text))
                                .child(label.clone()),
                            label,
                            cx.listener(move |this, _, window, cx| {
                                this.try_sample(offline_sample, window, cx)
                            }),
                        ))
                        .when(!configured && !settings.local_only, |row| {
                            row.child(accessible::button(
                                div()
                                    .id("quick-enable-google")
                                    .relative()
                                    .text_color(theme.accent_text)
                                    .cursor_pointer()
                                    .child("一键启用 Google 试译"),
                                "启用 Google 翻译并试译示例（待译文字发往 Google）",
                                cx.listener(|this, _, window, cx| {
                                    this.enable_google_and_try(window, cx)
                                }),
                            ))
                        })
                        .when(!configured, |row| {
                            row.child(accessible::button(
                                div()
                                    .id("setup-translate")
                                    .relative()
                                    .text_color(theme.accent_text)
                                    .cursor_pointer()
                                    .child("配置模型"),
                                "选择翻译引擎",
                                cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |s, cx| s.open_settings_services(cx))
                                }),
                            ))
                        }),
                )
            })
    }

    pub(super) fn result_content(
        &self,
        content: ResultContent<'_>,
        theme: &ui::Theme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let result = &self.model.read(cx).result;
        let expanded = self.expanded_errors;
        div()
            .mt(px(RESULT_GAP))
            .flex_1()
            .min_h(px(0.))
            .relative()
            .when_some(result.as_ref(), |el, r| {
                crate::settings::accessible::description(
                    el,
                    if content.stale {
                        format!("上次结果，{}。下次使用{}", r.height_text(), content.route)
                    } else {
                        format!("{}，结果，{}", content.route, r.height_text())
                    },
                )
            })
            .id("result-scroll")
            .overflow_y_scroll()
            .track_scroll(&self.result_scroll)
            .font_family(theme.serif_font.clone())
            .text_size(px(RESULT_FONT_SIZE))
            .line_height(px(RESULT_LINE_HEIGHT))
            .text_color(theme.text_primary)
            .when(result.is_none(), |element| {
                element.child(self.empty_result(theme, cx))
            })
            .when_some(result.as_ref(), |element, result| {
                // The note belongs to the result, so it scrolls with it and sits
                // directly under the title when there is no text to show.
                element
                    .children(content.body)
                    .when(result.text.is_empty() && result.is_streaming(), |el| {
                        el.child(crate::pine::activity(
                            ("parallel-wait", result.id),
                            theme.dark,
                        ))
                    })
                    .when_some(self.note(theme, cx), |el, note| el.child(note))
                    .when_some(result.note(), |element, note| {
                        element.child(
                            div()
                                .mt(px(8.))
                                .font_family(theme.ui_font.clone())
                                .text_size(px(12.))
                                .line_height(px(19.))
                                .text_color(theme.text_secondary)
                                .child(note),
                        )
                    })
                    .children(
                        result
                            .visible_answers(expanded == Some(result.id))
                            .cloned()
                            .map(|answer| {
                                div()
                                    .mt(px(16.))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .font_family(theme.ui_font.clone())
                                            .text_size(px(ui::CAPTION))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .child(answer.label),
                                    )
                                    .child(match answer.error {
                                        Some(error) => div()
                                            .font_family(theme.ui_font.clone())
                                            .text_size(px(12.))
                                            .line_height(px(19.))
                                            .text_color(theme.text_secondary)
                                            .child(error)
                                            .into_any_element(),
                                        None => div()
                                            .text_size(px(RESULT_FONT_SIZE))
                                            .line_height(px(RESULT_LINE_HEIGHT))
                                            .child(
                                                result_display(
                                                    answer.text,
                                                    content.width,
                                                    theme,
                                                    window,
                                                )
                                                .0,
                                            )
                                            .into_any_element(),
                                    })
                            }),
                    )
            })
            .into_any_element()
    }
}
