//! The same saved defaults and access boundary as a new, local-only Agent.
use super::open_service::OpenSection;
use super::*;
use crate::api::{self, HttpCredentials, Tool};
use ribotran_core::Settings;

pub(super) enum ServiceCheck {
    CredentialRetry(Tool, u32),
    Confirm(Tool),
    Running(Tool),
    Finished(Tool, Result<String, String>),
}

/// Only retain per-purpose status while the user is inspecting this configuration.
/// No sample inputs, responses, secrets or timestamps are persisted.
#[derive(Default)]
pub(super) struct ServiceResults {
    settings: Option<Settings>,
    checks: Vec<(Tool, bool)>,
}

impl ServiceResults {
    pub(super) fn invalidate_if_changed(&mut self, settings: &Settings) {
        if let Some(previous) = &self.settings
            && previous != settings
        {
            self.checks
                .retain(|(tool, _)| same_target(*tool, previous, settings));
            self.settings = (!self.checks.is_empty()).then(|| settings.clone());
        }
    }

    fn record(&mut self, settings: &Settings, tool: Tool, ok: bool) {
        self.invalidate_if_changed(settings);
        self.settings.get_or_insert_with(|| settings.clone());
        self.checks.retain(|(t, _)| *t != tool);
        self.checks.push((tool, ok));
    }

    fn result(&self, tool: Tool) -> Option<bool> {
        self.checks
            .iter()
            .find_map(|(t, ok)| (*t == tool).then_some(*ok))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Setup,
    Local,
    Optional(ServiceKind, &'static str),
    Remote,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyStatus {
    Ready,
    Missing,
    Pending,
    Failed(keychain::KeychainError),
}

struct Route {
    tool: Tool,
    title: &'static str,
    icon: &'static str,
    name: String,
    scope: Scope,
}

fn provider_kind(tool: Tool) -> ServiceKind {
    match tool {
        Tool::Tts => ServiceKind::Tts,
        Tool::Ocr => ServiceKind::Recognize,
        Tool::Collect => ServiceKind::Collection,
        _ => ServiceKind::Translate,
    }
}

/// A change in one row should only invalidate tests using the affected
/// provider. Translation and writing can share a model, port, or prompt.
fn same_target(tool: Tool, previous: &Settings, current: &Settings) -> bool {
    let kind = provider_kind(tool);
    fn id(tool: Tool, settings: &Settings) -> &str {
        match tool {
            Tool::Action | Tool::Rewrite => {
                crate::writing::resolve(settings, true, tool == Tool::Rewrite)
                    .map_or("", |engine| engine.id())
            }
            Tool::Lookup => &settings.dictionary_service,
            _ => primary_service_id(settings, provider_kind(tool)),
        }
    }
    let provider = id(tool, previous);
    if provider != id(tool, current) || provider.is_empty() {
        return false;
    }
    if matches!(tool, Tool::Action | Tool::Rewrite | Tool::Translate)
        && (previous.actions != current.actions
            || previous.request_languages() != current.request_languages())
    {
        return false;
    }
    if provider == MODEL_SERVICE {
        return previous.model == current.model;
    }
    previous.service_entry(kind, provider).options == current.service_entry(kind, provider).options
}

/// Only offer services already listed in Settings. A dictionary can never
/// take over sentence translation, even when it is enabled for parallel use.
fn saved_providers(settings: &Settings, tool: Tool) -> Vec<&'static service::ServiceDefinition> {
    let kind = provider_kind(tool);
    base_service_ids(kind)
        .iter()
        .filter_map(|id| service::definition(kind, id))
        .chain(added_definitions(settings, kind))
        .filter(|def| def.is_dictionary() == (tool == Tool::Lookup))
        .collect()
}

impl Route {
    fn model(settings: &Settings) -> (String, Scope) {
        if settings.is_model_service_complete(true) {
            (settings.model.model.clone(), Scope::Remote)
        } else if api::is_local(settings, ServiceKind::Translate, MODEL_SERVICE) {
            (WritingService::System.label().into(), Scope::Local)
        } else {
            ("选择翻译服务".into(), Scope::Setup)
        }
    }

    fn for_tool(tool: Tool, settings: &Settings) -> Self {
        use ServiceKind::*;
        let (title, icon, kind, id) = match tool {
            Tool::Translate => (
                "翻译",
                "icons/translate.svg",
                Translate,
                settings.translate_service.as_str(),
            ),
            Tool::Lookup => (
                "查词",
                "icons/book.svg",
                Translate,
                &*settings.dictionary_service,
            ),
            Tool::Ocr => (
                "图片识别",
                "icons/scan.svg",
                Recognize,
                &*settings.recognize_service,
            ),
            Tool::Tts => ("朗读", "icons/voice.svg", Tts, &*settings.tts_service),
            Tool::Collect => (
                "生词本",
                "icons/bookmark.svg",
                Collection,
                &*settings.collection_service,
            ),
            Tool::Action | Tool::Rewrite => {
                let assistant = tool == Tool::Rewrite;
                let engine = crate::writing::resolve(settings, true, assistant);
                let (name, scope) = match engine {
                    None if settings.writing_service == WritingService::Model => {
                        ("配置自选模型".into(), Scope::Setup)
                    }
                    None => ("选择写作模型".into(), Scope::Setup),
                    Some(WritingService::Model) => (settings.model.model.clone(), Scope::Remote),
                    Some(WritingService::System) => {
                        (WritingService::System.label().into(), Scope::Local)
                    }
                    Some(other) => (other.label().into(), Scope::Optional(Translate, other.id())),
                };
                return Self {
                    tool,
                    name,
                    scope,
                    title: if assistant {
                        "改写与回复"
                    } else {
                        "写作"
                    },
                    icon: if assistant {
                        "icons/reply.svg"
                    } else {
                        "icons/pen.svg"
                    },
                };
            }
            _ => unreachable!("service center only shows configurable defaults"),
        };
        let (name, scope) = if kind == Translate && id == MODEL_SERVICE {
            Self::model(settings)
        } else if let Some(def) = service::definition(kind, id) {
            let scope = if kind == Collection {
                Scope::Write
            } else if !def.is_local() {
                Scope::Remote
            } else if service_forms::is_optional_model(def) {
                Scope::Optional(def.kind, def.id)
            } else {
                Scope::Local
            };
            (def.name.into(), scope)
        } else {
            (
                if kind == Collection {
                    "选择收藏位置"
                } else {
                    "选择服务"
                }
                .into(),
                Scope::Setup,
            )
        };
        Self {
            tool,
            title,
            icon,
            name,
            scope,
        }
    }

    // Only external model routes use a configurable endpoint for writing.
    fn external_id<'a>(&self, settings: &'a Settings) -> &'a str {
        match self.tool {
            Tool::Lookup => &settings.dictionary_service,
            Tool::Action | Tool::Rewrite => MODEL_SERVICE,
            _ => primary_service_id(settings, provider_kind(self.tool)),
        }
    }

    /// Inspect the same loaded credentials as verification. Never start a
    /// keychain read while laying out the page, even for an optional token.
    fn missing_key(
        &self,
        settings: &Settings,
        has_model_key: bool,
        secrets: &keychain::ServiceSecrets,
    ) -> bool {
        if !matches!(self.scope, Scope::Remote | Scope::Write) {
            return false;
        }
        let kind = provider_kind(self.tool);
        let id = self.external_id(settings);
        if id == MODEL_SERVICE {
            return settings.model.requires_api_key() && !has_model_key;
        }
        let Some(def) = service::definition(kind, id) else {
            return false;
        };
        if def.free
            || (id == "deepl"
                && settings.service_entry(kind, id).option(def, "type").trim() == "deeplx")
        {
            return false;
        }
        def.fields.iter().any(|field| {
            field.secret
                && secrets
                    .get(&(kind, id.into(), field.key.into()))
                    .is_none_or(|value| value.trim().is_empty())
        })
    }

    fn key_status(
        &self,
        settings: &Settings,
        access: CredentialAccess,
        issues: &crate::state::CredentialIssues,
        has_model_key: bool,
        secrets: &keychain::ServiceSecrets,
    ) -> KeyStatus {
        if !matches!(self.scope, Scope::Remote | Scope::Write) {
            return KeyStatus::Ready;
        }
        let kind = provider_kind(self.tool);
        let id = self.external_id(settings);
        let uses_key = if id == MODEL_SERVICE {
            settings.model.resolved_auth() != ModelAuthentication::None
        } else {
            api::service_uses_secrets(settings, kind, id)
        };
        if !uses_key {
            KeyStatus::Ready
        } else if issues.pending_for(access, kind, id) {
            KeyStatus::Pending
        } else if let Some(error) = issues.for_service(kind, id) {
            KeyStatus::Failed(error)
        } else if self.missing_key(settings, has_model_key, secrets) {
            KeyStatus::Missing
        } else {
            KeyStatus::Ready
        }
    }

    fn current_key(&self, state: &AppState) -> KeyStatus {
        self.key_status(
            &state.settings,
            state.credentials,
            &state.credential_issues,
            !state.api_key.is_empty(),
            &state.service_secrets,
        )
    }

    fn retry_message(&self, status: KeyStatus, attempt: u32) -> (String, String) {
        match status {
            KeyStatus::Pending => (
                format!("正在重新读取{}密钥…", self.title),
                CREDENTIAL_HELP.into(),
            ),
            KeyStatus::Failed(error) => (
                format!("{}密钥 · 第 {attempt} 次重试失败 · {error}", self.title),
                error.recovery().into(),
            ),
            KeyStatus::Missing => (
                format!("{}尚未保存密钥", self.title),
                "已能访问系统凭据。请点「设置」填写密钥。".into(),
            ),
            KeyStatus::Ready => (
                format!("已读取{}密钥", self.title),
                match self.scope {
                    Scope::Write => "Agent 写入生词本前仍需授权。",
                    _ => "可点「验证」测试服务。Agent 向外部发送内容前仍需授权。",
                }
                .into(),
            ),
        }
    }

    fn destination(&self, settings: &Settings) -> String {
        let kind = provider_kind(self.tool);
        let id = self.external_id(settings);
        let host = if id == MODEL_SERVICE {
            settings.model.host()
        } else {
            service::definition(kind, id)
                .and_then(|def| settings.service_entry(kind, id).endpoint_host(def))
        };
        match host {
            Some(host) if id == MODEL_SERVICE => host,
            Some(host) => format!("{}（{host}）", self.name),
            None => self.name.clone(),
        }
    }

    fn defaults(settings: &Settings) -> Vec<Self> {
        let split = crate::writing::resolve(settings, true, false)
            != crate::writing::resolve(settings, true, true);
        [
            Tool::Translate,
            Tool::Lookup,
            Tool::Action,
            Tool::Rewrite,
            Tool::Ocr,
            Tool::Tts,
            Tool::Collect,
        ]
        .into_iter()
        .filter(|tool| *tool != Tool::Rewrite || split)
        .map(|tool| Self::for_tool(tool, settings))
        .collect()
    }
}

impl SettingsView {
    fn choose_service(
        &mut self,
        tool: Tool,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_open_test();
        if matches!(tool, Tool::Action | Tool::Rewrite) {
            self.choose_writing_model(click, window, cx);
            return;
        }
        let kind = provider_kind(tool);
        let state = self.model.read(cx);
        let settings = &state.settings;
        let current = if tool == Tool::Lookup {
            settings.dictionary_service.as_str()
        } else {
            primary_service_id(settings, kind)
        };
        let mut choices = Vec::new();
        if tool == Tool::Translate {
            let model = Route::model(settings);
            if model.1 != Scope::Setup {
                choices.push(
                    Choice::new(MODEL_SERVICE, model.0)
                        .detail(if model.1 == Scope::Local {
                            "本机"
                        } else {
                            "外部"
                        })
                        .checked(current == MODEL_SERVICE),
                );
            }
        }
        for def in saved_providers(settings, tool) {
            let detail = if kind == ServiceKind::Collection {
                "写入目标"
            } else if !def.is_local() {
                "外部"
            } else if self.integrations.availability(kind, def.id, settings) == Some(false) {
                "本机待准备"
            } else {
                "本机"
            };
            choices.push(
                Choice::new(def.id, def.name)
                    .checked(def.id == current)
                    .detail(detail),
            );
        }
        if kind == ServiceKind::Collection && !current.is_empty() {
            choices.push(Choice::new("", "停用收藏"));
        }
        if tool == Tool::Translate && !settings.is_model_service_complete(true) {
            choices.push(Choice::new("setup-model", "配置自选模型…").icon("icons/model.svg"));
        }
        choices.push(
            Choice::new(
                "add-service",
                match tool {
                    Tool::Translate => "添加翻译服务…",
                    Tool::Lookup => "添加词典…",
                    Tool::Collect => "添加生词本…",
                    _ => "添加服务…",
                },
            )
            .icon("icons/plus.svg"),
        );
        let snapshot = settings.clone();
        self.picker = Some(Picker::open(
            click,
            Choices::list(choices),
            window,
            cx.listener(move |this, pick: &Option<String>, _, cx| {
                this.picker = None;
                cx.notify();
                let Some(id) = pick else { return };
                if snapshot != this.model.read(cx).settings {
                    this.fail("服务设置已更新，请重新选择。");
                    return;
                }
                if id == "setup-model" {
                    this.translation_section = TranslationSection::Engines;
                    this.select_tab(SettingsTab::Translate, cx);
                    this.select_definition(kind, MODEL_SERVICE, cx);
                    return;
                }
                if id == "add-service" {
                    this.jump_to_tool(tool, cx);
                    if kind != ServiceKind::Collection
                        || !added_definitions(&snapshot, kind).is_empty()
                    {
                        this.open_catalog(kind, cx);
                        if kind == ServiceKind::Translate && this.catalog_open.contains(&kind) {
                            this.translation_catalog = if tool == Tool::Lookup {
                                TranslationCatalog::Dictionaries
                            } else {
                                TranslationCatalog::Translators
                            };
                        }
                    }
                    return;
                }
                let previous = if tool == Tool::Lookup {
                    snapshot.dictionary_service.as_str()
                } else {
                    primary_service_id(&snapshot, kind)
                };
                if previous != id {
                    this.set_primary_service(kind, id.clone(), cx);
                }
            }),
            cx,
        ));
        cx.notify();
    }

    fn retry_service_key(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let state = self.model.read(cx);
        let route = Route::for_tool(tool, &state.settings);
        if !matches!(route.current_key(state), KeyStatus::Failed(_))
            || !self.dirty_forms(cx).is_empty()
            || matches!(self.service_check, Some(ServiceCheck::Running(_)))
        {
            return;
        }
        let attempt = match self.service_check {
            Some(ServiceCheck::CredentialRetry(previous, n)) if previous == tool => n + 1,
            _ => 1,
        };
        let settings = state.settings.clone();
        self.clear_open_test();
        self.clear_hint(cx);
        self.open_test_settings = Some(settings);
        self.service_check = Some(ServiceCheck::CredentialRetry(tool, attempt));
        self.model
            .update(cx, |state, cx| state.retry_credentials(cx));
        cx.notify();
    }

    fn check_service(&mut self, tool: Tool, confirm: bool, cx: &mut Context<Self>) {
        let state = self.model.read(cx);
        let settings = state.settings.clone();
        let route = Route::for_tool(tool, &settings);
        if matches!(route.scope, Scope::Write | Scope::Setup)
            || route.current_key(state) != KeyStatus::Ready
            || matches!(self.service_check, Some(ServiceCheck::Running(_)))
        {
            return;
        }
        // Bind a single confirmation to the exact destination and options shown.
        let approved = confirm
            && route.scope == Scope::Remote
            && matches!(self.service_check, Some(ServiceCheck::Confirm(t)) if t == tool)
            && self.open_test_settings.as_ref() == Some(&settings);
        if route.scope == Scope::Remote && !approved {
            self.clear_open_test();
            self.clear_hint(cx);
            self.open_test_settings = Some(settings);
            self.service_check = Some(ServiceCheck::Confirm(tool));
            cx.notify();
            return;
        }
        let credentials = HttpCredentials::new(
            state.credentials,
            &state.credential_issues,
            &settings,
            &state.api_key,
            &state.service_secrets,
        );
        self.clear_open_test();
        self.clear_hint(cx);
        let generation = self.open_test_generation;
        self.open_test_settings = Some(settings.clone());
        self.service_check = Some(ServiceCheck::Running(tool));
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { tool.verify_default(settings, &credentials, approved) });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if generation == this.open_test_generation
                    && this.open_test_settings.as_ref() == Some(&this.model.read(cx).settings)
                {
                    this.service_results.record(
                        &this.model.read(cx).settings,
                        tool,
                        result.is_ok(),
                    );
                    this.service_check = Some(ServiceCheck::Finished(tool, result));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn check_header(
        &self,
        theme: &Theme,
        settings: &Settings,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let Some(check) = &self.service_check else {
            return self.agent_header(theme, cx);
        };
        let tool = match check {
            ServiceCheck::CredentialRetry(t, _)
            | ServiceCheck::Confirm(t)
            | ServiceCheck::Running(t)
            | ServiceCheck::Finished(t, _) => *t,
        };
        let route = Route::for_tool(tool, settings);
        let key = route.current_key(self.model.read(cx));
        let (title, detail) = match check {
            ServiceCheck::CredentialRetry(_, attempt) => route.retry_message(key, *attempt),
            ServiceCheck::Confirm(_) => {
                let sample = match tool {
                    Tool::Ocr => "内置示例图".to_string(),
                    Tool::Action => "示例句和校对指令".to_string(),
                    Tool::Rewrite => "示例句和改写指令".to_string(),
                    Tool::Translate if settings.translate_service == MODEL_SERVICE => {
                        "「Good morning.」和翻译指令".to_owned()
                    }
                    _ => format!(
                        "「{}」",
                        tool.example()["text"].as_str().unwrap_or_default()
                    ),
                };
                (
                    format!("允许向 {} 发送示例？", route.destination(settings)),
                    format!("将发送{sample}。Agent 权限保持不变。"),
                )
            }
            ServiceCheck::Running(_) => (
                format!("正在验证{} · {}", route.title, route.name),
                "正在处理内置示例…".to_owned(),
            ),
            ServiceCheck::Finished(_, result) => (
                format!(
                    "{}{} · {} · {}",
                    route.title,
                    if result.is_ok() {
                        "验证通过"
                    } else {
                        "验证失败"
                    },
                    route.name,
                    if route.scope == Scope::Remote {
                        "外部服务"
                    } else {
                        "本机处理"
                    }
                ),
                match result {
                    Ok(text) | Err(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
                },
            ),
        };
        let confirmation = matches!(check, ServiceCheck::Confirm(_));
        let success = matches!(check, ServiceCheck::Finished(_, Ok(_)));
        let retry = matches!(check, ServiceCheck::CredentialRetry(_, _));
        glass::pane(theme)
            .h(px(64.))
            .flex_shrink_0()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(glyph(
                if success || (retry && key == KeyStatus::Ready) {
                    "icons/check.svg"
                } else {
                    route.icon
                },
                22.,
                theme.accent_text,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .map(|el| {
                        let separator = if confirmation || title.ends_with('…') {
                            ""
                        } else {
                            "。"
                        };
                        accessible::description(el, format!("{title}{separator}{detail}"))
                    })
                    .child(
                        div()
                            .id("verify-title")
                            .truncate()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(tooltip(title.clone()))
                            .child(title),
                    )
                    .child(
                        div()
                            .id("verify-detail")
                            .truncate()
                            .text_size(px(ui::CAPTION))
                            .text_color(theme.text_secondary)
                            .tooltip(tooltip(detail.clone()))
                            .child(detail),
                    ),
            )
            .child(
                TextButton::new(
                    "dismiss-verification",
                    if confirmation { "取消" } else { "关闭" },
                )
                .keyboard()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.clear_open_test();
                    cx.notify();
                })),
            )
            .when(success, |el| el.child(self.handoff_button(cx)))
            .map(|el| {
                #[cfg(target_os = "macos")]
                if retry
                    && let KeyStatus::Failed(error) = key
                    && error.can_open_keychain()
                {
                    return el.child(self.open_keychain_button(cx));
                }
                el
            })
            .when(confirmation, |el| {
                el.child(
                    TextButton::new("confirm-verification", "仅验证一次")
                        .keyboard()
                        .variant(TextButtonVariant::Primary)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.check_service(tool, true, cx)),
                        ),
                )
            })
            .when(matches!(check, ServiceCheck::Finished(_, Err(_))), |el| {
                el.child(
                    TextButton::new("fix-verification", "检查设置")
                        .variant(TextButtonVariant::Control)
                        .keyboard()
                        .on_click(cx.listener(move |this, _, _, cx| this.jump_to_tool(tool, cx))),
                )
            })
            .into_any_element()
    }

    pub(super) fn service_center(
        &self,
        theme: &Theme,
        settings: &Settings,
        viewport: f32,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let routes = Route::defaults(settings);
        let compact = viewport < 450. && routes.len() > 6;
        let column_header = if compact { 30. } else { 33. };
        let footer = if compact { 36. } else { 41. };
        let row_height =
            ((viewport - 150. - column_header - footer) / routes.len() as f32).clamp(29., 67.);
        let running = matches!(self.service_check, Some(ServiceCheck::Running(_)));
        let state = self.model.read(cx);
        let row = |route: Route| {
            let status = route.current_key(state);
            let needs_key = status != KeyStatus::Ready;
            let retry_key =
                matches!(status, KeyStatus::Failed(_)) && self.dirty_forms(cx).is_empty();
            let manage = if route.scope == Scope::Setup || needs_key {
                "设置"
            } else {
                "管理"
            };
            let Route {
                tool,
                title,
                icon,
                name,
                scope,
            } = route;
            let key = |part: &str| gpui::ElementId::Name(format!("{}-{part}", tool.name()).into());
            let status = match scope {
                Scope::Local | Scope::Optional(_, _) if matches!(self.service_check, Some(ServiceCheck::Running(t)) if t == tool) => {
                    "本机验证中…"
                }
                Scope::Local | Scope::Optional(_, _)
                    if self.service_results.result(tool) == Some(true) =>
                {
                    "本机已验证"
                }
                Scope::Local | Scope::Optional(_, _)
                    if self.service_results.result(tool) == Some(false) =>
                {
                    "本机验证失败"
                }
                Scope::Setup => "待设置",
                Scope::Local => "本机可用",
                Scope::Optional(kind, id) => {
                    match self.integrations.availability(kind, id, settings) {
                        Some(true) => "本机已就绪",
                        Some(false) => "本机待准备",
                        None => "本机待验证",
                    }
                }
                Scope::Remote | Scope::Write if needs_key => match (scope, status) {
                    (Scope::Write, KeyStatus::Pending) => "写入 · 正在读密钥",
                    (Scope::Write, KeyStatus::Failed(_)) => "写入 · 密钥读取失败",
                    (Scope::Write, _) => "写入 · 请填写密钥",
                    (_, KeyStatus::Pending) => "外部 · 正在读密钥",
                    (_, KeyStatus::Failed(_)) => "外部 · 密钥读取失败",
                    (_, _) => "外部 · 请填写密钥",
                },
                Scope::Remote => "外发需授权",
                Scope::Write => "写入需授权",
            };
            div()
                .h(px(row_height))
                .flex()
                .items_center()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .w(px(117.))
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .child(glyph(icon, 17., theme.accent_text))
                        .child(
                            div()
                                .text_size(px(ui::ROW_TITLE))
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .pr(px(12.))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id(key("name"))
                                .min_w(px(0.))
                                .max_w_full()
                                .h(px(ui::COMPACT_HEIGHT))
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .pr(px(5.))
                                .rounded(px(ui::INNER_RADIUS))
                                .cursor_pointer()
                                .tab_index(0)
                                .focus(|s| s.border_2().border_color(theme.accent))
                                .hover(|s| s.bg(theme.surface_dim))
                                .tooltip(tooltip(format!("{name} · 点击切换默认服务")))
                                .map(|el| {
                                    accessible::button(
                                        el,
                                        format!("切换{title}服务，{name}，{status}"),
                                        cx.listener(move |this, click, window, cx| {
                                            this.choose_service(tool, click, window, cx)
                                        }),
                                    )
                                })
                                .child(
                                    div()
                                        .min_w(px(0.))
                                        .truncate()
                                        .text_size(px(ui::LABEL))
                                        .text_color(if scope == Scope::Setup {
                                            theme.accent_text
                                        } else {
                                            theme.text_primary
                                        })
                                        .child(name),
                                )
                                .child(glyph("icons/chevron-down.svg", 14., theme.text_secondary)),
                        ),
                )
                .child(
                    div()
                        .w(px(125.))
                        .text_size(px(ui::LABEL))
                        .text_color(theme.text_secondary)
                        .map(|cell| {
                            if !needs_key && matches!(scope, Scope::Remote | Scope::Write) {
                                let target = if scope == Scope::Write {
                                    OpenSection::Collection
                                } else {
                                    OpenSection::Agents
                                };
                                cell.child(
                                    div()
                                        .id(key("permissions"))
                                        .flex()
                                        .h(px(ui::COMPACT_HEIGHT))
                                        .items_center()
                                        .gap(px(4.))
                                        .text_color(theme.accent_text)
                                        .cursor_pointer()
                                        .rounded(px(ui::INNER_RADIUS))
                                        .tab_index(0)
                                        .focus(|s| s.border_2().border_color(theme.accent))
                                        .hover(|s| s.bg(theme.surface_dim))
                                        .tooltip(tooltip(if scope == Scope::Write {
                                            "Agent 写入生词本前需要授权"
                                        } else {
                                            "Agent 向外部发送内容前需要授权"
                                        }))
                                        .map(|el| {
                                            accessible::button(
                                                el,
                                                format!("{title}，{status}，查看授权方式"),
                                                cx.listener(move |this, _, _, cx| {
                                                    this.select_open_section(target, cx)
                                                }),
                                            )
                                        })
                                        .child(status)
                                        .child(glyph("icons/next.svg", 13., theme.accent_text)),
                                )
                            } else {
                                cell.child(status)
                            }
                        }),
                )
                .child(
                    div()
                        .w(px(112.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.))
                        .when(retry_key, |el| {
                            el.child(
                                TextButton::new(key("retry-key"), "重试")
                                    .accessible_label(format!("{title}，重试读取已保存的密钥"))
                                    .disabled(running)
                                    .keyboard()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.retry_service_key(tool, cx);
                                    })),
                            )
                        })
                        .when(
                            !needs_key && !matches!(scope, Scope::Write | Scope::Setup),
                            |el| {
                                el.child(
                                    TextButton::new(key("check"), "验证")
                                        .accessible_label(format!("验证{title}"))
                                        .disabled(running)
                                        .keyboard()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.check_service(tool, false, cx)
                                        })),
                                )
                            },
                        )
                        .child(
                            TextButton::new(key("manage"), manage)
                                .accessible_label(format!("{manage}{title}"))
                                .variant(TextButtonVariant::Bar)
                                .keyboard()
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.jump_to_tool(tool, cx)),
                                ),
                        ),
                )
        };
        let link = |section, label: &'static str, icon| {
            TextButton::new(label, label)
                .icon(icon)
                .keyboard()
                .on_click(cx.listener(move |this, _, _, cx| this.select_open_section(section, cx)))
        };
        let connection = if self.is_open_service_dirty(cx) {
            "连接与安全 · 待保存"
        } else {
            "连接与安全"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.check_header(theme, settings, cx))
            .child(
                glass::pane(theme)
                    .px(px(18.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(column_header))
                            .text_size(px(ui::CAPTION))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child(div().w(px(117.)).child("用途"))
                            .child(div().flex_1().child("默认服务"))
                            .child(div().w(px(125.)).child("Agent 默认权限"))
                            .child(div().w(px(112.)).pr(px(8.)).text_right().child("操作")),
                    )
                    .children(routes.into_iter().map(row))
                    .child(
                        div()
                            .h(px(footer))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .border_t_1()
                            .border_color(theme.border)
                            .child(link(OpenSection::Agents, "接入与权限", "icons/model.svg"))
                            .child(link(
                                OpenSection::Connection,
                                connection,
                                "icons/settings.svg",
                            ))
                            .child(div().flex_1())
                            .child(link(
                                OpenSection::Translate,
                                "工具与示例",
                                "icons/brief.svg",
                            )),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_hints_are_specific_to_the_selected_service() {
        let mut s = Settings {
            translate_service: MODEL_SERVICE.into(),
            writing_service: WritingService::Model,
            model: ModelConfig {
                model: "test-model".into(),
                endpoint: "https://model.example/v1".into(),
                ..Default::default()
            },
            recognize_service: "baidu".into(),
            collection_service: "eudic".into(),
            ..Default::default()
        };
        let mut keys = keychain::ServiceSecrets::new();
        for tool in [Tool::Translate, Tool::Action, Tool::Rewrite] {
            let route = Route::for_tool(tool, &s);
            assert!(route.missing_key(&s, false, &keys));
            assert!(!route.missing_key(&s, true, &keys));
        }
        assert!(!Route::for_tool(Tool::Lookup, &s).missing_key(&s, false, &keys));
        s.model.auth = Some(ModelAuthentication::None);
        assert!(!Route::for_tool(Tool::Translate, &s).missing_key(&s, false, &keys));
        let ocr = Route::for_tool(Tool::Ocr, &s);
        let insert = |keys: &mut keychain::ServiceSecrets, kind, id: &str, field: &str| {
            keys.insert((kind, id.into(), field.into()), "fixture".into());
        };
        insert(&mut keys, ServiceKind::Recognize, "baidu", "client_id");
        insert(&mut keys, ServiceKind::Translate, "baidu", "client_secret");
        assert!(ocr.missing_key(&s, true, &keys));
        insert(&mut keys, ServiceKind::Recognize, "baidu", "client_secret");
        assert!(!ocr.missing_key(&s, false, &keys));
        assert!(Route::for_tool(Tool::Collect, &s).missing_key(&s, true, &keys));
        s.collection_service = "webhook".into();
        assert!(!Route::for_tool(Tool::Collect, &s).missing_key(&s, false, &keys));
        s.translate_service = "deepl".into();
        let deepl = Route::for_tool(Tool::Translate, &s);
        assert!(deepl.missing_key(&s, false, &keys));
        let mut entry = s.service_entry(ServiceKind::Translate, "deepl");
        entry.options.insert("type".into(), " deeplx ".into());
        entry.options.insert(
            "custom_url".into(),
            "https://proxy.example/translate?token=secret".into(),
        );
        s.set_service_entry(entry);
        assert!(!deepl.missing_key(&s, false, &keys));
        assert_eq!(deepl.destination(&s), "DeepL（proxy.example）");
    }

    #[test]
    fn retry_reports_partial_failure_missing_and_recovery_for_shared_model() {
        use crate::state::CredentialIssues;
        let settings = Settings {
            translate_service: MODEL_SERVICE.into(),
            writing_service: WritingService::Model,
            recognize_service: "tencent".into(),
            model: ModelConfig {
                model: "test-model".into(),
                endpoint: "https://model.example/v1".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let keys = keychain::ServiceSecrets::new();
        let issue = keychain::KeychainError::Denied;
        let mut issues = CredentialIssues {
            model: Some(issue),
            token: Some(issue),
            ..Default::default()
        };
        let status = |tool, issues: &CredentialIssues, saved| {
            Route::for_tool(tool, &settings).key_status(
                &settings,
                CredentialAccess::Denied,
                issues,
                saved,
                &keys,
            )
        };
        assert_eq!(status(Tool::Ocr, &issues, false), KeyStatus::Missing);
        assert_eq!(status(Tool::Tts, &issues, false), KeyStatus::Ready);
        let route = Route::for_tool(Tool::Translate, &settings);
        let failed = KeyStatus::Failed(issue);
        assert_eq!(
            route.key_status(&settings, CredentialAccess::Pending, &issues, false, &keys),
            KeyStatus::Pending
        );
        assert_ne!(
            route.retry_message(failed, 1),
            route.retry_message(failed, 2)
        );
        assert!(route.retry_message(failed, 2).1.contains("重试"));
        for tool in [Tool::Translate, Tool::Action, Tool::Rewrite] {
            assert_eq!(status(tool, &issues, false), failed);
        }
        issues.model = None;
        issues
            .services
            .insert((ServiceKind::Recognize, "tencent".into()), issue);
        for tool in [Tool::Translate, Tool::Action, Tool::Rewrite] {
            assert_eq!(status(tool, &issues, false), KeyStatus::Missing);
            assert_eq!(status(tool, &issues, true), KeyStatus::Ready);
        }
        assert_eq!(status(Tool::Ocr, &issues, true), failed);
        assert!(
            route
                .retry_message(KeyStatus::Ready, 3)
                .0
                .contains("已读取")
        );
        assert!(
            route
                .retry_message(KeyStatus::Missing, 3)
                .0
                .contains("尚未保存")
        );
    }

    #[test]
    fn confirmation_names_the_destination_without_revealing_credentials() {
        let mut settings = Settings {
            translate_service: "google".into(),
            ..Default::default()
        };
        let mut entry = settings.service_entry(ServiceKind::Translate, "google");
        entry.options.insert(
            "custom_url".into(),
            "https://person:pw@translate.example/path?token=secret".into(),
        );
        settings.set_service_entry(entry);
        let route = Route::for_tool(Tool::Translate, &settings);
        assert_eq!(route.destination(&settings), "Google（translate.example）");
    }

    #[test]
    fn verification_status_is_per_task_and_expires_on_changes() {
        let mut settings = Settings::default();
        let mut checks = ServiceResults::default();
        checks.record(&settings, Tool::Lookup, true);
        checks.record(&settings, Tool::Translate, false);
        assert_eq!(checks.result(Tool::Lookup), Some(true));
        assert_eq!(checks.result(Tool::Translate), Some(false));
        checks.record(&settings, Tool::Translate, true);
        assert_eq!(checks.result(Tool::Translate), Some(true));
        settings.set_translation_default("bing_dict");
        checks.invalidate_if_changed(&settings);
        assert_eq!(checks.result(Tool::Lookup), None);
        assert_eq!(checks.result(Tool::Translate), Some(true));
        settings.set_translation_default("qwen3");
        checks.invalidate_if_changed(&settings);
        assert_eq!(checks.result(Tool::Translate), None);

        settings.writing_service = WritingService::Qwen3;
        for tool in [Tool::Translate, Tool::Action, Tool::Tts] {
            checks.record(&settings, tool, true);
        }
        let mut service = settings.service_entry(ServiceKind::Translate, "qwen3");
        service.options.insert("port".into(), "11501".into());
        settings.set_service_entry(service);
        checks.invalidate_if_changed(&settings);
        assert_eq!(checks.result(Tool::Translate), None);
        assert_eq!(checks.result(Tool::Action), None);
        assert_eq!(checks.result(Tool::Tts), Some(true));
    }

    #[test]
    fn quick_choices_only_include_the_correct_saved_providers() {
        let mut s = Settings::default();
        for id in ["bing_dict", "qwen3", "ecdict"] {
            s.set_service_entry(s.service_entry(ServiceKind::Translate, id));
        }
        let ids = |tool| {
            saved_providers(&s, tool)
                .iter()
                .map(|d| d.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Tool::Translate), ["qwen3"]);
        assert_eq!(ids(Tool::Lookup), ["ecdict", "bing_dict"]);
        assert_eq!(ids(Tool::Ocr), [SYSTEM_OCR, "rapid", "qrcode"]);
        assert_eq!(ids(Tool::Tts), ["system"]);
    }

    #[test]
    fn saved_screenshot_engines_keep_their_setup_requirements() {
        let mut settings = Settings {
            recognize_service: SYSTEM_OCR.into(),
            ..Default::default()
        };
        let route = Route::for_tool(Tool::Ocr, &settings);
        assert_eq!(route.name, "系统 OCR");
        assert_eq!(route.scope, Scope::Local);
        settings.recognize_service = "glm-ocr".into();
        assert_eq!(
            Route::for_tool(Tool::Ocr, &settings).scope,
            Scope::Optional(ServiceKind::Recognize, "glm-ocr")
        );
    }

    #[test]
    fn rows_show_the_saved_routes_and_separate_privileges() {
        let s = Settings {
            translate_service: "google".into(),
            dictionary_service: "ecdict".into(),
            writing_service: WritingService::Qwen3Small,
            ..Default::default()
        };
        let rows = Route::defaults(&s);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].name, "Google");
        assert_eq!(rows[0].scope, Scope::Remote);
        assert_eq!(rows[1].scope, Scope::Local);
        assert_eq!(rows[2].name, WritingService::Qwen3Small.label());
        assert_eq!(rows[3].name, "Rapid OCR");
        assert_eq!(rows[3].scope, Scope::Local);
        assert_eq!(rows[4].scope, Scope::Local);
        assert_eq!(rows[5].scope, Scope::Setup);
        let s = Settings {
            dictionary_service: "bing_dict".into(),
            collection_service: service::definitions(ServiceKind::Collection)[0]
                .id
                .to_owned(),
            ..s
        };
        assert_eq!(Route::for_tool(Tool::Lookup, &s).scope, Scope::Remote);
        assert_eq!(Route::for_tool(Tool::Collect, &s).scope, Scope::Write);
    }
}
