//! Open Service tab: expose RiboTran's configured translation, action, OCR, TTS and
//! wordbook services over a configurable local or LAN HTTP interface.

use super::*;
use crate::api::Tool;
use ribotran_core::config::parse_allowed_origins;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum OpenSection {
    #[default]
    Overview,
    Agents,
    Connection,
    Translate,
    Actions,
    Recognize,
    Speech,
    Collection,
}

impl OpenSection {
    fn key(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Connection => "connection",
            Self::Agents => "agents",
            Self::Translate => "translate",
            Self::Actions => "actions",
            Self::Recognize => "recognize",
            Self::Speech => "speech",
            Self::Collection => "collection",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Overview => "我的服务",
            Self::Connection => "连接与安全",
            Self::Agents => "接入与权限",
            Self::Translate => "翻译与词典",
            Self::Actions => "写作动作",
            Self::Recognize => "图片与文档",
            Self::Speech => "朗读与分享",
            Self::Collection => "生词本",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Overview => "icons/previous.svg",
            Self::Connection => "icons/settings.svg",
            Self::Agents => "icons/model.svg",
            Self::Translate => "icons/translate.svg",
            Self::Actions => "icons/pen.svg",
            Self::Recognize => "icons/scan.svg",
            Self::Speech => "icons/voice.svg",
            Self::Collection => "icons/bookmark.svg",
        }
    }

    fn tools(self) -> &'static [Tool] {
        match self {
            Self::Overview | Self::Connection | Self::Agents => &[],
            Self::Translate => &[
                Tool::Lookup,
                Tool::Detect,
                Tool::Translate,
                Tool::Batch,
                Tool::Compare,
            ],
            Self::Actions => &[Tool::Action, Tool::Explain, Tool::Rewrite, Tool::Reply],
            Self::Recognize => &[Tool::Ocr, Tool::OcrTranslate, Tool::Qr, Tool::Document],
            Self::Speech => &[Tool::Tts, Tool::Card],
            Self::Collection => &[Tool::Collect],
        }
    }

    fn selected(self, current: Tool) -> Tool {
        match self {
            Self::Connection => Tool::Services,
            Self::Overview | Self::Agents => current,
            _ if self.tools().contains(&current) => current,
            _ => self.tools()[0],
        }
    }
}

/// Compare edits with what the user opened. The live configuration can be
/// reloaded independently while the settings window is open.
#[derive(Default)]
pub(super) struct ConnectionSnapshot {
    port: u16,
    lan: bool,
    auth: bool,
    origins: Vec<String>,
}

impl From<&ribotran_core::Settings> for ConnectionSnapshot {
    fn from(settings: &ribotran_core::Settings) -> Self {
        Self {
            port: settings.server_port,
            lan: settings.server_lan && !settings.local_only,
            auth: settings.server_auth_required,
            origins: settings.server_allowed_origins.clone(),
        }
    }
}

#[derive(Debug)]
pub(super) enum EndpointTest {
    Running,
    Finished {
        status: Option<u16>,
        elapsed: u128,
        preview: String,
        output: String,
        ok: bool,
    },
}

impl EndpointTest {
    fn finished(result: Result<(u16, u128, String), String>) -> Self {
        let (status, elapsed, output) = match result {
            Ok(reply) => reply,
            Err(message) => {
                return Self::Finished {
                    status: None,
                    elapsed: 0,
                    preview: message.clone(),
                    output: message,
                    ok: false,
                };
            }
        };
        let reply = serde_json::from_str::<Value>(&output).ok();
        let mut ok = status == 200;
        let preview = if let Some(reply) = reply {
            let data = &reply["data"];
            if reply["code"] != 200 || !ok {
                ok = false;
                reply["message"]
                    .as_str()
                    .unwrap_or("请检查服务设置。")
                    .to_owned()
            } else if let Some(endpoints) = data["endpoints"].as_array() {
                format!("已连通，提供 {} 个 HTTP 工具。", endpoints.len())
            } else if let Some(items) = data["results"].as_array() {
                let count = items.iter().filter(|item| item["text"].is_string()).count();
                ok = count == items.len();
                format!("{} 个引擎中有 {count} 个返回了译文。", items.len())
            } else if let Some(text) = data
                .as_str()
                .or(data["text"].as_str())
                .or(data["content"].as_str())
            {
                text.to_string()
            } else if let Some(language) = data["language"].as_str() {
                format!(
                    "识别为 {language}，建议翻译为 {}",
                    data["target"].as_str().unwrap_or_default()
                )
            } else {
                data.to_string()
            }
        } else {
            output.clone()
        };
        let mut short: String = preview.chars().take(155).collect();
        if short.len() < preview.len() {
            short.push('…');
        }
        Self::Finished {
            status: Some(status),
            elapsed,
            preview: short,
            output,
            ok,
        }
    }
}

/// Only public examples reach the clipboard. A protected service reads its token
/// from the user's shell when the command is run.
fn http_command(tool: Tool, base: &str, auth: bool, body: &str) -> String {
    let target = format!("{base}/v1{}", tool.path());
    let file = match tool {
        Tool::Tts => Some("ribotran.wav"),
        Tool::Card => Some("ribotran.png"),
        _ => None,
    };
    #[cfg(target_os = "windows")]
    {
        let headers = if auth {
            r#" -Headers @{Authorization="Bearer $env:RIBOTRAN_TOKEN"}"#
        } else {
            ""
        };
        let output = file
            .map(|name| format!(" -OutFile '{name}'"))
            .unwrap_or_default();
        let escaped = body.replace('\'', "''");
        format!(
            "Invoke-RestMethod -Method Post -Uri '{target}'{headers} -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes('{escaped}')){output}"
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let headers = if auth {
            r#" -H "Authorization: Bearer $RIBOTRAN_TOKEN""#
        } else {
            ""
        };
        let output = file.map(|name| format!(" -o '{name}'")).unwrap_or_default();
        let escaped = body.replace('\'', "'\\''");
        format!(
            "curl -fsS '{target}' -H 'Content-Type: application/json'{headers}{output} --data-binary '{escaped}'"
        )
    }
}

impl SettingsView {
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
            state.store.save_change(&state.settings, &next)?;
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

    pub(super) fn load_open_service_form(&mut self, cx: &mut Context<Self>) {
        self.clear_open_test();
        let saved = ConnectionSnapshot::from(&self.model.read(cx).settings);
        self.server_lan_draft = saved.lan;
        self.server_auth_draft = saved.auth;
        self.server_token_clear = false;
        self.port_input.update(cx, |input, cx| {
            input.set_text(saved.port.to_string(), cx);
        });
        self.server_token_input
            .update(cx, |input, cx| input.clear(cx));
        let origins_text = saved.origins.join("\n");
        self.server_origins_input
            .update(cx, |input, cx| input.set_text(origins_text, cx));
        self.open_snapshot = saved;
    }

    /// Enabling local processing turns off LAN access immediately. Preserve
    /// edits to the port, origins and credentials without staging a LAN restart.
    pub(super) fn restrict_connection_draft(&mut self) {
        self.open_snapshot.lan = false;
        self.server_lan_draft = false;
    }

    pub(super) fn is_open_service_dirty(&self, cx: &App) -> bool {
        let saved = &self.open_snapshot;
        self.port_input.read(cx).text().trim() != saved.port.to_string()
            || self.server_lan_draft != saved.lan
            || self.server_auth_draft != saved.auth
            || !self.server_token_input.read(cx).text().trim().is_empty()
            || self.server_token_clear
            || parse_allowed_origins(self.server_origins_input.read(cx).text())
                .map_or(true, |origins| origins != saved.origins)
    }

    pub(super) fn save_open_service(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_section = OpenSection::Connection;
        let port_text = self.port_input.read(cx).text().trim().to_string();
        let Ok(port) = port_text.parse::<u16>() else {
            self.fail("请输入 1–65535 之间的端口号");
            self.port_input.read(cx).focus(window);
            cx.notify();
            return false;
        };
        if port == 0 {
            self.fail("请输入 1–65535 之间的端口号");
            self.port_input.read(cx).focus(window);
            cx.notify();
            return false;
        }
        let origins_text = self.server_origins_input.read(cx).text().to_string();
        let allowed_origins = match parse_allowed_origins(&origins_text) {
            Ok(origins) => origins,
            Err(message) => {
                self.fail(message);
                self.server_origins_input.read(cx).focus(window);
                cx.notify();
                return false;
            }
        };
        let entered_token = self.server_token_input.read(cx).text().trim().to_string();
        let new_token = (!entered_token.is_empty()).then_some(entered_token);
        let clear_token = self.server_token_clear && new_token.is_none();
        let lan = self.server_lan_draft;
        let auth_required = self.server_auth_draft || lan;

        let result = self.model.update(cx, |state, cx| {
            state.apply_open_service(
                port,
                lan,
                auth_required,
                new_token,
                clear_token,
                allowed_origins,
                cx,
            )
        });
        match result {
            Ok(()) => {
                self.load_open_service_form(cx);
                self.say("已保存开放服务设置");
                cx.notify();
                true
            }
            Err(message) => {
                self.fail(message);
                cx.notify();
                false
            }
        }
    }

    fn set_lan_draft(&mut self, lan: bool, cx: &mut Context<Self>) {
        if lan && self.model.read(cx).settings.local_only {
            self.fail("仅限本机处理，局域网共享已关闭。");
            cx.notify();
            return;
        }
        if self.server_lan_draft == lan {
            return;
        }
        self.clear_open_test();
        self.server_lan_draft = lan;
        if lan {
            self.server_auth_draft = true;
            self.server_token_clear = false;
        }
        self.clear_hint(cx);
        cx.notify();
    }

    fn toggle_auth_draft(&mut self, cx: &mut Context<Self>) {
        if self.server_lan_draft && self.server_auth_draft {
            self.fail("局域网模式必须启用访问令牌保护");
            cx.notify();
            return;
        }
        self.clear_open_test();
        self.server_auth_draft = !self.server_auth_draft;
        self.clear_hint(cx);
        cx.notify();
    }

    fn generate_server_token(&mut self, cx: &mut Context<Self>) {
        self.clear_open_test();
        let token = keychain::generate_server_token();
        self.server_token_input
            .update(cx, |input, cx| input.set_text(token.clone(), cx));
        self.server_auth_draft = true;
        self.server_token_clear = false;
        self.model
            .update(cx, |state, cx| state.write_clipboard_quiet(token, cx));
        self.keep_hint("已生成新令牌并复制到剪贴板，保存后生效");
        cx.notify();
    }

    fn copy_server_token(&mut self, cx: &mut Context<Self>) {
        let draft = self.server_token_input.read(cx).text().trim().to_string();
        let token = if !draft.is_empty() {
            draft
        } else {
            self.model.read(cx).server_token.clone()
        };
        if token.is_empty() {
            self.fail("还没有可复制的令牌");
            cx.notify();
            return;
        }
        self.model
            .update(cx, |state, cx| state.write_clipboard_quiet(token, cx));
        self.say("已复制令牌");
        cx.notify();
    }

    fn mark_clear_server_token(&mut self, cx: &mut Context<Self>) {
        if self.server_lan_draft {
            self.fail("局域网模式需要访问令牌，请先切回「仅本机」");
            cx.notify();
            return;
        }
        self.server_token_input
            .update(cx, |input, cx| input.clear(cx));
        self.clear_open_test();
        self.server_token_clear = true;
        self.server_auth_draft = false;
        self.keep_hint("保存后将清除系统凭据库中的访问令牌");
        cx.notify();
    }

    pub(super) fn copy_text(&mut self, text: String, label: &str, cx: &mut Context<Self>) {
        self.model
            .update(cx, |state, cx| state.write_clipboard_quiet(text, cx));
        self.say(format!("已复制{label}"));
        cx.notify();
    }

    pub(super) fn jump_to_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let settings = &self.model.read(cx).settings;
        let (tab, kind, id) = match tool {
            Tool::Action | Tool::Explain | Tool::Rewrite | Tool::Reply
                if settings.writing_service == WritingService::Model
                    || crate::writing::resolve(settings, true, tool != Tool::Action)
                        == Some(WritingService::Model) =>
            {
                (
                    SettingsTab::Translate,
                    ServiceKind::Translate,
                    MODEL_SERVICE,
                )
            }
            Tool::Action | Tool::Explain | Tool::Rewrite | Tool::Reply => {
                self.select_tab(SettingsTab::Actions, cx);
                self.action_scroll.set_offset(Default::default());
                if self.selected_action.as_deref() == Some(TRANSLATE_ID)
                    && !self.action_dirty(cx)
                    && !self.preview.as_ref().is_some_and(PreviewRecord::is_running)
                {
                    self.select_action(ribotran_core::config::IMPROVE_ID.into(), cx);
                }
                return;
            }
            Tool::Collect => (
                SettingsTab::Actions,
                ServiceKind::Collection,
                &*settings.collection_service,
            ),
            Tool::Tts => (
                SettingsTab::Speech,
                ServiceKind::Tts,
                &*settings.tts_service,
            ),
            Tool::Ocr | Tool::OcrTranslate => (
                SettingsTab::Translate,
                ServiceKind::Recognize,
                &*settings.recognize_service,
            ),
            Tool::Qr => (SettingsTab::Translate, ServiceKind::Recognize, "qrcode"),
            Tool::Lookup => (
                SettingsTab::Translate,
                ServiceKind::Translate,
                &*settings.dictionary_service,
            ),
            _ => (
                SettingsTab::Translate,
                ServiceKind::Translate,
                &*settings.translate_service,
            ),
        };
        let id = id.to_owned();
        if tab == SettingsTab::Translate {
            self.translation_section = TranslationSection::for_service(kind);
        }
        self.select_tab(tab, cx);
        if !id.is_empty() {
            self.select_definition(kind, &id, cx);
        }
        if tool == Tool::Collect {
            self.action_scroll.scroll_to_bottom();
        }
    }

    pub(super) fn clear_open_test(&mut self) {
        self.open_test_generation += 1;
        self.open_test = None;
        self.open_test_settings = None;
        self.service_check = None;
    }

    pub(super) fn select_open_section(&mut self, section: OpenSection, cx: &mut Context<Self>) {
        if section == self.open_section {
            return;
        }
        self.clear_open_test();
        self.open_section = section;
        if section == OpenSection::Agents {
            self.integrations.refresh_skills();
        }
        if !matches!(section, OpenSection::Connection | OpenSection::Collection) {
            self.integrations.tool = section.selected(self.integrations.tool);
        }
        self.clear_hint(cx);
        cx.notify();
    }

    pub(super) fn run_endpoint_test(&mut self, cx: &mut Context<Self>) {
        if matches!(self.open_test, Some(EndpointTest::Running))
            || matches!(
                self.open_section,
                OpenSection::Overview | OpenSection::Agents | OpenSection::Collection
            )
        {
            return;
        }
        if self.is_open_service_dirty(cx) {
            self.fail("请先保存或放弃连接设置，再运行示例。");
            cx.notify();
            return;
        }
        let state = self.model.read(cx);
        let Some(server) = &state.server else {
            self.fail("开启 HTTP 服务后可在这里试运行。");
            cx.notify();
            return;
        };
        let port = server.port();
        let token = state
            .settings
            .server_auth_required
            .then(|| state.server_token.clone());
        if token.as_deref() == Some("") {
            self.fail("请在「连接与安全」中设置访问令牌。");
            cx.notify();
            return;
        }
        let tool = self.open_section.selected(self.integrations.tool);
        let path = format!("/v1{}", tool.path());
        let body =
            (tool != Tool::Services).then(|| tool.local_example(&state.settings).to_string());
        let method = if body.is_some() { "POST" } else { "GET" };
        self.clear_hint(cx);
        self.clear_open_test();
        let generation = self.open_test_generation;
        self.open_test_settings = Some(self.model.read(cx).settings.clone());
        self.open_test = Some(EndpointTest::Running);
        cx.notify();

        let (sender, receiver) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let outcome = crate::server::test_local_endpoint(
                port,
                token.as_deref(),
                method,
                &path,
                body.as_deref(),
            );
            let _ = sender.send_blocking(EndpointTest::finished(outcome));
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let outcome = receiver.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.open_test_generation != generation {
                    return;
                }
                this.open_test = Some(outcome.unwrap_or_else(|_| {
                    EndpointTest::finished(Err("测试意外中断，请重试。".into()))
                }));
                cx.notify();
            });
        })
        .detach();
    }

    fn test_button(&self, label: &'static str, cx: &Context<Self>) -> TextButton {
        let testing = matches!(self.open_test, Some(EndpointTest::Running));
        let state = self.model.read(cx);
        let ready = state.server.is_some()
            && (!state.settings.server_auth_required || !state.server_token.is_empty());
        TextButton::new("open-run", if testing { "运行中…" } else { label })
            .keyboard()
            .icon("icons/play.svg")
            .variant(if self.open_section == OpenSection::Connection {
                TextButtonVariant::Plain
            } else {
                TextButtonVariant::Primary
            })
            .disabled(testing || !ready || self.is_open_service_dirty(cx))
            .on_click(cx.listener(|this, _, _, cx| this.run_endpoint_test(cx)))
    }

    fn test_panel(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (title, preview, ok, copy_label) = match self.open_test.as_ref() {
            Some(EndpointTest::Finished {
                status,
                elapsed,
                preview,
                ok,
                ..
            }) => {
                let label = if *ok { "成功" } else { "请检查" };
                let title = status
                    .map(|code| format!("{label} · HTTP {code} · {elapsed} ms"))
                    .unwrap_or_else(|| "连接失败".to_owned());
                (title, Some(preview.clone()), *ok, "复制响应")
            }
            _ if matches!(
                self.open_section.selected(self.integrations.tool),
                Tool::Ocr | Tool::OcrTranslate
            ) =>
            {
                ("正在识别，首次使用可能需要几分钟。".into(), None, true, "")
            }
            _ => ("正在等待响应…".into(), None, true, ""),
        };
        div()
            .rounded(px(ui::INNER_RADIUS))
            .bg(if ok {
                theme.accent_soft
            } else {
                theme.surface_dim
            })
            .px(px(10.))
            .py(px(5.))
            .flex()
            .flex_col()
            .text_size(px(ui::CAPTION))
            .line_height(px(ui::CAPTION_LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if ok {
                                theme.accent_text
                            } else {
                                theme.text_primary
                            })
                            .child(title),
                    )
                    .when(preview.is_some(), |row| {
                        row.child(
                            TextButton::icon_only("copy-test-result", "icons/copy.svg", copy_label)
                                .keyboard()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(EndpointTest::Finished { output, .. }) =
                                        &this.open_test
                                    {
                                        this.copy_text(output.clone(), "响应", cx);
                                    }
                                })),
                        )
                    })
                    .child(
                        TextButton::icon_only("close-test", "icons/close.svg", "关闭结果")
                            .keyboard()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_open_test();
                                cx.notify();
                            })),
                    ),
            )
            .when_some(preview, |card, content| {
                card.child(div().pb(px(3.)).child(content))
            })
    }

    pub(super) fn open_service_tab(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::Settings,
        viewport: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if self.open_section == OpenSection::Overview {
            return self.service_center(theme, settings, viewport, cx);
        }
        let state = self.model.read(cx);
        let saved_token = !state.server_token.is_empty();
        let needs_token = settings.server_enabled && settings.server_auth_required && !saved_token;
        let running = state.server.is_some() && !needs_token;
        let problem = settings.server_enabled && !running && !needs_token;
        let url = state
            .server
            .as_ref()
            .map(|s| s.display_url())
            .unwrap_or_else(|| format!("http://127.0.0.1:{}", settings.server_port));
        let selected = self.open_section;
        let dirty = self.is_open_service_dirty(cx);
        let scope = if settings.server_lan && !settings.local_only {
            "局域网"
        } else {
            "仅本机"
        };
        let badge = if needs_token {
            "等待令牌"
        } else if running {
            "运行中"
        } else if problem {
            "待连接"
        } else {
            "已关闭"
        };
        let status = if needs_token && state.credential_issues.token.is_some() {
            "无法读取已保存的令牌。请点「重试读取访问令牌」。".to_owned()
        } else if needs_token && state.credentials == CredentialAccess::Pending {
            "正在读取访问令牌…".to_owned()
        } else if needs_token {
            "请在「连接与安全」中生成并保存访问令牌。".to_owned()
        } else if running {
            let auth = if settings.server_auth_required {
                " · 令牌保护"
            } else {
                ""
            };
            format!("{url} · {scope}{auth}")
        } else if problem {
            state
                .server_error
                .clone()
                .unwrap_or_else(|| "等待服务启动，请检查端口和令牌。".to_string())
        } else {
            "开启后，即可在浏览器试用并接入自己的应用。".to_owned()
        };
        let tool = match selected {
            OpenSection::Collection | OpenSection::Connection => Tool::Lookup,
            _ => selected.selected(self.integrations.tool),
        };
        let console_url = format!(
            "http://127.0.0.1:{}/console#{}",
            settings.server_port,
            &tool.path()[1..]
        );
        let header = if selected == OpenSection::Agents {
            self.agent_header(theme, cx)
        } else {
            glass::pane(theme)
                .h(px(64.))
                .flex_shrink_0()
                .px(px(16.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(glyph(
                    "icons/globe.svg",
                    22.,
                    if running {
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
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(group_title(theme, "HTTP 服务"))
                                .child(
                                    div()
                                        .px(px(8.))
                                        .py(px(1.))
                                        .rounded_full()
                                        .bg(if running {
                                            theme.accent_soft
                                        } else {
                                            theme.surface_dim
                                        })
                                        .text_color(if running {
                                            theme.accent_text
                                        } else {
                                            theme.text_secondary
                                        })
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(badge),
                                ),
                        )
                        .child(
                            div()
                                .id("open-status")
                                .truncate()
                                .text_size(px(ui::CAPTION))
                                .text_color(theme.text_secondary)
                                .tooltip(tooltip(status.clone()))
                                .child(status),
                        ),
                )
                .when(running, |row| {
                    let base = url.clone();
                    row.child(
                        TextButton::icon_only("copy-service-url", "icons/copy.svg", "复制服务地址")
                            .keyboard()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text(base.clone(), "服务地址", cx)
                            })),
                    )
                    .child(
                        TextButton::new("open-console", "打开试用台")
                            .keyboard()
                            .icon("icons/external.svg")
                            .variant(TextButtonVariant::Control)
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&console_url))),
                    )
                })
                .when(problem, |row| {
                    row.child(
                        TextButton::new("restart-server", "重试")
                            .keyboard()
                            .variant(TextButtonVariant::Control)
                            .icon("icons/retry.svg")
                            .disabled(dirty)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_open_test();
                                this.clear_hint(cx);
                                this.model.update(cx, |state, cx| {
                                    state.reconcile_server(cx);
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                })
                .when(!settings.server_enabled, |row| {
                    row.child(
                        TextButton::new("quick-copy-mcp", "复制 MCP 配置")
                            .keyboard()
                            .variant(TextButtonVariant::Control)
                            .icon("icons/copy.svg")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.copy_registration(false, cx)),
                            ),
                    )
                })
                .child(
                    div()
                        .id("open-service-master-toggle")
                        .tab_index(0)
                        .focus(|s| s.border_2().border_color(theme.accent))
                        .cursor_pointer()
                        .pl(px(4.))
                        .py(px(8.))
                        .active(|style| style.opacity(ui::PRESS))
                        .tooltip(tooltip(if settings.server_enabled {
                            "关闭 HTTP 服务"
                        } else {
                            "开启 HTTP 服务"
                        }))
                        .map(|el| {
                            accessible::button(
                                el,
                                if settings.server_enabled {
                                    "关闭 HTTP 服务"
                                } else {
                                    "开启 HTTP 服务"
                                },
                                cx.listener(|this, _, _, cx| this.toggle_server(cx)),
                            )
                        })
                        .child(toggle_switch(
                            theme,
                            "open-service-master",
                            settings.server_enabled,
                        )),
                )
                .into_any_element()
        };

        let height = (viewport - 74. - 64. - 12.).max(216.);
        let row_height = ((height - 42.) / 8.).clamp(27., 38.);
        let nav_row = |section: OpenSection| {
            let active = selected == section;
            let caption = match section {
                OpenSection::Connection if dirty => "待保存".into(),
                OpenSection::Connection if !running => badge.into(),
                OpenSection::Connection => settings.server_port.to_string(),
                OpenSection::Overview | OpenSection::Agents => String::new(),
                OpenSection::Collection if settings.http_collection => "已授权".into(),
                OpenSection::Collection => "未授权".into(),
                _ => section.tools().len().to_string(),
            };
            div()
                .id(gpui::ElementId::Name(
                    format!("open-nav-{}", section.key()).into(),
                ))
                .relative()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(9.))
                .flex_shrink_0()
                .h(px(row_height))
                .rounded(px(ui::RADIUS))
                .cursor_pointer()
                .hover(|s| s.bg(theme.surface_dim))
                .active(|s| s.opacity(ui::PRESS))
                .tab_index(0)
                .focus(|s| s.border_2().border_color(theme.accent))
                .map(|el| {
                    accessible::button(
                        el,
                        format!(
                            "{}{}",
                            section.title(),
                            if active { "，已选中" } else { "" }
                        ),
                        cx.listener(move |this, _, _, cx| this.select_open_section(section, cx)),
                    )
                })
                .child(crate::components::selection(
                    gpui::ElementId::Name(format!("open-pill-{}", section.key()).into()),
                    active,
                    theme,
                    ui::RADIUS,
                ))
                .child(glyph(
                    section.icon(),
                    17.,
                    if active {
                        theme.accent_text
                    } else {
                        theme.text_secondary
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(ui::ROW_TITLE))
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active {
                            theme.accent_text
                        } else {
                            theme.text_primary
                        })
                        .child(section.title()),
                )
                .child(
                    div()
                        .text_size(px(ui::CAPTION))
                        .text_color(if active {
                            theme.accent_text
                        } else {
                            theme.text_tertiary
                        })
                        .child(caption),
                )
        };
        let sidebar = div().w(px(LIST_WIDTH)).flex_shrink_0().p(px(6.)).child(
            div()
                .id("open-service-nav-list")
                .max_h(px(height - 14.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(nav_row(OpenSection::Overview))
                .child(nav_row(OpenSection::Agents))
                .child(nav_row(OpenSection::Connection))
                .child(
                    div()
                        .flex_shrink_0()
                        .mx(px(8.))
                        .my(px(5.))
                        .border_t_1()
                        .border_color(theme.border),
                )
                .children(
                    [
                        OpenSection::Translate,
                        OpenSection::Actions,
                        OpenSection::Recognize,
                        OpenSection::Speech,
                        OpenSection::Collection,
                    ]
                    .map(nav_row),
                ),
        );
        let detail = match selected {
            OpenSection::Connection => self.open_connection_detail(theme, saved_token, cx),
            OpenSection::Agents => {
                self.integrations(theme, settings, running.then_some(url.as_str()), height, cx)
            }
            _ => self.open_capability_detail(theme, settings, &url, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(header)
            .child(
                glass::pane(theme)
                    .flex()
                    .h(px(height))
                    .child(sidebar)
                    .child(fade_in(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .my(px(12.))
                            .border_l_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .id(gpui::ElementId::Name(
                                        format!("open-scroll-{}", selected.key()).into(),
                                    ))
                                    .h(px(height - 26.))
                                    .overflow_y_scroll()
                                    .px(px(16.))
                                    .pb(px(6.))
                                    .child(detail),
                            ),
                        gpui::ElementId::Name(format!("open-detail-{}", selected.key()).into()),
                        FADE,
                    )),
            )
            .into_any_element()
    }

    fn open_connection_detail(
        &self,
        theme: &Theme,
        has_saved_token: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let lan = self.server_lan_draft;
        let auth = self.server_auth_draft;
        let saved = has_saved_token && !self.server_token_clear;
        let entered = !self.server_token_input.read(cx).text().trim().is_empty();
        let local_only = self.model.read(cx).settings.local_only;
        let scope_hint = if local_only {
            "已开启「仅限本机处理」，仅本机应用可连接。"
        } else if lan {
            "允许局域网连接。HTTP 为明文，仅在可信网络使用。处理范围由服务和请求权限决定。"
        } else {
            "仅本机应用可连接。处理范围由所选服务和请求权限决定。"
        };
        let token_hint = if saved && !entered {
            "已保存令牌。留空沿用，输入新值可替换。"
        } else {
            "保存到系统凭据库。请求时使用 Bearer 令牌。"
        };
        let port = self.port_input.read(cx).text().trim();
        let scope = div().flex().items_center().gap_1().children(
            [
                (false, "open-scope-local", "仅本机连接"),
                (true, "open-scope-lan", "局域网"),
            ]
            .map(|(value, id, title)| {
                TextButton::new(id, title)
                    .keyboard()
                    .variant(TextButtonVariant::Segment)
                    .disabled(value && local_only)
                    .selected(lan == value)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_lan_draft(value, cx)))
            }),
        );
        let port_control = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().w(px(80.)).flex_shrink_0().child(Field {
                input: self.port_input.clone(),
                kind: FieldKind::Line,
            }))
            .child(
                TextButton::new("choose-http-port", "选择空闲端口")
                    .keyboard()
                    .on_click(cx.listener(|this, _, _, cx| {
                        match crate::server::available_port() {
                            Ok(port) => {
                                this.clear_open_test();
                                this.port_input.update(cx, |input, cx| {
                                    input.set_text(port.to_string(), cx);
                                });
                                this.keep_hint("已选空闲端口，保存后生效");
                            }
                            Err(message) => this.fail(message),
                        }
                        cx.notify();
                    })),
            )
            .when(port != "60828", |row| {
                row.child(
                    TextButton::new("reset-http-port", "恢复 60828")
                        .keyboard()
                        .icon("icons/retry.svg")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.port_input
                                .update(cx, |input, cx| input.set_text("60828", cx));
                            this.clear_hint(cx);
                            cx.notify();
                        })),
                )
            })
            .when(port == "60828", |row| {
                row.child(
                    div()
                        .text_size(px(ui::CAPTION))
                        .text_color(theme.text_secondary)
                        .child("默认端口"),
                )
            });
        let auth_control = div()
            .id("open-auth-toggle")
            .flex()
            .items_center()
            .gap_2()
            .h(px(ui::COMPACT_HEIGHT))
            .when(!lan, |row| {
                row.cursor_pointer()
                    .tab_index(0)
                    .focus(|s| s.border_2().border_color(theme.accent))
                    .map(|el| {
                        accessible::button(
                            el,
                            if auth {
                                "停用访问令牌"
                            } else {
                                "启用访问令牌"
                            },
                            cx.listener(|this, _, _, cx| this.toggle_auth_draft(cx)),
                        )
                    })
            })
            .child(toggle_switch(theme, "open-auth-required", auth))
            .child(
                div()
                    .text_size(px(ui::LABEL))
                    .text_color(theme.text_primary)
                    .child(if lan {
                        "局域网访问必须使用令牌"
                    } else {
                        "启用访问令牌"
                    }),
            );
        let token_control = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w(px(0.)).child(Field {
                input: self.server_token_input.clone(),
                kind: FieldKind::Line,
            }))
            .child(
                TextButton::new("open-generate-token", "生成并复制")
                    .keyboard()
                    .on_click(cx.listener(|this, _, _, cx| this.generate_server_token(cx))),
            )
            .when(entered || saved, |row| {
                row.child(
                    TextButton::icon_only("open-copy-token", "icons/copy.svg", "复制令牌")
                        .keyboard()
                        .on_click(cx.listener(|this, _, _, cx| this.copy_server_token(cx))),
                )
            })
            .when(saved && !lan, |row| {
                row.child(
                    TextButton::icon_only("open-clear-token", "icons/delete.svg", "保存时清除令牌")
                        .keyboard()
                        .on_click(cx.listener(|this, _, _, cx| this.mark_clear_server_token(cx))),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(group_title(theme, "连接与安全"))
                    .child(self.test_button("检查连接", cx)),
            )
            .when(self.open_test.is_some(), |view| {
                view.child(self.test_panel(theme, cx))
            })
            .child(field_row(theme, "监听范围", scope, Some(scope_hint.into())))
            .child(field_row(
                theme,
                "端口",
                port_control,
                (port != "60828")
                    .then(|| "请在扩展的「本机连接」里填入相同端口，再点「测试连接」。".into()),
            ))
            .child(field_row(
                theme,
                "访问保护",
                auth_control,
                self.server_token_clear
                    .then(|| "保存后清除系统凭据库中的令牌。".into()),
            ))
            .when(auth || saved || entered, |view| {
                view.child(field_row(
                    theme,
                    "访问令牌",
                    token_control,
                    Some(token_hint.into()),
                ))
            })
            .child(field_row(
                theme,
                "网页来源",
                Field {
                    input: self.server_origins_input.clone(),
                    kind: FieldKind::Origins,
                },
                Some(
                    "跨域调用时每行填一个来源，如 http://localhost:3000。内置试用台可直接连接。"
                        .into(),
                ),
            ))
            .into_any_element()
    }

    fn open_capability_detail(
        &self,
        theme: &Theme,
        settings: &ribotran_core::Settings,
        base: &str,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let section = self.open_section;
        let tool = section.selected(self.integrations.tool);
        let collection = tool == Tool::Collect;
        let auth = settings.server_auth_required;
        let mut args = tool.local_example(settings);
        let example_label = local_example_label(tool, &args);
        let body = args.to_string();
        let command = http_command(tool, base, auth, &body);
        if args.get("image_base64").is_some() {
            args["image_base64"] = Value::String("…内置示例图片…".into());
        }
        // Give the code viewer break opportunities between fields without
        // changing whitespace inside strings.
        let fields = args
            .as_object()
            .expect("example is a JSON object")
            .iter()
            .map(|(key, value)| format!(r#""{key}": {value}"#))
            .collect::<Vec<_>>()
            .join(", ");
        let preview = format!("{{{fields}}}");
        let allow_write = settings.http_collection;
        let has_collector = !settings.collection_service.is_empty();
        let dirty = self.is_open_service_dirty(cx);
        let guidance = if dirty {
            "请先保存或放弃连接设置。"
        } else if collection && !allow_write {
            "授权后可复制写入命令。每次调用都需要 save=true。"
        } else if collection && !has_collector {
            "请在「动作」中选择生词本。"
        } else if auth && self.model.read(cx).server_token.is_empty() {
            "请在「连接与安全」中设置访问令牌。"
        } else if auth {
            "命令从环境变量 RIBOTRAN_TOKEN 读取令牌。"
        } else if self.model.read(cx).server.is_none() {
            "开启 HTTP 服务后即可试运行。"
        } else if collection {
            "调用方将原文与释义发送至已选生词本。"
        } else if args["service"] == "qwen3" || tool == Tool::Compare {
            "示例使用本机模型。可在「接入与权限」检查模型，或在试用台切换服务。"
        } else if matches!(tool, Tool::Ocr | Tool::OcrTranslate | Tool::Qr) {
            "复制时包含完整图片。可在试用台换用自己的图片。"
        } else {
            "示例仅在本机处理。可在试用台编辑参数和切换服务。"
        };
        let caption = |text: &'static str| {
            div()
                .text_size(px(ui::CAPTION))
                .line_height(px(ui::CAPTION_LINE))
                .text_color(theme.text_secondary)
                .child(text)
        };
        let path = format!("POST /v1{}", tool.path());
        let display = match tool {
            Tool::Tts => "WAV",
            Tool::Card => "PNG",
            _ => "JSON",
        };
        let can_configure = !matches!(tool, Tool::Qr | Tool::Card | Tool::Detect);
        let selector = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .children(section.tools().iter().copied().map(|option| {
                let title = match option {
                    Tool::Action => "自定义动作",
                    Tool::Detect => "语言识别",
                    Tool::Batch => "批量翻译",
                    Tool::Document => "文档与字幕",
                    _ => option.label(),
                };
                TextButton::new(option.name(), title)
                    .keyboard()
                    .variant(TextButtonVariant::Segment)
                    .selected(tool == option)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.integrations.tool != option {
                            this.clear_open_test();
                            this.integrations.tool = option;
                            this.clear_hint(cx);
                            cx.notify();
                        }
                    }))
            }));
        let write_access = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(group_title(theme, "生词本写入"))
                    .child(
                        div()
                            .id("open-write-access")
                            .tab_index(0)
                            .focus(|s| s.border_2().border_color(theme.accent))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .map(|el| {
                                accessible::button(
                                    el,
                                    if allow_write {
                                        "关闭 HTTP 生词本写入"
                                    } else {
                                        "允许 HTTP 写入生词本"
                                    },
                                    cx.listener(|this, _, _, cx| this.toggle_http_collection(cx)),
                                )
                            })
                            .child(caption("允许 HTTP 写入"))
                            .child(toggle_switch(theme, "http-collection", allow_write)),
                    ),
            )
            .child(caption(
                "每次写入都要传入 save=true。MCP 另需 --allow-remote 和 --allow-collection。",
            ))
            .child(div().text_size(px(ui::LABEL)).child(if has_collector {
                format!(
                    "原文与释义将发往 {}",
                    settings.service_label(ServiceKind::Collection, &settings.collection_service)
                )
            } else {
                "尚未选择生词本".to_owned()
            }));
        let request = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(ui::INNER_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.paper.alpha(0.4))
            .p(px(11.))
            .text_size(px(ui::CAPTION))
            .line_height(px(ui::CAPTION_LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .font_family(theme.mono_font.clone())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.accent_text)
                            .child(path),
                    )
                    .child(caption(display)),
            )
            .child(div().font_family(theme.mono_font.clone()).child(preview));
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(px(5.))
            .items_center()
            .when(!collection, |row| {
                row.child(self.test_button("运行示例", cx))
            })
            .child(
                TextButton::new("copy-command", "复制命令")
                    .keyboard()
                    .variant(TextButtonVariant::Control)
                    .disabled(dirty || (collection && (!allow_write || !has_collector)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_text(command.clone(), "调用命令", cx);
                    })),
            )
            .child(
                TextButton::new("copy-arguments", "复制 JSON")
                    .keyboard()
                    .icon("icons/copy.svg")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_text(body.clone(), "请求体", cx);
                    })),
            )
            .when(can_configure, |row| {
                row.child(
                    TextButton::new("open-tool-settings", "去设置")
                        .keyboard()
                        .on_click(cx.listener(move |this, _, _, cx| this.jump_to_tool(tool, cx))),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(!collection, |view| {
                view.child(selector).child(caption(tool.summary())).child(
                    div()
                        .text_size(px(ui::LABEL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.accent_text)
                        .child(example_label),
                )
            })
            .when(collection, |view| view.child(write_access))
            .when(self.open_test.is_none(), |view| view.child(request))
            .when(self.open_test.is_some(), |view| {
                view.child(self.test_panel(theme, cx))
            })
            .child(buttons)
            .child(caption(guidance))
            .into_any_element()
    }
}

/// Name pinned sample providers explicitly so a local fallback can never
/// look like a successful verification of the user's external default.
fn local_example_label(tool: Tool, args: &Value) -> String {
    let name = |kind: ServiceKind, id: &str| {
        if kind == ServiceKind::Translate && matches!(id, "system" | MODEL_SERVICE) {
            WritingService::System.label()
        } else {
            service::definition(kind, id).map_or("内置服务", |d| d.name)
        }
    };
    let service = args["service"].as_str().unwrap_or_default();
    let kind = match tool {
        Tool::Tts => ServiceKind::Tts,
        Tool::Ocr | Tool::OcrTranslate => ServiceKind::Recognize,
        _ => ServiceKind::Translate,
    };
    let label = match tool {
        Tool::Compare => args["services"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|id| name(kind, id))
            .collect::<Vec<_>>()
            .join("、"),
        Tool::OcrTranslate => format!(
            "{} → {}",
            name(kind, service),
            name(
                ServiceKind::Translate,
                args["translate_service"].as_str().unwrap_or_default()
            )
        ),
        Tool::Qr => "二维码解码".into(),
        Tool::Reply => "预设回复".into(),
        _ => name(kind, service).to_owned(),
    };
    format!("仅测试本机服务 · {label}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn connection_scope_follows_local_processing_without_resetting_the_port() {
        let mut settings = ribotran_core::Settings {
            server_lan: true,
            server_port: 51234,
            server_auth_required: true,
            ..Default::default()
        };
        assert!(ConnectionSnapshot::from(&settings).lan);
        settings.local_only = true;
        let snapshot = ConnectionSnapshot::from(&settings);
        assert!(!snapshot.lan);
        assert_eq!(snapshot.port, 51234);
        assert!(snapshot.auth);
    }

    #[test]
    fn navigation_lists_every_tool_once_and_keeps_writes_separate() {
        let mut listed = vec![Tool::Services];
        for section in [
            OpenSection::Translate,
            OpenSection::Actions,
            OpenSection::Recognize,
            OpenSection::Speech,
        ] {
            for &tool in section.tools() {
                assert!(!listed.contains(&tool));
                assert_eq!(section.selected(tool), tool);
                listed.push(tool);
            }
        }
        assert!(Tool::exposed(false).all(|tool| listed.contains(&tool)));
        assert!(!listed.contains(&Tool::Collect));
        assert_eq!(OpenSection::Collection.tools(), [Tool::Collect]);
        assert_eq!(
            OpenSection::Connection.selected(Tool::Collect),
            Tool::Services
        );
        assert_eq!(Tool::Collect.example()["save"], true);
    }

    #[test]
    fn trials_follow_local_preferences_and_keep_cloud_defaults_out() {
        use ribotran_core::config::WritingService;
        let mut settings = ribotran_core::Settings {
            translate_service: "translategemma".into(),
            writing_service: WritingService::Qwen3Small,
            ..Default::default()
        };
        let image = Tool::OcrTranslate.local_example(&settings);
        assert_eq!(image["translate_service"], "translategemma");
        assert_eq!(image["service"], "rapid");
        assert_eq!(
            Tool::Rewrite.local_example(&settings)["service"],
            "qwen3-small"
        );
        settings.recognize_service = "qrcode".into();
        let qr = Tool::OcrTranslate.local_example(&settings);
        assert_eq!(qr["service"], "qrcode");
        assert_eq!(qr["image_base64"], Tool::Qr.example()["image_base64"]);
        assert!(local_example_label(Tool::OcrTranslate, &qr).contains("TranslateGemma"));
        settings.tts_service = "phonon".into();
        let speech = Tool::Tts.local_example(&settings);
        assert_eq!(speech["service"], "phonon");
        assert_eq!(speech["lang"], "en");
        settings.recognize_service = "system".into();
        for tool in [Tool::Ocr, Tool::OcrTranslate] {
            assert_eq!(tool.local_example(&settings)["service"], "system");
            assert_eq!(tool.example()["service"], "rapid");
        }
        settings.recognize_service = "rapid".into();
        settings.tts_service = "system".into();
        settings.translate_service = "google".into();
        let example = Tool::Translate.local_example(&settings);
        assert!(local_example_label(Tool::Translate, &example).contains("Qwen3"));
        settings.writing_service = WritingService::Model;
        for tool in Tool::exposed(false) {
            let args = tool.local_example(&settings);
            assert_eq!(args["local_only"], true);
            assert_eq!(args, tool.example());
        }
    }

    #[test]
    fn copied_commands_use_the_active_port_and_only_reference_auth_by_name() {
        let base = "http://127.0.0.1:12345";
        for tool in Tool::ALL {
            let body = tool.example().to_string();
            let anonymous = http_command(*tool, base, false, &body);
            assert!(anonymous.contains(&format!("{base}/v1{}", tool.path())));
            assert!(!anonymous.contains("Authorization"));
            let protected = http_command(*tool, base, true, &body);
            assert!(protected.contains("RIBOTRAN_TOKEN"));
            assert!(protected.contains("Authorization"));
            assert!(!protected.contains("…"));
            assert_eq!(protected.contains("ribotran.wav"), *tool == Tool::Tts);
            assert_eq!(protected.contains("ribotran.png"), *tool == Tool::Card);
        }
    }

    #[test]
    fn preview_marks_transport_and_partial_failures_and_keeps_complete_reply() {
        for (status, reply, success) in [
            (200, json!({"code":200, "data":"hello"}), true),
            (200, json!({"code":400,"message":"invalid"}), false),
            (401, json!({"code":401,"message":"token"}), false),
            (
                200,
                json!({"code":200,"data":{"results":[{"text":"ok"},{"error":"offline"}]}}),
                false,
            ),
            (
                200,
                json!({"code":200,"data":{"text":"很长的译文".repeat(90)}}),
                true,
            ),
        ] {
            let EndpointTest::Finished {
                ok,
                preview,
                output,
                ..
            } = EndpointTest::finished(Ok((status, 4, reply.to_string())))
            else {
                panic!()
            };
            assert_eq!(ok, success);
            assert!(preview.chars().count() <= 156);
            assert_eq!(output, reply.to_string());
        }
    }
}
