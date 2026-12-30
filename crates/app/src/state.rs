//! Application state shared by the panel, Settings and the menu bar.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{AsyncApp, ClipboardItem, Context, Timer, WeakEntity, px, size};
use ribotran_core::batch::{BatchError, BatchRequest};
use ribotran_core::config::{
    IMPROVE_ID, MODEL_SERVICE, Settings, TRANSLATE_ID, TextAction, WritingService,
};
use ribotran_core::document::{self, Document};
use ribotran_core::language::{self, Lang};
use ribotran_core::prompt::ProcessingRequest;
use ribotran_core::provider::{self, CheckRecord, ModelError};
use ribotran_core::service::{self, ServiceEntry, ServiceKind};
use ribotran_core::store::Store;
use ribotran_core::translate::{self, TranslationResult};
use ribotran_core::{collection, recognize, tts};
use ribotran_core::{keychain, terminology};

use crate::layer::{LayerBlock, LayerView};
use crate::panel::PanelView;
use crate::platform::ax::AxRect;

#[derive(Clone, Debug, PartialEq)]
pub enum ResultPhase {
    Streaming,
    Completed,
    Stopped,
    Failed(ModelError),
    /// A translation service outside the model failed; the message is already user-facing.
    ServiceFailed(String),
    Unrecognized,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyFeedback {
    Text,
    Image,
    ImageTooLong,
}

/// What the panel window is doing. One value rather than a pair of booleans, so the bar
/// and the full panel can never be showing at once or both be hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelMode {
    Hidden,
    /// The compact action bar beside a selection in another application.
    Bar,
    /// The full panel, taking the keyboard.
    Full,
}

fn same_action_bar(mode: PanelMode, generation: u64, expected: u64) -> bool {
    mode == PanelMode::Bar && generation == expected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialAccess {
    Pending,
    Ready,
    Denied,
}

/// Record only the affected accounts and sanitized errors. Credentials
/// belonging to other providers remain usable after a partial read.
#[derive(Clone, Default)]
pub(crate) struct CredentialIssues {
    pub model: Option<keychain::KeychainError>,
    pub token: Option<keychain::KeychainError>,
    pub services: keychain::ServiceErrors,
}

impl CredentialIssues {
    fn access(&self) -> CredentialAccess {
        if self.model.is_some() || self.token.is_some() || !self.services.is_empty() {
            CredentialAccess::Denied
        } else {
            CredentialAccess::Ready
        }
    }

    pub fn pending_for(&self, access: CredentialAccess, kind: ServiceKind, id: &str) -> bool {
        access == CredentialAccess::Pending
            && (self.access() == CredentialAccess::Ready || self.for_service(kind, id).is_some())
    }

    pub fn for_service(&self, kind: ServiceKind, id: &str) -> Option<keychain::KeychainError> {
        if kind == ServiceKind::Translate && id == MODEL_SERVICE {
            self.model
        } else {
            self.services.get(&(kind, id.to_owned())).copied()
        }
    }
}

#[cfg(target_os = "macos")]
pub const CREDENTIAL_WAIT: &str = "等候钥匙串授权";
#[cfg(target_os = "windows")]
pub const CREDENTIAL_WAIT: &str = "正在读取凭据";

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
    pub translations: Vec<Option<String>>,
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
        self.translations
            .get(index)
            .and_then(|value| value.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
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
        document: Document,
        target: String,
        total: usize,
    },
    Batch {
        ids: Vec<usize>,
        values: Vec<String>,
    },
    Done,
    Stopped,
    Failed(String),
}

/// The selection the action bar is standing next to.
#[derive(Clone, Debug)]
pub struct BarSelection {
    /// The application the selection was read from; the bar checks it again to disappear
    /// when the selection does.
    pub pid: i32,
    pub text: String,
    #[cfg(target_os = "macos")]
    flat_text: Option<String>,
    /// Where the selection is on screen, in Accessibility coordinates.
    pub anchor: Option<crate::platform::ax::AxRect>,
}

/// A retry must stay with the gesture, application and panel that requested it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SelectionRequest {
    pid: i32,
    drag: Option<AxRect>,
    serial: u64,
    panel_generation: u64,
}

/// Keep a single AX worker and at most one waiting read, for the latest gesture.
#[derive(Default)]
struct SelectionReads {
    serial: u64,
    reading: bool,
    queued: Option<SelectionRequest>,
}

impl SelectionReads {
    fn interrupt(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.queued = None;
    }

    fn request(&self, pid: i32, drag: Option<AxRect>, panel_generation: u64) -> SelectionRequest {
        SelectionRequest {
            pid,
            drag,
            serial: self.serial,
            panel_generation,
        }
    }

    fn current(
        &self,
        request: SelectionRequest,
        frontmost: Option<i32>,
        panel_generation: u64,
    ) -> bool {
        request.serial == self.serial
            && frontmost == Some(request.pid)
            && request.panel_generation == panel_generation
    }

    fn begin(&mut self, request: SelectionRequest) -> bool {
        if self.reading {
            self.queued = Some(request);
            return false;
        }
        self.reading = true;
        true
    }

    fn finish(&mut self) -> Option<SelectionRequest> {
        self.reading = false;
        self.queued.take()
    }
}

/// A selection gesture waiting for its application to finish enabling accessibility.
#[derive(Clone, Copy, Debug)]
struct SelectionWarm {
    request: SelectionRequest,
    until: Instant,
}

/// One answer from the off-thread selection probe.
struct SelectionRead {
    snapshot: Option<crate::platform::ax::SelectionSnapshot>,
    /// The application has not finished exposing its accessibility tree yet.
    pending: bool,
}

/// Chromium builds its web accessibility tree about two seconds after it is asked to;
/// keep looking a little past that before deciding a gesture selected nothing.
const SELECTION_WARM_WINDOW: Duration = Duration::from_millis(3_500);
const SELECTION_WARM_POLL: Duration = Duration::from_millis(150);

/// One additional service answer under the primary result.
#[derive(Clone, Debug)]
pub struct ServiceAnswer {
    pub label: String,
    pub text: String,
    pub error: Option<String>,
}

// The panel already owns the current source and answer. Remember only what
// produced them so an identical automatic submission can reuse that one job.
#[derive(Clone, Debug, PartialEq)]
struct TranslationContext {
    languages: (String, String),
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
            provider,
        })
    }
}

#[derive(Clone, Debug)]
pub struct ResultRecord {
    pub id: u64,
    pub source: String,
    source_language: Option<Lang>,
    pub mode: String,
    pub action_prompt: String,
    writing_service: WritingService,
    pub model_name: String,
    /// The service that produced `text`, such as 「Google」 or 「大模型」.
    pub service_label: String,
    pub text: String,
    pub phase: ResultPhase,
    pub revision: u64,
    pub replacement_note: Option<String>,
    /// Answers from the other services when parallel translation is on.
    pub alternatives: Vec<ServiceAnswer>,
    translation_context: Option<TranslationContext>,
}

impl ResultRecord {
    fn reusable_translation(&self, source: &str, settings: &Settings, api_key: &str) -> bool {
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
        if !answer.primary {
            let (text, error) = match answer.outcome {
                Ok(text) => (text, None),
                Err(error) => (String::new(), Some(error)),
            };
            self.alternatives.push(ServiceAnswer {
                label: answer.label,
                text,
                error,
            });
        } else if self.phase == ResultPhase::Streaming {
            self.phase = match answer.outcome {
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
    primary: bool,
    label: String,
    outcome: Result<String, String>,
}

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

enum LayerOutcome {
    /// Place the overlay once, then fill it in as each batch arrives.
    Open {
        window: crate::platform::ax::AxRect,
        blocks: Vec<LayerBlock>,
    },
    Batch(Vec<LayerBlock>),
    Done,
    Empty,
    Failed(String),
}

struct ImprovementJob {
    result_id: u64,
    pid: i32,
    source: String,
}

pub struct AppState {
    pub update_status: ribotran_core::update::Status,
    pub settings: Settings,
    pub api_key: String,
    /// Optional access token for the Open Service HTTP API, stored in the keychain.
    pub server_token: String,
    /// Keychain access may wait for a system consent dialog at launch. Keep
    /// selection tracking responsive while the credential snapshot is pending.
    pub credentials: CredentialAccess,
    pub(crate) credential_issues: CredentialIssues,
    resume_panel: Option<u64>,
    /// Secrets for the configured services, read from the keychain once per reload.
    pub service_secrets: keychain::ServiceSecrets,
    pub check_record: Option<CheckRecord>,
    pub result: Option<ResultRecord>,
    pub active_action: String,
    pub panel_mode: PanelMode,
    /// The selection the bar is standing next to, kept while it is showing so a chip can
    /// promote it to the full panel.
    pub bar_selection: Option<BarSelection>,
    /// The width the panel was opened at, decided once from the source text. The editor
    /// and the result change while they stream; the window does not move with them.
    pub panel_width: f32,
    /// Placement retained while the result grows, until a manual drag.
    #[cfg(target_os = "macos")]
    pub selection_panel: Option<crate::native_window::SelectionPanel>,
    /// Selection bounds passed from the bar to the next full panel.
    pub panel_anchor: Option<crate::platform::ax::AxRect>,
    selection_reads: SelectionReads,
    /// A fresh gesture waiting for the source application to expose accessibility.
    selection_warm: Option<SelectionWarm>,
    pub panel_ns_view: Option<*mut c_void>,
    pub panel: Option<WeakEntity<PanelView>>,
    pub panel_handle: Option<gpui::AnyWindowHandle>,
    pub settings_handle: Option<gpui::AnyWindowHandle>,
    pub last_imported_selection: Option<String>,
    /// The application the tray's 「显示 RiboTran」 should read the selection from, set
    /// right before the panel opens because clicking the menu leaves this process
    /// frontmost. Consumed by the next `show_panel`.
    pub menu_selection_pid: Option<i32>,
    pub copy_feedback: Option<CopyFeedback>,
    pub copy_menu_open: bool,
    pub config_revision: u64,
    pub check_running: bool,
    pub store: Store,
    pub pending_source: Option<String>,
    pub pending_submit: bool,
    pub capture_running: bool,
    pub layer_view: Option<gpui::Entity<LayerView>>,
    pub layer_handle: Option<gpui::AnyWindowHandle>,
    pub layer_ns_view: Option<*mut c_void>,
    pub layer_visible: bool,
    /// The document window's content. `None` until a file is chosen; the window can stay
    /// open with an empty page, so the handle and the content live apart.
    pub document: Option<DocumentSession>,
    pub document_handle: Option<gpui::AnyWindowHandle>,
    document_cancel: Option<Arc<AtomicBool>>,
    document_generation: u64,
    pub panel_generation: u64,
    pub toast: Option<String>,
    pub server: Option<crate::server::ServerHandle>,
    pub server_error: Option<String>,
    /// When the local interface last failed to bind. The port may be held by another
    /// program at launch and released later, so it is worth trying again.
    server_retry_at: Option<Instant>,
    pub clipboard_seen: isize,
    /// Text RiboTran itself just put on the clipboard, with the moment it did so. The
    /// watcher ignores it, but only while it is fresh: copying the same words again later
    /// is a real event and should translate.
    clipboard_echo: Option<(String, Instant)>,
    /// The clipboard as it was before 「改进并替换」 wrote its result there, waiting for the
    /// paste to land so it can be put back.
    clipboard_restore: Option<(crate::platform::pasteboard::PasteboardSnapshot, isize)>,
    toast_generation: u64,
    copy_feedback_generation: u64,
    improvement: Option<ImprovementJob>,
    layer_loading: bool,
    layer_cancel: Option<Arc<AtomicBool>>,
    layer_generation: u64,
    layer_source_pid: Option<i32>,
    request_cancel: Option<Arc<AtomicBool>>,
    next_result_id: u64,
}

impl AppState {
    pub fn load(cx: &mut Context<Self>) -> Self {
        let store = Store::new();
        let settings = store.load().unwrap_or_default();
        // Allow Vision initialization to overlap Keychain and window setup.
        #[cfg(target_os = "macos")]
        if settings.recognize_service == ribotran_core::config::SYSTEM_OCR {
            crate::platform::ocr::warm_up();
        }
        if settings.recognize_service == "rapid" {
            // Warm existing weights only. Downloading requires an explicit action.
            std::thread::spawn(|| {
                let _ = ribotran_core::rapid::prepare(false);
            });
        }
        let check_record = store.load_check_record();
        let clipboard_seen = crate::platform::pasteboard::change_count();
        let active_action = settings
            .panel_default_action()
            .map(|action| action.id.clone())
            .unwrap_or_else(|| TRANSLATE_ID.to_string());
        let mut state = Self {
            update_status: Default::default(),
            settings,
            api_key: String::new(),
            server_token: String::new(),
            service_secrets: Default::default(),
            credentials: CredentialAccess::Pending,
            credential_issues: CredentialIssues::default(),
            resume_panel: None,
            check_record,
            result: None,
            active_action,
            panel_mode: PanelMode::Hidden,
            bar_selection: None,
            panel_width: crate::theme::PANEL_WIDTH,
            #[cfg(target_os = "macos")]
            selection_panel: None,
            panel_anchor: None,
            selection_reads: SelectionReads::default(),
            selection_warm: None,
            panel_ns_view: None,
            panel: None,
            panel_handle: None,
            settings_handle: None,
            last_imported_selection: None,
            menu_selection_pid: None,
            copy_feedback: None,
            copy_menu_open: false,
            config_revision: 0,
            check_running: false,
            store,
            pending_source: None,
            pending_submit: false,
            capture_running: false,
            layer_view: None,
            layer_handle: None,
            layer_ns_view: None,
            layer_visible: false,
            document: None,
            document_handle: None,
            document_cancel: None,
            document_generation: 0,
            panel_generation: 0,
            toast: None,
            server: None,
            server_error: None,
            server_retry_at: None,
            clipboard_seen,
            clipboard_echo: None,
            clipboard_restore: None,
            toast_generation: 0,
            copy_feedback_generation: 0,
            improvement: None,
            layer_loading: false,
            layer_cancel: None,
            layer_generation: 0,
            layer_source_pid: None,
            request_cancel: None,
            next_result_id: 0,
        };
        state.prewarm_local_translation();
        state.read_credentials(true, cx);
        state
    }

    pub fn retry_credentials(&mut self, cx: &mut Context<Self>) {
        if self.credentials == CredentialAccess::Denied {
            self.read_credentials(false, cx);
        }
    }

    fn prewarm_local_translation(&self) {
        #[cfg(target_os = "macos")]
        if self.settings.translate_service == MODEL_SERVICE
            && !self.settings.is_model_service_complete(
                self.credentials == CredentialAccess::Pending || !self.api_key.is_empty(),
            )
        {
            crate::local_ai::prewarm();
        }
    }

    /// A system consent dialog can remain open indefinitely. Never block GPUI
    /// or queue another prompt in response to our own config file writes.
    fn read_credentials(&mut self, startup: bool, cx: &mut Context<Self>) {
        let retry = self.credentials == CredentialAccess::Denied;
        let read_model = !retry || self.credential_issues.model.is_some();
        let read_token = !retry || self.credential_issues.token.is_some();
        let failed = retry.then(|| self.credential_issues.services.clone());
        self.credentials = CredentialAccess::Pending;
        self.refresh_server_credentials();
        let (sender, receiver) = async_channel::bounded(1);
        let initial = self.settings.clone();
        std::thread::spawn(move || {
            let key = if read_model {
                keychain::load_model_key(&initial.model)
            } else {
                Ok(None)
            };
            let (secrets, errors) = match failed {
                Some(failed) => keychain::retry_service_secrets(&initial, &failed),
                None => keychain::read_service_secrets(&initial),
            };
            let server_token = if read_token && initial.server_auth_required {
                keychain::load_server_token()
            } else {
                Ok(None)
            };
            let _ = sender.send_blocking((key, secrets, errors, server_token));
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let loaded = receiver.recv().await;
            let _ = this.update(cx, |state, cx| {
                // A changed configuration invalidates the queued action. A
                // fresh snapshot can then load without rerouting the old text.
                let current = state.refresh_config(cx);
                if current == Some(true) {
                    state.resume_panel = None;
                    state.read_credentials(false, cx);
                    return;
                }
                let (key, secrets, errors, server_token) = loaded.unwrap_or_else(|_| {
                    let failed = Err(keychain::KeychainError::Unavailable);
                    let errors = if retry {
                        state.credential_issues.services.clone()
                    } else {
                        keychain::unavailable_service_secrets(&state.settings).1
                    };
                    (failed.clone(), Default::default(), errors, failed)
                });
                if read_model {
                    state.credential_issues.model = key.as_ref().err().copied();
                    state.api_key = key.ok().flatten().unwrap_or_default();
                }
                if read_token {
                    state.credential_issues.token = server_token
                        .as_ref()
                        .err()
                        .copied()
                        .filter(|_| state.settings.server_auth_required);
                    state.server_token = server_token.ok().flatten().unwrap_or_default();
                }
                if retry {
                    // Remove every old field of a failed provider first. A field
                    // that was deleted while access was denied must stay absent.
                    state.service_secrets.retain(|(kind, id, _), _| {
                        state.credential_issues.for_service(*kind, id).is_none()
                    });
                    state.service_secrets.extend(secrets);
                } else {
                    state.service_secrets = secrets;
                }
                state.credential_issues.services = errors;
                state.credentials = state.credential_issues.access();
                state.reconcile_server(cx);
                let valid = current.is_some() && state.credentials == CredentialAccess::Ready;
                if valid {
                    state.prewarm_local_translation();
                }
                state.restore_panel_after_access(valid, cx);
                if startup && valid {
                    cx.defer(crate::app::after_credentials);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn restore_panel_after_access(&mut self, valid: bool, cx: &mut Context<Self>) {
        let pending = self.resume_panel.take();
        if self.panel_mode != PanelMode::Full {
            return;
        }
        if !valid && pending.is_some() {
            let hint = if self.credentials == CredentialAccess::Denied {
                "读取密钥失败，请在设置中重试"
            } else {
                "请确认当前翻译服务，再重新翻译"
            };
            self.set_toast(hint.into(), cx);
        }
        let (Some(panel), Some(handle)) = (self.panel.clone(), self.panel_handle) else {
            return;
        };
        let model = cx.weak_entity();
        let generation = self.panel_generation;
        let revision = self.config_revision;
        cx.defer(move |cx| {
            let Some(state) = model.upgrade() else { return };
            let state = state.read(cx);
            if state.panel_mode != PanelMode::Full
                || state.panel_generation != generation
                || state.config_revision != revision
                || state.credentials == CredentialAccess::Pending
            {
                return;
            }
            if resume_after_access(pending, state.panel_mode, state.panel_generation, valid) {
                let _ = panel.update(cx, |view, cx| {
                    view.prepare_panel(true);
                    view.submit_now(cx);
                });
            }
            if let Ok(focus) = panel.read_with(cx, |view, app| view.editor_focus_handle(app)) {
                let _ = handle.update(cx, |_, window, _| window.focus(&focus));
            }
        });
    }

    pub fn check_updates(&mut self, cx: &mut Context<Self>) {
        use ribotran_core::update::{self, Status};
        if self.update_status == Status::Checking {
            return;
        }
        self.update_status = Status::Checking;
        cx.notify();
        let (send, receive) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = send.send_blocking(update::check());
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let status = receive.recv().await.unwrap_or(Status::Failed);
            let _ = this.update(cx, |state, cx| {
                crate::services::update_version_label(&status);
                state.update_status = status;
                cx.notify();
            });
        })
        .detach();
    }

    /// Repainting a streamed answer changes the output, never the submitted source.
    pub fn source_language(&self, source: &str) -> Option<Lang> {
        match &self.result {
            Some(record) if record.source == source => record.source_language,
            _ => language::detect_lang(source),
        }
    }

    pub fn is_configured(&self) -> bool {
        self.model_configured() || self.has_translation_service()
    }

    /// The model service on its own: endpoint, model name and key. An external translation
    /// service lets the panel work without it, so this is not the same as `is_configured`;
    /// the model tab, the action previews and the model status all need this one.
    pub fn model_configured(&self) -> bool {
        self.settings
            .is_model_service_complete(!self.api_key.is_empty())
    }

    fn has_translation_service(&self) -> bool {
        if self.settings.translate_service != MODEL_SERVICE {
            return self.settings.translate_service_definition().is_some();
        }
        !self
            .settings
            .enabled_services(ServiceKind::Translate)
            .is_empty()
    }

    pub fn is_streaming(&self) -> bool {
        self.result.as_ref().is_some_and(ResultRecord::is_streaming)
    }

    pub fn active_action(&self) -> Option<&TextAction> {
        self.settings
            .actions
            .iter()
            .find(|action| action.id == self.active_action)
            .or_else(|| self.settings.actions.first())
    }

    pub fn set_active_action(&mut self, id: String, cx: &mut Context<Self>) {
        self.close_copy_menu(cx);
        if self.active_action != id {
            self.active_action = id;
            cx.notify();
        }
    }

    pub fn cycle_action(&mut self, forward: bool, cx: &mut Context<Self>) {
        let actions = &self.settings.actions;
        if actions.len() < 2 {
            return;
        }
        let index = actions
            .iter()
            .position(|action| action.id == self.active_action)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % actions.len()
        } else {
            (index + actions.len() - 1) % actions.len()
        };
        self.active_action = actions[next].id.clone();
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = &self.request_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(result) = &mut self.result
            && result.phase == ResultPhase::Streaming
        {
            result.phase = ResultPhase::Stopped;
            cx.notify();
        }
    }

    pub fn submit(
        &mut self,
        source: String,
        mode: String,
        settings: Settings,
        cx: &mut Context<Self>,
    ) {
        self.close_copy_menu(cx);
        self.improvement = None;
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

    fn start_request(
        &mut self,
        source: String,
        mode: String,
        settings: Settings,
        improvement: Option<(i32, Option<String>)>,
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
        let request = ProcessingRequest::panel(source, mode, my_language, foreign_language);
        self.next_result_id += 1;
        let id = self.next_result_id;
        self.result = Some(ResultRecord {
            id,
            source: request.text.clone(),
            source_language: self.source_language(&request.text),
            mode: request.mode.clone(),
            action_prompt: settings.prompt_for(&request.mode),
            writing_service: settings.writing_service,
            model_name: settings.model.model.clone(),
            service_label: primary.map_or("模型", |service| service.name).to_string(),
            text: String::new(),
            phase: ResultPhase::Streaming,
            revision: 0,
            replacement_note: None,
            alternatives: Vec::new(),
            translation_context: if translating {
                TranslationContext::for_panel(&settings, &self.api_key)
            } else {
                None
            },
        });
        if let Some((pid, _bundle)) = &improvement {
            self.improvement = Some(ImprovementJob {
                result_id: id,
                pid: *pid,
                source: request.text.clone(),
            });
        }
        cx.notify();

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
        let detected = self.source_language(&source);
        let target_name = if language::matches_my_language(&source, detected, &request.my_language)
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
            if let Some(issue) = self
                .credential_issues
                .for_service(definition.kind, definition.id)
                && crate::api::service_uses_secrets(settings, definition.kind, definition.id)
            {
                let _ = sender.try_send(JobAnswer {
                    primary,
                    label: definition.name.to_string(),
                    outcome: Err(format!(
                        "密钥读取失败，请在设置中重试。{}",
                        issue.recovery()
                    )),
                });
                continue;
            }
            let Some(target) = target else {
                let _ = sender.try_send(JobAnswer {
                    primary,
                    label: definition.name.to_string(),
                    outcome: Err("这个服务不支持目标语言。请修改目标语言后重试。".into()),
                });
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
                let outcome = match translate::translate_with_prompt(
                    definition,
                    &entry,
                    secrets.as_ref(),
                    &source,
                    from,
                    target,
                    prompt.as_deref(),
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
                let _ = sender.send_blocking(JobAnswer {
                    primary,
                    label: definition.name.to_string(),
                    outcome,
                });
            });
        }
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            while let Ok(answer) = receiver.recv().await {
                if this
                    .update(cx, |state, cx| {
                        if let Some(result) = &mut state.result
                            && result.id == id
                        {
                            result.receive_answer(answer);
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
            if let Some(result) = &mut self.result {
                result.phase = if model_denied {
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
                    Ok(_) => WorkerEvent::Finished,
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

    /// Write the improved text through the clipboard and paste it. Platforms without a way
    /// to write a selection directly take this path; the clipboard is put back once the
    /// paste has landed, and the write is registered so the watcher ignores it.
    fn paste_improvement(&mut self, improved: &str, cx: &mut Context<Self>) -> bool {
        // Two quick replacements can share one restore window. Carry the
        // original snapshot forward only while we still own the pasteboard.
        let (snapshot, observed) = match self.clipboard_restore.take() {
            Some(pending) if pending.1 == crate::platform::pasteboard::change_count() => pending,
            _ => {
                let snapshot = crate::platform::pasteboard::PasteboardSnapshot::take();
                let count = snapshot.change_count;
                (snapshot, count)
            }
        };
        if observed != crate::platform::pasteboard::change_count() {
            return false;
        }
        crate::platform::pasteboard::write_text(improved);
        // A copy made while sending the paste belongs to the user.
        let expected = crate::platform::pasteboard::change_count();
        self.clipboard_seen = expected;
        self.clipboard_echo = Some((improved.to_string(), Instant::now()));
        if expected == observed
            || crate::platform::pasteboard::read_text().as_deref() != Some(improved)
            || crate::platform::pasteboard::change_count() != expected
        {
            return false;
        }
        if !crate::platform::keys::send_command_v() {
            if crate::platform::pasteboard::restore_if_unchanged(&snapshot, expected) {
                self.clipboard_seen = crate::platform::pasteboard::change_count();
            }
            return false;
        }
        self.clipboard_restore = Some((snapshot, expected));
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(800)).await;
            let _ = this.update(cx, |state, _| {
                if state
                    .clipboard_restore
                    .as_ref()
                    .is_some_and(|(_, count)| *count == expected)
                {
                    state.restore_pasteboard();
                }
            });
        })
        .detach();
        true
    }

    pub fn restore_pasteboard(&mut self) {
        if let Some((snapshot, expected)) = self.clipboard_restore.take()
            && crate::platform::pasteboard::restore_if_unchanged(&snapshot, expected)
        {
            self.clipboard_seen = crate::platform::pasteboard::change_count();
        }
    }

    fn finish_improvement(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.improvement.take() else {
            return;
        };
        let Some(result) = self.result.as_ref() else {
            return;
        };
        if result.id != job.result_id {
            return;
        }
        let mut note = String::new();
        if result.phase == ResultPhase::Completed && !result.text.is_empty() {
            let improved = result.text.clone();
            let same_app = crate::platform::app::frontmost_application()
                .map(|application| application.pid == job.pid)
                .unwrap_or(false);
            let same_selection = same_app
                && matches!(
                    crate::platform::ax::read_selection(job.pid),
                    crate::platform::ax::SelectionAnswer::Selection(text) if text == job.source
                );
            if !same_app || !same_selection {
                note.push_str("已改进 · 原文未替换");
            } else {
                // Read-only editors can accept a write without changing the text.
                // An accepted but unconfirmed write must never trigger a second paste.
                let before = crate::platform::ax::element_text(job.pid);
                let accepted = crate::platform::ax::replace_selected_text(job.pid, &improved);
                let confirmed = accepted
                    && before.as_deref().is_some_and(|old| {
                        crate::platform::ax::element_text(job.pid).is_some_and(|new| {
                            replacement_matches(old, &new, &job.source, &improved)
                        })
                    });
                if confirmed {
                    note.push_str(&format!("已替换 · {}Z 撤销", crate::theme::PRIMARY_MOD));
                } else if accepted || self.paste_improvement(&improved, cx) {
                    note.push_str("请检查原文 · 替换结果未确认");
                } else {
                    note.push_str("已改进 · 原文未替换");
                }
            }
        } else {
            note.push_str("改进失败 · 原文未变");
            if let Some(reason) = result.note() {
                note.push('\n');
                note.push_str(&reason);
            }
        }
        if let Some(result) = &mut self.result
            && result.id == job.result_id
        {
            result.replacement_note = Some(note);
        }
        self.pending_source = Some(job.source.clone());
        self.show_panel(false, cx);
        self.set_active_action(IMPROVE_ID.to_string(), cx);
        cx.notify();
    }

    pub fn improve_selection(&mut self, cx: &mut Context<Self>) {
        if self.improvement.is_some() {
            if let Some(cancel) = &self.request_cancel {
                cancel.store(true, Ordering::Relaxed);
            }
            self.improvement = None;
            if let Some(result) = &mut self.result
                && result.phase == ResultPhase::Streaming
            {
                result.phase = ResultPhase::Stopped;
            }
            cx.notify();
            return;
        }
        if !crate::platform::permissions::accessibility_trusted() {
            crate::platform::permissions::request_accessibility();
            self.set_toast("请先在系统设置里授权辅助功能".to_string(), cx);
            self.show_panel(false, cx);
            return;
        }
        let Some(application) = crate::platform::app::frontmost_application() else {
            self.set_toast("请先选中要改进的文字".to_string(), cx);
            self.show_panel(false, cx);
            return;
        };
        if application.is_self() {
            return;
        }
        let source = match crate::platform::ax::read_selection(application.pid) {
            crate::platform::ax::SelectionAnswer::Selection(text) => text,
            _ => {
                self.set_toast("请先选中要改进的文字".to_string(), cx);
                self.show_panel(false, cx);
                return;
            }
        };
        self.start_request(
            source,
            IMPROVE_ID.to_string(),
            self.settings.clone(),
            Some((application.pid, application.bundle_id)),
            cx,
        );
    }

    pub fn set_toast(&mut self, text: String, cx: &mut Context<Self>) {
        self.toast = Some(text);
        self.toast_generation += 1;
        let generation = self.toast_generation;
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |state, cx| {
                if state.toast_generation == generation {
                    state.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        self.write_clipboard_quiet(text, cx);
        self.set_copy_feedback(CopyFeedback::Text, 800, cx);
    }

    pub fn copy_agent_handoff(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let protected = self.settings.server_auth_required;
        let listener = self
            .server
            .as_ref()
            .filter(|_| !protected || !self.server_token.is_empty())
            .map(|server| (server.port(), protected));
        self.write_clipboard_quiet(crate::agent::handoff(listener)?, cx);
        Ok(())
    }

    /// Write `text` to the clipboard while suppressing the clipboard monitor so RiboTran's
    /// own copies (documents, service URLs, access tokens) are never auto-translated.
    pub fn write_clipboard_quiet(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        self.clipboard_seen = crate::platform::pasteboard::change_count();
        self.clipboard_echo = Some((text, Instant::now()));
    }

    /// How long a write of our own is still recognisable as such. The watcher polls at
    /// 700 ms, so a couple of ticks is plenty; after that the same text is the user's.
    const CLIPBOARD_ECHO_WINDOW: Duration = Duration::from_secs(3);

    fn is_clipboard_echo(&mut self, text: &str) -> bool {
        let Some((echo, at)) = &self.clipboard_echo else {
            return false;
        };
        if echo != text || at.elapsed() > Self::CLIPBOARD_ECHO_WINDOW {
            return false;
        }
        self.clipboard_echo = None;
        true
    }

    fn set_copy_feedback(&mut self, feedback: CopyFeedback, hold: u64, cx: &mut Context<Self>) {
        self.copy_feedback = Some(feedback);
        self.copy_feedback_generation += 1;
        let generation = self.copy_feedback_generation;
        cx.notify();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(Duration::from_millis(hold)).await;
            let _ = this.update(cx, |state, cx| {
                if state.copy_feedback_generation == generation {
                    state.copy_feedback = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn copy_result(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self
            .result
            .as_ref()
            .filter(|result| result.is_copyable())
            .map(|result| result.text.clone())
        else {
            return;
        };
        self.close_copy_menu(cx);
        self.copy_text(text, cx);
    }

    /// Put the source and the result on the pasteboard as one image. The card is drawn
    /// from the record, so editing the source afterwards does not change what it pairs.
    pub fn copy_result_image(&mut self, cx: &mut Context<Self>) {
        let Some((source, text, phase)) = self
            .result
            .as_ref()
            .filter(|result| result.is_copyable())
            .map(|result| {
                (
                    result.source.clone(),
                    result.text.clone(),
                    result.phase.clone(),
                )
            })
        else {
            return;
        };
        self.close_copy_menu(cx);
        let incomplete = match phase {
            ResultPhase::Failed(_) => Some(crate::platform::share_card::Incomplete::Interrupted),
            ResultPhase::Stopped => Some(crate::platform::share_card::Incomplete::Stopped),
            _ => None,
        };
        let cjk = ribotran_core::language::typography(&text)
            == Some(ribotran_core::language::Language::Chinese);
        match crate::platform::share_card::render(&source, &text, incomplete, cjk) {
            Ok(card) => {
                crate::platform::pasteboard::write_image(&card.png, &card.tiff);
                self.set_copy_feedback(CopyFeedback::Image, 800, cx);
            }
            Err(crate::platform::share_card::ShareCardError::TooLong) => {
                self.set_copy_feedback(CopyFeedback::ImageTooLong, 1_500, cx);
            }
            Err(error) => self.set_toast(error.to_string(), cx),
        }
    }

    pub fn toggle_copy_menu(&mut self, cx: &mut Context<Self>) {
        self.copy_menu_open = !self.copy_menu_open && self.can_copy_result();
        cx.notify();
    }

    pub fn close_copy_menu(&mut self, cx: &mut Context<Self>) {
        if self.copy_menu_open {
            self.copy_menu_open = false;
            cx.notify();
        }
    }

    fn can_copy_result(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|result| result.is_copyable())
    }

    /// Re-read the service secrets after the Settings window wrote new ones.
    pub fn reload_service_secrets(&mut self) {
        (self.service_secrets, self.credential_issues.services) =
            keychain::read_service_secrets(&self.settings);
        self.update_credential_access();
        self.refresh_server_credentials();
        if let Some(result) = &mut self.result {
            result.translation_context = None;
        }
    }

    fn update_credential_access(&mut self) {
        if self.credentials != CredentialAccess::Pending {
            self.credentials = self.credential_issues.access();
        }
    }

    pub fn model_key_updated(&mut self) {
        self.credential_issues.model = None;
        self.update_credential_access();
        self.refresh_server_credentials();
    }

    pub fn server_policy(&self) -> crate::server::ServerPolicy {
        let token = (!self.server_token.trim().is_empty()).then(|| self.server_token.clone());
        crate::server::ServerPolicy::from_settings(
            &self.settings,
            token,
            self.credentials,
            &self.credential_issues,
            &self.api_key,
            &self.service_secrets,
        )
    }

    pub fn refresh_server_credentials(&self) {
        if let Some(server) = &self.server {
            server.update_policy(self.server_policy());
        }
    }

    /// Save Open Service connection & security settings atomically with the keychain token
    /// and apply them to the live HTTP listener.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_open_service(
        &mut self,
        port: u16,
        lan: bool,
        auth_required: bool,
        new_token: Option<String>,
        clear_token: bool,
        allowed_origins: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.credentials == CredentialAccess::Pending
            && (auth_required || new_token.is_some() || clear_token)
        {
            return Err("正在读取访问凭据，请稍后再保存令牌设置。".into());
        }
        if new_token.as_deref().is_some_and(|value| {
            value.trim().len() > 512 || !value.trim().bytes().all(|b| b.is_ascii_graphic())
        }) {
            return Err("令牌可用 1–512 个可见的英文字母、数字或半角符号。".into());
        }
        let effective_token = if clear_token {
            String::new()
        } else if let Some(token) = new_token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            token.to_string()
        } else {
            self.server_token.clone()
        };
        if lan && (!auth_required || effective_token.is_empty()) {
            return Err("开启局域网监听前，请先设置访问令牌。".to_string());
        }
        if auth_required && effective_token.is_empty() {
            return Err("启用访问令牌保护时，请输入或生成一个令牌。".to_string());
        }

        let mut next = self.settings.clone();
        next.server_port = port;
        next.server_lan = lan;
        next.server_auth_required = auth_required;
        next.server_allowed_origins = allowed_origins;
        let next = next.normalized();
        let policy = crate::server::ServerPolicy::from_settings(
            &next,
            (!effective_token.is_empty()).then(|| effective_token.clone()),
            self.credentials,
            &self.credential_issues,
            &self.api_key,
            &self.service_secrets,
        );

        let mut secrets = keychain::SecretChanges::default();
        if clear_token {
            secrets.remove_server_token();
        } else if let Some(token) = new_token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            secrets.set_server_token(token);
        }

        let need_rebind = next.server_enabled
            && self.server.as_ref().is_none_or(|server| {
                server.port() != next.server_port || server.lan() != next.server_lan
            });
        let same_port_rebind = need_rebind
            && self
                .server
                .as_ref()
                .is_some_and(|server| server.port() == next.server_port);

        let previous_policy = self.server_policy();
        let previous_port = self.settings.server_port;
        let replacement = if need_rebind {
            if same_port_rebind {
                self.server = None;
            }
            match crate::server::start(next.server_port, policy.clone()) {
                Ok(server) => Some(server),
                Err(error) => {
                    if same_port_rebind {
                        self.server = crate::server::start(previous_port, previous_policy).ok();
                    }
                    return Err(error);
                }
            }
        } else {
            None
        };

        if let Err(error) = secrets.save(&self.store, &next) {
            if same_port_rebind {
                drop(replacement);
                self.server = crate::server::start(previous_port, previous_policy).ok();
            }
            return Err(format!("开放服务保存失败：{error}"));
        }

        self.settings = next;
        self.server_token = effective_token;
        self.credential_issues.token = None;
        self.update_credential_access();
        if let Some(server) = replacement {
            self.server = Some(server);
            self.server_error = None;
            self.server_retry_at = None;
        } else if let Some(server) = &self.server {
            server.update_policy(policy);
            self.server_error = None;
        }
        cx.notify();
        Ok(())
    }

    /// Start, stop or move the local interface to match the current settings.
    pub fn reconcile_server(&mut self, cx: &mut Context<Self>) {
        if !self.settings.server_enabled {
            self.server = None;
            self.server_error = None;
            self.server_retry_at = None;
            return;
        }
        let policy = self.server_policy();
        let desired_port = self.settings.server_port;
        let desired_lan = self.settings.server_lan;
        if let Some(server) = &self.server
            && server.port() == desired_port
            && server.lan() == desired_lan
        {
            server.update_policy(policy);
            self.server_error = None;
            return;
        }
        self.server = None;
        match crate::server::start(desired_port, policy) {
            Ok(server) => {
                self.server = Some(server);
                self.server_error = None;
                self.server_retry_at = None;
            }
            Err(message) => {
                self.server_error = Some(message.clone());
                self.server_retry_at = Some(Instant::now());
                self.set_toast(format!("开放服务没有启动：{message}"), cx);
            }
        }
    }

    /// How often to try the local interface again after a failed start.
    const SERVER_RETRY_INTERVAL: Duration = Duration::from_secs(30);

    /// Try to bind the local interface again after it failed at launch. The port is often
    /// held by another program that goes away later; without this the API stayed dead
    /// until the next restart. Silent on purpose — the settings page already says so.
    pub fn retry_server(&mut self, cx: &mut Context<Self>) {
        if self.server.is_some() || !self.settings.server_enabled {
            return;
        }
        let Some(last) = self.server_retry_at else {
            return;
        };
        if last.elapsed() < Self::SERVER_RETRY_INTERVAL {
            return;
        }
        self.server_retry_at = Some(Instant::now());
        if let Ok(server) = crate::server::start(self.settings.server_port, self.server_policy()) {
            self.server = Some(server);
            self.server_error = None;
            self.server_retry_at = None;
            cx.notify();
        }
    }

    /// One tick of the background loop: both the clipboard and the local interface want
    /// checking on the same cadence.
    pub fn poll_tick(&mut self, cx: &mut Context<Self>) {
        self.retry_server(cx);
        self.poll_clipboard(cx);
    }

    pub fn cancel_selection_reads(&mut self) {
        self.selection_reads.interrupt();
        self.selection_warm = None;
    }

    /// Bind both reads to the application that owned the release. A full panel may
    /// still be losing focus, in which case the short retry can pick up the selection.
    pub(crate) fn selection_released(
        &mut self,
        drag: Option<AxRect>,
        cx: &mut Context<Self>,
    ) -> Option<SelectionRequest> {
        let pid = crate::platform::app::frontmost_pid()?;
        if pid == crate::platform::app::self_pid() || crate::platform::app::foreground_is_shell() {
            return None;
        }
        self.dismiss_action_bar(cx);
        let request = self
            .selection_reads
            .request(pid, drag, self.panel_generation);
        self.read_selection_snapshot(request, cx);
        Some(request)
    }

    /// One more look shortly after a release: a double click often settles its selection
    /// just after the button comes up.
    pub(crate) fn selection_retry(&mut self, request: SelectionRequest, cx: &mut Context<Self>) {
        if self.panel_mode == PanelMode::Hidden && self.selection_warm.is_none() {
            self.read_selection_snapshot(request, cx);
        }
    }

    /// While the bar is up, look at its application again so it goes away when the
    /// selection does. The bar does not follow a selection that moves.
    pub fn selection_check(&mut self, cx: &mut Context<Self>) {
        if !self.settings.selection_bar || self.panel_mode != PanelMode::Bar {
            self.dismiss_action_bar(cx);
            return;
        }
        let Some(pid) = self.bar_selection.as_ref().map(|bar| bar.pid) else {
            return;
        };
        if crate::platform::keys::secure_input_enabled()
            || crate::platform::app::frontmost_pid() != Some(pid)
        {
            self.dismiss_action_bar(cx);
            return;
        }
        // A liveness check must never displace a waiting mouse release.
        if !self.selection_reads.reading {
            let request = self
                .selection_reads
                .request(pid, None, self.panel_generation);
            self.read_selection_snapshot(request, cx);
        }
    }

    pub fn pointer_over_panel(&self) -> bool {
        self.panel_ns_view
            .is_some_and(crate::platform::window::pointer_over_panel)
    }

    /// Whether a selection may be read right now. The full panel, screen capture, the
    /// original-place overlay and 「改进并替换」 all own the screen while they run.
    fn selection_reading_allowed(&self) -> bool {
        self.settings.selection_bar
            && self.panel_mode != PanelMode::Full
            && !self.capture_running
            && !self.layer_visible
            && self.improvement.is_none()
    }

    fn selection_request_current(&self, request: SelectionRequest) -> bool {
        self.selection_reading_allowed()
            && self.selection_reads.current(
                request,
                crate::platform::app::frontmost_pid(),
                self.panel_generation,
            )
            && !crate::platform::app::foreground_is_shell()
            && crate::platform::permissions::accessibility_trusted()
            && !crate::platform::keys::secure_input_enabled()
    }

    fn read_selection_snapshot(&mut self, request: SelectionRequest, cx: &mut Context<Self>) {
        if !self.selection_request_current(request) || !self.selection_reads.begin(request) {
            return;
        }
        let (sender, receiver) = async_channel::bounded::<SelectionRead>(1);
        std::thread::spawn(move || {
            let read = selection_read(request.pid, request.drag);
            let _ = sender.send_blocking(read);
        });
        let mode = self.panel_mode;
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let read = receiver.recv().await;
            let _ = this.update(cx, |state, cx| {
                let queued = state.selection_reads.finish();
                if let Ok(read) = read
                    && mode == state.panel_mode
                    && state.selection_request_current(request)
                {
                    state.apply_selection(request, read, cx);
                }
                if let Some(next) = queued {
                    state.selection_retry(next, cx);
                }
            });
        })
        .detach();
    }

    fn apply_selection(
        &mut self,
        request: SelectionRequest,
        read: SelectionRead,
        cx: &mut Context<Self>,
    ) {
        let SelectionRequest { pid, drag, .. } = request;
        let SelectionRead { snapshot, pending } = read;
        let text = snapshot
            .as_ref()
            .map(|snapshot| snapshot.text.trim().to_string())
            .filter(|text| !text.is_empty() && text.chars().count() <= 8_000);
        let Some(text) = text else {
            if pending && self.schedule_selection_warm(request, cx) {
                return;
            }
            self.selection_warm = None;
            self.dismiss_action_bar(cx);
            return;
        };
        self.selection_warm = None;
        // A chip may have promoted the bar to the full panel while this read was in
        // flight; the panel owns the screen now.
        if self.panel_mode == PanelMode::Full || !self.settings.selection_bar {
            return;
        }
        #[cfg(target_os = "macos")]
        if drag.is_none()
            && self
                .bar_selection
                .as_ref()
                .is_some_and(|bar| bar.pid == pid && bar.flat_text.as_ref() == Some(&text))
        {
            return;
        }
        let anchor = snapshot
            .as_ref()
            .and_then(|s| s.rect)
            .or_else(pointer_anchor);
        // A periodic check only tests liveness. A new drag may select the
        // very same words at another place in the document.
        if self.bar_selection.as_ref().is_some_and(|bar| {
            bar.pid == pid && bar.text == text && (drag.is_none() || bar.anchor == anchor)
        }) {
            return;
        }
        self.show_action_bar(
            BarSelection {
                pid,
                text,
                anchor,
                #[cfg(target_os = "macos")]
                flat_text: snapshot.and_then(|s| s.flat_text),
            },
            cx,
        );
    }

    /// Wait out a browser that is still enabling accessibility, as happens on the first
    /// selection after Chromium starts. The wait only follows a mouse gesture, gives up
    /// when the user leaves that application, and polls off the UI thread.
    fn schedule_selection_warm(
        &mut self,
        request: SelectionRequest,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.panel_mode != PanelMode::Hidden
            || request.drag.is_none()
            || !self.selection_reading_allowed()
        {
            return false;
        }
        let now = Instant::now();
        let warm = match self.selection_warm {
            Some(warm) if warm.request == request => warm,
            _ => SelectionWarm {
                request,
                until: now + SELECTION_WARM_WINDOW,
            },
        };
        if now >= warm.until {
            return false;
        }
        let serial = request.serial;
        self.selection_warm = Some(warm);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(SELECTION_WARM_POLL).await;
            let _ = this.update(cx, |state, cx| state.selection_warm_tick(serial, cx));
        })
        .detach();
        true
    }

    fn selection_warm_tick(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(warm) = self.selection_warm else {
            return;
        };
        if warm.request.serial != serial {
            return;
        }
        if self.panel_mode != PanelMode::Hidden
            || !self.selection_request_current(warm.request)
            || Instant::now() >= warm.until
        {
            self.selection_warm = None;
            return;
        }
        self.read_selection_snapshot(warm.request, cx);
    }

    /// Read the result with the selected speech service.
    pub fn speak_result(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self
            .result
            .as_ref()
            .filter(|result| result.is_copyable())
            .map(|result| result.text.clone())
        else {
            return;
        };
        self.speak_text(text, cx);
    }

    /// Read `text` with the selected speech service. The action bar hands it the selection,
    /// which was never translated; the panel hands it the result. A failure has nowhere to
    /// show while the panel is going away, so it goes to the toast.
    pub fn speak_text(&mut self, text: String, cx: &mut Context<Self>) {
        let receiver = self.start_speech(text, &self.settings.tts_service);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            if let Ok(Err(message)) = receiver.recv().await {
                let _ = this.update(cx, |state, cx| state.set_toast(message, cx));
            }
        })
        .detach();
    }

    /// Start reading `text` and hand back the outcome, so a caller that is still on screen
    /// can say why nothing was heard.
    pub fn start_speech(
        &self,
        text: String,
        service: &str,
    ) -> async_channel::Receiver<Result<(), String>> {
        let (sender, receiver) = async_channel::bounded(1);
        let Some(definition) = service::definition(ServiceKind::Tts, service) else {
            let _ = sender.try_send(Err("请在设置中选择朗读服务。".into()));
            return receiver;
        };
        let entry = self.settings.service_entry(ServiceKind::Tts, definition.id);
        let secrets = self.service_secrets.clone();
        let (mine, foreign) = self.settings.request_languages();
        std::thread::spawn(move || {
            let language = tts::speech_language(&text, &mine, &foreign);
            let voice_language = tts::voice_tag(&language);
            let outcome = match tts::synthesize(definition, &entry, &secrets, &text, &language) {
                Ok(None) => crate::platform::speech::speak(&text, &voice_language),
                Ok(Some(speech)) => {
                    crate::platform::speech::play(&speech.audio, &speech.media_type)
                }
                Err(error) => Err(error.explanation()),
            };
            let _ = sender.send_blocking(outcome);
        });
        receiver
    }

    /// Add the source and result to the selected wordbook.
    pub fn collect_result(&mut self, cx: &mut Context<Self>) {
        if self.settings.collection_service.is_empty() {
            return;
        }
        let Some((source, target)) = self
            .result
            .as_ref()
            .filter(|result| result.is_copyable())
            .map(|result| (result.source.clone(), result.text.clone()))
        else {
            return;
        };
        let settings = self.settings.clone();
        let Some(definition) =
            service::definition(ServiceKind::Collection, &settings.collection_service)
        else {
            return;
        };
        let entry = settings.service_entry(ServiceKind::Collection, definition.id);
        let secrets = self.service_secrets.clone();
        let (sender, receiver) = async_channel::bounded::<Result<String, String>>(1);
        std::thread::spawn(move || {
            let outcome = collection::collect(definition, &entry, &secrets, &source, &target)
                .map_err(|error| error.explanation());
            let _ = sender.send_blocking(outcome);
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            if let Ok(outcome) = receiver.recv().await {
                let _ = this.update(cx, |state, cx| match outcome {
                    Ok(note) => state.set_toast(note, cx),
                    Err(message) => state.set_toast(message, cx),
                });
            }
        })
        .detach();
    }

    /// Watch the clipboard. The panel only opens for content that appeared while no panel
    /// was showing, and never for a copy RiboTran made itself.
    pub fn poll_clipboard(&mut self, cx: &mut Context<Self>) {
        let count = crate::platform::pasteboard::change_count();
        if count == self.clipboard_seen {
            return;
        }
        self.clipboard_seen = count;
        if !self.settings.clipboard_monitor
            || self.panel_mode != PanelMode::Hidden
            || self.capture_running
            || crate::platform::app::is_frontmost()
        {
            return;
        }
        let Some(text) = crate::platform::pasteboard::read_text() else {
            return;
        };
        let text = text.trim().to_string();
        if text.is_empty() || text.chars().count() > 8_000 {
            return;
        }
        if self.is_clipboard_echo(&text) {
            return;
        }
        self.translate_in_panel(text, cx);
    }

    /// Show the panel with `text` and translate it; used by the clipboard watcher and the
    /// local interface.
    pub fn translate_in_panel(&mut self, text: String, cx: &mut Context<Self>) {
        self.pending_source = Some(text);
        self.pending_submit = true;
        self.active_action = TRANSLATE_ID.to_string();
        self.show_panel(false, cx);
    }

    /// Assistant settings are independent of the active translator.
    pub fn open_writing_settings(&mut self, cx: &mut Context<Self>) {
        crate::settings::request_tab("actions");
        self.open_settings(cx);
    }

    /// Open Settings on the 翻译 tab.
    pub fn open_settings_services(&mut self, cx: &mut Context<Self>) {
        crate::settings::request_tab("services");
        self.open_settings(cx);
    }

    /// The tray's 「显示 RiboTran」. Clicking the menu leaves this process frontmost, so the
    /// selection, if there is one, lives in the application the user came from — the same
    /// source the 划词翻译 entry reads. Without a selection the panel opens as it was.
    pub fn show_panel_from_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_selection_pid = crate::platform::app::frontmost_application()
            .filter(|application| !application.is_self())
            .map(|application| application.pid)
            .or_else(crate::services::previous_application);
        self.show_panel(true, cx);
    }

    /// Translate the frontmost application's selection without asking for input: the
    /// menu bar's 划词翻译 entry.
    ///
    /// A menu click leaves the pointer and the focus on the menu, so the selection comes
    /// from the application that was frontmost before it opened.
    pub fn translate_selection(&mut self, cx: &mut Context<Self>) {
        if !crate::platform::permissions::accessibility_trusted() {
            crate::platform::permissions::request_accessibility();
            self.set_toast("请先在系统设置里授权辅助功能".to_string(), cx);
            self.show_panel(false, cx);
            return;
        }
        let pid = crate::platform::app::frontmost_application()
            .filter(|application| !application.is_self())
            .map(|application| application.pid)
            .or_else(crate::services::previous_application);
        let selected = pid.and_then(|pid| {
            if crate::platform::keys::secure_input_enabled() {
                return None;
            }
            crate::platform::ax::selection_snapshot(pid)
                .map(|snapshot| snapshot.text)
                .or_else(|| match crate::platform::ax::read_selection(pid) {
                    crate::platform::ax::SelectionAnswer::Selection(text) => Some(text),
                    _ => None,
                })
        });
        let Some(selected) = selected else {
            self.set_toast("请先选中要翻译的文字".to_string(), cx);
            self.show_panel(false, cx);
            return;
        };
        self.translate_in_panel(selected, cx);
    }

    pub fn reload_config(&mut self, cx: &mut Context<Self>) {
        if self.credentials != CredentialAccess::Pending && self.refresh_config(cx) == Some(true) {
            self.read_credentials(false, cx);
        }
    }

    /// Returns whether the settings changed, or None if the file is unreadable.
    fn refresh_config(&mut self, cx: &mut Context<Self>) -> Option<bool> {
        let settings = self.store.load().ok()?;
        let shortcuts_changed = settings.shortcut != self.settings.shortcut
            || settings.capture_shortcut != self.settings.capture_shortcut
            || settings.layer_shortcut != self.settings.layer_shortcut
            || settings.improvement_shortcut != self.settings.improvement_shortcut;
        let changed = settings != self.settings;
        // A check run from the command line writes its own file; pick it up even when the
        // settings themselves did not change.
        let record = self.store.load_check_record();
        let record_changed = record != self.check_record;
        if record_changed {
            self.check_record = record;
            cx.notify();
        }
        if changed {
            self.settings = settings;
            self.credentials = CredentialAccess::Pending;
            self.credential_issues = CredentialIssues::default();
            self.api_key.clear();
            self.server_token.clear();
            self.service_secrets.clear();
            if !self.settings.selection_bar {
                self.dismiss_action_bar(cx);
            }
            if !self.settings.server_enabled || !self.settings.server_auth_required {
                self.reconcile_server(cx);
            }
            if shortcuts_changed {
                crate::services::reregister_hotkeys(&self.settings);
            }
            if self
                .settings
                .actions
                .iter()
                .all(|action| action.id != self.active_action)
            {
                self.active_action = self
                    .settings
                    .panel_default_action()
                    .map(|action| action.id.clone())
                    .unwrap_or_default();
            }
            self.config_revision += 1;
            cx.notify();
        }
        Some(changed)
    }

    pub fn run_check(&mut self, cx: &mut Context<Self>) {
        if self.check_running {
            return;
        }
        self.check_running = true;
        cx.notify();
        let settings = self.settings.clone();
        let api_key = self.api_key.clone();
        let (sender, receiver) = async_channel::bounded::<CheckRecord>(1);
        std::thread::spawn(move || {
            let report = provider::check(&settings, &api_key);
            let record = CheckRecord {
                fingerprint: settings.model_service_fingerprint(&api_key),
                ok: report.ok,
                checked_at: now_string(),
                reason: report.error.as_ref().map(|error| error.reason()),
            };
            let _ = sender.send_blocking(record);
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            if let Ok(record) = receiver.recv().await {
                let _ = this.update(cx, |state, cx| {
                    state.check_running = false;
                    state.check_record = Some(record.clone());
                    let _ = state.store.save_check_record(&record);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn current_fingerprint(&self) -> String {
        self.settings.model_service_fingerprint(&self.api_key)
    }

    pub fn check_applies(&self) -> Option<&CheckRecord> {
        let record = self.check_record.as_ref()?;
        if record.fingerprint == self.current_fingerprint() {
            Some(record)
        } else {
            None
        }
    }

    #[cfg(target_os = "macos")]
    pub fn resize_selection_panel(
        &self,
        view: *mut std::ffi::c_void,
        height: f32,
        cx: &gpui::App,
    ) -> bool {
        let Some(layout) = self
            .selection_panel
            .filter(|_| self.panel_mode == PanelMode::Full)
        else {
            return false;
        };
        if let Some(resize) = layout.resize(view, height as f64) {
            cx.foreground_executor()
                .spawn(async move { resize() })
                .detach();
        }
        true
    }

    pub fn hide_panel(&mut self, cx: &mut Context<Self>) {
        if self.copy_menu_open {
            self.close_copy_menu(cx);
            return;
        }
        if let Some(view) = self.panel_ns_view {
            crate::native_window::hide_panel(view);
        }
        self.panel_mode = PanelMode::Hidden;
        self.resume_panel = None;
        #[cfg(target_os = "macos")]
        {
            self.selection_panel = None;
        }
        self.bar_selection = None;
        cx.notify();
    }

    /// The action bar appeared next to `selection`. It shows passively — no keyboard, no
    /// activation — so the document underneath keeps the focus and the first click still
    /// reaches the chip the user picks.
    pub fn show_action_bar(&mut self, selection: BarSelection, cx: &mut Context<Self>) {
        let Some(_ns_view) = self.panel_ns_view else {
            return;
        };
        self.prewarm_local_translation();
        let width = crate::panel::PanelView::bar_width_for(&self.settings.actions);
        let anchor = selection.anchor;
        self.bar_selection = Some(selection);
        self.panel_mode = PanelMode::Bar;
        self.panel_generation += 1;
        #[cfg(target_os = "windows")]
        place_window(
            _ns_view,
            anchor,
            width as f64,
            crate::theme::BAR_HEIGHT as f64,
        );
        if let Some(panel_handle) = self.panel_handle {
            let _ = panel_handle.update(cx, |_, window, _| {
                window.resize(size(px(width), px(crate::theme::BAR_HEIGHT)));
            });
        }
        // GPUI queues setContentSize on macOS. Order the bar in after that
        // resize so it never flashes at the previous result's full size.
        #[cfg(target_os = "macos")]
        {
            let generation = self.panel_generation;
            cx.spawn(async move |this, cx| {
                let Ok(Some(view)) = this.update(cx, |state, _| {
                    state.panel_ns_view.filter(|_| {
                        same_action_bar(state.panel_mode, state.panel_generation, generation)
                    })
                }) else {
                    return;
                };
                // AppKit can synchronously call GPUI's resize handler when
                // the backing scale changes. Release the state borrow first.
                place_window(view, anchor, width as f64, crate::theme::BAR_HEIGHT as f64);
                crate::platform::window::show_panel_passive(view);
            })
            .detach();
        }
        #[cfg(target_os = "windows")]
        let _ = crate::platform::window::show_panel_passive(_ns_view);
        cx.notify();
    }

    pub fn dismiss_action_bar(&mut self, cx: &mut Context<Self>) {
        if self.panel_mode == PanelMode::Bar {
            self.hide_panel(cx);
        }
    }

    /// A chip in the action bar was pressed: open the full panel at the bar's place and run
    /// that action on the text the bar was standing next to.
    pub fn choose_action_from_bar(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(selection) = self.bar_selection.take() else {
            return;
        };
        self.panel_anchor = selection.anchor;
        self.active_action = id;
        self.pending_source = Some(selection.text);
        self.pending_submit = true;
        self.show_panel(false, cx);
    }

    pub fn copy_bar_selection(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.bar_selection.as_ref().map(|bar| bar.text.clone()) else {
            return;
        };
        if self.panel_mode != PanelMode::Bar {
            return;
        }
        self.copy_text(text, cx);
        // The copy was the answer; leave the confirmation up long enough to be read, then
        // get out of the way.
        let generation = self.panel_generation;
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(Duration::from_millis(800)).await;
            let _ = this.update(cx, |state, cx| {
                if same_action_bar(state.panel_mode, state.panel_generation, generation) {
                    state.dismiss_action_bar(cx);
                }
            });
        })
        .detach();
    }

    pub fn speak_bar_selection(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.bar_selection.as_ref().map(|bar| bar.text.clone()) else {
            return;
        };
        if self.panel_mode != PanelMode::Bar {
            return;
        }
        self.speak_text(text, cx);
        self.dismiss_action_bar(cx);
    }

    pub fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        match self.panel_mode {
            PanelMode::Bar => {
                // The bar is already a panel-sized decision the user is looking at; the
                // shortcut finishes it with the default action rather than taking it away.
                let action = self
                    .settings
                    .panel_default_action()
                    .map(|action| action.id.clone())
                    .unwrap_or_else(|| TRANSLATE_ID.to_string());
                self.choose_action_from_bar(action, cx);
            }
            PanelMode::Full => self.hide_panel(cx),
            PanelMode::Hidden => self.show_panel(true, cx),
        }
    }

    pub fn show_panel(&mut self, import_selection: bool, cx: &mut Context<Self>) {
        let menu_pid = self.menu_selection_pid.take();
        if self.capture_running {
            return;
        }
        let Some(panel) = self.panel.clone() else {
            return;
        };
        if self.improvement.is_some() {
            if let Some(cancel) = &self.request_cancel {
                cancel.store(true, Ordering::Relaxed);
            }
            self.improvement = None;
        }
        let pending_source = self.pending_source.take();
        let pending_submit = std::mem::take(&mut self.pending_submit);
        let Some(ns_view) = self.panel_ns_view else {
            return;
        };
        let Some(panel_handle) = self.panel_handle else {
            return;
        };

        let mut selection = None;
        let mut anchor = self.panel_anchor.take();
        if import_selection
            && crate::platform::permissions::accessibility_trusted()
            && !crate::platform::keys::secure_input_enabled()
        {
            let pid = crate::platform::app::frontmost_application()
                .filter(|application| !application.is_self())
                .map(|application| application.pid)
                .or(menu_pid);
            if let Some(pid) = pid {
                (selection, anchor) =
                    panel_selection(crate::platform::ax::selection_snapshot(pid), || {
                        read_selection(&pid)
                    });
                // Text without a place of its own opens beside the pointer, which is
                // where the selection was made, rather than at the panel's default spot.
                if anchor.is_none() && selection.is_some() {
                    anchor = pointer_anchor();
                }
            }
        }

        if !pending_submit {
            self.active_action = self
                .settings
                .panel_default_action()
                .map(|action| action.id.clone())
                .unwrap_or_else(|| TRANSLATE_ID.to_string());
        }
        let auto_translate =
            self.active_action == TRANSLATE_ID && !self.settings.parallel_translation;
        let from_selection = selection.is_some();
        let submit_selection = from_selection
            && (auto_translate
                || selection != self.last_imported_selection
                || panel
                    .read_with(cx, |panel, _| panel.has_overrides())
                    .unwrap_or(false));
        self.last_imported_selection = selection.clone();
        let imported = selection.or(pending_source);
        // Assign the new panel generation before submitting. A pending Keychain
        // request can then resume only in the panel that initiated it.
        self.panel_generation += 1;
        let generation = self.panel_generation;
        self.resume_panel = None;
        // Start I/O before placing the native window. Manual submissions from
        // the editor always run again, including the explicit 重新翻译 action.
        if (pending_submit || submit_selection)
            && let Some(text) = &imported
        {
            let reuse = auto_translate
                && self.credentials == CredentialAccess::Ready
                && self.result.as_ref().is_some_and(|result| {
                    result.reusable_translation(text, &self.settings, &self.api_key)
                });
            if !reuse {
                self.submit(
                    text.clone(),
                    self.active_action.clone(),
                    self.settings.clone(),
                    cx,
                );
            }
        }
        let source_for_height = match &imported {
            Some(text) => Cow::Borrowed(text.as_str()),
            None => Cow::Owned(
                panel
                    .read_with(cx, |panel, app| panel.source_text(app))
                    .unwrap_or_default(),
            ),
        };
        if source_for_height.is_empty() {
            self.prewarm_local_translation();
        }
        // The panel is as wide as its source asks for, but never so narrow that the action
        // chips and the run control collide.
        let min_width = crate::panel::PanelView::min_width_for(&self.settings.actions);
        self.panel_width = crate::panel::PanelView::width_for(&source_for_height)
            .max(min_width)
            .min(crate::theme::PANEL_WIDTH);
        #[cfg(target_os = "macos")]
        {
            self.selection_panel = anchor.filter(|_| pending_submit).and_then(|a| {
                crate::native_window::SelectionPanel::new(
                    a,
                    self.panel_width as f64,
                    min_width as f64,
                )
            });
            if let Some(layout) = self.selection_panel {
                self.panel_width = layout.width as f32;
            }
        }
        self.panel_mode = PanelMode::Full;
        let result_text = self.result.as_ref().map(ResultRecord::height_text);
        let alternatives = self
            .result
            .as_ref()
            .map_or(0, |result| result.visible_answers(false).count());
        // Keep the source visible during authorization, including after denial.
        let folded = (from_selection || pending_submit)
            && self.credentials != CredentialAccess::Pending
            && !source_for_height.trim().is_empty()
            && self.result.is_some();
        let height = if folded {
            crate::panel::PanelView::folded_height_for(
                result_text.as_deref(),
                alternatives,
                self.panel_width,
            )
        } else {
            crate::panel::PanelView::height_for(
                &source_for_height,
                result_text.as_deref(),
                alternatives,
                false,
                self.panel_width,
            )
        };
        #[cfg(target_os = "macos")]
        let anchored = self.resize_selection_panel(ns_view, height, cx);
        #[cfg(target_os = "windows")]
        let anchored = false;
        if !anchored {
            place_window(ns_view, anchor, self.panel_width as f64, height as f64);
            // The size goes through the window rather than the screen: the platform resize
            // keeps the corner the placement just chose, and GPUI learns the new size, so the
            // first frame is already the whole panel.
            let _ = panel_handle.update(cx, |_, window, _| {
                window.resize(size(px(self.panel_width), px(height)));
            });
        }
        let _ = crate::platform::window::show_panel(ns_view);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(Duration::from_millis(300)).await;
            loop {
                let keep_going = this
                    .update(cx, |state, cx| {
                        if state.panel_mode != PanelMode::Full
                            || state.panel_generation != generation
                        {
                            return false;
                        }
                        #[cfg(target_os = "macos")]
                        if let Some(layout) = state.selection_panel.as_mut()
                            && layout.refresh(ns_view)
                        {
                            state.panel_width = layout.width as f32;
                            cx.notify();
                        }
                        if !crate::platform::window::is_panel_key(ns_view) {
                            state.hide_panel(cx);
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
                Timer::after(Duration::from_millis(150)).await;
            }
        })
        .detach();
        cx.defer(move |cx| {
            let focus = panel
                .read_with(cx, |panel, app| panel.editor_focus_handle(app))
                .ok();
            let _ = panel.update(cx, |panel, cx| {
                if let Some(text) = imported {
                    panel.set_source(text, cx);
                }
                panel.prepare_panel(folded);
            });
            if let Some(focus) = &focus {
                let _ = panel_handle.update(cx, |_, window, _| {
                    window.focus(focus);
                });
            }
        });
        cx.notify();
    }

    pub fn layer_translate(&mut self, whole_window: bool, cx: &mut Context<Self>) {
        self.layer_translate_for(whole_window, None, cx);
    }

    /// `application` names the window to translate when the pointer cannot: a menu click
    /// leaves the pointer on the menu and this process's own tray window in front.
    pub fn layer_translate_for(
        &mut self,
        whole_window: bool,
        application: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        let target = application.filter(|pid| *pid != crate::platform::app::self_pid());
        // A request in flight already shows its own placeholder, so a second press cancels
        // it rather than being read as "hide the result".
        if self.layer_loading {
            if let Some(cancel) = self.layer_cancel.take() {
                cancel.store(true, Ordering::Relaxed);
            }
            self.layer_loading = false;
            self.layer_generation += 1;
            self.layer_notice("已取消".into(), cx);
            return;
        }
        if self.layer_visible {
            let current = target.or_else(|| {
                crate::platform::app::frontmost_application().map(|application| application.pid)
            });
            let same_app = self
                .layer_source_pid
                .is_some_and(|pid| current == Some(pid));
            self.hide_layer(cx);
            if same_app {
                return;
            }
        }
        if !crate::platform::permissions::accessibility_trusted() {
            crate::platform::permissions::request_accessibility();
            self.set_toast("请先授权辅助功能".to_string(), cx);
            self.show_panel(false, cx);
            return;
        }
        let pid = match target {
            Some(pid) => pid,
            None => {
                let Some(application) = crate::platform::app::frontmost_application() else {
                    return;
                };
                if application.is_self() {
                    return;
                }
                application.pid
            }
        };
        self.hide_panel(cx);
        let mouse = crate::platform::window::mouse_location_ax().unwrap_or((0.0, 0.0));
        let settings = self.settings.clone();
        let api_key = self.api_key.clone();
        let secrets = self.service_secrets.clone();
        let (my_language, foreign_language) = settings.request_languages();
        let cancel = Arc::new(AtomicBool::new(false));
        self.layer_cancel = Some(cancel.clone());
        self.layer_loading = true;
        self.layer_generation += 1;
        let generation = self.layer_generation;
        self.layer_source_pid = Some(pid);
        let (sender, receiver) = async_channel::unbounded::<LayerOutcome>();

        std::thread::spawn(move || {
            let outcome = translate_layer(
                &LayerJob {
                    pid,
                    mouse,
                    whole_window,
                    secrets,
                    settings,
                    api_key,
                    my_language,
                    foreign_language,
                },
                &cancel,
                &|update| {
                    let _ = sender.send_blocking(update);
                },
            );
            let _ = sender.send_blocking(outcome);
        });
        cx.spawn(async move |this, cx| {
            while let Ok(outcome) = receiver.recv().await {
                let still_waiting =
                    matches!(outcome, LayerOutcome::Open { .. } | LayerOutcome::Batch(_));
                let alive = this.update(cx, |state, cx| {
                    if state.layer_generation != generation {
                        return false;
                    }
                    state.layer_loading = still_waiting;
                    state.handle_layer(outcome, cx);
                    still_waiting
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn handle_layer(&mut self, outcome: LayerOutcome, cx: &mut Context<Self>) {
        match outcome {
            LayerOutcome::Open { window, blocks } => {
                let (Some(view), Some(ns_view)) = (self.layer_view.clone(), self.layer_ns_view)
                else {
                    return;
                };
                let (x, y, width, height) = crate::native_window::overlay_frame_for_ax(window);
                crate::platform::window::set_overlay_frame(ns_view, x, y, width, height);
                view.update(cx, |view, cx| view.set_blocks(blocks, cx));
                crate::platform::window::show_overlay(ns_view);
                self.layer_visible = true;
                cx.notify();
            }
            LayerOutcome::Batch(blocks) => {
                if let Some(view) = &self.layer_view {
                    view.update(cx, |view, cx| view.append_translations(blocks, cx));
                }
            }
            LayerOutcome::Done => {}
            LayerOutcome::Empty => self.layer_notice("这一块没有可翻译的文字".into(), cx),
            LayerOutcome::Failed(message) => self.layer_notice(message, cx),
        }
    }

    // The panel is hidden during in-place translation. Keep focus in the source editor.
    fn layer_notice(&mut self, message: String, cx: &mut Context<Self>) {
        use crate::platform::window;
        self.hide_layer(cx);
        let (Some(view), Some(handle), Some(screen)) = (
            self.layer_view.clone(),
            self.layer_ns_view,
            window::screen_at_mouse(),
        ) else {
            return;
        };
        let scale = if cfg!(target_os = "windows") {
            screen.scale
        } else {
            1.0
        };
        let width = ((message.chars().count() as f64 * 14.0 + 66.0).clamp(138.0, 440.0) * scale)
            .min(screen.width);
        let height = if message.chars().count() > 28 {
            86.0
        } else {
            44.0
        } * scale;
        let x = screen.x + (screen.width - width) / 2.;
        let y = if cfg!(target_os = "macos") {
            screen.y + screen.height - height - 28.0 * scale
        } else {
            screen.y + 28.0 * scale
        };
        window::set_overlay_frame(handle, x, y, width, height);
        view.update(cx, |v, cx| {
            v.set_notice(message, (width / scale) as f32, (height / scale) as f32, cx)
        });
        window::show_overlay(handle);
        let generation = self.layer_generation;
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            Timer::after(Duration::from_millis(2200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.layer_generation == generation && !this.layer_visible {
                    this.hide_layer(cx);
                }
            });
        })
        .detach();
    }

    pub fn layer_preview(&mut self, cx: &mut Context<Self>) {
        let window = crate::platform::ax::AxRect {
            x: 180.0,
            y: 140.0,
            width: 900.0,
            height: 480.0,
        };
        let blocks = vec![
            LayerBlock {
                x: 24.0,
                y: 24.0,
                width: 520.0,
                height: 52.0,
                text: "新的存储引擎把每一次写入都记在只追加的日志里。".to_string(),
                font_size: 16.0,
                pending: false,
            },
            LayerBlock {
                x: 24.0,
                y: 96.0,
                width: 640.0,
                height: 74.0,
                text: "This paragraph has been translated in place, on paper, above the application that owns it.".to_string(),
                font_size: 15.0,
                pending: false,
            },
        ];
        self.handle_layer(LayerOutcome::Open { window, blocks }, cx);
    }

    pub fn hide_layer(&mut self, cx: &mut Context<Self>) {
        if let Some(ns_view) = self.layer_ns_view {
            crate::platform::window::hide_overlay(ns_view);
        }
        if let Some(view) = &self.layer_view {
            view.update(cx, |view, cx| view.clear(cx));
        }
        self.layer_visible = false;
        self.layer_source_pid = None;
        cx.notify();
    }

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
            translations: Vec::new(),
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
            run_document_job(path, settings, api_key, secrets, cancel, sender);
        });
        cx.spawn(async move |this, cx| {
            while let Ok(outcome) = receiver.recv().await {
                let last = matches!(
                    outcome,
                    DocumentOutcome::Done | DocumentOutcome::Stopped | DocumentOutcome::Failed(_)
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
                session.translations = vec![None; document.blocks.len()];
                session.target = target;
                session.total = total;
                session.document = Some(document);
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
                for (id, value) in ids.into_iter().zip(values) {
                    if let Some(slot) = session.translations.get_mut(id) {
                        session.done += usize::from(slot.replace(value).is_none());
                    }
                }
            }
            DocumentOutcome::Done => {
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
            cancel.store(true, Ordering::Relaxed);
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
        let result = document.save(&session.translations, &path);
        session.note = Some(match result {
            Ok(()) => format!(
                "已保存 · {}",
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("译文")
            ),
            Err(error) => error.to_string(),
        });
        session.version += 1;
        cx.notify();
    }

    pub fn capture_text(&mut self, cx: &mut Context<Self>) {
        if self.capture_running {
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
        self.hide_panel(cx);
        if self.layer_visible {
            self.hide_layer(cx);
        }
        self.capture_running = true;
        self.prewarm_local_translation();
        self.stop(cx);
        self.improvement = None;

        let (sender, receiver) = async_channel::bounded::<CaptureOutcome>(1);
        let settings = self.settings.clone();
        let secrets = self.service_secrets.clone();
        std::thread::spawn(move || {
            let outcome = match test_file {
                Some(path) => recognize_capture(&path, &settings, &secrets),
                None => match crate::platform::capture::capture_interactively() {
                    Ok(path) => {
                        let outcome = recognize_capture(&path, &settings, &secrets);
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
                let _ = this.update(cx, |state, cx| state.handle_capture(outcome, cx));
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
        self.show_panel(false, cx);
        // `show_panel` selects the panel's default action; what a screenshot produced is
        // translated, and the result would read as stale under any other action.
        self.set_active_action(TRANSLATE_ID.to_string(), cx);
        cx.notify();
    }

    /// Show the answer of a service that read and translated the picture in one call: the
    /// text it read becomes the source, its translation the finished result.
    fn show_captured_translation(&mut self, source: String, text: String, cx: &mut Context<Self>) {
        let label = service::definition(ServiceKind::Recognize, &self.settings.recognize_service)
            .map(|definition| definition.name.to_string())
            .unwrap_or_default();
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
            service_label: label,
            text,
            phase: ResultPhase::Completed,
            revision: 0,
            replacement_note: None,
            alternatives: Vec::new(),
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

    fn handle_capture(&mut self, outcome: CaptureOutcome, cx: &mut Context<Self>) {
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
                let label =
                    service::definition(ServiceKind::Recognize, &self.settings.recognize_service)
                        .map(|definition| definition.name.to_string())
                        .unwrap_or_default();
                self.show_empty_capture(label, ResultPhase::ServiceFailed(message), cx);
            }
            CaptureOutcome::Text(recognized) => {
                let text = recognized.text.trim().to_string();
                if let Some(source) = recognized.source {
                    // The service read and translated the picture in one call, so its
                    // answer is already the result; there is nothing left to submit.
                    // It may have translated without reporting any text, which leaves
                    // the source empty but still means the answer is a translation.
                    self.show_captured_translation(source.trim().to_string(), text, cx);
                } else if text.is_empty() {
                    self.show_empty_capture(String::new(), ResultPhase::Unrecognized, cx);
                } else {
                    self.active_action = TRANSLATE_ID.to_string();
                    self.pending_source = Some(text);
                    self.pending_submit = true;
                    self.show_panel(false, cx);
                }
            }
        }
        cx.notify();
    }

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        // `crate::app::open_settings` reads this entity to reuse an existing window.
        // Defer so that read happens after the current update releases its lease.
        cx.defer(crate::app::open_settings);
    }
}

/// Put a window next to the selection it came from, or at the pointer's anchor when there
/// is nothing to sit beside.
fn place_window(
    ns_view: *mut std::ffi::c_void,
    anchor: Option<crate::platform::ax::AxRect>,
    width: f64,
    height: f64,
) {
    match anchor {
        Some(anchor) => {
            let _ = crate::platform::window::position_panel_near(ns_view, anchor, width, height);
        }
        None => {
            let _ = crate::platform::window::position_panel_at_mouse(ns_view, width, height);
        }
    }
}

/// One off-thread probe of `pid`'s selection, including where the bar should sit.
fn selection_read(pid: i32, drag: Option<AxRect>) -> SelectionRead {
    #[cfg(target_os = "macos")]
    match crate::platform::ax::selection_bar_probe(pid, drag.is_some()) {
        crate::platform::ax::SelectionProbe::Pending => SelectionRead {
            snapshot: None,
            pending: true,
        },
        crate::platform::ax::SelectionProbe::Empty => SelectionRead {
            snapshot: None,
            pending: false,
        },
        crate::platform::ax::SelectionProbe::Selected(mut selection) => {
            if let Some(drag) = drag {
                let anchor =
                    crate::platform::window::selection_anchor(selection.rect, drag, || {
                        crate::platform::ax::focused_window_rect(pid)
                    });
                selection.rect = Some(crate::platform::ax::avoid_selection_controls(pid, anchor));
            }
            SelectionRead {
                snapshot: Some(selection),
                pending: false,
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = drag;
        SelectionRead {
            snapshot: crate::platform::ax::selection_snapshot(pid),
            pending: false,
        }
    }
}

/// A one-point rectangle at the pointer. Applications that report their selected text but
/// not where it is — Chromium's content views, most editors — still end the selection
/// under the pointer, so this is the part of the screen the user is looking at. The fixed
/// 80% anchor put the panel and the bar at the bottom edge instead, away from the words.
fn pointer_anchor() -> Option<crate::platform::ax::AxRect> {
    let (x, y) = crate::platform::window::mouse_location_ax()?;
    Some(crate::platform::ax::AxRect {
        x,
        y,
        width: 1.0,
        height: 1.0,
    })
}

fn replacement_matches(before: &str, after: &str, source: &str, replacement: &str) -> bool {
    if before == after
        || source.is_empty()
        || before.len() + replacement.len() != after.len() + source.len()
    {
        return false;
    }
    before.match_indices(source).any(|(offset, _)| {
        after.get(offset..offset + replacement.len()) == Some(replacement)
            && before[..offset] == after[..offset]
            && before[offset + source.len()..] == after[offset + replacement.len()..]
    })
}

// Only the panel that requested work may resume after a slow consent dialog.
fn resume_after_access(
    pending: Option<u64>,
    mode: PanelMode,
    generation: u64,
    ready: bool,
) -> bool {
    ready && mode == PanelMode::Full && pending == Some(generation)
}

// Electron can expose text only through AXSelectedTextMarkerRange. Keep it
// together with its bounds, even if the provider returned a zero-area range.
fn panel_selection(
    snapshot: Option<crate::platform::ax::SelectionSnapshot>,
    fallback: impl FnOnce() -> Option<String>,
) -> (Option<String>, Option<AxRect>) {
    match snapshot {
        Some(snapshot) => (Some(snapshot.text), snapshot.rect),
        None => (fallback(), None),
    }
}

pub(crate) fn read_selection(pid: &i32) -> Option<String> {
    if !crate::platform::permissions::accessibility_trusted()
        || crate::platform::keys::secure_input_enabled()
    {
        return None;
    }
    use crate::platform::ax::SelectionAnswer;
    match crate::platform::ax::read_selection(*pid) {
        SelectionAnswer::Selection(text) => Some(text),
        SelectionAnswer::Withheld => None,
        SelectionAnswer::NothingSelected(element_text) => {
            let copied = crate::platform::pasteboard::copy_selection()?;
            // A line copied by an editor with no selection is the cursor's line, and that
            // line is part of the element's own text; a selection elsewhere is not.
            if element_text
                .as_ref()
                .is_some_and(|element| element.contains(&copied))
            {
                None
            } else {
                Some(copied)
            }
        }
        SelectionAnswer::Unreadable(_) => crate::platform::pasteboard::copy_selection(),
    }
}

pub fn now_string() -> String {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// The result shown when a screenshot leaves no text to work with. It records the translate
/// prompt it belongs to; an empty one would make the panel take a fresh failure for a
/// leftover from older text and hide the title behind 「上次结果 · 待更新」.
fn empty_capture_record(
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
        service_label: label,
        text: String::new(),
        phase,
        revision: 0,
        replacement_note: None,
        alternatives: Vec::new(),
        translation_context: None,
    }
}

/// Read a captured PNG, keeping a failure as an outcome so the caller can tell it apart
/// from a capture that never produced a picture.
fn recognize_capture(
    path: &std::path::Path,
    settings: &Settings,
    secrets: &BTreeMap<(ServiceKind, String, String), String>,
) -> CaptureOutcome {
    let image = match std::fs::read(path) {
        Ok(image) => image,
        Err(_) => return CaptureOutcome::RecognizeFailed("无法读取截图，请重新截图。".into()),
    };
    match crate::api::recognize_image(settings, secrets, &image, None) {
        Ok(result) => CaptureOutcome::Text(result),
        Err(message) => CaptureOutcome::RecognizeFailed(message),
    }
}

/// What the layer thread needs: where to read from, and how to ask the model.
struct LayerJob {
    pid: i32,
    mouse: (f64, f64),
    whole_window: bool,
    secrets: BTreeMap<(ServiceKind, String, String), String>,
    settings: Settings,
    api_key: String,
    my_language: String,
    foreign_language: String,
}

/// The placeholder drawn while the request is in flight: one chip where the paragraph will
/// be replaced, or a single one in the window's corner when the whole window is the target.
fn pending_blocks(
    window: &crate::platform::ax::AxRect,
    blocks: &[crate::platform::ax::AxTextBlock],
    whole_window: bool,
    scale: f64,
) -> Vec<LayerBlock> {
    if whole_window || blocks.is_empty() {
        return vec![LayerBlock {
            x: 12.0,
            y: 10.0,
            width: 96.0,
            height: 24.0,
            text: "翻译中".to_string(),
            font_size: 14.0,
            pending: true,
        }];
    }
    blocks
        .iter()
        .map(|block| LayerBlock {
            x: ((block.rect.x - window.x) / scale) as f32,
            y: ((block.rect.y - window.y) / scale) as f32,
            width: (block.rect.width / scale).max(96.0) as f32,
            height: (block.rect.height / scale).max(24.0) as f32,
            font_size: ((block.rect.height / scale).clamp(12.0, 22.0) as f32 * 0.78).max(12.0),
            text: "翻译中".to_string(),
            pending: true,
        })
        .collect()
}

fn translate_layer(
    job: &LayerJob,
    cancel: &AtomicBool,
    on_update: &dyn Fn(LayerOutcome),
) -> LayerOutcome {
    let (pid, mouse, whole_window) = (job.pid, job.mouse, job.whole_window);
    let (settings, api_key) = (&job.settings, job.api_key.as_str());
    let (my_language, foreign_language) = (job.my_language.as_str(), job.foreign_language.as_str());
    let (window, blocks) = if whole_window {
        let Some(window) = crate::platform::ax::focused_window_rect(pid) else {
            return LayerOutcome::Empty;
        };
        (window, crate::platform::ax::window_text_blocks(pid, 80))
    } else {
        let Some((block, window)) =
            crate::platform::ax::paragraph_context_at_position(pid, mouse.0, mouse.1)
        else {
            return LayerOutcome::Empty;
        };
        (window, vec![block])
    };
    if blocks.is_empty() {
        return LayerOutcome::Empty;
    }
    // The overlay window itself is placed in physical pixels, but GPUI lays its content out
    // in logical ones; the source rectangles are physical, so they have to come down.
    let scale = crate::platform::window::scale_for_screen_rect(
        window.x,
        window.y,
        window.width,
        window.height,
    );
    on_update(LayerOutcome::Open {
        window,
        blocks: pending_blocks(&window, &blocks, whole_window, scale),
    });
    let target = if whole_window {
        my_language.to_string()
    } else if ribotran_core::language::is_my_language(&blocks[0].text, my_language) {
        foreign_language.to_string()
    } else {
        my_language.to_string()
    };
    let texts: Vec<_> = blocks.iter().map(|b| b.text.clone()).collect();
    let request = BatchRequest {
        settings,
        api_key,
        secrets: &job.secrets,
        target: &target,
        cancel,
    };
    let outcome = crate::local_ai::translate_batch(&texts, &request, &mut |start, values| {
        let translated = blocks[start..]
            .iter()
            .zip(values)
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(block, text)| LayerBlock {
                x: ((block.rect.x - window.x) / scale) as f32,
                y: ((block.rect.y - window.y) / scale) as f32,
                width: (block.rect.width / scale).max(48.0) as f32,
                height: (block.rect.height / scale).max(18.0) as f32,
                text,
                font_size: (block.rect.height / scale).clamp(12.0, 22.0) as f32 * 0.78,
                pending: false,
            })
            .collect();
        on_update(LayerOutcome::Batch(translated));
    });
    match outcome {
        Ok(()) => LayerOutcome::Done,
        Err(error) => LayerOutcome::Failed(error.to_string()),
    }
}

/// Read, choose the direction and translate one file. Everything runs off the main
/// thread: a PDF unpacker and a long model reply are both slower than a frame.
fn run_document_job(
    path: PathBuf,
    settings: Settings,
    api_key: String,
    secrets: BTreeMap<(ServiceKind, String, String), String>,
    cancel: Arc<AtomicBool>,
    sender: async_channel::Sender<DocumentOutcome>,
) {
    let document = match Document::open(&path) {
        Ok(document) => document,
        Err(error) => {
            let _ = sender.send_blocking(DocumentOutcome::Failed(error.to_string()));
            return;
        }
    };
    let (my_language, foreign_language) = settings.request_languages();
    let target = document_target(&document, &my_language, &foreign_language);
    let mut ids = Vec::new();
    let mut texts = Vec::new();
    for (index, block) in document.blocks.iter().enumerate() {
        if block.translatable() {
            ids.push(index);
            texts.push(block.text.clone());
        }
    }
    let polish_subtitles = matches!(
        document.format,
        document::Format::Srt | document::Format::Vtt
    ) && Lang::from_name(&target) == Some(Lang::ZhCn)
        && settings.translate_service != MODEL_SERVICE;
    let total = ids.len();
    if sender
        .send_blocking(DocumentOutcome::Opened {
            document,
            target: target.clone(),
            total,
        })
        .is_err()
    {
        return;
    }
    if total == 0 {
        let _ = sender.send_blocking(DocumentOutcome::Done);
        return;
    }
    if Lang::from_name(&target) == Some(Lang::ZhCn) && settings.translate_service != MODEL_SERVICE {
        // Only standalone, per-block services need the missing context.
        for index in (0..texts.len()).rev() {
            if let Cow::Owned(explicit) = terminology::travel_context(&texts, index) {
                texts[index] = explicit;
            }
        }
    }
    let request = BatchRequest {
        settings: &settings,
        api_key: &api_key,
        secrets: &secrets,
        target: &target,
        cancel: &cancel,
    };
    let result = crate::local_ai::translate_batch(&texts, &request, &mut |start, mut values| {
        if polish_subtitles {
            for (source, translated) in texts.iter().skip(start).zip(&mut values) {
                terminology::polish_cue(source, translated);
            }
        }
        let end = (start + values.len()).min(ids.len());
        if let Some(slice) = ids.get(start..end) {
            let _ = sender.send_blocking(DocumentOutcome::Batch {
                ids: slice.to_vec(),
                values,
            });
        }
    });
    let outcome = match result {
        Ok(()) => DocumentOutcome::Done,
        Err(BatchError::Cancelled) => DocumentOutcome::Stopped,
        Err(BatchError::Message(message)) => DocumentOutcome::Failed(message),
    };
    let _ = sender.send_blocking(outcome);
}

/// A document written in the user's own language is translated into the foreign one, the
/// same direction the panel picks; anything else comes into the user's language.
fn document_target(document: &Document, my_language: &str, foreign_language: &str) -> String {
    let sample = document
        .blocks
        .iter()
        .find(|block| block.translatable())
        .map(|block| block.text.as_str())
        .unwrap_or("");
    if language::is_my_language(sample, my_language) {
        foreign_language.to_string()
    } else {
        my_language.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_resumes_only_the_original_open_panel() {
        assert!(resume_after_access(Some(3), PanelMode::Full, 3, true));
        assert!(!resume_after_access(Some(3), PanelMode::Full, 4, true));
        assert!(!resume_after_access(Some(3), PanelMode::Hidden, 3, true));
        assert!(!resume_after_access(Some(3), PanelMode::Bar, 3, true));
        assert!(!resume_after_access(None, PanelMode::Full, 3, true));
        assert!(!resume_after_access(Some(3), PanelMode::Full, 3, false));
    }

    #[test]
    fn marker_only_selection_skips_the_copy_fallback() {
        let snapshot = crate::platform::ax::SelectionSnapshot {
            text: "The train is on time.".into(),
            #[cfg(target_os = "macos")]
            flat_text: None,
            rect: None,
        };
        let (text, anchor) = panel_selection(Some(snapshot), || panic!("unexpected copy"));
        assert_eq!(text.as_deref(), Some("The train is on time."));
        assert_eq!(anchor, None);
        assert_eq!(
            panel_selection(None, || Some("fallback".into())),
            (Some("fallback".into()), None)
        );
    }

    #[test]
    fn slow_selection_keeps_only_the_latest_drag_even_after_its_retry() {
        let mut reads = SelectionReads::default();
        let old = reads.request(10, None, 3);
        assert!(reads.begin(old));

        reads.interrupt();
        let middle = reads.request(10, None, 3);
        assert!(!reads.begin(middle));
        reads.interrupt();
        let drag = AxRect {
            x: -300.,
            y: 30.,
            width: 120.,
            height: 32.,
        };
        let latest = reads.request(10, Some(drag), 3);
        assert!(!reads.begin(latest));
        // The normal short retry also arrives before the first AX call returns.
        assert!(!reads.begin(latest));
        let queued = reads.finish().unwrap();
        assert_eq!(queued, latest);
        assert!(!reads.current(old, Some(10), 3));
        assert!(!reads.current(middle, Some(10), 3));
        assert!(reads.current(queued, Some(10), 3));
        assert!(reads.begin(queued));
        assert_eq!(reads.finish(), None);
    }

    #[test]
    fn selection_results_and_retries_stay_with_the_original_app_and_panel() {
        let mut reads = SelectionReads::default();
        let request = reads.request(10, None, 3);
        assert!(!reads.current(request, Some(11), 3));
        assert!(!reads.current(request, None, 3));
        assert!(!reads.current(request, Some(10), 4));
        assert!(reads.begin(request));
        assert!(!reads.begin(request));
        reads.interrupt();
        assert_eq!(reads.finish(), None);
        assert!(!reads.current(request, Some(10), 3));
    }

    #[test]
    fn delayed_copy_dismissal_belongs_to_the_original_bar() {
        assert!(same_action_bar(PanelMode::Bar, 3, 3));
        assert!(!same_action_bar(PanelMode::Bar, 4, 3));
        assert!(!same_action_bar(PanelMode::Full, 3, 3));
        assert!(!same_action_bar(PanelMode::Hidden, 3, 3));
    }

    #[test]
    fn a_document_in_the_users_language_goes_to_the_foreign_one() {
        let dir = std::env::temp_dir().join(format!("ribotran-target-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mine.txt");
        std::fs::write(&path, "这是一段中文，用来判断翻译方向。").unwrap();
        let document = Document::open(&path).unwrap();
        assert_eq!(document_target(&document, "简体中文", "English"), "English");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_foreign_document_comes_into_the_users_language() {
        let dir =
            std::env::temp_dir().join(format!("ribotran-target-foreign-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("foreign.txt");
        std::fs::write(&path, "This document is in English.").unwrap();
        let document = Document::open(&path).unwrap();
        assert_eq!(
            document_target(&document, "简体中文", "English"),
            "简体中文"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parallel_translation_allows_editing_while_another_service_is_slow() {
        let mut result = empty_capture_record(
            &Settings::default(),
            7,
            "Primary".into(),
            ResultPhase::Streaming,
        );
        result.receive_answer(JobAnswer {
            primary: true,
            label: "Primary".into(),
            outcome: Ok("初译".into()),
        });
        assert!(result.is_copyable());
        result.text = "润色后".into();
        result.receive_answer(JobAnswer {
            primary: false,
            label: "Offline".into(),
            outcome: Err("offline".into()),
        });
        result.receive_answer(JobAnswer {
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
    fn confirms_only_an_actual_selection_change() {
        assert!(replacement_matches(
            "会前 · go go",
            "会前 · go 去",
            "go",
            "去"
        ));
        assert!(!replacement_matches("go", "go", "go", "leave"));
        assert!(!replacement_matches("go a", "go b", "go", "no"));
        assert!(!replacement_matches("go", "go", "go", "go"));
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
            text: "improved".into(),
            phase: ResultPhase::Completed,
            revision: 1,
            replacement_note: Some("已替换 · ⌘Z 撤销".into()),
            alternatives: Vec::new(),
            translation_context: None,
        };
        assert_eq!(result.note().as_deref(), Some("已替换 · ⌘Z 撤销"));
        result.replacement_note = None;
        assert!(result.note().is_none());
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
