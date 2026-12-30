//! Translating many short passages in as few requests as the provider allows.
//!
//! The panel sends one piece of text; a document or a web page has hundreds. The model
//! is asked once per batch with the numbered-paragraph contract the in-place layer
//! already uses, so each passage comes back with its own id and inline markup stays
//! where it was. An external translation service has no such contract, so it is called
//! once per distinct passage.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::json;

use crate::config::{MODEL_SERVICE, Settings};
use crate::language::{self, Lang};
use crate::prompt::ProcessingRequest;
use crate::provider::{self, ModelError};
use crate::segment::SourcePartition;
use crate::service::ServiceKind;
use crate::translate::{self, SERVICE_CONCURRENCY, SecretSource};

/// How much source text a model batch may carry. It leaves room for the reply and for
/// the prompt's contract inside a typical context window.
const BATCH_CHARS: usize = 3_000;
const BATCH_BLOCKS: usize = 24;
const MODEL_CONCURRENCY: usize = 2;
const TIMEOUT: Duration = Duration::from_secs(180);

pub struct BatchRequest<'a> {
    pub settings: &'a Settings,
    pub api_key: &'a str,
    pub secrets: &'a (dyn SecretSource + Sync),
    /// The language every passage should be translated into.
    pub target: &'a str,
    pub cancel: &'a AtomicBool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchError {
    Cancelled,
    Message(String),
}

impl std::fmt::Display for BatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("已取消"),
            Self::Message(message) => f.write_str(message),
        }
    }
}

/// Translate `texts` in order. `on_batch` receives the first index of each finished run
/// and the translations for it, so a window can fill in while the rest is still running.
pub fn translate(
    texts: &[String],
    request: &BatchRequest<'_>,
    on_batch: &mut dyn FnMut(usize, Vec<String>),
) -> Result<(), BatchError> {
    if texts.is_empty() {
        return Ok(());
    }
    if request.cancel.load(Ordering::Relaxed) {
        return Err(BatchError::Cancelled);
    }
    if !request
        .settings
        .permits_service(ServiceKind::Translate, &request.settings.translate_service)
    {
        return Err(BatchError::Message(
            "仅限本机处理，请选择本机翻译服务。".into(),
        ));
    }
    if request.settings.translate_service == MODEL_SERVICE {
        return translate_with_model(texts, request, on_batch);
    }
    translate_with_service(texts, request, on_batch)
}

// Limit speculative work to one small window. Keep the first job on the caller
// and publish each available prefix in order, as required by the overlay and
// the document's incremental layout. A single passage needs no extra thread.
fn translate_ordered<T: Sync>(
    jobs: &[T],
    limit: usize,
    cancel: &AtomicBool,
    translate_one: impl Fn(&T) -> Result<Vec<String>, BatchError> + Sync,
    on_batch: &mut dyn FnMut(usize, Vec<String>),
) -> Result<(), BatchError> {
    let mut start = 0;
    let run = |job: &T| {
        if cancel.load(Ordering::Relaxed) {
            return Err(BatchError::Cancelled);
        }
        translate_one(job)
    };
    let mut publish = |values: Vec<String>| {
        if cancel.load(Ordering::Relaxed) {
            return Err(BatchError::Cancelled);
        }
        let count = values.len();
        on_batch(start, values);
        start += count;
        Ok(())
    };
    let limit = limit.max(1);
    for window in jobs.chunks(limit) {
        std::thread::scope(|scope| {
            let others: Vec<_> = window[1..]
                .iter()
                .map(|job| scope.spawn(|| run(job)))
                .collect();
            publish(run(&window[0])?)?;
            for other in others {
                let result = other
                    .join()
                    .map_err(|_| BatchError::Message("翻译任务异常中断，请重试。".to_string()))?;
                publish(result?)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn translate_with_model(
    texts: &[String],
    request: &BatchRequest<'_>,
    on_batch: &mut dyn FnMut(usize, Vec<String>),
) -> Result<(), BatchError> {
    translate_ordered(
        &batches(texts),
        MODEL_CONCURRENCY,
        request.cancel,
        |&(start, end)| {
            translate_model(&texts[start..end], request, 0).map_err(|error| match error {
                ModelError::Cancelled => BatchError::Cancelled,
                other => BatchError::Message(other.explanation()),
            })
        },
        on_batch,
    )
}

fn batches(texts: &[String]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    let mut characters = 0;
    for (index, text) in texts.iter().enumerate() {
        let length = text.chars().count();
        let full = index > start && characters + length > BATCH_CHARS;
        let too_many = index - start >= BATCH_BLOCKS;
        if full || too_many {
            ranges.push((start, index));
            start = index;
            characters = 0;
        }
        characters += length;
    }
    if start < texts.len() {
        ranges.push((start, texts.len()));
    }
    ranges
}

fn translate_model(
    texts: &[String],
    request: &BatchRequest<'_>,
    depth: usize,
) -> Result<Vec<String>, ModelError> {
    if request.cancel.load(Ordering::Relaxed) {
        return Err(ModelError::Cancelled);
    }
    match translate_model_chunk(texts, request) {
        Ok(values) => Ok(values),
        // The numbered-paragraph reply is one document, so `send_recovering_length`
        // cannot halve it: split the batch here, before the request, and only when the
        // provider has said the request is too long.
        Err(error) if error.is_length_limit() && depth < 6 => {
            if texts.len() > 1 {
                let middle = texts.len() / 2;
                let mut values = translate_model(&texts[..middle], request, depth + 1)?;
                values.extend(translate_model(&texts[middle..], request, depth + 1)?);
                return Ok(values);
            }
            let Some(parts) = SourcePartition::split(&texts[0], false) else {
                return Err(error);
            };
            let separator = if parts.separator.is_empty() {
                " "
            } else {
                parts.separator.as_str()
            };
            let first = translate_model(&[parts.first], request, depth + 1)?;
            let second = translate_model(&[parts.second], request, depth + 1)?;
            Ok(vec![format!(
                "{}{}{}",
                first[0].trim_end(),
                separator,
                second[0].trim_start()
            )])
        }
        Err(error) => Err(error),
    }
}

fn translate_model_chunk(
    texts: &[String],
    request: &BatchRequest<'_>,
) -> Result<Vec<String>, ModelError> {
    let payload = json!(
        texts
            .iter()
            .enumerate()
            .map(|(id, text)| json!({"id": id, "text": text}))
            .collect::<Vec<_>>()
    );
    let prompt = ProcessingRequest::layer(payload.to_string(), request.target.to_string());
    let prepared = provider::prepare(&prompt, request.settings, request.api_key, TIMEOUT)?;
    let mut reply = String::new();
    provider::send(&prepared, request.cancel, None, &mut |delta| {
        reply.push_str(delta)
    })?;
    let mut values = parse_reply(&reply, texts.len());
    if values.len() != texts.len() || values.iter().any(|value| value.trim().is_empty()) {
        return Err(ModelError::UnexpectedResponse(
            "模型没有按编号返回全部段落。".to_string(),
        ));
    }
    let chinese = Lang::from_name(request.target) == Some(Lang::ZhCn);
    for (source, value) in texts.iter().zip(&mut values) {
        if crate::terminology::is_literal(source) {
            value.clone_from(source);
        } else if chinese {
            crate::terminology::polish_research(source, value);
        }
    }
    Ok(values)
}

fn translate_with_service(
    texts: &[String],
    request: &BatchRequest<'_>,
    on_batch: &mut dyn FnMut(usize, Vec<String>),
) -> Result<(), BatchError> {
    let definition = request
        .settings
        .translate_service_definition()
        .ok_or_else(|| BatchError::Message("没有配置翻译服务".to_string()))?;
    if definition.kind != ServiceKind::Translate {
        return Err(BatchError::Message("配置的翻译服务不可用".to_string()));
    }
    let entry = request
        .settings
        .service_entry(ServiceKind::Translate, definition.id);
    let target = Lang::from_name(request.target)
        .filter(|lang| *lang != Lang::Auto)
        .ok_or_else(|| BatchError::Message("这个服务不支持目标语言".to_string()))?;
    // Only independent service calls can share an answer. A model sees the
    // surrounding passages as context, so the same words may translate differently.
    let repeated: HashMap<_, OnceLock<_>> = {
        let mut seen = HashSet::new();
        texts
            .iter()
            .filter(|text| !seen.insert(text.as_str()))
            .map(|text| (text.as_str(), OnceLock::new()))
            .collect()
    };
    translate_ordered(
        texts,
        if definition.ollama_model().is_some() {
            // Keep one context in memory while translating a local document.
            1
        } else {
            SERVICE_CONCURRENCY
        },
        request.cancel,
        |text| {
            if text.trim().is_empty() {
                return Ok(vec![text.clone()]);
            }
            let translate_one = || {
                let detected = language::detect_lang(&crate::glossary::language_sample(text));
                if detected == Some(target) {
                    return Ok(text.clone());
                }
                let source = detected.unwrap_or(Lang::Auto);
                let result = translate::translate_with_cancel(
                    definition,
                    &entry,
                    request.secrets,
                    text,
                    source,
                    target,
                    request.settings.custom_translation_prompt(),
                    request.cancel,
                )
                .map_err(|error| BatchError::Message(error.explanation()))?;
                if result.text.trim().is_empty() {
                    return Err(BatchError::Message("服务没有返回译文".to_string()));
                }
                Ok(result.text)
            };
            let value = match repeated.get(text.as_str()) {
                Some(slot) => slot.get_or_init(translate_one).clone()?,
                None => translate_one()?,
            };
            Ok(vec![value])
        },
        on_batch,
    )
}

/// Read the layer contract's JSON array. A model that answered with plain text is only
/// trusted when exactly one passage was asked for; anything else would be attached to
/// the wrong paragraph.
pub fn parse_reply(reply: &str, expected: usize) -> Vec<String> {
    let mut text = reply.trim();
    if text.starts_with("```") {
        text = text.trim_start_matches("```json").trim_start_matches("```");
        text = text.trim_end_matches("```").trim();
    }
    let fallback = || {
        if expected == 1 && !text.is_empty() {
            vec![text.to_string()]
        } else {
            Vec::new()
        }
    };
    let Some(start) = text.find('[') else {
        return fallback();
    };
    let Some(end) = text.rfind(']').filter(|&end| end > start) else {
        return fallback();
    };
    let slice = &text[start..=end];
    let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(slice) else {
        return fallback();
    };
    let mut translations = vec![String::new(); expected];
    for item in items {
        let Some(id) = item
            .get("id")
            .and_then(serde_json::Value::as_u64)
            .and_then(|id| usize::try_from(id).ok())
        else {
            continue;
        };
        let Some(value) = item.get("text").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if let Some(slot) = translations.get_mut(id) {
            *slot = value.to_string();
        }
    }
    translations
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_jobs_publish_in_source_order_with_the_right_offsets() {
        let (sent, received) = std::sync::mpsc::channel();
        let received = std::sync::Mutex::new(received);
        let mut output = Vec::new();
        translate_ordered(
            &[0, 1, 2],
            2,
            &AtomicBool::new(false),
            |index| {
                match index {
                    0 => {
                        // The first batch can only finish when the second has started.
                        received
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(3))
                            .unwrap();
                        Ok(vec!["A".into(), "B".into()])
                    }
                    1 => {
                        sent.send(()).unwrap();
                        Ok(vec!["C".into()])
                    }
                    _ => Ok(vec!["D".into()]),
                }
            },
            &mut |start, texts| output.push((start, texts.concat())),
        )
        .unwrap();
        assert_eq!(output, [(0, "AB".into()), (2, "C".into()), (3, "D".into())]);
    }

    #[test]
    fn cancellation_discards_pending_results_and_stops_the_next_window() {
        let cancel = AtomicBool::new(false);
        let mut published = Vec::new();
        let result = translate_ordered(
            &[0, 1, 2, 3],
            2,
            &cancel,
            |index| {
                assert!(*index < 2);
                Ok(vec![index.to_string()])
            },
            &mut |start, _| {
                published.push(start);
                cancel.store(true, Ordering::Relaxed);
            },
        );
        assert_eq!(result, Err(BatchError::Cancelled));
        assert_eq!(published, [0]);
    }

    #[test]
    fn failure_preserves_the_completed_prefix_and_stops_new_requests() {
        let mut output = Vec::new();
        let result = translate_ordered(
            &[0, 1, 2, 3],
            2,
            &AtomicBool::new(false),
            |index| match index {
                0 => Ok(vec!["translated".into()]),
                1 => Err(BatchError::Message("service busy".into())),
                _ => panic!("started a new batch after failure"),
            },
            &mut |_, texts| output.extend(texts),
        );
        assert_eq!(result, Err(BatchError::Message("service busy".into())));
        assert_eq!(output, ["translated"]);
    }

    #[test]
    fn batches_respect_both_the_character_budget_and_the_block_count() {
        let texts: Vec<String> = (0..30).map(|index| format!("text {index}")).collect();
        let ranges = batches(&texts);
        assert_eq!(ranges.first(), Some(&(0, 24)));
        assert_eq!(ranges.last(), Some(&(24, 30)));
        assert_eq!(
            ranges.iter().map(|(start, end)| end - start).sum::<usize>(),
            30
        );
    }

    #[test]
    fn one_long_passage_gets_a_batch_of_its_own() {
        let texts = vec!["a".repeat(BATCH_CHARS + 1), "short".to_string()];
        assert_eq!(batches(&texts), vec![(0, 1), (1, 2)]);
    }

    #[test]
    fn parses_a_numbered_reply_and_keeps_the_order() {
        let reply = r#"```json
[{"id":1,"text":"第二段"},{"id":0,"text":"第一段"}]
```"#;
        assert_eq!(
            parse_reply(reply, 2),
            vec!["第一段".to_string(), "第二段".to_string()]
        );
    }

    #[test]
    fn malformed_array_delimiters_do_not_panic() {
        assert!(parse_reply("] broken [", 2).is_empty());
    }

    #[test]
    fn plain_text_is_only_accepted_for_one_passage() {
        assert_eq!(parse_reply("你好", 1), vec!["你好".to_string()]);
        assert_eq!(parse_reply("[注] 你好", 1), vec!["[注] 你好".to_string()]);
        assert!(parse_reply("你好", 2).is_empty());
        assert!(parse_reply("[注] 你好", 2).is_empty());
    }

    #[test]
    fn translate_ordered_handles_zero_limit_without_panicking() {
        let mut output = Vec::new();
        translate_ordered(
            &[0, 1],
            0,
            &AtomicBool::new(false),
            |index| Ok(vec![index.to_string()]),
            &mut |start, values| output.push((start, values)),
        )
        .unwrap();
        assert_eq!(output, vec![(0, vec!["0".into()]), (1, vec!["1".into()])]);
    }
}
