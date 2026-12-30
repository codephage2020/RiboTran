//! Shortcuts fill only the connection draft. Saving and testing remain explicit.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Provider {
    pub name: &'static str,
    pub endpoint: &'static str,
    pub format: ModelRequestFormat,
    pub models: [(&'static str, &'static str); 2],
}

pub(super) const PROVIDERS: [Provider; 3] = [
    Provider {
        name: "DeepSeek",
        endpoint: "https://api.deepseek.com/chat/completions",
        format: ModelRequestFormat::ChatCompletions,
        models: [("Flash", "deepseek-flash"), ("V4 Pro", "deepseek-v4-pro")],
    },
    Provider {
        name: "OpenAI",
        endpoint: "https://api.openai.com/v1/responses",
        format: ModelRequestFormat::Responses,
        models: [
            ("GPT-6 Luna", "gpt-6-luna"),
            ("GPT-6.1 Terra", "gpt-6.1-terra"),
        ],
    },
    Provider {
        name: "Claude",
        endpoint: "https://api.anthropic.com/v1/messages",
        format: ModelRequestFormat::AnthropicMessages,
        models: [
            ("Haiku 5.5", "claude-haiku-5-5"),
            ("Sonnet 5.6", "claude-sonnet-5-6"),
        ],
    },
];

fn preset(id: &str) -> Option<(Provider, &'static str)> {
    PROVIDERS.into_iter().find_map(|p| {
        p.models
            .into_iter()
            .find(|(_, model)| *model == id)
            .map(|(label, _)| (p, label))
    })
}

pub(super) fn matches_preset(endpoint: &str, id: &str, format: ModelRequestFormat) -> bool {
    preset(id).is_some_and(|(p, _)| p.endpoint == endpoint && p.format == format)
}

fn allowed(provider: Provider, endpoint: &str, protected: bool) -> bool {
    !protected || provider.endpoint == endpoint
}

impl SettingsView {
    fn protected_draft(&self, cx: &App) -> bool {
        !self.model.read(cx).api_key.is_empty()
            || self.model.read(cx).credential_issues.model.is_some()
            || !self.key_input.read(cx).text().trim().is_empty()
            || !self.headers_input.read(cx).text().trim().is_empty()
            || !self.body_input.read(cx).text().trim().is_empty()
            || self.auth_draft.is_some()
    }

    pub(super) fn select_preset(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id.is_empty() {
            self.custom_model = true;
            self.endpoint_input.read(cx).focus(window);
            cx.notify();
            return;
        }
        let Some((provider, _)) = preset(id) else {
            return;
        };
        if !allowed(
            provider,
            self.endpoint_input.read(cx).text().trim(),
            self.protected_draft(cx),
        ) {
            return;
        }
        self.endpoint_input
            .update(cx, |field, cx| field.set_text(provider.endpoint, cx));
        self.model_name_input
            .update(cx, |field, cx| field.set_text(id, cx));
        self.format_draft = provider.format;
        self.custom_model = false;
        self.advanced_open = false;
        self.clear_hint(cx);
        if self.key_input.read(cx).text().is_empty() && self.model.read(cx).api_key.is_empty() {
            self.key_input.read(cx).focus(window);
        }
        cx.notify();
    }

    pub(super) fn preset_label(&self, cx: &App) -> Option<String> {
        let (provider, label) = preset(self.model_name_input.read(cx).text().trim())?;
        (self.endpoint_input.read(cx).text().trim() == provider.endpoint
            && self.format_draft == provider.format)
            .then(|| format!("{} · {label}", provider.name))
    }

    pub(super) fn choose_preset(
        &mut self,
        event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let protected = self.protected_draft(cx);
        let current = self.model_name_input.read(cx).text().trim();
        let endpoint = self.endpoint_input.read(cx).text().trim();
        let mut entries = Vec::new();
        for provider in PROVIDERS {
            if !allowed(provider, endpoint, protected) {
                continue;
            }
            for (name, id) in provider.models {
                entries.push(
                    Choice::new(id, format!("{} · {name}", provider.name))
                        .checked(id == current && endpoint == provider.endpoint),
                );
            }
        }
        entries.push(Choice::new("", "自定义连接…").icon("icons/pen.svg"));
        self.picker = Some(Picker::open(
            event,
            Choices::list(entries),
            window,
            cx.listener(|this, choice: &Option<String>, window, cx| {
                this.picker = None;
                if let Some(value) = choice {
                    this.select_preset(value, window, cx);
                }
                cx.notify();
            }),
            cx,
        ));
        cx.notify();
    }

    pub(super) fn can_offer_presets(&self, cx: &App) -> bool {
        !self.custom_model
            && !self.protected_draft(cx)
            && self.endpoint_input.read(cx).text().trim().is_empty()
            && self.model_name_input.read(cx).text().trim().is_empty()
    }

    pub(super) fn provider_grid(&self, t: &Theme, cx: &Context<Self>) -> gpui::Div {
        let online =
            |provider: Provider| (provider.name, provider.models[0].0, provider.models[0].1);
        let local = crate::local_ai::available();
        let cards = [
            if local {
                ("本机 AI", "在此 Mac 上处理", "local")
            } else {
                ("自定义", "兼容接口", "")
            },
            online(PROVIDERS[0]),
            online(PROVIDERS[1]),
            online(PROVIDERS[2]),
        ];
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(cards.chunks(2).map(|pair| {
                div()
                    .flex()
                    .gap_2()
                    .children(pair.iter().map(|&(name, label, id)| {
                        let on_device = id == "local";
                        let active = on_device && self.using_local_model(cx);
                        let ink = if active {
                            t.accent_text
                        } else {
                            t.text_primary
                        };
                        (if active {
                            glass::raised(t, ui::RADIUS)
                        } else {
                            div().bg(t.surface.alpha(0.27))
                        })
                        .id(gpui::ElementId::Name(format!("preset-{name}").into()))
                        .rounded(px(ui::RADIUS))
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(76.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(ui::ROW_TITLE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(ink)
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(ui::CAPTION))
                                        .text_color(t.text_secondary)
                                        .child(label),
                                ),
                        )
                        .child(glyph(
                            if active {
                                "icons/check.svg"
                            } else if id.is_empty() {
                                "icons/pen.svg"
                            } else {
                                "icons/next.svg"
                            },
                            15.,
                            if active { ink } else { t.text_tertiary },
                        ))
                        .when(!on_device, |item| {
                            item.cursor_pointer()
                                .hover(|s| s.bg(t.accent_soft))
                                .active(|s| s.opacity(ui::PRESS))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_preset(id, window, cx)
                                }))
                        })
                    }))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_remain_with_the_selected_provider() {
        let [first, other, _] = PROVIDERS;
        assert!(allowed(first, first.endpoint, true));
        assert!(!allowed(first, other.endpoint, true));
        assert!(!allowed(first, "", true));
        assert!(!allowed(first, &format!("{}?x", first.endpoint), true));
        assert!(allowed(first, other.endpoint, false));
    }
    #[test]
    fn every_shortcut_round_trips_and_validates() {
        for provider in PROVIDERS {
            for (_, id) in provider.models {
                let mut config = ModelConfig {
                    format: provider.format,
                    ..Default::default()
                };
                config.set_endpoint(provider.endpoint).unwrap();
                config.set_model(id);
                assert!(matches_preset(
                    &config.endpoint,
                    &config.model,
                    config.format
                ));
                assert!(config.missing_fields(true).is_empty());
                assert!(!config.missing_fields(false).is_empty());
            }
        }
    }
}
