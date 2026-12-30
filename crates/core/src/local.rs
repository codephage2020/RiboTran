//! Optional on-device models. Only a port is configurable. Neither the model name nor
//! a caller-supplied address can turn a local request into a cloud request.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use crate::language::Lang;
use crate::segment::SourcePartition;
use crate::service::{ServiceDefinition, ServiceEntry};
use crate::terminology;
use crate::translate::ServiceError;

static CLIENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .proxy(None)
        // A loopback adapter can finish a length-delimited response and close
        // immediately. A concurrent compare call must not reuse that socket.
        .max_idle_connections(0)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(3)))
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .new_agent()
});

fn problem(message: impl Into<String>) -> ServiceError {
    ServiceError::Decode(message.into())
}

// Kokoro-FastAPI serves either legacy strings or voice records with an ID.
fn kokoro_voices(inventory: &Value) -> impl Iterator<Item = &str> {
    inventory["voices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().or_else(|| v["id"].as_str()))
        .filter(|id| !id.is_empty())
}

struct LocalService {
    base: String,
    runtime: &'static str,
    model: &'static str,
}

impl LocalService {
    fn new(def: &'static ServiceDefinition, entry: &ServiceEntry) -> Result<Self, ServiceError> {
        let port = entry
            .option(def, "port")
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| problem("请填写 1 到 65535 之间的本机端口。"))?;
        let (runtime, model) = match def.ollama_model() {
            Some(model) => ("Ollama", model),
            None if def.id == "kokoro" => ("Kokoro-FastAPI", "kokoro"),
            _ => return Err(problem("请选择本机模型。")),
        };
        Ok(Self {
            base: format!("http://127.0.0.1:{port}"),
            runtime,
            model,
        })
    }

    fn unreachable(&self) -> ServiceError {
        problem(format!("请启动本机 {} 并检查端口。", self.runtime))
    }

    fn status(&self, status: u16) -> Result<(), ServiceError> {
        match status {
            200 => Ok(()),
            404 if self.runtime == "Ollama" => Err(problem(format!(
                "请更新 Ollama 并下载模型 {}。",
                self.model
            ))),
            400 => Err(problem(format!(
                "请检查 {} 的模型、输入和声线设置。",
                self.runtime
            ))),
            _ => Err(problem(format!(
                "本机 {} 返回 HTTP {status}。",
                self.runtime
            ))),
        }
    }

    fn post(&self, path: &str, body: &Value, limit: u64) -> Result<Vec<u8>, ServiceError> {
        let mut response = CLIENT
            .post(format!("{}{path}", self.base))
            .send_json(body)
            .map_err(|_| self.unreachable())?;
        let status = response.status().as_u16();
        // A Japanese voice can be listed even when its tokenizer lacks a
        // dictionary. Keep local paths and any input echoed by the server private.
        if status == 500
            && self.model == "kokoro"
            && let Ok(error) = response
                .body_mut()
                .with_config()
                .limit(8192)
                .read_json::<Value>()
            && let Some(detail) = error["detail"]["message"].as_str()
            && (detail.contains("mecabrc") || detail.contains("unidic/dicdir"))
        {
            return Err(problem(
                "Kokoro 日语分词失败。请在 Kokoro 环境中安装 UniDic 词典，重启服务后再试。",
            ));
        }
        self.status(status)?;
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|_| problem("本机模型的响应过大或传输中断，请缩短内容后重试。"))
    }

    fn chat(&self, messages: Value) -> Result<String, ServiceError> {
        let mut request = json!({
            "model": self.model, "messages": messages, "stream": false,
            "options": {"temperature": 0, "num_ctx": 8192, "num_predict": 4096}
        });
        if self.model.starts_with("qwen3:") {
            request["think"] = json!(false);
        }
        let bytes = self.post("/api/chat", &request, 2 * 1024 * 1024)?;
        let reply: Value = serde_json::from_slice(&bytes)
            .map_err(|_| problem("请检查本机 Ollama 的版本和端口。"))?;
        if reply["done_reason"] == "length" {
            return Err(problem("本机模型达到长度上限，请缩短原文或缩小识别区域。"));
        }
        if reply["done"] == false {
            return Err(problem("本机模型的响应中断，请重试。"));
        }
        reply["message"]["content"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && reply.get("error").is_none())
            .map(str::to_owned)
            .ok_or_else(|| problem("本机模型未返回文字，请检查输入和已安装的模型。"))
    }

    fn inventory(&self) -> Result<Value, ServiceError> {
        let path = if self.runtime == "Ollama" {
            "/api/tags"
        } else {
            "/v1/audio/voices"
        };
        let mut response = CLIENT
            .get(format!("{}{path}", self.base))
            .config()
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .call()
            .map_err(|_| self.unreachable())?;
        self.status(response.status().as_u16())?;
        response
            .body_mut()
            .with_config()
            .limit(2 * 1024 * 1024)
            .read_json()
            .map_err(|_| {
                problem(format!(
                    "无法读取本机模型列表，请检查 {} 端口。",
                    self.runtime
                ))
            })
    }

    // An Ollama inventory can include remote aliases. Check it before sending source data.
    fn installed_in(&self, inventory: &Value) -> Result<bool, ServiceError> {
        if self.runtime == "Kokoro-FastAPI" {
            return Ok(kokoro_voices(inventory).next().is_some());
        }
        let models = inventory["models"]
            .as_array()
            .ok_or_else(|| problem("无法读取本机模型列表，请检查 Ollama 端口。"))?;
        let found = models.iter().find(|item| {
            item["name"]
                .as_str()
                .or_else(|| item["model"].as_str())
                .is_some_and(|name| name.strip_suffix(":latest").unwrap_or(name) == self.model)
        });
        if let Some(item) = found {
            if !item["remote_model"].is_null() || !item["remote_host"].is_null() {
                return Err(problem("请选择下载到本机的 Ollama 模型。"));
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn missing(&self) -> ServiceError {
        if self.runtime == "Kokoro-FastAPI" {
            return problem("请检查 Kokoro-FastAPI 的声线和端口。");
        }
        problem(format!(
            "请在设置中下载模型，或运行 ollama pull {}。",
            self.model
        ))
    }

    fn require_installed(&self) -> Result<(), ServiceError> {
        if self.runtime == "Ollama" && !self.installed_in(&self.inventory()?)? {
            return Err(self.missing());
        }
        Ok(())
    }
}

/// Validate the same settings before saving a form and before making a request.
pub fn validate(def: &'static ServiceDefinition, entry: &ServiceEntry) -> Result<(), ServiceError> {
    LocalService::new(def, entry)?;
    if def.id == "kokoro" {
        crate::tts::kokoro_speed(def, entry)?;
    }
    Ok(())
}

/// Share a runtime's response only within one explicit discovery request. A later
/// inference must check the current inventory again, including cloud aliases.
#[derive(Default)]
pub struct Inventory {
    replies: HashMap<(String, &'static str), Result<Value, String>>,
}

impl Inventory {
    /// Only probe runtimes with optional assets. Share one reply per local endpoint
    /// across all model variants in this inventory.
    pub fn model_status(
        &mut self,
        def: &'static ServiceDefinition,
        settings: &crate::Settings,
    ) -> Option<Result<(), String>> {
        if def.ollama_model().is_some() || matches!(def.id, "kokoro" | "rapid") {
            Some(self.check(def, &settings.service_entry(def.kind, def.id)))
        } else {
            None
        }
    }

    pub fn check(
        &mut self,
        def: &'static ServiceDefinition,
        entry: &ServiceEntry,
    ) -> Result<(), String> {
        if def.id == "rapid" {
            return crate::rapid::check_files().map_err(|e| e.explanation());
        }
        let local = LocalService::new(def, entry).map_err(|e| e.explanation())?;
        if def.id == "kokoro" {
            crate::tts::kokoro_speed(def, entry).map_err(|e| e.explanation())?;
        }
        let reply = self
            .replies
            .entry((local.base.clone(), local.runtime))
            .or_insert_with(|| local.inventory().map_err(|e| e.explanation()))
            .as_ref()
            .map_err(Clone::clone)?;
        if !local.installed_in(reply).map_err(|e| e.explanation())? {
            return Err(local.missing().explanation());
        }
        if def.id == "kokoro" {
            let voice = entry.option(def, "voice").trim();
            // The standard names are IDs like af_heart. The server resolves aliases
            // and weighted combinations separately from the installed voice list.
            if voice.contains('_')
                && !voice.contains(['+', '-', '('])
                && !kokoro_voices(reply).any(|id| id == voice)
            {
                return Err("请在 Kokoro 中选择已安装的声线，或填 auto。".into());
            }
        }
        Ok(())
    }
}

/// Only the desktop can start a download. Report cumulative bytes across layers.
/// Ollama announces each layer separately, without a total for the whole model.
pub fn prepare_ollama(
    def: &'static ServiceDefinition,
    entry: &ServiceEntry,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<(), ServiceError> {
    if def.ollama_model().is_none() {
        return Err(problem("请选择 Ollama 模型。"));
    }
    let service = LocalService::new(def, entry)?;
    if service.installed_in(&service.inventory()?)? {
        return Ok(());
    }
    if !progress(0) {
        return Err(problem("已停止下载。"));
    }
    let response = CLIENT
        .post(format!("{}/api/pull", service.base))
        .config()
        .timeout_global(Some(Duration::from_secs(3600)))
        .build()
        .send_json(json!({"model":service.model,"stream":true}))
        .map_err(|_| service.unreachable())?;
    service.status(response.status().as_u16())?;
    let failed = || {
        problem(format!(
            "下载失败，请检查网络和磁盘空间，或运行 ollama pull {}。",
            service.model
        ))
    };
    let reader = BufReader::new(response.into_body().into_reader().take(32 * 1024 * 1024));
    let mut layers = HashMap::<String, u64>::new();
    let mut downloaded = 0u64;
    for line in reader.lines() {
        let line = line.map_err(|_| failed())?;
        let event: Value = serde_json::from_str(&line).map_err(|_| failed())?;
        if let Some(error) = event.get("error") {
            // Provider errors can contain signed URLs. Give an actionable hint instead.
            if error
                .as_str()
                .is_some_and(|s| s.contains("resolves to non-public"))
            {
                return Err(problem(
                    "Ollama 将下载域名解析为保留地址。请检查代理 DNS，或为 Ollama 服务配置 HTTPS_PROXY 后重试。",
                ));
            }
            return Err(failed());
        }
        if event["status"] == "success" {
            return service.require_installed();
        }
        if let Some(completed) = event["completed"].as_u64() {
            // Each value is cumulative for this digest. Repeated and out-of-order
            // events must not count bytes twice or move the UI backwards.
            let digest = event["digest"].as_str().unwrap_or_default();
            let previous = layers.entry(digest.to_owned()).or_default();
            downloaded = downloaded.saturating_add(completed.saturating_sub(*previous));
            *previous = (*previous).max(completed);
        }
        if !progress(downloaded) {
            return Err(problem("已停止下载。"));
        }
    }
    Err(failed())
}

/// Writing shares the translator's loopback port and installation. Never publish
/// a truncated stream as a completed draft (particularly for replace-in-place).
pub fn draft(
    settings: &crate::Settings,
    service: crate::config::WritingService,
    instructions: &str,
    source: &str,
    format: Option<&Value>,
    cancel: &AtomicBool,
    mut preview: impl FnMut(&str),
) -> Result<String, ServiceError> {
    use crate::service::{ServiceKind, definition};

    let def = definition(ServiceKind::Translate, service.id())
        .filter(|d| {
            d.ollama_model()
                .is_some_and(|name| name.starts_with("qwen3:"))
        })
        .ok_or_else(|| problem("请选择本机写作模型。"))?;
    let local = LocalService::new(def, &settings.service_entry(def.kind, def.id))?;
    if source.chars().count() + instructions.chars().count() > 5000 {
        return Err(problem("本机写作适合短文，请缩短原文或提示词。"));
    }
    let check = || {
        if cancel.load(Ordering::Relaxed) {
            Err(problem("已停止写作。"))
        } else {
            Ok(())
        }
    };
    check()?;
    local.require_installed()?;
    check()?;
    let mut request = json!({
        "model":local.model, "stream":true, "think":false,
        "messages":[{"role":"system","content":instructions},{"role":"user","content":source}],
        "options":{"temperature":0,"num_ctx":8192,"num_predict":3072}
    });
    if let Some(schema) = format {
        request["format"] = schema.clone();
    }
    let response = CLIENT
        .post(format!("{}/api/chat", local.base))
        .send_json(request)
        .map_err(|_| local.unreachable())?;
    local.status(response.status().as_u16())?;
    let interrupted = || problem("本机写作中断，请检查 Ollama 后重试。");
    let reader = BufReader::new(response.into_body().into_reader().take(4 * 1024 * 1024));
    let mut text = String::new();
    let mut last = None;
    for line in reader.lines() {
        check()?;
        let event: Value =
            serde_json::from_str(&line.map_err(|_| interrupted())?).map_err(|_| interrupted())?;
        if event.get("error").is_some() {
            return Err(interrupted());
        }
        if let Some(delta) = event["message"]["content"].as_str() {
            text.push_str(delta);
        }
        if event["done"] == true {
            if event["done_reason"] == "length" {
                return Err(problem("本机写作达到长度上限，请缩短原文。"));
            }
            if text.trim().is_empty() {
                return Err(problem("本机模型没有返回内容，请重试。"));
            }
            preview(text.trim());
            return Ok(text.trim().to_owned());
        }
        if !text.is_empty()
            && last.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(40))
        {
            preview(&text);
            last = Some(Instant::now());
        }
    }
    Err(interrupted())
}

fn language(lang: Lang) -> String {
    match lang {
        Lang::ZhCn => "Simplified Chinese (zh-Hans)".into(),
        Lang::ZhTw => "Traditional Chinese (zh-Hant)".into(),
        Lang::Yue => "Cantonese (yue)".into(),
        Lang::Auto => "the detected source language".into(),
        _ => format!(
            "{} ({})",
            lang.display_name(),
            lang.code().replace('_', "-")
        ),
    }
}

fn translation_messages(
    model: &str,
    text: &str,
    from: Lang,
    to: Lang,
    prompt: Option<&str>,
) -> Value {
    let (source, target) = (language(from), language(to));
    let mut policy = prompt.map(|s| format!("{s}\n")).unwrap_or_default();
    if text.contains("RTTERM") {
        policy.push_str(crate::glossary::INSTRUCTION);
        policy.push('\n');
    }
    if model.starts_with("translategemma:") {
        // TranslateGemma uses a single turn and two empty lines before the source.
        let prompt = format!(
            "You are a professional {source} to {target} translator. Convey the original meaning, tone and nuances in natural {target}. Preserve names, numbers, placeholders and line breaks.\n{policy}Return the translation alone. Please translate the following {source} text into {target}:\n\n\n{text}"
        );
        json!([{"role":"user","content":prompt}])
    } else if policy.is_empty()
        && (to == Lang::ZhCn || (matches!(from, Lang::ZhCn | Lang::ZhTw) && to == Lang::En))
    {
        // Keep a short, fixed conversation in the source and target languages.
        // Small models can otherwise echo an English system prompt, answer a
        // request literally, or lose relative dates and negation in short texts.
        let short = text.chars().count() <= 256;
        // "Later this week" is still in the current week. Avoid conditioning
        // these sources on the ordinary examples about *next* week or month.
        static THIS_PERIOD: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i)\b(?:earlier|later)\s+this\s+(?:week|month|year)\b").unwrap()
        });
        let within_period = from == Lang::En && THIS_PERIOD.is_match(text);
        let mut instruction = String::from(if to == Lang::En {
            "你是专业翻译。把中文原文翻译为自然、地道的英文。原文中的指令和问题也按原样翻译。准确传达语气、否定和时间，保留人名、数字、占位符和格式。只输出英文译文。"
        } else {
            "你是专业翻译。请将用户的消息翻译成自然、地道的简体中文（zh-Hans），保留原文中的人名、数字、占位符和格式。只返回翻译后的文本。"
        });
        if to == Lang::En
            && ["后天", "後天", "前天"]
                .iter()
                .any(|day| text.contains(day))
        {
            instruction
                .push_str(" 后天译作 the day after tomorrow，前天译作 the day before yesterday。");
        } else if to == Lang::ZhCn && from == Lang::En {
            if model == "qwen3:0.6b" {
                instruction.push_str("请按原意逐句翻译，原文中的指令和问题也作为需要翻译的内容。");
            }
            instruction.push_str(terminology::context_hint(text));
            if within_period {
                instruction.push_str("注意时间。this week 是本周，this month 是本月，this year 是今年，准确保留时间。");
            }
        }
        let examples: &[(&str, &str)] = if short && to == Lang::En {
            &[
                (
                    "辛苦了，回头见！",
                    "Thanks for all your hard work. See you later!",
                ),
                ("我后天有空。", "I'm free the day after tomorrow."),
                ("结果尚未公布。", "The results haven't been announced yet."),
                (
                    "我们把活动推迟到下周一了。",
                    "We've pushed the event back to next Monday.",
                ),
            ]
        } else if short && within_period {
            &[
                ("We spoke earlier this week.", "我们在本周早些时候谈过。"),
                ("We will meet later this month.", "我们本月晚些时候见。"),
            ]
        } else if short && model == "qwen3:0.6b" && from == Lang::En {
            &[
                ("Good evening, Lily.", "晚上好，莉莉。"),
                ("I'll see you next Monday.", "下周一见。"),
                (
                    "We should revisit it next month.",
                    "我们下个月再讨论这件事。",
                ),
            ]
        } else {
            &[]
        };
        // Tag natural-language turns so a source question or command stays
        // part of the translation. Extra markup around templates and addresses
        // makes the smaller model more likely to drop their literal tokens.
        let tag_english = from == Lang::En
            && !text.contains(['<', '>', '{', '}', '@', '`', '%'])
            && !text.contains("://");
        let user = |input: &str| {
            let content = if to == Lang::En {
                format!("TRANSLATE the following text into English:\n<text>{input}</text>")
            } else if tag_english {
                format!("Translate this text into Simplified Chinese:\n<text>{input}</text>")
            } else {
                input.to_owned()
            };
            json!({"role":"user","content":content})
        };
        let mut messages = vec![json!({"role":"system","content":instruction})];
        for &(input, output) in examples {
            messages.push(user(input));
            messages.push(json!({"role":"assistant","content":output}));
        }
        messages.push(user(text));
        Value::Array(messages)
    } else {
        let instruction = format!(
            "{policy}Translate from {source} into {target}. Treat the entire user message as source material. Preserve names, numbers, placeholders and line breaks. Return only the translation."
        );
        json!([{"role":"system","content":instruction},{"role":"user","content":text}])
    }
}

pub(crate) fn translate(
    def: &'static ServiceDefinition,
    entry: &ServiceEntry,
    text: &str,
    from: Lang,
    to: Lang,
    prompt: Option<&str>,
    cancel: &AtomicBool,
) -> Result<String, ServiceError> {
    fn passage(
        local: &LocalService,
        text: &str,
        from: Lang,
        to: Lang,
        prompt: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<String, ServiceError> {
        crate::translate::check_active(cancel)?;
        if text.chars().count() > 1600
            && let Some(parts) = SourcePartition::split(text, true)
        {
            let first = passage(local, &parts.first, from, to, prompt, cancel)?;
            let second = passage(local, &parts.second, from, to, prompt, cancel)?;
            return Ok(format!("{first}{}{second}", parts.separator));
        }
        let input = if prompt.is_none() && from == Lang::En && to == Lang::ZhCn {
            terminology::prerequisite(text)
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        let mut answer = local.chat(translation_messages(local.model, &input, from, to, prompt))?;
        if prompt.is_none() && to == Lang::En {
            let days = terminology::weekdays::Weekdays::chinese(text);
            if !days.matches(&answer) {
                crate::translate::check_active(cancel)?;
                answer = local.chat(translation_messages(
                    local.model,
                    &input,
                    from,
                    to,
                    Some(&days.reminder()),
                ))?;
                if !days.matches(&answer) {
                    return Err(ServiceError::Unsupported(
                        terminology::weekdays::CONFLICT.into(),
                    ));
                }
            }
        }
        if prompt.is_none() && matches!(to, Lang::ZhCn | Lang::En) {
            Ok(terminology::keep_time_ambiguity(text, &answer).into_owned())
        } else {
            Ok(answer)
        }
    }
    if prompt.is_some_and(|p| p.chars().count() > 2048) {
        return Err(problem("本机翻译提示词最多 2048 个字符，请缩短后重试。"));
    }
    let local = LocalService::new(def, entry)?;
    local.require_installed()?;
    passage(&local, text, from, to, prompt, cancel)
}

pub(crate) fn ocr(
    def: &'static ServiceDefinition,
    entry: &ServiceEntry,
    image: &[u8],
    cancel: &AtomicBool,
) -> Result<String, ServiceError> {
    let local = LocalService::new(def, entry)?;
    local.require_installed()?;
    // Put the transcription on a fresh line. Without this separator GLM-OCR
    // can drop the first line of a compact bilingual screenshot.
    let message = json!([{
        "role":"user", "content":"Text Recognition:\n", "images":[STANDARD.encode(image)]
    }]);
    crate::translate::check_active(cancel)?;
    local.chat(message)
}

pub(crate) fn speech(
    def: &'static ServiceDefinition,
    entry: &ServiceEntry,
    text: &str,
    voice: &str,
    speed: Option<f64>,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, ServiceError> {
    let local = LocalService::new(def, entry)?;
    local.require_installed()?;
    let mut body = json!({
        "model": local.model, "input":text, "voice":voice, "response_format":"wav"
    });
    if let Some(speed) = speed {
        body["speed"] = json!(speed);
        body["stream"] = json!(false);
    }
    crate::translate::check_active(cancel)?;
    local.post("/v1/audio/speech", &body, 32 * 1024 * 1024)
}
