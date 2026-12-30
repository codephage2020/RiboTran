//! Microsoft, DeepL, Caiyun, TranSmart, NiuTrans and Yandex adapters.

use serde_json::{Value, json};
use url::form_urlencoded;

use super::{
    HttpRequest, JsonRequests, Lang, SecretSource, ServiceDefinition, ServiceEntry, ServiceError,
    TranslationResult, code, field, join, provider_error, random_id, secret, translation_endpoint,
};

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

pub(super) fn microsoft(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
    let value = requests.json(&microsoft_request(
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

pub(super) fn deepl(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
    match field(entry, definition, "type").as_str() {
        "api" => deepl_api(
            secrets
                .secret(definition.kind, definition.id, "auth_key")
                .unwrap_or_default(),
            text,
            from,
            to,
            requests,
        ),
        "deeplx" => {
            let url = field(entry, definition, "custom_url");
            if url.is_empty() {
                return Err(ServiceError::MissingField("DeepLX 地址"));
            }
            let url = translation_endpoint(&url)?;
            let value = requests.json(&HttpRequest::post(url).json(&json!({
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
            deepl_api(key, text, from, to, requests)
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
    requests: &JsonRequests<'_>,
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
    let value = requests.json(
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

pub(super) fn caiyun(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
    let token = secret(secrets, entry, definition, "token")?;
    let source = code("caiyun", from)?;
    let target = code("caiyun", to)?;
    let value = requests.json(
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

pub(super) fn transmart(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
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
    let value = requests.json(&request).map_err(|err| match err {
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

pub(super) fn niutrans(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
    let apikey = secret(secrets, entry, definition, "apikey")?;
    let scheme = if entry.option_bool(definition, "https") {
        "https"
    } else {
        "http"
    };
    let value = requests.json(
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

pub(super) fn yandex(
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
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
    let value = requests.json(&request)?;
    let target = value
        .get("text")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "Yandex 没有返回译文"))?;
    Ok(TranslationResult::plain(target.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::{NoSecrets, ServiceKind, definition_for, translate};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn cancellation_during_request_preparation_stops_a_single_upload() {
        struct CancelOnRead(AtomicBool);
        impl SecretSource for CancelOnRead {
            fn secret(&self, _: ServiceKind, _: &str, _: &str) -> Option<String> {
                self.0.store(true, Ordering::Release);
                Some("sample-key".into())
            }
        }
        let def = definition_for("bing");
        let entry = ServiceEntry::new(def.kind, def.id);
        let secrets = CancelOnRead(AtomicBool::new(false));
        let requests = JsonRequests {
            cancel: &secrets.0,
            send: &|_| panic!("a cancelled request was dispatched"),
        };
        let result = microsoft(
            def,
            &entry,
            &secrets,
            "hello",
            Lang::En,
            Lang::ZhCn,
            &requests,
        );
        assert!(result.unwrap_err().explanation().contains("已停止"));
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
            let error =
                translate(def, &entry, &secrets, "hello", Lang::En, Lang::ZhCn).unwrap_err();
            assert!(error.explanation().contains("API Free"));
        }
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
}
