//! Match against the original text. Backends receive only opaque placeholders,
//! and the UI never publishes an unfinished or damaged substitution.
use ribotran_core::Settings;
use ribotran_core::batch::{BatchError, BatchRequest};
use ribotran_core::glossary::{EnglishSpelling, Matcher, Prepared, Term};
use ribotran_core::language::Lang;
use std::sync::{Arc, atomic::Ordering};

/// One immutable plan per result, including parallel answers. Keep partial
/// model tokens separate from the visible, copyable text until validated.
#[derive(Clone, Debug, Default)]
pub(crate) struct PanelTerms {
    entries: Arc<[Term]>,
    target: Option<Lang>,
    spelling: EnglishSpelling,
    plan: Option<Arc<Prepared>>,
    pub stream: String,
}

impl PanelTerms {
    pub fn new(settings: &Settings, target: Option<Lang>, text: &str) -> Self {
        let entries = &settings.glossary[..];
        let plan = target.and_then(|lang| Matcher::new(entries, lang).prepare(text));
        Self {
            target,
            spelling: settings.english_spelling.for_target(target),
            entries: entries.into(),
            plan: plan.map(Arc::new),
            stream: String::new(),
        }
    }

    pub fn changed(&self, settings: &Settings) -> bool {
        self.entries.as_ref() != settings.glossary
            || self.spelling != settings.english_spelling.for_target(self.target)
    }

    pub fn wait_for_completion(&self) -> bool {
        self.plan.is_some() || !self.spelling.original()
    }

    pub fn plan(&self) -> Option<&Prepared> {
        self.plan.as_deref()
    }

    pub fn restore(&self, text: String) -> Result<String, String> {
        let text = self.spelling.apply(text);
        match self.plan() {
            Some(plan) => plan.restore(&text),
            None => Ok(text),
        }
    }
}

type Publish<'a> = dyn FnMut(usize, Vec<String>) + 'a;

pub(crate) fn translate_batch(
    texts: &[String],
    request: &BatchRequest<'_>,
    on_batch: &mut Publish<'_>,
) -> Result<(), BatchError> {
    if request.cancel.load(Ordering::Acquire) {
        return Err(BatchError::Cancelled);
    }
    translate_with_terms(
        texts,
        request.settings,
        request.target,
        |texts, receive| crate::local_ai::translate_batch(texts, request, receive),
        on_batch,
    )
}

/// Resolve exact matches before requesting any credentials or starting an engine.
pub(crate) fn translate_with_terms(
    texts: &[String],
    settings: &Settings,
    target: &str,
    translate: impl FnOnce(&[String], &mut Publish<'_>) -> Result<(), BatchError>,
    on_batch: &mut Publish<'_>,
) -> Result<(), BatchError> {
    if let Some(target) = Lang::from_name(target)
        && (!settings.glossary.is_empty() || !settings.english_spelling.original())
    {
        let matcher = Matcher::new(&settings.glossary, target);
        let spelling = settings.english_spelling.for_target(Some(target));
        if !matcher.is_empty() || !spelling.original() {
            return with_terms(texts, matcher, spelling, translate, on_batch);
        }
    }
    translate(texts, on_batch)
}

fn with_terms(
    texts: &[String],
    matcher: Matcher<'_>,
    spelling: EnglishSpelling,
    translate: impl FnOnce(&[String], &mut Publish<'_>) -> Result<(), BatchError>,
    on_batch: &mut Publish<'_>,
) -> Result<(), BatchError> {
    let mut pending = Vec::new();
    let mut positions = Vec::new();
    let mut answers = vec![None; texts.len()];
    for (index, text) in texts.iter().enumerate() {
        let mut plan = matcher.prepare(text);
        if let Some(value) = plan.as_ref().and_then(Prepared::local) {
            answers[index] = Some(value);
            continue;
        }
        pending.push(match &mut plan {
            Some(p) => std::mem::take(&mut p.masked),
            None => text.clone(),
        });
        positions.push((index, plan));
    }
    // A local answer may fall anywhere inside a remote batch. Publish only a
    // consecutive run so that document IDs and overlay rectangles stay aligned.
    let mut cursor = 0;
    let mut flush = |answers: &mut [Option<String>]| {
        let start = cursor;
        let mut values = Vec::new();
        while let Some(value) = answers.get_mut(cursor).and_then(Option::take) {
            values.push(value);
            cursor += 1;
        }
        if !values.is_empty() {
            on_batch(start, values);
        }
    };
    flush(&mut answers);
    if pending.is_empty() {
        return Ok(());
    }
    let mut error = None;
    translate(&pending, &mut |start, values| {
        if error.is_some() {
            return;
        }
        for (offset, text) in values.into_iter().enumerate() {
            let Some((index, plan)) = positions.get(start + offset) else {
                error = Some("译文段落数量与原文不符。".to_string());
                return;
            };
            let text = spelling.apply(text);
            answers[*index] = Some(match plan {
                Some(plan) => match plan.restore(&text) {
                    Ok(text) => text,
                    Err(reason) => {
                        error = Some(format!("第 {} 段：{reason}", index + 1));
                        return;
                    }
                },
                None => text,
            });
        }
        flush(&mut answers);
    })?;
    if let Some(message) = error {
        return Err(BatchError::Message(message));
    }
    if cursor != texts.len() {
        return Err(BatchError::Message("译文段落数量与原文不符。".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ribotran_core::glossary::parse;

    #[test]
    fn masked_batches_keep_order_and_exclude_private_names() {
        let terms = parse("Plover = 鸻\nreview = 评审", "zh").unwrap();
        let texts = ["Plover", "Review Plover before Friday", "review", "Done"].map(str::to_owned);
        let mut output = Vec::new();
        with_terms(
            &texts,
            Matcher::new(&terms, Lang::ZhCn),
            EnglishSpelling::Original,
            |sent, publish| {
                assert_eq!(sent, ["RTTERM0X RTTERM1X before Friday", "Done"]);
                publish(0, vec!["周五前RTTERM0XRTTERM1X".into()]);
                publish(1, vec!["完成".into()]);
                Ok(())
            },
            &mut |index, values| {
                assert_eq!(index, output.len());
                output.extend(values);
            },
        )
        .unwrap();
        assert_eq!(output, ["鸻", "周五前评审鸻", "评审", "完成"]);
        with_terms(
            &texts[..1],
            Matcher::new(&terms, Lang::ZhCn),
            EnglishSpelling::Original,
            |_, _| panic!("exact matches need no engine"),
            &mut |_, values| assert_eq!(values, ["鸻"]),
        )
        .unwrap();
    }

    #[test]
    fn batch_and_panel_honor_manual_wording_over_spelling_preferences() {
        let settings = Settings {
            glossary: parse("颜色 = color", "en").unwrap(),
            english_spelling: EnglishSpelling::British,
            ..Settings::default()
        };
        let panel = PanelTerms::new(&settings, Some(Lang::En), "选颜色");
        assert_eq!(
            panel.restore("favorite RTTERM0X".into()).unwrap(),
            "favourite color"
        );
        let texts = ["颜色".into(), "选颜色".into(), "取消".into()];
        let mut output = vec![];
        with_terms(
            &texts,
            Matcher::new(&settings.glossary, Lang::En),
            settings.english_spelling,
            |sent, publish| {
                assert_eq!(sent, ["选RTTERM0X", "取消"]);
                publish(0, vec!["favorite RTTERM0X".into(), "We canceled.".into()]);
                Ok(())
            },
            &mut |_, values| output.extend(values),
        )
        .unwrap();
        assert_eq!(output, ["color", "favourite color", "We cancelled."]);
    }

    #[test]
    fn lost_terms_stop_publication() {
        let terms = parse("Plover = 鸻", "zh").unwrap();
        let texts = ["Hi Plover".into(), "Hello".into()];
        let error = with_terms(
            &texts,
            Matcher::new(&terms, Lang::ZhCn),
            EnglishSpelling::Original,
            |_, publish| {
                publish(0, vec!["你好".into()]);
                publish(1, vec!["Hello".into()]);
                Ok(())
            },
            &mut |_, _| panic!("never show an incomplete answer"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("第 1 段"));
    }
}
