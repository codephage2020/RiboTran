//! Built-in Gemini and ChatGLM translation requests.

use base64::Engine as _;
use serde_json::{Value, json};

use super::http::compact;
use super::signed::now_seconds;
use super::{
    HttpRequest, JsonRequests, Lang, SecretSource, ServiceDefinition, ServiceEntry, ServiceError,
    TranslationResult, field, hmac_sha256, provider_error, secret,
};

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

pub(super) fn gemini(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
    let value = requests.json(&gemini_request(entry, definition, secrets, text, to)?)?;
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

pub(super) fn chatglm(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    to: Lang,
    requests: &JsonRequests<'_>,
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
    let value = requests.json(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::{definition_for, translate};
    use std::collections::BTreeMap;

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
    fn chatglm_rejects_incomplete_api_key_parts() {
        let def = definition_for("chatglm");
        let entry = ServiceEntry::new(def.kind, def.id);
        for key in [".secret", "id.", "no-dot"] {
            let secrets = BTreeMap::from([(
                (entry.kind, entry.id.clone(), "api_key".into()),
                key.to_string(),
            )]);
            assert!(translate(def, &entry, &secrets, "hello", Lang::En, Lang::ZhCn).is_err());
        }
    }
}
