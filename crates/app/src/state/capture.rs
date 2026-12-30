//! Interactive capture, recognition and delivery to the panel.
use super::*;

enum CaptureOutcome {
    /// What the selected recognition service made of the picture. `source` is set when the
    /// service translated the picture itself and also reported what it read.
    Text(recognize::RecognizeResult),
    Cancelled,
    /// Framing the screen failed, so there is no picture; the message already says so.
    CaptureFailed(String),
    /// There is a picture, but reading it failed. The message says why.
    RecognizeFailed(String),
}

impl AppState {
    pub fn capture_text(&mut self, cx: &mut Context<Self>) {
        if self.capture_running {
            return;
        }
        if !self
            .settings
            .permits_service(ServiceKind::Recognize, &self.settings.recognize_service)
        {
            self.set_toast("仅限本机处理，请选择本机识别服务".into(), cx);
            self.show_panel(false, cx);
            return;
        }
        let test_file = std::env::var_os("RIBOTRAN_CAPTURE_FILE").map(std::path::PathBuf::from);
        if test_file.is_none() && !crate::platform::permissions::screen_recording_trusted() {
            crate::platform::permissions::request_screen_recording();
            self.set_toast("请先授权屏幕录制".to_string(), cx);
            self.show_panel(false, cx);
            return;
        }
        self.close_copy_menu(cx);
        self.cancel_selection_reads();
        self.hide_panel(cx);
        // AX may still be reading the source window when capture starts.
        self.hide_layer(cx);
        self.capture_running = true;
        let cancel = Arc::new(AtomicBool::new(false));
        self.capture_cancel = Some(cancel.clone());
        self.prewarm_local_translation();
        self.stop(cx);
        self.improvement = None;

        let route = privacy::service_label(
            &self.settings,
            ServiceKind::Recognize,
            &self.settings.recognize_service,
        );
        let (sender, receiver) = async_channel::bounded::<CaptureOutcome>(1);
        let settings = self.settings.clone();
        let secrets = self.service_secrets.clone();
        std::thread::spawn(move || {
            let recognize =
                |path: &std::path::Path| recognize_capture(path, &settings, &secrets, &cancel);
            let outcome = match test_file {
                _ if cancel.load(Ordering::Acquire) => CaptureOutcome::Cancelled,
                Some(path) => recognize(&path),
                None => match crate::platform::capture::capture_interactively() {
                    Ok(path) => {
                        let outcome = recognize(&path);
                        let _ = std::fs::remove_file(&path);
                        outcome
                    }
                    Err(crate::platform::capture::CaptureError::Cancelled) => {
                        CaptureOutcome::Cancelled
                    }
                    Err(error) => CaptureOutcome::CaptureFailed(error.to_string()),
                },
            };
            let _ = sender.send_blocking(outcome);
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            if let Ok(outcome) = receiver.recv().await {
                let _ = this.update(cx, |state, cx| {
                    let outcome = if state.capture_cancel.take().is_some() {
                        outcome
                    } else {
                        CaptureOutcome::Cancelled
                    };
                    state.handle_capture(outcome, route, cx);
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Show a screenshot that left no text to work with. The panel carries the reason, so it
    /// stays readable instead of clearing with a toast.
    fn show_empty_capture(&mut self, label: String, phase: ResultPhase, cx: &mut Context<Self>) {
        self.next_result_id += 1;
        let record = empty_capture_record(&self.settings, self.next_result_id, label, phase);
        self.result = Some(record);
        self.pending_source = Some(String::new());
        self.pending_submit = false;
        self.show_panel(false, cx);
        // `show_panel` selects the panel's default action; what a screenshot produced is
        // translated, and the result would read as stale under any other action.
        self.set_active_action(TRANSLATE_ID.to_string(), cx);
        cx.notify();
    }

    /// Show the answer of a service that read and translated the picture in one call: the
    /// text it read becomes the source, its translation the finished result.
    fn show_captured_translation(
        &mut self,
        source: String,
        text: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.next_result_id += 1;
        let id = self.next_result_id;
        self.result = Some(ResultRecord {
            id,
            source: source.clone(),
            source_language: self.source_language(&source),
            mode: TRANSLATE_ID.to_string(),
            action_prompt: self.settings.prompt_for(TRANSLATE_ID),
            writing_service: self.settings.writing_service,
            model_name: self.settings.model.model.clone(),
            processing_label: label.clone(),
            service_label: label,
            dictionary: false,
            text,
            phase: ResultPhase::Completed,
            revision: 0,
            replacement_note: None,
            alternatives: Vec::new(),
            terms: PanelTerms::new(&self.settings, None, ""),
            translation_context: None,
        });
        self.pending_source = Some(source);
        self.pending_submit = false;
        self.show_panel(false, cx);
        // `show_panel` falls back to the panel's default action; this answer is a
        // translation, so name that action instead.
        self.set_active_action(TRANSLATE_ID.to_string(), cx);
        cx.notify();
    }

    fn handle_capture(&mut self, outcome: CaptureOutcome, route: String, cx: &mut Context<Self>) {
        self.capture_running = false;
        match outcome {
            CaptureOutcome::Cancelled => {}
            CaptureOutcome::CaptureFailed(message) => {
                self.set_toast(message, cx);
                self.show_panel(false, cx);
            }
            // Reading the picture failed, most often because the service is missing its key.
            // The reason stays in the panel instead of a toast that clears after a moment.
            CaptureOutcome::RecognizeFailed(message) => {
                self.show_empty_capture(route, ResultPhase::ServiceFailed(message), cx);
            }
            CaptureOutcome::Text(recognized) => {
                let text = recognized.text.trim().to_string();
                if let Some(source) = recognized.source {
                    // The service read and translated the picture in one call, so its
                    // answer is already the result; there is nothing left to submit.
                    // It may have translated without reporting any text, which leaves
                    // the source empty but still means the answer is a translation.
                    self.show_captured_translation(source.trim().to_string(), text, route, cx);
                } else if text.is_empty() {
                    self.show_empty_capture(route, ResultPhase::Unrecognized, cx);
                } else {
                    self.active_action = TRANSLATE_ID.to_string();
                    self.pending_source = Some(text);
                    self.pending_submit = true;
                    // Identical text can have a different origin. Keep the OCR
                    // destination attached to this request, including a retry.
                    if let Some(previous) = &mut self.result {
                        previous.translation_context = None;
                    }
                    let before = self.next_result_id;
                    self.show_panel(false, cx);
                    if let Some(result) = self.result.as_mut().filter(|r| r.id != before) {
                        result.processing_label = format!("{route} → {}", result.processing_label);
                        // A later text-only translation must not claim a screenshot was sent.
                        result.translation_context = None;
                    }
                }
            }
        }
        cx.notify();
    }
}

/// The result shown when a screenshot leaves no text to work with. It records the translate
/// prompt it belongs to; an empty one would make the panel take a fresh failure for a
/// leftover from older text and hide the title behind 「上次结果 · 待更新」.
pub(super) fn empty_capture_record(
    settings: &Settings,
    id: u64,
    label: String,
    phase: ResultPhase,
) -> ResultRecord {
    ResultRecord {
        id,
        source: String::new(),
        source_language: None,
        mode: TRANSLATE_ID.to_string(),
        action_prompt: settings.prompt_for(TRANSLATE_ID),
        writing_service: settings.writing_service,
        model_name: settings.model.model.clone(),
        processing_label: label.clone(),
        service_label: label,
        dictionary: false,
        text: String::new(),
        phase,
        revision: 0,
        replacement_note: None,
        alternatives: Vec::new(),
        terms: PanelTerms::new(settings, None, ""),
        translation_context: None,
    }
}

/// Read a captured PNG, keeping a failure as an outcome so the caller can tell it apart
/// from a capture that never produced a picture.
fn recognize_capture(
    path: &std::path::Path,
    settings: &Settings,
    secrets: &BTreeMap<(ServiceKind, String, String), String>,
    cancel: &AtomicBool,
) -> CaptureOutcome {
    if cancel.load(Ordering::Acquire) {
        return CaptureOutcome::Cancelled;
    }
    let image = match std::fs::read(path) {
        Ok(image) => image,
        Err(_) => return CaptureOutcome::RecognizeFailed("无法读取截图，请重新截图。".into()),
    };
    match crate::api::recognize_image(settings, secrets, &image, None, cancel) {
        _ if cancel.load(Ordering::Acquire) => CaptureOutcome::Cancelled,
        Ok(result) => CaptureOutcome::Text(result),
        Err(message) => CaptureOutcome::RecognizeFailed(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_cancellation_precedes_reading_the_screenshot() {
        assert!(matches!(
            recognize_capture(
                std::path::Path::new("missing.png"),
                &Settings::default(),
                &BTreeMap::new(),
                &AtomicBool::new(true),
            ),
            CaptureOutcome::Cancelled
        ));
    }

    #[test]
    fn a_screenshot_that_could_not_be_read_shows_the_reason_in_the_panel() {
        let reason = "这个服务还缺少「API Key」。在设置里补齐后重试。";
        let settings = Settings::default();
        let result = empty_capture_record(
            &settings,
            3,
            "百度 OCR".into(),
            ResultPhase::ServiceFailed(reason.into()),
        );
        // The panel sets the title from `title()` and the line under it from `note()`, so
        // both stay visible until the next action; neither is a toast.
        assert_eq!(result.title(), "请求失败 · 百度 OCR");
        assert_eq!(result.note().as_deref(), Some(reason));
        // A fresh failure must not read as a leftover from older text, which would replace
        // the title above with 「上次结果 · 待更新」.
        assert!(!result.stale("", TRANSLATE_ID, &settings));
    }
}
