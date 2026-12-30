//! A desk-side editor scoped to one translation. Local inference never fails over to a network.
use super::layout::{estimate_height, text_advance};
use super::*;
use crate::state::ResultPhase;
use crate::theme as ui;
use crate::theme::Theme;
pub(super) use crate::writing::Task;
use crate::writing::{self, Query, REPLY_PRESETS};
#[cfg(test)]
use crate::writing::{adds_salutation, preset_reply, split_note};
use ribotran_core::config::WritingService;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

enum Event {
    Preview(String),
    Done(Result<String, String>),
}
struct Draft {
    route: Option<String>,
    label: String,
    text: String,
    reply: bool,
}

#[derive(Default)]
pub(super) struct Session {
    pub id: Option<u64>,
    record: Option<u64>,
    drafts: Vec<Draft>,
    pub alternative: Option<String>,
    alternative_route: Option<String>,
    pub index: usize,
    pub note: Option<(String, String)>,
    pub preview: String,
    pub error: Option<String>,
    pub pending: Option<Task>,
    pub reply: bool,
    pub collapsed: bool,
    cancel: Option<Arc<AtomicBool>>,
}

impl Session {
    pub fn stop(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.pending = None;
        self.preview.clear();
    }
    pub fn multiple(&self) -> bool {
        self.id.is_some() && self.drafts.len() > 1
    }
    // An ungrounded gloss is discarded independently of a verified alternative.
    fn reading(&self) -> Option<(&str, &str)> {
        match self.note.as_ref() {
            Some((phrase, meaning)) => Some((phrase, meaning)),
            None if self.index == 0 && self.alternative.is_some() => Some(("", "")),
            None => None,
        }
    }

    pub fn title(&self) -> String {
        let draft = &self.drafts[self.index];
        format!(
            "{}  ·  {}/{}",
            draft.label,
            self.index + 1,
            self.drafts.len()
        )
    }
    pub(super) fn route(&self) -> Option<&str> {
        self.drafts.get(self.index)?.route.as_deref()
    }

    fn push(&mut self, label: &str, text: String, reply: bool) {
        self.push_from(label, text, reply, None);
    }

    fn push_from(&mut self, label: &str, text: String, reply: bool, route: Option<String>) {
        if let Some(pos) = self
            .drafts
            .iter()
            .position(|draft| draft.text == text && draft.reply == reply)
        {
            self.index = pos;
            return;
        }
        if self.drafts.len() >= 10 {
            self.drafts.remove(1);
        }
        self.index = self.drafts.len();
        self.drafts.push(Draft {
            route,
            label: label.into(),
            text,
            reply,
        });
    }
}

fn show_explanation(meaning: &str, alternative: Option<&str>) -> bool {
    let normalized = |s: &str| s.trim().trim_end_matches(['。', '.']).trim().to_owned();
    !meaning.trim().is_empty()
        && alternative.is_none_or(|text| normalized(text) != normalized(meaning))
}

impl PanelView {
    pub(super) fn reset_ai(&mut self, cx: &mut Context<Self>) {
        self.ai.stop();
        self.ai_started = false;
        self.ai = Session::default();
        self.instruction.update(cx, |input, cx| input.clear(cx));
        self.editor
            .update(cx, |input, cx| input.highlight(None, cx));
    }

    pub(super) fn sync_ai(&mut self, cx: &mut Context<Self>) {
        let state = self.model.read(cx);
        if state.panel_mode != PanelMode::Full {
            self.ai.stop();
            return;
        }
        let current = state.result.as_ref().filter(|r| {
            state.panel_mode == PanelMode::Full
                && r.phase == ResultPhase::Completed
                && !r.stale(
                    self.editor.read(cx).text(),
                    &state.active_action,
                    &state.settings,
                )
        });
        let record = state.result.as_ref().map(|r| r.id);
        let current_id = current.map(|r| r.id);
        if current_id.is_none() && record == self.ai.record {
            if self.ai.id.take().is_some() {
                self.ai.stop();
                self.editor.update(cx, |e, cx| e.highlight(None, cx));
            }
            return;
        }
        if current_id != self.ai.id && current_id == self.ai.record {
            self.ai.id = current_id;
            if !self.ai.collapsed {
                self.editor.update(cx, |e, cx| {
                    e.highlight(self.ai.note.as_ref().map(|n| n.0.as_str()), cx)
                });
            }
        } else if current_id != self.ai.id || (self.ai.record.is_some() && record != self.ai.record)
        {
            let init = current.map(|r| (r.id, r.text.clone(), r.mode.clone()));
            self.reset_ai(cx);
            if let Some((id, original, mode)) = init {
                self.ai.id = Some(id);
                self.ai.record = Some(id);
                self.ai.push(
                    if mode == TRANSLATE_ID {
                        "初译"
                    } else {
                        "原版"
                    },
                    original,
                    false,
                );
            }
        }
        if !self.source_folded
            && writing::resolve(
                &self.model.read(cx).settings,
                !self.model.read(cx).api_key.is_empty(),
                true,
            ) == Some(WritingService::System)
            && self.ai.id.is_some()
            && !self.ai_started
        {
            self.ai_started = true;
            let source = self.editor.read(cx).text();
            let state = self.model.read(cx);
            if state.active_action == TRANSLATE_ID
                && state
                    .result
                    .as_ref()
                    .is_some_and(|r| r.terms.plan().is_none() && !r.dictionary)
                && source.chars().count() <= 1000
                && !language::matches_my_language(
                    source,
                    state.source_language(source),
                    &state.settings.my_language,
                )
                && source.chars().any(char::is_alphabetic)
            {
                self.ask(Task::Read, cx);
            }
        }
    }

    pub(super) fn switch_draft(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(draft) = self.ai.drafts.get(index) else {
            return;
        };
        self.ai.index = index;
        self.ai.error = None;
        self.model.update(cx, |state, cx| {
            if let Some(result) = state.result.as_mut()
                && Some(result.id) == self.ai.id
            {
                result.select_draft(draft.text.clone());
                state.copy_feedback = None;
                cx.notify();
            }
        });
        self.result_scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    fn accept_draft(
        &mut self,
        task: Task,
        text: &str,
        reply: bool,
        submitted: &str,
        route: &str,
        cx: &mut Context<Self>,
    ) {
        self.ai.push_from(
            task.label(),
            text.trim().into(),
            reply,
            Some(route.to_owned()),
        );
        self.switch_draft(self.ai.index, cx);
        if matches!(task, Task::Custom | Task::Reply)
            && self.instruction.read(cx).text().trim() == submitted
        {
            self.instruction.update(cx, |e, cx| e.clear(cx));
            self.ai.reply = false;
            self.custom_instruction = false;
        }
    }

    pub(super) fn ask(&mut self, task: Task, cx: &mut Context<Self>) {
        let Some(id) = self.ai.id else {
            return;
        };
        if task == Task::Read {
            self.ai_started = true;
        }
        let source = self.source_text(cx);
        let state = self.model.read(cx);
        let selection = self.editor.read(cx).selected_text().unwrap_or_default();
        let (_, foreign_language) = state.settings.request_languages();
        let translation_target = self.options.target(&state.settings, &source);
        let source_language = state
            .source_language(&source)
            .map(|l| l.display_name())
            .unwrap_or(&foreign_language);
        let draft = &self.ai.drafts[self.ai.index];
        let reply = task == Task::Reply || draft.reply;
        let target = if state.active_action != TRANSLATE_ID || reply {
            source_language
        } else {
            &translation_target
        };
        let instruction = self.instruction.read(cx).text().trim();
        if matches!(task, Task::Reply | Task::Custom) && instruction.is_empty() {
            return;
        }
        let submitted = instruction.to_owned();
        let mut query = Query::new(
            task,
            target,
            &source,
            &draft.text,
            &selection,
            instruction,
            reply,
        );
        if let Some(english) = query.preset() {
            self.ai.stop();
            self.accept_draft(task, english, true, &submitted, "本机 · 快捷回复", cx);
            cx.notify();
            return;
        }
        let Some(engine) = writing::resolve(&state.settings, !state.api_key.is_empty(), true)
        else {
            self.model.update(cx, |s, cx| s.open_writing_settings(cx));
            return;
        };
        let route = crate::state::privacy::writing_label(&state.settings, Some(engine));
        let local = engine != WritingService::Model;
        let offer_translation = local
            && selection.is_empty()
            && state.active_action == TRANSLATE_ID
            && language::Lang::from_name(target) == Some(language::Lang::ZhCn)
            && !reply
            && source.chars().count() <= 500;
        query.offer_translation = offer_translation;
        self.ai.stop();
        let settings = state.settings.clone();
        let key = if local {
            String::new()
        } else {
            state.api_key.clone()
        };
        self.ai.pending = Some(task);
        self.ai.error = None;
        if task == Task::Read {
            self.ai.collapsed = false;
            self.result_scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.ai.cancel = Some(cancel.clone());
        let (tx, rx) = async_channel::bounded(8);
        let worker_cancel = cancel.clone();
        std::thread::spawn(move || {
            let previews = tx.clone();
            let result = query.run(engine, settings, &key, &worker_cancel, move |snapshot| {
                let _ = previews.try_send(Event::Preview(snapshot));
            });
            let _ = tx.send_blocking(Event::Done(result));
        });
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let _ = this.update(cx, |view, cx| {
                    let state = view.model.read(cx);
                    if view.ai.id != Some(id)
                        || state.panel_mode != PanelMode::Full
                        || state.result.as_ref().map(|r| r.id) != Some(id)
                        || view.editor.read(cx).text() != source
                    {
                        return;
                    }
                    match event {
                        Event::Preview(text) => view.ai.preview = text,
                        Event::Done(outcome) => {
                            view.ai.stop();
                            match outcome {
                                Ok(text) if task == Task::Read => {
                                    let reading = writing::reading(
                                        &text,
                                        &source,
                                        &view.ai.drafts[0].text,
                                        &selection,
                                        local,
                                        offer_translation,
                                    );
                                    view.ai.alternative_route = Some(route.clone());
                                    view.ai.alternative = reading.alternative;
                                    view.ai.note = reading.note;
                                    view.editor.update(cx, |e, cx| {
                                        e.highlight(
                                            view.ai
                                                .note
                                                .as_ref()
                                                .map(|(phrase, _)| phrase.as_str()),
                                            cx,
                                        )
                                    });
                                }
                                Ok(text) => {
                                    view.accept_draft(task, &text, reply, &submitted, &route, cx)
                                }
                                Err(message) => view.ai.error = Some(message),
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

impl PanelView {
    pub(super) fn options_row(
        &self,
        source: &str,
        show_foreign: bool,
        service: Option<String>,
        t: &Theme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = self.model.read(cx);
        let from = state
            .source_language(source)
            .map(|l| l.display_name())
            .unwrap_or_else(|| {
                if source.chars().any(|c| c.is_ascii_alphabetic())
                    && source.chars().all(|c| !c.is_alphabetic() || c.is_ascii())
                {
                    "English"
                } else {
                    "自动识别"
                }
            });
        let to = self.options.target(&state.settings, source);
        let swap = self.ai.id.is_some()
            && state.active_action == TRANSLATE_ID
            && !self.ai.drafts[self.ai.index].reply;
        let target_label = if self.foreign_editing {
            let width = (text_advance(self.foreign_input.read(cx).text(), ui::LABEL) + 28.)
                .clamp(76., 146.);
            glass::well(t, ui::INNER_RADIUS, true)
                .flex()
                .items_center()
                .px(px(7.))
                .w(px(width))
                .h(px(27.))
                .line_height(px(18.))
                .child(self.foreign_input.clone())
                .into_any_element()
        } else {
            div()
                .id(if self.picker.is_some() {
                    "picking-language"
                } else {
                    "foreign-language"
                })
                .min_w(px(0.))
                .max_w(px(114.))
                .h(px(26.))
                .flex()
                .items_center()
                .gap_1()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.accent_text)
                .child(div().min_w(px(0.)).truncate().child(to))
                .when(show_foreign && !state.is_streaming(), |el| {
                    el.px(px(5.))
                        .rounded(px(ui::INNER_RADIUS))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.surface_dim))
                        .child(glyph("icons/chevron-down.svg", 12., t.accent_text))
                        .tooltip(tooltip(format!("仅本次切换语言  {PRIMARY_MOD}L")))
                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                            this.choose_target(event.position(), window, cx)
                        }))
                })
                .into_any_element()
        };
        div()
            .h(px(OPTIONS_HEIGHT))
            .flex_shrink_0()
            .mx(px(FRAME + 4.))
            .pb(px(FRAME))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(ui::LABEL))
            .text_color(t.text_secondary)
            .when(state.active_action == TRANSLATE_ID, |row| {
                row.child(
                    div()
                        .min_w(px(0.))
                        .max_w(px(76.))
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(from),
                )
            })
            .when(state.active_action == TRANSLATE_ID, |row| {
                row.child(
                    (if swap { glass::raised(t, 14.) } else { div() })
                        .id("reverse")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.))
                        .flex_shrink_0()
                        .rounded(px(14.))
                        .child(glyph(
                            if swap {
                                "icons/swap.svg"
                            } else {
                                "icons/arrow-right.svg"
                            },
                            17.,
                            t.accent_text,
                        ))
                        .when(swap, |el| {
                            el.cursor_pointer()
                                .tooltip(tooltip("反向翻译"))
                                .hover(|s| s.bg(t.surface_dim))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let Some(draft) = this.ai.drafts.get(this.ai.index) else {
                                        return;
                                    };
                                    let folded = this.source_folded;
                                    let target = language::detect_lang(this.editor.read(cx).text())
                                        .map(|lang| lang.display_name().to_owned());
                                    let engine = this.options.engine.take();
                                    this.set_source(draft.text.clone(), cx);
                                    this.options = TranslationOptions { target, engine };
                                    this.source_folded = folded;
                                    this.model.update(cx, |s, cx| {
                                        s.set_active_action(TRANSLATE_ID.into(), cx)
                                    });
                                    this.submit_current(window, cx);
                                }))
                        }),
                )
                .child(target_label)
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .justify_end()
                    .items_center()
                    .when(self.foreign_editing, |el| {
                        el.child(
                            TextButton::icon_only("commit-foreign", "icons/check.svg", "确定语言")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.commit_foreign(window, cx)
                                })),
                        )
                    })
                    .when_some(service.filter(|_| !self.foreign_editing), |row, label| {
                        row.child(
                            div()
                                .id(if self.picker.is_some() {
                                    "picking-engine"
                                } else {
                                    "panel-service"
                                })
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .min_w(px(0.))
                                .h(px(26.))
                                .px(px(7.))
                                .rounded(px(13.))
                                .text_size(px(ui::CAPTION))
                                .when(!state.is_streaming(), |button| {
                                    button
                                        .cursor_pointer()
                                        .hover(|style| style.bg(t.surface_dim))
                                        .tooltip(tooltip(if state.active_action == TRANSLATE_ID {
                                            "仅本次切换引擎"
                                        } else {
                                            "模型设置"
                                        }))
                                        .on_click(cx.listener(|this, event, window, cx| {
                                            this.choose_engine(event, window, cx)
                                        }))
                                })
                                .child(div().min_w(px(0.)).truncate().child(label))
                                .child(glyph("icons/chevron-down.svg", 12., t.text_secondary)),
                        )
                    }),
            )
            .child(
                glass::rail(t)
                    .flex_shrink_0()
                    .when(
                        self.source_folded
                            && !state.is_streaming()
                            && state.result.as_ref().is_some_and(|r| r.is_copyable()),
                        |row| {
                            row.child(
                                TextButton::icon_only(
                                    "retry-answer",
                                    "icons/retry.svg",
                                    "重新执行  ↵",
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.show_options = false;
                                        this.submit_current(window, cx);
                                    },
                                )),
                            )
                            .child(
                                TextButton::icon_only(
                                    "copy-picture",
                                    "icons/picture.svg",
                                    format!("复制图片  {}", copy_image_glyphs()),
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.show_options = false;
                                        this.model
                                            .update(cx, |state, cx| state.copy_result_image(cx));
                                    },
                                )),
                            )
                        },
                    )
                    .child(
                        TextButton::icon_only(
                            "panel-settings",
                            "icons/settings.svg",
                            format!("设置  {PRIMARY_MOD},"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |s, cx| s.open_settings(cx))
                        })),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn result_icon(&self, action: &str) -> &'static str {
        if self.ai.multiple() && self.ai.drafts[self.ai.index].reply {
            "icons/reply.svg"
        } else {
            action_icon(action)
        }
    }

    pub(super) fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        if !self.ai.multiple() {
            return;
        }
        self.ai.stop();
        self.switch_draft(
            (self.ai.index as isize + step).rem_euclid(self.ai.drafts.len() as isize) as usize,
            cx,
        );
    }

    pub(super) fn draft_button(&self, dir: isize, cx: &Context<Self>) -> AnyElement {
        let (id, icon, hint) = if dir < 0 {
            ("older", "icons/previous.svg", "上一稿")
        } else {
            ("newer", "icons/next.svg", "下一稿")
        };
        TextButton::icon_only(id, icon, hint)
            .on_click(cx.listener(move |this, _, _, cx| this.step(dir, cx)))
            .into_any_element()
    }

    fn alternative(&self) -> Option<String> {
        if self.ai.index != 0 {
            return None;
        }
        self.ai.alternative.clone()
    }

    pub(super) fn assistant_height(&self, cx: &App) -> f32 {
        if self.ai.id.is_none() {
            return 0.;
        }
        let width = self.model.read(cx).panel_width
            - 2. * WINDOW_INSET
            - if self.source_folded {
                QUICK_WIDTH_DELTA
            } else {
                0.
            };
        let extra = if self.ai.error.is_some() {
            56.
        } else if self.ai.pending.is_some() {
            32. + estimate_height(&self.ai.preview, width, 14., 22., 1, 154.)
        } else if self.ai.collapsed {
            0.
        } else if let Some((_, meaning)) = self.ai.reading() {
            let explanation = if show_explanation(meaning, self.alternative().as_deref()) {
                estimate_height(meaning, width, 14., 22., 1, 154.)
            } else {
                0.
            };
            44. + explanation
                + self.alternative().map_or(0., |text| {
                    14. + estimate_height(&text, width - 110., 14., 22., 1, 110.)
                })
        } else {
            0.
        };
        self.strip_height(cx) + extra
    }

    pub(super) fn note(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        self.ai.id?;
        let mut body = div()
            .mt(px(10.))
            .pt(px(10.))
            .border_t_1()
            .border_color(t.border)
            .font_family(t.ui_font.clone())
            .text_size(px(ui::ROW_TITLE))
            .line_height(px(22.))
            .text_color(t.text_primary);
        if let Some(message) = &self.ai.error {
            body = body.child(message.clone());
        } else if let Some(task) = self.ai.pending {
            let label = if task == Task::Read {
                "正在读懂语境"
            } else {
                "正在起草"
            };
            body = body
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.))
                        .text_color(t.accent_text)
                        .when(self.ai.preview.is_empty(), |el| {
                            el.child(crate::pine::activity(
                                ("assistant-wait", task as usize),
                                t.dark,
                            ))
                        })
                        .child(label)
                        .child(
                            TextButton::icon_only("cancel-edit", "icons/stop.svg", "停止生成")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ai.stop();
                                    cx.notify();
                                })),
                        ),
                )
                .child(self.ai.preview.clone());
        } else {
            if self.ai.collapsed {
                return None;
            }
            let (phrase, meaning) = self.ai.reading()?;
            let label = if phrase.is_empty() {
                "语境解读"
            } else {
                phrase
            }
            .to_owned();
            body = body
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .min_w(px(0.))
                                .text_color(t.accent_text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(glyph("icons/model.svg", 15., t.accent))
                                .child(div().min_w(px(0.)).truncate().child(label)),
                        )
                        .child(
                            div()
                                .id("collapse-note")
                                .flex()
                                .items_center()
                                .gap_1()
                                .flex_shrink_0()
                                .rounded(px(ui::INNER_RADIUS))
                                .px(px(6.))
                                .text_size(px(ui::CAPTION))
                                .text_color(t.text_secondary)
                                .cursor_pointer()
                                .hover(|style| style.bg(t.surface_dim))
                                .tooltip(tooltip("收起解读"))
                                .child(glyph("icons/chevron-up.svg", 15., t.text_secondary))
                                .tab_index(0)
                                .focus(|style| style.border_2().border_color(t.accent))
                                .map(|el| {
                                    accessible::button(
                                        el,
                                        "收起解读",
                                        cx.listener(|this, _, _, cx| {
                                            this.ai.collapsed = true;
                                            this.editor.update(cx, |e, cx| e.highlight(None, cx));
                                            cx.notify();
                                        }),
                                    )
                                }),
                        ),
                )
                .when(
                    show_explanation(meaning, self.alternative().as_deref()),
                    |el| {
                        el.child(accessible::description(
                            div().relative().child(meaning.to_owned()),
                            format!("{phrase}，{meaning}"),
                        ))
                    },
                )
                .when_some(self.alternative(), |el, text| {
                    el.child(
                        div()
                            .id("use-natural")
                            .tooltip(tooltip("采用自然译法"))
                            .mt(px(8.))
                            .w_full()
                            .flex()
                            .gap_3()
                            .items_center()
                            .cursor_pointer()
                            .rounded(px(ui::INNER_RADIUS))
                            .hover(|s| s.bg(t.accent_soft))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t.accent_text)
                                    .flex_shrink_0()
                                    .child("自然译法"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .whitespace_normal()
                                    .child(text.clone()),
                            )
                            .child(
                                glass::raised(t, 12.)
                                    .px(px(8.))
                                    .h(px(24.))
                                    .text_size(px(12.))
                                    .text_color(t.accent_text)
                                    .flex_shrink_0()
                                    .flex()
                                    .gap_1()
                                    .items_center()
                                    .child(glyph("icons/check.svg", 15., t.accent_text)),
                            )
                            .tab_index(0)
                            .focus(|style| style.border_2().border_color(t.accent))
                            .map(|el| {
                                accessible::button(
                                    el,
                                    format!("采用自然译法，{text}"),
                                    cx.listener(move |this, _, window, cx| {
                                        window.focus(&this.focus_handle);
                                        this.ai.push_from(
                                            "自然译法",
                                            text.clone(),
                                            false,
                                            this.ai.alternative_route.clone(),
                                        );
                                        this.switch_draft(this.ai.index, cx);
                                    }),
                                )
                            }),
                    )
                });
        }
        Some(body.into_any_element())
    }

    pub(super) fn send_instruction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.instruction.read(cx).text().trim().is_empty() {
            self.instruction.read(cx).focus(window);
            return;
        }
        self.ask(
            if self.ai.reply {
                Task::Reply
            } else {
                Task::Custom
            },
            cx,
        );
        self.editor.read(cx).focus(window);
    }

    pub(super) fn strip_height(&self, cx: &App) -> f32 {
        if self.source_folded && !self.ai.reply && !self.custom_instruction {
            return 0.;
        }
        let presets = self.ai.reply && self.instruction.read(cx).text().is_empty();
        let actions = !self.source_folded || !self.ai.reply;
        FRAME + 44. + if presets { 36. } else { 0. } + if actions { 44. } else { 0. }
    }

    pub(super) fn toggle_prompt(
        &mut self,
        reply: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = if reply {
            !self.ai.reply
        } else {
            !self.custom_instruction
        };
        self.show_options = false;
        self.foreign_editing = false;
        self.ai.reply = open && reply;
        self.custom_instruction = open && !reply;
        if open {
            self.instruction.read(cx).focus(window);
        } else {
            window.focus(&self.focus_handle);
        }
        cx.notify();
    }

    pub(super) fn toggle_reading(&mut self, cx: &mut Context<Self>) {
        if self.ai.reading().is_some() && self.editor.read(cx).selected_text().is_none() {
            self.ai.collapsed = !self.ai.collapsed;
            let highlight = self
                .ai
                .note
                .as_ref()
                .filter(|_| !self.ai.collapsed)
                .map(|n| n.0.as_str());
            self.editor.update(cx, |e, cx| e.highlight(highlight, cx));
            cx.notify();
        } else if self.ai.pending == Some(Task::Read) {
            self.ai.stop();
            cx.notify();
        } else {
            self.ask(Task::Read, cx);
        }
    }

    pub(super) fn editor_strip(
        &self,
        t: &Theme,
        show_engine: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let ai = &self.ai;
        let selected = self.editor.read(cx).selected_text().is_some();
        let focus = self
            .instruction
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let state = self.model.read(cx);
        let filled = !self.instruction.read(cx).text().trim().is_empty();
        let engine = writing::resolve(&state.settings, !state.api_key.is_empty(), true)
            .map_or("选写作模型", WritingService::label);
        div()
            .h(px(self.strip_height(cx)))
            .flex_shrink_0()
            .px(px(FRAME))
            .pb(px(FRAME))
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(!self.source_folded || !ai.reply, |row| {
                row.child(
                    div()
                        .flex()
                        .gap_2()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .child(
                            glass::rail(t).min_w(px(0.)).flex_1().child(
                                div()
                                    .id("editor-actions")
                                    .w_full()
                                    .justify_between()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .overflow_x_scroll()
                                    .children(
                                        [
                                            Task::Read,
                                            Task::Brief,
                                            Task::Formal,
                                            Task::Casual,
                                            Task::Reply,
                                        ]
                                        .into_iter()
                                        .filter(|task| {
                                            !self.source_folded
                                                || !matches!(task, Task::Read | Task::Reply)
                                        })
                                        .map(|task| {
                                            let label = match task {
                                                Task::Read if selected => "解释选词",
                                                Task::Reply => "帮我回",
                                                _ => task.label(),
                                            };
                                            let button = match task {
                                                Task::Read => TextButton::icon_only(
                                                    task.label(),
                                                    "icons/reader.svg",
                                                    format!("{label}  {PRIMARY_MOD}E"),
                                                ),
                                                Task::Reply => {
                                                    TextButton::new(task.label(), "帮我回")
                                                        .accessible_label(format!(
                                                            "帮我回  {PRIMARY_MOD}R"
                                                        ))
                                                }
                                                _ => TextButton::new(task.label(), label),
                                            };
                                            button
                                                .variant(TextButtonVariant::Segment)
                                                .selected(if task == Task::Reply {
                                                    ai.reply
                                                } else {
                                                    ai.pending == Some(task)
                                                })
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        if task == Task::Reply {
                                                            this.toggle_prompt(true, window, cx);
                                                        } else if task == Task::Read {
                                                            this.toggle_reading(cx);
                                                        } else {
                                                            this.ai.reply = false;
                                                            this.ask(task, cx);
                                                        }
                                                        cx.notify();
                                                    },
                                                ))
                                        }),
                                    ),
                            ),
                        )
                        .when(show_engine, |row| {
                            row.child(
                                div()
                                    .id("assistant-engine")
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_1()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(14.))
                                    .child(glyph("icons/model.svg", 15., t.accent_text))
                                    .text_size(px(ui::CAPTION))
                                    .text_color(t.accent_text)
                                    .font_weight(FontWeight::MEDIUM)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.surface_dim))
                                    .tab_index(0)
                                    .focus(|style| style.border_2().border_color(t.accent))
                                    .map(|el| {
                                        accessible::button(
                                            el,
                                            format!("选择写作模型，{engine}"),
                                            cx.listener(|this, _, _, cx| {
                                                this.model.update(cx, |s, cx| {
                                                    s.open_writing_settings(cx)
                                                });
                                            }),
                                        )
                                    })
                                    .child(engine),
                            )
                        }),
                )
            })
            .when(
                ai.reply && self.instruction.read(cx).text().is_empty(),
                |el| {
                    el.child(div().flex().items_center().gap_2().h(px(28.)).children(
                        REPLY_PRESETS.map(|(label, reply, _)| {
                            glass::raised(t, 14.).child(TextButton::new(label, label).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.instruction.update(cx, |e, cx| e.set_text(reply, cx));
                                    this.send_instruction(window, cx);
                                }),
                            ))
                        }),
                    ))
                },
            )
            .when(
                !self.source_folded || self.custom_instruction || ai.reply,
                |el| {
                    el.child(
                        glass::well(t, 22., focus)
                            .h(px(44.))
                            .pl(px(WINDOW_INSET - FRAME - 1.))
                            .pr(px(7.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_text()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.instruction.read(cx).focus(window)
                                }),
                            )
                            .child(glyph(
                                if ai.reply {
                                    "icons/reply.svg"
                                } else {
                                    "icons/model.svg"
                                },
                                17.,
                                t.accent,
                            ))
                            .when(ai.reply, |el| {
                                el.child(
                                    div()
                                        .text_color(t.accent_text)
                                        .text_size(px(12.))
                                        .child("回复"),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(ui::ROW_TITLE))
                                    .line_height(px(20.))
                                    .child(self.instruction.clone()),
                            )
                            .when(!filled && !focus && !ai.reply, |el| {
                                el.child(key_cap(format!("{PRIMARY_MOD}K"), t))
                            })
                            .child(
                                (if filled {
                                    glass::primary(t, 14.)
                                } else {
                                    glass::raised(t, 14.)
                                })
                                .id("send-edit")
                                .tooltip(tooltip("生成草稿  ↵"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(28.))
                                .flex_shrink_0()
                                .cursor_pointer()
                                .hover(|el| el.opacity(0.88))
                                .active(|el| el.opacity(ui::PRESS))
                                .tab_index(0)
                                .focus(|style| style.border_2().border_color(t.accent))
                                .map(|el| {
                                    accessible::button(
                                        el,
                                        "生成草稿",
                                        cx.listener(|this, _, window, cx| {
                                            this.send_instruction(window, cx)
                                        }),
                                    )
                                })
                                .child(
                                    gpui::svg()
                                        .path("icons/arrow-up.svg")
                                        .size(px(16.))
                                        .text_color(if filled {
                                            t.selected_ink
                                        } else {
                                            t.accent_text
                                        }),
                                ),
                            ),
                    )
                },
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn identical_explanation_and_translation_take_only_one_row() {
        assert!(!show_explanation(
            "请确认会议时间。",
            Some(" 请确认会议时间 ")
        ));
        assert!(show_explanation(
            "确认会议开始的时间。",
            Some("请确认会议时间。")
        ));
        assert!(show_explanation("请确认会议时间。", None));
    }

    use super::*;
    #[test]
    fn preset_replies_preserve_questions_and_only_match_unchanged_english_replies() {
        for (_, text, english) in REPLY_PRESETS {
            assert_eq!(preset_reply(Task::Reply, "English", text), Some(english));
            assert_eq!(preset_reply(Task::Reply, "French", text), None);
            assert_eq!(preset_reply(Task::Formal, "English", text), None);
            assert_eq!(
                preset_reply(Task::Reply, "English", &format!("{text}谢谢！")),
                None
            );
        }
        assert_eq!(
            preset_reply(Task::Reply, "en", "方便再补充一些细节吗？"),
            Some("Could you share a few more details?")
        );
    }

    #[test]
    fn keeps_the_reply_language_across_edits_and_backtracking() {
        let mut session = Session {
            id: Some(9),
            ..Default::default()
        };
        session.push("初译", "好".into(), false);
        session.push("回复", "Sure".into(), true);
        session.push("正式", "Certainly".into(), true);
        assert!(session.drafts[session.index].reply);
        assert_eq!(session.title(), "正式  ·  3/3");
        session.push("正式", "好".into(), false);
        assert_eq!(session.index, 0);
        assert!(!session.drafts[session.index].reply);
    }

    #[test]
    fn cancelling_discards_partial_content() {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut session = Session {
            cancel: Some(cancel.clone()),
            pending: Some(Task::Formal),
            preview: "partial".into(),
            ..Default::default()
        };
        session.stop();
        assert!(cancel.load(Ordering::Relaxed));
        assert!(session.pending.is_none());
        assert!(session.preview.is_empty());
    }

    #[test]
    fn edits_keep_names_and_reply_deadlines_under_control() {
        assert!(adds_salutation(
            "Shall we meet?",
            "Hey Lisa, shall we meet?"
        ));
        assert!(adds_salutation("周三见。", "嗨，丽莎，周三见。"));
        assert!(!adds_salutation(
            "Hi Alex, how are you?",
            "Hey Alex, how's it going?"
        ));
        assert!(
            !Task::Reply
                .instructions("English", "English")
                .contains("shortly")
        );
        let line = "Could you give me a heads-up?";
        assert_eq!(
            split_note("give someone a heads-up\n提前提醒", line, "").0,
            "heads-up"
        );
    }

    #[test]
    fn a_rejected_gloss_does_not_hide_a_valid_alternative() {
        let mut s = Session {
            alternative: Some("会议在中午十二点开始。".into()),
            ..Session::default()
        };
        assert_eq!(s.reading(), Some(("", "")));
        s.index = 1;
        assert!(s.reading().is_none());
        s.note = Some(("at noon".into(), "在中午".into()));
        assert_eq!(s.reading(), Some(("at noon", "在中午")));
    }

    #[test]
    fn anchors_only_exact_source_phrases() {
        assert_eq!(
            split_note("“circle back”\n稍后再谈", "Let's circle back", ""),
            ("circle back".into(), "稍后再谈".into())
        );
        assert_eq!(
            split_note("I'm on the fence\n犹豫", "I’m on the fence.", "").0,
            "I’m on the fence"
        );
        assert_eq!(split_note("fake\n解释", "原文", "").0, "");
        assert_eq!(split_note("解释", "原文", "原文").1, "解释");
    }
    #[test]
    fn drafts_keep_their_actual_destination_after_switching_engines() {
        let mut s = Session::default();
        s.push("初译", "你好".into(), false);
        s.push_from("回复", "Sure".into(), true, Some("本机 · 快捷回复".into()));
        s.push_from(
            "正式",
            "Certainly.".into(),
            true,
            Some("自选 · example.org".into()),
        );
        assert_eq!(s.route(), Some("自选 · example.org"));
        s.index = 1;
        assert_eq!(s.route(), Some("本机 · 快捷回复"));
        s.index = 0;
        assert_eq!(s.route(), None);
    }

    #[test]
    fn retains_original_and_deduplicates_revisions() {
        let mut s = Session::default();
        for i in 0..15 {
            s.push("精简", i.to_string(), false);
        }
        s.push("恢复", "0".into(), false);
        assert_eq!(s.index, 0);
        assert_eq!(s.drafts.len(), 10);
        assert_eq!(s.drafts[0].text, "0");
    }
}
