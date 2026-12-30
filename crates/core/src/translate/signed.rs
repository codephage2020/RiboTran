//! Signed requests for Baidu, Youdao, Tencent, Volcengine and Alibaba.
//! OCR also uses the Tencent and Volcengine signing routines.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, Mac};
use md5::Md5;
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use url::form_urlencoded;

use super::http::compact;
use super::{
    Explanation, HttpRequest, JsonRequests, Lang, Pronunciation, SecretSource, ServiceDefinition,
    ServiceEntry, ServiceError, TranslationResult, code, field, join, percent_encode,
    provider_error, secret,
};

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

pub(super) fn now_seconds() -> i64 {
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

pub(super) fn baidu(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
    let domain = (definition.id == "baidu_field").then(|| field(entry, definition, "field"));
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
    let value = requests.json(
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

pub(super) fn youdao(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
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
    let value = requests.json(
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

pub(super) fn tencent(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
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
        requests,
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
    requests: &JsonRequests<'_>,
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
    requests.json(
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

pub(super) fn volcengine(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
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
        requests,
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

fn volcengine_request(
    access_key: &str,
    secret_key: &str,
    service: &str,
    action: &str,
    version: &str,
    body: &Value,
    requests: &JsonRequests<'_>,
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
    requests.json(&request)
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

pub(super) fn alibaba(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
    let request = alibaba_request(entry, definition, secrets, text, from, to)?;
    let value = requests.json(&request)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::{ServiceKind, definition_for, http::Method};
    use std::collections::BTreeMap;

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
}
