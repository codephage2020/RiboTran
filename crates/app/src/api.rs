//! One headless dispatch path for the CLI, the desktop HTTP listener and MCP.
//! Requests select service IDs, never endpoints, credentials, paths or UI operations.

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ribotran_core::batch::BatchRequest;
use ribotran_core::config::{
    MODEL_SERVICE, ModelAuthentication, ModelConfig, Settings, TRANSLATE_ID,
};
use ribotran_core::glossary::Matcher;
use ribotran_core::keychain::{self, ServiceSecrets};
use ribotran_core::language::{self, Lang};
use ribotran_core::prompt::ProcessingRequest;
use ribotran_core::recognize::{self, RecognizeResult};
use ribotran_core::service::{self, ServiceKind};
use ribotran_core::{Store, provider, terminology, translate, tts};
use serde_json::{Value, json};

use crate::state::{CredentialAccess, CredentialIssues};

pub const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_IMAGE: usize = 11 * 1024 * 1024;
pub const MAX_TEXT: usize = 64 * 1024;
const PAGE_MAX_TEXTS: usize = 2000;

mod operations;
mod tools;
pub use tools::Tool;

#[derive(Debug)]
pub enum Output {
    Data(Value),
    Audio(tts::Speech),
    Png(Vec<u8>),
}

/// Only the transport that launched the tool can grant write access.
/// Request arguments can tighten the policy but cannot widen it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Access {
    pub local_only: bool,
    pub allow_collection: bool,
}

impl Access {
    pub const LOCAL: Self = Self {
        local_only: true,
        allow_collection: false,
    };
}

/// Credentials captured on the application thread. HTTP workers use this snapshot
/// directly so they never trigger Keychain UI work on a background thread.
#[derive(Clone)]
pub(crate) struct HttpCredentials {
    // One flag per live listener policy, shared by all its workers. Replacing
    // the policy also stops subsequent calls in a running multi-step request.
    cancel: Arc<AtomicBool>,
    access: CredentialAccess,
    issues: CredentialIssues,
    model: ModelConfig,
    api_key: String,
    services: Vec<ribotran_core::ServiceEntry>,
    secrets: ServiceSecrets,
}

impl HttpCredentials {
    pub(crate) fn new(
        access: CredentialAccess,
        issues: &CredentialIssues,
        settings: &Settings,
        api_key: &str,
        secrets: &ServiceSecrets,
    ) -> Self {
        Self {
            cancel: Arc::default(),
            access,
            issues: issues.clone(),
            model: settings.model.clone(),
            api_key: api_key.to_owned(),
            services: settings.services.clone(),
            secrets: secrets.clone(),
        }
    }

    pub(crate) fn revoke(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub(crate) fn ensure_current(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            return Err("开放服务设置已更改，请重新发起请求。".into());
        }
        Ok(())
    }

    pub(crate) fn model_key<'a>(&'a self, settings: &Settings) -> Result<&'a str, String> {
        self.ensure_current()?;
        let model = &settings.model;
        if model.resolved_auth() == ModelAuthentication::None || !model.is_complete(true) {
            return Ok("");
        }
        if self.model != *model
            || self
                .issues
                .pending_for(self.access, ServiceKind::Translate, MODEL_SERVICE)
        {
            return Err(crate::state::CREDENTIAL_WAIT.to_string());
        }
        if self.issues.model.is_some() {
            return Err("无法读取当前模型密钥，请在 RiboTran 中重试授权。".into());
        }
        if self.api_key.is_empty() && model.requires_api_key() {
            return Err("请在 RiboTran 设置中填写当前模型的 API Key。".into());
        }
        Ok(&self.api_key)
    }

    pub(crate) fn secrets_for(
        &self,
        settings: &Settings,
        kind: ServiceKind,
        id: &str,
    ) -> Result<ServiceSecrets, String> {
        self.ensure_current()?;
        if !service_uses_secrets(settings, kind, id) {
            return Ok(ServiceSecrets::new());
        }
        if self.services != settings.services || self.issues.pending_for(self.access, kind, id) {
            return Err(crate::state::CREDENTIAL_WAIT.into());
        }
        if self.issues.for_service(kind, id).is_some() {
            return Err("无法读取服务密钥，请在 RiboTran 中重试授权。".into());
        }
        Ok(self
            .secrets
            .iter()
            .filter(|((secret_kind, secret_id, _), _)| *secret_kind == kind && secret_id == id)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect())
    }
}

// Only an HTTP request can carry cached credentials. MCP passes a per-call
// cancellation flag through the same stages, including comparison workers.
#[derive(Clone, Copy)]
enum Context<'a> {
    Http(&'a HttpCredentials),
    Mcp(&'a Arc<AtomicBool>),
}

impl Context<'_> {
    fn ensure_current(self) -> Result<(), String> {
        match self {
            Context::Http(http) => http.ensure_current(),
            Context::Mcp(token) if token.load(Ordering::Acquire) => Err("请求已停止。".into()),
            Context::Mcp(_) => Ok(()),
        }
    }
}

fn operation_cancel(context: Option<Context<'_>>) -> Arc<AtomicBool> {
    match context {
        Some(Context::Mcp(token)) => token.clone(),
        Some(Context::Http(http)) => http.cancel.clone(),
        None => Arc::default(),
    }
}

type ImageSource<'a> = &'a dyn Fn() -> Result<Vec<u8>, String>;

impl Tool {
    fn settings(self) -> Result<Settings, String> {
        if self == Self::Card {
            // Drawing is independent of user preferences. Keep disk I/O off the UI thread.
            return Ok(Settings::default());
        }
        Store::new()
            .load()
            .map_err(|_| "无法读取 RiboTran 设置。".into())
    }

    pub fn call(self, args: Value, access: Access) -> Result<Output, String> {
        self.run(self.settings()?, args, access, None)
    }

    pub(crate) fn call_mcp(
        self,
        args: Value,
        access: Access,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Output, String> {
        self.run_with_credentials(
            self.settings()?,
            args,
            access,
            None,
            Some(Context::Mcp(cancel)),
        )
    }

    #[cfg(target_os = "macos")]
    pub fn http(self, args: Value) -> Result<Output, String> {
        self.http_with_credentials(args, None)
    }

    pub(crate) fn http_with_credentials(
        self,
        args: Value,
        credentials: Option<&HttpCredentials>,
    ) -> Result<Output, String> {
        let settings = self.settings()?;
        let access = Access {
            local_only: false,
            allow_collection: settings.http_collection,
        };
        self.run_with_credentials(settings, args, access, None, credentials.map(Context::Http))
    }

    /// Test the same saved defaults as an agent. Use built-in inputs, a stable
    /// settings + credential snapshot and never grant a write capability.
    pub(crate) fn verify_default(
        self,
        mut settings: Settings,
        credentials: &HttpCredentials,
        allow_remote: bool,
    ) -> Result<String, String> {
        if !matches!(
            self,
            Self::Translate | Self::Lookup | Self::Action | Self::Rewrite | Self::Ocr | Self::Tts
        ) {
            return Err("请选择一项只读服务。".into());
        }
        // Test the configured engine, even if the sample is a saved local term.
        settings.glossary.clear();
        settings.english_spelling = Default::default();
        let mut args = self.local_example(&settings);
        let fields = args.as_object_mut().expect("examples are objects");
        fields.remove("service");
        fields.remove("local_only");
        let access = Access {
            local_only: !allow_remote,
            allow_collection: false,
        };
        match self.run_with_credentials(
            settings,
            args,
            access,
            None,
            Some(Context::Http(credentials)),
        )? {
            Output::Data(data) => data
                .as_str()
                .or_else(|| data["text"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .ok_or_else(|| "服务返回空结果，请检查设置。".into()),
            Output::Audio(voice) if !voice.audio.is_empty() => Ok(format!(
                "已生成 {:.1} KB 的示例音频",
                voice.audio.len() as f32 / 1024.
            )),
            _ => Err("服务返回的内容无法使用，请检查设置。".into()),
        }
    }

    /// Validate both service selections before reading a file or opening a screenshot picker.
    /// The native OCR engine also supports formats beyond the wire protocol.
    pub(crate) fn call_with_image(
        self,
        args: Value,
        credentials: Option<&HttpCredentials>,
        read: ImageSource<'_>,
    ) -> Result<Output, String> {
        self.run_with_credentials(
            self.settings()?,
            args,
            Access::default(),
            Some(read),
            credentials.map(Context::Http),
        )
    }

    fn run(
        self,
        settings: Settings,
        args: Value,
        access: Access,
        image: Option<ImageSource<'_>>,
    ) -> Result<Output, String> {
        self.run_with_credentials(settings, args, access, image, None)
    }

    fn run_with_credentials(
        self,
        mut settings: Settings,
        args: Value,
        access: Access,
        image: Option<ImageSource<'_>>,
        credentials: Option<Context<'_>>,
    ) -> Result<Output, String> {
        if let Some(credentials) = credentials {
            credentials.ensure_current()?;
        }
        let fields = args.as_object().ok_or("请传入 JSON 对象。")?;
        if fields
            .keys()
            .any(|key| !self.fields().contains(&key.as_str()))
        {
            return Err(format!(
                "参数名无效。{}支持的参数为 {}。",
                self.label(),
                self.fields().join("、")
            ));
        }
        for (key, value) in fields {
            match key.as_str() {
                "texts" | "services" if value.is_array() => (),
                "local_only" | "check" | "save" | "bilingual" if value.is_boolean() => (),
                "local_only" | "check" | "save" | "bilingual" | "texts" | "services" => {
                    return Err(format!("{key} 格式无效。"));
                }
                "instruction" if value.as_str().is_some_and(|s| s.chars().count() > 2000) => {
                    return Err("改写要求最多 2000 个字符。".into());
                }
                "result" | "draft" | "source"
                    if value
                        .as_str()
                        .is_some_and(|s| s.chars().count() > self.text_limit()) =>
                {
                    return Err(format!("{key} 过长。"));
                }
                _ if value.as_str().is_some_and(|s| !s.trim().is_empty()) => (),
                _ => return Err(format!("{key} 应为非空字符串。")),
            }
        }
        let field = |name: &str| args[name].as_str().map(str::trim);
        let local_only = settings.local_only || access.local_only || args["local_only"] == true;
        let service = field("service");
        let text = || {
            let text = field("text").ok_or("text 不能为空")?;
            if text.chars().count() > self.text_limit() {
                return Err(format!(
                    "每次最多处理 {} 个字符，请分段请求。",
                    self.text_limit()
                ));
            }
            Ok::<_, String>(text)
        };
        match self {
            Self::Services => {
                let mut data = catalog(&settings, local_only, args["check"] == true);
                let can_write = access.allow_collection && !local_only;
                data["can_collect"] = json!(can_write);
                if can_write && !settings.collection_service.is_empty() {
                    data["collection"] = json!(settings.collection_service);
                }
                Ok(Output::Data(data))
            }
            Self::Detect => Ok(Output::Data(operations::detect(&settings, text()?))),
            Self::Lookup => operations::lookup(
                &mut settings,
                text()?,
                field("to"),
                service,
                local_only,
                credentials,
            )
            .map(Output::Data),
            Self::Compare => operations::compare(
                &settings,
                text()?,
                &args["services"],
                field("from"),
                field("to"),
                local_only,
                credentials,
            )
            .map(Output::Data),
            Self::Action | Self::Explain | Self::Reply | Self::Rewrite => {
                operations::write(self, settings, text()?, &args, local_only, credentials)
                    .map(Output::Data)
            }
            Self::Card => operations::card(text()?, field("result").ok_or("请提供 result 译文。")?)
                .map(Output::Png),
            Self::Collect => {
                if local_only || !access.allow_collection || args["save"] != true {
                    return Err("生词本写入需要单独授权，并明确传入 save=true。".into());
                }
                operations::collect(
                    &settings,
                    text()?,
                    field("result").ok_or("请提供 result 译文。")?,
                    credentials,
                )
                .map(Output::Data)
            }
            Self::Translate | Self::Batch | Self::Document => {
                // Check explicitly named services even for an exact local match.
                // Defer the default until at least one passage needs an engine.
                settings.local_only = local_only;
                if service.is_some() || settings.glossary.is_empty() {
                    select(&mut settings, ServiceKind::Translate, service, local_only)?;
                }
                if self == Self::Document {
                    return operations::document(&settings, &args, credentials).map(Output::Data);
                }
                let data = if self == Self::Batch {
                    translate_many(&settings, &args["texts"], field("to"), credentials)?
                } else {
                    json!(translate_text_with_credentials(
                        &settings,
                        text()?,
                        field("from"),
                        field("to"),
                        credentials
                    )?)
                };
                Ok(Output::Data(data))
            }
            Self::Ocr | Self::OcrTranslate | Self::Qr => {
                let service = if self == Self::Qr {
                    Some("qrcode")
                } else {
                    service
                };
                select(&mut settings, ServiceKind::Recognize, service, local_only)?;
                let translate = self == Self::OcrTranslate;
                if translate {
                    select(
                        &mut settings,
                        ServiceKind::Translate,
                        field("translate_service"),
                        local_only,
                    )?;
                    if let Some(target) = field("to") {
                        target_language(target)?;
                    }
                }
                let image = match image {
                    Some(read) => read()?,
                    None => decode_image(field("image_base64").ok_or("请提供 image_base64。")?)?,
                };
                // The picker may stay open while the user changes the processing
                // policy or stops HTTP. Discard the bytes before initializing OCR.
                if let Some(credentials) = credentials {
                    credentials.ensure_current()?;
                }
                let data = ocr(&settings, &image, translate, field("to"), credentials)?;
                Ok(Output::Data(json!(data)))
            }
            Self::Tts => {
                select(&mut settings, ServiceKind::Tts, service, local_only)?;
                synthesize(&settings, text()?, field("lang"), credentials).map(Output::Audio)
            }
        }
    }
}

pub(crate) fn is_local(settings: &Settings, kind: ServiceKind, id: &str) -> bool {
    if kind == ServiceKind::Translate && id == MODEL_SERVICE {
        // A complete custom model configuration may proxy a remote provider, even on localhost.
        return !settings.is_model_service_complete(true) && crate::local_ai::available();
    }
    service::definition(kind, id).is_some_and(|def| def.is_local())
}

fn selected(settings: &Settings, kind: ServiceKind) -> &str {
    match kind {
        ServiceKind::Translate => &settings.translate_service,
        ServiceKind::Recognize => &settings.recognize_service,
        ServiceKind::Tts => &settings.tts_service,
        ServiceKind::Collection => &settings.collection_service,
    }
}

fn selectable(settings: &Settings, kind: ServiceKind, id: &str) -> bool {
    (kind == ServiceKind::Translate && id == MODEL_SERVICE)
        || service::definition(kind, id).is_some_and(|def| {
            def.is_local()
                || id == selected(settings, kind)
                || (kind == ServiceKind::Translate && id == settings.dictionary_service)
                || settings
                    .services
                    .iter()
                    .any(|e| e.kind == kind && e.id == id)
        })
}

fn validate_service(
    settings: &Settings,
    kind: ServiceKind,
    id: &str,
    local_only: bool,
) -> Result<(), String> {
    if !selectable(settings, kind, id) {
        return Err(format!("请从 services 列表选择{}服务。", kind.title()));
    }
    if kind == ServiceKind::Translate
        && id == MODEL_SERVICE
        && !settings.is_model_service_complete(true)
        && !crate::local_ai::available()
    {
        return Err("请在 RiboTran「开放服务 → 我的服务」选择翻译服务。".into());
    }
    if local_only && !is_local(settings, kind, id) {
        return Err(format!("仅限本机处理，请指定本机{}服务。", kind.title()));
    }
    Ok(())
}

fn validate_translator(settings: &Settings) -> Result<(), String> {
    validate_service(
        settings,
        ServiceKind::Translate,
        &settings.translate_service,
        settings.local_only,
    )
}

fn select(
    settings: &mut Settings,
    kind: ServiceKind,
    id: Option<&str>,
    local_only: bool,
) -> Result<(), String> {
    let id = id.unwrap_or_else(|| selected(settings, kind));
    validate_service(settings, kind, id, local_only)?;
    let id = id.to_owned();
    match kind {
        ServiceKind::Translate => settings.translate_service = id,
        ServiceKind::Recognize => settings.recognize_service = id,
        ServiceKind::Tts => settings.tts_service = id,
        ServiceKind::Collection => return Err("不支持生词本操作。".into()),
    }
    Ok(())
}

fn catalog(settings: &Settings, local_only: bool, check: bool) -> Value {
    let mut inventory = ribotran_core::local::Inventory::default();
    let mut list = |kind| {
        let ids = service::definitions(kind).iter().map(|def| def.id);
        let model = (kind == ServiceKind::Translate).then_some(MODEL_SERVICE);
        let mut items = Vec::new();
        for id in model.into_iter().chain(ids) {
            if !selectable(settings, kind, id) {
                continue;
            }
            let local = is_local(settings, kind, id);
            if local_only && !local {
                continue;
            }
            if id == MODEL_SERVICE && !local && !settings.is_model_service_complete(true) {
                continue;
            }
            let mut item = json!({
                "id":id, "name":settings.service_label(kind,id), "local":local,
                "default":selected(settings, kind) == id
            });
            if let Some(def) = service::definition(kind, id) {
                item["note"] = json!(def.note);
                if let Some(model) = def.ollama_model() {
                    item["runtime"] = json!("Ollama");
                    item["model"] = json!(model);
                } else if id == "kokoro" {
                    item["runtime"] = json!("Kokoro-FastAPI");
                } else if id == "rapid" {
                    item["model"] = json!("PP-OCRv6 Tiny");
                }
                if def.is_dictionary() {
                    item["lookup_default"] = json!(id == settings.dictionary_service);
                }
                if check && let Some(result) = inventory.model_status(def, settings) {
                    item["ready"] = json!(result.is_ok());
                    if let Err(message) = result {
                        item["message"] = json!(message);
                    }
                }
            } else if local && id == MODEL_SERVICE {
                item["runtime"] = json!("Apple Foundation Models");
                item["name"] = json!("系统 AI");
            }
            if check && local && item.get("ready").is_none() {
                item["ready"] = json!(true);
            }
            items.push(item);
        }
        items
    };
    let translate = list(ServiceKind::Translate);
    let dictionaries: Vec<_> = translate
        .iter()
        .filter_map(|item| item["id"].as_str().filter(|id| id.ends_with("dict")))
        .collect();
    let writing = operations::writing_catalog(settings, &translate, local_only, check);
    // Local-only clients can explain a blocked default without learning private IDs.
    let mut requires_remote = Vec::new();
    if local_only {
        for (name, kind, id) in [
            (
                "translate",
                ServiceKind::Translate,
                settings.translate_service.as_str(),
            ),
            (
                "lookup",
                ServiceKind::Translate,
                settings.dictionary_service.as_str(),
            ),
            (
                "ocr",
                ServiceKind::Recognize,
                settings.recognize_service.as_str(),
            ),
            ("tts", ServiceKind::Tts, settings.tts_service.as_str()),
        ] {
            if !is_local(settings, kind, id)
                && (id != MODEL_SERVICE || settings.is_model_service_complete(true))
            {
                requires_remote.push(name);
            }
        }
        for (name, assistant) in [("writing", false), ("assistant", true)] {
            if crate::writing::resolve(settings, true, assistant)
                == Some(ribotran_core::config::WritingService::Model)
            {
                requires_remote.push(name);
            }
        }
    }
    let lookup_default = dictionaries
        .iter()
        .copied()
        .find(|id| *id == settings.dictionary_service);
    json!({
        "api_version":1, "local_only":local_only,
        "translate":translate, "ocr":list(ServiceKind::Recognize),
        "tts":list(ServiceKind::Tts), "writing":writing, "dictionaries": dictionaries,
        "lookup_default":lookup_default,"requires_remote":requires_remote,
        "actions":operations::actions(settings), "document_formats":ribotran_core::document::EXTENSIONS
    })
}

fn decode_image(encoded: &str) -> Result<Vec<u8>, String> {
    let data = encoded
        .strip_prefix("data:image/png;base64,")
        .or_else(|| encoded.strip_prefix("data:image/jpeg;base64,"))
        .unwrap_or(encoded);
    if data.len() > MAX_IMAGE.div_ceil(3) * 4 {
        return Err("图片最大为 11 MiB。".into());
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| "图片 Base64 编码无效。")?;
    if bytes.len() > MAX_IMAGE {
        return Err("图片最大为 11 MiB。".into());
    }
    let reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|_| "无法读取图片。")?;
    if !matches!(
        reader.format(),
        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
    ) {
        return Err("请提供 PNG 或 JPEG 图片。".into());
    }
    let (width, height) = reader.into_dimensions().map_err(|_| "图片格式无效。")?;
    if width == 0
        || height == 0
        || width.max(height) > 16384
        || u64::from(width) * u64::from(height) > 24_000_000
    {
        return Err("图片尺寸无效，请将长边限制在 16,384 像素以内，总计最多 2400 万像素。".into());
    }
    Ok(bytes)
}

pub fn recognize_image(
    settings: &Settings,
    secrets: &ServiceSecrets,
    image: &[u8],
    target: Option<&str>,
    cancel: &AtomicBool,
) -> Result<RecognizeResult, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("识别已停止。".into());
    }
    let def = service::definition(ServiceKind::Recognize, &settings.recognize_service)
        .ok_or("请在设置中选择识别服务。")?;
    if !settings.permits_service(ServiceKind::Recognize, def.id) {
        return Err("仅限本机处理，请选择本机识别服务。".into());
    }
    let mut entry = settings.service_entry(ServiceKind::Recognize, def.id);
    let lang = Lang::from_name(&settings.request_languages().0).unwrap_or(Lang::ZhCn);
    let target = target.map(target_language).transpose()?;
    if let Some(target) = target
        && matches!(def.id, "baidu_img" | "tencent_img")
    {
        let provider = def.id.trim_end_matches("_img");
        let code =
            language::service_code(provider, target).ok_or("图片翻译服务不支持该目标语言。")?;
        entry.options.insert("to".into(), code.into());
    }
    let result = recognize::recognize_with_cancel(
        def,
        &entry,
        secrets,
        image,
        lang,
        target.unwrap_or(Lang::ZhCn),
        cancel,
    )
    .map_err(|err| err.explanation())?;
    if cancel.load(Ordering::Acquire) {
        return Err("识别已停止。".into());
    }
    let mut result = match result {
        Some(result) => result,
        None => RecognizeResult {
            text: crate::platform::ocr::recognize_bytes_with_cancel(image, cancel)
                .map_err(|err| err.to_string())?,
            source: None,
        },
    };
    if def.is_local() && def.id != "qrcode" {
        result.text = terminology::normalize_ocr(&result.text);
    }
    Ok(result)
}

fn ocr(
    settings: &Settings,
    image: &[u8],
    translate: bool,
    to: Option<&str>,
    credentials: Option<Context<'_>>,
) -> Result<String, String> {
    let secrets = service_secrets(
        settings,
        ServiceKind::Recognize,
        &settings.recognize_service,
        credentials,
    )?;
    let result = recognize_image(
        settings,
        &secrets,
        image,
        to,
        &operation_cancel(credentials),
    )?;
    if let Some(credentials) = credentials {
        credentials.ensure_current()?;
    }
    if settings.recognize_service == "qrcode" && !translate && !result.text.is_empty() {
        return Ok(result.text);
    }
    match ocr_answer(&result.text, result.source.as_deref(), translate) {
        OcrAnswer::Empty => Err("图片里没有识别到文字。".into()),
        OcrAnswer::Ready(answer) => Ok(answer),
        OcrAnswer::NeedsTranslation(source) => {
            translate_text_with_credentials(settings, &source, None, to, credentials)
        }
    }
}

fn synthesize(
    settings: &Settings,
    text: &str,
    lang: Option<&str>,
    credentials: Option<Context<'_>>,
) -> Result<tts::Speech, String> {
    let def = service::definition(ServiceKind::Tts, &settings.tts_service)
        .ok_or("请在设置中选择朗读服务。")?;
    let entry = settings.service_entry(ServiceKind::Tts, def.id);
    let language = match lang {
        Some(name) if Lang::from_name(name).is_none() => return Err("朗读语言无效。".into()),
        Some(name) if Lang::from_name(name) != Some(Lang::Auto) => name.to_owned(),
        _ => tts::speech_language(text, &settings.my_language, &settings.foreign_language),
    };
    let secrets = service_secrets(settings, ServiceKind::Tts, def.id, credentials)?;
    let cancel = operation_cancel(credentials);
    let audio = tts::synthesize_with_cancel(def, &entry, &secrets, text, &language, &cancel)
        .map_err(|e| e.explanation())?;
    if let Some(credentials) = credentials {
        credentials.ensure_current()?;
    }
    if let Some(audio) = audio {
        return Ok(audio);
    }
    let dir = tempfile::tempdir().map_err(|_| "无法创建临时音频目录。")?;
    let path = dir.path().join("speech.wav");
    crate::platform::speech::render_wav_with_cancel(
        text,
        &tts::voice_tag(&language),
        &path,
        &cancel,
    )?;
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 32 * 1024 * 1024) {
        return Err("音频过长，请分段朗读。".into());
    }
    tts::Speech::wav(std::fs::read(path).map_err(|_| "无法读取朗读音频。")?)
        .map_err(|err| err.explanation())
}

fn target_language(name: &str) -> Result<Lang, String> {
    Lang::from_name(name)
        .filter(|lang| *lang != Lang::Auto)
        .ok_or_else(|| "这个服务不支持目标语言".into())
}

pub(crate) fn service_uses_secrets(settings: &Settings, kind: ServiceKind, id: &str) -> bool {
    service::definition(kind, id).is_some_and(|def| {
        def.fields.iter().any(|field| field.secret)
            && !(id == "deepl"
                && settings.service_entry(kind, id).option(def, "type").trim() == "deeplx")
    })
}

pub(crate) fn request_cancel(credentials: Option<&HttpCredentials>) -> Arc<AtomicBool> {
    operation_cancel(credentials.map(Context::Http))
}

fn service_secrets(
    settings: &Settings,
    kind: ServiceKind,
    id: &str,
    credentials: Option<Context<'_>>,
) -> Result<ServiceSecrets, String> {
    if let Some(context) = credentials {
        context.ensure_current()?;
    }
    if let Some(Context::Http(credentials)) = credentials {
        return credentials.secrets_for(settings, kind, id);
    }
    if !service_uses_secrets(settings, kind, id) {
        return Ok(ServiceSecrets::new());
    }
    keychain::secrets_for(kind, id).map_err(|error| error.guidance())
}

fn model_key(settings: &Settings, credentials: Option<Context<'_>>) -> Result<String, String> {
    if let Some(context) = credentials {
        context.ensure_current()?;
    }
    if let Some(Context::Http(credentials)) = credentials {
        return credentials.model_key(settings).map(str::to_owned);
    }
    if !settings.is_model_service_complete(true) {
        return Ok(String::new());
    }
    let key = keychain::load_model_key(&settings.model)
        .map_err(|error| error.guidance())?
        .unwrap_or_default();
    if key.is_empty() && settings.model.requires_api_key() {
        return Err("请在 RiboTran 设置中填写当前模型的 API Key。".into());
    }
    Ok(key)
}

/// Translate many short passages for a browser extension. The target follows the usual
/// pair unless the caller names one: a page in the user's own language goes to the foreign
/// language, anything else comes back into the user's.
fn translate_many(
    settings: &Settings,
    values: &Value,
    to: Option<&str>,
    credentials: Option<Context<'_>>,
) -> Result<Value, String> {
    let texts = values
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or("texts 不能为空")?;
    if texts.len() > PAGE_MAX_TEXTS {
        return Err(format!("一次最多翻译 {PAGE_MAX_TEXTS} 段，请分批请求"));
    }
    let texts = texts
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .ok_or("texts 中的每一段都应为文本")?;
    translate_passages(settings, texts, to, credentials).map(|(_, output)| json!(output))
}

/// Choose one direction for a document or web batch from its opening prose.
/// Literal URLs and code should not outweigh the first readable paragraphs.
pub(crate) fn passages_target(settings: &Settings, texts: &[String]) -> String {
    let (my_language, foreign_language) = settings.request_languages();
    let sample = texts
        .iter()
        .filter(|text| !text.trim().is_empty() && !terminology::is_literal(text))
        .take(8)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    if language::is_my_language(&sample, &my_language) {
        foreign_language
    } else {
        my_language
    }
}

fn translate_passages(
    settings: &Settings,
    texts: Vec<String>,
    to: Option<&str>,
    credentials: Option<Context<'_>>,
) -> Result<(String, Vec<String>), String> {
    if texts.len() > PAGE_MAX_TEXTS {
        return Err(format!("一次最多翻译 {PAGE_MAX_TEXTS} 段，请分批请求"));
    }
    if texts.iter().any(|text| text.chars().count() > MAX_TEXT) {
        return Err(format!("每段最多 {MAX_TEXT} 个字符。"));
    }
    let target = to
        .map(str::to_owned)
        .unwrap_or_else(|| passages_target(settings, &texts));

    target_language(&target)?;
    let mut output = texts;
    let mut places = Vec::new();
    let mut pending = Vec::new();
    for (index, text) in output.iter().enumerate() {
        if !text.trim().is_empty() && !terminology::is_literal(text) {
            places.push(index);
            pending.push(text.clone());
        }
    }
    if pending.is_empty() {
        return Ok((target, output));
    }

    let cancel = operation_cancel(credentials);
    if let Some(credentials) = credentials {
        credentials.ensure_current()?;
    }
    crate::glossary::translate_with_terms(
        &pending,
        settings,
        &target,
        |texts, receive| {
            use ribotran_core::batch::BatchError;
            validate_translator(settings).map_err(BatchError::Message)?;
            let (api_key, secrets) = if settings.translate_service == MODEL_SERVICE {
                (
                    model_key(settings, credentials).map_err(BatchError::Message)?,
                    ServiceSecrets::new(),
                )
            } else {
                (
                    String::new(),
                    service_secrets(
                        settings,
                        ServiceKind::Translate,
                        &settings.translate_service,
                        credentials,
                    )
                    .map_err(BatchError::Message)?,
                )
            };
            let request = BatchRequest {
                settings,
                api_key: &api_key,
                secrets: &secrets,
                target: &target,
                cancel: &cancel,
            };
            crate::local_ai::translate_batch(texts, &request, receive)
        },
        &mut |start, values| {
            for (offset, value) in values.into_iter().enumerate() {
                if let Some(&place) = places.get(start + offset)
                    && let Some(slot) = output.get_mut(place)
                {
                    *slot = value;
                }
            }
        },
    )
    .map_err(|e| e.to_string())?;
    Ok((target, output))
}

/// What a screenshot already answers. `Ready` means no further request is needed: either
/// the service translated the picture itself, or no translation was asked for.
#[derive(Debug, PartialEq, Eq)]
enum OcrAnswer {
    Empty,
    Ready(String),
    NeedsTranslation(String),
}

/// `read` is set only by a service that translated the picture, and may be empty when that
/// service reported no source text. An empty `read` still means the answer is a translation.
fn ocr_answer(text: &str, read: Option<&str>, translate: bool) -> OcrAnswer {
    let text = text.trim();
    let shown = read.map(str::trim).filter(|read| !read.is_empty());
    if shown.is_none() && text.is_empty() {
        return OcrAnswer::Empty;
    }
    if read.is_some() && translate {
        // The picture was already translated; translating the text again would cost a
        // second request and could change the answer.
        return OcrAnswer::Ready(text.to_string());
    }
    if !translate {
        return OcrAnswer::Ready(shown.unwrap_or(text).to_string());
    }
    OcrAnswer::NeedsTranslation(text.to_string())
}

pub(crate) fn translate_text(
    settings: &Settings,
    text: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<String, String> {
    translate_text_with_credentials(settings, text, from, to, None)
}

fn translate_text_with_credentials(
    settings: &Settings,
    text: &str,
    from: Option<&str>,
    to: Option<&str>,
    credentials: Option<Context<'_>>,
) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("text 不能为空".to_string());
    }
    let (my_language, foreign_language) = settings.request_languages();
    let source = from
        .map(|name| Lang::from_name(name).ok_or_else(|| "这个服务不支持源语言".to_string()))
        .transpose()?
        .filter(|lang| *lang != Lang::Auto)
        .or_else(|| language::detect_lang(text));
    let target_name = to.unwrap_or_else(|| {
        if language::matches_my_language(text, source, &my_language) {
            &foreign_language
        } else {
            &my_language
        }
    });
    let target = target_language(target_name)?;
    let source = source.unwrap_or(if target == Lang::ZhCn {
        Lang::En
    } else {
        Lang::ZhCn
    });

    let plan = Matcher::new(&settings.glossary, target).prepare(text);
    if let Some(value) = plan.as_ref().and_then(|p| p.local()) {
        return Ok(value);
    }
    validate_translator(settings)?;
    let input = plan.as_ref().map_or(text, |p| p.masked.as_str());
    let answer = if settings.translate_service == MODEL_SERVICE {
        let pair = model_language_pair(source, to, &my_language, &foreign_language);
        model_translate(settings, input, target_name, pair, credentials)?
    } else {
        service_translate(settings, input, source, target, credentials)?
    };
    let answer = settings
        .english_spelling
        .for_target(Some(target))
        .apply(answer);
    match plan {
        Some(terms) => terms.restore(&answer),
        None => Ok(answer),
    }
}

fn service_translate(
    settings: &Settings,
    text: &str,
    source: Lang,
    target: Lang,
    credentials: Option<Context<'_>>,
) -> Result<String, String> {
    let definition = settings
        .translate_service_definition()
        .ok_or_else(|| "没有配置翻译服务".to_string())?;
    if definition.kind != ServiceKind::Translate {
        return Err("配置的翻译服务不可用".to_string());
    }
    let entry = settings.service_entry(ServiceKind::Translate, definition.id);
    let secrets = service_secrets(settings, ServiceKind::Translate, definition.id, credentials)?;
    let result = translate::translate_with_cancel(
        definition,
        &entry,
        &secrets,
        text,
        source,
        target,
        settings.custom_translation_prompt(),
        &operation_cancel(credentials),
    )
    .map_err(|error| error.explanation())?;
    if let Some(image) = result.image {
        return Ok(image);
    }
    if result.text.trim().is_empty() {
        return Err("服务没有返回译文".to_string());
    }
    Ok(result.text)
}

/// The language pair the model is asked to translate between, so that an explicit `to`
/// means what it does for an external service.
fn model_language_pair(
    source: Lang,
    to: Option<&str>,
    my_language: &str,
    foreign_language: &str,
) -> (String, String) {
    let target_is_mine = to
        .and_then(Lang::from_name)
        .zip(Lang::from_name(my_language))
        .is_some_and(|(target, mine)| target == mine);
    match to {
        Some(_) if target_is_mine => (my_language.to_string(), foreign_language.to_string()),
        Some(target) => (source.code().to_string(), target.to_string()),
        None => (my_language.to_string(), foreign_language.to_string()),
    }
}

fn model_translate(
    settings: &Settings,
    text: &str,
    target: &str,
    (my, foreign): (String, String),
    credentials: Option<Context<'_>>,
) -> Result<String, String> {
    let api_key = model_key(settings, credentials)?;
    if crate::local_ai::use_local_model(settings, &api_key) {
        return crate::local_ai::translate(
            text,
            target,
            &settings.prompt_for(TRANSLATE_ID),
            &operation_cancel(credentials),
            |_| {},
        );
    }
    let request = ProcessingRequest::panel(text.to_string(), TRANSLATE_ID.to_string(), my, foreign);
    let cancel = operation_cancel(credentials);
    let mut reply = String::new();
    provider::send_recovering_length(&request, settings, &api_key, &cancel, &mut |delta| {
        reply.push_str(delta)
    })
    .map_err(|error| error.explanation())?;
    let reply = reply.trim().to_string();
    if reply.is_empty() {
        return Err("模型没有返回译文".to_string());
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ribotran_core::ServiceEntry;

    #[test]
    fn cancelled_mcp_calls_stop_before_starting_the_next_stage() {
        let flag = Arc::new(AtomicBool::new(true));
        let context = Some(Context::Mcp(&flag));
        let settings = Settings::default();
        assert!(Arc::ptr_eq(&flag, &operation_cancel(context)));
        assert!(model_key(&settings, context).is_err());
        assert!(service_secrets(&settings, ServiceKind::Recognize, "rapid", context).is_err());
        assert!(
            Tool::Detect
                .run_with_credentials(
                    settings,
                    json!({"text":"hello"}),
                    Access::LOCAL,
                    None,
                    context
                )
                .is_err()
        );
        assert!(!operation_cancel(None).load(Ordering::Acquire));
    }

    #[test]
    fn switching_policy_while_picking_a_screenshot_discards_it_before_ocr() {
        for tool in [Tool::Ocr, Tool::OcrTranslate] {
            let settings = Settings {
                recognize_service: "system".into(),
                translate_service: "ecdict".into(),
                ..Settings::default()
            };
            let credentials = HttpCredentials::new(
                CredentialAccess::Ready,
                &CredentialIssues::default(),
                &settings,
                "",
                &ServiceSecrets::new(),
            );
            let result = tool.run_with_credentials(
                settings,
                json!({}),
                Access::default(),
                Some(&|| {
                    credentials.revoke();
                    Ok(b"discard this selection".to_vec())
                }),
                Some(Context::Http(&credentials)),
            );
            assert!(credentials.ensure_current().is_err());
            assert_eq!(result.err(), credentials.ensure_current().err());
        }
    }

    #[test]
    fn policy_cancellation_reaches_image_speech_and_lookup_routes() {
        let mut settings = Settings {
            recognize_service: "qrcode".into(),
            tts_service: "lingva".into(),
            translate_service: "ecdict".into(),
            ..Settings::default()
        };
        let secrets = ServiceSecrets::new();
        let credentials = HttpCredentials::new(
            CredentialAccess::Ready,
            &CredentialIssues::default(),
            &settings,
            "",
            &secrets,
        );
        let current = Some(Context::Http(&credentials));
        let cancel = request_cancel(Some(&credentials));
        assert!(Arc::ptr_eq(&cancel, &operation_cancel(current)));
        assert!(!cancel.load(Ordering::Acquire));
        credentials.revoke();
        assert!(cancel.load(Ordering::Acquire));
        assert!(
            recognize_image(&settings, &secrets, b"image", None, &cancel)
                .is_err_and(|message| message.contains("已停止"))
        );
        let changed = |message: String| message.contains("已更改");
        assert!(ocr(&settings, b"image", true, Some("zh"), current).is_err_and(changed));
        assert!(synthesize(&settings, "hello", Some("en"), current).is_err_and(changed));
        assert!(
            service_translate(&settings, "hello", Lang::En, Lang::ZhCn, current)
                .is_err_and(changed)
        );
        assert!(
            operations::lookup(&mut settings, "hello", None, Some("ecdict"), true, current)
                .is_err_and(changed)
        );
    }

    #[test]
    fn local_terms_cover_auto_source_batches_and_rich_documents_before_service_checks() {
        let mut settings = configured();
        settings.glossary = ribotran_core::glossary::parse("CloudLark = 云雀", "zh").unwrap();
        for (global, access) in [(false, Access::LOCAL), (true, Access::default())] {
            settings.local_only = global;
            let run = |tool: Tool, args: Value| tool.run(settings.clone(), args, access, None);
            let data = |tool, args| match run(tool, args).unwrap() {
                Output::Data(data) => data,
                _ => panic!("expected data"),
            };
            assert_eq!(
                data(
                    Tool::Translate,
                    json!({"text":"CloudLark","from":"auto","to":"zh"})
                ),
                "云雀"
            );
            assert_eq!(
                data(
                    Tool::Batch,
                    json!({"texts":["CloudLark","","CloudLark!"],"to":"zh"})
                ),
                json!(["云雀", "", "云雀!"])
            );
            let doc = data(
                Tool::Document,
                json!({"format":"md","content":"# CloudLark\n","to":"zh"}),
            );
            assert_eq!(doc["content"], "# 云雀\n");
            for (tool, args) in [
                (
                    Tool::Batch,
                    json!({"texts":["CloudLark","I need CloudLark"],"to":"zh"}),
                ),
                (
                    Tool::Batch,
                    json!({"texts":["CloudLark"],"service":"google","to":"zh"}),
                ),
                (
                    Tool::Document,
                    json!({"format":"md","content":"# CloudLark\n\nGood morning","to":"zh"}),
                ),
            ] {
                assert!(run(tool, args).unwrap_err().contains("仅限本机"));
            }
            assert!(
                run(
                    Tool::Translate,
                    json!({"text":"CloudLark","from":"unknown","to":"zh"})
                )
                .unwrap_err()
                .contains("源语言")
            );
        }
    }

    #[test]
    fn local_terminology_has_precedence_over_an_unavailable_default() {
        let mut s = configured();
        s.local_only = true;
        s.glossary = ribotran_core::glossary::parse("release = 发布批次", "zh").unwrap();
        let args = json!({"text":"release","to":"zh"});
        let Output::Data(value) = Tool::Translate
            .run(s.clone(), args.clone(), Access::LOCAL, None)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(value, "发布批次");
        let Output::Data(value) = Tool::Lookup
            .run(s.clone(), args, Access::LOCAL, None)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(value["service"], "glossary");
        assert_eq!(value["text"], "发布批次");
        for args in [
            json!({"text":"release","to":"zh","service":"google"}),
            json!({"text":"release","to":"ja"}),
            json!({"text":"release now","to":"zh"}),
        ] {
            assert!(
                Tool::Translate
                    .run(s.clone(), args, Access::LOCAL, None)
                    .is_err()
            );
        }
    }

    fn configured() -> Settings {
        let mut settings = Settings {
            translate_service: "google".into(),
            tts_service: "lingva".into(),
            ..Settings::default()
        };
        let mut entry = ServiceEntry::new(ServiceKind::Translate, "google");
        entry
            .options
            .insert("custom_url".into(), "https://private.test/token".into());
        settings.set_service_entry(entry);
        settings.model.endpoint = "http://127.0.0.1:9000/private".into();
        settings.model.model = "private".into();
        settings
    }

    fn local_data(tool: Tool, args: Value) -> Value {
        let mut settings = configured();
        settings.my_language = "简体中文".into();
        settings.foreign_language = "English".into();
        let Output::Data(value) = tool.run(settings, args, Access::LOCAL, None).unwrap() else {
            panic!("expected JSON")
        };
        value
    }

    #[test]
    fn profile_privacy_cannot_be_weakened_by_a_caller() {
        let mut settings = configured();
        settings.local_only = true;
        let access = Access {
            local_only: false,
            allow_collection: true,
        };
        for (tool, args) in [
            (
                Tool::Translate,
                json!({"text":"hi","service":"google","local_only":false}),
            ),
            (Tool::Batch, json!({"texts":["hi"],"service":"google"})),
            (Tool::Document, json!({"text":"hi","service":"model"})),
            (
                Tool::Compare,
                json!({"text":"hi","services":["google","model"]}),
            ),
            (Tool::Tts, json!({"text":"hi","service":"google"})),
            (Tool::Action, json!({"text":"hi","service":"model"})),
            (
                Tool::Collect,
                json!({"text":"hi","result":"你好","save":true}),
            ),
        ] {
            assert!(
                tool.run(settings.clone(), args, access, None).is_err(),
                "{tool:?}"
            );
        }
        let Output::Data(catalog) = Tool::Services
            .run(settings, json!({"local_only":false}), access, None)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(catalog["local_only"], true);
        assert_eq!(catalog["can_collect"], false);
    }

    #[test]
    fn local_detection_lookup_and_drafting_have_structured_results() {
        let result = local_data(
            Tool::Detect,
            json!({"text":"The quick brown fox jumps over the lazy dog."}),
        );
        assert_eq!(result["code"], "en");
        assert_eq!(result["target"], "zh_cn");
        let word = local_data(Tool::Lookup, json!({"text":" apple "}));
        assert_eq!(word["word"], "apple");
        assert_eq!(word["service"], "ecdict");
        assert!(word["text"].as_str().unwrap().contains("苹果"));
        assert!(word["definitions"].is_array() && word["pronunciations"].is_array());
        let draft = local_data(
            Tool::Reply,
            json!({"text":"details","to":"en","service":"qwen3-small"}),
        );
        assert_eq!(draft["text"], "Could you share a few more details?");
        assert_eq!(draft["service"], "preset");
    }

    #[test]
    fn reply_context_is_bounded_and_specific_to_replies() {
        let schema = Tool::Reply.schema();
        assert_eq!(
            schema["properties"]["source"]["maxLength"],
            Tool::Reply.text_limit()
        );
        for value in [
            json!(" "),
            json!(false),
            json!("信".repeat(Tool::Reply.text_limit() + 1)),
        ] {
            let args = json!({"text":"accept","to":"en","source":value});
            assert!(
                Tool::Reply
                    .run(Settings::default(), args, Access::LOCAL, None)
                    .is_err()
            );
        }
        let args = json!({"text":"test","source":"unrelated"});
        assert!(
            Tool::Rewrite
                .run(Settings::default(), args, Access::LOCAL, None)
                .is_err()
        );
    }

    #[test]
    fn preset_replies_need_no_installed_model_and_never_use_the_default_endpoint() {
        let settings = Settings {
            writing_service: ribotran_core::config::WritingService::Model,
            ..Default::default()
        };
        for name in ["accept", "details", "later", "decline"] {
            let Output::Data(draft) = Tool::Reply
                .run(
                    settings.clone(),
                    json!({"text":name,"to":"en"}),
                    Access::LOCAL,
                    None,
                )
                .unwrap()
            else {
                panic!("expected a draft")
            };
            assert_eq!(draft["service"], "preset");
            assert!(!draft["text"].as_str().unwrap().is_empty());
        }
        assert!(
            Tool::Reply
                .run(
                    settings,
                    json!({"text":"details","to":"en","service":"model"}),
                    Access::LOCAL,
                    None
                )
                .is_err()
        );
    }

    #[test]
    fn default_verification_uses_real_routes_and_never_writes() {
        let s = configured();
        let credentials = HttpCredentials::new(
            CredentialAccess::Ready,
            &CredentialIssues::default(),
            &s,
            "",
            &ServiceSecrets::new(),
        );
        let offline = Tool::Lookup
            .verify_default(s.clone(), &credentials, false)
            .unwrap();
        assert!(offline.contains("苹果"));
        for tool in [Tool::Translate, Tool::Tts, Tool::Action] {
            assert!(
                tool.verify_default(s.clone(), &credentials, false)
                    .unwrap_err()
                    .contains("仅限本机")
            );
        }
        assert!(
            Tool::Collect
                .verify_default(s, &credentials, true)
                .unwrap_err()
                .contains("只读")
        );
    }

    #[test]
    fn an_unconfigured_model_is_not_a_remote_provider() {
        let mut settings = Settings::default();
        if crate::local_ai::available() {
            return;
        }
        let public = catalog(&settings, false, false);
        assert!(
            public["translate"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["id"] != MODEL_SERVICE)
        );
        let local = catalog(&settings, true, false);
        assert_eq!(local["requires_remote"], json!([]));
        for local_only in [false, true] {
            let message =
                select(&mut settings, ServiceKind::Translate, None, local_only).unwrap_err();
            assert!(message.contains("我的服务"));
        }
    }

    #[test]
    fn local_catalog_distinguishes_blocked_defaults_from_uninstalled_models() {
        let mut s = configured();
        s.dictionary_service = "bing_dict".into();
        let all = catalog(&s, false, false);
        assert_eq!(all["lookup_default"], "bing_dict");
        assert!(
            all["translate"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["id"] == "google" && v["default"] == true)
        );
        let local = catalog(&s, true, false);
        assert_eq!(local["lookup_default"], Value::Null);
        assert!(!local.to_string().contains("bing_dict"));
        for id in ["translate", "lookup", "tts"] {
            assert!(
                local["requires_remote"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(id))
            );
        }
        let result = Tool::Lookup.run(s.clone(), json!({"text":"apple"}), Access::LOCAL, None);
        assert!(result.unwrap_err().contains("仅限本机"));
        let result = Tool::Lookup
            .run(
                s,
                json!({"text":"apple","service":"ecdict"}),
                Access::LOCAL,
                None,
            )
            .unwrap();
        assert!(matches!(result,Output::Data(d) if d["service"]=="ecdict"));
    }

    #[test]
    fn discovery_exposes_action_ids_and_labels_but_keeps_saved_prompts_private() {
        let mut settings = configured();
        settings.actions.push(ribotran_core::TextAction {
            id: "rewrite-one".into(),
            name: "Polish".into(),
            prompt: "private instructions".into(),
        });
        settings.collection_service = "anki".into();
        let Output::Data(listing) = Tool::Services
            .run(settings, json!({}), Access::LOCAL, None)
            .unwrap()
        else {
            panic!("expected catalog")
        };
        assert_eq!(listing["can_collect"], false);
        assert!(listing.get("collection").is_none());
        assert!(!listing.to_string().contains("private"));
        let actions = listing["actions"].as_array().unwrap();
        for id in ["improve", "proofread", "summarize", "email", "rewrite-one"] {
            assert!(
                actions
                    .iter()
                    .any(|v| v["id"] == id && v.get("prompt").is_none())
            );
        }
        assert!(
            listing["writing"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["local"] == true)
        );
        assert!(
            listing["dictionaries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == "ecdict")
        );
    }

    #[test]
    fn document_payloads_return_translated_content_and_preserve_markup_and_timestamps() {
        for (format, source, kept) in [
            ("md", "# apple\n\n~~~\nkeep\n~~~\n", "~~~\nkeep\n~~~"),
            (
                "srt",
                "7\r\n00:00:01,200 --> 00:00:02,500\r\napple\r\n",
                "7\r\n00:00:01,200 --> 00:00:02,500\r\n",
            ),
            (
                "vtt",
                "WEBVTT\n\n00:01.000 --> 00:02.000\napple\n",
                "WEBVTT\n\n00:01.000 --> 00:02.000\n",
            ),
        ] {
            let output = local_data(
                Tool::Document,
                json!({
                    "format":format, "content":STANDARD.encode(source), "encoding":"base64",
                    "service":"ecdict", "to":"zh"
                }),
            );
            let text = output["content"].as_str().unwrap();
            assert!(text.contains(kept) && text.contains("苹果"), "{text}");
            assert_eq!(output["encoding"], "utf8");
            assert_eq!(output["format"], format);
            assert_eq!(output["segments"], 1);
        }
    }

    #[test]
    fn every_service_in_a_composite_request_is_checked_before_work_starts() {
        for (tool, args) in [
            (
                Tool::Compare,
                json!({"text":"apple", "services":["qwen3", "google"]}),
            ),
            (
                Tool::Compare,
                json!({"text":"apple", "services":["ecdict", " ecdict"]}),
            ),
            (
                Tool::Compare,
                json!({"text":"apple", "services":["ecdict"]}),
            ),
            (
                Tool::Compare,
                json!({"text":"apple", "services":["ecdict", 1]}),
            ),
            (
                Tool::Action,
                json!({"text":"apple", "service":"model", "local_only":false}),
            ),
            (
                Tool::Action,
                json!({"text":"apple", "action":"unsaved", "service":"qwen3"}),
            ),
            (
                Tool::Explain,
                json!({"text":"apple", "selection":"pear", "service":"qwen3"}),
            ),
            (
                Tool::Rewrite,
                json!({"text":"apple", "style":"custom", "service":"qwen3"}),
            ),
            (
                Tool::Rewrite,
                json!({"text":"apple", "style":"formal", "instruction":"new", "service":"qwen3"}),
            ),
            (
                Tool::Reply,
                json!({"text":"details", "service":"model", "to":"en"}),
            ),
            (Tool::Lookup, json!({"text":"apple", "service":"google"})),
            (
                Tool::Lookup,
                json!({"text":"apple", "service":"ecdict", "to":"ja"}),
            ),
            (
                Tool::Document,
                json!({"format":"md", "content":"apple", "service":"google"}),
            ),
            (
                Tool::Document,
                json!({"format":"docx", "content":"!", "service":"ecdict"}),
            ),
            (
                Tool::Document,
                json!({"format":"md", "path":"file", "service":"ecdict"}),
            ),
            (Tool::Qr, json!({"url":"https://example.org"})),
            (Tool::Card, json!({"text":"source", "result":" "})),
        ] {
            assert!(
                tool.run(configured(), args.clone(), Access::LOCAL, None)
                    .is_err(),
                "{args}"
            );
        }
    }

    #[test]
    fn collection_requires_both_transport_permission_and_explicit_consent() {
        let granted = Access {
            local_only: false,
            allow_collection: true,
        };
        let args = json!({"text":"apple","result":"苹果","save":true});
        for access in [
            Access::LOCAL,
            Access::default(),
            Access {
                local_only: true,
                ..granted
            },
        ] {
            let err = Tool::Collect
                .run(configured(), args.clone(), access, None)
                .err()
                .unwrap();
            assert!(err.contains("授权"));
        }
        for args in [
            json!({"text":"apple","result":"苹果"}),
            json!({"text":"apple","result":"苹果","save":false}),
            json!({"text":"apple","result":"苹果","save":true,"local_only":true}),
            json!({"text":"apple","result":"苹果","save":true,"endpoint":"http://example.org"}),
        ] {
            assert!(
                Tool::Collect
                    .run(configured(), args, granted, None)
                    .is_err()
            );
        }
        let err = Tool::Collect
            .run(configured(), args, granted, None)
            .err()
            .unwrap();
        assert!(err.contains("选用一个生词本"));
    }

    #[test]
    fn discovery_lists_ids_without_credentials_or_remote_defaults_in_local_mode() {
        let settings = configured();
        let public = catalog(&settings, false, false);
        assert!(!public.to_string().contains("private"));
        assert!(
            public["translate"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == "google" && s["default"] == true)
        );
        let private = catalog(&settings, true, false);
        for key in ["translate", "tts", "ocr"] {
            let services = private[key].as_array().unwrap();
            assert!(!services.is_empty());
            assert!(
                services
                    .iter()
                    .all(|s| s["local"] == true && s.get("ready").is_none())
            );
        }
        assert!(
            !private["translate"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == "model")
        );
    }

    #[test]
    fn local_policy_covers_both_image_steps_and_cannot_be_disabled_by_the_client() {
        let settings = configured();
        for (tool, args) in [
            (Tool::Translate, json!({"text":"x","local_only":false})),
            (Tool::Translate, json!({"text":"x","service":"model"})),
            (Tool::Batch, json!({"texts":["x"]})),
            (Tool::Tts, json!({"text":"x","local_only":false})),
            (
                Tool::OcrTranslate,
                json!({"service":"system","image_base64":"invalid","translate_service":"google"}),
            ),
        ] {
            let error = tool
                .run(settings.clone(), args, Access::LOCAL, None)
                .err()
                .unwrap();
            assert!(error.contains("仅限本机"), "{tool:?}: {error}");
        }
        let result = Tool::Translate.run(
            settings.clone(),
            json!({"text":"apple","service":"ecdict"}),
            Access::LOCAL,
            None,
        );
        assert!(matches!(result,Ok(Output::Data(data)) if data.as_str().unwrap().contains("苹果")));
        assert_eq!(settings.translate_service, "google");
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_system_speech_renders_a_wav_without_playback() {
        let speech =
            synthesize(&Settings::default(), "Gate B12, please.", Some("en"), None).unwrap();
        assert_eq!(speech.media_type, "audio/wav");
        assert!(speech.audio.len() > 1000);
        assert_eq!(&speech.audio[..4], b"RIFF");
    }

    #[test]
    fn invalid_or_remote_requests_do_not_open_the_screenshot_picker() {
        for args in [
            json!({"path":"wrong"}),
            json!({"to":"unknown-language"}),
            json!({"service":"absent"}),
            json!({"service":"system","translate_service":"google","local_only":true}),
        ] {
            let result = Tool::OcrTranslate.run(
                configured(),
                args,
                Access::default(),
                Some(&|| panic!("unexpected screenshot")),
            );
            assert!(result.is_err());
        }
    }

    #[test]
    fn invalid_arguments_are_rejected_before_any_provider_call() {
        for (tool, args) in [
            (Tool::Ocr, json!({"path":"/tmp/photo.png"})),
            (Tool::Ocr, json!({"screenshot":true})),
            (
                Tool::Ocr,
                json!({"image_base64":"https://example.test/photo.png"}),
            ),
            (Tool::Tts, json!({"text":"hi","out":"dest"})),
            (Tool::Tts, json!({"text":"a".repeat(4097)})),
            (
                Tool::Translate,
                json!({"text":"hi","endpoint":"http://example.test"}),
            ),
            (
                Tool::Translate,
                json!({"text":"hi","service":"not-configured"}),
            ),
            (Tool::Translate, json!({"text":"hi","local_only":"true"})),
            (Tool::Translate, json!({"text":"a".repeat(MAX_TEXT + 1)})),
            (Tool::Batch, json!({"texts":vec!["x";PAGE_MAX_TEXTS + 1]})),
            (Tool::Batch, json!({"texts":["x",false]})),
            (Tool::Services, json!({"check":1})),
        ] {
            assert!(
                tool.run(configured(), args, Access::default(), None)
                    .is_err(),
                "{tool:?}"
            );
        }
    }

    #[test]
    fn image_payloads_must_contain_supported_images_of_a_safe_size() {
        for (format, mime) in [
            (image::ImageFormat::Png, "png"),
            (image::ImageFormat::Jpeg, "jpeg"),
        ] {
            let mut bytes = Cursor::new(Vec::new());
            image::RgbImage::new(8, 8)
                .write_to(&mut bytes, format)
                .unwrap();
            let encoded = STANDARD.encode(bytes.get_ref());
            assert_eq!(decode_image(&encoded).unwrap(), *bytes.get_ref());
            assert_eq!(
                decode_image(&format!("data:image/{mime};base64,{encoded}")).unwrap(),
                *bytes.get_ref()
            );
        }
        let mut oversized = Cursor::new(Vec::new());
        image::GrayImage::new(16385, 1)
            .write_to(&mut oversized, image::ImageFormat::Png)
            .unwrap();
        assert!(decode_image(&STANDARD.encode(oversized.get_ref())).is_err());
        assert!(decode_image(&STANDARD.encode(b"Fake PNG")).is_err());
    }

    #[test]
    fn invalid_languages_are_rejected_before_a_translation_is_sent() {
        let settings = Settings::default();
        for to in ["QA-unknown", "auto"] {
            assert_eq!(
                translate_text(&settings, "Hi", None, Some(to)).unwrap_err(),
                "这个服务不支持目标语言"
            );
        }
        assert_eq!(
            translate_text(&settings, "Hi", Some("unknown"), Some("fr")).unwrap_err(),
            "这个服务不支持源语言"
        );
    }

    #[test]
    fn an_explicit_target_becomes_the_far_end_of_the_model_pair() {
        let (my, foreign) = model_language_pair(Lang::En, Some("日本語"), "简体中文", "英语");
        assert_eq!((my.as_str(), foreign.as_str()), ("en", "日本語"));
    }

    #[test]
    fn asking_for_the_configured_language_keeps_the_usual_pair() {
        let (my, foreign) = model_language_pair(Lang::En, Some("简体中文"), "简体中文", "英语");
        assert_eq!((my.as_str(), foreign.as_str()), ("简体中文", "英语"));
    }

    #[test]
    fn without_a_target_the_configured_pair_is_used() {
        let (my, foreign) = model_language_pair(Lang::En, None, "简体中文", "英语");
        assert_eq!((my.as_str(), foreign.as_str()), ("简体中文", "英语"));
    }

    #[test]
    fn a_picture_translation_is_not_translated_again() {
        let ready = |text: &str| OcrAnswer::Ready(text.to_string());
        assert_eq!(ocr_answer("你好", Some("Hello"), true), ready("你好"));
        // A service may translate without reporting any source text; the answer is still
        // a translation and must not go through the translator a second time.
        assert_eq!(ocr_answer("你好", Some(""), true), ready("你好"));
        assert_eq!(ocr_answer("你好", Some("  "), true), ready("你好"));
    }

    #[test]
    fn a_plain_recognition_still_needs_translating() {
        let ready = |text: &str| OcrAnswer::Ready(text.to_string());
        let needs = |text: &str| OcrAnswer::NeedsTranslation(text.to_string());
        assert_eq!(ocr_answer("Hello", None, true), needs("Hello"));
        assert_eq!(ocr_answer("Hello", None, false), ready("Hello"));
        assert_eq!(ocr_answer("你好", Some("Hello"), false), ready("Hello"));
        assert_eq!(ocr_answer("  ", None, true), OcrAnswer::Empty);
        assert_eq!(ocr_answer("", Some("  "), true), OcrAnswer::Empty);
    }
}
