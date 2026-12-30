//! Wordbook collectors: add a source word and its translation to a study list.

use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};
use url::form_urlencoded;

use crate::service::{ServiceDefinition, ServiceEntry};
use crate::translate::{
    HttpRequest, JsonRequests, SecretSource, ServiceError, check_active, send,
    translation_endpoint, validate_endpoint,
};

/// Add one pair to the configured wordbook. Returns the note shown to the user.
pub fn collect(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    source: &str,
    target: &str,
) -> Result<String, ServiceError> {
    collect_with_cancel(
        definition,
        entry,
        secrets,
        source,
        target,
        &AtomicBool::new(false),
    )
}

/// A change of privacy policy during a deck lookup must stop the subsequent
/// request that would carry the user's text.
pub fn collect_with_cancel(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    source: &str,
    target: &str,
    cancel: &AtomicBool,
) -> Result<String, ServiceError> {
    check_active(cancel)?;
    let requests = JsonRequests::new(cancel);
    match definition.id {
        "anki" => anki(entry, definition, source, target, &requests),
        "eudic" => eudic(entry, definition, secrets, source, &requests),
        "webhook" => webhook(entry, definition, secrets, source, target, cancel),
        other => Err(ServiceError::Unsupported(format!(
            "没有实现服务「{other}」"
        ))),
    }
}

fn anki(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    source: &str,
    target: &str,
    requests: &JsonRequests<'_>,
) -> Result<String, ServiceError> {
    let endpoint = entry.option(definition, "endpoint").trim().to_string();
    if endpoint.is_empty() {
        return Err(ServiceError::MissingField("AnkiConnect 地址"));
    }
    let endpoint = translation_endpoint(&endpoint)?;
    let deck = entry.option(definition, "deck").trim();
    let model = entry.option(definition, "model").trim();
    anki_connect(
        requests,
        endpoint,
        "createDeck",
        json!({"deck": if deck.is_empty() { "RiboTran" } else { deck }}),
    )?;
    let front = entry
        .option(definition, "front")
        .replace("{{text}}", source)
        .replace("{{translation}}", target);
    let back = entry
        .option(definition, "back")
        .replace("{{text}}", source)
        .replace("{{translation}}", target);
    anki_connect(
        requests,
        endpoint,
        "addNote",
        json!({
            "note": {
                "deckName": if deck.is_empty() { "RiboTran" } else { deck },
                "modelName": if model.is_empty() { "Basic" } else { model },
                "fields": {
                    "Front": if front.is_empty() { source } else { front.as_str() },
                    "Back": if back.is_empty() { target } else { back.as_str() },
                },
                "options": {"allowDuplicate": false},
                "tags": ["RiboTran"],
            }
        }),
    )?;
    Ok("已加入 Anki".to_string())
}

fn anki_connect(
    requests: &JsonRequests<'_>,
    endpoint: &str,
    action: &str,
    params: Value,
) -> Result<Value, ServiceError> {
    let value = requests.json(&HttpRequest::post(endpoint).json(&json!({
        "action": action,
        "version": 6,
        "params": params,
    })))?;
    if let Some(error) = value.get("error").and_then(Value::as_str)
        && !error.trim().is_empty()
    {
        return Err(ServiceError::Provider(format!("Anki：{error}")));
    }
    Ok(value)
}

fn eudic(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    source: &str,
    requests: &JsonRequests<'_>,
) -> Result<String, ServiceError> {
    let token = secrets
        .secret(definition.kind, definition.id, "token")
        .or_else(|| entry.options.get("token").cloned())
        .unwrap_or_default();
    let token = token.trim();
    if token.is_empty() {
        return Err(ServiceError::MissingField("授权 Token"));
    }
    let language = entry.option(definition, "language").trim();
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("language", language)
        .finish();
    let categories = requests.json(
        &HttpRequest::get(format!(
            "https://api.frdic.com/api/open/v1/studylist/category?{query}"
        ))
        .header("Authorization", token),
    )?;
    let mut category_id = categories
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find_map(|item| {
                if item.get("name").and_then(Value::as_str) == Some("RiboTran") {
                    item.get("id").cloned()
                } else {
                    None
                }
            })
        });
    if category_id.is_none() {
        let created = requests.json(
            &HttpRequest::post("https://api.frdic.com/api/open/v1/studylist/category")
                .header("Authorization", token)
                .json(&json!({"language": language, "name": "RiboTran"})),
        )?;
        category_id = created.get("data").and_then(|data| data.get("id")).cloned();
    }
    let Some(id) = category_id else {
        return Err(ServiceError::Provider(
            "欧路词典没有返回生词本编号".to_string(),
        ));
    };
    requests.json(
        &HttpRequest::post("https://api.frdic.com/api/open/v1/studylist/words")
            .header("Authorization", token)
            .json(&json!({"id": id, "language": language, "words": [source]})),
    )?;
    Ok("已加入欧路生词本".to_string())
}

fn webhook(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    secrets: &dyn SecretSource,
    source: &str,
    target: &str,
    cancel: &AtomicBool,
) -> Result<String, ServiceError> {
    let endpoint = entry.option(definition, "endpoint").trim().to_string();
    if endpoint.is_empty() {
        return Err(ServiceError::MissingField("地址"));
    }
    let endpoint = validate_endpoint(&endpoint, true)?;
    let token = secrets
        .secret(definition.kind, definition.id, "token")
        .unwrap_or_default();
    let token = token.trim();
    let mut request = HttpRequest::post(endpoint).json(&json!({
        "text": source,
        "translation": target,
        "source": "RiboTran",
    }));
    if !token.is_empty() {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    // A receiver only has to answer 2xx; plenty reply with an empty body or plain "ok",
    // and the word was stored either way.
    check_active(cancel)?;
    send(&request)?;
    Ok("已写入生词本".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{ServiceKind, definition};
    use std::cell::Cell;
    use std::sync::atomic::Ordering;

    #[test]
    fn cancelled_saves_stop_before_setup_for_all_wordbooks() {
        for id in ["anki", "eudic", "webhook"] {
            let service = definition(ServiceKind::Collection, id).unwrap();
            let mut entry = ServiceEntry::new(ServiceKind::Collection, id);
            entry.options.insert("endpoint".into(), String::new());
            let error = collect_with_cancel(
                service,
                &entry,
                &crate::translate::NoSecrets,
                "source",
                "target",
                &AtomicBool::new(true),
            )
            .unwrap_err();
            assert!(error.explanation().contains("已停止"), "{id}");
        }
    }

    #[test]
    fn a_policy_change_during_deck_creation_stops_the_anki_note() {
        let service = definition(ServiceKind::Collection, "anki").unwrap();
        let entry = ServiceEntry::new(ServiceKind::Collection, "anki");
        let cancel = AtomicBool::new(false);
        let calls = Cell::new(0);
        let requests = JsonRequests {
            cancel: &cancel,
            send: &|request| {
                calls.set(calls.get() + 1);
                let body: Value = serde_json::from_slice(request.body.as_deref().unwrap()).unwrap();
                assert_eq!(body["action"], "createDeck");
                assert_eq!(body["params"], json!({"deck": "RiboTran"}));
                cancel.store(true, Ordering::Release);
                Ok(json!({"error": null, "result": 1}))
            },
        };
        let error = anki(
            &entry,
            service,
            "private word",
            "private translation",
            &requests,
        )
        .unwrap_err();
        assert!(error.explanation().contains("已停止"));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn a_policy_change_during_eudic_setup_stops_the_next_step() {
        let service = definition(ServiceKind::Collection, "eudic").unwrap();
        let mut entry = ServiceEntry::new(ServiceKind::Collection, "eudic");
        entry.options.insert("token".into(), "example".into());
        for stop_after in [1, 2] {
            let cancel = AtomicBool::new(false);
            let calls = Cell::new(0);
            let requests = JsonRequests {
                cancel: &cancel,
                send: &|request| {
                    calls.set(calls.get() + 1);
                    assert!(request.url.contains("/studylist/category"));
                    if calls.get() == stop_after {
                        cancel.store(true, Ordering::Release);
                    }
                    Ok(if calls.get() == 1 {
                        json!({"data": []})
                    } else {
                        json!({"data": {"id": 1}})
                    })
                },
            };
            let error = eudic(
                &entry,
                service,
                &crate::translate::NoSecrets,
                "private word",
                &requests,
            )
            .unwrap_err();
            assert!(error.explanation().contains("已停止"));
            assert_eq!(calls.get(), stop_after);
        }
    }

    #[test]
    fn an_active_policy_still_adds_the_original_anki_pair_once() {
        let service = definition(ServiceKind::Collection, "anki").unwrap();
        let entry = ServiceEntry::new(ServiceKind::Collection, "anki");
        let calls = Cell::new(0);
        let requests = JsonRequests {
            cancel: &AtomicBool::new(false),
            send: &|request| {
                calls.set(calls.get() + 1);
                let body: Value = serde_json::from_slice(request.body.as_deref().unwrap()).unwrap();
                if calls.get() == 1 {
                    assert_eq!(body["action"], "createDeck");
                } else {
                    assert_eq!(body["action"], "addNote");
                    assert_eq!(
                        body["params"]["note"]["fields"],
                        json!({"Front":"word", "Back":"单词"})
                    );
                }
                Ok(json!({"error":null,"result":1}))
            },
        };
        assert_eq!(
            anki(&entry, service, "word", "单词", &requests).unwrap(),
            "已加入 Anki"
        );
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn webhook_needs_an_endpoint() {
        let service = definition(ServiceKind::Collection, "webhook").unwrap();
        let entry = ServiceEntry::new(ServiceKind::Collection, "webhook");
        let error = collect(
            service,
            &entry,
            &crate::translate::NoSecrets,
            "hello",
            "你好",
        )
        .unwrap_err();
        assert!(matches!(error, ServiceError::MissingField("地址")));
    }

    #[test]
    fn anki_and_webhook_reject_unsafe_endpoints() {
        let anki_def = definition(ServiceKind::Collection, "anki").unwrap();
        let mut anki_entry = ServiceEntry::new(ServiceKind::Collection, "anki");
        anki_entry
            .options
            .insert("endpoint".into(), "http://remote.example.com:8765".into());
        assert!(
            collect(
                anki_def,
                &anki_entry,
                &crate::translate::NoSecrets,
                "hello",
                "你好"
            )
            .is_err()
        );

        let webhook_def = definition(ServiceKind::Collection, "webhook").unwrap();
        let mut webhook_entry = ServiceEntry::new(ServiceKind::Collection, "webhook");
        webhook_entry
            .options
            .insert("endpoint".into(), "ftp://example.com/wordbook".into());
        assert!(
            collect(
                webhook_def,
                &webhook_entry,
                &crate::translate::NoSecrets,
                "hello",
                "你好"
            )
            .is_err()
        );
    }
}
