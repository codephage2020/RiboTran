//! Local integrations live next to the running app's version and listener.
use super::*;
use crate::agent::{Client, Status as SkillStatus};
use crate::api::Tool;
use serde_json::json;

pub(super) struct IntegrationView {
    pub(super) tool: Tool,
    pub(super) checking: bool,
    inventory: Vec<ModelStatus>,
    skills: Option<[SkillStatus; Client::ALL.len()]>,
    pub(super) advanced: bool,
}

struct ModelStatus {
    def: &'static service::ServiceDefinition,
    entry: service::ServiceEntry,
    message: Option<String>,
}

impl ModelStatus {
    fn current(&self, settings: &ribotran_core::Settings) -> bool {
        settings.service_entry(self.def.kind, self.def.id).options == self.entry.options
    }
}

impl IntegrationView {
    pub(super) fn refresh_skills(&mut self) {
        self.skills = None;
    }

    pub(super) fn ready(
        &self,
        def: &service::ServiceDefinition,
        settings: &ribotran_core::Settings,
    ) -> bool {
        self.availability(def.kind, def.id, settings) == Some(true)
    }

    pub(super) fn availability(
        &self,
        kind: ServiceKind,
        id: &str,
        settings: &ribotran_core::Settings,
    ) -> Option<bool> {
        self.inventory
            .iter()
            .find(|status| {
                status.def.id == id && status.def.kind == kind && status.current(settings)
            })
            .map(|status| status.message.is_none())
    }

    pub(super) fn remember(
        &mut self,
        def: &'static service::ServiceDefinition,
        entry: service::ServiceEntry,
        message: Option<String>,
    ) {
        let updated = ModelStatus {
            def,
            entry,
            message,
        };
        if let Some(row) = self
            .inventory
            .iter_mut()
            .find(|s| s.def.kind == def.kind && s.def.id == def.id)
        {
            *row = updated;
        } else {
            self.inventory.push(updated);
        }
    }
}

impl Default for IntegrationView {
    fn default() -> Self {
        Self {
            tool: Tool::Lookup,
            checking: false,
            inventory: Vec::new(),
            skills: None,
            advanced: false,
        }
    }
}

impl SettingsView {
    pub(super) fn copy_registration(&mut self, codex: bool, cx: &mut Context<Self>) {
        let config = if codex {
            crate::mcp::codex_command()
        } else {
            crate::mcp::config()
        };
        match config {
            Ok(text) => {
                self.model
                    .update(cx, |state, cx| state.write_clipboard_quiet(text, cx));
                self.say(if codex {
                    "已复制 Codex 注册命令"
                } else {
                    "已复制 MCP 配置"
                });
            }
            Err(message) => self.fail(message),
        }
        cx.notify();
    }

    fn choose_tool(
        &mut self,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choices = Tool::exposed(false)
            .map(|tool| {
                Choice::new(tool.name(), tool.label())
                    .detail(tool.path())
                    .checked(self.integrations.tool == tool)
            })
            .collect();
        self.picker = Some(Picker::open(
            click,
            Choices::list(choices),
            window,
            cx.listener(|this, pick: &Option<String>, _, cx| {
                this.picker = None;
                if let Some(tool) = Tool::exposed(false).find(|t| Some(t.name()) == pick.as_deref())
                {
                    this.clear_open_test();
                    this.integrations.tool = tool;
                    this.clear_hint(cx);
                }
                cx.notify();
            }),
            cx,
        ));
        cx.notify();
    }

    pub(super) fn copy_example(&mut self, mcp: bool, cx: &mut Context<Self>) {
        let tool = self.integrations.tool;
        let args = tool.local_example(&self.model.read(cx).settings);
        let text = if mcp {
            json!({"name":tool.name(), "arguments":args})
        } else {
            args
        };
        self.model.update(cx, |state, cx| {
            state.write_clipboard_quiet(text.to_string(), cx)
        });
        self.say(if mcp {
            "已复制 tools/call 参数"
        } else {
            "已复制 HTTP 请求体"
        });
        cx.notify();
    }

    pub(super) fn toggle_http_collection(&mut self, cx: &mut Context<Self>) {
        if self.model.read(cx).settings.local_only {
            self.fail("仅限本机处理，HTTP 生词本写入已关闭。");
            cx.notify();
            return;
        }
        let saved = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            next.http_collection = !next.http_collection;
            state.store.save_change(&state.settings, &next)?;
            state.settings = next;
            cx.notify();
            Ok::<_, anyhow::Error>(())
        });
        if saved.is_err() {
            self.fail("生词本权限保存失败，请检查配置目录权限。");
        } else {
            self.clear_open_test();
            self.say(if self.model.read(cx).settings.http_collection {
                "已允许 HTTP 写入，每次调用仍需传入 save=true"
            } else {
                "已关闭 HTTP 写入权限"
            });
        }
        cx.notify();
    }

    fn check_local_models(&mut self, cx: &mut Context<Self>) {
        if self.integrations.checking || self.preparation.is_some() {
            return;
        }
        self.integrations.checking = true;
        self.integrations.inventory.clear();
        let settings = self.model.read(cx).settings.clone();
        let task = cx.background_executor().spawn(async move {
            let mut inventory = ribotran_core::local::Inventory::default();
            let mut results = Vec::new();
            for kind in [
                ServiceKind::Translate,
                ServiceKind::Recognize,
                ServiceKind::Tts,
            ] {
                for def in service::definitions(kind) {
                    if !service_forms::is_optional_model(def) {
                        continue;
                    }
                    let Some(status) = inventory.model_status(def, &settings) else {
                        continue;
                    };
                    results.push(ModelStatus {
                        def,
                        entry: settings.service_entry(kind, def.id),
                        message: status.err(),
                    });
                }
            }
            results
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |this, cx| {
                this.integrations.checking = false;
                this.integrations.inventory = results;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn handoff_button(&self, cx: &Context<Self>) -> TextButton {
        TextButton::new("agent-handoff", "复制给 Agent")
            .keyboard()
            .variant(TextButtonVariant::Primary)
            .icon("icons/copy.svg")
            .on_click(cx.listener(|this, _, _, cx| {
                match this.model.update(cx, AppState::copy_agent_handoff) {
                    Ok(()) => this.say("已复制接入说明"),
                    Err(error) => this.fail(error),
                }
                cx.notify();
            }))
    }

    pub(super) fn agent_header(&self, theme: &Theme, cx: &Context<Self>) -> gpui::AnyElement {
        let overview = self.open_section == open_service::OpenSection::Overview;
        let waiting = overview && self.model.read(cx).credentials == CredentialAccess::Pending;
        let (title, detail) = if waiting {
            (CREDENTIAL_WAIT, CREDENTIAL_HELP)
        } else if overview {
            (
                "我的服务",
                "点服务名切换。Agent 默认仅在本机处理，外发需授权。",
            )
        } else {
            (
                "让 Agent 使用 RiboTran",
                "把说明粘贴到本机 Agent 对话里，再写上你想做的事。",
            )
        };
        glass::pane(theme)
            .h(px(64.))
            .flex_shrink_0()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(glyph("icons/model.svg", 22., theme.accent_text))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .map(|el| accessible::description(el, format!("{title}。{detail}")))
                    .child(group_title(theme, title))
                    .child(
                        div()
                            .text_size(px(ui::CAPTION))
                            .text_color(theme.text_secondary)
                            .child(detail),
                    ),
            )
            .child(self.handoff_button(cx))
            .into_any_element()
    }

    fn skill_row(
        &self,
        client: Client,
        status: SkillStatus,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let (action, detail) = match status {
            SkillStatus::Available => (
                "安装技能",
                match client {
                    Client::Codex => "在新对话输入 $ribotran 即可使用",
                    Client::Claude => "在新对话输入 /ribotran 即可使用",
                },
            ),
            SkillStatus::Installed => (
                "移除",
                match client {
                    Client::Codex => "已安装 · 在新对话中输入 $ribotran",
                    Client::Claude => "已安装 · 在新对话中输入 /ribotran",
                },
            ),
            SkillStatus::Moved => ("更新技能", "技能内容或程序路径可更新"),
            SkillStatus::Conflict => ("复制路径", "已保留同名文件或链接目录"),
            SkillStatus::Unavailable => ("重新检查", "无法读取个人技能目录"),
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .py(px(3.))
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
                            .font_weight(FontWeight::MEDIUM)
                            .child(client.name()),
                    )
                    .child(
                        div()
                            .id(("skill-location", client as usize))
                            .text_size(px(ui::CAPTION))
                            .text_color(theme.text_secondary)
                            .truncate()
                            .tooltip(tooltip(client.path()))
                            .child(detail),
                    ),
            )
            .child(
                TextButton::new(("agent-skill", client as usize), action)
                    .keyboard()
                    .accessible_label(format!("{}，{action}", client.name()))
                    .variant(if status == SkillStatus::Installed {
                        TextButtonVariant::Plain
                    } else {
                        TextButtonVariant::Control
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.integrations.refresh_skills();
                        match status {
                            SkillStatus::Conflict => {
                                this.copy_text(client.path().to_owned(), "技能路径", cx)
                            }
                            SkillStatus::Unavailable => this.clear_hint(cx),
                            _ => match client.apply(status) {
                                Ok(()) => this.say(match status {
                                    SkillStatus::Installed => "已移除技能",
                                    SkillStatus::Moved => "已更新技能",
                                    _ => "已安装，打开新对话即可用",
                                }),
                                Err(error) => this.fail(error),
                            },
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    pub(super) fn integrations(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::Settings,
        server: Option<&str>,
        height: f32,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let label = theme.text_secondary;
        let tool = self.integrations.tool;
        let count = Tool::exposed(false).count();
        let statuses = *self
            .integrations
            .skills
            .get_or_insert_with(|| Client::ALL.map(Client::status));
        let advanced = self.integrations.advanced;
        let compact = height < 310.;

        let model_inventory =
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(self.integrations.inventory.iter().map(|status| {
                    let def = status.def;
                    let current = status.current(settings);
                    let message = if current {
                        status.message.as_deref().unwrap_or("已就绪")
                    } else {
                        "设置已改变，请重新检查"
                    };
                    let added = is_base_service(def.kind, def.id)
                        || settings
                            .services
                            .iter()
                            .any(|entry| entry.kind == def.kind && entry.id == def.id);
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(ui::CAPTION))
                        .child(
                            div()
                                .w(px(136.))
                                .truncate()
                                .text_color(theme.text_primary)
                                .child(def.name),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .line_height(px(ui::CAPTION_LINE))
                                .text_color(if !current || status.message.is_some() {
                                    label
                                } else {
                                    theme.accent_text
                                })
                                .child(message.to_owned()),
                        )
                        .child(
                            TextButton::new(
                                gpui::ElementId::Name(format!("configure-{}", def.id).into()),
                                if added { "设置" } else { "添加" },
                            )
                            .keyboard()
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.translation_section =
                                        TranslationSection::for_service(def.kind);
                                    this.select_tab(
                                        if def.kind == ServiceKind::Tts {
                                            SettingsTab::Speech
                                        } else {
                                            SettingsTab::Translate
                                        },
                                        cx,
                                    );
                                    if added {
                                        this.select_definition(def.kind, def.id, cx);
                                    } else {
                                        this.add_service(def.kind, def.id, cx);
                                    }
                                },
                            )),
                        )
                }));

        let caption = |text: String| {
            div()
                .text_size(px(ui::CAPTION))
                .line_height(px(ui::CAPTION_LINE))
                .text_color(label)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(if compact { 4. } else { 10. }))
            .child(group_title(theme, "接入与权限"))
            .child(caption(
                "默认仅在本机处理。使用外部服务时，先让 Agent 说明发送内容和服务商，再在客户端授权。写入生词本需另行允许。".into(),
            ))
            .child(div().border_t_1().border_color(theme.border).pt(px(6.)).child(group_title(theme, "安装技能（可选）")))
            .children(
                Client::ALL
                    .into_iter()
                    .zip(statuses)
                    .map(|(client, status)| self.skill_row(client, status, theme, cx)),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .pt(px(6.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        TextButton::new(
                            "agent-more",
                            if advanced {
                                "收起接入方式"
                            } else {
                                "更多接入方式"
                            },
                        ).keyboard()
                        .icon(if advanced {
                            "icons/chevron-up.svg"
                        } else {
                            "icons/chevron-down.svg"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.integrations.advanced = !this.integrations.advanced;
                            cx.notify();
                        })),
                    )
                    .when(!advanced, |row| {
                        row.child(caption("MCP、命令行、HTTP".into()))
                    }),
            )
            .when(advanced, |view| {
                view.child(caption(format!(
                    "MCP 默认提供 {count} 个本机只读工具。仅为可信客户端添加 --allow-remote 才可调用外部服务。HTTP 和命令行请用 local_only 或 --local-only 限定本机处理。"
                )))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            TextButton::new("copy-mcp", "复制 MCP 配置").keyboard()
                                .variant(TextButtonVariant::Control)
                                .icon("icons/copy.svg")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.copy_registration(false, cx)),
                                ),
                        )
                        .child(
                            TextButton::new("copy-codex", "Codex 命令").keyboard()
                                .variant(TextButtonVariant::Control)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.copy_registration(true, cx)),
                                ),
                        )
                        .child(
                            TextButton::new("copy-cli", "CLI 示例").keyboard()
                                .variant(TextButtonVariant::Control)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    match crate::mcp::lookup_command() {
                                        Ok(cmd) => this.copy_text(cmd, "本机查词命令", cx),
                                        Err(message) => {
                                            this.fail(message);
                                            cx.notify();
                                        }
                                    }
                                })),
                        ),
                )
                .child(
                    div()
                        .border_t_1()
                        .border_color(theme.border)
                        .pt(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .items_center()
                                .child(
                                    select_control(theme, "integration-tool", tool.label())
                                        .tab_index(0)
                                        .focus(|s| s.border_2().border_color(theme.accent))
                                        .map(|el| accessible::button(el, format!("选择工具，{}", tool.label()), cx.listener(Self::choose_tool))),
                                )
                                .child(
                                    TextButton::new("copy-mcp-example", "MCP 参数").keyboard()
                                        .icon("icons/copy.svg")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.copy_example(true, cx)
                                        })),
                                )
                                .child(
                                    TextButton::new("copy-http-example", "请求体").keyboard()
                                        .icon("icons/copy.svg")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.copy_example(false, cx)
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(ui::CAPTION))
                                .font_family(theme.mono_font.clone())
                                .text_color(label)
                                .child(format!("{}  ·  POST /v1{}", tool.name(), tool.path())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(ui::LABEL))
                                .child("HTTP"),
                        )
                        .map(|row| match server {
                            Some(base) => row.children(
                                [
                                    ("copy-agent-doc", "技能地址", "/skill.md"),
                                    ("copy-manifest", "清单地址", "/v1/services"),
                                    ("copy-spec", "OpenAPI", "/openapi.json"),
                                ]
                                .map(|(id, title, path)| {
                                    let url = format!("{base}{path}");
                                    TextButton::new(id, title).keyboard().icon("icons/copy.svg").on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.copy_text(url.clone(), title, cx)
                                        }),
                                    )
                                }),
                            ),
                            None => row.child(
                                TextButton::new("agent-connection", "前往连接与安全").keyboard().on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.select_open_section(
                                            open_service::OpenSection::Connection,
                                            cx,
                                        )
                                    }),
                                ),
                            ),
                        }),
                )
            })
            .child(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .pt(px(if compact { 4. } else { 8. }))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(ui::LABEL))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("可选模型与声线"),
                            )
                            .child(caption("检查 Ollama 模型和 Kokoro 声线。".into())),
                    )
                    .child(
                        TextButton::new(
                            "check-local-services",
                            if self.integrations.checking {
                                "检查中…"
                            } else {
                                "检查可选模型"
                            },
                        ).keyboard()
                        .variant(TextButtonVariant::Control)
                        .disabled(self.integrations.checking || self.preparation.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.check_local_models(cx))),
                    ),
            )
            .when(!self.integrations.inventory.is_empty(), |view| {
                view.child(model_inventory)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ribotran_core::Settings;
    use std::collections::BTreeSet;

    #[test]
    fn each_read_only_tool_has_a_local_example_that_matches_its_public_schema() {
        let mut names = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for tool in Tool::exposed(false) {
            assert!(names.insert(tool.name()) && paths.insert(tool.path()));
            let args = tool.example();
            let schema = tool.schema();
            assert_eq!(args["local_only"], true);
            for required in schema["required"].as_array().unwrap() {
                assert!(args.get(required.as_str().unwrap()).is_some(), "{args}");
            }
            for (name, value) in args.as_object().unwrap() {
                let spec = &schema["properties"][name];
                let valid = match spec["type"].as_str() {
                    Some("string") => value.is_string(),
                    Some("array") => value.is_array(),
                    Some("boolean") => value.is_boolean(),
                    _ => false,
                };
                assert!(valid, "{name}: {args}");
                if let Some(choices) = spec["enum"].as_array() {
                    assert!(choices.contains(value), "{args}");
                }
            }
        }
        assert_eq!(paths.len(), 16);
        assert!(!paths.contains("/collect"));
    }

    #[test]
    fn readiness_is_tied_to_the_model_and_its_saved_runtime_options() {
        let mut view = IntegrationView::default();
        let mut settings = Settings::default();
        let kind = ServiceKind::Translate;
        let def = service::definition(kind, "qwen3").unwrap();
        let mut entry = settings.service_entry(kind, def.id);
        view.remember(def, entry.clone(), None);
        assert!(view.ready(def, &settings));
        assert!(!view.ready(service::definition(kind, "qwen3-small").unwrap(), &settings));
        entry.enabled = true;
        settings.set_service_entry(entry.clone());
        assert!(view.ready(def, &settings));
        entry.options.insert("port".into(), "11435".into());
        settings.set_service_entry(entry.clone());
        assert!(!view.ready(def, &settings));
        view.remember(def, entry.clone(), None);
        assert!(view.ready(def, &settings));
        view.remember(def, entry, Some("stopped".into()));
        assert_eq!(view.inventory.len(), 1);
        assert!(!view.ready(def, &settings));
    }
}
