//! Application state shared by the panel, Settings and the menu bar.

mod capture;
mod documents;
mod improvement;
mod layer;
mod listener;
pub(crate) mod privacy;
mod selection;
mod translation;

pub use documents::{DocumentLayout, DocumentPhase, DocumentSession};
use improvement::{ImprovementJob, Review};
use layer::LayerState;
pub use selection::BarSelection;
use selection::SelectionReads;
pub(crate) use selection::read_selection;
use translation::ResultRecord;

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

use crate::glossary::PanelTerms;
use crate::layer::LayerView;
use crate::panel::PanelView;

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
    capture_cancel: Option<Arc<AtomicBool>>,
    policy_cancel: Arc<AtomicBool>,
    pub layer_view: Option<gpui::Entity<LayerView>>,
    pub layer_handle: Option<gpui::AnyWindowHandle>,
    pub layer_ns_view: Option<*mut c_void>,
    pub layer_visible: bool,
    layer: LayerState,
    /// The document window's content. `None` until a file is chosen; the window can stay
    /// open with an empty page, so the handle and the content live apart.
    pub document: Option<DocumentSession>,
    pub document_handle: Option<gpui::AnyWindowHandle>,
    document_cancel: Option<Arc<AtomicBool>>,
    pub(crate) document_generation: u64,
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
    pub(crate) review: Option<Review>,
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
            capture_cancel: None,
            policy_cancel: Arc::default(),
            layer_view: None,
            layer_handle: None,
            layer_ns_view: None,
            layer_visible: false,
            layer: LayerState::default(),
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
            review: None,
            request_cancel: None,
            next_result_id: 0,
        };
        // A no-op async read used to replace the listener policy while the
        // first local discovery request was running, cancelling it with 503.
        if keychain::needs_credential_read(&state.settings) {
            state.read_credentials(true, cx);
        } else {
            state.credentials = CredentialAccess::Ready;
        }
        state.prewarm_local_translation();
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

    /// One tick of the background loop: both the clipboard and the local interface want
    /// checking on the same cadence.
    pub fn poll_tick(&mut self, cx: &mut Context<Self>) {
        self.retry_server(cx);
        self.poll_clipboard(cx);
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
        if !self
            .settings
            .permits_service(ServiceKind::Tts, definition.id)
        {
            let _ = sender.try_send(Err("仅限本机处理，请选择系统朗读或本机语音。".into()));
            return receiver;
        }
        let entry = self.settings.service_entry(ServiceKind::Tts, definition.id);
        let secrets = self.service_secrets.clone();
        let (mine, foreign) = self.settings.request_languages();
        let cancel = self.policy_cancel.clone();
        std::thread::spawn(move || {
            let language = tts::speech_language(&text, &mine, &foreign);
            let voice_language = tts::voice_tag(&language);
            let audio = tts::synthesize_with_cancel(
                definition, &entry, &secrets, &text, &language, &cancel,
            );
            let outcome = match audio {
                _ if cancel.load(Ordering::Acquire) => Err("朗读已停止。".into()),
                Ok(None) => {
                    crate::platform::speech::speak_with_cancel(&text, &voice_language, &cancel)
                }
                Ok(Some(speech)) => crate::platform::speech::play_with_cancel(
                    &speech.audio,
                    &speech.media_type,
                    &cancel,
                ),
                Err(error) => Err(error.explanation()),
            };
            let _ = sender.send_blocking(outcome);
        });
        receiver
    }

    /// Add the source and result to the selected wordbook.
    pub fn collect_result(&mut self, cx: &mut Context<Self>) {
        if self.settings.local_only {
            self.set_toast("仅限本机处理，已暂停生词本写入".into(), cx);
            return;
        }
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
        let cancel = self.policy_cancel.clone();
        let (sender, receiver) = async_channel::bounded::<Result<String, String>>(1);
        std::thread::spawn(move || {
            let outcome = collection::collect_with_cancel(
                definition, &entry, &secrets, &source, &target, &cancel,
            )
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
    /// local interface. Return whether the panel accepted the request.
    pub fn translate_in_panel(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        // A cancelled screenshot must not leave unrelated text queued for
        // submission when the user next opens the panel.
        if self.capture_running {
            return false;
        }
        self.pending_source = Some(text);
        self.pending_submit = true;
        self.active_action = TRANSLATE_ID.to_string();
        self.show_panel(false, cx);
        true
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
            if settings.local_only != self.settings.local_only {
                self.stop_content_jobs(cx);
            }
            self.settings = settings;
            self.credentials = CredentialAccess::Pending;
            self.credential_issues = CredentialIssues::default();
            self.api_key.clear();
            self.server_token.clear();
            self.service_secrets.clear();
            if !self.settings.selection_bar {
                self.dismiss_action_bar(cx);
            }
            if self.settings.local_only
                || !self.settings.server_enabled
                || !self.settings.server_auth_required
            {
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
        if self.settings.local_only {
            self.set_toast("仅限本机处理，已暂停自选模型验证".into(), cx);
            return;
        }
        if self.check_running {
            return;
        }
        self.check_running = true;
        cx.notify();
        let settings = self.settings.clone();
        let api_key = self.api_key.clone();
        let (sender, receiver) = async_channel::bounded::<CheckRecord>(1);
        let policy = self.policy_cancel.clone();
        let cancel = policy.clone();
        std::thread::spawn(move || {
            let report = provider::check_with_cancel(&settings, &api_key, &cancel);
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
                    if policy.load(Ordering::Acquire) {
                        return;
                    }
                    state.check_running = false;
                    if record.fingerprint != state.current_fingerprint() {
                        cx.notify();
                        return;
                    }
                    if state.store.save_check_record(&record).is_err() {
                        state.set_toast("检查已完成，结果保存失败".into(), cx);
                    }
                    state.check_record = Some(record);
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
        self.review = None;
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
        self.review = None;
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
        self.review = None;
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
                (selection, anchor) = selection::import_selection(pid);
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

// Only the panel that requested work may resume after a slow consent dialog.
fn resume_after_access(
    pending: Option<u64>,
    mode: PanelMode,
    generation: u64,
    ready: bool,
) -> bool {
    ready && mode == PanelMode::Full && pending == Some(generation)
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
    fn delayed_copy_dismissal_belongs_to_the_original_bar() {
        assert!(same_action_bar(PanelMode::Bar, 3, 3));
        assert!(!same_action_bar(PanelMode::Bar, 4, 3));
        assert!(!same_action_bar(PanelMode::Full, 3, 3));
        assert!(!same_action_bar(PanelMode::Hidden, 3, 3));
    }
}
