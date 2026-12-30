//! Edit the language pair and choose translation or speech services.
use super::*;
use ribotran_core::config::{default_languages, system_preferred_languages};

fn speech_sample(id: &str) -> &'static str {
    if id == "phonon" {
        "Our meeting has moved to Wednesday at three. See you in the same room."
    } else {
        "周五的分享会改到下周三下午三点，地点还是二楼会议室。"
    }
}

impl SettingsView {
    /// Preview the service being edited without changing the user's default.
    fn preview_speech(&mut self, cx: &mut Context<Self>) {
        if self.is_service_dirty(ServiceKind::Tts, cx) {
            self.fail("先保存或放弃朗读服务的修改，再试听");
            cx.notify();
            return;
        }
        let Some(id) = self.selected_id(ServiceKind::Tts) else {
            return;
        };
        let receiver = self
            .model
            .read(cx)
            .start_speech(speech_sample(&id).to_string(), &id);
        self.speech_generation += 1;
        let generation = self.speech_generation;
        self.say("正在试听…");
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let outcome = receiver.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.speech_generation != generation {
                    return;
                }
                match outcome {
                    Ok(Ok(())) => this.say("试听完了"),
                    Ok(Err(message)) => this.fail(message),
                    Err(_) => this.fail("试听没有完成"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_language(
        &mut self,
        foreign: bool,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (my, other) = self.model.read(cx).settings.request_languages();
        let value = if foreign { other } else { my };
        let choices = Choices::languages(&value, None);
        self.picker = Some(Picker::open(
            click,
            choices,
            window,
            cx.listener(move |this, choice: &Option<String>, window, cx| {
                this.picker = None;
                cx.notify();
                let Some(choice) = choice else { return };
                if choice.is_empty() {
                    this.editing_language = Some(foreign);
                    let input = if foreign {
                        &this.foreign_language_input
                    } else {
                        &this.my_language_input
                    };
                    input.update(cx, |input, cx| {
                        input.set_text(value.clone(), cx);
                        input.select_all(cx);
                        input.focus(window);
                    });
                } else {
                    this.editing_language = None;
                    this.set_languages(Some((foreign, choice)), cx);
                }
            }),
            cx,
        ));
        cx.notify();
    }

    // A swap is one save, so both the panel and the preferences see the same pair.
    fn set_languages(&mut self, choice: Option<(bool, &str)>, cx: &mut Context<Self>) {
        let mut settings = self.model.read(cx).settings.clone();
        let (mut my, mut other) = settings.request_languages();
        if let Some((foreign, language)) = choice {
            let (changed, opposite) = if foreign {
                (&mut other, &mut my)
            } else {
                (&mut my, &mut other)
            };
            if language == *changed {
                return;
            }
            if language == *opposite
                || ribotran_core::language::Lang::from_name(language)
                    .is_some_and(|v| Some(v) == ribotran_core::language::Lang::from_name(opposite))
            {
                *opposite = changed.clone();
            }
            *changed = language.into();
        } else {
            std::mem::swap(&mut my, &mut other);
        }
        settings.my_language = my;
        settings.foreign_language = other;
        let state = self.model.read(cx);
        if let Err(error) = state.store.save_change(&state.settings, &settings) {
            self.fail(format!("语言保存失败，{error}"));
        } else {
            self.language_generation += 1;
            self.foreign_generation += 1;
            self.model.update(cx, |state, cx| {
                state.settings = settings;
                cx.notify();
            });
            self.editing_language = None;
            self.clear_hint(cx);
        }
        cx.notify();
    }

    pub(super) fn apply_my_language(&mut self, cx: &mut Context<Self>) {
        // Invalidate queued saves even when the next input is an IME candidate.
        self.language_generation += 1;
        let input = self.my_language_input.read(cx);
        if input.is_composing() {
            return;
        }
        if input.text().trim().is_empty() {
            let defaults = default_languages(&system_preferred_languages());
            self.my_language_input
                .update(cx, |input, cx| input.set_text(defaults.0.clone(), cx));
        }
        let value = self.my_language_input.read(cx).text().trim().to_string();
        let generation = self.language_generation;
        // Preferences save once the writer pauses, not on every keystroke.
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(Duration::from_millis(250)).await;
            let _ = this.update(cx, |this, cx| {
                if this.language_generation != generation {
                    return;
                }
                if this.model.read(cx).settings.my_language == value {
                    return;
                }
                this.save_preference(cx, |next| next.my_language = value.clone());
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn apply_foreign_language(&mut self, cx: &mut Context<Self>) {
        self.foreign_generation += 1;
        let input = self.foreign_language_input.read(cx);
        if input.is_composing() {
            return;
        }
        if input.text().trim().is_empty() {
            let fallback = default_languages(&system_preferred_languages()).1;
            self.foreign_language_input
                .update(cx, |input, cx| input.set_text(fallback.clone(), cx));
        }
        let value = self
            .foreign_language_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let generation = self.foreign_generation;
        // Preferences save once the writer pauses, not on every keystroke.
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(Duration::from_millis(250)).await;
            let _ = this.update(cx, |this, cx| {
                if this.foreign_generation != generation {
                    return;
                }
                if this.model.read(cx).settings.foreign_language == value {
                    return;
                }
                this.save_preference(cx, |next| next.foreign_language = value.clone());
            });
        })
        .detach();
        cx.notify();
    }
}

impl SettingsView {
    /// The 翻译 page: what the two languages are, which engine does the work, and what
    /// reads a screenshot before it reaches that engine.
    pub(super) fn translate_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        viewport: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let kind = if self.translation_section == TranslationSection::Recognition {
            ServiceKind::Recognize
        } else {
            ServiceKind::Translate
        };
        let (my, other) = settings.request_languages();
        let language =
            |foreign: bool, label: &'static str, value: String, input: Entity<TextArea>| {
                let control = if self.editing_language == Some(foreign) {
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .flex_1()
                        .min_w(px(0.))
                        .child(div().flex_1().min_w(px(0.)).child(Field {
                            input,
                            kind: FieldKind::Line,
                        }))
                        .child(
                            TextButton::icon_only("finish-language", "icons/check.svg", "完成")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.editing_language = None;
                                    window.focus(&this.focus_handle);
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                } else {
                    select_control(
                        theme,
                        if foreign {
                            "other-language"
                        } else {
                            "my-language"
                        },
                        value,
                    )
                    .on_click(cx.listener(move |this, event, window, cx| {
                        this.choose_language(foreign, event, window, cx)
                    }))
                    .into_any_element()
                };
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(ui::LABEL))
                            .text_color(theme.text_secondary)
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                    )
                    .child(control)
            };
        div()
            .flex().flex_col().gap(px(12.))
            .when(self.translation_section == TranslationSection::Engines && self.selected_id(ServiceKind::Translate).as_deref() == Some(MODEL_SERVICE)
                && !self.catalog_open.contains(&ServiceKind::Translate)
                && self.model.read(cx).credential_issues.model.is_none()
                && !self.model.read(cx).is_configured() && !crate::local_ai::available(), |view| {
                view.child(
                    glass::pane(theme).p(px(12.)).flex().items_center().gap_3()
                        .child(glyph("icons/globe.svg", 24., theme.accent_text))
                        .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap_1()
                            .child(group_title(theme, "选择翻译服务"))
                            .child(div().text_size(px(ui::CAPTION)).text_color(theme.text_secondary)
                                .child(if settings.local_only {"已开启仅限本机处理。Qwen3 需本机 Ollama。"} else {"Qwen3 在本机运行，需 Ollama。Google 会收到待译原文。"})))
                        .child(TextButton::new("start-local", "设置 Qwen3").keyboard()
                            .variant(TextButtonVariant::Control)
                            .disabled(self.is_model_dirty(cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.translation_section = TranslationSection::Engines;
                                if this.save_catalog_entry(ServiceKind::Translate, "qwen3", false, cx) {
                                    this.say("检查模型后，点「设为默认翻译」即可翻译。");
                                }
                            })))
                        .when(!settings.local_only, |row| row.child(TextButton::new("start-google", "使用 Google").keyboard()
                            .variant(TextButtonVariant::Control)
                            .disabled(self.is_model_dirty(cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.save_catalog_entry(ServiceKind::Translate, "google", true, cx) {
                                    this.translation_section = TranslationSection::Engines;
                                    this.say("已设为默认。选中文字后，用菜单里的「划词翻译」试一试。");
                                }
                            }))))
                )
            })
            .child(
                div().flex().items_center().px(px(6.)).h(px(42.)).gap(px(12.))
                    .child(language(false, "我的语言", my, self.my_language_input.clone()))
                    .child(TextButton::icon_only("swap-languages", "icons/swap.svg", "对调语言 · 默认译成我的语言")
                        .on_click(cx.listener(|this,_,_,cx|this.set_languages(None,cx))))
                    .child(language(true, "外语", other, self.foreign_language_input.clone()))
            )
            .child(self.service_section(theme, settings, kind, viewport, cx))
            .into_any_element()
    }

    /// The 朗读 page: one speech service, and a sample to hear it before leaving.
    pub(super) fn speech_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        viewport: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dirty = self.is_service_dirty(ServiceKind::Tts, cx);
        let id = self
            .selected_id(ServiceKind::Tts)
            .unwrap_or_else(|| settings.tts_service.clone());
        let hint = if dirty {
            Some("保存后可试听".to_string())
        } else {
            Some(settings.service_label(ServiceKind::Tts, &id))
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.service_section(theme, settings, ServiceKind::Tts, viewport, cx))
            .child(
                glass::pane(theme)
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(group_title(theme, "试听"))
                                    .when_some(hint, |row, hint| {
                                        row.child(
                                            div()
                                                .text_size(px(ui::CAPTION))
                                                .text_color(theme.text_secondary)
                                                .child(hint),
                                        )
                                    }),
                            )
                            .child(
                                TextButton::icon_only("preview-speech", "icons/play.svg", "试听")
                                    .variant(TextButtonVariant::Primary)
                                    .disabled(dirty)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.preview_speech(cx)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .p(px(12.))
                            .rounded(px(ui::PANE_RADIUS))
                            .bg(theme.paper.alpha(0.38))
                            .font_family(theme.serif_font.clone())
                            .text_size(px(17.))
                            .line_height(px(27.))
                            .child(speech_sample(&id)),
                    ),
            )
            .into_any_element()
    }
}
