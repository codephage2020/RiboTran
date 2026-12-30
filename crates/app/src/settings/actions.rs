//! Writing models, action management and draft previews.
use super::*;
use crate::components::action_icon;
use ribotran_core::config::TextAction;
use ribotran_core::prompt::ProcessingRequest;
use ribotran_core::provider::ModelError;

/// The fixed sample the Actions tab runs an action against. It is a natural, slightly
/// redundant message from work, so translation, rewriting and extraction all show something.
const SAMPLE_TEXT: &str = "想跟你同步一下，原定周五的分享会要改到下周三下午三点，地点还是二楼会议室。\
     主要是因为演示还没准备好，有几处细节想再确认一下。如果这个时间不方便，\
     麻烦明天中午前告诉我，我们再一起看看怎么安排。";

const STOP_PREVIEW_HINT: &str = "先停止试运行";

/// A run of the selected action against the sample. It never touches the panel's result.
#[derive(Clone, Debug, PartialEq)]
enum PreviewPhase {
    Running,
    Completed,
    Stopped,
    Failed(String),
}

#[derive(Clone, Debug)]
pub(super) struct PreviewRecord {
    text: String,
    phase: PreviewPhase,
    /// What this run used; a later configuration or prompt makes it stale.
    fingerprint: String,
}

impl PreviewRecord {
    pub(super) fn is_running(&self) -> bool {
        self.phase == PreviewPhase::Running
    }
}

enum PreviewEvent {
    Delta(String),
    Snapshot(String),
    Finished,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewEngine {
    LocalTranslation(&'static str),
    Action(WritingService),
}

fn preview_engine(
    settings: &ribotran_core::Settings,
    has_key: bool,
    action: &str,
) -> Option<PreviewEngine> {
    if action == TRANSLATE_ID && settings.translate_service != MODEL_SERVICE {
        let def = settings.translate_service_definition()?;
        return def
            .ollama_model()
            .map(|_| PreviewEngine::LocalTranslation(def.name));
    }
    crate::writing::for_action(settings, has_key, action).map(PreviewEngine::Action)
}

/// A discarded draft belongs to the action that was being edited.
#[derive(Clone, Debug)]
pub(super) enum Undo {
    Deleted {
        action: TextAction,
        index: usize,
    },
    Discarded {
        action: String,
        name: String,
        prompt: String,
    },
}

impl Undo {
    fn applies_to(&self, tab: SettingsTab, selected: Option<&str>) -> bool {
        tab == SettingsTab::Actions
            && match self {
                Self::Deleted { .. } => true,
                Self::Discarded { action, .. } => Some(action.as_str()) == selected,
            }
    }
}

impl SettingsView {
    /// The action the editors hold, or `None` when the selection is gone.
    fn saved_action(&self, cx: &App) -> Option<TextAction> {
        let id = self.selected_action.as_deref()?;
        self.model
            .read(cx)
            .settings
            .actions
            .iter()
            .find(|action| action.id == id)
            .cloned()
    }

    /// Whether the editors differ from the saved action.
    pub(super) fn action_dirty(&self, cx: &App) -> bool {
        let Some(saved) = self.saved_action(cx) else {
            return false;
        };
        let name = self.name_input.read(cx).text().replace('\n', " ");
        let prompt = self.prompt_input.read(cx).text();
        name.trim() != saved.name || prompt.trim() != saved.prompt
    }

    /// Whether a draft or a running preview has to be dealt with before the list of actions
    /// changes. The hint says which; the caller only has to stop.
    fn hold_off(&mut self, cx: &mut Context<Self>) -> bool {
        if self.action_dirty(cx) {
            self.fail("先保存或放弃修改");
        } else if self.preview.as_ref().is_some_and(PreviewRecord::is_running) {
            self.fail(STOP_PREVIEW_HINT);
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn load_action_into_editors(&mut self, action: &TextAction, cx: &mut Context<Self>) {
        self.name_input
            .update(cx, |input, cx| input.set_text(action.name.clone(), cx));
        self.prompt_input
            .update(cx, |input, cx| input.set_text(action.prompt.clone(), cx));
    }

    /// Return the saved values and remember the draft so ⌘Z can bring it back.
    pub(super) fn discard_action(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.saved_action(cx) else {
            return;
        };
        // Preserve the actual draft, including empty fields and line breaks.
        self.undo = Some(Undo::Discarded {
            action: saved.id.clone(),
            name: self.name_input.read(cx).text().to_owned(),
            prompt: self.prompt_input.read(cx).text().to_owned(),
        });
        self.load_action_into_editors(&saved, cx);
        cx.notify();
    }

    pub(super) fn can_undo_action(&self, cx: &App) -> bool {
        self.undo
            .as_ref()
            .is_some_and(|undo| undo.applies_to(self.tab, self.selected_action.as_deref()))
            && !self.action_dirty(cx)
    }

    pub(super) fn undo_action(&mut self, cx: &mut Context<Self>) {
        if !self.can_undo_action(cx) {
            return;
        }
        let Some(undo) = self.undo.take() else {
            return;
        };
        match undo {
            Undo::Deleted { action, index } => {
                if !self.save_preference(cx, |next| {
                    next.actions
                        .insert(index.min(next.actions.len()), action.clone());
                }) {
                    self.undo = Some(Undo::Deleted { action, index });
                    return;
                }
                self.selected_action = Some(action.id.clone());
                self.load_action_into_editors(&action, cx);
                self.say("已撤销删除");
            }
            Undo::Discarded { name, prompt, .. } => {
                self.name_input
                    .update(cx, |input, cx| input.set_text(name, cx));
                self.prompt_input
                    .update(cx, |input, cx| input.set_text(prompt, cx));
                self.keep_hint("已撤销放弃的修改");
            }
        }
        cx.notify();
    }

    /// Run the fixed sample with the current draft. This is on demand and does not save it.
    pub(super) fn run_preview(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_action.clone() else {
            return;
        };
        let prompt = self.prompt_input.read(cx).text().trim().to_string();
        if prompt.is_empty() {
            self.fail("提示词不能为空");
            cx.notify();
            return;
        }
        let state = self.model.read(cx);
        let Some(engine) = preview_engine(&state.settings, !state.api_key.is_empty(), &id) else {
            self.fail("请先选择可用的模型");
            cx.notify();
            return;
        };
        let local = engine != PreviewEngine::Action(WritingService::Model);
        if !state.settings.actions.iter().any(|action| action.id == id) {
            return;
        }
        let mut settings = state.settings.clone();
        if let Some(action) = settings.actions.iter_mut().find(|action| action.id == id) {
            action.prompt = prompt.clone();
        }
        let (my_language, foreign_language) = settings.request_languages();
        let request = ProcessingRequest::panel(
            SAMPLE_TEXT.to_string(),
            id.clone(),
            my_language,
            foreign_language,
        );
        let fingerprint = preview_fingerprint(&settings, &id, &prompt, &state.api_key);
        let api_key = if local {
            String::new()
        } else {
            state.api_key.clone()
        };

        if let Some(cancel) = &self.preview_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.preview_generation += 1;
        let generation = self.preview_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.preview_cancel = Some(cancel.clone());
        self.show_preview_sample = false;
        self.preview = Some(PreviewRecord {
            text: String::new(),
            phase: PreviewPhase::Running,
            fingerprint,
        });
        self.hint = None;
        cx.notify();

        let (sender, receiver) = async_channel::unbounded::<PreviewEvent>();
        std::thread::spawn(move || {
            let worker_cancel = cancel;
            if let PreviewEngine::LocalTranslation(_) = engine {
                let result = crate::api::translate_text(&settings, &request.text, None, None);
                if !worker_cancel.load(Ordering::Relaxed) {
                    let event = match result {
                        Ok(text) => {
                            let _ = sender.send_blocking(PreviewEvent::Snapshot(text));
                            PreviewEvent::Finished
                        }
                        Err(message) => PreviewEvent::Failed(message),
                    };
                    let _ = sender.send_blocking(event);
                }
                return;
            }
            if local {
                let updates = sender.clone();
                let result =
                    crate::local_ai::run_action(&request, &settings, &worker_cancel, move |text| {
                        let _ = updates.send_blocking(PreviewEvent::Snapshot(text));
                    });
                let _ = sender.send_blocking(match result {
                    Ok(_) => PreviewEvent::Finished,
                    Err(message) => PreviewEvent::Failed(message),
                });
                return;
            }
            let mut on_text = |delta: &str| {
                let _ = sender.send_blocking(PreviewEvent::Delta(delta.to_string()));
            };
            match provider::send_recovering_length(
                &request,
                &settings,
                &api_key,
                &worker_cancel,
                &mut on_text,
            ) {
                Ok(()) => {
                    let _ = sender.send_blocking(PreviewEvent::Finished);
                }
                Err(error) => {
                    if error == ModelError::Cancelled {
                        let _ = sender.send_blocking(PreviewEvent::Finished);
                    } else {
                        let _ = sender.send_blocking(PreviewEvent::Failed(error.explanation()));
                    }
                }
            }
        });

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            while let Ok(event) = receiver.recv().await {
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.preview_generation != generation {
                            return;
                        }
                        let Some(preview) = &mut this.preview else {
                            return;
                        };
                        match event {
                            PreviewEvent::Snapshot(text) => {
                                if preview.is_running() {
                                    preview.text = text;
                                }
                            }
                            PreviewEvent::Delta(delta) => {
                                if preview.phase == PreviewPhase::Running {
                                    preview.text.push_str(&delta);
                                }
                            }
                            PreviewEvent::Finished => {
                                if preview.phase == PreviewPhase::Running {
                                    preview.phase = if preview.text.is_empty() {
                                        PreviewPhase::Failed(ModelError::EmptyResult.explanation())
                                    } else {
                                        PreviewPhase::Completed
                                    };
                                }
                            }
                            PreviewEvent::Failed(error) => {
                                if preview.phase == PreviewPhase::Running {
                                    preview.phase = PreviewPhase::Failed(error);
                                }
                            }
                        }
                        if !preview.is_running() {
                            this.clear_preview_hint();
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn clear_preview_hint(&mut self) {
        if self
            .hint
            .as_ref()
            .is_some_and(|status| status.text == STOP_PREVIEW_HINT)
        {
            self.hint = None;
        }
    }

    pub(super) fn stop_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = &self.preview_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(preview) = &mut self.preview
            && preview.phase == PreviewPhase::Running
        {
            preview.phase = PreviewPhase::Stopped;
        }
        self.clear_preview_hint();
        cx.notify();
    }

    pub(super) fn select_action(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected_action.as_deref() == Some(id.as_str()) {
            return;
        }
        if self.hold_off(cx) {
            return;
        }
        let found = {
            let state = self.model.read(cx);
            state
                .settings
                .actions
                .iter()
                .find(|action| action.id == id)
                .cloned()
        };
        let Some(action) = found else {
            return;
        };
        self.selected_action = Some(id);
        self.load_action_into_editors(&action, cx);
        self.preview = None;
        self.hint = None;
        cx.notify();
    }

    fn choose_action_template(
        &mut self,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::writing::TEMPLATES;
        let mut choices: Vec<_> = TEMPLATES
            .iter()
            .map(|item| Choice::new(item.name, item.name).icon(item.icon))
            .collect();
        choices.push(Choice::new("", "自定义动作…").icon("icons/pen.svg"));
        self.picker = Some(Picker::open(
            click,
            Choices::list(choices),
            window,
            cx.listener(|this, pick: &Option<String>, window, cx| {
                this.picker = None;
                if let Some(name) = pick {
                    let template = TEMPLATES
                        .iter()
                        .find(|item| item.name == name)
                        .map(|item| (item.name, item.prompt));
                    this.new_action(template, window, cx);
                }
                cx.notify();
            }),
            cx,
        ));
        cx.notify();
    }

    fn new_action(
        &mut self,
        template: Option<(&str, &str)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hold_off(cx) {
            return;
        }
        let id = format!(
            "custom-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis())
                .unwrap_or(0)
        );
        let saved = &self.model.read(cx).settings.actions;
        let (name, prompt) = match template {
            Some((title, prompt)) => {
                let mut name = title.to_owned();
                let mut n = 2;
                while saved.iter().any(|item| item.name == name) {
                    name = format!("{title} {n}");
                    n += 1;
                }
                (name, prompt.to_owned())
            }
            None => (format!("新动作 {}", saved.len() + 1), String::new()),
        };
        let action = TextAction {
            id: id.clone(),
            name,
            prompt,
        };
        let result = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            next.actions.push(action.clone());
            state.store.save_change(&state.settings, &next).map(|_| {
                state.settings = next;
                cx.notify();
            })
        });
        if let Err(error) = result {
            self.fail(format!("新建失败，{error}"));
            cx.notify();
            return;
        }
        self.selected_action = Some(id);
        self.action_list_scroll.scroll_to_bottom();
        self.load_action_into_editors(&action, cx);
        self.preview = None;
        if template.is_some() {
            self.say(format!("已添加「{}」", action.name));
            window.focus(&self.focus_handle);
        } else {
            self.say("填写提示词后保存");
            self.name_input.update(cx, |input, cx| input.select_all(cx));
            self.name_input.read(cx).focus(window);
        }
        cx.notify();
    }

    pub(super) fn apply_action(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.selected_action.clone() else {
            return false;
        };
        let name = self
            .name_input
            .read(cx)
            .text()
            .replace('\n', " ")
            .trim()
            .to_string();
        let prompt = self.prompt_input.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.fail("动作要有名字");
            self.name_input.read(cx).focus(window);
            cx.notify();
            return false;
        }
        if prompt.is_empty() {
            self.fail("提示词不能为空");
            self.prompt_input.read(cx).focus(window);
            cx.notify();
            return false;
        }
        let Some(index) = self
            .model
            .read(cx)
            .settings
            .actions
            .iter()
            .position(|a| a.id == id)
        else {
            self.fail("动作已变更，请重新选择。");
            cx.notify();
            return false;
        };
        if !self.save_preference(cx, |next| {
            next.actions[index].name = name;
            next.actions[index].prompt = prompt;
        }) {
            return false;
        }
        self.say("已保存");
        cx.notify();
        true
    }

    fn restore_default_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_action.clone() else {
            return;
        };
        let Some(default) = TextAction::default_prompt(&id) else {
            return;
        };
        self.prompt_input
            .update(cx, |input, cx| input.set_text(default, cx));
        if self.action_dirty(cx) {
            self.keep_hint("已填回默认提示词，保存后生效");
        } else {
            self.say("已恢复默认提示词。");
        }
        cx.notify();
    }

    pub(super) fn delete_action(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_action.clone() else {
            return;
        };
        if id == TRANSLATE_ID {
            self.fail("「翻译」用于截图翻译与原处翻译，不能删除");
            cx.notify();
            return;
        }
        if self.hold_off(cx) {
            return;
        }
        let removed = {
            let state = self.model.read(cx);
            state
                .settings
                .actions
                .iter()
                .position(|action| action.id == id)
                .map(|index| (index, state.settings.actions[index].clone()))
        };
        let Some((index, action)) = removed else {
            return;
        };
        let next = {
            let state = self.model.read(cx);
            state
                .settings
                .actions
                .iter()
                .find(|candidate| candidate.id != id)
                .map(|candidate| candidate.id.clone())
        };
        if !self.save_preference(cx, |next| {
            next.actions.retain(|candidate| candidate.id != id)
        }) {
            return;
        }
        if self.model.read(cx).active_action == id
            && let Some(replacement) = next.clone()
        {
            self.model
                .update(cx, |state, cx| state.set_active_action(replacement, cx));
        }
        self.undo = Some(Undo::Deleted { action, index });
        self.preview = None;
        match next {
            Some(next) => {
                let found = {
                    let state = self.model.read(cx);
                    state
                        .settings
                        .actions
                        .iter()
                        .find(|candidate| candidate.id == next)
                        .cloned()
                };
                self.selected_action = Some(next);
                if let Some(found) = found {
                    self.load_action_into_editors(&found, cx);
                }
            }
            None => self.selected_action = None,
        }
        self.say(shortcut_text("已删除 · ⌘Z 撤销"));
        cx.notify();
    }

    pub(super) fn move_action(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(id) = self.selected_action.clone() else {
            return;
        };
        let actions = &self.model.read(cx).settings.actions;
        let Some(index) = actions.iter().position(|action| action.id == id) else {
            return;
        };
        let Some(target) = index
            .checked_add_signed(delta)
            .filter(|i| *i < actions.len())
        else {
            return;
        };
        if self.save_preference(cx, |next| next.actions.swap(index, target)) {
            self.action_list_scroll.scroll_to_item(target);
            self.say("首项是面板默认动作");
            cx.notify();
        }
    }

    pub(super) fn choose_writing_model(
        &mut self,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.model.read(cx).settings.writing_service;
        let local_only = self.model.read(cx).settings.local_only;
        let choices = WritingService::ALL
            .into_iter()
            .filter(|engine| !local_only || *engine != WritingService::Model)
            .filter(|engine| *engine != WritingService::System || crate::local_ai::available())
            .map(|engine| {
                Choice::new(engine.id(), engine.label())
                    .checked(current == engine)
                    .detail(match engine {
                        WritingService::Auto
                            if !local_only
                                && self.model.read(cx).settings.is_model_service_complete(true) =>
                        {
                            "动作优先自选模型"
                        }
                        WritingService::Auto => "优先系统 AI",
                        WritingService::System => "本机",
                        WritingService::Qwen3 => "日常写作 · 1.4 GB",
                        WritingService::Qwen3Small => "短句 · 523 MB",
                        WritingService::Model => "翻译页配置 · 外部",
                    })
            })
            .collect();
        self.picker = Some(Picker::open(
            click,
            Choices::list(choices),
            window,
            cx.listener(|this, pick: &Option<String>, _, cx| {
                this.picker = None;
                if let Some(engine) = WritingService::ALL
                    .into_iter()
                    .find(|e| Some(e.id()) == pick.as_deref())
                {
                    let saved = this.model.update(cx, |state, cx| {
                        let mut next = state.settings.clone();
                        next.writing_service = engine;
                        if matches!(engine, WritingService::Qwen3 | WritingService::Qwen3Small) {
                            // Expose the port editor without changing the user's translation defaults.
                            next.set_service_entry(
                                next.service_entry(ServiceKind::Translate, engine.id()),
                            );
                        }
                        state.store.save_change(&state.settings, &next)?;
                        state.settings = next;
                        cx.notify();
                        Ok::<_, anyhow::Error>(())
                    });
                    match saved {
                        Ok(()) => this.say(format!("写作模型 · {}", engine.label())),
                        Err(_) => this.fail("写作模型保存失败，请检查配置目录权限。"),
                    }
                }
                cx.notify();
            }),
            cx,
        ));
        cx.notify();
    }

    fn writing_control(
        &self,
        theme: &Theme,
        settings: &ribotran_core::Settings,
        running: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let engine = settings.writing_service;
        let selected = service::definition(ServiceKind::Translate, engine.id())
            .filter(|d| d.ollama_model().is_some());
        let mut control = div().flex().flex_col().gap(px(3.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(group_title(theme, "写作模型"))
                .child(
                    TextButton::new("writing-model", engine.label())
                        .keyboard()
                        .variant(TextButtonVariant::Control)
                        .icon("icons/chevron-down.svg")
                        .disabled(running)
                        .on_click(cx.listener(Self::choose_writing_model)),
                ),
        );
        control = control.child(
            div()
                .text_size(px(ui::CAPTION))
                .text_color(theme.text_secondary)
                .child("改进、解读、改写、回复与新动作"),
        );
        if let Some(def) = selected {
            control = control.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(self.model_button(def, settings, true, cx))
                    .child(
                        TextButton::new("writing-options", "端口")
                            .keyboard()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.translation_section = TranslationSection::Engines;
                                this.select_tab(SettingsTab::Translate, cx);
                                this.select_definition(ServiceKind::Translate, def.id, cx);
                            })),
                    ),
            );
        } else if engine == WritingService::Model && !self.model.read(cx).model_configured() {
            let label = if self.model.read(cx).credential_issues.model.is_some() {
                "检查模型密钥"
            } else {
                "配置自选模型"
            };
            control = control.child(TextButton::new("writing-setup", label).keyboard().on_click(
                cx.listener(|this, _, _, cx| {
                    this.translation_section = TranslationSection::Engines;
                    this.select_tab(SettingsTab::Translate, cx);
                    this.select_definition(ServiceKind::Translate, MODEL_SERVICE, cx);
                }),
            ));
        }
        control.into_any_element()
    }

    pub(super) fn actions_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        viewport: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let actions = settings.actions.clone();
        let selected = self.selected_action.clone();
        let engine = preview_engine(
            settings,
            !self.model.read(cx).api_key.is_empty(),
            selected.as_deref().unwrap_or(TRANSLATE_ID),
        );
        let dirty = self.action_dirty(cx);
        let running = self.preview.as_ref().is_some_and(PreviewRecord::is_running);
        let locked = dirty || running;
        let name = self.name_input.read(cx).text().replace('\n', " ");
        let saved = self.saved_action(cx);
        let can_restore_default = selected
            .as_deref()
            .and_then(TextAction::default_prompt)
            .is_some_and(|default| self.prompt_input.read(cx).text().trim() != default);
        let can_delete = saved
            .as_ref()
            .is_some_and(|action| action.id != TRANSLATE_ID);

        let current = actions
            .iter()
            .position(|action| selected.as_ref() == Some(&action.id));
        let mut list = div()
            .id("actions-list")
            .max_h(px((viewport - 288.).max(76.)))
            .overflow_y_scroll()
            .track_scroll(&self.action_list_scroll)
            .flex()
            .flex_col()
            .gap_1();
        for (index, action) in actions.iter().enumerate() {
            let is_selected = selected.as_deref() == Some(action.id.as_str());
            let id = action.id.clone();
            let label = if is_selected {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    action.name.clone()
                } else {
                    trimmed.to_string()
                }
            } else {
                action.name.clone()
            };
            list =
                list.child(
                    div()
                        .id(gpui::ElementId::Name(
                            format!("action-item-{}", action.id).into(),
                        ))
                        .w_full()
                        .flex_shrink_0()
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(ui::RADIUS))
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .items_center()
                        .text_size(px(ui::LABEL))
                        .font_weight(if is_selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_selected {
                            theme.accent_text
                        } else {
                            theme.text_primary
                        })
                        .relative()
                        .when(locked && !is_selected, |element| {
                            element.text_color(theme.text_tertiary)
                        })
                        .when(!locked, |element| {
                            element
                                .cursor_pointer()
                                .hover(|style| style.bg(theme.surface_dim))
                                .active(|style| style.opacity(ui::PRESS))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_action(id.clone(), cx)
                                }))
                        })
                        .child(crate::components::selection(
                            gpui::ElementId::Name(format!("action-pill-{}", action.id).into()),
                            is_selected,
                            theme,
                            ui::RADIUS,
                        ))
                        .gap_2()
                        .child(glyph(action_icon(&action.id), 16., theme.accent_text))
                        .child(div().flex_1().min_w(px(0.)).truncate().child(label))
                        .when(index == 0, |row| {
                            row.child(
                                div()
                                    .text_size(px(ui::CAPTION))
                                    .text_color(theme.text_secondary)
                                    .child("默认"),
                            )
                        }),
                );
        }

        let preview_button = TextButton::icon_only(
            "preview-action",
            if running {
                "icons/stop.svg"
            } else {
                "icons/play.svg"
            },
            if running {
                "停止试运行"
            } else {
                "试运行"
            },
        )
        .variant(TextButtonVariant::Control)
        .disabled(!running && (engine.is_none() || saved.is_none()));
        let preview_button = if running {
            preview_button.on_click(cx.listener(|this, _, _, cx| this.stop_preview(cx)))
        } else {
            preview_button.on_click(cx.listener(|this, _, _, cx| this.run_preview(cx)))
        };

        let mut column = div().flex().flex_col().w_full().min_w(px(0.)).gap_3();

        column = column.child(
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(10.))
                .child(
                    div()
                        .w(px(LIST_WIDTH))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(self.writing_control(theme, settings, running, cx))
                        .child(glass::pane(theme).p(px(6.)).child(list))
                        .child(
                            div()
                                .id("new-action")
                                .tooltip(tooltip("从模板新建动作"))
                                .h(px(32.))
                                .px(px(10.))
                                .rounded(px(ui::RADIUS))
                                .border_1()
                                .border_color(theme.border)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .text_size(px(ui::LABEL))
                                .text_color(theme.text_secondary)
                                .when(locked, |element| element.text_color(theme.text_tertiary))
                                .when(!locked, |element| {
                                    element
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme.surface_dim))
                                        .active(|style| style.opacity(ui::PRESS))
                                        .on_click(cx.listener(Self::choose_action_template))
                                })
                                .child(
                                    gpui::svg()
                                        .path("icons/plus.svg")
                                        .size(px(13.5))
                                        .text_color(theme.text_secondary),
                                )
                                .child(div().pl(px(3.)).child("新动作"))
                                .child(div().ml_auto().child(glyph(
                                    "icons/chevron-down.svg",
                                    13.,
                                    theme.text_secondary,
                                ))),
                        )
                        // Reorder and delete belong to the list they act on, not to the
                        // editor: arrows and a trash icon, each one click.
                        .when(saved.is_some(), |column| {
                            column.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .pt(px(2.))
                                    .child(
                                        TextButton::icon_only(
                                            "move-action-up",
                                            "icons/arrow-up.svg",
                                            shortcut_text("上移  ⌥←"),
                                        )
                                        .disabled(current.is_none_or(|i| i == 0))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.move_action(-1, cx)),
                                        ),
                                    )
                                    .child(
                                        TextButton::icon_only(
                                            "move-action-down",
                                            "icons/arrow-down.svg",
                                            shortcut_text("下移  ⌥→"),
                                        )
                                        .disabled(current.is_none_or(|i| i + 1 == actions.len()))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.move_action(1, cx)),
                                        ),
                                    )
                                    .child(div().flex_1())
                                    .when(can_delete, |element| {
                                        element.child(
                                            TextButton::icon_only(
                                                "delete-action",
                                                "icons/delete.svg",
                                                "删除动作",
                                            )
                                            .disabled(dirty || running)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.delete_action(cx)
                                                }),
                                            ),
                                        )
                                    }),
                            )
                        }),
                )
                .child(
                    glass::pane(theme)
                        .p(px(12.))
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w(px(0.))
                                        .truncate()
                                        .text_size(px(ui::CAPTION))
                                        .text_color(theme.text_secondary)
                                        .child(match engine {
                                            None if selected.as_deref() == Some(TRANSLATE_ID)
                                                && settings.translate_service != MODEL_SERVICE =>
                                            {
                                                "当前翻译服务使用固定规则".to_string()
                                            }
                                            None => "请选择试运行模型".to_string(),
                                            Some(PreviewEngine::LocalTranslation(name)) => {
                                                format!("试运行 · {name}")
                                            }
                                            Some(PreviewEngine::Action(WritingService::Model)) => {
                                                format!("试运行 · {}", settings.model.model)
                                            }
                                            Some(PreviewEngine::Action(engine)) => {
                                                format!("试运行 · {}", engine.label())
                                            }
                                        }),
                                )
                                .child(div().flex_1())
                                .when_some(
                                    selected.clone().filter(|id| id != TRANSLATE_ID),
                                    |row, id| {
                                        row.child(
                                            TextButton::icon_only(
                                                "copy-action-id",
                                                "icons/copy.svg",
                                                "复制动作 ID，供 Agent 调用",
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.model.update(cx, |state, cx| {
                                                        state.copy_text(id.clone(), cx)
                                                    });
                                                    this.say("已复制动作 ID");
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    },
                                )
                                .when(can_restore_default, |row| {
                                    row.child(
                                        TextButton::icon_only(
                                            "restore-default-prompt",
                                            "icons/retry.svg",
                                            "恢复默认提示词",
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.restore_default_prompt(cx)
                                            }),
                                        ),
                                    )
                                })
                                .child(preview_button),
                        )
                        .child(self.paper(theme, cx)),
                ),
        );

        let kind = ServiceKind::Collection;
        if added_definitions(settings, kind).is_empty() {
            // The three supported wordbooks fit on one line. Open the chosen form directly.
            column = column.child(
                glass::pane(theme)
                    .flex()
                    .items_center()
                    .px(px(14.))
                    .py(px(10.))
                    .gap_2()
                    .child(glyph("icons/bookmark.svg", 17., theme.accent_text))
                    .child(group_title(theme, "生词本"))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(ui::CAPTION))
                            .text_color(theme.text_secondary)
                            .child("选择收藏位置"),
                    )
                    .children(service::definitions(kind).iter().map(|book| {
                        TextButton::new(book.id, book.name)
                            .variant(TextButtonVariant::Control)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.add_service(kind, book.id, cx);
                                this.action_scroll.scroll_to_bottom();
                            }))
                    })),
            );
        } else {
            column = column
                .child(group_title(theme, "生词本"))
                .child(self.service_section(theme, settings, kind, viewport, cx));
        }
        column.into_any_element()
    }

    /// The always-on action editor; the sample and latest run appear only after a run starts.
    pub(super) fn paper(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut paper = div().id("action-paper").flex().flex_col().gap_2();
        let fields = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(field_row(
                theme,
                "名称",
                Field {
                    input: self.name_input.clone(),
                    kind: FieldKind::Line,
                },
                None,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(ui::LABEL))
                    .text_color(theme.text_secondary)
                    .child("提示词")
                    .when(
                        self.selected_action.as_deref() == Some(TRANSLATE_ID),
                        |row| {
                            row.child(
                                div()
                                    .ml_auto()
                                    .text_size(px(ui::CAPTION))
                                    .text_color(theme.text_tertiary)
                                    .child("适用于本机与自选翻译模型"),
                            )
                        },
                    ),
            )
            .child(Field {
                input: self.prompt_input.clone(),
                kind: FieldKind::Prompt,
            });

        if let Some(preview) = self.preview.clone() {
            let running = preview.is_running();
            let stopped = preview.phase == PreviewPhase::Stopped;
            let failure = match &preview.phase {
                PreviewPhase::Failed(error) => Some(error.clone()),
                _ => None,
            };
            let stale = {
                let prompt = self.prompt_input.read(cx).text().trim().to_string();
                let state = self.model.read(cx);
                self.selected_action
                    .as_deref()
                    .map(|id| {
                        preview_is_stale(
                            &state.settings,
                            id,
                            &prompt,
                            &state.api_key,
                            &preview.fingerprint,
                        )
                    })
                    .unwrap_or(true)
            };
            let text = if running {
                format!("{}▍", preview.text)
            } else {
                preview.text.clone()
            };
            let status = if running {
                Some("正在运行")
            } else if failure.is_some() {
                Some("试运行失败")
            } else if stopped {
                Some("已停止")
            } else if stale {
                Some("已过期")
            } else {
                None
            };

            let sample = self.show_preview_sample;
            paper = paper
                .child(div().h(px(1.)).bg(theme.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(ui::LABEL))
                                .text_color(theme.accent_text)
                                .font_weight(FontWeight::MEDIUM)
                                .child("试运行"),
                        )
                        .when_some(status, |row, status| {
                            row.child(
                                div()
                                    .text_color(theme.text_secondary)
                                    .text_size(px(ui::CAPTION))
                                    .child(status),
                            )
                        })
                        .child(div().flex_1())
                        .child(
                            TextButton::icon_only(
                                "show-sample",
                                "icons/reader.svg",
                                if sample {
                                    "收起样文"
                                } else {
                                    "查看样文"
                                },
                            )
                            .selected(sample)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_preview_sample = !this.show_preview_sample;
                                cx.notify();
                            })),
                        )
                        .when(!running, |row| {
                            row.child(
                                TextButton::icon_only(
                                    "close-preview",
                                    "icons/close.svg",
                                    "收起试运行",
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.preview = None;
                                        this.clear_preview_hint();
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                )
                .when(sample, |el| {
                    el.child(
                        div()
                            .text_size(px(ui::ROW_TITLE))
                            .line_height(px(21.))
                            .text_color(theme.text_secondary)
                            .child(SAMPLE_TEXT),
                    )
                });

            if running && preview.text.is_empty() {
                paper = paper.child(crate::pine::activity("preview-wait", theme.dark));
            } else if !text.is_empty() {
                paper = paper.child(
                    div()
                        .font_family(theme.serif_font.clone())
                        .text_size(px(ui::RESULT_FONT_SIZE))
                        .line_height(px(ui::RESULT_LINE_HEIGHT))
                        .text_color(if stopped || stale {
                            theme.text_secondary
                        } else {
                            theme.text_primary
                        })
                        .child(text),
                );
            } else if let Some(error) = failure {
                paper = paper.child(
                    div()
                        .text_size(px(ui::CAPTION))
                        .line_height(px(ui::CAPTION_LINE))
                        .text_color(theme.text_secondary)
                        .child(error),
                );
            }
        }

        paper
            .when(self.preview.is_some(), |el| {
                el.child(div().h(px(1.)).bg(theme.border))
            })
            .child(fields)
            .into_any_element()
    }
}

fn preview_fingerprint(
    settings: &ribotran_core::config::Settings,
    action: &str,
    prompt: &str,
    api_key: &str,
) -> String {
    let service = settings.action_service_id(action);
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{:?}",
        settings.model_service_fingerprint(api_key),
        action,
        prompt,
        settings.my_language,
        settings.foreign_language,
        SAMPLE_TEXT.len(),
        service,
        settings
            .service_entry(ServiceKind::Translate, service)
            .options
            .get("port")
    )
}

fn preview_is_stale(
    settings: &ribotran_core::config::Settings,
    action: &str,
    prompt: &str,
    api_key: &str,
    fingerprint: &str,
) -> bool {
    preview_fingerprint(settings, action, prompt, api_key) != fingerprint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discarded_action_can_be_restored_only_in_its_own_editor() {
        let undo = Undo::Discarded {
            action: "draft".into(),
            name: "草稿".into(),
            prompt: "改写".into(),
        };
        assert!(undo.applies_to(SettingsTab::Actions, Some("draft")));
        assert!(!undo.applies_to(SettingsTab::Actions, Some("other")));
        assert!(!undo.applies_to(SettingsTab::Actions, None));
        assert!(!undo.applies_to(SettingsTab::Translate, Some("draft")));
    }

    #[test]
    fn preview_keeps_the_writing_model_independent_from_the_translator() {
        let mut settings = ribotran_core::Settings {
            translate_service: "qwen3".into(),
            writing_service: WritingService::Qwen3Small,
            ..Default::default()
        };
        let writing = Some(PreviewEngine::Action(WritingService::Qwen3Small));
        assert_eq!(preview_engine(&settings, false, "improve"), writing);
        assert_eq!(preview_engine(&settings, true, "my-action"), writing);
        for id in ["qwen3", "translategemma"] {
            settings.set_translation_default(id);
            let name = settings.translate_service_definition().unwrap().name;
            assert_eq!(
                preview_engine(&settings, true, TRANSLATE_ID),
                Some(PreviewEngine::LocalTranslation(name))
            );
        }
        settings.translate_service = "google".into();
        assert_eq!(preview_engine(&settings, true, TRANSLATE_ID), None);
        assert_eq!(preview_engine(&settings, true, "improve"), writing);
    }

    #[test]
    fn preview_staleness_tracks_the_current_draft() {
        let settings = ribotran_core::config::Settings::default();
        let fingerprint = preview_fingerprint(&settings, TRANSLATE_ID, "draft prompt", "");
        assert!(!preview_is_stale(
            &settings,
            TRANSLATE_ID,
            "draft prompt",
            "",
            &fingerprint,
        ));
        assert!(preview_is_stale(
            &settings,
            TRANSLATE_ID,
            "edited prompt",
            "",
            &fingerprint,
        ));
    }
}
