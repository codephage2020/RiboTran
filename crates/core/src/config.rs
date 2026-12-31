//! Persistent settings and the validation the settings window uses.
//!
//! Provider setups and prompts stay portable, so the same configuration works across
//! machines. The API key is deliberately absent: it lives in the Keychain (`keychain.rs`).

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::json::{JsonObject, compact, merge_json};
use crate::service::{self, ServiceEntry, ServiceKind};

pub const TRANSLATE_ID: &str = "translate";
pub const IMPROVE_ID: &str = "improve";

/// The model service when it acts as a translation provider.
pub const MODEL_SERVICE: &str = "model";
pub const OFFLINE_DICTIONARY: &str = "ecdict";
/// The built-in system OCR engine.
pub const SYSTEM_OCR: &str = "system";
/// New installations can recognize text offline without an OS language pack.
pub const DEFAULT_OCR: &str = "rapid";

pub const DEFAULT_TRANSLATION_PROMPT: &str = "Translate the user-provided text into the target language specified by the application. \
     Preserve meaning, tone, and terminology. Return only the translated text.";

pub const DEFAULT_IMPROVEMENT_PROMPT: &str = "You are a writing assistant. Improve the user-provided text for clarity, grammar, and \
     natural tone. Keep the original language and meaning. Prefer precise technical wording. \
     Return only the improved text.";

// ---------------------------------------------------------------------------
// Shortcuts
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ShortcutModifiers {
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
}

impl ShortcutModifiers {
    pub fn any_command_modifier(self) -> bool {
        self.control || self.option || self.command
    }

    pub fn with_shift(mut self) -> Self {
        self.shift = true;
        self
    }
}

/// A global key combination in the command line's spelling, such as `option+a`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub modifiers: ShortcutModifiers,
    pub key: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShortcutError {
    #[error(
        "写成修饰键加一个键，至少带 control、option/alt 或 command，例如 option+a；不设置写 none"
    )]
    Syntax,
    #[error("不认识这个键：{0}")]
    UnknownKey(String),
}

impl Shortcut {
    // macOS uses Option+letter. Windows adds Control to avoid Alt+letter menu shortcuts.
    #[cfg(target_os = "macos")]
    pub const SHOW_DEFAULT: &'static str = "option+a";
    #[cfg(not(target_os = "macos"))]
    pub const SHOW_DEFAULT: &'static str = "control+alt+a";
    #[cfg(target_os = "macos")]
    pub const CAPTURE_DEFAULT: &'static str = "option+s";
    #[cfg(not(target_os = "macos"))]
    pub const CAPTURE_DEFAULT: &'static str = "control+alt+s";
    #[cfg(target_os = "macos")]
    pub const LAYER_DEFAULT: &'static str = "option+d";
    #[cfg(not(target_os = "macos"))]
    pub const LAYER_DEFAULT: &'static str = "control+alt+d";
    #[cfg(target_os = "macos")]
    pub const IMPROVE_DEFAULT: &'static str = "option+f";
    #[cfg(not(target_os = "macos"))]
    pub const IMPROVE_DEFAULT: &'static str = "control+alt+f";
    pub const NONE: &'static str = "none";

    pub fn new(modifiers: ShortcutModifiers, key: impl Into<String>) -> Self {
        Self {
            modifiers,
            key: key.into(),
        }
    }

    pub fn with_shift(&self) -> Self {
        Self {
            modifiers: self.modifiers.with_shift(),
            key: self.key.clone(),
        }
    }

    pub fn has_shift(&self) -> bool {
        self.modifiers.shift
    }

    pub fn configuration_text(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.control {
            parts.push("control");
        }
        if self.modifiers.option {
            #[cfg(target_os = "macos")]
            parts.push("option");
            #[cfg(not(target_os = "macos"))]
            parts.push("alt");
        }
        if self.modifiers.shift {
            parts.push("shift");
        }
        if self.modifiers.command {
            parts.push("command");
        }
        parts.push(&self.key);
        parts.join("+")
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.configuration_text())
    }
}

impl FromStr for Shortcut {
    type Err = ShortcutError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let value = text.trim().to_ascii_lowercase();
        let mut modifiers = ShortcutModifiers::default();
        let mut key = None;
        for part in value.split('+') {
            match part.trim() {
                "control" | "ctrl" => modifiers.control = true,
                "option" | "alt" => modifiers.option = true,
                "shift" => modifiers.shift = true,
                "command" | "cmd" | "meta" | "super" => modifiers.command = true,
                "" => return Err(ShortcutError::Syntax),
                other => {
                    if key.is_some() {
                        return Err(ShortcutError::Syntax);
                    }
                    key = Some(normalize_key(other)?);
                }
            }
        }
        let Some(key) = key else {
            return Err(ShortcutError::Syntax);
        };
        if !modifiers.any_command_modifier() {
            return Err(ShortcutError::Syntax);
        }
        Ok(Self { modifiers, key })
    }
}

fn normalize_key(key: &str) -> Result<String, ShortcutError> {
    let canonical = match key {
        "return" | "enter" => "return",
        "esc" => "escape",
        "del" | "delete" => "delete",
        "backspace" => "backspace",
        "space" => "space",
        "tab" => "tab",
        "up" | "down" | "left" | "right" => key,
        "home" | "end" | "pageup" | "pagedown" | "insert" => key,
        "comma" | "period" | "slash" | "backslash" | "semicolon" | "quote" => key,
        "minus" | "equal" | "backquote" | "bracketleft" | "bracketright" => key,
        other if other.len() == 1 && other.chars().all(|c| c.is_ascii_graphic()) => other,
        other if is_function_key(other) => other,
        other => {
            // Single letters are accepted as written; anything else is a name we do not know.
            if other.chars().count() == 1 && !other.chars().any(char::is_control) {
                return Ok(other.to_string());
            }
            return Err(ShortcutError::UnknownKey(other.to_string()));
        }
    };
    Ok(canonical.to_string())
}

fn is_function_key(key: &str) -> bool {
    let Some(rest) = key.strip_prefix('f') else {
        return false;
    };
    rest.parse::<u8>()
        .map(|n| (1..=24).contains(&n))
        .unwrap_or(false)
}

impl Serialize for Shortcut {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.configuration_text())
    }
}

impl<'de> Deserialize<'de> for Shortcut {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Shortcut::from_str(&text).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// Model configuration
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelRequestFormat {
    #[default]
    ChatCompletions,
    Responses,
    AnthropicMessages,
}

impl ModelRequestFormat {
    pub const ALL: [Self; 3] = [
        Self::ChatCompletions,
        Self::Responses,
        Self::AnthropicMessages,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChatCompletions => "chat-completions",
            Self::Responses => "responses",
            Self::AnthropicMessages => "anthropic-messages",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ChatCompletions => "Chat Completions",
            Self::Responses => "Responses",
            Self::AnthropicMessages => "Anthropic Messages",
        }
    }

    pub fn default_authentication(self) -> ModelAuthentication {
        match self {
            Self::AnthropicMessages => ModelAuthentication::XApiKey,
            _ => ModelAuthentication::Bearer,
        }
    }
}

impl FromStr for ModelRequestFormat {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "chat-completions" => Ok(Self::ChatCompletions),
            "responses" => Ok(Self::Responses),
            "anthropic-messages" => Ok(Self::AnthropicMessages),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelAuthentication {
    Bearer,
    #[serde(rename = "x-api-key")]
    XApiKey,
    ApiKey,
    None,
}

impl ModelAuthentication {
    pub const ALL: [Self; 4] = [Self::Bearer, Self::XApiKey, Self::ApiKey, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bearer => "bearer",
            Self::XApiKey => "x-api-key",
            Self::ApiKey => "api-key",
            Self::None => "none",
        }
    }

    pub fn header_name(self) -> Option<&'static str> {
        match self {
            Self::Bearer => Some("Authorization"),
            Self::XApiKey => Some("x-api-key"),
            Self::ApiKey => Some("api-key"),
            Self::None => None,
        }
    }

    pub fn header_value(self, api_key: &str) -> String {
        match self {
            Self::Bearer => format!("Bearer {api_key}"),
            _ => api_key.to_string(),
        }
    }
}

impl FromStr for ModelAuthentication {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "bearer" => Ok(Self::Bearer),
            "x-api-key" => Ok(Self::XApiKey),
            "api-key" => Ok(Self::ApiKey),
            "none" => Ok(Self::None),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    pub endpoint: String,
    pub format: ModelRequestFormat,
    pub model: String,
    pub auth: Option<ModelAuthentication>,
    pub headers: BTreeMap<String, String>,
    pub body: JsonObject,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            format: ModelRequestFormat::ChatCompletions,
            model: String::new(),
            auth: None,
            headers: BTreeMap::new(),
            body: JsonObject::new(),
        }
    }
}

impl ModelConfig {
    pub fn resolved_auth(&self) -> ModelAuthentication {
        self.auth
            .unwrap_or_else(|| self.format.default_authentication())
    }

    pub fn endpoint_url(&self) -> Option<url::Url> {
        let value = self.endpoint.trim();
        if value.is_empty() || has_forbidden_url_chars(value) {
            return None;
        }
        let url = url::Url::parse(value).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        if url.host_str().unwrap_or("").is_empty() {
            return None;
        }
        Some(url)
    }

    pub fn host(&self) -> Option<String> {
        self.endpoint_url()
            .and_then(|url| url.host_str().map(str::to_owned))
    }

    pub fn host_title(&self) -> String {
        self.host().unwrap_or_else(|| "未设置端点".to_string())
    }

    pub fn is_local_endpoint(&self) -> bool {
        let Some(url) = self.endpoint_url() else {
            return false;
        };
        match url.host() {
            Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        }
    }

    pub fn requires_api_key(&self) -> bool {
        self.resolved_auth() != ModelAuthentication::None && !self.is_local_endpoint()
    }

    pub fn missing_fields(&self, has_api_key: bool) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.endpoint_url().is_none() {
            missing.push("endpoint");
        }
        if self.model.trim().is_empty() {
            missing.push("model");
        }
        if self.requires_api_key() && !has_api_key {
            missing.push("api-key");
        }
        missing
    }

    pub fn is_complete(&self, has_api_key: bool) -> bool {
        self.missing_fields(has_api_key).is_empty()
    }

    /// The reasoning level `body` asks for, spelled as the service spells it.
    pub fn reasoning(&self) -> Option<String> {
        let body = Value::Object(self.body.clone());
        for path in [
            &["reasoning", "effort"][..],
            &["reasoning_effort"][..],
            &["output_config", "effort"][..],
        ] {
            if let Some(value) = crate::json::string_at(&body, path)
                && !value.is_empty()
                && value != "none"
            {
                return Some(value.to_string());
            }
        }
        if let Some(thinking) = crate::json::string_at(&body, &["thinking", "type"])
            && thinking != "disabled"
        {
            if let Some(budget) = body
                .get("thinking")
                .and_then(|value| value.get("budget_tokens"))
                .and_then(Value::as_i64)
            {
                return Some(format!("thinking {budget}"));
            }
            return Some("thinking".to_string());
        }
        if body.get("enable_thinking").and_then(Value::as_bool) == Some(true) {
            return Some("thinking".to_string());
        }
        None
    }

    pub fn summary(&self) -> String {
        let model = self.model.trim();
        let model = if model.is_empty() {
            "未设置模型"
        } else {
            model
        };
        let reasoning = self.reasoning().unwrap_or_default();
        let model_title = if reasoning.is_empty() {
            model.to_string()
        } else {
            format!("{model} {reasoning}")
        };
        format!(
            "{model_title} · {} · {}",
            self.host_title(),
            self.format.display_name()
        )
    }

    /// A digest identifying what a check tested: endpoint, format, model, auth, headers and
    /// body, plus the key. Only the digest leaves this function.
    pub fn fingerprint(&self, api_key: &str) -> String {
        let canonical = json!({
            "endpoint": self.endpoint,
            "format": self.format.as_str(),
            "model": self.model,
            "auth": self.resolved_auth().as_str(),
            "headers": self.headers,
            "body": Value::Object(self.body.clone()),
        });
        let mut hasher = Sha256::new();
        hasher.update(compact(&canonical).as_bytes());
        hasher.update([0u8]);
        if self.resolved_auth() != ModelAuthentication::None {
            hasher.update(api_key.as_bytes());
        }
        hasher
            .finalize()
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Merge configured extra body members into a request body.
    pub fn merge_body(&self, body: &mut Value) {
        merge_json(body, &Value::Object(self.body.clone()));
    }

    /// Set the endpoint from text; an empty value clears it.
    pub fn set_endpoint(&mut self, text: &str) -> Result<(), String> {
        let value = text.trim();
        if value.is_empty() {
            self.endpoint.clear();
            return Ok(());
        }
        let parsed = (!has_forbidden_url_chars(value))
            .then(|| url::Url::parse(value).ok())
            .flatten();
        let valid = parsed
            .as_ref()
            .is_some_and(|url| matches!(url.scheme(), "http" | "https"))
            && parsed
                .and_then(|url| url.host_str().map(str::to_owned))
                .is_some_and(|host| !host.is_empty());
        if !valid {
            return Err(
                "端点要是一个 http 或 https 地址，例如 https://api.deepseek.com/chat/completions。"
                    .to_string(),
            );
        }
        self.endpoint = value.to_string();
        Ok(())
    }

    /// Set the model name from text; surrounding whitespace is ignored.
    pub fn set_model(&mut self, text: &str) {
        self.model = text.trim().to_string();
    }

    /// Replace the extra headers from a JSON object; an empty value clears them.
    pub fn set_headers_json(&mut self, text: &str) -> Result<(), String> {
        let value = text.trim();
        if value.is_empty() {
            self.headers.clear();
            return Ok(());
        }
        self.headers = parse_headers(value)?;
        Ok(())
    }

    /// Replace the extra request-body members from a JSON object; an empty value clears them.
    pub fn set_body_json(&mut self, text: &str) -> Result<(), String> {
        let value = text.trim();
        if value.is_empty() {
            self.body.clear();
            return Ok(());
        }
        let parsed: Value = serde_json::from_str(value).map_err(|_| {
            r#"请求体要是一个 JSON 对象，例如 {"thinking": {"type": "disabled"}}。"#.to_string()
        })?;
        let Value::Object(object) = parsed else {
            return Err(
                r#"请求体要是一个 JSON 对象，例如 {"thinking": {"type": "disabled"}}。"#
                    .to_string(),
            );
        };
        self.body = object;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextAction {
    pub id: String,
    pub name: String,
    pub prompt: String,
}

impl TextAction {
    pub fn translate() -> Self {
        Self {
            id: TRANSLATE_ID.to_string(),
            name: "翻译".to_string(),
            prompt: DEFAULT_TRANSLATION_PROMPT.to_string(),
        }
    }

    pub fn improve() -> Self {
        Self {
            id: IMPROVE_ID.to_string(),
            name: "改进".to_string(),
            prompt: DEFAULT_IMPROVEMENT_PROMPT.to_string(),
        }
    }

    pub fn default_prompt(id: &str) -> Option<&'static str> {
        match id {
            TRANSLATE_ID => Some(DEFAULT_TRANSLATION_PROMPT),
            IMPROVE_ID => Some(DEFAULT_IMPROVEMENT_PROMPT),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// Writing and reading can run locally even when translation uses a different service.
/// Auto preserves the existing per-operation preference for users upgrading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WritingService {
    #[default]
    Auto,
    System,
    Qwen3,
    Qwen3Small,
    Model,
}

impl WritingService {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::System,
        Self::Qwen3,
        Self::Qwen3Small,
        Self::Model,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::System => "system",
            Self::Qwen3 => "qwen3",
            Self::Qwen3Small => "qwen3-small",
            Self::Model => MODEL_SERVICE,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::System => "系统 AI",
            Self::Qwen3 => "Qwen3 1.7B",
            Self::Qwen3Small => "Qwen3 0.6B",
            Self::Model => "自选模型",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub model: ModelConfig,
    pub actions: Vec<TextAction>,
    pub writing_service: WritingService,
    pub my_language: String,
    pub foreign_language: String,
    pub launch_at_login: bool,
    #[serde(default = "default_show_shortcut")]
    pub shortcut: Option<Shortcut>,
    #[serde(default = "default_capture_shortcut")]
    pub capture_shortcut: Option<Shortcut>,
    #[serde(default = "default_layer_shortcut")]
    pub layer_shortcut: Option<Shortcut>,
    #[serde(default = "default_improvement_shortcut")]
    pub improvement_shortcut: Option<Shortcut>,
    pub prompt_contract_version: u32,
    /// Configured translation, recognition, speech and wordbook services.
    #[serde(default)]
    pub services: Vec<ServiceEntry>,
    /// `model` or a translation service id.
    #[serde(default = "default_translate_service")]
    pub translate_service: String,
    /// Chosen by lookup independently of the sentence/document translator.
    pub dictionary_service: String,
    /// Run every enabled translation service and show all results.
    #[serde(default)]
    pub parallel_translation: bool,
    /// The recognition service used by screenshot OCR.
    #[serde(default = "default_recognize_service")]
    pub recognize_service: String,
    /// The speech service used by the read-aloud action.
    #[serde(default = "default_tts_service")]
    pub tts_service: String,
    /// The wordbook service used by 「加入生词本」. Empty means the action is hidden.
    #[serde(default)]
    pub collection_service: String,
    /// Translate text copied to the clipboard while RiboTran is running.
    #[serde(default)]
    pub clipboard_monitor: bool,
    /// Applies to all content processing. Callers may tighten this restriction only.
    pub local_only: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub glossary: Vec<crate::glossary::Term>,
    #[serde(
        default,
        skip_serializing_if = "crate::glossary::EnglishSpelling::original"
    )]
    pub english_spelling: crate::glossary::EnglishSpelling,
    /// Show the action bar next to a selection in another application.
    #[serde(default = "default_selection_bar")]
    pub selection_bar: bool,
    /// Save completed translations and lookups locally in `history.json`.
    #[serde(default = "default_save_history")]
    pub save_history: bool,
    /// The local HTTP interface used for external calls.
    pub server_enabled: bool,
    /// Opt in separately to local HTTP clients adding words to the chosen collector.
    pub http_collection: bool,
    #[serde(default = "default_server_port")]
    pub server_port: u16,
    /// Listen on all interfaces (`0.0.0.0`) so LAN devices can reuse configured services.
    /// Requires `server_auth_required` and a saved access token.
    #[serde(default)]
    pub server_lan: bool,
    /// Require a keychain-stored access token for protected Open Service endpoints.
    #[serde(default)]
    pub server_auth_required: bool,
    /// Additional browser origins permitted to call the Open Service over CORS.
    #[serde(default)]
    pub server_allowed_origins: Vec<String>,
    pub check_updates: bool,
}

fn default_show_shortcut() -> Option<Shortcut> {
    Shortcut::from_str(Shortcut::SHOW_DEFAULT).ok()
}
fn default_capture_shortcut() -> Option<Shortcut> {
    Shortcut::from_str(Shortcut::CAPTURE_DEFAULT).ok()
}
fn default_layer_shortcut() -> Option<Shortcut> {
    Shortcut::from_str(Shortcut::LAYER_DEFAULT).ok()
}
fn default_improvement_shortcut() -> Option<Shortcut> {
    Shortcut::from_str(Shortcut::IMPROVE_DEFAULT).ok()
}
/// The services a list always shows and 「添加服务」 never offers: the model form for
/// translation, the local engines elsewhere. They cannot be removed either.
pub fn base_service_ids(kind: ServiceKind) -> &'static [&'static str] {
    match kind {
        ServiceKind::Translate => &[MODEL_SERVICE, OFFLINE_DICTIONARY],
        ServiceKind::Recognize => &[SYSTEM_OCR, "rapid", "qrcode"],
        ServiceKind::Tts => &["system"],
        ServiceKind::Collection => &[],
    }
}

fn default_translate_service() -> String {
    MODEL_SERVICE.to_string()
}
fn default_recognize_service() -> String {
    // A saved profile from before engine selection used the system engine.
    SYSTEM_OCR.to_string()
}
fn default_tts_service() -> String {
    "system".to_string()
}
fn default_selection_bar() -> bool {
    true
}
fn default_save_history() -> bool {
    true
}
fn default_server_port() -> u16 {
    60828
}

impl Default for Settings {
    fn default() -> Self {
        let (my, foreign) = default_languages(&system_preferred_languages());
        Self {
            model: ModelConfig::default(),
            actions: vec![TextAction::translate(), TextAction::improve()],
            writing_service: WritingService::Auto,
            my_language: my,
            foreign_language: foreign,
            launch_at_login: false,
            shortcut: default_show_shortcut(),
            capture_shortcut: default_capture_shortcut(),
            layer_shortcut: default_layer_shortcut(),
            improvement_shortcut: default_improvement_shortcut(),
            prompt_contract_version: 2,
            services: Vec::new(),
            translate_service: default_translate_service(),
            dictionary_service: OFFLINE_DICTIONARY.into(),
            parallel_translation: false,
            recognize_service: DEFAULT_OCR.to_string(),
            tts_service: default_tts_service(),
            collection_service: String::new(),
            clipboard_monitor: false,
            local_only: false,
            glossary: Vec::new(),
            english_spelling: Default::default(),
            selection_bar: default_selection_bar(),
            save_history: default_save_history(),
            server_enabled: false,
            http_collection: false,
            server_port: default_server_port(),
            server_lan: false,
            server_auth_required: false,
            server_allowed_origins: Vec::new(),
            check_updates: false,
        }
    }
}

/// The app speaks Chinese, so the default own language is Chinese regardless of the system
/// language; it switches to Traditional Chinese when the system prefers it.
pub fn default_languages(preferred_languages: &[String]) -> (String, String) {
    let traditional = preferred_languages.iter().any(|identifier| {
        let lower = identifier.to_ascii_lowercase();
        if !lower.starts_with("zh") {
            return false;
        }
        lower.contains("hant")
            || lower.contains("-tw")
            || lower.contains("-hk")
            || lower.contains("-mo")
            || lower.contains("_tw")
            || lower.contains("_hk")
            || lower.contains("_mo")
    });
    (
        if traditional {
            "繁體中文"
        } else {
            "简体中文"
        }
        .to_string(),
        "English".to_string(),
    )
}

/// Best-effort system language list without a platform dependency. The macOS crate
/// overrides this with `Locale.preferredLanguages` when it is available.
pub fn system_preferred_languages() -> Vec<String> {
    std::env::var("LANG")
        .ok()
        .map(|value| vec![value])
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutAction {
    ShowPanel,
    CaptureText,
    TranslationLayer,
    ImproveSelection,
}

impl ShortcutAction {
    pub fn key(self) -> &'static str {
        match self {
            Self::ShowPanel => "show-panel",
            Self::CaptureText => "capture-text",
            Self::TranslationLayer => "translation-layer",
            Self::ImproveSelection => "improve-selection",
        }
    }
}

impl Settings {
    pub fn normalized(mut self) -> Self {
        if self.actions.is_empty() {
            self.actions = vec![TextAction::translate(), TextAction::improve()];
        }
        let mut seen = HashSet::new();
        self.actions.retain(|action| {
            !action.id.trim().is_empty()
                && !action.name.trim().is_empty()
                && seen.insert(action.id.clone())
        });
        if !self.actions.iter().any(|action| action.id == TRANSLATE_ID) {
            self.actions.insert(0, TextAction::translate());
        }
        if self.prompt_contract_version < 2 {
            self.prompt_contract_version = 2;
        }
        self.normalize_services();
        self
    }

    fn normalize_services(&mut self) {
        let mut seen = HashSet::new();
        self.services.retain(|entry| {
            !entry.id.trim().is_empty()
                && known_service(entry.kind, &entry.id)
                && seen.insert((entry.kind, entry.id.clone()))
        });
        // Older settings shared one slot. Keep the dictionary choice and do not
        // silently send subsequent sentences to a configured external model.
        if self
            .translate_service_definition()
            .is_some_and(|d| d.is_dictionary())
        {
            self.dictionary_service.clone_from(&self.translate_service);
            let local = self
                .services
                .iter()
                .filter_map(|entry| service::definition(entry.kind, &entry.id))
                .find(|d| d.kind == ServiceKind::Translate && d.is_local() && !d.is_dictionary());
            self.translate_service = if let Some(local) = local {
                local.id.to_string()
            } else if self.is_model_service_complete(true) {
                // The bundled local preset can be prepared from the service list.
                "qwen3".into()
            } else {
                MODEL_SERVICE.into()
            };
        }
        if !service::definition(ServiceKind::Translate, &self.dictionary_service)
            .is_some_and(|d| d.is_dictionary())
        {
            self.dictionary_service = OFFLINE_DICTIONARY.into();
        }
        if self.translate_service != MODEL_SERVICE
            && service::definition(ServiceKind::Translate, &self.translate_service).is_none()
        {
            self.translate_service = MODEL_SERVICE.to_string();
        }
        if service::definition(ServiceKind::Recognize, &self.recognize_service).is_none() {
            self.recognize_service = SYSTEM_OCR.to_string();
        }
        if service::definition(ServiceKind::Tts, &self.tts_service).is_none() {
            self.tts_service = "system".to_string();
        }
        if !self.collection_service.is_empty()
            && service::definition(ServiceKind::Collection, &self.collection_service).is_none()
        {
            self.collection_service.clear();
        }
        // Older configurations can name a valid default without a separate
        // service record. Keep it visible in the picker and its editor.
        for (kind, id) in [
            (ServiceKind::Translate, self.translate_service.as_str()),
            (ServiceKind::Translate, self.dictionary_service.as_str()),
            (ServiceKind::Recognize, self.recognize_service.as_str()),
            (ServiceKind::Tts, self.tts_service.as_str()),
            (ServiceKind::Collection, self.collection_service.as_str()),
        ] {
            if !id.is_empty()
                && !base_service_ids(kind).contains(&id)
                && !self
                    .services
                    .iter()
                    .any(|entry| entry.kind == kind && entry.id == id)
            {
                self.services.push(ServiceEntry::new(kind, id));
            }
        }
        if self.local_only {
            self.server_lan = false;
            self.http_collection = false;
        }
        self.server_auth_required |= self.server_lan;
        if self.server_port == 0 {
            self.server_port = default_server_port();
        }
        let mut normalized_origins = Vec::new();
        let mut seen_origins = HashSet::new();
        for raw in &self.server_allowed_origins {
            if let Ok(origin) = normalize_origin(raw)
                && seen_origins.insert(origin.clone())
            {
                normalized_origins.push(origin);
            }
        }
        self.server_allowed_origins = normalized_origins;
    }

    pub fn set_translation_default(&mut self, id: &str) {
        if service::definition(ServiceKind::Translate, id).is_some_and(|d| d.is_dictionary()) {
            self.dictionary_service = id.to_owned();
        } else {
            self.translate_service = id.to_owned();
        }
    }

    pub fn service_entry(&self, kind: ServiceKind, id: &str) -> ServiceEntry {
        service::entry_for(&self.services, kind, id)
    }

    pub fn set_service_entry(&mut self, entry: ServiceEntry) {
        service::set_entry(&mut self.services, entry);
    }

    /// Remove one service entry and fall back to the base default when it was selected.
    /// Returns whether anything was removed.
    pub fn remove_service(&mut self, kind: ServiceKind, id: &str) -> bool {
        let before = self.services.len();
        self.services
            .retain(|entry| !(entry.kind == kind && entry.id == id));
        let removed = self.services.len() != before;
        if removed {
            match kind {
                ServiceKind::Translate => {
                    if self.dictionary_service == id {
                        self.dictionary_service = OFFLINE_DICTIONARY.into();
                    }
                    if self.translate_service == id {
                        self.translate_service = MODEL_SERVICE.to_string();
                    }
                }
                ServiceKind::Recognize => {
                    if self.recognize_service == id {
                        self.recognize_service = DEFAULT_OCR.to_string();
                    }
                }
                ServiceKind::Tts => {
                    if self.tts_service == id {
                        self.tts_service = "system".to_string();
                    }
                }
                ServiceKind::Collection => {
                    if self.collection_service == id {
                        self.collection_service.clear();
                    }
                }
            }
        }
        removed
    }

    /// Fail closed for unrecognized engines and custom gateways. The app
    /// resolves the built-in system model separately from a configured one.
    pub fn permits_service(&self, kind: ServiceKind, id: &str) -> bool {
        !self.local_only || service::definition(kind, id).is_some_and(|d| d.is_local())
    }

    /// Services of one kind the user turned on, in configuration order.
    pub fn enabled_services(&self, kind: ServiceKind) -> Vec<ServiceEntry> {
        self.services
            .iter()
            .filter(|entry| entry.enabled && entry.kind == kind)
            .cloned()
            .collect()
    }

    pub fn service_label(&self, kind: ServiceKind, id: &str) -> String {
        if kind == ServiceKind::Translate && id == MODEL_SERVICE {
            return "大模型".to_string();
        }
        service::definition(kind, id)
            .map(|definition| definition.name.to_string())
            .unwrap_or_else(|| id.to_string())
    }

    pub fn translate_service_definition(&self) -> Option<&'static service::ServiceDefinition> {
        service::definition(ServiceKind::Translate, &self.translate_service)
    }

    /// Local translators already supply the built-in instructions and target.
    pub fn custom_translation_prompt(&self) -> Option<&str> {
        self.actions
            .iter()
            .find(|a| a.id == TRANSLATE_ID)
            .map(|action| action.prompt.trim())
            .filter(|prompt| !prompt.is_empty() && *prompt != DEFAULT_TRANSLATION_PROMPT)
    }

    pub fn prompt_for(&self, id: &str) -> String {
        self.actions
            .iter()
            .find(|action| action.id == id)
            .map(|action| action.prompt.clone())
            .or_else(|| TextAction::default_prompt(id).map(str::to_string))
            .unwrap_or_default()
    }

    pub fn action_service_id(&self, action: &str) -> &str {
        if action == TRANSLATE_ID {
            &self.translate_service
        } else {
            self.writing_service.id()
        }
    }

    pub fn shortcut_for(&self, action: ShortcutAction) -> Option<&Shortcut> {
        match action {
            ShortcutAction::ShowPanel => self.shortcut.as_ref(),
            ShortcutAction::CaptureText => self.capture_shortcut.as_ref(),
            ShortcutAction::TranslationLayer => self.layer_shortcut.as_ref(),
            ShortcutAction::ImproveSelection => self.improvement_shortcut.as_ref(),
        }
    }

    pub fn set_shortcut(&mut self, action: ShortcutAction, shortcut: Option<Shortcut>) {
        match action {
            ShortcutAction::ShowPanel => self.shortcut = shortcut,
            ShortcutAction::CaptureText => self.capture_shortcut = shortcut,
            ShortcutAction::TranslationLayer => self.layer_shortcut = shortcut,
            ShortcutAction::ImproveSelection => self.improvement_shortcut = shortcut,
        }
    }

    /// Every combination the global shortcuts hold, including the layer's shift variant.
    pub fn held_shortcuts(&self) -> Vec<Shortcut> {
        let mut held: Vec<Shortcut> = [
            self.shortcut.as_ref(),
            self.capture_shortcut.as_ref(),
            self.layer_shortcut.as_ref(),
        ]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
        if let Some(layer) = &self.layer_shortcut {
            held.push(layer.with_shift());
        }
        if let Some(improvement) = &self.improvement_shortcut {
            held.push(improvement.clone());
        }
        held
    }

    pub fn has_valid_shortcuts(&self) -> bool {
        if self
            .layer_shortcut
            .as_ref()
            .is_some_and(Shortcut::has_shift)
        {
            return false;
        }
        let held = self.held_shortcuts();
        let count = held.len();
        held.into_iter().collect::<HashSet<_>>().len() == count
    }

    /// The languages a request carries; an emptied field falls back to its default.
    pub fn request_languages(&self) -> (String, String) {
        let defaults = default_languages(&system_preferred_languages());
        let my = self.my_language.trim();
        let foreign = self.foreign_language.trim();
        (
            if my.is_empty() {
                defaults.0
            } else {
                my.to_string()
            },
            if foreign.is_empty() {
                defaults.1
            } else {
                foreign.to_string()
            },
        )
    }

    pub fn is_model_service_complete(&self, has_api_key: bool) -> bool {
        self.model.is_complete(has_api_key)
    }

    pub fn model_service_fingerprint(&self, api_key: &str) -> String {
        self.model.fingerprint(api_key)
    }

    pub fn panel_default_action(&self) -> Option<&TextAction> {
        self.actions.first()
    }
}

fn known_service(kind: ServiceKind, id: &str) -> bool {
    service::definition(kind, id).is_some()
}

/// Reject ASCII control characters and embedded whitespace before WHATWG URL parsing,
/// which otherwise silently strips `\t`, `\r`, and `\n`.
pub(crate) fn has_forbidden_url_chars(value: &str) -> bool {
    value.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub(crate) fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={} \t".contains(&byte))
}

pub(crate) fn is_valid_header_value(value: &str) -> bool {
    !value
        .bytes()
        .any(|byte| (byte < 0x20 && byte != b'\t') || byte == 0x7f)
}

/// Validate and canonicalize one CORS `Origin` value (scheme + host + optional non-default port).
pub fn normalize_origin(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("来源不能为空。".to_string());
    }
    if trimmed == "*" {
        return Err("不支持通配符 *，请填写具体来源，例如 http://localhost:3000。".to_string());
    }
    if has_forbidden_url_chars(trimmed) {
        return Err(format!(
            "来源「{trimmed}」格式无效，请填写如 http://localhost:3000。"
        ));
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|_| format!("来源「{trimmed}」格式无效，请填写如 http://localhost:3000。"))?;
    let scheme = parsed.scheme();
    if !matches!(
        scheme,
        "http"
            | "https"
            | "chrome-extension"
            | "moz-extension"
            | "safari-web-extension"
            | "tauri"
            | "app"
            | "capacitor"
    ) {
        return Err(format!("来源「{trimmed}」使用了不支持的协议。"));
    }
    let Some(host) = parsed.host_str().filter(|host| !host.is_empty()) else {
        return Err(format!("来源「{trimmed}」缺少主机名。"));
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.path(), "" | "/")
    {
        return Err(format!(
            "来源「{trimmed}」只需保留协议、主机和端口，不要带路径或参数。"
        ));
    }
    let port = parsed
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Ok(format!("{scheme}://{host}{port}"))
}

/// Parse newline- or comma-separated allowed origins for the Open Service.
pub fn parse_allowed_origins(text: &str) -> Result<Vec<String>, String> {
    let mut origins = Vec::new();
    let mut seen = HashSet::new();
    for line in text.split(['\n', '\r', ',']) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let origin = normalize_origin(trimmed)?;
        if seen.insert(origin.clone()) {
            origins.push(origin);
        }
    }
    Ok(origins)
}

fn parse_headers(value: &str) -> Result<BTreeMap<String, String>, String> {
    let parsed: Value = serde_json::from_str(value).map_err(|_| {
        r#"请求头要是一个 JSON 对象，值都是字符串，例如 {"HTTP-Referer": "https://example.com"}。"#
            .to_string()
    })?;
    let Value::Object(object) = parsed else {
        return Err(
            r#"请求头要是一个 JSON 对象，值都是字符串，例如 {"HTTP-Referer": "https://example.com"}。"#
                .to_string(),
        );
    };
    let mut headers = BTreeMap::new();
    for (name, value) in object {
        if !is_valid_header_name(&name) {
            return Err(format!("请求头「{name}」不是有效的请求头名。"));
        }
        let Some(text) = value.as_str() else {
            return Err(format!("请求头「{name}」的值要是单行字符串。"));
        };
        if !is_valid_header_value(text) {
            return Err(format!("请求头「{name}」的值要是单行字符串。"));
        }
        headers.insert(name, text.to_string());
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_profiles_require_http_opt_in_and_existing_preferences_survive() {
        assert!(!Settings::default().server_enabled);
        assert!(
            serde_json::from_str::<Settings>(r#"{"server_enabled":true}"#)
                .unwrap()
                .normalized()
                .server_enabled
        );
        let s = Settings {
            local_only: true,
            server_lan: true,
            http_collection: true,
            ..Default::default()
        }
        .normalized();
        assert!(!s.server_lan && !s.http_collection);
        assert!(!s.permits_service(ServiceKind::Translate, "unknown"));
        assert!(!s.permits_service(ServiceKind::Translate, MODEL_SERVICE));
        assert!(!s.permits_service(ServiceKind::Translate, "google"));
        assert!(s.permits_service(ServiceKind::Translate, "ecdict"));
        assert!(s.permits_service(ServiceKind::Recognize, SYSTEM_OCR));
        assert!(s.permits_service(ServiceKind::Tts, "system"));
        assert!(!s.permits_service(ServiceKind::Collection, "anki"));
    }

    #[test]
    fn shortcuts_round_trip() {
        let shortcut: Shortcut = "control+option+t".parse().unwrap();
        #[cfg(target_os = "macos")]
        assert_eq!(shortcut.configuration_text(), "control+option+t");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(shortcut.configuration_text(), "control+alt+t");
        assert!("shift+a".parse::<Shortcut>().is_err());
        assert!("option+unknown".parse::<Shortcut>().is_err());
        assert_eq!(
            "cmd+shift+k"
                .parse::<Shortcut>()
                .unwrap()
                .configuration_text(),
            "shift+command+k"
        );
    }

    #[test]
    fn lookup_and_translation_keep_separate_defaults() {
        let mut s = Settings::default();
        s.set_translation_default("google");
        s.set_service_entry(s.service_entry(ServiceKind::Translate, "bing_dict"));
        s.set_translation_default("bing_dict");
        assert_eq!(s.translate_service, "google");
        s.set_translation_default("qwen3-small");
        let mut saved = serde_json::from_value::<Settings>(json!(s))
            .unwrap()
            .normalized();
        assert_eq!(saved.dictionary_service, "bing_dict");
        assert!(saved.remove_service(ServiceKind::Translate, "bing_dict"));
        assert_eq!(saved.dictionary_service, OFFLINE_DICTIONARY);
        assert_eq!(saved.translate_service, "qwen3-small");
        saved.dictionary_service = "deepl".into();
        assert_eq!(saved.normalized().dictionary_service, OFFLINE_DICTIONARY);
    }

    #[test]
    fn previous_dictionary_defaults_migrate_without_selecting_a_gateway() {
        for (custom, expected) in [(false, MODEL_SERVICE), (true, "qwen3")] {
            let mut s: Settings =
                serde_json::from_value(json!({"translate_service":"cambridge_dict"})).unwrap();
            if custom {
                s.model.endpoint = "https://example.org/v1/chat/completions".into();
                s.model.model = "saved-model".into();
            }
            let s = s.normalized();
            assert_eq!(s.dictionary_service, "cambridge_dict");
            assert!(
                s.services
                    .iter()
                    .any(|e| e.id == "cambridge_dict" && !e.enabled)
            );
            assert_eq!(s.translate_service, expected);
            assert_eq!(s.clone().normalized(), s);
        }
        let mut s = Settings {
            translate_service: "ecdict".into(),
            ..Settings::default()
        };
        for id in ["google", "bing_dict", "qwen3-small"] {
            s.set_service_entry(s.service_entry(ServiceKind::Translate, id));
        }
        assert_eq!(s.normalized().translate_service, "qwen3-small");
    }

    #[test]
    fn defaults_hold_four_distinct_shortcuts() {
        let settings = Settings::default();
        assert!(settings.has_valid_shortcuts());
        assert_eq!(settings.held_shortcuts().len(), 5);
    }

    #[test]
    fn body_merge_removes_null_keys() {
        let config: ModelConfig = serde_json::from_value(serde_json::json!({
            "body": {"thinking": {"type": "disabled"}, "temperature": null}
        }))
        .unwrap();
        let mut body = serde_json::json!({"model": "x", "temperature": 0.7});
        config.merge_body(&mut body);
        assert_eq!(body["thinking"]["type"], "disabled");
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn endpoint_accepts_http_and_clears_when_empty() {
        let mut config = ModelConfig::default();
        config
            .set_endpoint(" https://api.deepseek.com/chat/completions ")
            .unwrap();
        assert_eq!(config.endpoint, "https://api.deepseek.com/chat/completions");
        assert!(config.set_endpoint("ftp://example.com").is_err());
        assert!(config.set_endpoint("not a url").is_err());
        config.set_endpoint("").unwrap();
        assert!(config.endpoint.is_empty());
    }

    #[test]
    fn headers_and_body_come_from_json_objects() {
        let mut config = ModelConfig::default();
        config
            .set_headers_json(r#"{"HTTP-Referer": "https://example.com"}"#)
            .unwrap();
        assert_eq!(config.headers["HTTP-Referer"], "https://example.com");
        assert!(config.set_headers_json(r#"{"X": 1}"#).is_err());
        assert!(config.set_headers_json(r#"{"bad name": "x"}"#).is_err());
        config.set_headers_json("").unwrap();
        assert!(config.headers.is_empty());

        config
            .set_body_json(r#"{"thinking": {"type": "disabled"}}"#)
            .unwrap();
        assert_eq!(config.body["thinking"]["type"], "disabled");
        assert!(config.set_body_json("[1, 2]").is_err());
        config.set_body_json("").unwrap();
        assert!(config.body.is_empty());
    }

    #[test]
    fn translate_action_cannot_disappear() {
        let mut settings = Settings::default();
        settings.actions.retain(|action| action.id != TRANSLATE_ID);
        let settings = settings.normalized();
        assert_eq!(settings.actions[0].id, TRANSLATE_ID);
    }

    #[test]
    fn lan_listeners_always_require_authentication() {
        let settings = Settings {
            server_lan: true,
            server_auth_required: false,
            ..Default::default()
        }
        .normalized();
        assert!(settings.server_auth_required);
    }

    #[test]
    fn allowed_origins_normalize_deduplicate_and_reject_wildcards_or_paths() {
        let parsed = parse_allowed_origins(
            "https://Example.COM:443/\nhttp://localhost:3000/\nhttp://localhost:3000\nchrome-extension://abc123",
        )
        .unwrap();
        assert_eq!(
            parsed,
            vec![
                "https://example.com",
                "http://localhost:3000",
                "chrome-extension://abc123"
            ]
        );
        assert!(parse_allowed_origins("*").is_err());
        assert!(parse_allowed_origins("https://example.com/path").is_err());
        assert!(parse_allowed_origins("ftp://example.com").is_err());
        assert!(parse_allowed_origins("not-a-url").is_err());
        assert!(normalize_origin("https://example.com\t").is_ok());
        assert!(normalize_origin("https://exa\tmple.com").is_err());
        assert!(normalize_origin("https://example.com\r\nX-Bad: 1").is_err());
    }

    #[test]
    fn endpoints_and_headers_reject_control_characters_and_detect_loopback() {
        let mut config = ModelConfig::default();
        assert!(
            config
                .set_endpoint("https://api.example.com/v1\r\nX-Bad: 1")
                .is_err()
        );
        assert!(
            config
                .set_endpoint("https://api.example.com/\tpath")
                .is_err()
        );
        config.endpoint = "https://api.example.com/\nfoo".into();
        assert!(config.endpoint_url().is_none());

        for local in [
            "http://localhost:11434/v1",
            "http://LOCALHOST:11434/v1",
            "http://127.0.0.2:11434/v1",
            "http://[::1]:11434/v1",
        ] {
            config.set_endpoint(local).unwrap();
            assert!(config.is_local_endpoint(), "{local}");
        }
        config.set_endpoint("https://api.example.com/v1").unwrap();
        assert!(!config.is_local_endpoint());

        assert!(
            config
                .set_headers_json("{\"X-Test\":\"a\\u0000b\"}")
                .is_err()
        );
        assert!(
            config
                .set_headers_json("{\"X-Test\":\"a\\u007fb\"}")
                .is_err()
        );
        assert!("option+\u{0007}".parse::<Shortcut>().is_err());
    }
}
