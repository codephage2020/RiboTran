//! One open document, its cancellable translation job and export.
use super::*;
use ribotran_core::glossary::Matcher;

/// How a translated document is laid out for reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentLayout {
    /// The translation alone, set as an article.
    Translation,
    /// Source above, translation below, block by block.
    Bilingual,
    /// Source and translation in two columns.
    SideBySide,
}

impl DocumentLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Translation => "译文",
            Self::Bilingual => "双语",
            Self::SideBySide => "并排",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentPhase {
    /// The file is being unpacked and read.
    Reading,
    Translating,
    Ready,
    /// The job stopped with a reason. Translations already delivered stay on paper.
    Failed(String),
}

/// One open document and the translation streaming into it.
pub struct DocumentSession {
    pub path: PathBuf,
    pub title: String,
    pub document: Option<Document>,
    pub processing_label: String,
    pub translations: document::Translations,
    pub phase: DocumentPhase,
    pub layout: DocumentLayout,
    /// The language every block is being translated into.
    pub target: String,
    /// How many translatable blocks have arrived, and how many there are in all.
    pub done: usize,
    pub total: usize,
    /// A short line under the title: why the job stopped, or where the copy went.
    pub note: Option<String>,
    /// Bumped whenever something the window draws changes; the list measures again only
    /// then, not on every frame.
    pub version: u64,
    /// The blocks whose translation arrived since the file was opened. Only these need
    /// measuring again; re-measuring the rest would lose the reader's place.
    pub changed_start: usize,
    pub changed_end: usize,
}

impl DocumentSession {
    pub fn blocks(&self) -> &[document::Block] {
        self.document
            .as_ref()
            .map(|document| document.blocks.as_slice())
            .unwrap_or(&[])
    }

    pub fn block(&self, index: usize) -> Option<&document::Block> {
        self.blocks().get(index)
    }

    /// The translation shown for a block. `None` while it is still on its way.
    pub fn translated(&self, index: usize) -> Option<&str> {
        self.translations.get(index)
    }

    /// Whether there is anything to copy or save: a translation has arrived, or the
    /// document carries its own kept text such as a code fence.
    pub fn has_output(&self) -> bool {
        self.document.is_some()
            && self.blocks().iter().enumerate().any(|(index, block)| {
                if block.translatable() {
                    self.translated(index).is_some()
                } else {
                    !block.text.trim().is_empty()
                }
            })
    }
}

/// What the translation thread sends back to the window.
enum DocumentOutcome {
    Opened {
        document: Box<Document>,
        target: String,
        total: usize,
    },
    Batch {
        ids: Vec<usize>,
        values: Vec<String>,
    },
    Done {
        terms_only: bool,
    },
    Stopped,
    Failed(String),
}

impl AppState {
    /// Start reading a file and translating it. The window opens immediately and fills in
    /// as the job reports; a second file replaces the first without waiting for it.
    pub fn open_document(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.stop_document(cx);
        self.document_generation += 1;
        let generation = self.document_generation;
        let layout = self
            .document
            .as_ref()
            .map(|session| session.layout)
            .unwrap_or(DocumentLayout::Translation);
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("文档")
            .to_string();
        self.document = Some(DocumentSession {
            path: path.clone(),
            title,
            document: None,
            processing_label: privacy::single_translation(&self.settings, !self.api_key.is_empty()),
            translations: document::Translations::default(),
            phase: DocumentPhase::Reading,
            layout,
            target: String::new(),
            done: 0,
            total: 0,
            note: None,
            version: 0,
            changed_start: 0,
            changed_end: 0,
        });
        let settings = self.settings.clone();
        let api_key = self.api_key.clone();
        let secrets = self.service_secrets.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.document_cancel = Some(cancel.clone());
        let (sender, receiver) = async_channel::unbounded::<DocumentOutcome>();
        std::thread::spawn(move || {
            if cancel.load(Ordering::Acquire) {
                return;
            }
            match Document::open(&path) {
                Ok(document) => {
                    run_document_job(document, settings, api_key, secrets, cancel, sender)
                }
                Err(error) if !cancel.load(Ordering::Acquire) => {
                    let _ = sender.send_blocking(DocumentOutcome::Failed(error.to_string()));
                }
                Err(_) => {}
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(outcome) = receiver.recv().await {
                let last = matches!(
                    outcome,
                    DocumentOutcome::Done { .. }
                        | DocumentOutcome::Stopped
                        | DocumentOutcome::Failed(_)
                );
                let alive = this.update(cx, |state, cx| {
                    if state.document_generation != generation {
                        return false;
                    }
                    state.handle_document(outcome, cx);
                    if last {
                        state.document_cancel = None;
                    }
                    !last
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn handle_document(&mut self, outcome: DocumentOutcome, cx: &mut Context<Self>) {
        let Some(session) = self.document.as_mut() else {
            return;
        };
        match outcome {
            DocumentOutcome::Opened {
                document,
                target,
                total,
            } => {
                session.translations = document.translations();
                session.target = target;
                session.total = total;
                session.document = Some(*document);
                session.changed_start = 0;
                session.changed_end = 0;
                session.phase = if total == 0 {
                    DocumentPhase::Ready
                } else {
                    DocumentPhase::Translating
                };
            }
            DocumentOutcome::Batch { ids, values } => {
                if let (Some(&first), Some(&last)) = (ids.first(), ids.last()) {
                    if session.changed_end == session.changed_start {
                        session.changed_start = first;
                        session.changed_end = last + 1;
                    } else {
                        session.changed_start = session.changed_start.min(first);
                        session.changed_end = session.changed_end.max(last + 1);
                    }
                }
                if let Some(document) = &session.document {
                    for (id, value) in ids.into_iter().zip(values) {
                        session.done += usize::from(session.translations.push(document, id, value));
                    }
                }
            }
            DocumentOutcome::Done { terms_only } => {
                if terms_only {
                    session.processing_label = "本机 · 个人术语".into();
                }
                session.phase = DocumentPhase::Ready;
                if session.done < session.total {
                    session.note = Some(format!("{} 段没有译出", session.total - session.done));
                }
            }
            DocumentOutcome::Stopped => {
                session.phase = DocumentPhase::Ready;
                session.note = Some("已停止".to_string());
            }
            DocumentOutcome::Failed(message) => {
                let message = if session.done > 0 && session.done < session.total {
                    format!("{} 段没有译出 · {message}", session.total - session.done)
                } else {
                    message
                };
                session.phase = DocumentPhase::Failed(message);
            }
        }
        session.version += 1;
        cx.notify();
    }

    pub fn stop_document(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.document_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        // A late batch from the stopped job must not land in the session that follows.
        self.document_generation += 1;
        if let Some(session) = self.document.as_mut()
            && matches!(
                session.phase,
                DocumentPhase::Reading | DocumentPhase::Translating
            )
        {
            // Stopping while the file is still being read leaves no document behind, so the
            // window keeps the session in a state that says why the page is empty.
            session.phase = DocumentPhase::Ready;
            session.note = Some("已停止".to_string());
            session.version += 1;
            cx.notify();
        }
    }

    /// Read the file again and translate it from the top; a second attempt after a service
    /// error starts from the same place, which is what 「重新翻译」 promises.
    pub fn retranslate_document(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.document.as_ref().map(|session| session.path.clone()) else {
            return;
        };
        self.open_document(path, cx);
    }

    pub fn set_document_layout(&mut self, layout: DocumentLayout, cx: &mut Context<Self>) {
        if let Some(session) = self.document.as_mut() {
            session.layout = layout;
            session.version += 1;
            cx.notify();
        }
    }

    /// The text 「复制」 puts on the clipboard: the translation as it reads on paper, with
    /// code blocks kept and passages still on their way left out.
    pub fn document_text(&self) -> String {
        let Some(session) = self.document.as_ref() else {
            return String::new();
        };
        let mut parts = Vec::new();
        for (index, block) in session.blocks().iter().enumerate() {
            let value = if block.translatable() {
                session.translated(index)
            } else {
                Some(block.text.as_str())
            };
            if let Some(value) = value {
                parts.push(value.to_string());
            }
        }
        parts.join("\n\n")
    }

    /// Put the translation on the clipboard as it reads on paper.
    pub fn copy_document(&mut self, cx: &mut Context<Self>) {
        let text = self.document_text();
        if text.is_empty() {
            return;
        }
        self.write_clipboard_quiet(text, cx);
        if let Some(session) = self.document.as_mut() {
            session.note = Some("已复制".to_string());
            session.version += 1;
        }
        cx.notify();
    }

    pub fn save_document(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(session) = self.document.as_mut() else {
            return;
        };
        let Some(document) = session.document.as_ref() else {
            return;
        };
        let bilingual =
            session.layout != DocumentLayout::Translation && document.supports_bilingual_export();
        let result = if bilingual {
            document.save_bilingual(&session.translations, &path)
        } else {
            document.save_translations(&session.translations, &path)
        };
        session.note = Some(match result {
            Ok(()) => format!(
                "{} · {}",
                if bilingual {
                    "已保存双语"
                } else {
                    "已保存"
                },
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("译文")
            ),
            Err(error) => error.to_string(),
        });
        session.version += 1;
        cx.notify();
    }
}

/// Choose a direction from editable prose and translate on the worker thread.
fn run_document_job(
    document: Document,
    settings: Settings,
    api_key: String,
    secrets: BTreeMap<(ServiceKind, String, String), String>,
    cancel: Arc<AtomicBool>,
    sender: async_channel::Sender<DocumentOutcome>,
) {
    let format = document.format;
    let mut ids = Vec::new();
    let mut texts = Vec::new();
    for (index, text) in document.translation_segments() {
        if cancel.load(Ordering::Acquire) {
            let _ = sender.send_blocking(DocumentOutcome::Stopped);
            return;
        }
        ids.push(index);
        texts.push(text.to_owned());
    }
    let target = crate::api::passages_target(&settings, &texts);
    let total = ids.chunk_by(|left, right| left == right).count();
    if cancel.load(Ordering::Acquire) {
        let _ = sender.send_blocking(DocumentOutcome::Stopped);
        return;
    }
    if sender
        .send_blocking(DocumentOutcome::Opened {
            document: Box::new(document),
            target: target.clone(),
            total,
        })
        .is_err()
    {
        return;
    }
    if total == 0 {
        let _ = sender.send_blocking(DocumentOutcome::Done { terms_only: false });
        return;
    }
    let independent_chinese =
        Lang::from_name(&target) == Some(Lang::ZhCn) && settings.translate_service != MODEL_SERVICE;
    if independent_chinese {
        add_travel_context(&mut texts, &settings, &cancel);
    }
    let polish_subtitles =
        independent_chinese && matches!(format, document::Format::Srt | document::Format::Vtt);
    if cancel.load(Ordering::Acquire) {
        let _ = sender.send_blocking(DocumentOutcome::Stopped);
        return;
    }
    let request = BatchRequest {
        settings: &settings,
        api_key: &api_key,
        secrets: &secrets,
        target: &target,
        cancel: &cancel,
    };
    let mut terms_only = true;
    let result = crate::glossary::translate_with_terms(
        &texts,
        &settings,
        &target,
        |pending, publish| {
            if cancel.load(Ordering::Acquire) {
                return Err(BatchError::Cancelled);
            }
            terms_only = false;
            crate::local_ai::translate_batch(pending, &request, &mut |start, mut values| {
                // Polish before restoration so manually entered wording stays intact.
                if polish_subtitles {
                    for (source, translated) in pending.iter().skip(start).zip(&mut values) {
                        terminology::polish_cue(source, translated);
                    }
                }
                publish(start, values);
            })
        },
        &mut |start, values| {
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let end = (start + values.len()).min(ids.len());
            if let Some(slice) = ids.get(start..end) {
                let _ = sender.send_blocking(DocumentOutcome::Batch {
                    ids: slice.to_vec(),
                    values,
                });
            }
        },
    );
    let outcome = match result {
        _ if cancel.load(Ordering::Acquire) => DocumentOutcome::Stopped,
        Ok(()) => DocumentOutcome::Done { terms_only },
        Err(BatchError::Cancelled) => DocumentOutcome::Stopped,
        Err(BatchError::Message(message)) => DocumentOutcome::Failed(message),
    };
    let _ = sender.send_blocking(outcome);
}

/// Read the original neighboring passages while they are still in order.
/// An exact match may carry context for a later line. Leave both existing
/// terms and words that would create a new match to the glossary.
fn add_travel_context(texts: &mut [String], settings: &Settings, cancel: &AtomicBool) {
    let matcher = Matcher::new(&settings.glossary, Lang::ZhCn);
    for index in (0..texts.len()).rev() {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        if let Cow::Owned(explicit) = terminology::travel_context(texts, index)
            && matcher.prepare(&texts[index]).is_none()
            && matcher.prepare(&explicit).is_none()
        {
            texts[index] = explicit;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ribotran_core::document::Format;

    fn local_job(
        format: Format,
        input: &str,
        terms: &str,
    ) -> async_channel::Receiver<DocumentOutcome> {
        let doc = Document::from_bytes(format, input.as_bytes().to_owned()).unwrap();
        let settings = Settings {
            my_language: "简体中文".into(),
            foreign_language: "English".into(),
            translate_service: "google".into(),
            local_only: true,
            glossary: ribotran_core::glossary::parse(terms, "zh").unwrap(),
            ..Default::default()
        };
        let (sender, receiver) = async_channel::unbounded();
        run_document_job(
            doc,
            settings,
            String::new(),
            BTreeMap::new(),
            Arc::new(AtomicBool::new(false)),
            sender,
        );
        receiver
    }

    #[test]
    fn cancelled_document_skips_open_and_batch_results() {
        let doc = Document::from_bytes(Format::Text, b"Train station".to_vec()).unwrap();
        let settings = Settings {
            local_only: true,
            glossary: ribotran_core::glossary::parse("Train station = 车站", "zh").unwrap(),
            ..Default::default()
        };
        let (sender, receiver) = async_channel::unbounded();
        run_document_job(
            doc,
            settings,
            String::new(),
            BTreeMap::new(),
            Arc::new(AtomicBool::new(true)),
            sender,
        );
        assert!(matches!(receiver.try_recv(), Ok(DocumentOutcome::Stopped)));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn direction_uses_the_opening_prose_after_a_short_heading() {
        let source = "# Notes\n\n这是一份给团队成员的版本说明，请在本周五前完成代码评审。";
        let job = local_job(Format::Markdown, source, "");
        let DocumentOutcome::Opened { target, .. } = job.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(target, "English");
    }

    #[test]
    fn local_matches_keep_neighboring_travel_context_in_source_order() {
        let mut settings = Settings {
            glossary: ribotran_core::glossary::parse("Train station = 车站\nFlight = 航班", "zh")
                .unwrap(),
            ..Default::default()
        };
        let mut texts = [
            "Train station",
            "Your ticket",
            "Train station",
            "Flight",
            "Your ticket",
        ]
        .map(str::to_owned);
        let cancel = AtomicBool::new(false);
        add_travel_context(&mut texts, &settings, &cancel);
        assert_eq!(texts[1], "Your train ticket");
        assert_eq!(texts[4], "Your ticket");

        settings.glossary = ribotran_core::glossary::parse("train ticket = 通行证", "zh").unwrap();
        let mut passages = ["Train station", "Your ticket"].map(str::to_owned);
        add_travel_context(&mut passages, &settings, &cancel);
        assert_eq!(passages[1], "Your ticket");
    }

    #[test]
    fn exact_terms_keep_ticket_wording_and_link_targets() {
        let job = local_job(
            Format::Markdown,
            "Train station\n\n[Your ticket](https://example.org/your-ticket)\n",
            "Train station = 车站\nYour ticket = 您的凭证",
        );
        let DocumentOutcome::Opened {
            document,
            target,
            total,
        } = job.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(target, "简体中文");
        assert_eq!(total, 2);
        let DocumentOutcome::Batch { ids, values } = job.try_recv().unwrap() else {
            panic!()
        };
        let mut translated = document.translations();
        for (id, value) in ids.into_iter().zip(values) {
            assert!(translated.push(&document, id, value));
        }
        assert_eq!(
            String::from_utf8(document.render_translations(&translated).unwrap()).unwrap(),
            "车站\n\n[您的凭证](https://example.org/your-ticket)\n"
        );
        assert!(matches!(
            job.try_recv(),
            Ok(DocumentOutcome::Done { terms_only: true })
        ));
    }

    #[test]
    fn exact_subtitle_terms_keep_the_users_full_sentence() {
        let job = local_job(
            Format::Srt,
            "1\n00:00:01,000 --> 00:00:02,000\nMeet me at the north entrance.\n",
            "Meet me at the north entrance. = 在北门见我。",
        );
        assert!(matches!(
            job.try_recv(),
            Ok(DocumentOutcome::Opened { total: 1, .. })
        ));
        let DocumentOutcome::Batch { values, .. } = job.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(values, ["在北门见我。"]);
        assert!(matches!(
            job.try_recv(),
            Ok(DocumentOutcome::Done { terms_only: true })
        ));
    }
}
