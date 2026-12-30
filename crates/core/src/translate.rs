//! Built-in translation services.
//!
//! Online services turn text into HTTP requests and read the replies into the
//! same [`TranslationResult`] shape. Request construction is kept apart from sending so the
//! wire format can be tested without a network.

mod dictionary;
mod ecdict;
mod engines;
mod google;
mod http;
mod llm;
mod signed;

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use serde_json::Value;

use crate::language::{Lang, service_code};
use crate::service::{ServiceDefinition, ServiceEntry, ServiceKind};

// OCR, speech, collection and the model client share these request policies.
pub(crate) use google::{lingva_base, lingva_response};
pub(crate) use http::{
    HttpRequest, JsonRequests, REDIRECT_MESSAGE, SERVICE_CONCURRENCY, check_active, content_agent,
    download_model, percent_encode, send, translation_endpoint, validate_endpoint,
};
pub(crate) use signed::{hmac_sha256, random_id, tencent_request, volcengine_signed};

// ---------------------------------------------------------------------------
// Results and errors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pronunciation {
    pub region: String,
    pub symbol: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Explanation {
    pub trait_name: String,
    pub explains: Vec<String>,
}

impl Explanation {
    fn line(&self) -> String {
        let body = self.explains.join("；");
        if self.trait_name.trim().is_empty() {
            body
        } else {
            format!("{} {}", self.trait_name.trim(), body)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranslationResult {
    pub text: String,
    pub pronunciations: Vec<Pronunciation>,
    pub explanations: Vec<Explanation>,
    pub associations: Vec<String>,
    pub sentences: Vec<String>,
    /// Set by image-translation services: a URL or a path to the returned image.
    pub image: Option<String>,
}

impl TranslationResult {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// A single string for the panel. Dictionary entries become readable lines.
    fn from_dictionary(
        pronunciations: Vec<Pronunciation>,
        explanations: Vec<Explanation>,
        associations: Vec<String>,
        sentences: Vec<String>,
    ) -> Self {
        let mut text = String::new();
        for pronunciation in &pronunciations {
            if !pronunciation.symbol.trim().is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                if pronunciation.region.trim().is_empty() {
                    text.push_str(pronunciation.symbol.trim());
                } else {
                    text.push_str(&format!(
                        "{} {}",
                        pronunciation.region.trim(),
                        pronunciation.symbol.trim()
                    ));
                }
            }
        }
        for explanation in &explanations {
            let line = explanation.line();
            if line.trim().is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&line);
        }
        if !associations.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&associations.join("  "));
        }
        if !sentences.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&sentences.join("\n"));
        }
        Self {
            text: text.trim().to_string(),
            pronunciations,
            explanations,
            associations,
            sentences,
            image: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceError {
    MissingField(&'static str),
    UnsupportedLanguage(String),
    Unsupported(String),
    Http {
        status: u16,
        body: String,
    },
    Transport(String),
    Provider(String),
    /// A local step, such as reading a picture or fetching a model, that failed; the
    /// message is shown as it is.
    Decode(String),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingField(label) => write!(f, "还缺少「{label}」"),
            Self::UnsupportedLanguage(name) => write!(f, "这个服务不支持「{name}」"),
            Self::Unsupported(what) => f.write_str(what),
            Self::Http {
                status: 300..=399, ..
            } => f.write_str(REDIRECT_MESSAGE),
            Self::Http { status, .. } => write!(f, "服务返回 HTTP {status}"),
            Self::Transport(message) => write!(f, "连不上服务：{message}"),
            Self::Provider(message) => f.write_str(message),
            Self::Decode(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ServiceError {}

impl ServiceError {
    pub fn explanation(&self) -> String {
        match self {
            Self::MissingField(label) => {
                format!("这个服务还缺少「{label}」。在设置里补齐后重试。")
            }
            Self::UnsupportedLanguage(name) => {
                format!("这个服务不支持「{name}」。换一个服务或改「我的语言」后重试。")
            }
            Self::Unsupported(what) => what.clone(),
            Self::Http { status, .. } => match status {
                300..=399 => REDIRECT_MESSAGE.to_string(),
                401 | 403 => "服务商拒绝了密钥。在设置里检查后重试。".to_string(),
                429 => "请求太频繁或额度不足。稍后重试。".to_string(),
                400..=499 => "服务商拒绝了请求。检查服务配置后重试。".to_string(),
                _ => "服务商出错了。稍后重试。".to_string(),
            },
            Self::Transport(message) => {
                let lower = message.to_lowercase();
                if lower.contains("timed out") || lower.contains("timeout") {
                    "请求超时了。稍后重试。".to_string()
                } else if lower.contains("certificate") || lower.contains("tls") {
                    "安全连接失败。检查网络或代理后重试。".to_string()
                } else {
                    "连不上服务。检查网络后重试。".to_string()
                }
            }
            Self::Provider(_) => "服务商返回了错误。稍后重试。".to_string(),
            Self::Decode(message) => message.clone(),
        }
    }
}

/// Where a service's secrets come from. The app reads them from the system keychain.
/// Secrets are looked up by kind as well as id: 腾讯翻译 and 腾讯 OCR are both `tencent`
/// and both call the same two fields, so the kind keeps their credentials apart.
pub trait SecretSource {
    fn secret(&self, kind: ServiceKind, service: &str, key: &str) -> Option<String>;
}

impl SecretSource for BTreeMap<(ServiceKind, String, String), String> {
    fn secret(&self, kind: ServiceKind, service: &str, key: &str) -> Option<String> {
        self.get(&(kind, service.to_string(), key.to_string()))
            .cloned()
    }
}

pub struct NoSecrets;

impl SecretSource for NoSecrets {
    fn secret(&self, _kind: ServiceKind, _service: &str, _key: &str) -> Option<String> {
        None
    }
}

fn join(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn field(entry: &ServiceEntry, definition: &'static ServiceDefinition, key: &str) -> String {
    entry.option(definition, key).trim().to_string()
}

fn secret(
    secrets: &dyn SecretSource,
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    key: &str,
) -> Result<String, ServiceError> {
    let value = secrets
        .secret(definition.kind, definition.id, key)
        .or_else(|| entry.options.get(key).cloned())
        .unwrap_or_default();
    let trimmed = value.trim();
    if trimmed.is_empty() {
        let label = definition
            .field(key)
            .map(|field| field.label)
            .unwrap_or("密钥");
        return Err(ServiceError::MissingField(label));
    }
    Ok(trimmed.to_string())
}

fn code(service: &str, lang: Lang) -> Result<&'static str, ServiceError> {
    service_code(service, lang)
        .ok_or_else(|| ServiceError::UnsupportedLanguage(lang.display_name().to_string()))
}

fn provider_error(value: &Value, fallback: &str) -> ServiceError {
    let message = value
        .get("error")
        .and_then(|error| {
            error
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| error.as_str())
        })
        .or_else(|| value.get("message").and_then(Value::as_str))
        .or_else(|| value.get("msg").and_then(Value::as_str))
        .or_else(|| value.get("error_msg").and_then(Value::as_str));
    match message {
        Some(message) if !message.trim().is_empty() => {
            ServiceError::Provider(message.trim().to_string())
        }
        _ => ServiceError::Provider(fallback.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Translate `text` with one configured service.
pub fn translate(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    translate_with_prompt(definition, entry, secrets, text, from, to, None)
}

/// The saved translation instructions apply only to the built-in local LLMs.
pub fn translate_with_prompt(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    prompt: Option<&str>,
) -> Result<TranslationResult, ServiceError> {
    translate_with_cancel(
        definition,
        entry,
        secrets,
        text,
        from,
        to,
        prompt,
        &AtomicBool::new(false),
    )
}

/// Also stop a second request when a transient failure races a policy change.
#[allow(clippy::too_many_arguments)]
pub fn translate_with_cancel(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    prompt: Option<&str>,
    cancel: &AtomicBool,
) -> Result<TranslationResult, ServiceError> {
    check_active(cancel)?;
    let requests = JsonRequests::new(cancel);
    let text = text.trim();
    if text.is_empty() {
        return Ok(TranslationResult::default());
    }
    if crate::terminology::is_literal(text) {
        return Ok(TranslationResult::plain(text));
    }
    let mut result = match definition.id {
        "qwen3" | "qwen3-small" | "translategemma" => {
            crate::local::translate(definition, entry, text, from, to, prompt, cancel)
                .map(TranslationResult::plain)
        }
        "google" => google::translate(entry, definition, text, from, to, &requests),
        "bing" => engines::microsoft(definition, entry, secrets, text, from, to, &requests),
        "deepl" => engines::deepl(entry, definition, secrets, text, from, to, &requests),
        "baidu" | "baidu_field" => {
            signed::baidu(entry, definition, secrets, text, from, to, &requests)
        }
        "youdao" => signed::youdao(entry, definition, secrets, text, from, to, &requests),
        "caiyun" => engines::caiyun(entry, definition, secrets, text, from, to, &requests),
        "tencent" => signed::tencent(entry, definition, secrets, text, from, to, &requests),
        "transmart" => engines::transmart(entry, definition, secrets, text, from, to, &requests),
        "volcengine" => signed::volcengine(entry, definition, secrets, text, from, to, &requests),
        "alibaba" => signed::alibaba(entry, definition, secrets, text, from, to, &requests),
        "niutrans" => engines::niutrans(entry, definition, secrets, text, from, to, &requests),
        "yandex" => engines::yandex(text, from, to, &requests),
        "lingva" => google::lingva(entry, definition, text, from, to, &requests),
        "ecdict" => ecdict::lookup(text),
        "bing_dict" => dictionary::bing_dict(text, from, to, cancel),
        "cambridge_dict" => dictionary::cambridge(definition, text, from, to, cancel),
        "gemini" => llm::gemini(entry, definition, secrets, text, to, &requests),
        "chatglm" => llm::chatglm(entry, definition, secrets, text, to, &requests),
        other => Err(ServiceError::Unsupported(format!(
            "没有实现服务「{other}」"
        ))),
    }?;
    if to == Lang::ZhCn {
        crate::terminology::polish_research(text, &mut result.text);
    }
    Ok(result)
}

#[cfg(test)]
fn definition_for(id: &str) -> &'static ServiceDefinition {
    crate::service::definition(ServiceKind::Translate, id).expect("a known service")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_secrets_are_reported_by_label() {
        let entry = ServiceEntry::new(ServiceKind::Translate, "baidu");
        let service = definition_for("baidu");
        let error = secret(&NoSecrets, &entry, service, "appid").unwrap_err();
        assert_eq!(error, ServiceError::MissingField("APP ID"));
        assert!(error.explanation().contains("APP ID"));
    }
}
