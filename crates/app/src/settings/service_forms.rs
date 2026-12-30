//! Drafts for built-in and added services, including local model preparation.
use super::*;
use ribotran_core::service::ServiceField;

pub(super) type ServiceInputs =
    std::collections::BTreeMap<(ServiceKind, &'static str, &'static str), Entity<TextArea>>;

pub(super) struct Preparation {
    id: &'static str,
    check_only: bool,
    downloaded_mb: u64,
    pub(super) cancel: Arc<AtomicBool>,
}

/// Only external local runtimes need setup controls and an optional model check.
pub(super) fn is_optional_model(def: &service::ServiceDefinition) -> bool {
    def.ollama_model().is_some() || (def.kind == ServiceKind::Tts && def.id == "kokoro")
}

impl SettingsView {
    pub(super) fn service_inputs(cx: &mut Context<Self>) -> ServiceInputs {
        let mut service_inputs = ServiceInputs::new();
        for kind in KIND_ORDER {
            for definition in service::definitions(kind) {
                for field in definition.fields {
                    let input = cx.new(|cx| {
                        TextArea::new(field.placeholder, px(24.), cx)
                            .secret(field.secret)
                            .accessibility(
                                field.label,
                                matches!(field.key, "endpoint" | "request_path" | "custom_url"),
                            )
                    });
                    cx.observe(&input, |_, _, cx| cx.notify()).detach();
                    service_inputs.insert((kind, definition.id, field.key), input);
                }
            }
        }
        service_inputs
    }

    pub(super) fn selected_id(&self, kind: ServiceKind) -> Option<String> {
        self.selected_services.get(&kind).cloned()
    }

    pub(super) fn service_input(
        &self,
        kind: ServiceKind,
        service: &'static str,
        field: &ServiceField,
    ) -> Option<Entity<TextArea>> {
        self.service_inputs
            .get(&(kind, service, field.key))
            .cloned()
    }

    /// Fill the editors for the service open in `kind`'s list.
    pub(super) fn load_service(&mut self, kind: ServiceKind, cx: &mut Context<Self>) {
        let Some(id) = self.selected_id(kind) else {
            return;
        };
        let Some(definition) = service::definition(kind, &id) else {
            return;
        };
        let entry = self.model.read(cx).settings.service_entry(kind, &id);
        for field in definition.fields {
            let Some(input) = self.service_input(kind, definition.id, field) else {
                continue;
            };
            let value = if field.secret {
                String::new()
            } else {
                entry.option(definition, field.key).to_string()
            };
            input.update(cx, |input, cx| input.set_text(value, cx));
        }
    }

    /// Each service list owns a single editable draft. The model form is independent.
    pub(super) fn hold_service_draft(&mut self, kind: ServiceKind, cx: &mut Context<Self>) -> bool {
        if !self.is_service_dirty(kind, cx) {
            return false;
        }
        self.fail(format!("先保存或放弃「{}」中的修改", kind.title()));
        cx.notify();
        true
    }

    /// Whether the open service of `kind` has unsaved edits.
    pub(super) fn is_service_dirty(&self, kind: ServiceKind, cx: &App) -> bool {
        let Some(id) = self.selected_id(kind) else {
            return false;
        };
        let Some(definition) = service::definition(kind, &id) else {
            return false;
        };
        let entry = self.model.read(cx).settings.service_entry(kind, &id);
        definition.fields.iter().any(|field| {
            let Some(input) = self.service_input(kind, definition.id, field) else {
                return false;
            };
            let value = input.read(cx).text();
            if field.secret {
                !value.trim().is_empty()
            } else {
                value.trim() != entry.option(definition, field.key).trim()
            }
        })
    }

    /// Write the open service of `kind`. Secrets go to the keychain; an empty secret field
    /// means "keep the saved one". Returns whether it went through.
    pub(super) fn save_service(&mut self, kind: ServiceKind, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.selected_id(kind) else {
            return true;
        };
        let Some(definition) = service::definition(kind, &id) else {
            return true;
        };
        let mut entry = self.model.read(cx).settings.service_entry(kind, &id);
        let mut secrets = keychain::SecretChanges::default();
        for field in definition.fields {
            let Some(input) = self.service_input(kind, definition.id, field) else {
                continue;
            };
            let value = input.read(cx).text().trim().to_string();
            if field.secret {
                if !value.is_empty() {
                    secrets.set_service_field(kind, definition.id, field.key, value);
                }
            } else {
                entry.options.insert(field.key.to_string(), value);
            }
        }
        if is_optional_model(definition)
            && let Err(err) = ribotran_core::local::validate(definition, &entry)
        {
            self.fail(err.explanation());
            cx.notify();
            return false;
        }
        let result = self.model.update(cx, |state, cx| {
            save_service_entry(&state.store, &mut state.settings, entry, secrets)?;
            if definition.fields.iter().any(|field| field.secret) {
                state.reload_service_secrets();
            }
            cx.notify();
            Ok::<_, anyhow::Error>(())
        });
        if let Err(error) = result {
            self.fail(format!("服务保存失败：{error}"));
            cx.notify();
            return false;
        }
        // Empty options resolve to their defaults. Reload them and clear secret inputs
        // after a successful save so the draft guard lets the user leave the form.
        self.load_service(kind, cx);
        self.say(format!("已保存「{}」", definition.name));
        cx.notify();
        true
    }

    pub(super) fn clear_service_secret(
        &mut self,
        kind: ServiceKind,
        field: &ServiceField,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected_id(kind) else {
            return;
        };
        let state = self.model.read(cx);
        let guard = match state.store.lock_current(&state.settings) {
            Ok(guard) => guard,
            Err(error) => {
                self.fail(error.to_string());
                cx.notify();
                return;
            }
        };
        let deleted = keychain::delete_service_secret(kind, &id, field.key);
        drop(guard);
        match deleted {
            Ok(()) => {
                self.model.update(cx, |state, cx| {
                    state.reload_service_secrets();
                    cx.notify();
                });
                self.say(format!("已删除「{}」", field.label));
            }
            Err(error) => self.fail(error.to_string()),
        }
        cx.notify();
    }

    pub(super) fn model_button(
        &self,
        def: &'static service::ServiceDefinition,
        settings: &ribotran_core::Settings,
        writing: bool,
        cx: &Context<Self>,
    ) -> TextButton {
        let job = self.preparation.as_ref().filter(|j| j.id == def.id);
        let ready = self.integrations.ready(def, settings);
        let label = match job {
            Some(j) if j.check_only => "检查中…".to_owned(),
            Some(j) if j.cancel.load(Ordering::Relaxed) => "停止中…".to_owned(),
            Some(j) if j.downloaded_mb > 0 => format!("停止 · {} MB", j.downloaded_mb),
            Some(_) => "停止下载".to_owned(),
            None if ready => "已就绪 · 复查".to_owned(),
            None if def.id == "kokoro" => "检查服务与声线".to_owned(),
            None if writing => "检查并下载".to_owned(),
            None => "检查并下载模型".to_owned(),
        };
        let disabled = self.integrations.checking
            || (job.is_none()
                && (self.preparation.is_some() || self.is_service_dirty(def.kind, cx)))
            || job.is_some_and(|j| j.check_only || j.cancel.load(Ordering::Relaxed));
        TextButton::new(
            if writing {
                "writing-download"
            } else {
                "prepare-local-model"
            },
            label,
        )
        .variant(TextButtonVariant::Control)
        .keyboard()
        .disabled(disabled)
        .on_click(cx.listener(move |this, _, _, cx| this.prepare_model(def, cx)))
    }

    fn prepare_model(&mut self, def: &'static service::ServiceDefinition, cx: &mut Context<Self>) {
        if self.integrations.checking {
            return;
        }
        if let Some(job) = &self.preparation {
            if job.id == def.id && !job.check_only && def.ollama_model().is_some() {
                job.cancel.store(true, Ordering::Relaxed);
                self.say("正在停止下载…");
                cx.notify();
            }
            return;
        }
        if self.hold_service_draft(def.kind, cx) {
            return;
        }
        let settings = &self.model.read(cx).settings;
        let entry = settings.service_entry(def.kind, def.id);
        let initial = entry.clone();
        let check_only = def.id == "kokoro" || self.integrations.ready(def, settings);
        let cancel = Arc::new(AtomicBool::new(false));
        self.preparation = Some(Preparation {
            id: def.id,
            check_only,
            downloaded_mb: 0,
            cancel: cancel.clone(),
        });
        self.clear_hint(cx);
        cx.notify();
        let (sender, receiver) = async_channel::unbounded();
        std::thread::spawn(move || {
            if check_only {
                let status = ribotran_core::local::Inventory::default().check(def, &entry);
                let _ = sender.try_send(status.map(|_| None));
                return;
            }
            let mut last = 0;
            let result = ribotran_core::local::prepare_ollama(def, &entry, |bytes| {
                let mb = bytes / 1_000_000;
                if mb != last {
                    last = mb;
                    let _ = sender.try_send(Ok(Some(mb)));
                }
                !sender.is_closed() && !cancel.load(Ordering::Relaxed)
            });
            let _ = sender.try_send(result.map(|_| None).map_err(|e| e.explanation()));
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                let event = receiver
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("模型准备中断，请重试。".into()));
                let finished = !matches!(event, Ok(Some(_)));
                if this
                    .update(cx, |this, cx| {
                        match event {
                            Ok(Some(downloaded_mb)) => {
                                if let Some(job) = &mut this.preparation {
                                    job.downloaded_mb = downloaded_mb;
                                }
                            }
                            result => {
                                this.preparation = None;
                                this.integrations.remember(
                                    def,
                                    initial.clone(),
                                    result.as_ref().err().cloned(),
                                );
                                match result {
                                    Ok(_) => this.say(format!("{} 已就绪", def.name)),
                                    Err(message) => this.fail(message),
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                    || finished
                {
                    break;
                }
            }
        })
        .detach();
    }
}

fn save_service_entry(
    store: &ribotran_core::Store,
    settings: &mut ribotran_core::Settings,
    entry: service::ServiceEntry,
    secrets: keychain::SecretChanges,
) -> anyhow::Result<()> {
    let mut next = settings.clone();
    next.set_service_entry(entry);
    secrets.save_change(store, settings, &next)?;
    *settings = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_controls_only_cover_optional_local_models() {
        use ServiceKind::{Recognize, Translate, Tts};

        for (kind, id, optional) in [
            (Recognize, "rapid", false),
            (Recognize, SYSTEM_OCR, false),
            (Recognize, "qrcode", false),
            (Recognize, "glm-ocr", true),
            (Translate, "qwen3", true),
            (Tts, "phonon", true),
            (Tts, "kokoro", true),
        ] {
            let def = service::definition(kind, id).unwrap();
            assert_eq!(is_optional_model(def), optional, "{id}");
        }
    }

    #[test]
    fn failed_service_save_keeps_the_active_options() {
        let path = std::env::current_exe().unwrap().join("config.json");
        let store = ribotran_core::Store::at(path);
        let mut settings = ribotran_core::Settings::default();
        let original = settings.service_entry(ServiceKind::Translate, "google");
        let mut draft = original.clone();
        draft
            .options
            .insert("custom_url".into(), "https://example.invalid".into());
        assert!(save_service_entry(&store, &mut settings, draft, Default::default()).is_err());
        assert_eq!(
            settings.service_entry(ServiceKind::Translate, "google"),
            original
        );
    }
}
