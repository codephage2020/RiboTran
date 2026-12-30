//! Edit the translation model, authentication and provider-specific fields.
use super::*;
use crate::motion::TURN;
use gpui::{Transformation, radians};

/// The API key stays in the credential store and the masked editor. Avoid
/// Debug here because custom headers and request bodies can also be private.
#[derive(Default)]
pub(super) struct ModelSnapshot(ModelConfig);

pub(super) const MODEL_CONFLICT: &str =
    "模型设置已在外部更新。请先记下草稿，再点「放弃」载入最新设置。";

impl ModelSnapshot {
    fn verify(&self, current: &ModelConfig) -> Result<(), &'static str> {
        if self.0 == *current {
            Ok(())
        } else {
            Err(MODEL_CONFLICT)
        }
    }
}

impl SettingsView {
    /// Only show model feedback and controls alongside the open model form.
    pub(super) fn model_is_open(&self) -> bool {
        self.tab == SettingsTab::Translate
            && self.translation_section == TranslationSection::Engines
            && !self.catalog_open.contains(&ServiceKind::Translate)
            && self.selected_id(ServiceKind::Translate).as_deref() == Some(MODEL_SERVICE)
    }

    fn check_model(&mut self, cx: &mut Context<Self>) {
        // Settings can change between rendering the button and its activation.
        let state = self.model.read(cx);
        if !self.model_is_open()
            || !self.dirty_forms(cx).is_empty()
            || self.model_snapshot.verify(&state.settings.model).is_err()
            || state.credential_issues.model.is_some()
            || state.check_running
            || !can_check_model(&state.settings, !state.api_key.is_empty())
        {
            return;
        }
        self.clear_hint(cx);
        self.model.update(cx, |state, cx| state.run_check(cx));
    }

    pub(super) fn using_local_model(&self, cx: &App) -> bool {
        let state = self.model.read(cx);
        state.settings.model.endpoint.trim().is_empty()
            && state.settings.model.model.trim().is_empty()
            && crate::local_ai::available()
    }

    /// What the 翻译 page says about the model service: the running check, the reason it
    /// did not pass, what is still missing, or when it last passed.
    pub(super) fn model_status(&self, cx: &App) -> Option<String> {
        let state = self.model.read(cx);
        if state.check_running {
            return Some("正在检查模型服务…".to_string());
        }
        if self.using_local_model(cx) {
            return None;
        }
        if state.settings.local_only {
            return Some("仅限本机处理，已暂停自选模型验证。".into());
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

    pub(super) fn model_changed_externally(&self, cx: &App) -> bool {
        self.model_snapshot
            .verify(&self.model.read(cx).settings.model)
            .is_err()
    }

    pub(super) fn refresh_model_if_clean(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model_changed_externally(cx) && !self.is_model_dirty(cx) {
            cx.defer_in(window, |this, _, cx| {
                if this.model_changed_externally(cx) && !this.is_model_dirty(cx) {
                    this.load_model_form(cx);
                    if this
                        .hint
                        .as_ref()
                        .is_some_and(|hint| hint.text == MODEL_CONFLICT)
                    {
                        this.clear_hint(cx);
                    }
                }
            });
        }
    }

    pub(super) fn load_model_form(&mut self, cx: &mut Context<Self>) {
        let (endpoint, model_name, format, auth, headers, body) = {
            let settings = &self.model.read(cx).settings;
            self.model_snapshot = ModelSnapshot(settings.model.clone());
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

    pub(super) fn is_model_dirty(&self, cx: &App) -> bool {
        let saved = &self.model_snapshot.0;
        self.endpoint_input.read(cx).text().trim() != saved.endpoint
            || self.model_name_input.read(cx).text().trim() != saved.model
            || self.format_draft != saved.format
            || self.auth_draft != saved.auth
            || !self.key_input.read(cx).text().trim().is_empty()
            || !json_matches(self.headers_input.read(cx).text(), &headers_value(saved))
            || !json_matches(
                self.body_input.read(cx).text(),
                &Value::Object(saved.body.clone()),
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
        if self.model_changed_externally(cx) {
            self.model_save_error(MODEL_CONFLICT, cx);
            return;
        }
        let state = self.model.read(cx);
        let guard = match state.store.lock_current(&state.settings) {
            Ok(guard) => guard,
            Err(error) => {
                self.model_save_error(error.to_string(), cx);
                return;
            }
        };
        let deleted = keychain::delete_api_key();
        drop(guard);
        match deleted {
            Ok(()) => {
                self.model.update(cx, |state, cx| {
                    state.api_key.clear();
                    state.model_key_updated();
                    cx.notify();
                });
                self.key_input.update(cx, |input, cx| input.clear(cx));
                self.say("已从系统凭据库删除 API Key。");
            }
            Err(error) => self.fail(error.guidance()),
        }
        cx.notify();
    }

    fn model_save_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        // An engine and the model can both have drafts. Show the failing form
        // before focusing its field, even when another engine was selected.
        self.select_definition(ServiceKind::Translate, MODEL_SERVICE, cx);
        self.fail(message);
        cx.notify();
    }

    /// Save the model service. Returns whether the form went through; a validation error
    /// leaves the draft alone so the field can be fixed.
    pub(super) fn save_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Err(message) = self
            .model_snapshot
            .verify(&self.model.read(cx).settings.model)
        {
            self.model_save_error(message, cx);
            return false;
        }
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
            self.model_save_error(message, cx);
            self.endpoint_input.read(cx).focus(window);
            return false;
        }
        // When authentication was disabled there was no reason to read a
        // stored key. Never implicitly reuse that unknown key at a new origin.
        if entered_key.is_empty()
            && auth_disabled
            && current_key.is_empty()
            && settings.model.resolved_auth() != ModelAuthentication::None
        {
            self.model_save_error("启用认证时，请输入当前服务的密钥。", cx);
            self.key_input.read(cx).focus(window);
            return false;
        }
        if (!current_key.is_empty() || self.model.read(cx).credential_issues.model.is_some())
            && entered_key.is_empty()
            && settings.model.endpoint_url().map(|url| url.origin()) != saved_origin
        {
            self.model_save_error("已更换服务地址，请输入新服务的密钥或清除原密钥。", cx);
            self.key_input.read(cx).focus(window);
            return false;
        }
        if let Err(message) = settings.model.set_headers_json(&headers) {
            self.advanced_open = true;
            self.model_save_error(message, cx);
            self.headers_input.read(cx).focus(window);
            return false;
        }
        if let Err(message) = settings.model.set_body_json(&body) {
            self.advanced_open = true;
            self.model_save_error(message, cx);
            self.body_input.read(cx).focus(window);
            return false;
        }

        let mut secrets = keychain::SecretChanges::default();
        let api_key = if entered_key.is_empty() {
            current_key
        } else {
            secrets.set_model_key(&entered_key);
            entered_key
        };
        if let Err(error) = secrets.save_change(&store, &self.model.read(cx).settings, &settings) {
            self.model_save_error(error.to_string(), cx);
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
        self.load_model_form(cx);
        let missing = settings.model.missing_fields(!api_key.is_empty());
        if self.model.read(cx).credential_issues.model.is_some() {
            self.say("已保存模型设置，请重试读取密钥。");
        } else if self.using_local_model(cx) {
            self.say("已切换到本机 AI");
        } else if settings.local_only {
            self.say("已保存。仅限本机处理，已暂停自选模型。");
        } else if missing.is_empty() {
            self.say("已保存模型设置");
        } else {
            self.say(format!(
                "已保存。{}",
                provider::missing_fields_text(&missing)
            ));
        }
        cx.notify();
        true
    }
}

impl SettingsView {
    /// The model service as one row of the 翻译 list: its own form, in place, so choosing
    /// 「大模型」 does not send the user to another page.
    pub(super) fn model_detail(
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
                            && can_check_model(settings, has_key)
                            && self.dirty_forms(cx).is_empty(),
                        |row| {
                            row.child(
                                TextButton::icon_only(
                                    "check-model",
                                    "icons/retry.svg",
                                    "检查模型连接，向已配置的服务发送一次测试请求",
                                )
                                .keyboard()
                                .disabled(self.model.read(cx).check_running)
                                .on_click(cx.listener(|this, _, _, cx| this.check_model(cx))),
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
                        .disabled(self.model_changed_externally(cx))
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

fn can_clear_saved_api_key(has_key: bool, has_draft: bool) -> bool {
    has_key && !has_draft
}

fn can_check_model(settings: &ribotran_core::Settings, has_key: bool) -> bool {
    !settings.local_only && settings.is_model_service_complete(has_key)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_draft_protects_the_saved_key_from_clearing() {
        assert!(can_clear_saved_api_key(true, false));
        assert!(!can_clear_saved_api_key(true, true));
        assert!(!can_clear_saved_api_key(false, false));
    }

    #[test]
    fn model_edits_use_the_opened_configuration_and_keep_conflict_details_private() {
        let mut current = ModelConfig::default();
        let saved = ModelSnapshot(current.clone());
        assert!(saved.verify(&current).is_ok());
        current.set_model("updated-model");
        assert_eq!(saved.verify(&current), Err(MODEL_CONFLICT));
        let refreshed = ModelSnapshot(current.clone());
        assert!(refreshed.verify(&current).is_ok());
        current
            .headers
            .insert("X-Custom".into(), "private-header".into());
        assert_eq!(refreshed.verify(&current), Err(MODEL_CONFLICT));
        current.headers.clear();
        current
            .body
            .insert("sample".into(), Value::String("private-body".into()));
        assert_eq!(refreshed.verify(&current), Err(MODEL_CONFLICT));
    }

    #[test]
    fn model_checks_require_a_complete_configuration_and_permission_for_remote_requests() {
        let mut settings = ribotran_core::Settings::default();
        assert!(!can_check_model(&settings, true));
        settings
            .model
            .set_endpoint("https://example.test/v1/chat/completions")
            .unwrap();
        settings.model.set_model("example");
        assert!(!can_check_model(&settings, false));
        assert!(can_check_model(&settings, true));
        settings.local_only = true;
        assert!(!can_check_model(&settings, true));
        settings
            .model
            .set_endpoint("http://127.0.0.1:11434/v1/chat/completions")
            .unwrap();
        assert!(!can_check_model(&settings, true));
    }
}
