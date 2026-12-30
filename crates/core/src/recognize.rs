//! Built-in text recognition services.
//!
//! The system engine stays in the platform crate; this module builds and sends the cloud
//! requests. Images are sent only when the user explicitly picks a cloud service.

use std::borrow::Cow;
use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use md5::{Digest, Md5};
use serde_json::{Value, json};
use url::form_urlencoded;

use crate::config::SYSTEM_OCR;
use crate::language::Lang;
use crate::service::{ServiceDefinition, ServiceEntry};
use crate::translate::{
    HttpRequest, JsonRequests, NoSecrets, SecretSource, ServiceError, check_active, hmac_sha256,
    percent_encode, random_id, tencent_request, volcengine_signed,
};

/// Upper bound for base64-decoded image payloads accepted by OCR/QR endpoints.
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 16_384;
const MAX_QR_DECODE_ALLOC: u64 = 64 * 1024 * 1024;

/// The recognized text and, for image-translation services, the text the service read from
/// the picture before translating it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecognizeResult {
    pub text: String,
    pub source: Option<String>,
}

/// Decode a base64 image payload (with optional `data:image/...;base64,` prefix).
pub fn decode_base64_image(raw: &str) -> Result<Vec<u8>, ServiceError> {
    let trimmed = raw.trim();
    let payload = trimmed
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .map(|(_, data)| data)
        .unwrap_or(trimmed);
    let compact: Cow<'_, str> = if payload.bytes().any(|byte| byte.is_ascii_whitespace()) {
        Cow::Owned(payload.chars().filter(|c| !c.is_whitespace()).collect())
    } else {
        Cow::Borrowed(payload)
    };
    if compact.is_empty() {
        return Err(ServiceError::Decode("图片内容不能为空。".to_string()));
    }
    let max_encoded = (MAX_IMAGE_BYTES / 3 + 1) * 4;
    if compact.len() > max_encoded {
        return Err(ServiceError::Decode(
            "图片过大，请缩小图片尺寸后重试。".to_string(),
        ));
    }
    let bytes = BASE64
        .decode(compact.as_bytes())
        .map_err(|_| ServiceError::Decode("图片 Base64 编码无效。".to_string()))?;
    if bytes.is_empty() {
        return Err(ServiceError::Decode("图片内容不能为空。".to_string()));
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(ServiceError::Decode(
            "图片过大，请缩小图片尺寸后重试。".to_string(),
        ));
    }
    Ok(bytes)
}

fn secret(
    secrets: &dyn SecretSource,
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    key: &str,
) -> String {
    secrets
        .secret(definition.kind, definition.id, key)
        .or_else(|| entry.options.get(key).cloned())
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn option(entry: &ServiceEntry, definition: &'static ServiceDefinition, key: &str) -> String {
    entry.option(definition, key).trim().to_string()
}

fn missing(label: &'static str) -> ServiceError {
    ServiceError::MissingField(label)
}

/// Recognize text in a PNG. `None` means the caller uses the platform engine.
pub fn recognize(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    image: &[u8],
    language: Lang,
    target: Lang,
) -> Result<Option<RecognizeResult>, ServiceError> {
    recognize_with_cancel(
        definition,
        entry,
        secrets,
        image,
        language,
        target,
        &AtomicBool::new(false),
    )
}

pub fn recognize_with_cancel(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    image: &[u8],
    language: Lang,
    _target: Lang,
    cancel: &AtomicBool,
) -> Result<Option<RecognizeResult>, ServiceError> {
    check_active(cancel)?;
    let requests = JsonRequests::new(cancel);
    match definition.id {
        "system" => Ok(None),
        "qrcode" => qrcode(image).map(Some),
        "rapid" => crate::rapid::recognize_with_cancel(image, cancel)
            .map(|text| Some(RecognizeResult { text, source: None })),
        "glm-ocr" => crate::local::ocr(definition, entry, image, cancel)
            .map(|text| Some(RecognizeResult { text, source: None })),
        "baidu" => baidu(
            entry, definition, secrets, image, language, false, &requests,
        )
        .map(Some),
        "baidu_accurate" => {
            baidu(entry, definition, secrets, image, language, true, &requests).map(Some)
        }
        "tencent" => tencent(
            entry, definition, secrets, image, language, false, &requests,
        )
        .map(Some),
        "tencent_accurate" => {
            tencent(entry, definition, secrets, image, language, true, &requests).map(Some)
        }
        "volcengine" => volcengine(entry, definition, secrets, image, &requests).map(Some),
        "xfyun" => xfyun(entry, definition, secrets, image, &requests).map(Some),
        "simple_latex" => simple_latex(entry, definition, secrets, image, &requests).map(Some),
        "ocrspace" => ocrspace(entry, definition, secrets, image, &requests).map(Some),
        "baidu_img" => baidu_image(entry, definition, secrets, image, &requests).map(Some),
        "tencent_img" => tencent_image(entry, definition, secrets, image, &requests).map(Some),
        other => Err(ServiceError::Unsupported(format!(
            "没有实现服务「{other}」"
        ))),
    }
}

/// Decode the QR codes in a picture, one per line. This runs on this machine.
fn qrcode(image: &[u8]) -> Result<RecognizeResult, ServiceError> {
    let mut reader = image::ImageReader::new(Cursor::new(image))
        .with_guessed_format()
        .map_err(|_| {
            ServiceError::Decode("无法读取图片，请使用有效的 PNG 或 JPEG 文件。".to_string())
        })?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_QR_DECODE_ALLOC);
    reader.limits(limits);
    let picture = reader
        .decode()
        .map_err(|_| {
            ServiceError::Decode("无法读取图片，请使用有效的 PNG 或 JPEG 文件。".to_string())
        })?
        .to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(picture);
    let codes: Vec<String> = prepared
        .detect_grids()
        .iter()
        .filter_map(|grid| grid.decode().ok().map(|(_, text)| text))
        .collect();
    if codes.is_empty() {
        return Err(ServiceError::Decode("截图里没有识别到二维码。".to_string()));
    }
    Ok(RecognizeResult {
        text: codes.join("\n"),
        source: None,
    })
}

fn baidu_language(language: Lang) -> &'static str {
    match language {
        Lang::En => "ENG",
        Lang::Ja => "JAP",
        Lang::Ko => "KOR",
        Lang::Fr => "FRE",
        Lang::Es => "SPA",
        Lang::Ru => "RUS",
        Lang::De => "GER",
        Lang::It => "ITA",
        Lang::PtPt | Lang::PtBr => "POR",
        _ => "CHN_ENG",
    }
}

fn tencent_language(language: Lang) -> &'static str {
    match language {
        Lang::ZhTw | Lang::Yue => "zh_rare",
        Lang::Ja => "jap",
        Lang::Ko => "kor",
        Lang::Fr => "fre",
        Lang::Es => "spa",
        Lang::Ru => "rus",
        Lang::De => "ger",
        Lang::It => "ita",
        Lang::PtPt | Lang::PtBr => "por",
        Lang::Vi => "vie",
        Lang::Th => "tha",
        Lang::Ms => "may",
        Lang::Ar => "ara",
        Lang::Hi => "hi",
        Lang::ZhCn => "zh",
        _ => "auto",
    }
}

fn baidu(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    image: &[u8],
    language: Lang,
    accurate: bool,
    requests: &JsonRequests<'_>,
) -> Result<RecognizeResult, ServiceError> {
    let client_id = secret(secrets, entry, definition, "client_id");
    let client_secret = secret(secrets, entry, definition, "client_secret");
    if client_id.is_empty() {
        return Err(missing("API Key"));
    }
    if client_secret.is_empty() {
        return Err(missing("Secret Key"));
    }
    let token_url = form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "client_credentials")
        .append_pair("client_id", &client_id)
        .append_pair("client_secret", &client_secret)
        .finish();
    let token = requests
        .json(
            &HttpRequest::post(format!(
                "https://aip.baidubce.com/oauth/2.0/token?{token_url}"
            ))
            .header("Accept", "application/json")
            .redact(&client_id)
            .redact(&client_secret),
        )?
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| ServiceError::Provider("百度没有返回 access_token".to_string()))?;

    let endpoint = if accurate {
        "https://aip.baidubce.com/rest/2.0/ocr/v1/accurate_basic"
    } else {
        "https://aip.baidubce.com/rest/2.0/ocr/v1/general_basic"
    };
    let body = form_urlencoded::Serializer::new(String::new())
        .append_pair("image", &BASE64.encode(image))
        .append_pair("language_type", baidu_language(language))
        .append_pair("detect_direction", "false")
        .finish();
    let value = requests.json(
        &HttpRequest::post(format!(
            "{endpoint}?access_token={}",
            percent_encode(&token)
        ))
        .redact(&token)
        .raw("application/x-www-form-urlencoded", body.into_bytes()),
    )?;
    let items = value
        .get("words_result")
        .and_then(Value::as_array)
        .ok_or_else(|| provider_error(&value, "百度 OCR 没有返回文字"))?;
    let text = items
        .iter()
        .filter_map(|item| item.get("words").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(RecognizeResult { text, source: None })
}

fn tencent(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    image: &[u8],
    language: Lang,
    accurate: bool,
    requests: &JsonRequests<'_>,
) -> Result<RecognizeResult, ServiceError> {
    let secret_id = secret(secrets, entry, definition, "secret_id");
    let secret_key = secret(secrets, entry, definition, "secret_key");
    if secret_id.is_empty() {
        return Err(missing("SecretId"));
    }
    if secret_key.is_empty() {
        return Err(missing("SecretKey"));
    }
    let region = option(entry, definition, "region");
    let action = if accurate {
        "GeneralAccurateOCR"
    } else {
        "GeneralBasicOCR"
    };
    let body = json!({
        "ImageBase64": BASE64.encode(image),
        "LanguageType": tencent_language(language),
    });
    let value = tencent_request(
        requests,
        &secret_id,
        &secret_key,
        &region,
        "ocr.tencentcloudapi.com",
        "ocr",
        action,
        "2018-11-19",
        &body,
    )?;
    let response = value
        .get("Response")
        .ok_or_else(|| provider_error(&value, "腾讯 OCR 没有返回结果"))?;
    let items = response
        .get("TextDetections")
        .and_then(Value::as_array)
        .ok_or_else(|| provider_error(response, "腾讯 OCR 没有返回文字"))?;
    let text = items
        .iter()
        .filter_map(|item| item.get("DetectedText").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(RecognizeResult { text, source: None })
}

/// Baidu's picture translation signs the upload with the app key rather than an OAuth
/// token, and answers with the text it read and the translation it made of it.
fn baidu_image(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    image: &[u8],
    requests: &JsonRequests<'_>,
) -> Result<RecognizeResult, ServiceError> {
    let appid = secret(secrets, entry, definition, "appid");
    let key = secret(secrets, entry, definition, "secret");
    if appid.is_empty() {
        return Err(missing("APP ID"));
    }
    if key.is_empty() {
        return Err(missing("密钥"));
    }
    let from = option(entry, definition, "from");
    let to = option(entry, definition, "to");
    let salt = random_id();
    let sign = md5_hex(&format!(
        "{appid}{}{salt}APICUIDmac{key}",
        md5_hex_bytes(image)
    ));
    let (content_type, body) = multipart_form(
        &[
            ("from", &from),
            ("to", &to),
            ("appid", &appid),
            ("salt", &salt),
            ("cuid", "APICUID"),
            ("mac", "mac"),
            ("version", "3"),
            ("sign", &sign),
        ],
        ("image", "screenshot.png", image),
    );
    let value = requests.json(
        &HttpRequest::post("https://fanyi-api.baidu.com/api/trans/sdk/picture")
            .redact(&appid)
            .redact(&key)
            .raw(&content_type, body),
    )?;
    let data = value
        .get("data")
        .ok_or_else(|| provider_error(&value, "百度图片翻译没有返回结果"))?;
    let read = data
        .get("sumSrc")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let translated = data
        .get("sumDst")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if read.is_empty() && translated.is_empty() {
        return Err(provider_error(data, "百度图片翻译没有识别到文字"));
    }
    let text = if translated.is_empty() {
        read.clone()
    } else {
        translated
    };
    Ok(RecognizeResult {
        text,
        source: Some(read),
    })
}

/// Tencent's machine translation reads and translates the picture in one call and returns
/// each line it read next to its translation.
fn tencent_image(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    image: &[u8],
    requests: &JsonRequests<'_>,
) -> Result<RecognizeResult, ServiceError> {
    let secret_id = secret(secrets, entry, definition, "secret_id");
    let secret_key = secret(secrets, entry, definition, "secret_key");
    if secret_id.is_empty() {
        return Err(missing("SecretId"));
    }
    if secret_key.is_empty() {
        return Err(missing("SecretKey"));
    }
    let region = option(entry, definition, "region");
    let body = json!({
        "SessionUuid": random_id(),
        "Scene": "doc",
        "Data": BASE64.encode(image),
        "Source": option(entry, definition, "from"),
        "Target": option(entry, definition, "to"),
        "ProjectId": 0,
    });
    let value = tencent_request(
        requests,
        &secret_id,
        &secret_key,
        &region,
        "tmt.tencentcloudapi.com",
        "tmt",
        "ImageTranslate",
        "2018-03-21",
        &body,
    )?;
    let response = value
        .get("Response")
        .ok_or_else(|| provider_error(&value, "腾讯图片翻译没有返回结果"))?;
    let records = response
        .get("ImageRecord")
        .and_then(|record| record.get("Value"))
        .and_then(Value::as_array)
        .ok_or_else(|| provider_error(response, "腾讯图片翻译没有返回结果"))?;
    let read = records
        .iter()
        .filter_map(|item| item.get("SourceText").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    let translated = records
        .iter()
        .filter_map(|item| item.get("TargetText").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    if read.trim().is_empty() && translated.trim().is_empty() {
        return Err(provider_error(response, "腾讯图片翻译没有识别到文字"));
    }
    let text = if translated.trim().is_empty() {
        read.trim().to_string()
    } else {
        translated.trim().to_string()
    };
    Ok(RecognizeResult {
        text,
        source: Some(read.trim().to_string()),
    })
}

fn volcengine(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    image: &[u8],
    requests: &JsonRequests<'_>,
) -> Result<RecognizeResult, ServiceError> {
    let access_key = secret(secrets, entry, definition, "appid");
    let secret_key = secret(secrets, entry, definition, "secret");
    if access_key.is_empty() {
        return Err(missing("Access Key"));
    }
    if secret_key.is_empty() {
        return Err(missing("Secret Key"));
    }
    let body = format!(
        "image_base64={}&approximate_pixel=0&mode=default&filter_thresh=80",
        percent_encode(&BASE64.encode(image))
    );
    let request = volcengine_signed(
        &access_key,
        &secret_key,
        "cv",
        "visual.volcengineapi.com",
        "OCRNormal",
        "2020-08-26",
        "application/x-www-form-urlencoded",
        body.as_bytes(),
    );
    let value = requests.json(&request)?;
    let data = value
        .get("data")
        .ok_or_else(|| provider_error(&value, "火山 OCR 没有返回结果"))?;
    let text = data
        .get("line_texts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    Ok(RecognizeResult { text, source: None })
}

const XFYUN_HOST: &str = "api.xf-yun.com";
const XFYUN_PATH: &str = "/v1/private/sf8e6aca1";

/// iFlytek signs `host`, `date` and the request line, and carries the whole authorization
/// document base64 encoded in the query string. The document covers the date, so it is built
/// per request; the general OCR interface takes the whole picture at once (`status: 3`).
fn xfyun(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    image: &[u8],
    requests: &JsonRequests<'_>,
) -> Result<RecognizeResult, ServiceError> {
    let appid = secret(secrets, entry, definition, "appid");
    let api_key = secret(secrets, entry, definition, "apikey");
    let api_secret = secret(secrets, entry, definition, "apisecret");
    if appid.is_empty() {
        return Err(missing("APPID"));
    }
    if api_key.is_empty() {
        return Err(missing("APIKey"));
    }
    if api_secret.is_empty() {
        return Err(missing("APISecret"));
    }
    let body = json!({
        "header": { "app_id": appid, "status": 3 },
        "parameter": {
            "sf8e6aca1": {
                "category": "ch_en_public_cloud",
                "result": { "encoding": "utf8", "compress": "raw", "format": "json" },
            },
        },
        "payload": { "sf8e6aca1_data_1": { "image": BASE64.encode(image) } },
    });
    let value = requests.json(
        &HttpRequest::post(xfyun_url(&api_key, &api_secret))
            .redact(&api_key)
            .redact(&api_secret)
            .json(&body),
    )?;
    let header = value.get("header");
    let code = header
        .and_then(|header| header.get("code"))
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    if code != 0 {
        let message = header
            .and_then(|header| header.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        return Err(ServiceError::Provider(if message.is_empty() {
            format!("讯飞 OCR 返回错误码 {code}")
        } else {
            format!("讯飞 OCR：{message}")
        }));
    }
    let encoded = value
        .get("payload")
        .and_then(|payload| payload.get("result"))
        .and_then(|result| result.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "讯飞 OCR 没有返回文字"))?;
    let text = xfyun_text(encoded)?;
    if text.is_empty() {
        return Err(ServiceError::Provider(
            "讯飞 OCR 没有识别到文字".to_string(),
        ));
    }
    Ok(RecognizeResult { text, source: None })
}

/// The documentation shows the authorization exactly as signed, but a base64 signature
/// usually holds a `+`, which a query string may read back as a space. Encoding both values
/// leaves them intact either way.
fn xfyun_url(api_key: &str, api_secret: &str) -> String {
    let date = http_date();
    let request_line = format!("POST {XFYUN_PATH} HTTP/1.1");
    let authorization = xfyun_authorization(api_key, api_secret, XFYUN_HOST, &date, &request_line);
    format!(
        "https://{XFYUN_HOST}{XFYUN_PATH}?authorization={}&host={XFYUN_HOST}&date={}",
        percent_encode(&authorization),
        percent_encode(&date)
    )
}

fn xfyun_authorization(
    api_key: &str,
    api_secret: &str,
    host: &str,
    date: &str,
    request_line: &str,
) -> String {
    let origin = format!("host: {host}\ndate: {date}\n{request_line}");
    let signature = BASE64.encode(hmac_sha256(api_secret.as_bytes(), &origin));
    let document = format!(
        "api_key=\"{api_key}\", algorithm=\"hmac-sha256\", headers=\"host date request-line\", \
         signature=\"{signature}\""
    );
    BASE64.encode(document)
}

/// The date header iFlytek signs, in the `Sun, 01 Nov 2026 00:00:00 GMT` form it expects.
fn http_date() -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
        DAYS[now.weekday().number_days_from_sunday() as usize],
        now.day(),
        MONTHS[now.month() as usize - 1],
        now.year(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// The answer carries a base64 JSON document; its pages hold lines, and each line holds
/// words that are single characters in Chinese and whole words in English.
fn xfyun_text(encoded: &str) -> Result<String, ServiceError> {
    let bytes = BASE64
        .decode(encoded.trim())
        .map_err(|_| ServiceError::Decode("讯飞 OCR 的结果无法解码，请重新识别。".into()))?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| ServiceError::Decode("讯飞 OCR 返回的数据格式有误，请重新识别。".into()))?;
    let mut lines = Vec::new();
    for page in value
        .get("pages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for line in page
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let words = line
                .get("words")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let text = join_words(words);
            if !text.is_empty() {
                lines.push(text);
            }
        }
    }
    Ok(lines.join("\n"))
}

fn join_words(words: &[Value]) -> String {
    let mut text = String::new();
    for word in words {
        let content = word
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if content.is_empty() {
            continue;
        }
        let joins_letters =
            text.chars()
                .last()
                .zip(content.chars().next())
                .is_some_and(|(left, right)| {
                    left.is_ascii_alphanumeric() && right.is_ascii_alphanumeric()
                });
        if joins_letters {
            text.push(' ');
        }
        text.push_str(content);
    }
    text
}

fn simple_latex(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    image: &[u8],
    requests: &JsonRequests<'_>,
) -> Result<RecognizeResult, ServiceError> {
    let token = secret(secrets, entry, definition, "token");
    if token.is_empty() {
        return Err(missing("Token"));
    }
    let (content_type, body) = multipart_png("file", "screenshot.png", image);
    let value = requests.json(
        &HttpRequest::post("https://server.simpletex.cn/api/latex_ocr/v2")
            .header("token", token)
            .raw(&content_type, body),
    )?;
    let text = value
        .get("res")
        .and_then(|res| res.get("latex"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if text.is_empty() {
        return Err(provider_error(&value, "Simple LaTeX 没有返回公式"));
    }
    Ok(RecognizeResult { text, source: None })
}

fn ocrspace(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    image: &[u8],
    requests: &JsonRequests<'_>,
) -> Result<RecognizeResult, ServiceError> {
    let api_key = {
        let value = secret(secrets, entry, definition, "api_key");
        if value.is_empty() {
            "helloworld".to_string()
        } else {
            value
        }
    };
    let language = option(entry, definition, "language");
    let body = form_urlencoded::Serializer::new(String::new())
        .append_pair("apikey", &api_key)
        .append_pair(
            "base64Image",
            &format!("data:image/png;base64,{}", BASE64.encode(image)),
        )
        .append_pair("language", &language)
        .append_pair("isOverlayRequired", "false")
        .finish();
    let value = requests.json(
        &HttpRequest::post("https://api.ocr.space/parse/image")
            .redact(&api_key)
            .raw("application/x-www-form-urlencoded", body.into_bytes()),
    )?;
    if value.get("IsErroredOnProcessing").and_then(Value::as_bool) == Some(true) {
        return Err(provider_error(&value, "OCR.Space 没有返回文字"));
    }
    let text = value
        .get("ParsedResults")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("ParsedText"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if text.trim().is_empty() {
        return Err(ServiceError::Provider(
            "OCR.Space 没有识别到文字".to_string(),
        ));
    }
    Ok(RecognizeResult {
        text: text.trim().to_string(),
        source: None,
    })
}

fn md5_hex(value: &str) -> String {
    md5_hex_bytes(value.as_bytes())
}

fn md5_hex_bytes(bytes: &[u8]) -> String {
    let digest = Md5::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A multipart body with text fields followed by one PNG.
fn multipart_form(fields: &[(&str, &str)], file: (&str, &str, &[u8])) -> (String, Vec<u8>) {
    let boundary = format!("----RiboTran{}", random_id());
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    let (field, filename, bytes) = file;
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn multipart_png(field: &str, filename: &str, image: &[u8]) -> (String, Vec<u8>) {
    multipart_form(&[], (field, filename, image))
}

fn provider_error(value: &Value, fallback: &str) -> ServiceError {
    let array_message = value
        .get("ErrorMessage")
        .and_then(Value::as_array)
        .and_then(|items| items.iter().find_map(Value::as_str));
    let message = value
        .get("error_msg")
        .and_then(Value::as_str)
        .or_else(|| value.get("ErrorMessage").and_then(Value::as_str))
        .or(array_message)
        .or_else(|| value.get("message").and_then(Value::as_str))
        .or_else(|| {
            value
                .get("Response")
                .and_then(|response| response.get("Error"))
                .and_then(|error| error.get("Message"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
        });
    match message {
        Some(message) if !message.trim().is_empty() => {
            ServiceError::Provider(message.trim().to_string())
        }
        _ => ServiceError::Provider(fallback.to_string()),
    }
}

/// 「系统 OCR」means this machine's own OCR engine, which the platform crate runs. Other
/// services, including the ones that also run here like 「二维码」, are asked through
/// `recognize`.
pub fn uses_platform_ocr(definition: &'static ServiceDefinition) -> bool {
    definition.id == SYSTEM_OCR
}

/// Convenience for tests and callers that have no secrets.
pub fn recognize_without_secrets(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    image: &[u8],
    language: Lang,
) -> Result<Option<RecognizeResult>, ServiceError> {
    recognize(definition, entry, &NoSecrets, image, language, Lang::ZhCn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{ServiceKind, definition};

    fn definition_for(id: &str) -> &'static ServiceDefinition {
        definition(ServiceKind::Recognize, id).expect("a known service")
    }

    #[test]
    fn cancellation_after_baidu_authorization_prevents_screenshot_upload() {
        use std::cell::Cell;
        use std::sync::atomic::Ordering;
        for accurate in [false, true] {
            let service = definition_for(if accurate { "baidu_accurate" } else { "baidu" });
            let mut entry = ServiceEntry::new(service.kind, service.id);
            entry.options.insert("client_id".into(), "test".into());
            entry.options.insert("client_secret".into(), "test".into());
            let calls = Cell::new(0);
            let cancel = AtomicBool::new(false);
            let requests = JsonRequests {
                cancel: &cancel,
                send: &|request| {
                    calls.set(calls.get() + 1);
                    assert!(request.url.contains("/oauth/2.0/token"));
                    assert!(request.body.is_none());
                    cancel.store(true, Ordering::Release);
                    Ok(json!({"access_token":"example"}))
                },
            };
            let error = baidu(
                &entry,
                service,
                &NoSecrets,
                b"private screenshot",
                Lang::En,
                accurate,
                &requests,
            )
            .unwrap_err();
            assert!(error.explanation().contains("已停止"));
            assert_eq!(calls.get(), 1);
        }
    }

    #[test]
    fn cancellation_prevents_handoff_to_platform_ocr() {
        let service = definition_for("system");
        let entry = ServiceEntry::new(service.kind, service.id);
        let error = recognize_with_cancel(
            service,
            &entry,
            &NoSecrets,
            b"png",
            Lang::En,
            Lang::ZhCn,
            &AtomicBool::new(true),
        )
        .unwrap_err();
        assert!(error.explanation().contains("已停止"));
    }

    #[test]
    fn the_system_engine_is_left_to_the_platform() {
        let service = definition_for("system");
        let entry = ServiceEntry::new(ServiceKind::Recognize, "system");
        assert!(
            recognize_without_secrets(service, &entry, b"png", Lang::ZhCn)
                .unwrap()
                .is_none()
        );
        assert!(uses_platform_ocr(service));
    }

    #[test]
    fn missing_credentials_are_named() {
        let service = definition_for("baidu");
        let entry = ServiceEntry::new(ServiceKind::Recognize, "baidu");
        let error = recognize_without_secrets(service, &entry, b"png", Lang::ZhCn).unwrap_err();
        assert!(matches!(error, ServiceError::MissingField("API Key")));
    }

    #[test]
    fn multipart_bodies_are_well_formed() {
        let (content_type, body) = multipart_png("file", "shot.png", b"PNGDATA");
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"file\""));
        assert!(text.contains("PNGDATA"));
        assert!(text.trim_end().ends_with("--"));
    }

    #[test]
    fn language_maps_match_the_services() {
        assert_eq!(baidu_language(Lang::Ja), "JAP");
        assert_eq!(tencent_language(Lang::ZhTw), "zh_rare");
    }

    #[test]
    fn md5_hex_is_lowercase_hex() {
        assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn image_translation_services_ask_for_their_credentials() {
        let entry = ServiceEntry::new(ServiceKind::Recognize, "baidu_img");
        let error =
            recognize_without_secrets(definition_for("baidu_img"), &entry, b"png", Lang::ZhCn)
                .unwrap_err();
        assert!(matches!(error, ServiceError::MissingField("APP ID")));
        let entry = ServiceEntry::new(ServiceKind::Recognize, "tencent_img");
        let error =
            recognize_without_secrets(definition_for("tencent_img"), &entry, b"png", Lang::ZhCn)
                .unwrap_err();
        assert!(matches!(error, ServiceError::MissingField("SecretId")));
    }

    #[test]
    fn the_baidu_body_carries_fields_and_the_picture() {
        let (content_type, body) = multipart_form(
            &[("from", "auto"), ("to", "zh"), ("sign", "abc")],
            ("image", "shot.png", b"PNGDATA"),
        );
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"from\"\r\n\r\nauto"));
        assert!(text.contains("name=\"sign\"\r\n\r\nabc"));
        assert!(text.contains("filename=\"shot.png\""));
        assert!(text.contains("PNGDATA"));
    }

    #[test]
    fn iflytek_signs_the_host_the_date_and_the_request_line() {
        let authorization = xfyun_authorization(
            "test-key",
            "test-secret",
            "api.xf-yun.com",
            "Sun, 01 Nov 2026 00:00:00 GMT",
            "POST /v1/private/sf8e6aca1 HTTP/1.1",
        );
        let document = BASE64.decode(&authorization).expect("base64");
        let document = String::from_utf8(document).expect("utf8");
        assert_eq!(
            document,
            "api_key=\"test-key\", algorithm=\"hmac-sha256\", headers=\"host date request-line\", \
             signature=\"PF+MfsVRNsqQIk6g1pj0+1JCFR6+kq80c/s1VblC3yg=\""
        );
    }

    #[test]
    fn the_iflytek_signature_travels_in_the_query_string_encoded() {
        let url = xfyun_url("test-key", "test-secret");
        assert!(url.starts_with("https://api.xf-yun.com/v1/private/sf8e6aca1?authorization="));
        let authorization = url
            .split("authorization=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .expect("an authorization value");
        // A raw `+` in a query string reads back as a space, which would break the signature.
        assert!(!authorization.contains('+'));
        assert!(!authorization.contains('='));
        assert!(url.contains("&host=api.xf-yun.com&date="));
    }

    #[test]
    fn iflytek_joins_words_into_lines() {
        let inner = json!({
            "pages": [{
                "lines": [
                    { "words": [{ "content": "你" }, { "content": "好" }] },
                    { "words": [{ "content": "Hello" }, { "content": "world" }] },
                    { "words": [{ "content": "第二" }, { "content": "行" }] }
                ]
            }]
        });
        let encoded = BASE64.encode(inner.to_string());
        assert_eq!(xfyun_text(&encoded).unwrap(), "你好\nHello world\n第二行");
    }

    #[test]
    fn iflytek_asks_for_all_three_credentials() {
        let entry = ServiceEntry::new(ServiceKind::Recognize, "xfyun");
        let error = recognize_without_secrets(definition_for("xfyun"), &entry, b"png", Lang::ZhCn)
            .unwrap_err();
        assert!(matches!(error, ServiceError::MissingField("APPID")));
    }

    #[test]
    fn the_signing_date_is_in_the_http_form() {
        let date = http_date();
        assert_eq!(date.len(), "Sun, 01 Nov 2026 00:00:00 GMT".len());
        assert!(date.ends_with(" GMT"));
        assert!(date.contains(", "));
    }

    fn png_of(picture: image::GrayImage) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageLuma8(picture)
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("a PNG");
        png.into_inner()
    }

    /// A QR code at four pixels per module with a four-module quiet zone.
    fn qr_png(text: &str) -> Vec<u8> {
        let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium)
            .expect("the text fits");
        let scale = 4;
        let quiet = 4;
        let side = (code.size() as u32 + quiet * 2) * scale;
        let mut picture = image::GrayImage::from_pixel(side, side, image::Luma([255]));
        for y in 0..code.size() {
            for x in 0..code.size() {
                if !code.get_module(x, y) {
                    continue;
                }
                let left = (x as u32 + quiet) * scale;
                let top = (y as u32 + quiet) * scale;
                for py in top..top + scale {
                    for px in left..left + scale {
                        picture.put_pixel(px, py, image::Luma([0]));
                    }
                }
            }
        }
        png_of(picture)
    }

    #[test]
    fn a_qr_code_decodes_to_the_text_it_holds() {
        let service = definition_for("qrcode");
        let entry = ServiceEntry::new(ServiceKind::Recognize, "qrcode");
        let result =
            recognize_without_secrets(service, &entry, &qr_png("https://example.com/a"), Lang::En)
                .unwrap()
                .expect("the service answers itself");
        assert_eq!(result.text, "https://example.com/a");
        assert_eq!(result.source, None);
        // Decoding happens here, so it is not the platform's OCR engine.
        assert!(!uses_platform_ocr(service));
    }

    #[test]
    fn a_picture_without_a_qr_code_says_so() {
        let service = definition_for("qrcode");
        let entry = ServiceEntry::new(ServiceKind::Recognize, "qrcode");
        let blank = png_of(image::GrayImage::from_pixel(64, 64, image::Luma([255])));
        let error = recognize_without_secrets(service, &entry, &blank, Lang::En).unwrap_err();
        assert!(error.explanation().contains("没有识别到二维码"));

        let invalid =
            recognize_without_secrets(service, &entry, b"not-an-image", Lang::En).unwrap_err();
        assert_eq!(
            invalid.explanation(),
            "无法读取图片，请使用有效的 PNG 或 JPEG 文件。"
        );
    }

    #[test]
    fn decode_base64_image_handles_data_uri_whitespace_and_size_limit() {
        let encoded = format!("data:image/png;base64, {} \n", BASE64.encode(b"PNG"));
        assert_eq!(decode_base64_image(&encoded).unwrap(), b"PNG");
        assert!(decode_base64_image("   ").is_err());
        assert!(decode_base64_image("%%%").is_err());
        let oversized = "A".repeat(((MAX_IMAGE_BYTES / 3 + 1) * 4) + 4);
        assert!(
            decode_base64_image(&oversized)
                .unwrap_err()
                .explanation()
                .contains("过大")
        );
    }

    #[test]
    fn provider_error_extracts_ocrspace_error_arrays() {
        let value = json!({"ErrorMessage": ["E202: timed out"]});
        assert_eq!(
            provider_error(&value, "fallback"),
            ServiceError::Provider("E202: timed out".into())
        );
    }
}
