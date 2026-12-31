//! One request, its streaming result and optional parallel answers.
use super::*;

/// One additional service answer under the primary result.
#[derive(Clone, Debug)]
pub struct ServiceAnswer {
    dictionary: bool,
    pub label: String,
    pub text: String,
    pub error: Option<String>,
}

// The panel already owns the current source and answer. Remember only what
// produced them so an identical automatic submission can reuse that one job.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TranslationContext {
    languages: (String, String),
    local_only: bool,
    provider: TranslationProvider,
}

#[derive(Clone, Debug, PartialEq)]
enum TranslationProvider {
    Model(String),
    Service(ServiceEntry),
}

impl TranslationContext {
    fn for_panel(settings: &Settings, api_key: &str) -> Option<Self> {
        if settings.parallel_translation {
            return None;
        }
        let provider = match settings.translate_service_definition() {
            Some(service) => TranslationProvider::Service(
                settings.service_entry(ServiceKind::Translate, service.id),
            ),
            None => TranslationProvider::Model(settings.model_service_fingerprint(api_key)),
        };
        Some(Self {
            languages: settings.request_languages(),
            local_only: settings.local_only,
            provider,
        })
    }
}

#[derive(Clone, Debug)]
pub struct ResultRecord {
    pub id: u64,
    pub source: String,
    pub(super) source_language: Option<Lang>,
    pub mode: String,
    pub action_prompt: String,
    pub(super) writing_service: WritingService,
    pub model_name: String,
    /// The service that produced `text`, such as 「Google」 or 「大模型」.
    pub service_label: String,
    pub dictionary: bool,
    pub processing_label: String,
    pub text: String,
    pub phase: ResultPhase,
    pub revision: u64,
    pub replacement_note: Option<String>,
    /// Answers from the other services when parallel translation is on.
    pub alternatives: Vec<ServiceAnswer>,
    pub(crate) terms: PanelTerms,
    pub(super) translation_context: Option<TranslationContext>,
}

impl ResultRecord {
    pub(super) fn reusable_translation(
        &self,
        source: &str,
        settings: &Settings,
        api_key: &str,
    ) -> bool {
        self.translation_context.is_some()
            && (self.is_streaming()
                || (self.phase == ResultPhase::Completed && !self.text.trim().is_empty()))
            && !self.stale(source, TRANSLATE_ID, settings)
            && self.translation_context == TranslationContext::for_panel(settings, api_key)
    }

    pub fn select_draft(&mut self, text: String) {
        self.translation_context = None;
        self.text = text;
        self.revision += 1;
    }

    fn receive_model_event(&mut self, event: WorkerEvent) {
        if !self.is_streaming() {
            return;
        }
        match event {
            WorkerEvent::Snapshot(text) if self.terms.wait_for_completion() => {
                self.terms.stream = text;
            }
            WorkerEvent::Delta(delta) if self.terms.wait_for_completion() => {
                self.terms.stream.push_str(&delta);
            }
            WorkerEvent::Finished if self.terms.wait_for_completion() => {
                let draft = std::mem::take(&mut self.terms.stream);
                self.phase = match self.terms.restore(draft) {
                    Ok(text) if text.trim().is_empty() => {
                        ResultPhase::Failed(ModelError::EmptyResult)
                    }
                    Ok(text) => {
                        self.text = text;
                        self.revision += 1;
                        ResultPhase::Completed
                    }
                    Err(reason) => ResultPhase::ServiceFailed(reason),
                };
            }
            WorkerEvent::Snapshot(text) => {
                self.text = text;
                self.revision += 1;
            }
            WorkerEvent::Delta(delta) => {
                self.text.push_str(&delta);
                self.revision += 1;
            }
            WorkerEvent::Finished if self.text.trim().is_empty() => {
                self.phase = ResultPhase::Failed(ModelError::EmptyResult);
            }
            WorkerEvent::Finished => self.phase = ResultPhase::Completed,
            WorkerEvent::Failed(ModelError::Cancelled) => self.phase = ResultPhase::Stopped,
            WorkerEvent::Failed(error) => self.phase = ResultPhase::Failed(error),
            WorkerEvent::LocalFailure(message) => self.phase = ResultPhase::ServiceFailed(message),
        }
        if !self.is_streaming() {
            self.promote_alternative();
        }
    }

    // The primary answer is ready to copy or edit immediately. Late parallel
    // answers can add comparisons, but never replace a user's revision.
    fn receive_answer(&mut self, answer: JobAnswer) {
        if self.phase == ResultPhase::Stopped {
            return;
        }
        let outcome = answer.outcome.and_then(|text| self.terms.restore(text));
        if !answer.primary {
            let (text, error) = match outcome {
                Ok(text) => (text, None),
                Err(error) => (String::new(), Some(error)),
            };
            self.alternatives.push(ServiceAnswer {
                dictionary: answer.dictionary,
                label: answer.label,
                text,
                error,
            });
        } else if self.phase == ResultPhase::Streaming {
            self.phase = match outcome {
                Ok(text) if !text.trim().is_empty() => {
                    self.text = text;
                    ResultPhase::Completed
                }
                Ok(_) => ResultPhase::Failed(ModelError::EmptyResult),
                Err(message) => ResultPhase::ServiceFailed(message),
            };
        }
        self.promote_alternative();
    }

    // A successful comparison can be used as soon as the primary fails,
    // regardless of arrival order or any slower services still running.
    fn promote_alternative(&mut self) {
        let error = match &self.phase {
            ResultPhase::Failed(error) => error.explanation(),
            ResultPhase::ServiceFailed(message) => message.clone(),
            _ => return,
        };
        let Some(answer) = self
            .alternatives
            .iter_mut()
            .find(|answer| answer.error.is_none() && !answer.text.trim().is_empty())
        else {
            return;
        };
        std::mem::swap(&mut self.text, &mut answer.text);
        std::mem::swap(&mut self.service_label, &mut answer.label);
        std::mem::swap(&mut self.dictionary, &mut answer.dictionary);
        answer.error = Some(error);
        self.phase = ResultPhase::Completed;
    }

    pub fn visible_answers(&self, errors_open: bool) -> impl Iterator<Item = &ServiceAnswer> {
        self.alternatives.iter().filter(move |answer| {
            errors_open || answer.error.is_none() || self.phase != ResultPhase::Completed
        })
    }

    pub fn is_streaming(&self) -> bool {
        self.phase == ResultPhase::Streaming
    }

    pub fn is_copyable(&self) -> bool {
        !self.is_streaming() && !self.text.is_empty()
    }

    /// The name the title uses for the thing that answered.
    fn subject(&self) -> String {
        if !self.service_label.trim().is_empty() {
            self.service_label.trim().to_string()
        } else if !self.model_name.trim().is_empty() {
            self.model_name.trim().to_string()
        } else {
            "模型".to_string()
        }
    }

    pub fn title(&self) -> String {
        match &self.phase {
            ResultPhase::Streaming => "正在执行".to_string(),
            ResultPhase::Completed => {
                let subject = self.subject();
                if subject == "模型" {
                    "结果".to_string()
                } else {
                    format!("{subject} · 结果")
                }
            }
            ResultPhase::Stopped => "已停止".to_string(),
            ResultPhase::Unrecognized => "截图里没有识别到文字".to_string(),
            ResultPhase::Failed(_) | ResultPhase::ServiceFailed(_) => {
                let subject = self.subject();
                if self.text.is_empty() {
                    format!("请求失败 · {subject}")
                } else {
                    format!("未完成 · {subject}")
                }
            }
        }
    }

    pub fn note(&self) -> Option<String> {
        if let Some(note) = &self.replacement_note {
            return Some(note.clone());
        }
        match &self.phase {
            // The title already says it stopped; the note only carries the way forward.
            ResultPhase::Stopped => Some("⏎ 重新执行".to_string()),
            ResultPhase::Failed(error) => Some(error.explanation()),
            ResultPhase::ServiceFailed(message) => Some(message.clone()),
            // The title already says the screenshot had no text; a second line would repeat it.
            ResultPhase::Unrecognized => None,
            _ => None,
        }
    }

    pub fn stale(&self, source: &str, mode: &str, settings: &Settings) -> bool {
        self.source != source
            || self.mode != mode
            || (mode == TRANSLATE_ID && self.terms.changed(settings))
            // The panel can choose a translator for one request, independently of defaults.
            || (mode != TRANSLATE_ID && self.writing_service != settings.writing_service)
            || self.action_prompt != settings.prompt_for(mode)
    }

    /// The primary answer and its note, for the panel's height estimate. Parallel answers are
    /// measured separately so each one keeps room of its own.
    pub fn height_text(&self) -> Cow<'_, str> {
        match self.note() {
            None => Cow::Borrowed(&self.text),
            Some(note) if self.text.is_empty() => Cow::Owned(note),
            Some(note) => Cow::Owned(format!("{}\n{note}", self.text)),
        }
    }
}

enum WorkerEvent {
    Snapshot(String),
    LocalFailure(String),
    Delta(String),
    Finished,
    Failed(ModelError),
}

struct JobAnswer {
    dictionary: bool,
    primary: bool,
    label: String,
    outcome: Result<String, String>,
}

impl AppState {
    pub fn submit(
        &mut self,
        source: String,
        mode: String,
        settings: Settings,
        cx: &mut Context<Self>,
    ) {
        self.close_copy_menu(cx);
        self.improvement = None;
        self.review = None;
        if self.credentials == CredentialAccess::Pending
            && (mode == TRANSLATE_ID
                || matches!(
                    settings.writing_service,
                    WritingService::Auto | WritingService::Model
                ))
        {
            // The source is already in the editor. Drop any previous answer,
            // and let the same selection be imported again after cancellation.
            self.stop(cx);
            self.result = None;
            self.last_imported_selection = None;
            self.resume_panel = Some(self.panel_generation);
            cx.notify();
            return;
        }
        self.start_request(source, mode, settings, None, cx);
    }

    pub(super) fn start_request(
        &mut self,
        source: String,
        mode: String,
        settings: Settings,
        improvement: Option<(i32, Option<crate::platform::ax::SelectionTarget>)>,
        cx: &mut Context<Self>,
    ) {
        if source.trim().is_empty() {
            return;
        }
        self.close_copy_menu(cx);
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(previous) = self.request_cancel.replace(cancel.clone()) {
            previous.store(true, Ordering::Relaxed);
        }
        let translating = mode == TRANSLATE_ID;
        let primary = if translating {
            settings.translate_service_definition()
        } else {
            None
        };
        let (my_language, foreign_language) = settings.request_languages();
        let detected = self.source_language(&source);
        let terms = if translating {
            let target = if language::matches_my_language(&source, detected, &my_language) {
                &foreign_language
            } else {
                &my_language
            };
            PanelTerms::new(&settings, Lang::from_name(target), &source)
        } else {
            PanelTerms::default()
        };
        let mut request = ProcessingRequest::panel(source, mode, my_language, foreign_language);
        self.next_result_id += 1;
        let id = self.next_result_id;
        self.result = Some(ResultRecord {
            id,
            source: request.text.clone(),
            source_language: detected,
            mode: request.mode.clone(),
            action_prompt: settings.prompt_for(&request.mode),
            writing_service: settings.writing_service,
            model_name: settings.model.model.clone(),
            processing_label: privacy::processing_label(
                &settings,
                &request.mode,
                &settings.translate_service,
                !self.api_key.is_empty(),
            ),
            service_label: primary.map_or("模型", |service| service.name).to_string(),
            dictionary: primary.is_some_and(|service| service.is_dictionary()),
            text: String::new(),
            phase: ResultPhase::Streaming,
            revision: 0,
            replacement_note: None,
            alternatives: Vec::new(),
            terms,
            translation_context: if translating {
                TranslationContext::for_panel(&settings, &self.api_key)
            } else {
                None
            },
        });
        self.review = None;
        if let Some((pid, target)) = improvement {
            self.improvement = Some(ImprovementJob {
                result_id: id,
                pid,
                target,
                config_revision: self.config_revision,
                source: request.text.clone(),
            });
        }
        cx.notify();

        if let Some(result) = &mut self.result
            && let Some(plan) = result.terms.plan()
        {
            if let Some(text) = plan.local() {
                result.text = text;
                result.revision += 1;
                result.phase = ResultPhase::Completed;
                result.service_label = "个人术语".into();
                result.dictionary = false;
                result.processing_label = "本机 · 个人术语".into();
                self.record_current_history();
                cx.notify();
                return;
            }
            request.text.clone_from(&plan.masked);
        }
        if translating && (primary.is_some() || settings.parallel_translation) {
            self.start_services(id, &request, &settings, cancel.clone(), cx);
        }
        // The model uses the same streaming path with and without comparisons.
        if primary.is_none() {
            self.start_model_request(id, request, settings, cancel, cx);
        }
    }

    fn start_services(
        &self,
        id: u64,
        request: &ProcessingRequest,
        settings: &Settings,
        cancel: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let selected = &settings.translate_service;
        let mut services = if settings.parallel_translation {
            settings.enabled_services(ServiceKind::Translate)
        } else {
            Vec::new()
        };
        if selected != MODEL_SERVICE && !services.iter().any(|entry| &entry.id == selected) {
            services.insert(0, settings.service_entry(ServiceKind::Translate, selected));
        }
        if services.is_empty() {
            return;
        }

        let source = Arc::new(request.text.clone());
        let original = self
            .result
            .as_ref()
            .filter(|r| r.id == id)
            .map_or(request.text.as_str(), |r| r.source.as_str());
        let detected = self.source_language(original);
        let target_name = if language::matches_my_language(original, detected, &request.my_language)
        {
            &request.foreign_language
        } else {
            &request.my_language
        };
        let target = Lang::from_name(target_name).filter(|lang| *lang != Lang::Auto);
        let from = detected.unwrap_or(if target == Some(Lang::ZhCn) {
            Lang::En
        } else {
            Lang::ZhCn
        });

        let secrets = Arc::new(self.service_secrets.clone());
        let (sender, receiver) = async_channel::unbounded::<JobAnswer>();
        for entry in services {
            let Some(definition) = service::definition(ServiceKind::Translate, &entry.id) else {
                continue;
            };
            let primary = &entry.id == selected;
            let answer = move |outcome| JobAnswer {
                primary,
                dictionary: definition.is_dictionary(),
                label: definition.name.to_string(),
                outcome,
            };
            if !settings.permits_service(definition.kind, definition.id) {
                if primary {
                    let _ = sender.try_send(answer(Err(
                        "仅限本机处理，请在设置中选择本机翻译服务。".into(),
                    )));
                }
                continue;
            }
            if let Some(issue) = self
                .credential_issues
                .for_service(definition.kind, definition.id)
                && crate::api::service_uses_secrets(settings, definition.kind, definition.id)
            {
                let _ = sender.try_send(answer(Err(format!(
                    "密钥读取失败，请在设置中重试。{}",
                    issue.recovery()
                ))));
                continue;
            }
            let Some(target) = target else {
                let _ = sender.try_send(answer(Err(
                    "这个服务不支持目标语言。请修改目标语言后重试。".into(),
                )));
                continue;
            };
            let sender = sender.clone();
            let secrets = secrets.clone();
            let source = source.clone();
            let cancel = cancel.clone();
            let prompt = settings.custom_translation_prompt().map(str::to_owned);
            std::thread::spawn(move || {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let outcome = match translate::translate_with_cancel(
                    definition,
                    &entry,
                    secrets.as_ref(),
                    &source,
                    from,
                    target,
                    prompt.as_deref(),
                    &cancel,
                ) {
                    Ok(TranslationResult {
                        text,
                        image: Some(image),
                        ..
                    }) if text.trim().is_empty() => Err(format!("服务返回了译图：{image}")),
                    Ok(result) if result.text.trim().is_empty() => Err("服务没有返回译文".into()),
                    Ok(result) if target == Lang::ZhCn => {
                        Ok(terminology::payment_deadline(&source, &result.text).into_owned())
                    }
                    Ok(result) => Ok(result.text),
                    Err(error) => Err(error.explanation()),
                };
                let _ = sender.send_blocking(answer(outcome));
            });
        }
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            while let Ok(answer) = receiver.recv().await {
                // The primary may have completed before a policy change.
                // Discard any remaining comparisons from the old job.
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                if this
                    .update(cx, |state, cx| {
                        if let Some(result) = &mut state.result
                            && result.id == id
                        {
                            result.receive_answer(answer);
                            if result.phase == ResultPhase::Completed {
                                state.record_current_history();
                            }
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_model_request(
        &mut self,
        id: u64,
        request: ProcessingRequest,
        settings: Settings,
        cancel: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let model_denied = self.credential_issues.model.is_some()
            && crate::writing::for_action(&settings, true, &request.mode)
                == Some(WritingService::Model);
        let engine = crate::writing::for_action(&settings, !self.api_key.is_empty(), &request.mode);
        let Some(engine) = engine.filter(|_| !model_denied) else {
            // Smart offline dictionary fallback: when no sentence translator is configured yet,
            // short English words/phrases still resolve immediately via bundled ECDICT.
            if request.mode == TRANSLATE_ID
                && !model_denied
                && let Some(ecdict) = service::definition(
                    ServiceKind::Translate,
                    ribotran_core::config::OFFLINE_DICTIONARY,
                )
                && let Ok(dict_result) = translate::translate_with_cancel(
                    ecdict,
                    &ServiceEntry::new(
                        ServiceKind::Translate,
                        ribotran_core::config::OFFLINE_DICTIONARY,
                    ),
                    &keychain::ServiceSecrets::new(),
                    &request.text,
                    Lang::En,
                    Lang::ZhCn,
                    None,
                    &cancel,
                )
                && !dict_result.text.trim().is_empty()
            {
                if let Some(result) = &mut self.result {
                    result.text = dict_result.text;
                    result.revision += 1;
                    result.phase = ResultPhase::Completed;
                    result.service_label = ecdict.name.into();
                    result.dictionary = true;
                    result.processing_label = "本机 · 离线英汉词典".into();
                    #[cfg(target_os = "macos")]
                    let setup_key = "⌘,";
                    #[cfg(not(target_os = "macos"))]
                    let setup_key = "Ctrl+,";
                    result.replacement_note = Some(format!(
                        "已用内置离线词典查词 · 按 {setup_key} 可配置整句翻译"
                    ));
                }
                self.record_current_history();
                cx.notify();
                return;
            }
            if let Some(result) = &mut self.result {
                result.phase = if settings.local_only {
                    ResultPhase::ServiceFailed(
                        "仅限本机处理，请在设置中选择可用的本机模型。".into(),
                    )
                } else if model_denied {
                    ResultPhase::ServiceFailed(
                        "无法读取模型密钥，请在「设置 → 翻译」点「重试读取密钥」。".into(),
                    )
                } else if request.mode != TRANSLATE_ID
                    && settings.writing_service == WritingService::System
                {
                    ResultPhase::ServiceFailed(
                        "系统 AI 暂不可用，请在「动作」里选择写作模型。".into(),
                    )
                } else {
                    ResultPhase::Failed(ModelError::IncompleteConfiguration(
                        settings
                            .model
                            .missing_fields(!self.api_key.is_empty())
                            .into_iter()
                            .map(str::to_string)
                            .collect(),
                    ))
                };
            }
            if self.improvement.is_some() {
                self.finish_improvement(cx);
            }
            cx.notify();
            return;
        };
        let use_local = engine != WritingService::Model;
        let api_key = if use_local {
            String::new()
        } else {
            self.api_key.clone()
        };
        let (sender, receiver) = async_channel::unbounded::<WorkerEvent>();
        if use_local && let Some(result) = self.result.as_mut() {
            result.service_label = engine.label().into();
        }
        std::thread::spawn(move || {
            let worker_cancel = cancel;
            if use_local {
                let updates = sender.clone();
                let outcome = crate::local_ai::run_action(
                    &request,
                    &settings,
                    &worker_cancel,
                    move |snapshot| {
                        let _ = updates.send_blocking(WorkerEvent::Snapshot(snapshot));
                    },
                );
                let _ = sender.send_blocking(match outcome {
                    Ok(text) => {
                        // The local translator can normalize times and terms after
                        // its final streaming preview. Publish that authoritative text.
                        let _ = sender.send_blocking(WorkerEvent::Snapshot(text));
                        WorkerEvent::Finished
                    }
                    Err(message) => WorkerEvent::LocalFailure(message),
                });
                return;
            }
            let mut on_text = |delta: &str| {
                let _ = sender.send_blocking(WorkerEvent::Delta(delta.to_string()));
            };
            let outcome = provider::send_recovering_length(
                &request,
                &settings,
                &api_key,
                &worker_cancel,
                &mut on_text,
            );
            let _ = sender.send_blocking(match outcome {
                Ok(()) => WorkerEvent::Finished,
                Err(error) => WorkerEvent::Failed(error),
            });
        });

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            while let Ok(first) = receiver.recv().await {
                let streaming = this
                    .update(cx, |state, cx| {
                        let Some(result) = state.result.as_mut().filter(|r| r.id == id) else {
                            return false;
                        };
                        // Render the first token immediately. Fold only already queued
                        // deltas into this update, bounding work on the UI thread.
                        let queued = std::iter::from_fn(|| receiver.try_recv().ok());
                        for event in std::iter::once(first).chain(queued).take(64) {
                            result.receive_model_event(event);
                        }
                        let streaming = result.is_streaming();
                        if !streaming {
                            if result.phase == ResultPhase::Completed {
                                state.record_current_history();
                            }
                            state.finish_improvement(cx);
                        }
                        cx.notify();
                        streaming
                    })
                    .unwrap_or(false);
                if !streaming {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn record_current_history(&self) {
        if !self.settings.save_history {
            return;
        }
        let Some(result) = &self.result else {
            return;
        };
        if result.phase != ResultPhase::Completed
            || result.source.trim().is_empty()
            || result.text.trim().is_empty()
        {
            return;
        }
        let kind = if result.dictionary {
            "lookup"
        } else {
            result.mode.as_str()
        };
        let target = if result.mode == TRANSLATE_ID {
            let (my, foreign) = self.settings.request_languages();
            if language::matches_my_language(&result.source, result.source_language, &my) {
                foreign
            } else {
                my
            }
        } else {
            String::new()
        };
        let _ = self.store.history_store().record(
            kind,
            &result.source,
            &result.text,
            &result.service_label,
            target,
        );
    }

    pub fn restore_history_entry(
        &mut self,
        entry: &ribotran_core::history::HistoryEntry,
        cx: &mut Context<Self>,
    ) {
        self.stop(cx);
        self.improvement = None;
        self.review = None;
        self.next_result_id += 1;
        let id = self.next_result_id;
        let mode = if entry.kind == "lookup" {
            TRANSLATE_ID.to_string()
        } else if self.settings.actions.iter().any(|a| a.id == entry.kind) {
            entry.kind.clone()
        } else {
            TRANSLATE_ID.to_string()
        };
        self.active_action = mode.clone();
        self.result = Some(ResultRecord {
            id,
            source: entry.source.clone(),
            source_language: self.source_language(&entry.source),
            mode: mode.clone(),
            action_prompt: self.settings.prompt_for(&mode),
            writing_service: self.settings.writing_service,
            model_name: self.settings.model.model.clone(),
            processing_label: if entry.service.is_empty() {
                "本机历史".into()
            } else {
                format!("历史 · {}", entry.service)
            },
            service_label: entry.service.clone(),
            dictionary: entry.kind == "lookup",
            text: entry.result.clone(),
            phase: ResultPhase::Completed,
            revision: 1,
            replacement_note: None,
            alternatives: Vec::new(),
            terms: PanelTerms::default(),
            translation_context: None,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::capture::empty_capture_record;

    #[test]
    fn parallel_translation_allows_editing_while_another_service_is_slow() {
        let mut result = empty_capture_record(
            &Settings::default(),
            7,
            "Primary".into(),
            ResultPhase::Streaming,
        );
        result.receive_answer(JobAnswer {
            dictionary: false,
            primary: true,
            label: "Primary".into(),
            outcome: Ok("初译".into()),
        });
        assert!(result.is_copyable());
        result.text = "润色后".into();
        result.receive_answer(JobAnswer {
            dictionary: false,
            primary: false,
            label: "Offline".into(),
            outcome: Err("offline".into()),
        });
        result.receive_answer(JobAnswer {
            dictionary: false,
            primary: false,
            label: "Second".into(),
            outcome: Ok("另一版".into()),
        });
        assert_eq!(result.text, "润色后");
        assert_eq!(result.visible_answers(false).count(), 1);
        assert_eq!(result.visible_answers(true).count(), 2);
    }

    #[test]
    fn parallel_model_streams_and_promotes_a_success_in_either_order() {
        for model_first in [true, false] {
            let mut result = empty_capture_record(
                &Settings::default(),
                1,
                "模型".into(),
                ResultPhase::Streaming,
            );
            result.receive_model_event(WorkerEvent::Delta("未完成".into()));
            assert_eq!(result.text, "未完成");
            assert!(result.is_streaming());
            let failure = WorkerEvent::Failed(ModelError::Transport("断开".into()));
            let alternative = JobAnswer {
                dictionary: false,
                primary: false,
                label: "Google".into(),
                outcome: Ok("完整译文".into()),
            };
            if model_first {
                result.receive_model_event(failure);
                result.receive_answer(alternative);
            } else {
                result.receive_answer(alternative);
                assert_eq!(result.text, "未完成");
                result.receive_model_event(failure);
            }
            assert_eq!(result.phase, ResultPhase::Completed);
            assert_eq!(result.text, "完整译文");
            assert_eq!(result.service_label, "Google");
            assert_eq!(result.visible_answers(false).count(), 0);
            let failed = result.visible_answers(true).next().unwrap();
            assert_eq!(failed.label, "模型");
            assert!(failed.error.is_some());
        }
    }

    #[test]
    fn promoted_answers_keep_their_dictionary_status() {
        for dictionary in [true, false] {
            let mut result = empty_capture_record(
                &Settings::default(),
                1,
                "主引擎".into(),
                ResultPhase::Streaming,
            );
            result.dictionary = !dictionary;
            result.receive_answer(JobAnswer {
                dictionary,
                primary: false,
                label: "备用引擎".into(),
                outcome: Ok("内容".into()),
            });
            result.receive_model_event(WorkerEvent::LocalFailure("主引擎失败".into()));
            assert_eq!(result.dictionary, dictionary);
            assert_eq!(result.service_label, "备用引擎");
        }
    }

    #[test]
    fn spelling_preference_preserves_empty_model_errors() {
        let settings = Settings {
            english_spelling: ribotran_core::glossary::EnglishSpelling::British,
            ..Settings::default()
        };
        let mut result = empty_capture_record(&settings, 1, "模型".into(), ResultPhase::Streaming);
        result.terms = PanelTerms::new(&settings, Some(Lang::En), "颜色");
        result.receive_model_event(WorkerEvent::Snapshot(" ".into()));
        result.receive_model_event(WorkerEvent::Finished);
        assert_eq!(result.phase, ResultPhase::Failed(ModelError::EmptyResult));
        assert!(!result.is_copyable());
    }

    #[test]
    fn term_streams_never_publish_markers_or_unvalidated_drafts() {
        let mut settings = Settings::default();
        let terms = ribotran_core::glossary::parse("Plover = 鸻", "zh").unwrap();
        let mut result = empty_capture_record(&settings, 1, "模型".into(), ResultPhase::Streaming);
        result.source = "Hi Plover".into();
        result.terms = PanelTerms::new(
            &Settings {
                glossary: terms.clone(),
                ..settings.clone()
            },
            Some(Lang::ZhCn),
            &result.source,
        );
        assert!(result.stale(&result.source, TRANSLATE_ID, &settings));
        settings.glossary = terms;
        assert!(!result.stale(&result.source, TRANSLATE_ID, &settings));
        result.receive_model_event(WorkerEvent::Snapshot("你好，RT".into()));
        result.receive_model_event(WorkerEvent::Delta("TERM0X".into()));
        assert!(result.text.is_empty());
        let mut other = result.clone();
        result.receive_model_event(WorkerEvent::Finished);
        assert_eq!(result.text, "你好，鸻");
        other.receive_model_event(WorkerEvent::Snapshot("你好".into()));
        other.receive_model_event(WorkerEvent::Finished);
        assert!(matches!(other.phase, ResultPhase::ServiceFailed(_)));
        assert!(!other.is_copyable());
        other.receive_answer(JobAnswer {
            dictionary: false,
            primary: false,
            label: "另一个引擎".into(),
            outcome: Ok("嗨，RTTERM0X".into()),
        });
        assert_eq!(other.text, "嗨，鸻");
    }

    #[test]
    fn stopped_translation_ignores_late_answers_and_cannot_be_reused() {
        let settings = Settings::default();
        let mut result = empty_capture_record(&settings, 1, "模型".into(), ResultPhase::Streaming);
        result.translation_context = TranslationContext::for_panel(&settings, "");
        result.source = "hello".into();
        result.receive_model_event(WorkerEvent::Delta("你".into()));
        result.receive_model_event(WorkerEvent::Failed(ModelError::Cancelled));
        result.receive_model_event(WorkerEvent::Delta("好".into()));
        result.receive_model_event(WorkerEvent::Finished);
        result.receive_answer(JobAnswer {
            dictionary: false,
            primary: false,
            label: "Google".into(),
            outcome: Ok("你好".into()),
        });
        assert_eq!(result.phase, ResultPhase::Stopped);
        assert_eq!(result.text, "你");
        assert!(result.alternatives.is_empty());
        assert!(!result.reusable_translation("hello", &settings, ""));
    }

    #[test]
    fn automatic_translation_reuses_only_an_identical_job_or_unedited_answer() {
        let mut settings = Settings::default();
        settings.model.auth = Some(ribotran_core::config::ModelAuthentication::Bearer);
        let mut result = empty_capture_record(&settings, 1, "模型".into(), ResultPhase::Streaming);
        result.source = "hello".into();
        result.translation_context = TranslationContext::for_panel(&settings, "key");
        assert!(result.reusable_translation("hello", &settings, "key"));
        result.receive_model_event(WorkerEvent::Delta("你好".into()));
        result.receive_model_event(WorkerEvent::Finished);
        assert!(result.reusable_translation("hello", &settings, "key"));
        assert!(!result.reusable_translation("hi", &settings, "key"));
        assert!(!result.reusable_translation("hello", &settings, "changed"));
        let mut changed = settings.clone();
        changed.foreign_language = "French".into();
        assert!(!result.reusable_translation("hello", &changed, "key"));
        let mut changed = settings.clone();
        changed.parallel_translation = true;
        assert!(!result.reusable_translation("hello", &changed, "key"));
        let mut changed = settings.clone();
        changed
            .actions
            .iter_mut()
            .find(|a| a.id == TRANSLATE_ID)
            .unwrap()
            .prompt
            .push('!');
        assert!(!result.reusable_translation("hello", &changed, "key"));
        result.select_draft("您好".into());
        assert!(!result.reusable_translation("hello", &settings, "key"));
    }

    #[test]
    fn changing_the_panel_service_or_its_endpoint_invalidates_reuse() {
        let mut settings = Settings {
            translate_service: "google".into(),
            ..Settings::default()
        };
        let mut result =
            empty_capture_record(&settings, 1, "Google".into(), ResultPhase::Streaming);
        result.source = "hello".into();
        result.translation_context = TranslationContext::for_panel(&settings, "");
        assert!(result.reusable_translation("hello", &settings, ""));

        let mut entry = settings.service_entry(ServiceKind::Translate, "google");
        entry
            .options
            .insert("custom_url".into(), "https://example.org".into());
        settings.set_service_entry(entry);
        assert!(!result.reusable_translation("hello", &settings, ""));
        settings.translate_service = "ecdict".into();
        assert!(!result.reusable_translation("hello", &settings, ""));
    }

    #[test]
    fn temporary_translator_keeps_its_result_and_writing_changes_invalidate_actions() {
        let mut settings = Settings::default();
        let mut result = empty_capture_record(&settings, 1, "Qwen3".into(), ResultPhase::Completed);
        result.source = "Hi".into();
        settings.translate_service = "qwen3".into();
        settings.writing_service = WritingService::Qwen3;
        assert!(!result.stale("Hi", TRANSLATE_ID, &settings));

        result.mode = IMPROVE_ID.into();
        result.action_prompt = settings.prompt_for(IMPROVE_ID);
        assert!(result.stale("Hi", IMPROVE_ID, &settings));
        settings.writing_service = WritingService::Auto;
        assert!(!result.stale("Hi", IMPROVE_ID, &settings));
    }

    #[test]
    fn replacement_notes_win_over_the_phase_note() {
        let mut result = ResultRecord {
            id: 1,
            source: "source".into(),
            source_language: Some(Lang::En),
            mode: IMPROVE_ID.into(),
            action_prompt: String::new(),
            writing_service: WritingService::Auto,
            model_name: "mock".into(),
            service_label: "模型".into(),
            dictionary: false,
            processing_label: "模型".into(),
            text: "improved".into(),
            phase: ResultPhase::Completed,
            revision: 1,
            replacement_note: Some("已替换 · ⌘Z 撤销".into()),
            alternatives: Vec::new(),
            terms: PanelTerms::default(),
            translation_context: None,
        };
        assert_eq!(result.note().as_deref(), Some("已替换 · ⌘Z 撤销"));
        result.replacement_note = None;
        assert!(result.note().is_none());
    }
}
