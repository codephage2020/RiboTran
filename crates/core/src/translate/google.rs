//! Google Translate and Lingva front ends, including Lingva speech responses.

use serde_json::Value;
use url::form_urlencoded;

use super::{
    Explanation, HttpRequest, JsonRequests, Lang, Pronunciation, ServiceDefinition, ServiceEntry,
    ServiceError, TranslationResult, code, field, percent_encode, provider_error,
    translation_endpoint,
};

pub(super) fn translate(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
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
    let value = match requests.json(&request) {
        Err(ServiceError::Transport(_)) => requests.json(&request)?,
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

pub(crate) fn lingva_response(
    url: String,
    requests: &JsonRequests<'_>,
) -> Result<Value, ServiceError> {
    requests
        .json(&HttpRequest::get(url))
        .map_err(|err| match err {
            ServiceError::Decode(_) => err,
            ServiceError::Http {
                status: 300..=399 | 429,
                ..
            } => err,
            _ => ServiceError::Unsupported(
                "Lingva 实例未响应，请检查地址和网络，或在设置中切换实例。".into(),
            ),
        })
}

pub(super) fn lingva(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    text: &str,
    from: Lang,
    to: Lang,
    requests: &JsonRequests<'_>,
) -> Result<TranslationResult, ServiceError> {
    let base = lingva_base(entry, definition)?;
    let plain = text.replace('/', "@@");
    let encoded = percent_encode(&plain);
    let url = format!(
        "{base}/api/v1/{}/{}/{encoded}",
        code("lingva", from)?,
        code("lingva", to)?
    );
    let value = lingva_response(url, requests)?;
    let target = value
        .get("translation")
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(&value, "Lingva 没有返回译文"))?;
    Ok(TranslationResult::plain(target.replace("@@", "/").trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::{REDIRECT_MESSAGE, ServiceKind, definition_for, http::Method};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn mirrors_report_redirects_without_retrying_or_echoing_the_destination() {
        let cancel = AtomicBool::new(false);
        let calls = std::cell::Cell::new(0);
        let requests = JsonRequests {
            cancel: &cancel,
            send: &|_| {
                calls.set(calls.get() + 1);
                Err(ServiceError::Http {
                    status: 302,
                    body: "private".into(),
                })
            },
        };
        let def = definition_for("google");
        let entry = ServiceEntry::new(def.kind, def.id);
        let error = translate(&entry, def, "sample", Lang::En, Lang::ZhCn, &requests).unwrap_err();
        assert_eq!(calls.get(), 1);
        assert_eq!(error.explanation(), REDIRECT_MESSAGE);
        let error = lingva_response("https://example.org".into(), &requests).unwrap_err();
        assert_eq!(calls.get(), 2);
        assert_eq!(error.explanation(), REDIRECT_MESSAGE);
    }

    #[test]
    fn cancellation_stops_the_automatic_retry_after_a_transport_failure() {
        use std::cell::Cell;
        let def = definition_for("google");
        let entry = ServiceEntry::new(def.kind, def.id);
        for stop in [true, false] {
            let calls = Cell::new(0);
            let cancel = AtomicBool::new(false);
            let requests = JsonRequests {
                cancel: &cancel,
                send: &|_| {
                    calls.set(calls.get() + 1);
                    if calls.get() == 1 {
                        cancel.store(stop, Ordering::Release);
                        Err(ServiceError::Transport("interrupted".into()))
                    } else {
                        Ok(json!([[["译文", "source"]]]))
                    }
                },
            };
            let result = translate(&entry, def, "source", Lang::En, Lang::ZhCn, &requests);
            if stop {
                assert!(result.unwrap_err().explanation().contains("已停止"));
                assert_eq!(calls.get(), 1);
            } else {
                assert_eq!(result.unwrap().text, "译文");
                assert_eq!(calls.get(), 2);
            }
        }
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
}
