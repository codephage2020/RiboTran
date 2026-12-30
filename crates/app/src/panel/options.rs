//! Temporary language and engine choices for the active panel.
use super::*;

impl PanelView {
    pub(super) fn choose_target(
        &mut self,
        origin: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.source_text(cx);
        let to = self.options.target(&self.model.read(cx).settings, &source);
        let choices = Choices::languages(&to, language::detect_lang(&source));
        // The keyboard shortcut can open the picker directly from a compact result.
        let options_were_visible = self.show_options;
        self.show_options = true;
        self.model.update(cx, |state, cx| state.close_copy_menu(cx));
        self.picker = Some(Picker::at(
            origin,
            choices,
            window,
            cx.listener(move |this, choice: &Option<String>, window, cx| {
                this.picker = None;
                this.show_options = options_were_visible;
                cx.notify();
                if let Some(value) = choice {
                    if value.is_empty() {
                        this.start_foreign(window, cx);
                        this.foreign_input
                            .update(cx, |input, cx| input.select_all(cx));
                    } else {
                        this.foreign_input
                            .update(cx, |input, cx| input.set_text(value, cx));
                        this.commit_foreign(window, cx);
                    }
                }
            }),
            cx,
        ));
        cx.notify();
    }

    pub(super) fn choose_engine(
        &mut self,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.model.read(cx);
        if state.is_streaming() || state.active_action != TRANSLATE_ID {
            self.model.update(cx, |s, cx| s.open_writing_settings(cx));
            return;
        }
        let current = self
            .options
            .engine
            .as_ref()
            .unwrap_or(&state.settings.translate_service);
        let mut choices = Vec::new();
        if crate::writing::for_action(&state.settings, !state.api_key.is_empty(), TRANSLATE_ID)
            .is_some()
        {
            let name = if state.model_configured() {
                state.settings.model.model.clone()
            } else {
                "本机 AI".into()
            };
            choices.push(
                Choice::new(MODEL_SERVICE, name)
                    .icon("icons/model.svg")
                    .checked(current == MODEL_SERVICE),
            );
        }
        for item in &state.settings.services {
            if item.kind != ServiceKind::Translate
                || item.id == MODEL_SERVICE
                || !state.settings.permits_service(item.kind, &item.id)
            {
                continue;
            }
            if let Some(def) = ribotran_core::service::definition(item.kind, &item.id) {
                let dictionary = item.id.ends_with("dict");
                choices.push(
                    Choice::new(&item.id, def.name)
                        .icon(if dictionary {
                            "icons/book.svg"
                        } else {
                            "icons/globe.svg"
                        })
                        .detail(if def.is_local() { "本机" } else { "在线" })
                        .checked(current == &item.id),
                );
            }
        }
        if !state
            .settings
            .services
            .iter()
            .any(|item| item.kind == ServiceKind::Translate && item.id == OFFLINE_DICTIONARY)
        {
            choices.push(
                Choice::new(OFFLINE_DICTIONARY, "离线英汉词典")
                    .icon("icons/book.svg")
                    .detail("本机")
                    .checked(current == OFFLINE_DICTIONARY),
            );
        }
        choices.push(Choice::new("", "管理翻译引擎…").icon("icons/settings.svg"));
        self.model.update(cx, |state, cx| state.close_copy_menu(cx));
        self.picker = Some(Picker::open(
            click,
            Choices::list(choices),
            window,
            cx.listener(|this, choice: &Option<String>, window, cx| {
                this.picker = None;
                cx.notify();
                let Some(id) = choice else {
                    return;
                };
                if id.is_empty() {
                    this.model.update(cx, |s, cx| s.open_settings_services(cx));
                    return;
                }
                let state = this.model.read(cx);
                let current = this
                    .options
                    .engine
                    .as_ref()
                    .unwrap_or(&state.settings.translate_service);
                if current != id && !state.is_streaming() {
                    this.options.engine =
                        (id != &state.settings.translate_service).then(|| id.clone());
                    this.show_options = false;
                    this.submit_current(window, cx);
                }
            }),
            cx,
        ));
        cx.notify();
    }

    fn start_foreign(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.model.read(cx);
        if state.is_streaming() {
            return;
        }
        let Some(action) = state.active_action() else {
            return;
        };
        if action.id != TRANSLATE_ID {
            return;
        }
        let source = self.editor.read(cx).text();
        if source.trim().is_empty() {
            return;
        }
        let value = self.options.target(&state.settings, source);
        self.foreign_input
            .update(cx, |input, cx| input.set_text(value, cx));
        self.show_options = true;
        self.foreign_editing = true;
        self.foreign_input.read(cx).focus(window);
        cx.notify();
    }

    pub(super) fn commit_foreign(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.foreign_input.read(cx).text().trim().to_string();
        if value.is_empty() {
            self.cancel_foreign(cx);
            return;
        }
        let source = self.editor.read(cx).text();
        if language::is_my_language(source, &value) {
            self.model.update(cx, |state, cx| {
                state.set_toast("请选择与原文不同的目标语言".into(), cx)
            });
            return;
        }
        let defaults = &self.model.read(cx).settings;
        let changed = self.options.target(defaults, source) != value;
        let default_target = TranslationOptions::default().target(defaults, source);
        self.options.target = (value != default_target).then_some(value);
        self.foreign_editing = false;
        self.editor.read(cx).focus(window);
        if changed {
            self.show_options = false;
            self.submit_current(window, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_foreign(&mut self, cx: &mut Context<Self>) {
        self.foreign_editing = false;
        cx.notify();
    }
}
