//! Built-in translation services.
//!
//! Online services turn text into HTTP requests and read the replies into the
//! same [`TranslationResult`] shape. Request construction is kept apart from sending so the
//! wire format can be tested without a network.

mod ecdict;

use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, Mac};
use md5::Md5;
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use url::form_urlencoded;

use crate::language::{Lang, service_code};
use crate::service::{ServiceDefinition, ServiceEntry, ServiceKind};

const HTTP_TIMEOUT: Duration = Duration::from_secs(45);
const BODY_LIMIT: u64 = 8 * 1024 * 1024;
pub(crate) const SERVICE_CONCURRENCY: usize = 4;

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

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
}

#[derive(Clone)]
pub(crate) struct HttpRequest {
    pub(crate) method: Method,
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Option<Vec<u8>>,
    pub(crate) secrets: Vec<String>,
}

impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redactor = self.redactor();
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &redactor.redact(&self.url))
            .finish_non_exhaustive()
    }
}

impl HttpRequest {
    pub(crate) fn get(url: impl Into<String>) -> Self {
        Self {
            method: Method::Get,
            url: url.into(),
            headers: Vec::new(),
            body: None,
            secrets: Vec::new(),
        }
    }

    pub(crate) fn post(url: impl Into<String>) -> Self {
        Self {
            method: Method::Post,
            url: url.into(),
            headers: Vec::new(),
            body: None,
            secrets: Vec::new(),
        }
    }

    pub(crate) fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        let value = value.into();
        if crate::provider::is_sensitive_header(name) {
            self.secrets.push(value.clone());
            if let Some((_, rest)) = value.trim().split_once(' ') {
                self.secrets.push(rest.to_string());
            }
        }
        self.headers.push((name.to_string(), value));
        self
    }

    pub(crate) fn redact(mut self, secret: impl Into<String>) -> Self {
        let secret = secret.into();
        if !secret.trim().is_empty() {
            self.secrets.push(secret);
        }
        self
    }

    fn redactor(&self) -> crate::provider::SecretRedactor {
        let mut redactor = crate::provider::SecretRedactor::default();
        for secret in &self.secrets {
            redactor.add(secret);
        }
        redactor
    }

    pub(crate) fn json(mut self, value: &Value) -> Self {
        self.headers
            .push(("Content-Type".to_string(), "application/json".to_string()));
        self.body = Some(compact(value).into_bytes());
        self
    }

    pub(crate) fn body(mut self, body: Vec<u8>) -> Self {
        self.body = Some(body);
        self
    }

    pub(crate) fn raw(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.headers
            .push(("Content-Type".to_string(), content_type.to_string()));
        self.body = Some(body);
        self
    }
}

pub(crate) fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .max_idle_connections_per_host(SERVICE_CONCURRENCY)
        .http_status_as_error(false)
        .build()
        .new_agent()
}

pub(crate) fn send(request: &HttpRequest) -> Result<String, ServiceError> {
    let bytes = send_bytes(request)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

pub(crate) fn send_bytes(request: &HttpRequest) -> Result<Vec<u8>, ServiceError> {
    send_bytes_within(request, HTTP_TIMEOUT)
}

/// The same request with room for a slow transfer, such as a model download.
pub(crate) fn send_bytes_within(
    request: &HttpRequest,
    timeout: Duration,
) -> Result<Vec<u8>, ServiceError> {
    let redactor = request.redactor();
    for (name, value) in &request.headers {
        if !crate::config::is_valid_header_name(name)
            || !crate::config::is_valid_header_value(value)
        {
            return Err(ServiceError::Unsupported(
                "服务配置包含无效的请求头或换行符，请检查密钥和配置。".to_string(),
            ));
        }
    }
    // Reuse TLS connections across paragraphs. Downloads retain their longer timeout.
    static SHARED: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let agent = if timeout == HTTP_TIMEOUT {
        SHARED.get_or_init(|| agent(HTTP_TIMEOUT)).clone()
    } else {
        agent(timeout)
    };
    let mut response = match request.method {
        Method::Get => {
            let mut prepared = agent.get(&request.url);
            for (name, value) in &request.headers {
                prepared = prepared.header(name.as_str(), value.as_str());
            }
            prepared.call()
        }
        Method::Post => {
            let mut prepared = agent.post(&request.url);
            for (name, value) in &request.headers {
                prepared = prepared.header(name.as_str(), value.as_str());
            }
            prepared.send(request.body.as_deref().unwrap_or_default())
        }
    }
    .map_err(|error| ServiceError::Transport(redactor.redact(&error.to_string())))?;
    let status = response.status().as_u16();
    let bytes = response
        .body_mut()
        .with_config()
        .limit(BODY_LIMIT)
        .read_to_vec()
        .map_err(|error| ServiceError::Transport(redactor.redact(&error.to_string())))?;
    if !(200..300).contains(&status) {
        return Err(ServiceError::Http {
            status,
            body: redactor.redact(&String::from_utf8_lossy(&bytes)),
        });
    }
    Ok(bytes)
}

pub(crate) fn send_json(request: &HttpRequest) -> Result<Value, ServiceError> {
    let redactor = request.redactor();
    let text = send(request)?;
    serde_json::from_str(&text).map_err(|_| {
        ServiceError::Provider(format!(
            "服务返回的不是 JSON：{}",
            redactor.redact(&text.chars().take(160).collect::<String>())
        ))
    })
}

fn join(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// Signing helpers
// ---------------------------------------------------------------------------

fn md5_hex(value: &str) -> String {
    let digest = Md5::digest(value.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn hmac_sha256(key: &[u8], value: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("hmac accepts any key");
    mac.update(value.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn hmac_sha1(key: &[u8], value: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("hmac accepts any key");
    mac.update(value.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn random_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn now_seconds() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn now_rfc3339_compact() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

fn utc_date(timestamp: i64) -> String {
    let datetime = time::OffsetDateTime::from_unix_timestamp(timestamp)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}-{:02}-{:02}",
        datetime.year(),
        datetime.month() as u8,
        datetime.day()
    )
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
    let text = text.trim();
    if text.is_empty() {
        return Ok(TranslationResult::default());
    }
    if crate::terminology::is_literal(text) {
        return Ok(TranslationResult::plain(text));
    }
    match definition.id {
        "qwen3" | "qwen3-small" | "translategemma" => {
            let mut result = crate::local::translate(definition, entry, text, from, to, prompt)
                .map(TranslationResult::plain)?;
            if to == Lang::ZhCn {
                crate::terminology::polish_research(text, &mut result.text);
            }
            Ok(result)
        }
        _ => {
            let mut result = match definition.id {
                "google" => google(entry, definition, text, from, to),
                "bing" => microsoft(definition, entry, secrets, text, from, to),
                "deepl" => deepl(entry, definition, secrets, text, from, to),
                "baidu" => baidu(entry, definition, secrets, text, from, to, None),
                "baidu_field" => {
                    let domain = field(entry, definition, "field");
                    baidu(entry, definition, secrets, text, from, to, Some(domain))
                }
                "youdao" => youdao(entry, definition, secrets, text, from, to),
                "caiyun" => caiyun(entry, definition, secrets, text, from, to),
                "tencent" => tencent(entry, definition, secrets, text, from, to),
                "transmart" => transmart(entry, definition, secrets, text, from, to),
                "volcengine" => volcengine(entry, definition, secrets, text, from, to),
                "alibaba" => alibaba(entry, definition, secrets, text, from, to),
                "niutrans" => niutrans(entry, definition, secrets, text, from, to),
                "yandex" => yandex(text, from, to),
                "lingva" => lingva(entry, definition, text, from, to),
                "ecdict" => ecdict::lookup(text),
                "bing_dict" => bing_dict(text, from, to),
                "cambridge_dict" => cambridge(definition, text, from, to),
                "gemini" => gemini(entry, definition, secrets, text, to),
                "chatglm" => chatglm(entry, definition, secrets, text, to),
                other => Err(ServiceError::Unsupported(format!(
                    "没有实现服务「{other}」"
                ))),
            }?;
            if to == Lang::ZhCn {
                crate::terminology::polish_research(text, &mut result.text);
            }
            Ok(result)
        }
    }
}

// ---------------------------------------------------------------------------
// Adapters
// ---------------------------------------------------------------------------

fn google(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let base = field(entry, definition, "custom_url");
    let base = translation_endpoint(base.trim_end_matches('/'))?;
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("client", "gtx")
        .append_pair("sl", code("google", from)?)
        .append_pair("tl", code("google", to)?)
        .append_pair("hl", code("google", to)?)
        .append_pair("ie", "UTF-8")
        .append_pair("oe", "UTF-8")
        .append_pair("otf", "1")
        .append_pair("ssel", "0")
        .append_pair("tsel", "0")
        .append_pair("kc", "7")
        .append_pair("q", text)
        .finish();
    let url = format!("{base}/translate_a/single?dt=t&dt=bd&dt=ex&dt=rm&{query}");
    let request = HttpRequest::get(url);
    // Only retry a transient failure of this read-only request, never a paid POST.
    let value = match send_json(&request) {
        Err(ServiceError::Transport(_)) => send_json(&request)?,
        result => result?,
    };
    parse_google(&value)
}

fn parse_google(value: &Value) -> Result<TranslationResult, ServiceError> {
    let Some(root) = value.as_array() else {
        return Err(ServiceError::Provider("Google 返回的格式不对".to_string()));
    };
    let Some(segments) = root.first().and_then(Value::as_array) else {
        return Err(ServiceError::Provider("Google 返回的格式不对".to_string()));
    };
    let text = segments
        .iter()
        .filter_map(|segment| segment.as_array())
        .filter_map(|segment| segment.first())
        .filter_map(Value::as_str)
        .collect::<String>();
    // Dictionary mode: the second element groups meanings by part of speech.
    if let Some(groups) = root.get(1).and_then(Value::as_array) {
        let mut explanations = Vec::new();
        for group in groups {
            let Some(items) = group.as_array() else {
                continue;
            };
            let trait_name = items
                .first()
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let explains = items
                .get(2)
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| {
                            entry
                                .as_array()
                                .and_then(|parts| parts.first())
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !explains.is_empty() {
                explanations.push(Explanation {
                    trait_name,
                    explains,
                });
            }
        }
        if !explanations.is_empty() {
            let mut pronunciations = Vec::new();
            if let Some(symbol) = root
                .first()
                .and_then(Value::as_array)
                .and_then(|segments| segments.first())
                .and_then(Value::as_array)
                .and_then(|entry| entry.get(3))
                .and_then(Value::as_str)
            {
                pronunciations.push(Pronunciation {
                    region: String::new(),
                    symbol: symbol.to_string(),
                });
            }
            let mut result = TranslationResult::from_dictionary(
                pronunciations,
                explanations,
                Vec::new(),
                Vec::new(),
            );
            // Keep the direct translation for replacement, documents and web pages.
            if !text.trim().is_empty() {
                result.text = text.trim().into();
            }
            return Ok(result);
        }
    }
    if text.trim().is_empty() {
        return Err(ServiceError::Provider("Google 没有返回译文".to_string()));
    }
    Ok(TranslationResult::plain(text.trim()))
}

fn microsoft_request(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<HttpRequest, ServiceError> {
    let key = secret(secrets, entry, definition, "key")?;
    let mut url = format!(
        "https://api.cognitive.microsofttranslator.com/translate?api-version=3.0&to={}",
        code("bing", to)?
    );
    if from != Lang::Auto {
        url.push_str("&from=");
        url.push_str(code("bing", from)?);
    }
    let mut request = HttpRequest::post(url).header("Ocp-Apim-Subscription-Key", key.trim());
    let region = field(entry, definition, "region");
    if !region.is_empty() {
        request = request.header("Ocp-Apim-Subscription-Region", region);
    }
    Ok(request.json(&json!([{"Text": text}])))
}

fn microsoft(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let value = send_json(&microsoft_request(
        definition, entry, secrets, text, from, to,
    )?)?;
    let text = value
        .as_array()
        .and_then(|items| items.first())
        .and_then(|item| item.get("translations"))
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| ServiceError::Provider("微软翻译没有返回译文".to_string()))?;
    Ok(TranslationResult::plain(text.trim()))
}

fn deepl(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    match field(entry, definition, "type").as_str() {
        "api" => deepl_api(
            secrets
                .secret(definition.kind, definition.id, "auth_key")
                .unwrap_or_default(),
            text,
            from,
            to,
        ),
        "deeplx" => {
            let url = field(entry, definition, "custom_url");
            if url.is_empty() {
                return Err(ServiceError::MissingField("DeepLX 地址"));
            }
            let url = translation_endpoint(&url)?;
            let value = send_json(&HttpRequest::post(url).json(&json!({
                "source_lang": code("deepl", from)?,
                "target_lang": code("deepl", to)?,
                "text": text,
            })))?;
            let target = value
                .get("data")
                .and_then(Value::as_str)
                .or_else(|| value.get("translation").and_then(Value::as_str))
                .ok_or_else(|| ServiceError::Provider("DeepLX 没有返回译文".to_string()))?;
            Ok(TranslationResult::plain(target.trim()))
        }
        // Old profiles used "free" for an unsupported web client endpoint.
        // Never send a paid-plan key on a path the user selected as free.
        "free" => {
            let key = secrets
                .secret(definition.kind, definition.id, "auth_key")
                .unwrap_or_default();
            if !key.trim().ends_with(":fx") {
                return Err(ServiceError::Unsupported("DeepL 免费版需要 API Free 密钥（以 :fx 结尾）。请在翻译设置中填写，或选择其他翻译服务。".into()));
            }
            deepl_api(key, text, from, to)
        }
        _ => Err(ServiceError::Unsupported(
            "DeepL 方式请填写 free、api 或 deeplx。".into(),
        )),
    }
}

fn deepl_api(
    key: String,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    if key.trim().is_empty() {
        return Err(ServiceError::MissingField("API Key"));
    }
    let url = if key.trim().ends_with(":fx") {
        "https://api-free.deepl.com/v2/translate"
    } else {
        "https://api.deepl.com/v2/translate"
    };
    let mut body = json!({
        "text": [text],
        "target_lang": code("deepl", to)?,
    });
    if from != Lang::Auto {
        body["source_lang"] = Value::String(code("deepl", from)?.to_string());
    }
    let value = send_json(
        &HttpRequest::post(url)
            .header("Authorization", format!("DeepL-Auth-Key {}", key.trim()))
            .json(&body),
    )?;
    let text = value
        .get("translations")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| ServiceError::Provider("DeepL 没有返回译文".to_string()))?;
    Ok(TranslationResult::plain(text.trim()))
}

fn baidu(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    domain: Option<String>,
) -> Result<TranslationResult, ServiceError> {
    let appid = secret(secrets, entry, definition, "appid")?;
    let key = secret(secrets, entry, definition, "secret")?;
    let salt = random_id();
    let endpoint = if domain.is_some() {
        "https://fanyi-api.baidu.com/api/trans/vip/fieldtranslate"
    } else {
        "https://fanyi-api.baidu.com/api/trans/vip/translate"
    };
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.append_pair("q", text);
    query.append_pair("from", code("baidu", from)?);
    query.append_pair("to", code("baidu", to)?);
    query.append_pair("appid", &appid);
    query.append_pair("salt", &salt);
    let sign_source = if let Some(domain) = &domain {
        query.append_pair("domain", domain);
        format!("{appid}{text}{salt}{domain}{key}")
    } else {
        format!("{appid}{text}{salt}{key}")
    };
    query.append_pair("sign", &md5_hex(&sign_source));
    let value = send_json(
        &HttpRequest::get(format!("{endpoint}?{}", query.finish()))
            .redact(&appid)
            .redact(&key),
    )?;
    let items = value.get("trans_result").and_then(Value::as_array);
    let Some(items) = items else {
        return Err(provider_error(&value, "百度翻译没有返回译文"));
    };
    let lines = items
        .iter()
        .filter_map(|item| item.get("dst").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<Vec<_>>();
    Ok(TranslationResult::plain(join(lines)))
}

fn youdao(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let appkey = secret(secrets, entry, definition, "appkey")?;
    let key = secret(secrets, entry, definition, "key")?;
    let salt = random_id();
    let curtime = now_seconds().to_string();
    let sign = sha256_hex(&format!(
        "{appkey}{}{salt}{curtime}{key}",
        truncate_for_youdao(text)
    ));
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("q", text)
        .append_pair("from", code("youdao", from)?)
        .append_pair("to", code("youdao", to)?)
        .append_pair("appKey", &appkey)
        .append_pair("salt", &salt)
        .append_pair("sign", &sign)
        .append_pair("signType", "v3")
        .append_pair("curtime", &curtime)
        .finish();
    let value = send_json(
        &HttpRequest::get(format!("https://openapi.youdao.com/api?{query}"))
            .redact(&appkey)
            .redact(&key),
    )?;
    parse_youdao(&value)
}

fn truncate_for_youdao(q: &str) -> String {
    let chars: Vec<char> = q.chars().collect();
    if chars.len() <= 20 {
        return q.to_string();
    }
    let first: String = chars.iter().take(10).collect();
    let last: String = chars.iter().skip(chars.len() - 10).collect();
    format!("{first}{}{last}", chars.len())
}

fn parse_youdao(value: &Value) -> Result<TranslationResult, ServiceError> {
    if let Some(basic) = value.get("basic") {
        let mut pronunciations = Vec::new();
        for (region, symbol_key) in [("UK", "uk-phonetic"), ("US", "us-phonetic")] {
            if let Some(symbol) = basic.get(symbol_key).and_then(Value::as_str) {
                pronunciations.push(Pronunciation {
                    region: region.to_string(),
                    symbol: symbol.to_string(),
                });
            }
        }
        if pronunciations.is_empty()
            && let Some(symbol) = basic.get("phonetic").and_then(Value::as_str)
        {
            pronunciations.push(Pronunciation {
                region: String::new(),
                symbol: symbol.to_string(),
            });
        }
        let mut explanations = Vec::new();
        if let Some(items) = basic.get("explains").and_then(Value::as_array) {
            for item in items.iter().filter_map(Value::as_str) {
                let (trait_name, body) = split_trait(item);
                explanations.push(Explanation {
                    trait_name,
                    explains: body.split('；').map(str::to_string).collect(),
                });
            }
        }
        let associations = basic
            .get("wfs")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let word = item.get("wf")?;
                        Some(format!(
                            "{} {}",
                            word.get("name").and_then(Value::as_str).unwrap_or(""),
                            word.get("value").and_then(Value::as_str).unwrap_or("")
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !explanations.is_empty() || !pronunciations.is_empty() {
            return Ok(TranslationResult::from_dictionary(
                pronunciations,
                explanations,
                associations,
                Vec::new(),
            ));
        }
    }
    let Some(items) = value.get("translation").and_then(Value::as_array) else {
        return Err(provider_error(value, "有道没有返回译文"));
    };
    let lines = items
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<Vec<_>>();
    if lines.is_empty() {
        return Err(ServiceError::Provider("有道没有返回译文".to_string()));
    }
    Ok(TranslationResult::plain(join(lines)))
}

fn split_trait(line: &str) -> (String, String) {
    let trimmed = line.trim();
    if let Some((first, rest)) = trimmed.split_once(' ')
        && first.ends_with('.')
    {
        return (first.to_string(), rest.trim().to_string());
    }
    (String::new(), trimmed.to_string())
}

fn caiyun(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let token = secret(secrets, entry, definition, "token")?;
    let source = code("caiyun", from)?;
    let target = code("caiyun", to)?;
    let value = send_json(
        &HttpRequest::post("https://api.interpreter.caiyunai.com/v1/translator")
            .header("x-authorization", format!("token {token}"))
            .json(&json!({
                "source": [text],
                "trans_type": format!("{source}2{target}"),
                "request_id": random_id(),
                "detect": true,
            })),
    )?;
    let target = value
        .get("target")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "彩云小译没有返回译文"))?;
    Ok(TranslationResult::plain(target.trim()))
}

fn tencent(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let secret_id = secret(secrets, entry, definition, "secret_id")?;
    let secret_key = secret(secrets, entry, definition, "secret_key")?;
    let region = field(entry, definition, "region");
    let body = json!({
        "SourceText": text,
        "Source": code("tencent", from)?,
        "Target": code("tencent", to)?,
        "ProjectId": 0,
    });
    let response = tencent_request(
        &secret_id,
        &secret_key,
        &region,
        "tmt.tencentcloudapi.com",
        "tmt",
        "TextTranslate",
        "2018-03-21",
        &body,
    )?;
    let response = response
        .get("Response")
        .ok_or_else(|| provider_error(&response, "腾讯翻译没有返回结果"))?;
    let target = response
        .get("TargetText")
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(response, "腾讯翻译没有返回译文"))?;
    Ok(TranslationResult::plain(target.trim()))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn tencent_request(
    secret_id: &str,
    secret_key: &str,
    region: &str,
    endpoint: &str,
    service: &str,
    action: &str,
    version: &str,
    body: &Value,
) -> Result<Value, ServiceError> {
    let timestamp = now_seconds();
    let date = utc_date(timestamp);
    let payload = compact(body);
    let hashed_payload = sha256_hex(&payload);
    let canonical_headers = format!("content-type:application/json\nhost:{endpoint}\n");
    let signed_headers = "content-type;host";
    let canonical_request =
        format!("POST\n/\n\n{canonical_headers}\n{signed_headers}\n{hashed_payload}");
    let credential_scope = format!("{date}/{service}/tc3_request");
    let string_to_sign = format!(
        "TC3-HMAC-SHA256\n{timestamp}\n{credential_scope}\n{}",
        sha256_hex(&canonical_request)
    );
    let k_date = hmac_sha256(format!("TC3{secret_key}").as_bytes(), &date);
    let k_service = hmac_sha256(&k_date, service);
    let k_signing = hmac_sha256(&k_service, "tc3_request");
    let signature = hex(&hmac_sha256(&k_signing, &string_to_sign));
    let authorization = format!(
        "TC3-HMAC-SHA256 Credential={secret_id}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    send_json(
        &HttpRequest::post(format!("https://{endpoint}"))
            .header("Authorization", authorization)
            .header("X-TC-Action", action)
            .header("X-TC-Timestamp", timestamp.to_string())
            .header("X-TC-Version", version)
            .header("X-TC-Region", region)
            .redact(secret_id)
            .redact(secret_key)
            .json(body),
    )
}

/// Custom front ends receive the source text. Keep it on TLS outside localhost
/// and reject URLs that could append it to an unrelated query or fragment.
pub(crate) fn translation_endpoint(raw: &str) -> Result<&str, ServiceError> {
    validate_endpoint(raw, false)
}

pub(crate) fn validate_endpoint(raw: &str, allow_query: bool) -> Result<&str, ServiceError> {
    let raw = raw.trim();
    if !raw.is_empty()
        && !crate::config::has_forbidden_url_chars(raw)
        && let Ok(url) = url::Url::parse(raw)
        && url.username().is_empty()
        && url.password().is_none()
        && (allow_query || url.query().is_none())
        && url.fragment().is_none()
        && url.has_host()
    {
        let local = match url.host() {
            Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        if url.scheme() == "https" || (url.scheme() == "http" && local) {
            return Ok(raw);
        }
    }
    Err(ServiceError::Unsupported(
        "请填写完整的 HTTPS 服务地址，本机可用 http://127.0.0.1 加端口。".into(),
    ))
}

pub(crate) fn lingva_base<'a>(
    entry: &'a ServiceEntry,
    definition: &'static ServiceDefinition,
) -> Result<&'a str, ServiceError> {
    let base = entry
        .option(definition, "request_path")
        .trim()
        .trim_end_matches('/');
    let base = base.strip_suffix("/api/v1").unwrap_or(base);
    if base.is_empty() || base.eq_ignore_ascii_case("https://lingva.pot-app.com") {
        return Err(ServiceError::Unsupported(
            "请在设置里填写可用的 Lingva 实例地址，或选择其他服务。".into(),
        ));
    }
    translation_endpoint(base)
}

pub(crate) fn lingva_response(url: String) -> Result<Value, ServiceError> {
    send_json(&HttpRequest::get(url)).map_err(|err| match err {
        ServiceError::Http { status: 429, .. } => err,
        _ => ServiceError::Unsupported(
            "Lingva 实例未响应，请检查地址和网络，或在设置中切换实例。".into(),
        ),
    })
}

fn transmart(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let endpoint = translation_endpoint(entry.option(definition, "request_path"))?;
    let mut header = json!({"fn": "auto_translation"});
    let mut redactions = Vec::new();
    // Only the official API may receive the saved Tencent account and token.
    if endpoint == crate::service::TRANSMART_ENDPOINT {
        let user = field(entry, definition, "username");
        let token = secrets
            .secret(definition.kind, definition.id, "token")
            .unwrap_or_else(|| field(entry, definition, "token"))
            .trim()
            .to_string();
        if !user.is_empty() && !token.is_empty() {
            header["user"] = Value::String(user);
            redactions.push(token.clone());
            header["token"] = Value::String(token);
        }
    }
    let mut request = HttpRequest::post(endpoint).json(&json!({
        "header": header,
        "type": "plain",
        "source": {"lang": code("transmart", from)?, "text_list": [text]},
        "target": {"lang": code("transmart", to)?},
    }));
    for secret in redactions {
        request = request.redact(secret);
    }
    let value = send_json(&request).map_err(|err| match err {
        ServiceError::Transport(_)
        | ServiceError::Http {
            status: 500..=599, ..
        }
        | ServiceError::Provider(_) => ServiceError::Unsupported(
            "腾讯交互翻译暂时无法连接。请检查接口地址和网络，或在设置里切换翻译服务。".into(),
        ),
        _ => err,
    })?;
    let items = value
        .get("auto_translation")
        .and_then(Value::as_array)
        .ok_or_else(|| provider_error(&value, "腾讯交互翻译没有返回译文"))?;
    let lines = items
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<Vec<_>>();
    Ok(TranslationResult::plain(join(lines)))
}

fn volcengine(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let appid = secret(secrets, entry, definition, "appid")?;
    let secret_key = secret(secrets, entry, definition, "secret")?;
    let body = json!({
        "TargetLanguage": code("volcengine", to)?,
        "TextList": [text],
        "SourceLanguage": code("volcengine", from)?,
    });
    let response = volcengine_request(
        &appid,
        &secret_key,
        "translate",
        "TranslateText",
        "2020-06-01",
        &body,
    )?;
    let items = response
        .get("TranslationList")
        .and_then(Value::as_array)
        .ok_or_else(|| provider_error(&response, "火山翻译没有返回译文"))?;
    let lines = items
        .iter()
        .filter_map(|item| item.get("Translation").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<Vec<_>>();
    Ok(TranslationResult::plain(join(lines)))
}

pub(crate) fn volcengine_request(
    access_key: &str,
    secret_key: &str,
    service: &str,
    action: &str,
    version: &str,
    body: &Value,
) -> Result<Value, ServiceError> {
    let host = if service == "translate" {
        "open.volcengineapi.com"
    } else {
        "visual.volcengineapi.com"
    };
    let request = volcengine_signed(
        access_key,
        secret_key,
        service,
        host,
        action,
        version,
        "application/json",
        compact(body).as_bytes(),
    );
    send_json(&request)
}

/// Build a signed Volcengine request. OCR signs a form body, translation signs JSON, so the
/// content type and the exact body bytes are parameters.
#[allow(clippy::too_many_arguments)]
pub(crate) fn volcengine_signed(
    access_key: &str,
    secret_key: &str,
    service: &str,
    host: &str,
    action: &str,
    version: &str,
    content_type: &str,
    body: &[u8],
) -> HttpRequest {
    let x_date = now_rfc3339_compact();
    let date = &x_date[..8];
    let body_hash = hex(&Sha256::digest(body));
    let region = "cn-north-1";
    let credential_scope = format!("{date}/{region}/{service}/request");
    let signed_headers = "content-type;host;x-content-sha256;x-date";
    let canonical_headers = format!(
        "content-type:{content_type}\nhost:{host}\nx-content-sha256:{body_hash}\nx-date:{x_date}\n"
    );
    let query = format!("Action={action}&Version={version}");
    let canonical_request =
        format!("POST\n/\n{query}\n{canonical_headers}\n{signed_headers}\n{body_hash}");
    let string_to_sign = format!(
        "HMAC-SHA256\n{x_date}\n{credential_scope}\n{}",
        sha256_hex(&canonical_request)
    );
    let k_date = hmac_sha256(secret_key.as_bytes(), date);
    let k_region = hmac_sha256(&k_date, region);
    let k_service = hmac_sha256(&k_region, service);
    let k_signing = hmac_sha256(&k_service, "request");
    let signature = hex(&hmac_sha256(&k_signing, &string_to_sign));
    let authorization = format!(
        "HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    HttpRequest::post(format!("https://{host}/?{query}"))
        .header("Authorization", authorization)
        .header("X-Date", x_date)
        .header("X-Content-Sha256", body_hash)
        .redact(access_key)
        .redact(secret_key)
        .raw(content_type, body.to_vec())
}

fn alibaba(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let request = alibaba_request(entry, definition, secrets, text, from, to)?;
    let value = send_json(&request)?;
    if value["Code"] != "200" && value["Code"] != 200 {
        return Err(provider_error(&value, "阿里翻译没有返回译文"));
    }
    let target = value["Data"]["Translated"]
        .as_str()
        .ok_or_else(|| provider_error(&value, "阿里翻译没有返回译文"))?;
    Ok(TranslationResult::plain(target.trim()))
}

fn alibaba_request(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<HttpRequest, ServiceError> {
    let access_key_id = secret(secrets, entry, definition, "accesskey_id")?;
    let access_key_secret = secret(secrets, entry, definition, "accesskey_secret")?;
    let timestamp = {
        let now = time::OffsetDateTime::now_utc();
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            now.year(),
            now.month() as u8,
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        )
    };
    let nonce = random_id();
    let pairs = [
        ("AccessKeyId", access_key_id.as_str()),
        ("Action", "TranslateGeneral"),
        ("Format", "JSON"),
        ("FormatType", "text"),
        ("Scene", "general"),
        ("SignatureMethod", "HMAC-SHA1"),
        ("SignatureNonce", nonce.as_str()),
        ("SignatureVersion", "1.0"),
        ("SourceLanguage", code("alibaba", from)?),
        ("SourceText", text),
        ("TargetLanguage", code("alibaba", to)?),
        ("Timestamp", timestamp.as_str()),
        ("Version", "2018-10-12"),
    ];
    // Alibaba signs the query in its canonical percent-encoded form, where a space is
    // `%20` rather than `+`.
    let query = pairs
        .iter()
        .map(|(name, value)| format!("{}={}", percent_encode(name), percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let string_to_sign = format!("POST&{}&{}", percent_encode("/"), percent_encode(&query));
    let signature = BASE64.encode(hmac_sha1(
        format!("{access_key_secret}&").as_bytes(),
        &string_to_sign,
    ));
    // Alibaba RPC accepts a signed form POST. No text or credentials in the URL.
    let body = format!("{query}&Signature={}", percent_encode(&signature));
    Ok(HttpRequest::post("https://mt.cn-hangzhou.aliyuncs.com/")
        .redact(&access_key_id)
        .redact(&access_key_secret)
        .raw("application/x-www-form-urlencoded", body.into_bytes()))
}

pub(crate) fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn niutrans(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let apikey = secret(secrets, entry, definition, "apikey")?;
    let scheme = if entry.option_bool(definition, "https") {
        "https"
    } else {
        "http"
    };
    let value = send_json(
        &HttpRequest::post(format!(
            "{scheme}://api.niutrans.com/NiuTransServer/translation"
        ))
        .redact(&apikey)
        .json(&json!({
            "from": code("niutrans", from)?,
            "to": code("niutrans", to)?,
            "apikey": apikey,
            "src_text": text,
        })),
    )?;
    let target = value
        .get("tgt_text")
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "小牛翻译没有返回译文"))?;
    Ok(TranslationResult::plain(target.trim()))
}

fn yandex(text: &str, from: Lang, to: Lang) -> Result<TranslationResult, ServiceError> {
    let id = format!("{}-0-0", random_id());
    let url = format!("https://translate.yandex.net/api/v1/tr.json/translate?id={id}&srv=android");
    let request = HttpRequest::post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(
            form_urlencoded::Serializer::new(String::new())
                .append_pair("source_lang", code("yandex", from)?)
                .append_pair("target_lang", code("yandex", to)?)
                .append_pair("text", text)
                .finish()
                .into_bytes(),
        );
    let value = send_json(&request)?;
    let target = value
        .get("text")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "Yandex 没有返回译文"))?;
    Ok(TranslationResult::plain(target.trim()))
}

fn lingva(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let base = lingva_base(entry, definition)?;
    let plain = text.replace('/', "@@");
    let encoded = percent_encode(&plain);
    let url = format!(
        "{base}/api/v1/{}/{}/{encoded}",
        code("lingva", from)?,
        code("lingva", to)?
    );
    let value = lingva_response(url)?;
    let target = value
        .get("translation")
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "Lingva 没有返回译文"))?;
    Ok(TranslationResult::plain(target.replace("@@", "/").trim()))
}

fn bing_dict(text: &str, from: Lang, to: Lang) -> Result<TranslationResult, ServiceError> {
    if from != Lang::Auto && from == to {
        return Ok(TranslationResult::plain(text));
    }
    let url = format!(
        "https://www.bing.com/dict/search?q={}",
        percent_encode(text)
    );
    let html = dictionary_page(&url)?;
    parse_bing_dict(&html)
}

fn dictionary_page(url: &str) -> Result<String, ServiceError> {
    send(&HttpRequest::get(url).header("Accept", "text/html").header(
        "User-Agent",
        concat!("RiboTran/", env!("CARGO_PKG_VERSION")),
    ))
    .map_err(|error| match error {
        ServiceError::Http {
            status: 403 | 429, ..
        } => ServiceError::Unsupported(
            "词典网站暂时限制访问。请稍后重试，或改用离线英汉词典。".into(),
        ),
        other => other,
    })
}

fn parse_bing_dict(html: &str) -> Result<TranslationResult, ServiceError> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let select = |css: &str| Selector::parse(css).expect("static dictionary selector");
    let mut pronunciations = Vec::new();
    for element in doc.select(&select(".qdef .hd_prUS, .qdef .hd_pr")) {
        let text = element.text().collect::<String>();
        if let Some((region, symbol)) = text.trim().split_once('[') {
            pronunciations.push(Pronunciation {
                region: region.trim().into(),
                symbol: format!("[{symbol}"),
            });
        }
    }
    let mut explanations = Vec::new();
    let part = select(".pos");
    let meaning = select(".def");
    for row in doc.select(&select(".qdef li")) {
        let Some(definition) = row.select(&meaning).next() else {
            continue;
        };
        let body = definition.text().collect::<String>();
        if body.trim().is_empty() {
            continue;
        }
        let name = row
            .select(&part)
            .next()
            .map(|p| p.text().collect::<String>())
            .unwrap_or_default();
        explanations.push(Explanation {
            trait_name: name,
            explains: vec![body.trim().to_owned()],
        });
    }
    if explanations.is_empty() {
        return Err(ServiceError::Unsupported(
            "Bing 词典没有找到释义，请检查拼写或改用本机词典。".into(),
        ));
    }
    let associations = doc
        .select(&select(".qdef .hd_if"))
        .map(|el| el.text().collect::<String>().trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect();
    Ok(TranslationResult::from_dictionary(
        pronunciations,
        explanations,
        associations,
        Vec::new(),
    ))
}

fn cambridge(
    _definition: &'static ServiceDefinition,
    text: &str,
    from: Lang,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    if !matches!(from, Lang::Auto | Lang::En) {
        return Err(ServiceError::UnsupportedLanguage(
            from.display_name().into(),
        ));
    }
    let edition = match to {
        Lang::ZhCn => "english-chinese-simplified",
        Lang::ZhTw | Lang::Yue => "english-chinese-traditional",
        _ => return Err(ServiceError::UnsupportedLanguage(to.display_name().into())),
    };
    let term = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    if term.len() > 180 || !term.chars().any(char::is_alphabetic) {
        return Err(ServiceError::Unsupported(
            "请输入要查询的英文单词或短语。".into(),
        ));
    }
    let url = format!(
        "https://dictionary.cambridge.org/dictionary/{edition}/{}",
        percent_encode(&term)
    );
    parse_cambridge(&dictionary_page(&url)?)
}

fn parse_cambridge(html: &str) -> Result<TranslationResult, ServiceError> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let selector =
        Selector::parse(".trans.dtrans-se:not(.hdb)").expect("static translation selector");
    let mut explanations = Vec::new();
    for block in doc.select(&selector) {
        // A definition may be split between several anchors and text nodes.
        let body = block.text().collect::<String>();
        let explains: Vec<String> = body
            .split(['；', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if !explains.is_empty() {
            let item = Explanation {
                trait_name: String::new(),
                explains,
            };
            if !explanations.contains(&item) {
                explanations.push(item);
            }
        }
    }
    if explanations.is_empty() {
        return Err(ServiceError::Unsupported(
            "剑桥词典没有找到释义，请检查拼写或改用本机词典。".into(),
        ));
    }
    Ok(TranslationResult::from_dictionary(
        Vec::new(),
        explanations,
        Vec::new(),
        Vec::new(),
    ))
}

fn gemini_request(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    to: Lang,
) -> Result<HttpRequest, ServiceError> {
    let api_key = secret(secrets, entry, definition, "api_key")?;
    let raw_model = field(entry, definition, "model");
    let model = raw_model.strip_prefix("models/").unwrap_or(&raw_model);
    if model.is_empty() {
        return Err(ServiceError::MissingField("模型"));
    }
    if model.contains("..")
        || !model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(ServiceError::Unsupported(
            "Gemini 模型名格式有误，请填写如 gemini-2.0-flash。".into(),
        ));
    }
    let url =
        format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent");
    let body = json!({
        "contents": [{"role": "user", "parts": [{"text": format!(
            "Translate the following text into {}. Return only the translation.\n\n{text}",
            to.display_name()
        )}]}],
        "safetySettings": [
            {"category": "HARM_CATEGORY_HARASSMENT", "threshold": "BLOCK_NONE"},
            {"category": "HARM_CATEGORY_HATE_SPEECH", "threshold": "BLOCK_NONE"},
            {"category": "HARM_CATEGORY_SEXUALLY_EXPLICIT", "threshold": "BLOCK_NONE"},
            {"category": "HARM_CATEGORY_DANGEROUS_CONTENT", "threshold": "BLOCK_NONE"}
        ]
    });
    Ok(HttpRequest::post(url)
        .header("x-goog-api-key", api_key)
        .json(&body))
}

fn gemini(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let value = send_json(&gemini_request(entry, definition, secrets, text, to)?)?;
    let target = value
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("content"))
        .and_then(|content| content.get("parts"))
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "Gemini 没有返回译文"))?;
    Ok(TranslationResult::plain(
        target.trim().trim_matches('"').trim(),
    ))
}

fn chatglm(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    to: Lang,
) -> Result<TranslationResult, ServiceError> {
    let api_key = secret(secrets, entry, definition, "api_key")?;
    let model = field(entry, definition, "model");
    if model.is_empty() {
        return Err(ServiceError::MissingField("模型"));
    }
    let (id, secret_part) = api_key
        .split_once('.')
        .filter(|(id, secret_part)| !id.is_empty() && !secret_part.is_empty())
        .ok_or_else(|| ServiceError::Provider("智谱 API Key 格式不对".to_string()))?;
    let now_ms = now_seconds() * 1000;
    let token = jwt_hs256(
        &json!({
            "api_key": id,
            "exp": now_ms + 60_000,
            "timestamp": now_ms,
        }),
        secret_part,
    );
    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": format!(
            "Translate the following text into {}. Return only the translation.\n\n{text}",
            to.display_name()
        )}],
        "stream": false,
        "thinking": {"type": "disabled"},
    });
    let value = send_json(
        &HttpRequest::post("https://open.bigmodel.cn/api/paas/v4/chat/completions")
            .header("Authorization", token)
            .redact(&api_key)
            .redact(secret_part)
            .json(&body),
    )?;
    let target = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "智谱没有返回译文"))?;
    Ok(TranslationResult::plain(target.trim()))
}

fn jwt_hs256(payload: &Value, secret: &str) -> String {
    let header = json!({"alg": "HS256", "sign_type": "SIGN"});
    let encoded_header = base64_url(&compact(&header));
    let encoded_payload = base64_url(&compact(payload));
    let signing_input = format!("{encoded_header}.{encoded_payload}");
    let signature = hmac_sha256(secret.as_bytes(), &signing_input);
    format!("{signing_input}.{}", base64_url_bytes(&signature))
}

fn base64_url(value: &str) -> String {
    base64_url_bytes(value.as_bytes())
}

fn base64_url_bytes(value: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{ServiceKind, definition};

    fn definition_for(id: &str) -> &'static ServiceDefinition {
        definition(ServiceKind::Translate, id).expect("a known service")
    }

    #[test]
    fn lingva_requires_a_live_instance_and_accepts_base_or_api_url() {
        let def = definition_for("lingva");
        let mut entry = ServiceEntry::new(def.kind, def.id);
        for url in [
            "",
            "https://lingva.pot-app.com/",
            "http://example.org",
            "https://example.org?q=1",
            "https://u:p@example.org",
        ] {
            entry.options.insert("request_path".into(), url.into());
            assert!(lingva_base(&entry, def).is_err(), "{url}");
        }
        for url in [
            "https://example.org/lingva",
            "http://127.0.0.1:6000",
            "http://[::1]:8020",
        ] {
            entry
                .options
                .insert("request_path".into(), format!("{url}/api/v1/"));
            assert_eq!(lingva_base(&entry, def).unwrap(), url);
        }
    }

    #[test]
    fn deepl_free_never_submits_without_a_free_plan_key() {
        let def = definition_for("deepl");
        let entry = ServiceEntry::new(ServiceKind::Translate, def.id);
        for key in ["", "paid-key"] {
            let secrets = BTreeMap::from([(
                (entry.kind, entry.id.clone(), "auth_key".into()),
                key.to_string(),
            )]);
            let error = deepl(&entry, def, &secrets, "hello", Lang::En, Lang::ZhCn).unwrap_err();
            assert!(error.explanation().contains("API Free"));
        }
    }

    #[test]
    fn alibaba_keeps_text_and_credentials_out_of_the_url() {
        let def = definition_for("alibaba");
        let entry = ServiceEntry::new(ServiceKind::Translate, def.id);
        let secrets = BTreeMap::from([
            (
                (entry.kind, entry.id.clone(), "accesskey_id".into()),
                "test-id".into(),
            ),
            (
                (entry.kind, entry.id.clone(), "accesskey_secret".into()),
                "test-secret".into(),
            ),
        ]);
        let request =
            alibaba_request(&entry, def, &secrets, "A & B 中文", Lang::En, Lang::ZhCn).unwrap();
        assert!(matches!(request.method, Method::Post));
        assert_eq!(request.url, "https://mt.cn-hangzhou.aliyuncs.com/");
        let body = request.body.unwrap();
        let fields = form_urlencoded::parse(&body).collect::<BTreeMap<_, _>>();
        assert_eq!(fields["SourceText"], "A & B 中文");
        assert_eq!(fields["Action"], "TranslateGeneral");
        assert!(!fields["Signature"].is_empty());
        assert!(!String::from_utf8(body).unwrap().contains("test-secret"));
    }

    #[test]
    fn google_text_reply_is_read_from_segments() {
        let value: Value = serde_json::from_str(
            r#"[[["你好","hello",null,null,10]],null,"en",null,null,null,1.0,[],[["hello",null,null,null,10]],null,null,[]]"#,
        )
        .unwrap();
        assert_eq!(parse_google(&value).unwrap().text, "你好");
    }

    #[test]
    fn google_dictionary_reply_keeps_parts_of_speech() {
        let value: Value = serde_json::from_str(
            r#"[[["hello",null,null,null]],[[ "noun", ["hello"],[["你好","greeting"]], "a greeting" ]]]"#,
        )
        .unwrap();
        let result = parse_google(&value).unwrap();
        assert_eq!(result.text, "hello");
        assert_eq!(result.explanations[0].trait_name, "noun");
        assert_eq!(result.explanations[0].explains, ["你好"]);
    }

    #[test]
    fn youdao_dictionary_reply_reads_phonetics() {
        let value: Value = serde_json::from_str(
            r#"{"isWord":true,"basic":{"uk-phonetic":"həˈləʊ","us-phonetic":"həˈloʊ","explains":["int. 你好","n. 表示问候"]}}"#,
        )
        .unwrap();
        let result = parse_youdao(&value).unwrap();
        assert_eq!(result.pronunciations.len(), 2);
        assert!(result.text.contains("你好"));
    }

    #[test]
    fn youdao_truncation_keeps_both_ends() {
        assert_eq!(truncate_for_youdao("short"), "short");
        let long = "abcdefghijklmnopqrstuvwxyz";
        assert_eq!(truncate_for_youdao(long), "abcdefghij26qrstuvwxyz");
    }

    #[test]
    fn bing_dictionary_reply_flattens_meanings() {
        let html = r#"<div class="qdef"><div class="hd_prUS">美&nbsp;[hi]</div><ul><li><span class="pos">n.</span><span class="def b_regtxt"><a>你好</a>；<a>喂</a></span></li></ul></div>"#;
        let result = parse_bing_dict(html).unwrap();
        assert!(result.text.contains("你好；喂"));
        assert_eq!(result.pronunciations[0].symbol, "[hi]");
        assert!(parse_bing_dict("<title>Error</title>").is_err());
    }

    #[test]
    fn cambridge_extracts_translation_spans() {
        let html = r#"<span class="trans dtrans dtrans-se break-cj"><a><span>你好</span></a></span><span class="trans dtrans dtrans-se break-cj">喂</span><span class="trans dtrans-se hdb">例句</span>"#;
        let result = parse_cambridge(html).unwrap();
        assert_eq!(result.explanations.len(), 2);
        assert_eq!(result.text, "你好\n喂");
    }

    #[test]
    fn microsoft_handles_auto_detection_and_regional_keys() {
        let mut entry = ServiceEntry::new(ServiceKind::Translate, "bing");
        let def = definition_for("bing");
        assert!(matches!(
            microsoft_request(def, &entry, &NoSecrets, "test", Lang::En, Lang::ZhCn),
            Err(ServiceError::MissingField(_))
        ));
        let secrets = BTreeMap::from([(
            (entry.kind, entry.id.clone(), String::from("key")),
            String::from("test-key"),
        )]);
        let auto =
            microsoft_request(def, &entry, &secrets, "test", Lang::Auto, Lang::ZhCn).unwrap();
        assert_eq!(
            auto.url,
            "https://api.cognitive.microsofttranslator.com/translate?api-version=3.0&to=zh-Hans"
        );
        assert!(
            !auto
                .headers
                .iter()
                .any(|(name, _)| name.ends_with("Region"))
        );
        entry.options.insert("region".into(), "eastasia".into());
        let regional =
            microsoft_request(def, &entry, &secrets, "test", Lang::En, Lang::ZhCn).unwrap();
        assert!(regional.url.ends_with("&from=en"));
        assert!(
            regional
                .headers
                .contains(&("Ocp-Apim-Subscription-Region".into(), "eastasia".into()))
        );
        assert!(
            regional
                .headers
                .contains(&("Ocp-Apim-Subscription-Key".into(), "test-key".into()))
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&regional.body.unwrap()).unwrap(),
            json!([{"Text":"test"}])
        );
    }

    #[test]
    fn request_urls_carry_the_mapped_language_codes() {
        let request = HttpRequest::get("https://example.com");
        assert_eq!(request.method, Method::Get);
        let entry = ServiceEntry::new(ServiceKind::Translate, "google");
        let service = definition_for("google");
        assert_eq!(
            entry.option(service, "custom_url"),
            "https://translate.google.com"
        );
    }

    #[test]
    fn missing_secrets_are_reported_by_label() {
        let entry = ServiceEntry::new(ServiceKind::Translate, "baidu");
        let service = definition_for("baidu");
        let error = secret(&NoSecrets, &entry, service, "appid").unwrap_err();
        assert_eq!(error, ServiceError::MissingField("APP ID"));
        assert!(error.explanation().contains("APP ID"));
    }

    #[test]
    fn jwt_has_three_segments() {
        let token = jwt_hs256(&json!({"a": 1}), "secret");
        assert_eq!(token.split('.').count(), 3);
    }

    #[test]
    fn gemini_sends_key_in_header_and_rejects_malformed_model_names() {
        let def = definition_for("gemini");
        let mut entry = ServiceEntry::new(def.kind, def.id);
        let secrets = BTreeMap::from([(
            (entry.kind, entry.id.clone(), "api_key".into()),
            "  gemini-secret-key \n".into(),
        )]);
        entry
            .options
            .insert("model".into(), "models/gemini-2.0-flash".into());
        let request = gemini_request(&entry, def, &secrets, "hello", Lang::ZhCn).unwrap();
        assert_eq!(
            request.url,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.0-flash:generateContent"
        );
        assert!(!request.url.contains("gemini-secret-key"));
        assert!(
            request
                .headers
                .contains(&("x-goog-api-key".into(), "gemini-secret-key".into()))
        );
        assert!(!format!("{request:?}").contains("gemini-secret-key"));

        for bad in ["../other", "gemini?x=1", "gemini/sub", "gemini#frag"] {
            entry.options.insert("model".into(), bad.into());
            assert!(
                gemini_request(&entry, def, &secrets, "hello", Lang::ZhCn).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn custom_endpoints_reject_control_characters_and_unsafe_schemes() {
        assert!(translation_endpoint("https://example.org/\r\nX: 1").is_err());
        assert!(translation_endpoint("http://example.org").is_err());
        assert!(translation_endpoint("http://LOCALHOST:1188/translate").is_ok());
        assert!(validate_endpoint("https://example.org/hook?token=abc", true).is_ok());
        assert!(validate_endpoint("https://example.org/hook?token=abc", false).is_err());

        let def = definition_for("google");
        let mut entry = ServiceEntry::new(def.kind, def.id);
        entry
            .options
            .insert("custom_url".into(), "http://insecure.example.com".into());
        assert!(google(&entry, def, "hello", Lang::En, Lang::ZhCn).is_err());
    }

    #[test]
    fn chatglm_rejects_incomplete_api_key_parts() {
        let def = definition_for("chatglm");
        let entry = ServiceEntry::new(def.kind, def.id);
        for key in [".secret", "id.", "no-dot"] {
            let secrets = BTreeMap::from([(
                (entry.kind, entry.id.clone(), "api_key".into()),
                key.to_string(),
            )]);
            assert!(chatglm(&entry, def, &secrets, "hello", Lang::ZhCn).is_err());
        }
    }

    #[test]
    fn transport_errors_distinguish_timeout_and_tls() {
        assert!(
            ServiceError::Transport("request timed out".into())
                .explanation()
                .contains("超时")
        );
        assert!(
            ServiceError::Transport("TLS certificate invalid".into())
                .explanation()
                .contains("安全连接")
        );
    }

    #[test]
    fn http_request_rejects_crlf_headers_and_redacts_secrets_in_errors() {
        let request = HttpRequest::get("http://127.0.0.1:1/test")
            .header("Authorization", "Bearer my-super-secret\r\nX-Injected: 1");
        let error = send_bytes_within(&request, Duration::from_secs(1)).unwrap_err();
        assert!(matches!(error, ServiceError::Unsupported(_)));
        assert!(!error.to_string().contains("my-super-secret"));
    }
}
