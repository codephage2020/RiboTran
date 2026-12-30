//! Settings window: what RiboTran translates with, the panel's actions, reading aloud,
//! when it appears, and the version.

pub(crate) mod accessible;
mod integrations;
mod open_service;
mod presets;
mod service_center;

use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    App, AsyncApp, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, Render, RenderOnce, Subscription, Timer, Transformation, Window, div, prelude::*,
    px, radians,
};
use ribotran_core::config::{
    MODEL_SERVICE, ModelAuthentication, ModelConfig, ModelRequestFormat, OFFLINE_DICTIONARY,
    SYSTEM_OCR, Shortcut, ShortcutAction, ShortcutModifiers, TRANSLATE_ID, TextAction,
    WritingService, base_service_ids, default_languages, system_preferred_languages,
};
use ribotran_core::keychain;
use ribotran_core::prompt::ProcessingRequest;
use ribotran_core::provider::{self, ModelError};
use ribotran_core::service::{self, ServiceField, ServiceKind};
use serde_json::Value;

use crate::components::{TextButton, TextButtonVariant, action_icon, brand, glyph, tooltip};
use crate::glass;
use crate::motion::{Animated, FADE, SWITCH, TURN, fade_in};
use crate::picker::{Choice, Choices, Picker};
use crate::services;
use crate::state::{AppState, CREDENTIAL_WAIT, CredentialAccess};
use crate::text_area::TextArea;
use crate::theme::{self as ui, Theme, theme};

#[cfg(target_os = "macos")]
const CREDENTIAL_HELP: &str = "请查看钥匙串弹窗。确认请求来自 RiboTran 后，可选「始终允许」。";
#[cfg(target_os = "windows")]
const CREDENTIAL_HELP: &str = "如有系统授权提示，请在系统窗口中确认。";

const LIST_WIDTH: f32 = 192.;
const SERVICE_ROW_HEIGHT: f32 = 49.;
const SERVICE_ROW_GAP: f32 = 3.;

/// The fixed sample the Actions tab runs an action against. It is a natural, slightly
/// redundant message from work, so translation, rewriting and extraction all show something.
const SAMPLE_TEXT: &str = "想跟你同步一下，原定周五的分享会要改到下周三下午三点，地点还是二楼会议室。\
     主要是因为演示还没准备好，有几处细节想再确认一下。如果这个时间不方便，\
     麻烦明天中午前告诉我，我们再一起看看怎么安排。";

fn speech_sample(id: &str) -> &'static str {
    if id == "phonon" {
        "Our meeting has moved to Wednesday at three. See you in the same room."
    } else {
        "周五的分享会改到下周三下午三点，地点还是二楼会议室。"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsTab {
    Translate,
    Actions,
    Speech,
    OpenService,
    Triggers,
    About,
}

/// A page to open, and the translation engine to show on it. The model service has its own
/// form, so 「模型」 asked for from outside lands on 翻译 with 大模型 selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabRequest {
    tab: SettingsTab,
    engine: Option<&'static str>,
}

/// The tab Settings last showed, kept for as long as the process lives: the window opens
/// where the user left it, but a fresh launch starts at 「翻译」.
static LAST_TAB: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static REQUESTED_TAB: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

/// Ask Settings to show a page. Used by the panel's service label; the request is consumed by
/// a window that is about to open, or by the one already open.
pub fn request_tab(key: &'static str) {
    if let Ok(mut requested) = REQUESTED_TAB.lock() {
        *requested = Some(key);
    }
}

fn take_requested_tab() -> Option<TabRequest> {
    REQUESTED_TAB
        .lock()
        .ok()
        .and_then(|mut requested| requested.take())
        .and_then(parse_tab_request)
}

/// The pages as they were before the redesign still open where their settings now live.
fn parse_tab_request(key: &str) -> Option<TabRequest> {
    let (tab, engine) = match key {
        "translate" | "services" => (SettingsTab::Translate, None),
        "model" => (SettingsTab::Translate, Some(MODEL_SERVICE)),
        "actions" => (SettingsTab::Actions, None),
        "speech" | "tts" => (SettingsTab::Speech, None),
        "open" | "api" | "server" => (SettingsTab::OpenService, None),
        "triggers" | "shortcuts" | "general" => (SettingsTab::Triggers, None),
        "about" => (SettingsTab::About, None),
        _ => return None,
    };
    Some(TabRequest { tab, engine })
}

/// Settings' own chord: Command on macOS, Control on Windows. `modifiers.platform` is the
/// Command key, which Windows reports as Win; the global shortcut configuration uses it,
/// the window's keyboard shortcuts do not.
fn primary_modifier(modifiers: gpui::Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        modifiers.platform
    }
    #[cfg(target_os = "windows")]
    {
        modifiers.control
    }
}

impl SettingsTab {
    fn index(self) -> u8 {
        match self {
            Self::Translate => 0,
            Self::Actions => 1,
            Self::Speech => 2,
            Self::OpenService => 3,
            Self::Triggers => 4,
            Self::About => 5,
        }
    }

    fn from_index(index: u8) -> Self {
        match index {
            1 => Self::Actions,
            2 => Self::Speech,
            3 => Self::OpenService,
            4 => Self::Triggers,
            5 => Self::About,
            _ => Self::Translate,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Translate => "翻译",
            Self::Actions => "动作",
            Self::Speech => "朗读",
            Self::OpenService => "开放服务",
            Self::Triggers => "触发",
            Self::About => "接入与关于",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Translate => "translate",
            Self::Actions => "actions",
            Self::Speech => "speech",
            Self::OpenService => "open",
            Self::Triggers => "triggers",
            Self::About => "about",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Translate => "icons/translate.svg",
            Self::Actions => "icons/pen.svg",
            Self::Speech => "icons/voice.svg",
            Self::OpenService => "icons/globe.svg",
            Self::Triggers => "icons/keyboard.svg",
            Self::About => "icons/info.svg",
        }
    }

    /// Save the visible service first so a validation error in a model draft
    /// leaves the list free to switch back to the model editor.
    fn forms(self, recognition_open: bool) -> &'static [Form] {
        match self {
            Self::Translate if recognition_open => &[Form::Service(ServiceKind::Recognize)],
            Self::Translate => &[Form::Service(ServiceKind::Translate), Form::Model],
            Self::Actions => &[Form::Action, Form::Service(ServiceKind::Collection)],
            Self::Speech => &[Form::Service(ServiceKind::Tts)],
            Self::OpenService => &[Form::OpenService],
            Self::Triggers | Self::About => &[],
        }
    }

    /// Shortcuts, accessibility and the Open Service stay usable during
    /// a system credential prompt.
    fn waits_for_credentials(self, access: CredentialAccess) -> bool {
        access == CredentialAccess::Pending
            && matches!(self, Self::Translate | Self::Actions | Self::Speech)
    }

    const ALL: [Self; 6] = [
        Self::Translate,
        Self::Actions,
        Self::Speech,
        Self::OpenService,
        Self::Triggers,
        Self::About,
    ];
}

pub struct SettingsView {
    #[cfg(target_os = "macos")]
    accessibility: accessible::Frame,
    model: Entity<AppState>,
    focus_handle: FocusHandle,
    picker: Option<Entity<Picker>>,
    action_scroll: gpui::ScrollHandle,
    service_scroll: std::collections::BTreeMap<ServiceKind, gpui::ScrollHandle>,
    action_list_scroll: gpui::ScrollHandle,
    editing_language: Option<bool>,
    tab: SettingsTab,
    my_language_input: Entity<TextArea>,
    foreign_language_input: Entity<TextArea>,
    name_input: Entity<TextArea>,
    prompt_input: Entity<TextArea>,
    selected_action: Option<String>,
    preview: Option<PreviewRecord>,
    show_preview_sample: bool,
    preview_cancel: Option<Arc<AtomicBool>>,
    preview_generation: u64,
    undo: Option<Undo>,
    recording: Option<ShortcutRecording>,
    /// Page feedback persists through editing for errors, until the next edit for confirmations.
    hint: Option<Status>,
    credential_attempt: u32,
    /// The model service form. Draft values live here until 「保存」 writes them.
    endpoint_input: Entity<TextArea>,
    model_name_input: Entity<TextArea>,
    headers_input: Entity<TextArea>,
    body_input: Entity<TextArea>,
    key_input: Entity<TextArea>,
    format_draft: ModelRequestFormat,
    auth_draft: Option<ModelAuthentication>,
    custom_model: bool,
    advanced_open: bool,
    integrations: integrations::IntegrationView,
    /// Open Service tab state and editable drafts.
    open_section: open_service::OpenSection,
    open_snapshot: open_service::ConnectionSnapshot,
    server_lan_draft: bool,
    server_auth_draft: bool,
    server_token_input: Entity<TextArea>,
    server_token_clear: bool,
    server_origins_input: Entity<TextArea>,
    open_test: Option<open_service::EndpointTest>,
    open_test_generation: u64,
    open_test_settings: Option<ribotran_core::Settings>,
    service_check: Option<service_center::ServiceCheck>,
    service_results: service_center::ServiceResults,
    /// The translation and OCR inspectors share one slot. Each keeps its drafts,
    /// selected service and search query when the other one comes forward.
    recognition_open: bool,
    selected_services: std::collections::BTreeMap<ServiceKind, String>,
    /// Whether each list's detail area shows the add-service catalog instead of a form.
    catalog_open: std::collections::BTreeSet<ServiceKind>,
    translation_catalog: TranslationCatalog,
    /// The catalog's search field, one per kind, created on first use.
    catalog_search_input: std::collections::BTreeMap<ServiceKind, Entity<TextArea>>,
    service_inputs: std::collections::BTreeMap<(String, String), Entity<TextArea>>,
    port_input: Entity<TextArea>,
    language_generation: u64,
    foreign_generation: u64,
    speech_generation: u64,
    preparation: Option<Preparation>,
    seen_config_revision: u64,
    /// The first frame is not a configuration change.
    started: bool,
    permissions: (bool, bool),
    permission_request: Option<Permission>,
    /// Keeps the light/dark observer alive so an open window repaints when the system
    /// appearance changes under it.
    appearance_subscription: Option<Subscription>,
}

const STOP_PREVIEW_HINT: &str = "先停止试运行";

/// Validation belongs to the key being recorded and clears with that recording.
struct ShortcutRecording {
    action: ShortcutAction,
    error: Option<String>,
}

/// Feedback for the current page.
#[derive(Clone, Debug)]
struct Status {
    text: String,
    /// Errors and changes to the draft remain visible alongside the Save button.
    visible_while_dirty: bool,
}

struct Preparation {
    id: &'static str,
    check_only: bool,
    downloaded_mb: u64,
    cancel: Arc<AtomicBool>,
}

/// A form the current page can save. The action editor and the model service are forms of
/// their own; the service forms are one per kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Action,
    Model,
    Service(ServiceKind),
    OpenService,
}

/// The four service lists, in the order they are loaded.
const KIND_ORDER: [ServiceKind; 4] = [
    ServiceKind::Translate,
    ServiceKind::Recognize,
    ServiceKind::Tts,
    ServiceKind::Collection,
];

/// A run of the selected action against the sample. It never touches the panel's result.
#[derive(Clone, Debug, PartialEq)]
enum PreviewPhase {
    Running,
    Completed,
    Stopped,
    Failed(String),
}

#[derive(Clone, Debug)]
struct PreviewRecord {
    text: String,
    phase: PreviewPhase,
    /// What this run used; a later configuration or prompt makes it stale.
    fingerprint: String,
}

impl PreviewRecord {
    fn is_running(&self) -> bool {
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

/// The last reversible thing Settings did; ⌘Z puts it back.
#[derive(Clone, Debug)]
enum Undo {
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

impl SettingsView {
    pub fn new(model: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let my_language_input = cx.new(|cx| TextArea::new("简体中文", px(24.), cx));
        let foreign_language_input = cx.new(|cx| TextArea::new("English", px(24.), cx));
        let name_input = cx.new(|cx| TextArea::new("动作名称", px(26.), cx));
        let prompt_input = cx.new(|cx| TextArea::new("写给模型的提示词", px(150.), cx));
        let endpoint_input =
            cx.new(|cx| TextArea::new("https://api.example.com/v1/chat/completions", px(24.), cx));
        let model_name_input = cx.new(|cx| TextArea::new("模型名", px(24.), cx));
        let headers_input = cx.new(|cx| TextArea::new("{}", px(84.), cx));
        let body_input = cx.new(|cx| TextArea::new("{}", px(84.), cx));
        let key_input = cx.new(|cx| TextArea::new("粘贴 API Key", px(24.), cx).secret(true));
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        cx.observe(&my_language_input, |this, _, cx| this.apply_my_language(cx))
            .detach();
        cx.observe(&foreign_language_input, |this, _, cx| {
            this.apply_foreign_language(cx)
        })
        .detach();
        cx.observe(&name_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&prompt_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&endpoint_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&model_name_input, |_, _, cx| cx.notify())
            .detach();
        cx.observe(&headers_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&body_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&key_input, |_, _, cx| cx.notify()).detach();

        let selected_action = Some(model.read(cx).active_action.clone());
        my_language_input.update(cx, |input, cx| {
            input.set_text(model.read(cx).settings.my_language.clone(), cx)
        });
        foreign_language_input.update(cx, |input, cx| {
            input.set_text(model.read(cx).settings.foreign_language.clone(), cx)
        });
        if let Some(action) = model
            .read(cx)
            .settings
            .actions
            .iter()
            .find(|action| Some(&action.id) == selected_action.as_ref())
            .cloned()
        {
            name_input.update(cx, |input, cx| input.set_text(action.name, cx));
            prompt_input.update(cx, |input, cx| input.set_text(action.prompt, cx));
        }

        let mut service_inputs = std::collections::BTreeMap::new();
        for kind in [
            ServiceKind::Translate,
            ServiceKind::Recognize,
            ServiceKind::Tts,
            ServiceKind::Collection,
        ] {
            for definition in service::definitions(kind) {
                for field in definition.fields {
                    let input = cx.new(|cx| {
                        TextArea::new(field.placeholder, px(24.), cx).secret(field.secret)
                    });
                    cx.observe(&input, |_, _, cx| cx.notify()).detach();
                    service_inputs.insert(
                        (
                            format!("{}:{}", kind.key(), definition.id),
                            field.key.to_string(),
                        ),
                        input,
                    );
                }
            }
        }
        let port_input = cx.new(|cx| TextArea::new("60828", px(24.), cx));
        cx.observe(&port_input, |this, _, cx| {
            if this.is_open_service_dirty(cx) {
                this.clear_open_test();
            }
            cx.notify();
        })
        .detach();
        let server_token_input = cx.new(|cx| TextArea::new("输入新令牌", px(24.), cx).secret(true));
        cx.observe(&server_token_input, |this, _, cx| {
            if !this.server_token_input.read(cx).text().trim().is_empty() {
                this.server_token_clear = false;
                this.clear_open_test();
            }
            cx.notify();
        })
        .detach();
        let server_origins_input = cx.new(|cx| TextArea::new("http://localhost:3000", px(64.), cx));
        cx.observe(&server_origins_input, |this, _, cx| {
            if this.is_open_service_dirty(cx) {
                this.clear_open_test();
            }
            cx.notify();
        })
        .detach();

        let request = take_requested_tab().or_else(|| {
            std::env::var("RIBOTRAN_SETTINGS_TAB")
                .ok()
                .and_then(|value| parse_tab_request(&value))
        });
        let (tab, engine) = match request {
            Some(request) => (request.tab, request.engine),
            // Without a model service the first thing to fill in is on the 翻译 page.
            None if !model.read(cx).is_configured() => (SettingsTab::Translate, None),
            None => (
                SettingsTab::from_index(LAST_TAB.load(std::sync::atomic::Ordering::Relaxed)),
                None,
            ),
        };
        let mut selected_services: std::collections::BTreeMap<ServiceKind, String> =
            std::collections::BTreeMap::new();
        for kind in KIND_ORDER {
            let id = initial_selection(&model.read(cx).settings, kind);
            selected_services.insert(kind, id);
        }
        if let Some(id) = engine {
            selected_services.insert(ServiceKind::Translate, id.to_string());
        }

        let catalog_search_input = std::collections::BTreeMap::new();
        let mut view = Self {
            #[cfg(target_os = "macos")]
            accessibility: Default::default(),
            model,
            focus_handle: cx.focus_handle(),
            picker: None,
            action_scroll: gpui::ScrollHandle::new(),
            action_list_scroll: gpui::ScrollHandle::new(),
            service_scroll: Default::default(),
            editing_language: None,
            tab,
            my_language_input,
            foreign_language_input,
            name_input,
            prompt_input,
            selected_action,
            preview: None,
            show_preview_sample: false,
            preview_cancel: None,
            preview_generation: 0,
            undo: None,
            recording: None,
            hint: None,
            credential_attempt: 0,
            endpoint_input,
            model_name_input,
            headers_input,
            body_input,
            key_input,
            format_draft: ModelRequestFormat::default(),
            auth_draft: None,
            custom_model: false,
            advanced_open: false,
            integrations: Default::default(),
            open_section: open_service::OpenSection::Overview,
            open_snapshot: Default::default(),
            server_lan_draft: false,
            server_auth_draft: false,
            server_token_input,
            server_token_clear: false,
            server_origins_input,
            open_test: None,
            open_test_generation: 0,
            open_test_settings: None,
            service_check: None,
            service_results: Default::default(),
            selected_services,
            recognition_open: false,
            catalog_open: Default::default(),
            translation_catalog: TranslationCatalog::All,
            catalog_search_input,
            service_inputs,
            port_input,
            language_generation: 0,
            foreign_generation: 0,
            speech_generation: 0,
            preparation: None,
            seen_config_revision: 0,
            started: false,
            permissions: read_permissions(),
            permission_request: None,
            appearance_subscription: None,
        };
        view.load_model_form(cx);
        view.load_open_service_form(cx);
        for kind in KIND_ORDER {
            view.load_service(kind, cx);
        }
        view.watch_permissions(cx);
        view
    }

    /// Keep the window's appearance observer for as long as this view lives.
    pub fn watch_appearance(&mut self, subscription: Subscription) {
        self.appearance_subscription = Some(subscription);
    }

    /// A grant made in System Settings has no callback. While the window is open, refresh
    /// the two states once a second and redraw only when one of them actually changed.
    fn watch_permissions(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                Timer::after(Duration::from_millis(1_000)).await;
                let alive = this
                    .update(cx, |this, cx| {
                        let current = read_permissions();
                        if this.permissions != current {
                            this.permissions = current;
                            this.permission_request = None;
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        })
        .detach();
    }

    /// Switch to a tab a caller asked for while the window was already open, and show the
    /// engine it named. A draft on the 翻译 page is left alone.
    pub fn apply_requested_tab(&mut self, cx: &mut Context<Self>) {
        let Some(request) = take_requested_tab() else {
            return;
        };
        if request.tab == SettingsTab::Translate {
            self.recognition_open = false;
        }
        if request.tab == SettingsTab::OpenService && !self.is_open_service_dirty(cx) {
            self.clear_open_test();
            self.open_section = open_service::OpenSection::Overview;
        }
        self.select_tab(request.tab, cx);
        if let Some(engine) = request.engine {
            self.select_definition(ServiceKind::Translate, engine, cx);
        }
    }

    fn select_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if tab != SettingsTab::Triggers {
            self.cancel_recording(cx);
        }
        if self.tab == SettingsTab::OpenService && tab != self.tab {
            self.clear_open_test();
            self.service_results = Default::default();
            if !self.is_open_service_dirty(cx) {
                self.open_section = open_service::OpenSection::Overview;
            }
        }
        if tab == SettingsTab::OpenService && self.open_section == open_service::OpenSection::Agents
        {
            self.integrations.refresh_skills();
        }
        self.tab = tab;
        self.picker = None;
        self.editing_language = None;
        self.permission_request = None;
        self.clear_hint(cx);
        LAST_TAB.store(tab.index(), std::sync::atomic::Ordering::Relaxed);
        cx.notify();
    }

    fn clear_hint(&mut self, cx: &mut Context<Self>) {
        self.credential_attempt = 0;
        if self.hint.take().is_some() {
            cx.notify();
        }
    }

    /// A confirmation such as 「已保存」.
    fn say(&mut self, text: impl Into<String>) {
        self.credential_attempt = 0;
        self.hint = Some(Status {
            text: text.into(),
            visible_while_dirty: false,
        });
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.keep_hint(text);
    }

    fn keep_hint(&mut self, text: impl Into<String>) {
        self.credential_attempt = 0;
        self.hint = Some(Status {
            text: text.into(),
            visible_while_dirty: true,
        });
    }

    fn selected_id(&self, kind: ServiceKind) -> Option<String> {
        self.selected_services.get(&kind).cloned()
    }

    /// Only show model feedback and controls alongside the open model form.
    fn model_is_open(&self) -> bool {
        self.tab == SettingsTab::Translate
            && !self.recognition_open
            && !self.catalog_open.contains(&ServiceKind::Translate)
            && self.selected_id(ServiceKind::Translate).as_deref() == Some(MODEL_SERVICE)
    }

    fn service_input(
        &self,
        kind: ServiceKind,
        service: &str,
        field: &ServiceField,
    ) -> Option<Entity<TextArea>> {
        self.service_inputs
            .get(&(format!("{}:{}", kind.key(), service), field.key.to_string()))
            .cloned()
    }

    /// Fill the editors for the service open in `kind`'s list.
    fn load_service(&mut self, kind: ServiceKind, cx: &mut Context<Self>) {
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

    fn toggle_service_enabled(&mut self, kind: ServiceKind, id: String, cx: &mut Context<Self>) {
        let mut entry = {
            let state = self.model.read(cx);
            state.settings.service_entry(kind, &id)
        };
        if entry.id.is_empty() {
            return;
        }
        entry.enabled = !entry.enabled;
        self.model.update(cx, |state, cx| {
            state.settings.set_service_entry(entry);
            let _ = state.store.save(&state.settings);
            state.refresh_server_credentials();
            cx.notify();
        });
        self.clear_hint(cx);
    }

    /// Each service list owns a single editable draft. The model form is independent.
    fn hold_service_draft(&mut self, kind: ServiceKind, cx: &mut Context<Self>) -> bool {
        if !self.is_service_dirty(kind, cx) {
            return false;
        }
        self.fail(format!("先保存或放弃「{}」中的修改", kind.title()));
        cx.notify();
        true
    }

    /// Open the add-service catalog for one list. The search field starts over so a
    /// leftover filter cannot hide everything on the next visit.
    fn open_catalog(&mut self, kind: ServiceKind, cx: &mut Context<Self>) {
        if self.hold_service_draft(kind, cx) {
            return;
        }
        self.catalog_open.insert(kind);
        if kind == ServiceKind::Translate {
            self.translation_catalog = TranslationCatalog::All;
        }
        if let Some(input) = self.catalog_search_input.get(&kind) {
            input.update(cx, |input, cx| input.clear(cx));
        }
        self.clear_hint(cx);
        cx.notify();
    }

    /// The catalog's search field, created on first use.
    fn catalog_input(&mut self, kind: ServiceKind, cx: &mut Context<Self>) -> Entity<TextArea> {
        if let Some(input) = self.catalog_search_input.get(&kind) {
            return input.clone();
        }
        let input = cx.new(|cx| TextArea::new("查找服务", px(24.), cx));
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        self.catalog_search_input.insert(kind, input.clone());
        input
    }

    /// Show a definition's form in the detail area; the row appears once saved.
    fn select_definition(&mut self, kind: ServiceKind, id: &str, cx: &mut Context<Self>) {
        if self.selected_id(kind).as_deref() == Some(id) {
            if self.catalog_open.contains(&kind) {
                self.close_catalog(kind, cx);
            }
            return;
        }
        if self.hold_service_draft(kind, cx) {
            return;
        }
        self.catalog_open.remove(&kind);
        self.selected_services.insert(kind, id.to_string());
        if let Some(scroll) = self.service_scroll.get(&kind) {
            let added = added_definitions(&self.model.read(cx).settings, kind);
            if let Some(index) = base_service_ids(kind)
                .iter()
                .copied()
                .chain(added.iter().map(|d| d.id))
                .position(|candidate| candidate == id)
            {
                scroll.scroll_to_item(index);
            }
        }
        self.clear_hint(cx);
        self.load_service(kind, cx);
        cx.notify();
    }

    /// Close the catalog and fall back to the row that was open before it.
    fn close_catalog(&mut self, kind: ServiceKind, cx: &mut Context<Self>) {
        self.catalog_open.remove(&kind);
        self.clear_hint(cx);
        cx.notify();
    }

    /// Add a service from the catalog: save a disabled entry and open its form.
    fn add_service(&mut self, kind: ServiceKind, id: &str, cx: &mut Context<Self>) {
        let name = service::definition(kind, id)
            .map(|definition| definition.name.to_string())
            .unwrap_or_else(|| id.to_string());
        if self.save_catalog_entry(kind, id, false, cx) {
            self.say(format!("已添加「{name}」"));
        }
    }

    fn save_catalog_entry(
        &mut self,
        kind: ServiceKind,
        id: &str,
        primary: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        // Quick Start can add a service directly, bypassing open_catalog.
        if self.hold_service_draft(kind, cx) {
            return false;
        }
        let result = self.model.update(cx, |state, cx| {
            let settings = catalog_settings(&state.settings, kind, id, primary);
            state.store.save(&settings)?;
            state.settings = settings;
            // The keychain can outlive a configuration file. A newly listed
            // service must show the same saved fields as it would after restart.
            if service::definition(kind, id).is_some_and(|d| d.fields.iter().any(|f| f.secret)) {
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
        self.select_definition(kind, id, cx);
        if let Some(scroll) = self.service_scroll.get(&kind) {
            scroll.scroll_to_bottom();
        }
        true
    }

    /// Remove an added service: its entry, its selection and its secrets. A service the
    /// list always shows (the model form, the local engines) cannot be removed.
    fn remove_service(&mut self, kind: ServiceKind, id: &str, cx: &mut Context<Self>) {
        if is_base_service(kind, id) || self.hold_service_draft(kind, cx) {
            return;
        }
        if kind == ServiceKind::Translate && self.model.read(cx).settings.writing_service.id() == id
        {
            self.fail("此模型也用于写作，请先在「动作」中切换写作模型。");
            cx.notify();
            return;
        }
        let name = service::definition(kind, id)
            .map(|definition| definition.name.to_string())
            .unwrap_or_else(|| id.to_string());
        let had_secret = self
            .model
            .read(cx)
            .service_secrets
            .keys()
            .any(|(service_kind, service_id, _)| *service_kind == kind && service_id == id);
        let mut secrets = keychain::SecretChanges::default();
        if let Some(definition) = service::definition(kind, id) {
            for field in definition.fields.iter().filter(|field| field.secret) {
                secrets.remove_service_field(kind, id, field.key);
            }
        }
        let result = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            next.remove_service(kind, id);
            secrets.save(&state.store, &next)?;
            state.settings = next;
            state.reload_service_secrets();
            cx.notify();
            Ok::<_, anyhow::Error>(())
        });
        if let Err(error) = result {
            self.fail(format!("移除服务失败，{error}"));
            cx.notify();
            return;
        }
        self.selected_services
            .insert(kind, initial_selection(&self.model.read(cx).settings, kind));
        self.service_scroll.remove(&kind);
        self.load_service(kind, cx);
        self.say(if had_secret {
            format!("已移除「{}」，密钥也删了", name)
        } else {
            format!("已移除「{}」", name)
        });
        cx.notify();
    }

    /// Choose the service a kind uses by default. The wordbook has no entry of its own:
    /// pressing it again turns 「收藏」 off in the panel.
    fn set_primary_service(&mut self, kind: ServiceKind, id: String, cx: &mut Context<Self>) {
        let saved = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            match kind {
                ServiceKind::Translate => next.set_translation_default(&id),
                ServiceKind::Recognize => next.recognize_service = id.clone(),
                ServiceKind::Tts => next.tts_service = id.clone(),
                ServiceKind::Collection => {
                    next.collection_service = if next.collection_service == id {
                        String::new()
                    } else {
                        id.clone()
                    };
                }
            }
            state.store.save(&next).map(|_| {
                state.settings = next;
                cx.notify();
            })
        });
        if let Err(error) = saved {
            self.fail(format!("设置默认服务失败，{error}"));
            cx.notify();
            return;
        }
        self.clear_hint(cx);
    }

    /// Whether the open service of `kind` has unsaved edits.
    fn is_service_dirty(&self, kind: ServiceKind, cx: &App) -> bool {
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
    fn save_service(&mut self, kind: ServiceKind, cx: &mut Context<Self>) -> bool {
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
        if (definition.ollama_model().is_some() || definition.id == "kokoro")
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

    fn is_form_dirty(&self, form: Form, cx: &App) -> bool {
        match form {
            Form::Action => self.is_dirty(cx),
            Form::Model => self.is_model_dirty(cx),
            Form::Service(kind) => self.is_service_dirty(kind, cx),
            Form::OpenService => self.is_open_service_dirty(cx),
        }
    }

    /// The unsaved forms on this page, in save order.
    fn dirty_forms(&self, cx: &App) -> Vec<Form> {
        self.tab
            .forms(self.recognition_open)
            .iter()
            .copied()
            .filter(|form| self.is_form_dirty(*form, cx))
            .collect()
    }

    /// Decide whether to re-check before saving. A failed validation must never
    /// send a request with the previously saved endpoint or credentials.
    fn save_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let forms = self.dirty_forms(cx);
        if self.model_is_open() {
            let checking = self.model.read(cx).check_running;
            if forms.is_empty() {
                if self.model.read(cx).credential_issues.model.is_some() {
                    self.retry_page_credentials(cx);
                    return;
                }
                if !checking && !self.using_local_model(cx) {
                    self.check(cx);
                }
                return;
            }
            if checking && forms.contains(&Form::Model) {
                return;
            }
        }
        for form in forms {
            let ok = match form {
                Form::Action => self.apply_action(window, cx),
                Form::Model => self.save_model(window, cx),
                Form::Service(kind) => self.save_service(kind, cx),
                Form::OpenService => self.save_open_service(window, cx),
            };
            if !ok {
                return;
            }
        }
    }

    /// Put every unsaved form on this page back to its saved values.
    fn discard_forms(&mut self, cx: &mut Context<Self>) {
        for form in self.dirty_forms(cx) {
            match form {
                Form::Action => self.discard(cx),
                Form::Model => self.load_model_form(cx),
                Form::Service(kind) => self.load_service(kind, cx),
                Form::OpenService => self.load_open_service_form(cx),
            }
        }
        self.say("已放弃修改");
        cx.notify();
    }

    fn clear_service_secret(
        &mut self,
        kind: ServiceKind,
        field: &ServiceField,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected_id(kind) else {
            return;
        };
        match keychain::delete_service_secret(kind, &id, field.key) {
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

    fn toggle_parallel_translation(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |state, cx| {
            state.settings.parallel_translation = !state.settings.parallel_translation;
            let _ = state.store.save(&state.settings);
            cx.notify();
        });
        cx.notify();
    }

    fn toggle_clipboard_monitor(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.clipboard_monitor;
        self.model.update(cx, |state, cx| {
            state.settings.clipboard_monitor = enabled;
            state.clipboard_seen = crate::platform::pasteboard::change_count();
            let _ = state.store.save(&state.settings);
            cx.notify();
        });
        self.clear_hint(cx);
    }

    fn toggle_selection_bar(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.selection_bar;
        self.model.update(cx, |state, cx| {
            state.settings.selection_bar = enabled;
            let _ = state.store.save(&state.settings);
            if !enabled {
                state.dismiss_action_bar(cx);
            }
            cx.notify();
        });
        self.clear_hint(cx);
    }

    fn toggle_server(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.server_enabled;
        if enabled && self.is_open_service_dirty(cx) {
            self.fail("请先保存或放弃连接设置，再开启 HTTP 服务。");
            cx.notify();
            return;
        }
        self.clear_open_test();
        let saved = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            next.server_enabled = enabled;
            state.store.save(&next)?;
            state.settings = next;
            state.reconcile_server(cx);
            cx.notify();
            Ok::<_, anyhow::Error>(())
        });
        if let Err(error) = saved {
            self.fail(format!("开放服务开关保存失败：{error}"));
            cx.notify();
            return;
        }
        if enabled && self.model.read(cx).server.is_none() {
            let reason = self
                .model
                .read(cx)
                .server_error
                .clone()
                .unwrap_or_else(|| "开放服务没有启动，端口可能被占用".to_string());
            self.fail(reason);
            cx.notify();
        } else {
            self.say(if enabled {
                "已开启开放服务"
            } else {
                "已关闭开放服务"
            });
            cx.notify();
        }
    }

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

    fn draft_or_saved(&self, cx: &App) -> Option<(String, String)> {
        let saved = self.saved_action(cx)?;
        Some((
            self.name_input
                .read(cx)
                .text()
                .replace('\n', " ")
                .trim()
                .to_string(),
            self.prompt_input.read(cx).text().trim().to_string(),
        ))
        .map(|(name, prompt)| {
            (
                if name.is_empty() {
                    saved.name.clone()
                } else {
                    name
                },
                if prompt.is_empty() {
                    saved.prompt.clone()
                } else {
                    prompt
                },
            )
        })
    }

    /// Whether the editors differ from the saved action.
    fn is_dirty(&self, cx: &App) -> bool {
        let Some(saved) = self.saved_action(cx) else {
            return false;
        };
        let name = self.name_input.read(cx).text().replace('\n', " ");
        let prompt = self.prompt_input.read(cx).text().to_string();
        name.trim() != saved.name || prompt.trim() != saved.prompt
    }

    /// Whether a draft or a running preview has to be dealt with before the list of actions
    /// changes. The hint says which; the caller only has to stop.
    fn hold_off(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_dirty(cx) {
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
    fn discard(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft_or_saved(cx);
        let Some(saved) = self.saved_action(cx) else {
            return;
        };
        if !self.is_dirty(cx) {
            cx.notify();
            return;
        }
        if let Some((name, prompt)) = draft {
            self.undo = Some(Undo::Discarded {
                action: saved.id.clone(),
                name,
                prompt,
            });
        }
        self.load_action_into_editors(&saved, cx);
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.undo.take() else {
            return;
        };
        match undo {
            Undo::Deleted { action, index } => {
                self.selected_action = Some(action.id.clone());
                self.model.update(cx, |state, cx| {
                    let index = index.min(state.settings.actions.len());
                    state.settings.actions.insert(index, action.clone());
                    let _ = state.store.save(&state.settings);
                    cx.notify();
                });
                self.load_action_into_editors(&action, cx);
                self.say("已撤销删除");
            }
            Undo::Discarded {
                action,
                name,
                prompt,
            } => {
                if self.selected_action.as_deref() != Some(action.as_str()) {
                    return;
                }
                self.name_input
                    .update(cx, |input, cx| input.set_text(name, cx));
                self.prompt_input
                    .update(cx, |input, cx| input.set_text(prompt, cx));
                self.keep_hint("已撤销放弃的修改");
            }
        }
        cx.notify();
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
        if let Err(error) = self.model.read(cx).store.save(&settings) {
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

    fn apply_my_language(&mut self, cx: &mut Context<Self>) {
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
                this.model.update(cx, |state, cx| {
                    state.settings.my_language = value.clone();
                    let _ = state.store.save(&state.settings);
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_foreign_language(&mut self, cx: &mut Context<Self>) {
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
                this.model.update(cx, |state, cx| {
                    state.settings.foreign_language = value.clone();
                    let _ = state.store.save(&state.settings);
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    /// Put the saved model service back into the form. The user's drafts win: callers only
    /// use this when the form has nothing unsaved.
    fn load_model_form(&mut self, cx: &mut Context<Self>) {
        let (endpoint, model_name, format, auth, headers, body) = {
            let settings = &self.model.read(cx).settings;
            (
                settings.model.endpoint.clone(),
                settings.model.model.clone(),
                settings.model.format,
                settings.model.auth,
                json_text(&headers_value(&settings.model)),
                json_text(&Value::Object(settings.model.body.clone())),
            )
        };
        let preset = presets::matches_preset(&endpoint, &model_name, format);
        self.custom_model = !preset && (!endpoint.is_empty() || !model_name.is_empty());
        let has_advanced = !headers.is_empty()
            || !body.is_empty()
            || (!preset && format != ModelRequestFormat::default())
            || auth.is_some();
        self.format_draft = format;
        self.auth_draft = auth;
        self.endpoint_input
            .update(cx, |input, cx| input.set_text(endpoint, cx));
        self.model_name_input
            .update(cx, |input, cx| input.set_text(model_name, cx));
        self.headers_input
            .update(cx, |input, cx| input.set_text(headers, cx));
        self.body_input
            .update(cx, |input, cx| input.set_text(body, cx));
        self.key_input.update(cx, |input, cx| input.clear(cx));
        self.advanced_open = has_advanced;
    }

    fn is_model_dirty(&self, cx: &App) -> bool {
        let state = self.model.read(cx);
        let settings = &state.settings;
        self.endpoint_input.read(cx).text().trim() != settings.model.endpoint
            || self.model_name_input.read(cx).text().trim() != settings.model.model
            || self.format_draft != settings.model.format
            || self.auth_draft != settings.model.auth
            || !self.key_input.read(cx).text().trim().is_empty()
            || !json_matches(
                self.headers_input.read(cx).text(),
                &headers_value(&settings.model),
            )
            || !json_matches(
                self.body_input.read(cx).text(),
                &Value::Object(settings.model.body.clone()),
            )
    }

    fn set_format_draft(&mut self, format: ModelRequestFormat, cx: &mut Context<Self>) {
        if self.format_draft != format {
            self.format_draft = format;
            self.hint = None;
            cx.notify();
        }
    }

    fn set_auth_draft(&mut self, auth: Option<ModelAuthentication>, cx: &mut Context<Self>) {
        if self.auth_draft != auth {
            self.auth_draft = auth;
            self.hint = None;
            cx.notify();
        }
    }

    fn delete_api_key(&mut self, cx: &mut Context<Self>) {
        match keychain::delete_api_key() {
            Ok(()) => {
                self.model.update(cx, |state, cx| {
                    state.api_key.clear();
                    state.model_key_updated();
                    cx.notify();
                });
                self.key_input.update(cx, |input, cx| input.clear(cx));
                self.say("已删除钥匙串里的 API Key。");
            }
            Err(error) => self.fail(error.guidance()),
        }
        cx.notify();
    }

    /// Save the model service. Returns whether the form went through; a validation error
    /// leaves the draft alone so the field can be fixed.
    fn save_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (mut settings, current_key, store) = {
            let state = self.model.read(cx);
            (
                state.settings.clone(),
                state.api_key.clone(),
                state.store.clone(),
            )
        };
        let endpoint = self.endpoint_input.read(cx).text().to_string();
        let model_name = self.model_name_input.read(cx).text().to_string();
        let headers = self.headers_input.read(cx).text().to_string();
        let body = self.body_input.read(cx).text().to_string();
        let entered_key = self.key_input.read(cx).text().trim().to_string();

        let saved_origin = settings.model.endpoint_url().map(|url| url.origin());
        let auth_disabled = settings.model.resolved_auth() == ModelAuthentication::None;
        settings.model.format = self.format_draft;
        settings.model.auth = self.auth_draft;
        settings.model.set_model(&model_name);
        if let Err(message) = settings.model.set_endpoint(&endpoint) {
            self.fail(message);
            self.endpoint_input.read(cx).focus(window);
            cx.notify();
            return false;
        }
        // When authentication was disabled there was no reason to read a
        // stored key. Never implicitly reuse that unknown key at a new origin.
        if entered_key.is_empty()
            && auth_disabled
            && current_key.is_empty()
            && settings.model.resolved_auth() != ModelAuthentication::None
        {
            self.fail("启用认证时，请输入当前服务的密钥。");
            self.key_input.read(cx).focus(window);
            cx.notify();
            return false;
        }
        if (!current_key.is_empty() || self.model.read(cx).credential_issues.model.is_some())
            && entered_key.is_empty()
            && settings.model.endpoint_url().map(|url| url.origin()) != saved_origin
        {
            self.fail("已更换服务地址，请输入新服务的密钥或清除原密钥。");
            self.key_input.read(cx).focus(window);
            cx.notify();
            return false;
        }
        if let Err(message) = settings.model.set_headers_json(&headers) {
            self.advanced_open = true;
            self.fail(message);
            self.headers_input.read(cx).focus(window);
            cx.notify();
            return false;
        }
        if let Err(message) = settings.model.set_body_json(&body) {
            self.advanced_open = true;
            self.fail(message);
            self.body_input.read(cx).focus(window);
            cx.notify();
            return false;
        }

        let mut secrets = keychain::SecretChanges::default();
        let api_key = if entered_key.is_empty() {
            current_key
        } else {
            secrets.set_model_key(&entered_key);
            entered_key
        };
        if let Err(error) = secrets.save(&store, &settings) {
            self.fail(error.to_string());
            cx.notify();
            return false;
        }

        self.model.update(cx, |state, cx| {
            state.settings = settings.clone();
            state.api_key = api_key.clone();
            if !api_key.is_empty() || settings.model.resolved_auth() == ModelAuthentication::None {
                state.model_key_updated();
            } else {
                state.refresh_server_credentials();
            }
            cx.notify();
        });
        self.format_draft = settings.model.format;
        self.auth_draft = settings.model.auth;
        let endpoint = settings.model.endpoint.clone();
        let model_name = settings.model.model.clone();
        let headers = json_text(&headers_value(&settings.model));
        let body = json_text(&Value::Object(settings.model.body.clone()));
        self.endpoint_input
            .update(cx, |input, cx| input.set_text(endpoint, cx));
        self.model_name_input
            .update(cx, |input, cx| input.set_text(model_name, cx));
        self.headers_input
            .update(cx, |input, cx| input.set_text(headers, cx));
        self.body_input
            .update(cx, |input, cx| input.set_text(body, cx));
        self.key_input.update(cx, |input, cx| input.clear(cx));
        let missing = settings.model.missing_fields(!api_key.is_empty());
        if self.model.read(cx).credential_issues.model.is_some() {
            self.say("已保存模型设置，请重试读取密钥。");
            cx.notify();
        } else if self.using_local_model(cx) {
            self.say("已切换到本机 AI");
            cx.notify();
        } else if missing.is_empty() {
            self.hint = None;
            self.check(cx);
        } else {
            self.say(format!(
                "已保存。{}",
                provider::missing_fields_text(&missing)
            ));
            cx.notify();
        }
        true
    }
    /// Run the fixed sample with the current draft. This is on demand and does not save it.
    fn run_preview(&mut self, cx: &mut Context<Self>) {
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

    fn stop_preview(&mut self, cx: &mut Context<Self>) {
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

    fn check(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |state, cx| state.run_check(cx));
    }

    fn using_local_model(&self, cx: &App) -> bool {
        let state = self.model.read(cx);
        state.settings.model.endpoint.trim().is_empty()
            && state.settings.model.model.trim().is_empty()
            && crate::local_ai::available()
    }

    /// What the 翻译 page says about the model service: the running check, the reason it
    /// did not pass, what is still missing, or when it last passed.
    fn model_status(&self, cx: &App) -> Option<String> {
        let state = self.model.read(cx);
        if state.check_running {
            return Some("正在检查模型服务…".to_string());
        }
        if self.using_local_model(cx) {
            return None;
        }
        let check = state.check_applies();
        if let Some(record) = check.filter(|record| !record.ok) {
            return Some(
                record
                    .reason
                    .clone()
                    .unwrap_or_else(|| "检查未通过".to_string()),
            );
        }
        let missing = state
            .settings
            .model
            .missing_fields(!state.api_key.is_empty());
        if !missing.is_empty() {
            return Some(provider::missing_fields_text(&missing));
        }
        check
            .filter(|record| record.ok)
            .map(|record| format!("{} 检查通过", short_time(&record.checked_at)))
    }

    /// The line a page shows while nothing is unsaved and nothing just happened. The model
    /// service speaks only while its own form is open; another engine's row is not its
    /// business.
    fn page_status(&self, cx: &App) -> Option<String> {
        match self.tab {
            SettingsTab::Translate if self.model_is_open() => self.model_status(cx),
            SettingsTab::Triggers => {
                permission_guide(self.permissions, self.permission_request).map(str::to_owned)
            }
            _ => None,
        }
    }

    fn model_button(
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
            Some(_) if def.id == "rapid" => "准备中…".to_owned(),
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
            || job.is_some_and(|j| {
                j.check_only || def.id == "rapid" || j.cancel.load(Ordering::Relaxed)
            });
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
            let result = if def.id == "rapid" {
                ribotran_core::rapid::prepare(true)
            } else {
                ribotran_core::local::prepare_ollama(def, &entry, |bytes| {
                    let mb = bytes / 1_000_000;
                    if mb != last {
                        last = mb;
                        let _ = sender.try_send(Ok(Some(mb)));
                    }
                    !sender.is_closed() && !cancel.load(Ordering::Relaxed)
                })
            };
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

    fn select_action(&mut self, id: String, cx: &mut Context<Self>) {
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
            state.store.save(&next).map(|_| {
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

    fn apply_action(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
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
        self.model.update(cx, |state, cx| {
            if let Some(action) = state
                .settings
                .actions
                .iter_mut()
                .find(|action| action.id == id)
            {
                action.name = name.clone();
                action.prompt = prompt.clone();
            }
            let _ = state.store.save(&state.settings);
            cx.notify();
        });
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
        if self.is_dirty(cx) {
            self.keep_hint("已填回默认提示词，保存后生效");
        } else {
            self.say("已恢复默认提示词。");
        }
        cx.notify();
    }

    fn delete_action(&mut self, cx: &mut Context<Self>) {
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
        self.model.update(cx, |state, cx| {
            state
                .settings
                .actions
                .retain(|candidate| candidate.id != id);
            let _ = state.store.save(&state.settings);
            cx.notify();
        });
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

    fn move_action(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(id) = self.selected_action.clone() else {
            return;
        };
        let mut moved = false;
        self.model.update(cx, |state, cx| {
            if let Some(index) = state
                .settings
                .actions
                .iter()
                .position(|action| action.id == id)
            {
                let target = index as isize + delta;
                if target >= 0 && (target as usize) < state.settings.actions.len() {
                    state.settings.actions.swap(index, target as usize);
                    let _ = state.store.save(&state.settings);
                    moved = true;
                }
            }
            cx.notify();
        });
        if moved {
            if let Some(index) = self
                .model
                .read(cx)
                .settings
                .actions
                .iter()
                .position(|action| action.id == id)
            {
                self.action_list_scroll.scroll_to_item(index);
            }
            self.say("首项是面板默认动作");
            cx.notify();
        }
    }

    fn start_recording(&mut self, action: ShortcutAction, cx: &mut Context<Self>) {
        if self.recording.as_ref().is_some_and(|r| r.action == action) {
            self.cancel_recording(cx);
            return;
        }
        self.recording = Some(ShortcutRecording {
            action,
            error: None,
        });
        self.hint = None;
        // Every global shortcut pauses, so the combination being pressed reaches us.
        services::suspend_hotkeys();
        cx.notify();
    }

    fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.take().is_none() {
            return;
        }
        self.hint = None;
        services::reregister_hotkeys(&self.model.read(cx).settings.clone());
        cx.notify();
    }

    fn reset_shortcut(&mut self, action: ShortcutAction, cx: &mut Context<Self>) {
        let default = Shortcut::from_str(match action {
            ShortcutAction::ShowPanel => Shortcut::SHOW_DEFAULT,
            ShortcutAction::CaptureText => Shortcut::CAPTURE_DEFAULT,
            ShortcutAction::TranslationLayer => Shortcut::LAYER_DEFAULT,
            ShortcutAction::ImproveSelection => Shortcut::IMPROVE_DEFAULT,
        });
        let Ok(default) = default else {
            return;
        };
        self.set_shortcut(action, Some(default), cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.recording.is_none() && self.handle_shortcut(event, window, cx) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        let Some(recording) = self.recording.as_mut() else {
            return;
        };
        let action = recording.action;
        cx.stop_propagation();
        window.prevent_default();

        let key = event.keystroke.key.to_ascii_lowercase();
        let modifiers = event.keystroke.modifiers;
        if matches!(
            key.as_str(),
            "shift" | "control" | "alt" | "option" | "cmd" | "command" | "meta" | "platform"
        ) {
            return;
        }
        if key == "escape" {
            self.cancel_recording(cx);
            return;
        }
        if matches!(key.as_str(), "backspace" | "delete")
            && !(modifiers.control || modifiers.alt || modifiers.platform)
        {
            self.set_shortcut(action, None, cx);
            return;
        }
        if !(modifiers.control || modifiers.alt || modifiers.platform) {
            recording.error = Some(shortcut_text("请加上 ⌘、⌥ 或 ⌃"));
            cx.notify();
            return;
        }
        if action == ShortcutAction::TranslationLayer && modifiers.shift {
            recording.error = Some(shortcut_text("⇧ 已用于整窗翻译"));
            cx.notify();
            return;
        }
        let shortcut = Shortcut::new(
            ShortcutModifiers {
                control: modifiers.control,
                option: modifiers.alt,
                shift: modifiers.shift,
                command: modifiers.platform,
            },
            shortcut_key(&key),
        );
        if !services::supports_shortcut(&shortcut) {
            recording.error = Some("请换一个可用的按键".into());
            cx.notify();
            return;
        }
        self.set_shortcut(action, Some(shortcut), cx);
    }

    /// The Actions tab's keys. Returns whether the key was consumed.
    fn handle_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.to_ascii_lowercase();
        let modifiers = event.keystroke.modifiers;
        let command = primary_modifier(modifiers);
        // Tab shortcuts follow the order of the toolbar.
        if command && !modifiers.shift && !modifiers.alt {
            let digits = ["1", "2", "3", "4", "5", "6"];
            if let Some(index) = digits.iter().position(|digit| *digit == key) {
                window.focus(&self.focus_handle);
                self.select_tab(SettingsTab::from_index(index as u8), cx);
                return true;
            }
        }
        if self
            .tab
            .waits_for_credentials(self.model.read(cx).credentials)
        {
            return false;
        }
        if key == "tab" && !command && !modifiers.control && !modifiers.alt {
            if modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            return true;
        }
        if command && !modifiers.shift && !modifiers.alt && key == "s" {
            // ⌘S saves the current page or re-checks a clean model form.
            self.save_tab(window, cx);
            return true;
        }
        if command
            && !modifiers.shift
            && !modifiers.alt
            && key == "enter"
            && matches!(self.tab, SettingsTab::Actions | SettingsTab::OpenService)
        {
            if self.tab == SettingsTab::OpenService {
                self.run_endpoint_test(cx);
            } else {
                self.run_preview(cx);
            }
            return true;
        }
        if command && key == "z" {
            self.undo(cx);
            return true;
        }
        if command && (key == "backspace" || key == "delete") && self.tab == SettingsTab::Actions {
            self.delete_action(cx);
            return true;
        }
        if modifiers.alt && !command && self.tab == SettingsTab::Actions {
            match key.as_str() {
                "left" => {
                    self.move_action(-1, cx);
                    return true;
                }
                "right" => {
                    self.move_action(1, cx);
                    return true;
                }
                _ => {}
            }
        }
        if key == "escape" {
            if self.tab == SettingsTab::OpenService {
                if self.open_test.is_some() || self.service_check.is_some() {
                    self.clear_open_test();
                    cx.notify();
                    return true;
                }
                if self.open_section != open_service::OpenSection::Overview
                    && !self.is_open_service_dirty(cx)
                {
                    self.select_open_section(open_service::OpenSection::Overview, cx);
                    return true;
                }
            }
            if self.tab == SettingsTab::Actions {
                if self.is_dirty(cx) {
                    self.discard(cx);
                } else if self.preview.as_ref().is_some_and(PreviewRecord::is_running) {
                    self.stop_preview(cx);
                }
                return true;
            }
            if !self.dirty_forms(cx).is_empty() {
                self.discard_forms(cx);
                return true;
            }
        }
        false
    }

    fn set_shortcut(
        &mut self,
        action: ShortcutAction,
        shortcut: Option<Shortcut>,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.model.read(cx).settings.clone();
        settings.set_shortcut(action, shortcut.clone());
        if !settings.has_valid_shortcuts() {
            let conflict = "这个组合已被占用，换一个";
            if let Some(recording) = self.recording.as_mut().filter(|r| r.action == action) {
                recording.error = Some(conflict.into());
            } else {
                self.fail(conflict);
            }
            cx.notify();
            return;
        }
        if let Err(error) = self.model.read(cx).store.save(&settings) {
            self.fail(format!("快捷键保存失败，{error}"));
            cx.notify();
            return;
        }
        self.model.update(cx, |state, cx| {
            state.settings = settings.clone();
            cx.notify();
        });
        services::reregister_hotkeys(&settings);
        self.recording = None;
        self.clear_hint(cx);
        cx.notify();
    }

    fn toggle_launch_at_login(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.model.read(cx).settings.launch_at_login;
        if let Err(error) = crate::login_item::set_enabled(enabled) {
            self.fail(format!("开机启动设置失败：{error}"));
            cx.notify();
            return;
        }
        self.model.update(cx, |state, cx| {
            state.settings.launch_at_login = enabled;
            let _ = state.store.save(&state.settings);
            cx.notify();
        });
        self.clear_hint(cx);
    }

    fn grant_accessibility(&mut self, cx: &mut Context<Self>) {
        self.clear_hint(cx);
        self.permission_request = Some(Permission::Accessibility);
        crate::platform::permissions::request_accessibility();
        cx.notify();
    }

    fn grant_screen_recording(&mut self, cx: &mut Context<Self>) {
        self.clear_hint(cx);
        self.permission_request = Some(Permission::ScreenRecording);
        crate::platform::permissions::request_screen_recording();
        cx.notify();
    }

    fn open_feedback(&mut self, cx: &mut Context<Self>) {
        cx.open_url("https://github.com/codephage2020/RiboTran/issues/new");
        cx.notify();
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Closing the window in the middle of a recording must hand the global shortcuts back,
/// or every entry would stay dead until the next configuration change.
impl Drop for SettingsView {
    fn drop(&mut self) {
        if let Some(job) = &self.preparation {
            job.cancel.store(true, Ordering::Relaxed);
        }
        if self.recording.take().is_some() {
            // No App here, so read what is on disk; the recording never wrote anything.
            let settings = ribotran_core::store::Store::new()
                .load()
                .unwrap_or_default();
            services::reregister_hotkeys(&settings);
        }
        if let Some(cancel) = &self.preview_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.model.read(cx).settings.clone();
        if crate::platform::app::is_frontmost() {
            let current = read_permissions();
            if current != self.permissions {
                self.permissions = current;
                self.permission_request = None;
            }
        }
        let accessibility = self.permissions.0;
        let screen_recording = self.permissions.1;
        let theme = theme(window.appearance());
        self.service_results.invalidate_if_changed(&settings);
        if self
            .open_test_settings
            .as_ref()
            .is_some_and(|saved| saved != &settings)
        {
            self.clear_open_test();
        }
        // External edits refresh clean forms and never overwrite a draft.
        let revision = self.model.read(cx).config_revision;
        if revision != self.seen_config_revision {
            self.seen_config_revision = revision;
            self.service_results = Default::default();
            self.clear_open_test();
            if self.started {
                let model_dirty = self.is_model_dirty(cx);
                let open_dirty = self.is_open_service_dirty(cx);
                if model_dirty || open_dirty {
                    self.fail("配置文件已被外部修改，保存会覆盖对应设置。");
                }
                cx.defer_in(window, move |this, _, cx| {
                    if !model_dirty {
                        this.load_model_form(cx);
                    }
                    if !open_dirty {
                        this.load_open_service_form(cx);
                    }
                });
            }
        }
        // The window title tracks the tab, so the Window menu and VoiceOver agree with it.
        if window.window_title() != self.tab.title() {
            window.set_window_title(self.tab.title());
        }

        let access = self.model.read(cx).credentials;
        let loading = self.tab.waits_for_credentials(access);
        let (controls, message) = if loading {
            (
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(ui::CAPTION))
                    .text_color(theme.text_secondary)
                    .child(crate::pine::activity("keychain-settings", theme.dark))
                    .child(CREDENTIAL_WAIT),
                None,
            )
        } else {
            self.page_feedback(&theme, cx)
        };
        // Reserve the footer's first line so a validation hint leaves the add button accessible.
        let footer = if message.is_some() {
            ui::CAPTION_LINE + 24.
        } else {
            0.
        };
        let viewport = f32::from(window.viewport_size().height) - footer;
        let body = match self.tab {
            SettingsTab::Translate => self.translate_tab(&theme, &settings, viewport, cx),
            SettingsTab::Actions => self.actions_tab(&theme, &settings, viewport, cx),
            SettingsTab::Speech => self.speech_tab(&theme, &settings, viewport, cx),
            SettingsTab::OpenService => self.open_service_tab(&theme, &settings, viewport, cx),
            SettingsTab::Triggers => {
                self.triggers_tab(&theme, &settings, accessibility, screen_recording, cx)
            }
            SettingsTab::About => self.about_tab(&theme, &settings, cx),
        };

        self.started = true;

        let workspace = body;
        div()
            .on_children_prepainted(|_, window, cx| accessible::publish(window, cx, false))
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(glass::tint(&theme))
            .text_color(theme.text_primary)
            .font_family(theme.ui_font.clone())
            .child(glass::horizon(&theme, 0.))
            .child(self.navigation(&theme, controls, cx))
            .child(
                div()
                    .id(gpui::ElementId::Name(
                        format!("settings-body-{}", self.tab.key()).into(),
                    ))
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .when(self.tab == SettingsTab::Actions, |el| {
                        el.track_scroll(&self.action_scroll)
                    })
                    .px(px(16.))
                    .pt(px(4.))
                    .pb(px(14.))
                    .child(fade_in(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .max_w(px(840.))
                            .mx_auto()
                            .when(loading, |el| el.opacity(0.55))
                            .child(workspace),
                        gpui::ElementId::Name(format!("settings-page-{}", self.tab.key()).into()),
                        FADE,
                    )),
            )
            .children(message)
            .children(self.picker.clone())
            // Navigation remains live, but editing a credential before the
            // existing key is known could silently pair it with a new endpoint.
            .when(loading, |root| {
                root.child(div().absolute().inset_0().top(px(56.)).occlude())
            })
    }
}

impl SettingsView {
    fn navigation(&self, t: &Theme, controls: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        let selected = self.tab;
        let lens_theme = t.clone();
        let width = 44.;
        let height = 32.;
        let gap = 2.;
        let tabs = div()
            .relative()
            .flex()
            .gap(px(gap))
            .child(Animated::position(
                "settings-lens",
                f32::from(selected.index()) * (width + gap),
                SWITCH,
                move |x| {
                    glass::raised(&lens_theme, height * 0.5)
                        .absolute()
                        .top_0()
                        .left(px(x))
                        .w(px(width))
                        .h(px(height))
                        .into_any_element()
                },
            ))
            .children(SettingsTab::ALL.map(|tab| {
                let active = tab == selected;
                let ink = if active {
                    t.accent_text
                } else {
                    t.text_secondary
                };
                div()
                    .id(gpui::ElementId::Name(
                        format!("settings-tab-{}", tab.key()).into(),
                    ))
                    .w(px(width))
                    .h(px(height))
                    .flex_shrink_0()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(tooltip(format!(
                        "{}  {}{}",
                        tab.title(),
                        ui::PRIMARY_MOD,
                        tab.index() + 1
                    )))
                    .cursor_pointer()
                    .when(!active, |el| el.hover(|s| s.bg(t.surface_dim)))
                    .active(|s| s.opacity(ui::PRESS))
                    .map(|el| {
                        accessible::button(
                            el,
                            format!(
                                "{}设置{}",
                                tab.title(),
                                if active { "，已选中" } else { "" }
                            ),
                            cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus_handle);
                                this.select_tab(tab, cx);
                            }),
                        )
                    })
                    .child(glyph(tab.icon(), 18., ink))
            }));
        // Equal drag regions keep the tabs centered even as the page title changes.
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(px(56.))
            .child(
                div().flex().flex_1().h_full().child(
                    glass::drag_region()
                        .pl(px(if cfg!(target_os = "macos") { 90. } else { 20. }))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(17.))
                                .child(selected.title()),
                        ),
                ),
            )
            .child(glass::rail(t).flex_shrink_0().child(tabs))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .h_full()
                    .items_center()
                    .child(glass::drag_region())
                    .child(controls.mr(px(16.))),
            )
    }

    fn page_credential_issue(&self, cx: &App) -> Option<keychain::KeychainError> {
        let state = self.model.read(cx);
        let issues = &state.credential_issues;
        let selected = |kind| {
            self.selected_services
                .get(&kind)
                .and_then(|id| issues.for_service(kind, id))
        };
        match self.tab {
            SettingsTab::Translate if self.recognition_open => selected(ServiceKind::Recognize),
            SettingsTab::Translate => selected(ServiceKind::Translate),
            SettingsTab::Speech => selected(ServiceKind::Tts),
            SettingsTab::Actions => selected(ServiceKind::Collection).or_else(|| {
                let engine = crate::writing::resolve(&state.settings, true, false);
                issues
                    .model
                    .filter(|_| engine == Some(WritingService::Model))
            }),
            SettingsTab::OpenService if state.settings.server_auth_required => issues.token,
            _ => None,
        }
    }

    fn retry_page_credentials(&mut self, cx: &mut Context<Self>) {
        if self.model.read(cx).credentials != CredentialAccess::Denied {
            return;
        }
        self.credential_attempt += 1;
        self.hint = None;
        self.model
            .update(cx, |state, cx| state.retry_credentials(cx));
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn open_keychain_button(&self, cx: &Context<Self>) -> TextButton {
        TextButton::new("open-keychain", "打开钥匙串")
            .keyboard()
            .on_click(cx.listener(|_, _, _, cx| {
                // Only open Apple's utility. Never lock the login keychain,
                // change its access rules, or ask for a password in our UI.
                let task = cx.background_executor().spawn(async {
                    std::process::Command::new("/usr/bin/open")
                        .args(["-b", "com.apple.keychainaccess"])
                        .status()
                });
                cx.spawn(async move |view, cx: &mut AsyncApp| {
                    if !task.await.is_ok_and(|status| status.success()) {
                        let _ = view.update(cx, |view, cx| {
                            view.fail("请用聚焦搜索打开「钥匙串访问」。");
                            cx.notify();
                        });
                    }
                })
                .detach();
            }))
    }

    /// Keep the form at a stable height while editing. Short confirmations and
    /// actions share the title bar. Longer guidance and errors get their own line.
    fn page_feedback(
        &self,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> (gpui::Div, Option<gpui::AnyElement>) {
        let dirty = self.dirty_forms(cx);
        let unsaved = !dirty.is_empty();
        let recording = self.recording.is_some();
        let undo = self.tab == SettingsTab::Actions && self.undo.is_some();
        let model_open = self.model_is_open();
        let model_dirty = dirty.contains(&Form::Model);
        let checking = model_open && self.model.read(cx).check_running;
        let mut message = bar_message(self.hint.as_ref(), unsaved, recording, self.page_status(cx));
        let mut controls = div().flex().items_center().gap_1().min_w(px(0.));

        if recording {
            controls = controls.child(
                TextButton::new("cancel-recording", "取消")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_recording(cx))),
            );
        } else if unsaved {
            let save_label = if model_open && model_dirty {
                "保存并检查"
            } else {
                "保存"
            };
            controls = controls
                .child(
                    TextButton::new("discard-forms", "放弃")
                        .on_click(cx.listener(|this, _, _, cx| this.discard_forms(cx))),
                )
                .child(
                    TextButton::new("save-tab", save_label)
                        .icon("icons/check.svg")
                        .variant(TextButtonVariant::Primary)
                        .disabled(checking && model_dirty)
                        .on_click(cx.listener(|this, _, window, cx| this.save_tab(window, cx))),
                );
        } else if let Some(error) = self.page_credential_issue(cx) {
            let title = if self.tab == SettingsTab::OpenService {
                "访问令牌"
            } else {
                "密钥"
            };
            if self.model.read(cx).credentials == CredentialAccess::Pending {
                controls = controls
                    .child(crate::pine::activity("retrying-keychain", theme.dark))
                    .child(CREDENTIAL_WAIT);
                message = None;
            } else {
                let prefix = if self.credential_attempt == 0 {
                    format!("{title}读取失败")
                } else {
                    format!("第 {} 次重试失败", self.credential_attempt)
                };
                if self
                    .hint
                    .as_ref()
                    .is_none_or(|hint| !hint.visible_while_dirty)
                {
                    message = Some(format!("{prefix} · {}", error.guidance()));
                }
                #[cfg(target_os = "macos")]
                if error.can_open_keychain() {
                    controls = controls.child(self.open_keychain_button(cx));
                }
                controls = controls.child(
                    TextButton::new("retry-keychain", format!("重试读取{title}"))
                        .icon("icons/retry.svg")
                        .keyboard()
                        .on_click(cx.listener(|this, _, _, cx| this.retry_page_credentials(cx))),
                );
            }
        } else if self.credential_attempt > 0 && !checking {
            let feedback = if self.tab == SettingsTab::OpenService {
                if self.model.read(cx).server_token.is_empty() {
                    "尚未保存访问令牌"
                } else {
                    "已读取访问令牌"
                }
            } else if model_open && self.model.read(cx).api_key.is_empty() {
                "尚未保存模型密钥"
            } else {
                "已恢复密钥访问"
            };
            controls = controls.child(
                div()
                    .text_size(px(ui::CAPTION))
                    .text_color(theme.text_secondary)
                    .child(feedback),
            );
            message = None;
        } else if undo {
            controls = controls.child(
                TextButton::new("undo", shortcut_text("撤销 ⌘Z"))
                    .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
            );
        } else if checking {
            controls = controls
                .text_size(px(ui::CAPTION))
                .text_color(theme.text_secondary)
                .child(crate::pine::activity("model-check-wait", theme.dark))
                .child("检查中");
            if self.hint.is_none() {
                message = None;
            }
        } else if self
            .hint
            .as_ref()
            .is_none_or(|hint| !hint.visible_while_dirty)
            && message
                .as_ref()
                .is_some_and(|text| text.chars().count() <= 12)
            && let Some(text) = message.take()
        {
            controls = controls.child(fade_in(
                div()
                    .text_size(px(ui::CAPTION))
                    .text_color(theme.text_secondary)
                    .child(text.clone()),
                gpui::ElementId::Name(format!("confirmation-{text}").into()),
                FADE,
            ));
        }
        let footer = message.map(|text| {
            let id = gpui::ElementId::Name(format!("bar-message-{text}").into());
            fade_in(
                glass::pane(theme)
                    .flex_shrink_0()
                    .mx(px(16.))
                    .mb(px(10.))
                    .px(px(12.))
                    .py(px(7.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(glyph("icons/info.svg", 15., theme.text_secondary))
                    .map(|el| accessible::description(el, text.clone()))
                    .child(
                        div()
                            .id("settings-message")
                            .flex_1()
                            .min_w(px(0.))
                            .max_h(px(54.))
                            .overflow_y_scroll()
                            .text_size(px(ui::CAPTION))
                            .line_height(px(ui::CAPTION_LINE))
                            .text_color(theme.text_secondary)
                            .child(text),
                    ),
                id,
                FADE,
            )
        });
        (controls, footer)
    }

    fn choose_writing_model(
        &mut self,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.model.read(cx).settings.writing_service;
        let choices = WritingService::ALL
            .into_iter()
            .filter(|engine| *engine != WritingService::System || crate::local_ai::available())
            .map(|engine| {
                Choice::new(engine.id(), engine.label())
                    .checked(current == engine)
                    .detail(match engine {
                        WritingService::Auto
                            if self.model.read(cx).settings.is_model_service_complete(true) =>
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
                        state.store.save(&next)?;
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
                                this.recognition_open = false;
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
                    this.recognition_open = false;
                    this.select_tab(SettingsTab::Translate, cx);
                    this.select_definition(ServiceKind::Translate, MODEL_SERVICE, cx);
                }),
            ));
        }
        control.into_any_element()
    }

    fn actions_tab(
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
        let dirty = self.is_dirty(cx);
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
    fn paper(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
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

    /// The 触发 page: the four global shortcuts, then when the panel and the bar appear.
    fn triggers_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        accessibility: bool,
        screen_recording: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let rows = [
            (
                "显示 RiboTran",
                "用默认动作处理选中文字".to_string(),
                ShortcutAction::ShowPanel,
                Shortcut::SHOW_DEFAULT,
            ),
            (
                "截图翻译",
                "框选屏幕文字并翻译".to_string(),
                ShortcutAction::CaptureText,
                Shortcut::CAPTURE_DEFAULT,
            ),
            (
                "原处翻译",
                format!("翻译指针处的段落，加 {} 译整窗", crate::theme::SHIFT_MOD),
                ShortcutAction::TranslationLayer,
                Shortcut::LAYER_DEFAULT,
            ),
            (
                "改进并替换",
                "润色选中文字并写回原处".to_string(),
                ShortcutAction::ImproveSelection,
                Shortcut::IMPROVE_DEFAULT,
            ),
        ];
        let recording = self.recording.as_ref();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                glass::pane(theme)
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(group_title(theme, "全局快捷键"))
                    .child(div().flex().flex_col().children(rows.into_iter().map(
                        |(label, detail, action, default)| {
                            let current = settings.shortcut_for(action).cloned();
                            let value = current
                                .as_ref()
                                .map(crate::panel::shortcut_glyphs)
                                .unwrap_or_else(|| "未设置".to_string());
                            let active = recording.filter(|r| r.action == action);
                            let is_recording = active.is_some();
                            let error = active.and_then(|r| r.error.as_deref());
                            let can_restore = current
                                .as_ref()
                                .is_none_or(|current| current.configuration_text() != default);
                            let missing_accessibility =
                                !accessibility && shortcut_needs_accessibility(action);
                            let missing_screen_recording =
                                !screen_recording && action == ShortcutAction::CaptureText;
                            let icon = match action {
                                ShortcutAction::ShowPanel => "icons/panel.svg",
                                ShortcutAction::CaptureText => "icons/scan.svg",
                                ShortcutAction::TranslationLayer => "icons/pointer.svg",
                                ShortcutAction::ImproveSelection => "icons/pen.svg",
                            };
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .py(px(3.))
                                .child(glyph(icon, 17., theme.accent_text))
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .min_w(px(0.))
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(94.))
                                                .flex_shrink_0()
                                                .text_size(px(ui::ROW_TITLE))
                                                .text_color(theme.text_primary)
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .text_size(px(ui::CAPTION))
                                                .line_height(px(ui::CAPTION_LINE))
                                                .text_color(if error.is_some() {
                                                    theme.accent_text
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .child(if let Some(error) = error {
                                                    error.to_owned()
                                                } else if is_recording {
                                                    shortcut_text("⌫ 不设置 · Esc 取消")
                                                } else {
                                                    detail
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .when(can_restore, |element| {
                                            element.child(
                                                TextButton::icon_only(
                                                    gpui::ElementId::Name(
                                                        format!("shortcut-reset-{}", action.key())
                                                            .into(),
                                                    ),
                                                    "icons/retry.svg",
                                                    "恢复默认快捷键",
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.reset_shortcut(action, cx)
                                                })),
                                            )
                                        })
                                        .when(missing_accessibility, |element| {
                                            element.child(
                                                TextButton::new(
                                                    gpui::ElementId::Name(
                                                        format!(
                                                            "permission-accessibility-{}",
                                                            action.key()
                                                        )
                                                        .into(),
                                                    ),
                                                    "授权辅助功能",
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.grant_accessibility(cx)
                                                })),
                                            )
                                        })
                                        .when(missing_screen_recording, |element| {
                                            element.child(
                                                TextButton::new(
                                                    gpui::ElementId::Name(
                                                        format!(
                                                            "permission-screen-recording-{}",
                                                            action.key()
                                                        )
                                                        .into(),
                                                    ),
                                                    "授权屏幕录制",
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.grant_screen_recording(cx)
                                                })),
                                            )
                                        })
                                        .child(
                                            glass::raised(theme, ui::RADIUS)
                                                .id(gpui::ElementId::Name(
                                                    format!("shortcut-{}", action.key()).into(),
                                                ))
                                                .min_w(px(92.))
                                                .h(px(30.))
                                                .px(px(8.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(ui::INNER_RADIUS))
                                                .when(is_recording, |element| {
                                                    element
                                                        .bg(theme.surface)
                                                        .border_1()
                                                        .border_color(theme.accent)
                                                })
                                                .when(!is_recording, |element| {
                                                    element.hover(|s| s.bg(theme.accent_soft))
                                                })
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if is_recording {
                                                    theme.text_tertiary
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.start_recording(action, cx)
                                                }))
                                                .child(if is_recording {
                                                    "按下新组合…".to_string()
                                                } else {
                                                    value
                                                }),
                                        ),
                                )
                        },
                    ))),
            )
            .child(
                glass::pane(theme)
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(group_title(theme, "自动触发"))
                    .child(settings_row(
                        theme,
                        "selection-bar",
                        "划词动作条",
                        "选中文字时在选区旁显示",
                        settings.selection_bar,
                        cx.listener(|this, _, _, cx| this.toggle_selection_bar(cx)),
                    ))
                    .child(settings_row(
                        theme,
                        "clipboard-monitor",
                        "剪贴板翻译",
                        "复制文字后打开翻译面板",
                        settings.clipboard_monitor,
                        cx.listener(|this, _, _, cx| this.toggle_clipboard_monitor(cx)),
                    ))
                    .child(settings_row(
                        theme,
                        "launch-at-login",
                        "开机启动",
                        "登录时启动 RiboTran",
                        settings.launch_at_login,
                        cx.listener(|this, _, _, cx| this.toggle_launch_at_login(cx)),
                    )),
            )
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum Permission {
    Accessibility,
    ScreenRecording,
}

// A repeated request may return without another macOS prompt. Keep the next step
// visible for the permission the user actually clicked.
fn permission_guide(
    permissions: (bool, bool),
    requested: Option<Permission>,
) -> Option<&'static str> {
    match (permissions, requested) {
        ((true, true), _) => None,
        ((false, true), _) | ((false, false), Some(Permission::Accessibility)) => {
            Some("请在系统设置 → 隐私与安全性 → 辅助功能中开启 RiboTran。")
        }
        ((true, false), _) | ((false, false), Some(Permission::ScreenRecording)) => {
            Some("请在系统设置 → 隐私与安全性 → 屏幕与系统录音中开启 RiboTran，然后重启应用。")
        }
        ((false, false), None) => Some("划词需要辅助功能权限，截图翻译需要屏幕录制权限。"),
    }
}

fn read_permissions() -> (bool, bool) {
    (
        crate::platform::permissions::accessibility_trusted(),
        crate::platform::permissions::screen_recording_trusted(),
    )
}

/// `CFBundleShortVersionString` of the running bundle, or the crate version when the
/// binary is not inside one.
fn bundle_version() -> String {
    // The plist is the single source of truth for a packaged build; a development binary
    // has no bundle, so it reports the crate version instead.
    if let Some(version) = crate::platform::app::bundle_short_version() {
        return version;
    }
    env!("CARGO_PKG_VERSION").to_string()
}

fn shortcut_text(text: &str) -> String {
    #[cfg(target_os = "macos")]
    {
        text.to_string()
    }
    #[cfg(target_os = "windows")]
    {
        let mut label = String::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '⌘' => label.push_str("Ctrl"),
                '⌥' => label.push_str("Alt"),
                '⇧' => label.push_str("Shift"),
                '⌃' => label.push_str("Win"),
                '⌫' => label.push_str("Backspace"),
                '↵' => label.push_str("Enter"),
                _ => label.push(ch),
            }
            // A standalone modifier in a validation hint has no following key.
            if matches!(ch, '⌘' | '⌥' | '⇧' | '⌃')
                && chars
                    .peek()
                    .is_some_and(|c| !c.is_whitespace() && *c != '、')
            {
                label.push('+');
            }
        }
        label
    }
}

/// One labelled switch in a settings list.
fn settings_row(
    theme: &Theme,
    id: &'static str,
    label: &str,
    detail: &str,
    enabled: bool,
    listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(32.))
        .rounded(px(ui::INNER_RADIUS))
        .cursor_pointer()
        .hover(|style| style.bg(theme.surface_dim))
        .on_click(listener)
        .child(
            div()
                .w(px(123.))
                .flex_shrink_0()
                .text_size(px(ui::ROW_TITLE))
                .text_color(theme.text_primary)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(ui::CAPTION))
                .line_height(px(ui::CAPTION_LINE))
                .text_color(theme.text_secondary)
                .child(detail.to_string()),
        )
        .child(toggle_switch(theme, id, enabled))
        .into_any_element()
}

/// One row of the model form: label, control, and an optional line of help underneath.
fn select_control(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    value: impl Into<gpui::SharedString>,
) -> gpui::Stateful<gpui::Div> {
    glass::raised(t, ui::RADIUS)
        .id(id)
        .h(px(ui::BUTTON_HEIGHT))
        .flex()
        .items_center()
        .flex_1()
        .min_w(px(0.))
        .gap_2()
        .px(px(12.))
        .cursor_pointer()
        .hover(|s| s.bg(t.accent_soft))
        .active(|s| s.opacity(ui::PRESS))
        .text_size(px(ui::LABEL))
        .text_color(t.text_primary)
        .child(div().flex_1().min_w(px(0.)).truncate().child(value.into()))
        .child(glyph("icons/chevron-down.svg", 14., t.accent_text))
}

fn field_row(
    theme: &Theme,
    label: &str,
    control: impl IntoElement + 'static,
    detail: Option<String>,
) -> gpui::AnyElement {
    field_row_with_width(theme, label, 62., control, detail)
}

fn field_row_with_width(
    theme: &Theme,
    label: &str,
    width: f32,
    control: impl IntoElement + 'static,
    detail: Option<String>,
) -> gpui::AnyElement {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap_2()
        .child(
            div()
                .w(px(width))
                .flex_shrink_0()
                .pt(px(5.))
                .text_size(px(ui::LABEL))
                .text_color(theme.text_secondary)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_1()
                .child(control)
                .when_some(detail, |element, detail| {
                    element.child(
                        div()
                            .text_size(px(ui::CAPTION))
                            .line_height(px(ui::CAPTION_LINE))
                            .text_color(theme.text_tertiary)
                            .child(detail),
                    )
                }),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Line,
    Search,
    Json,
    Origins,
    Prompt,
}

#[derive(IntoElement)]
struct Field {
    input: Entity<TextArea>,
    kind: FieldKind,
}

impl RenderOnce for Field {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(window.appearance());
        let target = self.input.clone();
        let focused = target.read(cx).focus_handle(cx).is_focused(window);
        let shell = glass::well(&theme, ui::RADIUS, focused)
            .px(px(11.))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                target.read(cx).focus(window)
            });
        match self.kind {
            FieldKind::Json => shell
                .h(px(96.))
                .py(px(6.))
                .font_family(theme.mono_font)
                .text_size(px(ui::CAPTION))
                .line_height(px(ui::CAPTION_LINE)),
            FieldKind::Origins => shell
                .h(px(72.))
                .py(px(6.))
                .font_family(theme.mono_font)
                .text_size(px(ui::CAPTION))
                .line_height(px(ui::CAPTION_LINE)),
            FieldKind::Prompt => shell
                .min_h(px(110.))
                .py(px(6.))
                .text_size(px(14.))
                .line_height(px(22.)),
            FieldKind::Line | FieldKind::Search => shell
                .h(px(ui::BUTTON_HEIGHT))
                .py(px(2.))
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(ui::LABEL))
                .line_height(px(ui::LABEL_LINE))
                .when(self.kind == FieldKind::Search, |el| {
                    el.child(
                        gpui::svg()
                            .path("icons/search.svg")
                            .size(px(13.))
                            .text_color(theme.text_secondary),
                    )
                }),
        }
        .child(self.input)
    }
}

fn auth_options() -> [(Option<ModelAuthentication>, &'static str); 5] {
    [
        (None, "随格式"),
        (Some(ModelAuthentication::Bearer), "Bearer"),
        (Some(ModelAuthentication::XApiKey), "x-api-key"),
        (Some(ModelAuthentication::ApiKey), "api-key"),
        (Some(ModelAuthentication::None), "不发送"),
    ]
}

fn auth_display(auth: ModelAuthentication) -> &'static str {
    match auth {
        ModelAuthentication::Bearer => "Bearer",
        ModelAuthentication::XApiKey => "x-api-key",
        ModelAuthentication::ApiKey => "api-key",
        ModelAuthentication::None => "不发送",
    }
}

fn headers_value(model: &ModelConfig) -> Value {
    Value::Object(
        model
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// JSON as the form shows it; an empty object is an empty field, so its placeholder shows.
fn json_text(value: &Value) -> String {
    if value.as_object().is_some_and(|object| object.is_empty()) {
        String::new()
    } else {
        serde_json::to_string_pretty(value).unwrap_or_default()
    }
}

/// Whether the field text means the same JSON as the saved value. Whitespace does not count.
fn json_matches(text: &str, expected: &Value) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return expected.as_object().is_some_and(|object| object.is_empty());
    }
    serde_json::from_str::<Value>(text)
        .map(|value| value == *expected)
        .unwrap_or(false)
}

fn group_title(theme: &Theme, text: &str) -> impl IntoElement {
    div()
        .text_size(px(14.5))
        .line_height(px(21.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_primary)
        .child(text.to_string())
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

fn can_clear_saved_api_key(has_key: bool, has_draft: bool) -> bool {
    has_key && !has_draft
}

fn shortcut_needs_accessibility(action: ShortcutAction) -> bool {
    matches!(
        action,
        ShortcutAction::ShowPanel
            | ShortcutAction::TranslationLayer
            | ShortcutAction::ImproveSelection
    )
}

fn shortcut_key(key: &str) -> String {
    let key = key.to_ascii_lowercase();
    let mapped = match key.as_str() {
        "enter" => "return",
        "esc" => "escape",
        "del" => "delete",
        other => other,
    };
    mapped.to_string()
}

impl SettingsView {
    /// The model service as one row of the 翻译 list: its own form, in place, so choosing
    /// 「大模型」 does not send the user to another page.
    fn model_detail(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let has_key = !self.model.read(cx).api_key.is_empty();
        let denied = self.model.read(cx).credential_issues.model.is_some();
        let in_use = settings.translate_service == MODEL_SERVICE
            && (settings.is_model_service_complete(has_key || denied)
                || crate::api::is_local(settings, ServiceKind::Translate, MODEL_SERVICE));
        let grid = self.can_offer_presets(cx);
        let label = self.preset_label(cx);
        let custom = self.custom_model || label.is_none();
        let can_go_back = !grid
            && !self.is_model_dirty(cx)
            && !has_key
            && settings.model == ModelConfig::default();
        let title = if grid {
            "选择模型"
        } else if custom {
            "自定义连接"
        } else {
            "模型连接"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .when(can_go_back, |row| {
                        row.child(
                            TextButton::icon_only(
                                "return-presets",
                                "icons/previous.svg",
                                "返回模型列表",
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.load_model_form(cx);
                                    window.focus(&this.focus_handle);
                                    cx.notify();
                                },
                            )),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(ui::ROW_TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when(in_use && !grid && !self.is_model_dirty(cx), |el| {
                        el.child(in_use_mark(theme, "默认翻译"))
                    })
                    .when(
                        !grid
                            && !denied
                            && !self.using_local_model(cx)
                            && self.dirty_forms(cx).is_empty(),
                        |row| {
                            row.child(
                                TextButton::icon_only(
                                    "check-model",
                                    "icons/retry.svg",
                                    "检查模型连接",
                                )
                                .disabled(self.model.read(cx).check_running)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.save_tab(window, cx)),
                                ),
                            )
                        },
                    )
                    .when(!in_use, |el| {
                        el.child(
                            TextButton::new("model-as-default", "设为默认翻译")
                                .keyboard()
                                .disabled(
                                    self.is_model_dirty(cx)
                                        || (!self.model.read(cx).model_configured()
                                            && !self.using_local_model(cx)),
                                )
                                .icon("icons/check.svg")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_primary_service(
                                        ServiceKind::Translate,
                                        MODEL_SERVICE.into(),
                                        cx,
                                    )
                                })),
                        )
                    })
                    .when(grid && crate::local_ai::available(), |row| {
                        row.child(
                            TextButton::icon_only("custom-model", "icons/pen.svg", "自定义连接")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.select_preset("", window, cx)
                                })),
                        )
                    }),
            )
            .when(grid, |view| view.child(self.provider_grid(theme, cx)))
            .when(!grid && !custom, |view| {
                view.child(field_row(
                    theme,
                    "模型",
                    select_control(theme, "model-preset", label.unwrap_or_default())
                        .on_click(cx.listener(Self::choose_preset)),
                    self.endpoint_input
                        .read(cx)
                        .text()
                        .trim()
                        .split('/')
                        .nth(2)
                        .map(|host| format!("保存时连接 {host}")),
                ))
            })
            .when(!grid && custom, |view| {
                view.child(field_row(
                    theme,
                    "端点",
                    Field {
                        input: self.endpoint_input.clone(),
                        kind: FieldKind::Line,
                    }
                    .into_any_element(),
                    None,
                ))
                .child(field_row(
                    theme,
                    "模型",
                    Field {
                        input: self.model_name_input.clone(),
                        kind: FieldKind::Line,
                    }
                    .into_any_element(),
                    None,
                ))
            })
            .when(!grid, |view| {
                view.child(field_row(
                    theme,
                    "API Key",
                    self.key_control(has_key, cx),
                    if self.model.read(cx).credential_issues.model.is_some() {
                        Some("请先重试读取已保存的密钥。".into())
                    } else {
                        has_key.then(|| "留空沿用已保存的密钥。".to_string())
                    },
                ))
                .child(self.advanced_section(theme, cx))
            })
            .into_any_element()
    }

    fn format_segments(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let current = self.format_draft;
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(ModelRequestFormat::ALL.into_iter().map(|format| {
                TextButton::new(
                    gpui::ElementId::Name(format!("model-format-{}", format.as_str()).into()),
                    format.display_name(),
                )
                .variant(TextButtonVariant::Segment)
                .selected(current == format)
                .on_click(cx.listener(move |this, _, _, cx| this.set_format_draft(format, cx)))
            }))
            .into_any_element()
    }

    fn auth_segments(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let current = self.auth_draft;
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(auth_options().into_iter().map(|(auth, label)| {
                TextButton::new(
                    gpui::ElementId::Name(
                        format!(
                            "model-auth-{}",
                            auth.map(ModelAuthentication::as_str).unwrap_or("format")
                        )
                        .into(),
                    ),
                    label,
                )
                .variant(TextButtonVariant::Segment)
                .selected(current == auth)
                .on_click(cx.listener(move |this, _, _, cx| this.set_auth_draft(auth, cx)))
            }))
            .into_any_element()
    }

    fn key_control(&mut self, has_key: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let has_draft = !self.key_input.read(cx).text().trim().is_empty();
        let placeholder = if self.model.read(cx).credential_issues.model.is_some() {
            "等待读取已保存的密钥"
        } else if has_key {
            "已保存"
        } else {
            "粘贴 API Key"
        };
        self.key_input
            .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div().flex_1().min_w(px(0.)).child(
                    Field {
                        input: self.key_input.clone(),
                        kind: FieldKind::Line,
                    }
                    .into_any_element(),
                ),
            )
            .when(can_clear_saved_api_key(has_key, has_draft), |element| {
                element.child(
                    TextButton::new("delete-key", "清除")
                        .on_click(cx.listener(|this, _, _, cx| this.delete_api_key(cx))),
                )
            })
            .into_any_element()
    }

    fn advanced_section(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let open = self.advanced_open;
        let auth_hint = format!(
            "随格式时使用 {}。",
            auth_display(self.format_draft.default_authentication())
        );
        let label = theme.text_secondary;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt(px(8.))
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("toggle-advanced")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .text_size(px(ui::CAPTION))
                    .text_color(label)
                    .cursor_pointer()
                    .px(px(4.))
                    .py(px(2.))
                    .rounded(px(ui::INNER_RADIUS))
                    .hover(|style| style.bg(theme.surface_dim))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advanced_open = !this.advanced_open;
                        cx.notify();
                    }))
                    .child(Animated::new(
                        gpui::ElementId::Name("chevron-advanced".into()),
                        open,
                        TURN,
                        move |v| {
                            gpui::svg()
                                .path("icons/chevron-down.svg")
                                .size(px(13.))
                                .text_color(label)
                                .with_transformation(Transformation::rotate(radians(
                                    (v - 1.) * std::f32::consts::FRAC_PI_2,
                                )))
                                .into_any_element()
                        },
                    ))
                    .child("高级"),
            )
            .when(open, |element| {
                element.child(fade_in(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(field_row(theme, "格式", self.format_segments(cx), None))
                        .child(field_row(
                            theme,
                            "认证",
                            self.auth_segments(cx),
                            Some(auth_hint),
                        ))
                        .child(field_row(
                            theme,
                            "请求头",
                            Field {
                                input: self.headers_input.clone(),
                                kind: FieldKind::Json,
                            }
                            .into_any_element(),
                            Some("JSON 对象，值都是字符串。".to_string()),
                        ))
                        .child(field_row(
                            theme,
                            "请求体",
                            Field {
                                input: self.body_input.clone(),
                                kind: FieldKind::Json,
                            }
                            .into_any_element(),
                            Some("JSON 对象，合并进请求体；null 会移除同名字段。".to_string()),
                        )),
                    gpui::ElementId::Name("advanced-fields".into()),
                    FADE,
                ))
            })
            .into_any_element()
    }
}

/// `2026-10-27 10:53:12` as `10:53`, so a check time reads without a date when it is today.
fn short_time(stamp: &str) -> String {
    let time = stamp.rsplit(' ').next().unwrap_or(stamp);
    let date = stamp.split(' ').next().unwrap_or("");
    let today = crate::state::now_string();
    if date == today.split(' ').next().unwrap_or("") {
        time.to_string()
    } else {
        format!("{date} {time}")
    }
}

impl SettingsView {
    /// The 翻译 page: what the two languages are, which engine does the work, and what
    /// reads a screenshot before it reaches that engine.
    fn translate_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        viewport: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let kind = if self.recognition_open {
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
            .when(!self.recognition_open && self.selected_id(ServiceKind::Translate).as_deref() == Some(MODEL_SERVICE)
                && !self.catalog_open.contains(&ServiceKind::Translate)
                && self.model.read(cx).credential_issues.model.is_none()
                && !self.model.read(cx).is_configured() && !crate::local_ai::available(), |view| {
                view.child(
                    glass::pane(theme).p(px(12.)).flex().items_center().gap_3()
                        .child(glyph("icons/globe.svg", 24., theme.accent_text))
                        .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap_1()
                            .child(group_title(theme, "选择翻译服务"))
                            .child(div().text_size(px(ui::CAPTION)).text_color(theme.text_secondary)
                                .child("Qwen3 在本机运行，需 Ollama。Google 会收到待译原文。")))
                        .child(TextButton::new("start-local", "设置 Qwen3").keyboard()
                            .variant(TextButtonVariant::Control)
                            .disabled(self.is_model_dirty(cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.recognition_open = false;
                                if this.save_catalog_entry(ServiceKind::Translate, "qwen3", false, cx) {
                                    this.say("检查模型后，点「设为默认翻译」即可翻译。");
                                }
                            })))
                        .child(TextButton::new("start-google", "使用 Google").keyboard()
                            .variant(TextButtonVariant::Control)
                            .disabled(self.is_model_dirty(cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.save_catalog_entry(ServiceKind::Translate, "google", true, cx) {
                                    this.recognition_open = false;
                                    this.say("已设为默认。选中文字后，用菜单里的「划词翻译」试一试。");
                                }
                            })))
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
    fn speech_tab(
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

    /// The services of one kind: a list of added rows, and the form of the open row beside
    /// it. The list ends with 「添加服务」, which turns the detail area into a catalog of
    /// the services not added yet.
    fn service_section(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        kind: ServiceKind,
        viewport: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let primary = primary_service_id(settings, kind);
        let state = self.model.read(cx);
        let model_ready = kind == ServiceKind::Translate
            && (settings.is_model_service_complete(
                !state.api_key.is_empty() || state.credential_issues.model.is_some(),
            ) || crate::api::is_local(settings, ServiceKind::Translate, MODEL_SERVICE));
        let is_default = |id: &str| {
            (id == primary && (id != MODEL_SERVICE || model_ready))
                || (kind == ServiceKind::Translate && id == settings.dictionary_service)
        };
        let selected = self.selected_id(kind);
        let mut list = div()
            .w(px(LIST_WIDTH))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .p(px(6.));

        if matches!(kind, ServiceKind::Translate | ServiceKind::Recognize) {
            let modes = [
                (ServiceKind::Translate, "引擎", "icons/translate.svg"),
                (ServiceKind::Recognize, "截图", "icons/scan.svg"),
            ];
            list = list.child(
                glass::rail(theme)
                    .mb(px(3.))
                    .justify_around()
                    .children(modes.map(|(mode, label, icon)| {
                        let draft = self.is_service_dirty(mode, cx)
                            || (mode == ServiceKind::Translate && self.is_model_dirty(cx));
                        let title = if draft && mode != kind {
                            format!("{label} •")
                        } else {
                            label.to_string()
                        };
                        TextButton::new(mode.key(), title)
                            .keyboard()
                            .icon(icon)
                            .variant(TextButtonVariant::Segment)
                            .selected(kind == mode)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.recognition_open = mode == ServiceKind::Recognize;
                                window.focus(&this.focus_handle);
                                this.clear_hint(cx);
                                cx.notify();
                            }))
                    })),
            );
        }

        // Long service lists scroll inside their column. Keep the mode switch and
        // add button reachable while the details remain next to the selected row.
        let added = added_definitions(settings, kind);
        let base = base_service_ids(kind);
        let outside_list = match kind {
            ServiceKind::Translate => 259.,
            ServiceKind::Recognize => 220.,
            ServiceKind::Tts | ServiceKind::Collection => 168.,
        };
        let list_height = (viewport - outside_list).max(SERVICE_ROW_HEIGHT);
        let scroll = self.service_scroll.entry(kind).or_insert_with(|| {
            let handle = gpui::ScrollHandle::new();
            if let Some(index) = base
                .iter()
                .copied()
                .chain(added.iter().map(|d| d.id))
                .position(|id| Some(id) == selected.as_deref())
            {
                // scroll_to_item needs a previous layout. Seed the first frame from
                // the fixed row size and reveal only as much of the list as needed.
                let bottom =
                    SERVICE_ROW_HEIGHT + index as f32 * (SERVICE_ROW_HEIGHT + SERVICE_ROW_GAP);
                handle.set_offset(gpui::point(px(0.), px((list_height - bottom).min(0.))));
            }
            handle
        });
        let mut rows = div()
            .id(gpui::ElementId::Name(
                format!("services-{}", kind.key()).into(),
            ))
            .max_h(px(list_height))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .flex()
            .flex_col()
            .gap(px(SERVICE_ROW_GAP));
        for id in base {
            let (name, note) = if *id == MODEL_SERVICE && !model_ready {
                ("大模型", "待配置")
            } else {
                base_row_text(kind, id)
            };
            let id_owned = id.to_string();
            rows = rows.child(service_row(
                theme,
                kind,
                ServiceRow {
                    id,
                    name,
                    note,
                    in_use: is_default(id),
                    read_failed: state.credential_issues.for_service(kind, id).is_some(),
                    selected: !self.catalog_open.contains(&kind)
                        && selected.as_deref() == Some(*id),
                },
                cx.listener(move |this, _, _, cx| {
                    this.select_definition(kind, &id_owned, cx);
                }),
            ));
        }
        for definition in added {
            let id = definition.id.to_string();
            let in_use = is_default(definition.id);
            let note = service_caption(definition);
            let name = match definition.id {
                "translategemma" => "TranslateGemma",
                _ => definition.name,
            };
            rows = rows.child(service_row(
                theme,
                kind,
                ServiceRow {
                    id: definition.id,
                    name,
                    note,
                    in_use,
                    read_failed: state
                        .credential_issues
                        .for_service(kind, definition.id)
                        .is_some(),
                    selected: !self.catalog_open.contains(&kind)
                        && selected.as_deref() == Some(definition.id),
                },
                cx.listener(move |this, _, _, cx| this.select_definition(kind, &id, cx)),
            ));
        }
        list = list.child(rows);
        if kind == ServiceKind::Translate {
            // 并行翻译 applies to the whole list, so it sits under it, not inside one row.
            let parallel = settings.parallel_translation;
            list = list.child(
                div()
                    .id("parallel-translation")
                    .px(px(9.))
                    .h(px(36.))
                    .rounded(px(ui::RADIUS))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .tooltip(tooltip("同时向已启用的翻译服务发送原文"))
                    .hover(|style| style.bg(theme.surface_dim))
                    .active(|style| style.opacity(ui::PRESS))
                    .tab_index(0)
                    .focus(|s| s.border_2().border_color(theme.accent))
                    .map(|el| {
                        accessible::button(
                            el,
                            if parallel {
                                "关闭并行翻译"
                            } else {
                                "开启并行翻译，同时向已启用的翻译服务发送原文"
                            },
                            cx.listener(|this, _, _, cx| this.toggle_parallel_translation(cx)),
                        )
                    })
                    .child(div().text_size(px(ui::ROW_TITLE)).child("并行翻译"))
                    .child(toggle_switch(theme, "parallel-translation", parallel)),
            );
        }
        let catalog_open = self.catalog_open.contains(&kind);
        let add_text = if catalog_open {
            theme.accent_text
        } else {
            theme.text_secondary
        };
        list = list.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("add-service-{}", kind.key()).into(),
                ))
                .relative()
                .text_size(px(ui::LABEL))
                .child(crate::components::selection(
                    gpui::ElementId::Name(format!("catalog-pill-{}", kind.key()).into()),
                    catalog_open,
                    theme,
                    ui::RADIUS,
                ))
                .px(px(9.))
                .h(px(36.))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_color(add_text)
                .rounded(px(ui::RADIUS))
                .cursor_pointer()
                .hover(|style| style.bg(theme.surface_dim))
                .active(|style| style.opacity(ui::PRESS))
                .tab_index(0)
                .focus(|s| s.border_2().border_color(theme.accent))
                .map(|el| {
                    accessible::button(
                        el,
                        if catalog_open {
                            "关闭服务目录"
                        } else {
                            "添加服务"
                        },
                        cx.listener(move |this, _, _, cx| {
                            // The row is the catalog's one open/close control.
                            if this.catalog_open.contains(&kind) {
                                this.close_catalog(kind, cx);
                            } else {
                                this.open_catalog(kind, cx);
                            }
                        }),
                    )
                })
                .child(
                    gpui::svg()
                        .path("icons/plus.svg")
                        .size(px(14.))
                        .text_color(add_text),
                )
                .child("添加服务"),
        );

        let detail = if catalog_open {
            Some(self.service_catalog(theme, settings, kind, cx))
        } else {
            selected
                .filter(|id| !id.is_empty())
                .map(|id| self.service_detail(theme, settings, kind, &id, cx))
        };

        glass::pane(theme)
            .flex()
            .when(detail.is_none(), |row| row.w(px(LIST_WIDTH)))
            .child(list)
            .when_some(detail, |element, detail| {
                let key = if catalog_open {
                    "catalog".to_string()
                } else {
                    self.selected_id(kind).unwrap_or_default()
                };
                element.child(fade_in(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .my(px(12.))
                        .border_l_1()
                        .border_color(theme.border)
                        .px(px(16.))
                        .child(detail),
                    gpui::ElementId::Name(format!("service-detail-{}-{key}", kind.key()).into()),
                    FADE,
                ))
            })
            .into_any_element()
    }

    /// The add-service catalog: search, then every service this list does not show yet,
    /// grouped into free interfaces and ones that need an account.
    fn service_catalog(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        kind: ServiceKind,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let query = self
            .catalog_search_input
            .get(&kind)
            .map(|input| input.read(cx).text())
            .unwrap_or_default();
        let query = query.trim().to_lowercase();
        let groups = catalog_groups(kind);
        let added = added_definitions(settings, kind);
        let mut column = div().flex().flex_col().gap_4();
        let mut found_any = false;
        for group in groups {
            let matches: Vec<&service::ServiceDefinition> = group
                .ids
                .iter()
                .filter_map(|id| service::definition(kind, id))
                .filter(|definition| self.translation_catalog.includes(definition))
                .filter(|definition| added.iter().all(|added| added.id != definition.id))
                .filter(|definition| {
                    query.is_empty()
                        || definition.id == query
                        || definition.name.to_lowercase().contains(&query)
                        || definition.note.to_lowercase().contains(&query)
                })
                .collect();
            if matches.is_empty() {
                continue;
            }
            found_any = true;
            let mut grid = div().flex().flex_row().flex_wrap().gap_2();
            for definition in matches {
                let id = definition.id.to_string();
                grid = grid.child(
                    glass::raised(theme, ui::RADIUS)
                        .id(gpui::ElementId::Name(
                            format!("catalog-{}-{}", kind.key(), definition.id).into(),
                        ))
                        .tab_index(0)
                        .focus(|s| s.border_2().border_color(theme.accent))
                        .px(px(12.))
                        .py(px(8.))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.accent_soft))
                        .active(|style| style.opacity(ui::PRESS))
                        .map(|el| {
                            accessible::button(
                                el,
                                format!(
                                    "添加{}，{}",
                                    definition.name,
                                    if definition.is_local() {
                                        "本机"
                                    } else {
                                        "外部"
                                    }
                                ),
                                cx.listener(move |this, _, _, cx| this.add_service(kind, &id, cx)),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(ui::LABEL))
                                .text_color(theme.text_primary)
                                .child(definition.name.to_string()),
                        ),
                );
            }
            column = column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_baseline()
                            .gap_2()
                            .child(group_title(theme, group.title))
                            .child(
                                div()
                                    .text_size(px(ui::CAPTION))
                                    .text_color(theme.text_tertiary)
                                    .child(group.note),
                            ),
                    )
                    .child(grid),
            );
        }
        if !found_any {
            column = column.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_tertiary)
                    .child(if query.is_empty() {
                        "可用服务均已添加。请在左侧列表选择。"
                    } else {
                        "没有符合的服务。"
                    }),
            );
        }

        div()
            .py(px(5.))
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_size(px(ui::ROW_TITLE))
                    .font_weight(FontWeight::MEDIUM)
                    .child(match (kind, self.translation_catalog) {
                        (ServiceKind::Translate, TranslationCatalog::Dictionaries) => {
                            "添加词典".to_owned()
                        }
                        (ServiceKind::Translate, TranslationCatalog::Translators) => {
                            "添加翻译服务".to_owned()
                        }
                        _ => format!("添加{}", kind.title()),
                    }),
            )
            .child(self.catalog_search_shell(kind, cx))
            .child(column)
            .into_any_element()
    }

    /// The catalog's search field: the find icon sits inside the shell, and the whole shell
    /// takes the click. The 「添加服务」 row above is the only way back out.
    fn catalog_search_shell(
        &mut self,
        kind: ServiceKind,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let input = self.catalog_input(kind, cx);
        Field {
            input,
            kind: FieldKind::Search,
        }
        .into_any_element()
    }

    fn service_detail(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        kind: ServiceKind,
        id: &str,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if kind == ServiceKind::Translate && id == MODEL_SERVICE {
            return self.model_detail(theme, settings, cx);
        }
        match service::definition(kind, id) {
            Some(definition) => self.service_editor(theme, settings, definition, cx),
            None => div().into_any_element(),
        }
    }

    fn service_editor(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        definition: &'static service::ServiceDefinition,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let kind = definition.kind;
        let entry = settings.service_entry(kind, definition.id);
        let dictionary = definition.is_dictionary();
        let primary = if dictionary {
            settings.dictionary_service == definition.id
        } else {
            primary_service_id(settings, kind) == definition.id
        };
        let secrets = self.model.read(cx).service_secrets.clone();
        let has_fields = !definition.fields.is_empty();

        let mut editor = div().py(px(2.)).flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(px(ui::ROW_TITLE))
                        .font_weight(FontWeight::MEDIUM)
                        .child(definition.name),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .when(kind == ServiceKind::Translate, |element| {
                            let enabled = entry.enabled;
                            element.child(
                                div()
                                    .id(gpui::ElementId::Name(
                                        format!("service-enabled-{}-{}", kind.key(), definition.id)
                                            .into(),
                                    ))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .cursor_pointer()
                                    .active(|style| style.opacity(ui::PRESS))
                                    .on_click(cx.listener({
                                        let id = definition.id.to_string();
                                        move |this, _, _, cx| {
                                            this.toggle_service_enabled(kind, id.clone(), cx)
                                        }
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(ui::CAPTION))
                                            .text_color(if enabled {
                                                theme.accent_text
                                            } else {
                                                theme.text_secondary
                                            })
                                            .child("并行时使用"),
                                    )
                                    .child(toggle_switch(
                                        theme,
                                        &format!(
                                            "service-enabled-{}-{}",
                                            kind.key(),
                                            definition.id
                                        ),
                                        enabled,
                                    )),
                            )
                        })
                        .when(primary && kind != ServiceKind::Collection, |element| {
                            // Only the wordbook can switch off by pressing its own row;
                            // everywhere else 「使用中」 is a state, not a button.
                            element.child(in_use_mark(
                                theme,
                                match kind {
                                    ServiceKind::Translate if dictionary => "默认查词",
                                    ServiceKind::Translate => "默认翻译",
                                    _ => "使用中",
                                },
                            ))
                        })
                        .when(!primary || kind == ServiceKind::Collection, |element| {
                            element.child(
                                TextButton::new(
                                    gpui::ElementId::Name(
                                        format!("service-primary-{}-{}", kind.key(), definition.id)
                                            .into(),
                                    ),
                                    match kind {
                                        ServiceKind::Translate if dictionary => "设为默认词典",
                                        ServiceKind::Translate => "设为默认翻译",
                                        _ if primary => "使用中",
                                        _ => "设为默认",
                                    },
                                )
                                .keyboard()
                                .on_click(cx.listener({
                                    let id = definition.id.to_string();
                                    move |this, _, _, cx| {
                                        this.set_primary_service(kind, id.clone(), cx)
                                    }
                                })),
                            )
                        })
                        .when(!is_base_service(kind, definition.id), |element| {
                            element.child(
                                TextButton::icon_only(
                                    gpui::ElementId::Name(
                                        format!("service-remove-{}-{}", kind.key(), definition.id)
                                            .into(),
                                    ),
                                    "icons/delete.svg",
                                    "移除服务",
                                )
                                .on_click(cx.listener({
                                    let id = definition.id.to_string();
                                    move |this, _, _, cx| this.remove_service(kind, &id, cx)
                                })),
                            )
                        }),
                ),
        );

        if has_fields {
            let label_width = definition
                .fields
                .iter()
                .map(|f| match f.label.chars().count() {
                    0..=7 => 62.,
                    8..=10 => 86.,
                    _ => 118.,
                })
                .fold(62_f32, f32::max);
            let mut fields = div().flex().flex_col().gap_2();
            for field in definition.fields {
                let Some(input) = self.service_input(kind, definition.id, field) else {
                    continue;
                };
                let saved_secret = secrets.contains_key(&(
                    definition.kind,
                    definition.id.to_string(),
                    field.key.to_string(),
                ));
                let detail = if field.secret {
                    if self
                        .model
                        .read(cx)
                        .credential_issues
                        .for_service(kind, definition.id)
                        .is_some()
                    {
                        Some("请先重试读取已保存的密钥。".to_string())
                    } else if saved_secret {
                        Some("已保存在系统凭据中，留空沿用。".to_string())
                    } else {
                        Some("密钥仅保存在系统凭据中。".to_string())
                    }
                } else if field.default.is_empty() || input.read(cx).text() == field.default {
                    None
                } else {
                    Some(format!("默认：{}", field.default))
                };
                let control = if field.secret {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div().flex_1().min_w(px(0.)).child(
                                Field {
                                    input,
                                    kind: FieldKind::Line,
                                }
                                .into_any_element(),
                            ),
                        )
                        .when(saved_secret, |element| {
                            element.child(
                                TextButton::new(
                                    gpui::ElementId::Name(
                                        format!(
                                            "clear-secret-{}-{}-{}",
                                            kind.key(),
                                            definition.id,
                                            field.key
                                        )
                                        .into(),
                                    ),
                                    "清除",
                                )
                                .on_click(cx.listener({
                                    let field = *field;
                                    move |this, _, _, cx| {
                                        this.clear_service_secret(kind, &field, cx)
                                    }
                                })),
                            )
                        })
                        .into_any_element()
                } else {
                    Field {
                        input,
                        kind: FieldKind::Line,
                    }
                    .into_any_element()
                };
                fields = fields.child(field_row_with_width(
                    theme,
                    field.label,
                    label_width,
                    control,
                    detail,
                ));
            }
            editor = editor.child(fields);
        }

        if !has_fields || definition.is_local() {
            editor = editor.child(
                div()
                    .text_size(px(ui::CAPTION))
                    .line_height(px(ui::CAPTION_LINE))
                    .text_color(theme.text_secondary)
                    .child(if definition.id == OFFLINE_DICTIONARY {
                        "已内置，可直接离线查询英文单词和短语。更换默认词典后，整句和文档翻译仍沿用默认翻译服务。"
                    } else {
                        definition.note
                    }),
            );
        }
        if definition.ollama_model().is_some() || matches!(definition.id, "rapid" | "kokoro") {
            editor = editor.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.model_button(definition, settings, false, cx))
                    .when_some(definition.ollama_model(), |row, model| {
                        row.child(
                            div()
                                .text_size(px(ui::CAPTION))
                                .text_color(theme.text_secondary)
                                .child(model),
                        )
                    }),
            );
        }
        editor.into_any_element()
    }
}

/// Keep errors visible during editing. Short confirmations share the title bar
/// with the controls, and a clean page may fall back to its own status line.
fn bar_message(
    hint: Option<&Status>,
    unsaved: bool,
    recording: bool,
    page_status: Option<String>,
) -> Option<String> {
    match hint {
        Some(hint) if hint.visible_while_dirty || !unsaved => Some(hint.text.clone()),
        _ if unsaved || recording => None,
        _ => page_status,
    }
}

/// The service each kind uses by default.
fn primary_service_id(settings: &ribotran_core::config::Settings, kind: ServiceKind) -> &str {
    match kind {
        ServiceKind::Translate => &settings.translate_service,
        ServiceKind::Recognize => &settings.recognize_service,
        ServiceKind::Tts => &settings.tts_service,
        ServiceKind::Collection => &settings.collection_service,
    }
}

/// Which row a list opens on: the kind's default service when it has been added, and the
/// first base row otherwise. A saved id from an older build is not trusted to exist.
fn initial_selection(settings: &ribotran_core::config::Settings, kind: ServiceKind) -> String {
    let primary = primary_service_id(settings, kind);
    let known = if is_base_service(kind, primary) {
        true
    } else {
        settings
            .services
            .iter()
            .any(|entry| entry.kind == kind && entry.id == primary)
    };
    if known {
        return primary.to_string();
    }
    base_service_ids(kind)
        .first()
        .map(|id| id.to_string())
        .unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TranslationCatalog {
    All,
    Translators,
    Dictionaries,
}

impl TranslationCatalog {
    fn includes(self, def: &service::ServiceDefinition) -> bool {
        def.kind != ServiceKind::Translate
            || match self {
                Self::All => true,
                Self::Translators => !def.is_dictionary(),
                Self::Dictionaries => def.is_dictionary(),
            }
    }
}

/// A catalog group in the 添加服务 page: which definitions it lists, under one heading.
/// Services a list always shows (the model form, the local engines) are not offered again.
struct CatalogGroup {
    title: &'static str,
    note: &'static str,
    ids: Vec<&'static str>,
}

fn is_base_service(kind: ServiceKind, id: &str) -> bool {
    base_service_ids(kind).contains(&id)
}

// Keep long explanations in the service detail view and the catalog.
fn service_caption(definition: &service::ServiceDefinition) -> &'static str {
    match (definition.kind, definition.id) {
        (ServiceKind::Recognize, SYSTEM_OCR) => "本机识别",
        (ServiceKind::Tts, "system") => "本机离线朗读",
        (ServiceKind::Translate, OFFLINE_DICTIONARY) => "查词和短语 · 本机",
        (ServiceKind::Translate, "translategemma") => "本机 · 4B 专用翻译",
        (ServiceKind::Translate, "qwen3") => "本机 · 翻译和写作",
        (ServiceKind::Translate, "qwen3-small") => "本机 · 短句和校对",
        (ServiceKind::Recognize, "glm-ocr") => "本机 · 复杂版面",
        (ServiceKind::Tts, "phonon") => "本机 · 英文朗读",
        (ServiceKind::Tts, "kokoro") => "本机 · 多语朗读",
        (ServiceKind::Translate, "google") => "免费接口 · 可自建",
        (ServiceKind::Translate, "bing") => "使用 Azure 密钥",
        (ServiceKind::Translate, "deepl") => "Free、Pro 和 DeepLX",
        (ServiceKind::Translate, "transmart") => "腾讯接口 · 可自建",
        (ServiceKind::Translate | ServiceKind::Tts, "lingva") => "使用可信实例",
        (ServiceKind::Recognize, "rapid") => "首次下载约 6 MB",
        (ServiceKind::Recognize, "qrcode") => "本机解码二维码",
        (ServiceKind::Recognize, "xfyun") => "中英文混排识别",
        (ServiceKind::Recognize, "ocrspace") => "免费文字识别",
        (ServiceKind::Recognize, "baidu_img" | "tencent_img") => "识别并翻译图片",
        (ServiceKind::Collection, "anki") => "通过 AnkiConnect 写入",
        (ServiceKind::Collection, "webhook") => "发送 JSON 到自建地址",
        _ => definition.note,
    }
}

/// The list row of a base service. The model service has no ServiceDefinition.
fn base_row_text(kind: ServiceKind, id: &str) -> (&'static str, &'static str) {
    if kind == ServiceKind::Translate && id == MODEL_SERVICE {
        return ("大模型", "翻译、解读与改写");
    }
    match service::definition(kind, id) {
        Some(definition) => (definition.name, service_caption(definition)),
        None => ("", ""),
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
    secrets.save(store, &next)?;
    *settings = next;
    Ok(())
}

fn catalog_settings(
    current: &ribotran_core::config::Settings,
    kind: ServiceKind,
    id: &str,
    primary: bool,
) -> ribotran_core::config::Settings {
    let mut settings = current.clone();
    let entry = settings.service_entry(kind, id);
    settings.set_service_entry(entry);
    if primary && kind == ServiceKind::Translate {
        settings.set_translation_default(id);
    }
    settings
}

/// The services the user added, in configuration order.
fn added_definitions(
    settings: &ribotran_core::config::Settings,
    kind: ServiceKind,
) -> Vec<&'static service::ServiceDefinition> {
    settings
        .services
        .iter()
        .filter(|entry| entry.kind == kind)
        .filter_map(|entry| service::definition(kind, &entry.id))
        .filter(|definition| !is_base_service(kind, definition.id))
        .collect()
}

/// Keep local models together and separate from free online services.
fn catalog_groups(kind: ServiceKind) -> Vec<CatalogGroup> {
    let offered = |definition: &&service::ServiceDefinition| !is_base_service(kind, definition.id);
    let local: Vec<_> = service::definitions(kind)
        .iter()
        .filter(|def| def.is_local() && offered(def))
        .map(|def| def.id)
        .collect();
    let free: Vec<&'static str> = service::definitions(kind)
        .iter()
        .filter(|definition| definition.free && !definition.is_local() && offered(definition))
        .map(|definition| definition.id)
        .collect();
    let keyed: Vec<&'static str> = service::definitions(kind)
        .iter()
        .filter(|definition| !definition.free && offered(definition))
        .map(|definition| definition.id)
        .collect();
    let mut groups = Vec::new();
    if !local.is_empty() {
        groups.push(CatalogGroup {
            title: "本机处理",
            note: "模型按需下载",
            ids: local,
        });
    }
    if !free.is_empty() {
        groups.push(CatalogGroup {
            title: "免费使用",
            note: "不需要账号或密钥",
            ids: free,
        });
    }
    if !keyed.is_empty() {
        groups.push(CatalogGroup {
            title: "需要密钥",
            note: "在服务官网申请后填进来",
            ids: keyed,
        });
    }
    groups
}

/// One row in the service list; only the default service gets a status label.
struct ServiceRow<'a> {
    id: &'static str,
    name: &'a str,
    note: &'a str,
    in_use: bool,
    read_failed: bool,
    selected: bool,
}

fn service_row(
    theme: &Theme,
    kind: ServiceKind,
    row: ServiceRow<'_>,
    listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let ServiceRow {
        id,
        name,
        note,
        in_use,
        read_failed,
        selected,
    } = row;
    let note = if read_failed {
        "密钥读取失败"
    } else if in_use && kind == ServiceKind::Translate {
        match service::definition(kind, id) {
            Some(def) if def.is_dictionary() && def.is_local() => "默认查词 · 本机",
            Some(def) if def.is_dictionary() => "默认查词 · 外部",
            Some(def) if def.is_local() => "默认翻译 · 本机",
            Some(_) => "默认翻译 · 外部",
            None => "默认翻译",
        }
    } else {
        note
    };
    // The same service id can be listed under two kinds (百度 translate and 百度 OCR), so
    // the element carries the kind too.
    div()
        .id(gpui::ElementId::Name(
            format!("service-row-{}-{id}", kind.key()).into(),
        ))
        .tab_index(0)
        .focus(|s| s.border_2().border_color(theme.accent))
        .when(
            name.chars().count() > 8 || note.chars().count() > 9,
            |row| row.tooltip(tooltip(format!("{name} · {note}"))),
        )
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .px(px(8.))
        .h(px(SERVICE_ROW_HEIGHT))
        .rounded(px(ui::RADIUS))
        .relative()
        .cursor_pointer()
        .hover(|style| style.bg(theme.surface_dim))
        .active(|style| style.opacity(ui::PRESS))
        .map(|el| {
            accessible::button(
                el,
                format!("{name}，{note}{}", if selected { "，已选中" } else { "" }),
                listener,
            )
        })
        .child(crate::components::selection(
            gpui::ElementId::Name(format!("service-pill-{}-{id}", kind.key()).into()),
            selected,
            theme,
            ui::RADIUS,
        ))
        .child(glyph(
            match kind {
                ServiceKind::Translate
                    if matches!(
                        id,
                        MODEL_SERVICE
                            | "gemini"
                            | "chatglm"
                            | "qwen3"
                            | "qwen3-small"
                            | "translategemma"
                    ) =>
                {
                    "icons/model.svg"
                }
                ServiceKind::Translate if id.ends_with("dict") => "icons/book.svg",
                ServiceKind::Translate => "icons/globe.svg",
                ServiceKind::Recognize if id == "rapid" => "icons/bolt.svg",
                ServiceKind::Recognize if id == "qrcode" => "icons/qr.svg",
                ServiceKind::Recognize if id.ends_with("_img") => "icons/picture.svg",
                ServiceKind::Recognize => "icons/scan.svg",
                ServiceKind::Tts => "icons/voice.svg",
                ServiceKind::Collection => "icons/bookmark.svg",
            },
            17.,
            if selected {
                theme.accent_text
            } else {
                theme.text_secondary
            },
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(ui::ROW_TITLE))
                        .line_height(px(19.))
                        .truncate()
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected {
                            theme.accent_text
                        } else {
                            theme.text_primary
                        })
                        .child(name.to_string()),
                )
                .child(
                    div()
                        .text_size(px(ui::CAPTION))
                        .line_height(px(17.))
                        .truncate()
                        .text_color(theme.text_secondary)
                        .child(note.to_string()),
                ),
        )
        .when(in_use, |element| {
            element.child(
                gpui::svg()
                    .path("icons/check.svg")
                    .size(px(15.))
                    .flex_shrink_0()
                    .text_color(theme.accent_text),
            )
        })
        .into_any_element()
}

/// The mark on the service that is in use: a check in the accent, the state the button
/// used to toggle. Read-only, so it never looks clickable.
fn in_use_mark(theme: &Theme, label: &'static str) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .rounded_full()
        .px(px(9.))
        .py(px(3.))
        .bg(theme.accent_soft)
        .child(
            gpui::svg()
                .path("icons/check.svg")
                .size(px(12.))
                .text_color(theme.accent_text),
        )
        .child(
            div()
                .text_size(px(ui::CAPTION))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent_text)
                .child(label),
        )
}

/// The shared switch for all preference and service rows. The knob slides and the
/// fill fades over `SWITCH`; `key` keeps one switch's motion separate from another's.
fn toggle_switch(theme: &Theme, key: &str, enabled: bool) -> impl IntoElement {
    let track = theme.switch_track;
    let thumb = theme.switch_thumb;
    let active_thumb = theme.selected_ink;
    let accent = crate::pine::selected(theme);
    let t = theme.clone();
    Animated::new(
        gpui::ElementId::Name(format!("toggle-{key}").into()),
        enabled,
        SWITCH,
        move |v| {
            div()
                .flex_shrink_0()
                .w(px(36.))
                .h(px(21.))
                .rounded_full()
                .bg(glass::gradient(180., track, track.opacity(0.64)))
                .relative()
                .child(glass::rim(&t, 10.5))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_full()
                        .bg(accent)
                        .opacity(v),
                )
                .child(
                    glass::raised(&t, 8.5)
                        .absolute()
                        .top(px(2.))
                        .left(px(2. + 15.0 * v))
                        .size(px(17.))
                        .bg(if v > 0.5 { active_thumb } else { thumb }),
                )
                .into_any_element()
        },
    )
}

impl SettingsView {
    /// The 关于 page: version, updates, a quick bridge to Open Service, and feedback.
    fn about_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use ribotran_core::update::{self, Status};
        let status = self.model.read(cx).update_status.clone();
        let message = match &status {
            Status::Idle => String::new(),
            Status::Checking => "正在检查…".into(),
            Status::Current => "已是最新正式版".into(),
            Status::Available(tag) => format!("可更新至 {tag}"),
            Status::Unpublished => "暂无公开版本，可登录 GitHub 查看发布页".into(),
            Status::Failed => "检查失败，请检查网络后重试".into(),
        };
        let open_summary = match self.model.read(cx).server.as_ref() {
            Some(server) => format!(
                "运行中 · {}{}",
                server.display_url(),
                if settings.server_auth_required {
                    " · 令牌保护"
                } else {
                    ""
                }
            ),
            None if settings.server_enabled => "未在监听，请前往检查端口或令牌".to_string(),
            None => "已关闭 · 开启后供其他应用复用已配置的服务".to_string(),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                glass::pane(theme)
                    .px(px(18.))
                    .py(px(14.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .py(px(4.))
                            .child(brand(58.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(px(ui::PAGE_TITLE))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child("RiboTran"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(ui::LABEL))
                                                    .text_color(theme.text_secondary)
                                                    .child(bundle_version()),
                                            ),
                                    )
                                    .when(!message.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .text_size(px(ui::LABEL))
                                                .text_color(theme.text_secondary)
                                                .child(message),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        TextButton::new("check-update", "检查更新")
                                            .variant(TextButtonVariant::Control)
                                            .icon("icons/retry.svg")
                                            .disabled(status == Status::Checking)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.model.update(cx, |state, cx| {
                                                    state.check_updates(cx)
                                                });
                                            })),
                                    )
                                    .child(
                                        TextButton::new(
                                            "release-page",
                                            if matches!(status, Status::Available(_)) {
                                                "下载新版本"
                                            } else {
                                                "发布页"
                                            },
                                        )
                                        .on_click(
                                            move |_, _, cx| {
                                                cx.open_url(&update::releases_url(&status));
                                            },
                                        ),
                                    ),
                            ),
                    )
                    .child(div().h(px(1.)).bg(theme.border))
                    .child(settings_row(
                        theme,
                        "auto-update",
                        "自动检查更新",
                        "启动时和每隔 24 小时访问 GitHub，发现新版本时在菜单中提示。",
                        settings.check_updates,
                        cx.listener(|this, _, _, cx| {
                            let result = this.model.update(cx, |state, cx| {
                                let mut next = state.settings.clone();
                                next.check_updates = !next.check_updates;
                                state.store.save(&next)?;
                                state.settings = next;
                                if state.settings.check_updates {
                                    state.check_updates(cx);
                                }
                                cx.notify();
                                Ok::<_, anyhow::Error>(())
                            });
                            if let Err(error) = result {
                                this.fail(format!("无法保存设置：{error}"));
                                cx.notify();
                            }
                        }),
                    )),
            )
            .child(
                glass::pane(theme)
                    .px(px(18.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(ui::ROW_TITLE))
                                            .text_color(theme.text_primary)
                                            .child("开放服务"),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(ui::CAPTION))
                                            .text_color(theme.text_secondary)
                                            .child(open_summary),
                                    ),
                            )
                            .child(
                                TextButton::new("about-open-service", "管理开放服务")
                                    .icon("icons/globe.svg")
                                    .variant(TextButtonVariant::Control)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_open_test();
                                        this.open_section = open_service::OpenSection::Connection;
                                        this.select_tab(SettingsTab::OpenService, cx)
                                    })),
                            ),
                    )
                    .child(div().h(px(1.)).bg(theme.border))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(ui::ROW_TITLE))
                                            .text_color(theme.text_primary)
                                            .child("反馈与建议"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(ui::CAPTION))
                                            .text_color(theme.text_secondary)
                                            .child("报告问题或提出新服务支持需求"),
                                    ),
                            )
                            .child(
                                TextButton::new("feedback", "在 GitHub 提交")
                                    .icon("icons/external.svg")
                                    .variant(TextButtonVariant::Control)
                                    .on_click(cx.listener(|this, _, _, cx| this.open_feedback(cx))),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn shortcut_and_local_interface_controls_stay_available_during_consent() {
        for tab in SettingsTab::ALL {
            assert_eq!(
                tab.waits_for_credentials(CredentialAccess::Pending),
                !matches!(
                    tab,
                    SettingsTab::OpenService | SettingsTab::Triggers | SettingsTab::About
                )
            );
            assert!(!tab.waits_for_credentials(CredentialAccess::Ready));
            assert!(!tab.waits_for_credentials(CredentialAccess::Denied));
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_shortcut_hints_distinguish_modifier_names_from_chords() {
        assert_eq!(shortcut_text("要带 ⌘、⌥ 或 ⌃"), "要带 Ctrl、Alt 或 Win");
        assert_eq!(shortcut_text("原处翻译不能带 ⇧"), "原处翻译不能带 Shift");
        assert_eq!(
            shortcut_text("撤销 ⌘Z · ⌥← ⌥→"),
            "撤销 Ctrl+Z · Alt+← Alt+→"
        );
    }

    #[test]
    fn settings_chords_use_the_platform_primary_modifier() {
        let platform = gpui::Modifiers {
            platform: true,
            ..Default::default()
        };
        let control = gpui::Modifiers {
            control: true,
            ..Default::default()
        };
        #[cfg(target_os = "macos")]
        {
            assert!(primary_modifier(platform));
            assert!(!primary_modifier(control));
        }
        #[cfg(target_os = "windows")]
        {
            assert!(!primary_modifier(platform));
            assert!(primary_modifier(control));
        }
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

    #[test]
    fn a_key_draft_protects_the_saved_key_from_clearing() {
        assert!(can_clear_saved_api_key(true, false));
        assert!(!can_clear_saved_api_key(true, true));
        assert!(!can_clear_saved_api_key(false, false));
    }

    #[test]
    fn accessibility_permission_covers_every_selection_reader() {
        assert!(shortcut_needs_accessibility(ShortcutAction::ShowPanel));
        assert!(shortcut_needs_accessibility(
            ShortcutAction::TranslationLayer
        ));
        assert!(shortcut_needs_accessibility(
            ShortcutAction::ImproveSelection
        ));
        assert!(!shortcut_needs_accessibility(ShortcutAction::CaptureText));
    }

    #[test]
    fn every_tab_round_trips_through_its_index_and_key() {
        for tab in SettingsTab::ALL {
            assert_eq!(SettingsTab::from_index(tab.index()), tab);
            assert_eq!(
                parse_tab_request(tab.key()).map(|request| request.tab),
                Some(tab)
            );
        }
    }

    #[test]
    fn the_old_page_names_land_on_the_pages_that_replaced_them() {
        // The panel's service label and old environment values still name pages by data.
        for key in ["services", "translate"] {
            let request = parse_tab_request(key).expect(key);
            assert_eq!(request.tab, SettingsTab::Translate);
            assert_eq!(request.engine, None);
        }
        for key in ["tts", "speech"] {
            assert_eq!(
                parse_tab_request(key).map(|request| request.tab),
                Some(SettingsTab::Speech)
            );
        }
        for key in ["open", "api", "server"] {
            assert_eq!(
                parse_tab_request(key).map(|request| request.tab),
                Some(SettingsTab::OpenService)
            );
        }
        for key in ["shortcuts", "general", "triggers"] {
            assert_eq!(
                parse_tab_request(key).map(|request| request.tab),
                Some(SettingsTab::Triggers)
            );
        }
        assert_eq!(parse_tab_request("unknown"), None);
    }

    #[test]
    fn a_request_for_the_model_page_opens_it_on_the_translation_list() {
        let request = parse_tab_request("model").expect("model");
        assert_eq!(request.tab, SettingsTab::Translate);
        assert_eq!(request.engine, Some(MODEL_SERVICE));
    }

    #[test]
    fn save_order_keeps_model_validation_after_the_service_and_ocr_separate() {
        assert_eq!(
            SettingsTab::Translate.forms(false),
            &[Form::Service(ServiceKind::Translate), Form::Model]
        );
        assert_eq!(
            SettingsTab::Translate.forms(true),
            &[Form::Service(ServiceKind::Recognize)]
        );
        for recognition_open in [false, true] {
            assert_eq!(
                SettingsTab::Actions.forms(recognition_open),
                &[Form::Action, Form::Service(ServiceKind::Collection)]
            );
            assert_eq!(
                SettingsTab::Speech.forms(recognition_open),
                &[Form::Service(ServiceKind::Tts)]
            );
            assert_eq!(
                SettingsTab::OpenService.forms(recognition_open),
                &[Form::OpenService]
            );
            assert!(SettingsTab::Triggers.forms(recognition_open).is_empty());
            assert!(SettingsTab::About.forms(recognition_open).is_empty());
        }
    }

    #[test]
    fn adding_a_dictionary_keeps_the_sentence_engine() {
        let s = catalog_settings(
            &ribotran_core::Settings::default(),
            ServiceKind::Translate,
            "google",
            true,
        );
        let s = catalog_settings(&s, ServiceKind::Translate, "bing_dict", true);
        assert_eq!(s.translate_service, "google");
        assert_eq!(s.dictionary_service, "bing_dict");
        assert!(is_base_service(ServiceKind::Translate, OFFLINE_DICTIONARY));
    }

    #[test]
    fn a_service_list_opens_on_its_default_and_survives_a_stale_id() {
        let settings = ribotran_core::config::Settings::default();
        assert_eq!(
            initial_selection(&settings, ServiceKind::Translate),
            MODEL_SERVICE
        );
        // The default speech service ships added, so the list opens on it.
        assert_eq!(
            initial_selection(&settings, ServiceKind::Tts),
            settings.tts_service
        );

        // A saved id that was never added falls back to the first base row.
        let mut stale = settings.clone();
        stale.tts_service = "gone".to_string();
        assert_eq!(
            initial_selection(&stale, ServiceKind::Tts),
            base_service_ids(ServiceKind::Tts)[0]
        );
        assert_eq!(
            initial_selection(&stale, ServiceKind::Translate),
            MODEL_SERVICE
        );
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

    #[test]
    fn quick_start_persists_a_single_default_without_parallel_requests() {
        let settings =
            catalog_settings(&Default::default(), ServiceKind::Translate, "google", true);
        let settings =
            catalog_settings(&settings, ServiceKind::Translate, "google", true).normalized();
        assert_eq!(settings.translate_service, "google");
        assert_eq!(
            added_definitions(&settings, ServiceKind::Translate).len(),
            1
        );
        assert!(settings.enabled_services(ServiceKind::Translate).is_empty());
    }

    #[test]
    fn a_service_is_offered_once_added_and_gone_once_removed() {
        let mut settings = ribotran_core::config::Settings::default();
        assert!(added_definitions(&settings, ServiceKind::Translate).is_empty());

        settings = catalog_settings(&settings, ServiceKind::Translate, "deepl", false);
        assert_eq!(
            added_definitions(&settings, ServiceKind::Translate)
                .iter()
                .map(|definition| definition.id)
                .collect::<Vec<_>>(),
            vec!["deepl"]
        );

        assert!(settings.remove_service(ServiceKind::Translate, "deepl"));
        assert!(added_definitions(&settings, ServiceKind::Translate).is_empty());

        // The base rows are neither offered by the catalog nor removable.
        assert!(!settings.remove_service(ServiceKind::Translate, MODEL_SERVICE));
        assert!(is_base_service(ServiceKind::Translate, MODEL_SERVICE));
        assert!(
            !catalog_groups(ServiceKind::Translate)
                .iter()
                .any(|group| group.ids.contains(&MODEL_SERVICE))
        );
    }

    #[test]
    fn removing_a_default_service_falls_back_to_the_base_one() {
        let mut settings = ribotran_core::config::Settings {
            translate_service: "deepl".to_string(),
            ..Default::default()
        };
        settings.set_service_entry(service::ServiceEntry::new(ServiceKind::Translate, "deepl"));

        assert!(settings.remove_service(ServiceKind::Translate, "deepl"));
        assert_eq!(settings.translate_service, MODEL_SERVICE);

        settings.recognize_service = "baidu".to_string();
        settings.set_service_entry(service::ServiceEntry::new(ServiceKind::Recognize, "baidu"));
        assert!(settings.remove_service(ServiceKind::Recognize, "baidu"));
        assert_eq!(settings.recognize_service, SYSTEM_OCR);
    }

    #[test]
    fn service_center_catalog_filters_translators_and_dictionaries_by_kind() {
        let t = service::definition(ServiceKind::Translate, "qwen3").unwrap();
        let d = service::definition(ServiceKind::Translate, "bing_dict").unwrap();
        let ocr = service::definition(ServiceKind::Recognize, "system").unwrap();
        assert!(TranslationCatalog::Translators.includes(t));
        assert!(!TranslationCatalog::Translators.includes(d));
        assert!(!TranslationCatalog::Dictionaries.includes(t));
        assert!(TranslationCatalog::Dictionaries.includes(d));
        assert!(TranslationCatalog::All.includes(t));
        assert!(TranslationCatalog::All.includes(d));
        assert!(TranslationCatalog::Dictionaries.includes(ocr));
    }

    #[test]
    fn the_catalog_splits_free_services_from_ones_needing_a_key() {
        for kind in KIND_ORDER {
            for group in catalog_groups(kind) {
                assert!(!group.ids.is_empty());
                for id in group.ids {
                    let definition = service::definition(kind, id).expect(id);
                    assert!(!is_base_service(kind, id));
                    assert_eq!(
                        group.title != "需要密钥",
                        definition.free,
                        "{} 在 {} 组",
                        id,
                        group.title
                    );
                    assert_eq!(group.title == "本机处理", definition.is_local());
                }
            }
        }
        // Every non-base service is offered exactly once.
        for kind in KIND_ORDER {
            let count: usize = catalog_groups(kind)
                .iter()
                .map(|group| group.ids.len())
                .sum();
            assert_eq!(
                count,
                service::definitions(kind)
                    .iter()
                    .filter(|definition| !is_base_service(kind, definition.id))
                    .count()
            );
        }
    }

    #[test]
    fn draft_feedback_and_permission_guide_follow_the_current_state() {
        let hint = Status {
            text: "已撤销放弃的修改".into(),
            visible_while_dirty: true,
        };
        assert_eq!(
            bar_message(Some(&hint), true, false, None).as_deref(),
            Some(hint.text.as_str())
        );
        assert!(
            permission_guide((true, false), None)
                .unwrap()
                .contains("重启")
        );
        assert!(
            permission_guide((false, true), None)
                .unwrap()
                .contains("辅助功能")
        );
        assert_eq!(permission_guide((true, true), None), None);
    }

    #[test]
    fn permission_guidance_tracks_the_last_request_and_respects_grants() {
        let ax = Some(Permission::Accessibility);
        let screen = Some(Permission::ScreenRecording);
        assert_eq!(
            permission_guide((false, false), ax),
            permission_guide((false, true), None)
        );
        assert_eq!(
            permission_guide((false, false), screen),
            permission_guide((true, false), None)
        );
        assert!(
            permission_guide((true, false), ax)
                .unwrap()
                .contains("重启")
        );
        assert!(
            permission_guide((false, true), screen)
                .unwrap()
                .contains("辅助功能")
        );
        assert_eq!(permission_guide((true, true), screen), None);
    }

    #[test]
    fn a_saved_message_disappears_once_the_form_is_dirty() {
        let saved = Status {
            text: "已保存".to_string(),
            visible_while_dirty: false,
        };
        let failure = Status {
            text: "端口要是 1–65535 之间的数字".to_string(),
            visible_while_dirty: true,
        };
        assert_eq!(
            bar_message(Some(&saved), false, false, None).as_deref(),
            Some("已保存")
        );
        assert_eq!(bar_message(Some(&saved), true, false, None), None);
        assert_eq!(
            bar_message(Some(&failure), true, false, None).as_deref(),
            Some("端口要是 1–65535 之间的数字")
        );
        assert_eq!(
            bar_message(None, false, false, Some("10:53 检查通过".to_string())).as_deref(),
            Some("10:53 检查通过")
        );
        assert_eq!(bar_message(None, false, true, None), None);
    }
}
