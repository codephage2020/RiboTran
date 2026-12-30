//! Settings window: what RiboTran translates with, the panel's actions, reading aloud,
//! when it appears, and the version.

mod about;
pub(crate) mod accessible;
mod actions;
mod catalog;
mod controls;
mod glossary;
mod integrations;
mod languages;
mod model;
mod navigation;
mod open_service;
mod presets;
mod service_center;
mod service_forms;
mod triggers;

use actions::{PreviewRecord, Undo};
use catalog::{
    TranslationCatalog, added_definitions, initial_selection, is_base_service, primary_service_id,
};
use controls::{
    Field, FieldKind, field_row, field_row_with_width, group_title, in_use_mark, select_control,
    settings_row, toggle_switch,
};
use navigation::shortcut_text;
use service_forms::{Preparation, ServiceInputs};
use triggers::{Permission, ShortcutRecording, permission_guide, read_permissions};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    App, AsyncApp, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent,
    Render, Subscription, Timer, Window, div, prelude::*, px,
};
use ribotran_core::config::{
    MODEL_SERVICE, ModelAuthentication, ModelConfig, ModelRequestFormat, SYSTEM_OCR, TRANSLATE_ID,
    WritingService, base_service_ids,
};
use ribotran_core::keychain;
use ribotran_core::provider;
use ribotran_core::service::{self, ServiceKind};
use serde_json::Value;

use crate::components::{TextButton, TextButtonVariant, glyph, tooltip};
use crate::glass;
use crate::motion::{Animated, FADE, SWITCH, fade_in};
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

impl SettingsTab {
    fn index(self) -> u8 {
        self as u8
    }

    fn from_index(index: u8) -> Self {
        Self::ALL
            .get(usize::from(index))
            .copied()
            .unwrap_or(Self::Translate)
    }

    fn title(self) -> &'static str {
        match self {
            Self::Translate => "翻译",
            Self::Actions => "动作",
            Self::Speech => "朗读",
            Self::OpenService => "开放服务",
            Self::Triggers => "触发",
            Self::About => "关于",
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
    fn forms(self, section: TranslationSection) -> &'static [Form] {
        match self {
            Self::Translate if section == TranslationSection::Glossary => &[Form::Glossary],
            Self::Translate if section == TranslationSection::Recognition => {
                &[Form::Service(ServiceKind::Recognize)]
            }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TranslationSection {
    Engines,
    Recognition,
    Glossary,
}

impl TranslationSection {
    fn for_service(kind: ServiceKind) -> Self {
        if kind == ServiceKind::Recognize {
            Self::Recognition
        } else {
            Self::Engines
        }
    }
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
    model_snapshot: model::ModelSnapshot,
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
    translation_section: TranslationSection,
    glossary_input: Entity<TextArea>,
    glossary_saved: String,
    selected_services: std::collections::BTreeMap<ServiceKind, String>,
    /// Whether each list's detail area shows the add-service catalog instead of a form.
    catalog_open: std::collections::BTreeSet<ServiceKind>,
    translation_catalog: TranslationCatalog,
    /// The catalog's search field, one per kind, created on first use.
    catalog_search_input: std::collections::BTreeMap<ServiceKind, Entity<TextArea>>,
    service_inputs: ServiceInputs,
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

/// Feedback for the current page.
#[derive(Clone, Debug)]
struct Status {
    text: String,
    /// Errors and changes to the draft remain visible alongside the Save button.
    visible_while_dirty: bool,
}

/// A form the current page can save. The action editor and the model service are forms of
/// their own; the service forms are one per kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Glossary,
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

impl SettingsView {
    pub fn new(model: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let my_language_input =
            cx.new(|cx| TextArea::new("简体中文", px(24.), cx).accessibility("我的语言", false));
        let foreign_language_input =
            cx.new(|cx| TextArea::new("English", px(24.), cx).accessibility("外语", false));
        let name_input = cx.new(|cx| TextArea::new("动作名称", px(26.), cx));
        let (glossary_saved, glossary_input) = Self::glossary_editor(&model, cx);
        let prompt_input = cx.new(|cx| TextArea::new("写给模型的提示词", px(150.), cx));
        let endpoint_input = cx.new(|cx| {
            TextArea::new("https://api.example.com/v1/chat/completions", px(24.), cx)
                .accessibility("模型地址", true)
        });
        let model_name_input = cx.new(|cx| TextArea::new("模型名", px(24.), cx));
        let headers_input =
            cx.new(|cx| TextArea::new("{}", px(84.), cx).accessibility("附加请求头", true));
        let body_input =
            cx.new(|cx| TextArea::new("{}", px(84.), cx).accessibility("额外请求参数", true));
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
        let service_inputs = Self::service_inputs(cx);
        let port_input =
            cx.new(|cx| TextArea::new("60828", px(24.), cx).accessibility("本机端口", false));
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
        let server_origins_input = cx.new(|cx| {
            TextArea::new("http://localhost:3000", px(64.), cx)
                .accessibility("允许访问的网页来源", false)
        });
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
            model_snapshot: Default::default(),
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
            translation_section: TranslationSection::Engines,
            glossary_input,
            glossary_saved,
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

    /// Switch to a tab a caller asked for while the window was already open, and show the
    /// engine it named. A draft on the 翻译 page is left alone.
    pub fn apply_requested_tab(&mut self, cx: &mut Context<Self>) {
        let Some(request) = take_requested_tab() else {
            return;
        };
        if request.tab == SettingsTab::Translate {
            self.translation_section = TranslationSection::Engines;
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

    /// Settings with no separate draft commit atomically. Platform side
    /// effects (listening to selections, clipboard reads) follow a successful save.
    fn save_preference(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut ribotran_core::Settings),
    ) -> bool {
        let saved = self.model.update(cx, |state, cx| {
            state.store.update(&mut state.settings, edit)?;
            cx.notify();
            Ok::<_, anyhow::Error>(())
        });
        if let Err(error) = saved {
            self.fail(format!("设置保存失败，{error}"));
            cx.notify();
            return false;
        }
        self.clear_hint(cx);
        true
    }

    fn is_form_dirty(&self, form: Form, cx: &App) -> bool {
        match form {
            Form::Glossary => self.glossary_dirty(cx),
            Form::Action => self.action_dirty(cx),
            Form::Model => self.is_model_dirty(cx),
            Form::Service(kind) => self.is_service_dirty(kind, cx),
            Form::OpenService => self.is_open_service_dirty(cx),
        }
    }

    /// The unsaved forms on this page, in save order.
    fn dirty_forms(&self, cx: &App) -> Vec<Form> {
        self.tab
            .forms(self.translation_section)
            .iter()
            .copied()
            .filter(|form| self.is_form_dirty(*form, cx))
            .collect()
    }

    /// Save the current page. Model probes have a separate, explicit control.
    fn save_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let forms = self.dirty_forms(cx);
        if forms.contains(&Form::Model) && self.model.read(cx).check_running {
            return;
        }
        for form in forms {
            let ok = match form {
                Form::Glossary => self.save_glossary(cx),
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
                Form::Glossary => self.load_glossary(cx),
                Form::Action => self.discard_action(cx),
                Form::Model => self.load_model_form(cx),
                Form::Service(kind) => self.load_service(kind, cx),
                Form::OpenService => self.load_open_service_form(cx),
            }
        }
        self.say("已放弃修改");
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
        // A draft can become clean again after the last external refresh.
        self.refresh_model_if_clean(window, cx);
        let revision = self.model.read(cx).config_revision;
        if revision != self.seen_config_revision {
            self.seen_config_revision = revision;
            self.service_results = Default::default();
            self.clear_open_test();
            if self.started {
                if settings.local_only {
                    self.restrict_connection_draft();
                }
                let open_dirty = self.is_open_service_dirty(cx);
                let glossary_dirty = self.glossary_dirty(cx);
                if open_dirty && self.tab == SettingsTab::OpenService {
                    self.fail("配置文件已被外部修改，保存会覆盖对应的连接设置。");
                }
                cx.defer_in(window, move |this, _, cx| {
                    if !glossary_dirty && !this.glossary_dirty(cx) {
                        this.load_glossary(cx);
                    }
                    if !open_dirty && !this.is_open_service_dirty(cx) {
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
                            .child(body),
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

#[cfg(test)]
mod tests {
    use super::*;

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
            SettingsTab::Translate.forms(TranslationSection::Engines),
            &[Form::Service(ServiceKind::Translate), Form::Model]
        );
        assert_eq!(
            SettingsTab::Translate.forms(TranslationSection::Recognition),
            &[Form::Service(ServiceKind::Recognize)]
        );
        assert_eq!(
            SettingsTab::Translate.forms(TranslationSection::Glossary),
            &[Form::Glossary]
        );
        for section in [
            TranslationSection::Engines,
            TranslationSection::Recognition,
            TranslationSection::Glossary,
        ] {
            assert_eq!(
                SettingsTab::Actions.forms(section),
                &[Form::Action, Form::Service(ServiceKind::Collection)]
            );
            assert_eq!(
                SettingsTab::Speech.forms(section),
                &[Form::Service(ServiceKind::Tts)]
            );
            assert_eq!(
                SettingsTab::OpenService.forms(section),
                &[Form::OpenService]
            );
            assert!(SettingsTab::Triggers.forms(section).is_empty());
            assert!(SettingsTab::About.forms(section).is_empty());
        }
    }
}
