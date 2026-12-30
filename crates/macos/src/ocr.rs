//! On-device text recognition with Vision. Images never leave the Mac.

mod cells;
mod detail;
mod inline;
mod labels;
mod layout;
mod scroll;
mod tails;
mod terms;
use image::GrayImage;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
};

#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    #[error("找不到图片：{0}")]
    Missing(String),
    #[error("无法读取图片")]
    Unreadable,
    #[error("文字识别失败：{0}")]
    Failed(String),
}

pub fn recognize_text(path: &Path) -> Result<String, OcrError> {
    if !path.exists() {
        return Err(OcrError::Missing(path.display().to_string()));
    }
    recognize_bytes(&std::fs::read(path).map_err(|_| OcrError::Unreadable)?)
}

pub fn recognize_bytes(bytes: &[u8]) -> Result<String, OcrError> {
    recognize_bytes_with_cancel(bytes, &AtomicBool::new(false))
}

fn check_active(cancel: &AtomicBool) -> Result<(), OcrError> {
    if cancel.load(Ordering::Acquire) {
        return Err(OcrError::Failed("识别已停止。".into()));
    }
    Ok(())
}

pub fn recognize_bytes_with_cancel(bytes: &[u8], cancel: &AtomicBool) -> Result<String, OcrError> {
    // Bound peak memory by admitting one page before decoding any of its
    // pixels. A queued request can be stopped even during model warm-up.
    let mut ready = acquire(&VISION_READY, cancel)?;
    objc2::rc::autoreleasepool(|_| {
        let pixels = layout::load_pixels(bytes);
        check_active(cancel)?;
        // Give Vision vertical context for small glyphs in a wide banner.
        let padded = pixels.as_ref().and_then(layout::pad_banner);
        let (data, hints) = match &padded {
            Some((canvas, png)) => (png.as_slice(), Some(canvas)),
            None => (bytes, pixels.as_ref()),
        };
        let lines = match hints {
            Some(img) if scroll::needed(img.width(), img.height()) => scroll::read(img, cancel)?,
            _ => recognize(data, hints, cancel)?,
        };
        *ready = true;
        check_active(cancel)?;
        let text = layout::render(lines, hints);
        check_active(cancel)?;
        Ok(text)
    })
}

fn acquire<'a>(
    lock: &'a Mutex<bool>,
    cancel: &AtomicBool,
) -> Result<MutexGuard<'a, bool>, OcrError> {
    loop {
        check_active(cancel)?;
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(error)) => return Ok(error.into_inner()),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
        }
    }
}

// Keep model compilation serial. A real request that wins the race also
// initializes Vision, so a late background job can skip its synthetic pass.
static VISION_READY: Mutex<bool> = Mutex::new(false);

// A small static bilingual sample avoids rendering a full share card on AppKit's
// main thread. Only the primary pass needs to be primed.
const SAMPLE: &[u8] = include_bytes!("ocr/prepare.png");

pub fn warm_up() {
    std::thread::spawn(move || {
        objc2::rc::autoreleasepool(|_| {
            let Ok(mut ready) = VISION_READY.try_lock() else {
                return;
            };
            if *ready {
                return;
            }
            let data = NSData::with_bytes(SAMPLE);
            let handler = VNImageRequestHandler::initWithData_options(
                VNImageRequestHandler::alloc(),
                &data,
                &NSDictionary::new(),
            );
            *ready = read_lines(&handler, Pass::Auto, None, &AtomicBool::new(false)).is_ok();
        })
    });
}

fn recognize(
    data: &[u8],
    pixels: Option<&GrayImage>,
    cancel: &AtomicBool,
) -> Result<Vec<Line>, OcrError> {
    let handler = VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &NSData::with_bytes(data),
        &NSDictionary::new(),
    );
    let mut lines = read_lines(&handler, Pass::Auto, pixels, cancel)?;
    // An English heading on a Chinese page can absorb adjacent Chinese
    // characters as Latin noise. Require two unchanged words as evidence.
    let table = cells::likely_table(&lines);
    let bilingual = lines.iter().any(|l| l.text.chars().any(layout::han))
        && lines
            .iter()
            .any(|l| l.check_language() || terms::labelled_file(&l.text).is_some());
    if (table || bilingual || lines.iter().any(|l| cells::ambiguous_clock(&l.text)))
        && let Ok(zh) = read_lines(&handler, Pass::Chinese, pixels, cancel)
    {
        cells::recheck_values(&mut lines, &zh, |bounds| {
            let mut read = read_lines(&handler, Pass::Row(bounds), None, cancel).ok()?;
            (read.len() == 1).then(|| read.remove(0))
        });
        if bilingual {
            terms::check_file_labels(&handler, &mut lines, &zh, cancel);
            for line in lines.iter_mut().filter(|l| l.check_language()) {
                if let Some(other) = zh.iter().find(|r| r.bounds == line.bounds)
                    && !values(&other.text)
                    && other.text.chars().filter(|&c| layout::han(c)).count() >= 2
                    && same_words(&line.text, &other.text)
                {
                    line.text.clone_from(&other.text);
                }
            }
        }
        if table {
            cells::recheck_codes(&mut lines, &zh, pixels, |bounds| {
                let mut read = read_lines(&handler, Pass::Code(bounds), None, cancel).ok()?;
                (read.len() == 1).then(|| read.remove(0))
            });
            cells::recover(&mut lines, zh);
        }
    }
    if lines
        .iter()
        .any(|l| l.needs_retry() || l.term.is_some() || l.needs_identifier_check())
        && let Ok(retry) = read_lines(&handler, Pass::English, pixels, cancel)
    {
        refine_english(&mut lines, &retry);
        for line in lines.iter_mut().filter(|l| l.term.is_some()).take(2) {
            if let Some(area) = line.term {
                terms::check(&handler, line, area, &retry, cancel);
            }
        }
        // An identifier can have a lower score in a crop even when a second
        // language model agrees on the file name. Keep its original context.
        for line in lines
            .iter_mut()
            .filter(|l| l.needs_identifier_check())
            .take(2)
        {
            if let Ok(result) = read_lines(&handler, Pass::Row(line.bounds), None, cancel)
                && let [candidate] = result.as_slice()
                && (candidate.confidence >= line.confidence
                    || terms::confirmed_file(line, candidate, &retry))
            {
                line.check_letters(&candidate.text);
            }
        }
        if let Some(img) = pixels {
            detail::bilingual(&mut lines, &retry, img, cancel);
        }
    }
    if let Some(img) = pixels {
        if table {
            tails::recheck(&mut lines, |b| {
                let mut roi = read_lines(&handler, Pass::Cell(b), None, cancel).ok()?;
                if roi.len() != 1 {
                    return None;
                }
                Some((roi.remove(0), detail::crop(img, b, 0.45, cancel)?))
            });
        }
        detail::sentences(&mut lines, img, cancel);
        labels::refine(&mut lines, img, cancel);
    }
    check_active(cancel)?;
    Ok(lines)
}

struct Line {
    bounds: CGRect,
    term: Option<CGRect>,
    text: String,
    confidence: f32,
}

impl Line {
    fn is_english_candidate(&self) -> bool {
        self.text.bytes().any(|b| b.is_ascii_alphabetic())
            && self
                .text
                .chars()
                .all(|c| c.is_ascii() || !c.is_alphanumeric())
    }

    fn needs_identifier_check(&self) -> bool {
        self.confidence < 0.7
            && self.text.chars().any(layout::han)
            && self.text.as_bytes().windows(3).any(|w| {
                w[1] == b'_' && w[0].is_ascii_alphanumeric() && w[2].is_ascii_alphanumeric()
            })
    }

    // Keep spacing from the full image. Only accept a small number of
    // same-case substitutions, never insertions or changes to punctuation.
    fn check_letters(&mut self, other: &str) {
        let mut letters = other.chars().filter(|&c| c != ' ');
        let mut changes = 0;
        let mut checked = String::with_capacity(self.text.len());
        for c in self.text.chars() {
            if c == ' ' {
                checked.push(c);
                continue;
            }
            let Some(x) = letters.next() else { return };
            if c != x {
                changes += 1;
                if changes > 2
                    || !(c.is_ascii_uppercase() && x.is_ascii_uppercase()
                        || c.is_ascii_lowercase() && x.is_ascii_lowercase())
                {
                    return;
                }
            }
            checked.push(x);
        }
        if letters.next().is_none() {
            self.text = checked;
        }
    }

    fn check_language(&self) -> bool {
        let caps = self.text.bytes().filter(u8::is_ascii_uppercase).count();
        self.is_english_candidate()
            && !values(&self.text)
            && ((caps >= 5 && caps > self.text.bytes().filter(u8::is_ascii_lowercase).count())
                || self.text.contains(" / "))
    }

    fn needs_retry(&self) -> bool {
        self.confidence < 0.7 && self.is_english_candidate() && !values(&self.text)
    }
}

// Replacing an entire line can silently lose a minus sign, decimal separator,
// unit or identifier even when all digit sequences match.
fn values(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_numeric() || matches!(c, '$' | '€' | '£' | '¥' | '%' | '₹' | '₩'))
}

fn same_words(original: &str, alternate: &str) -> bool {
    fn words(s: &str) -> impl Iterator<Item = &str> {
        s.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| s.len() >= 2)
    }
    let mut source = words(original);
    let mut shared = 0;
    for token in words(alternate) {
        if source.any(|s| s == token) {
            shared += 1;
        }
    }
    shared >= 2
}

// English-first Vision can omit Chinese observations or read them as Latin.
// Match the detector's original rectangles, never the two lists' row numbers.
fn refine_english(lines: &mut [Line], retry: &[Line]) {
    for line in lines.iter_mut().filter(|line| line.needs_retry()) {
        let mut matches = retry.iter().filter(|r| r.bounds == line.bounds);
        if let Some(better) = matches.next()
            && matches.next().is_none()
            && better.confidence > line.confidence
            && better.is_english_candidate()
            && !values(&better.text)
        {
            line.text.clone_from(&better.text);
            line.confidence = better.confidence;
        }
    }
}

enum Pass {
    Auto,
    AutoCpu,
    Labels,
    Row(CGRect),
    Cell(CGRect),
    Code(CGRect),
    Chinese,
    English,
}

impl Pass {
    // Vision occasionally returns this error on the first image after launch.
    // Only the primary request can fall back, keeping retries bounded and local.
    fn retry_on_cpu(&self, domain: &str, code: isize) -> bool {
        matches!(self, Self::Auto) && domain == "TextRecognition.CRImageReaderError" && code == 1
    }
}

fn read_lines(
    handler: &VNImageRequestHandler,
    pass: Pass,
    pixels: Option<&GrayImage>,
    cancel: &AtomicBool,
) -> Result<Vec<Line>, OcrError> {
    check_active(cancel)?;
    let request = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    request.setUsesLanguageCorrection(!matches!(pass, Pass::Labels));
    let simplified = NSString::from_str("zh-Hans");
    let english = NSString::from_str("en-US");
    let languages = if matches!(pass, Pass::English) {
        NSArray::from_slice(&[&*english, &*simplified])
    } else {
        NSArray::from_slice(&[&*simplified, &*english])
    };
    request.setRecognitionLanguages(&languages);
    // Let Vision choose the language per observation in the primary pass.
    request.setAutomaticallyDetectsLanguage(matches!(
        pass,
        Pass::Auto | Pass::AutoCpu | Pass::Labels | Pass::Row(_) | Pass::Cell(_) | Pass::Code(_)
    ));
    if let Pass::Row(mut b) | Pass::Cell(mut b) | Pass::Code(mut b) = pass {
        // Vision returns row coordinates relative to the full input. Add a
        // small margin, clamped to Vision's normalized image rectangle.
        let left = (b.origin.x - b.size.width * 0.02).max(0.);
        let bottom = (b.origin.y - b.size.height * 0.25).max(0.);
        b.size.width = (b.origin.x + b.size.width * 1.02).min(1.) - left;
        b.size.height = (b.origin.y + b.size.height * 1.25).min(1.) - bottom;
        b.origin.x = left;
        b.origin.y = bottom;
        // SAFETY: the request has not been submitted and the region is in bounds.
        unsafe { request.setRegionOfInterest(b) };
    }
    if matches!(pass, Pass::English | Pass::AutoCpu | Pass::Cell(_)) {
        // Avoid a second Neural Engine model compilation on the fallback path.
        // Selecting the main compute stage alone still compiles it on macOS.
        // SAFETY: this request is local and has not been submitted to Vision.
        #[allow(deprecated)]
        unsafe {
            request.setUsesCPUOnly(true);
        }
    }

    let request_for_perform: Retained<VNRequest> = request.clone().into_super().into_super();
    let requests = NSArray::from_slice(&[&*request_for_perform]);
    check_active(cancel)?;
    if let Err(error) = handler.performRequests_error(&requests) {
        if pass.retry_on_cpu(&error.domain().to_string(), error.code()) {
            return read_lines(handler, Pass::AutoCpu, pixels, cancel);
        }
        return Err(OcrError::Failed(error.localizedDescription().to_string()));
    }

    let Some(results) = request.results() else {
        return Ok(Vec::new());
    };
    let mut lines = Vec::new();
    let mut checks = Vec::new();
    for observation in results.iter() {
        check_active(cancel)?;
        let code = matches!(pass, Pass::Code(_));
        let candidates = observation.topCandidates(if code { 2 } else { 1 });
        let Some(candidate) = candidates.iter().next() else {
            continue;
        };
        let mut text = candidate.string().to_string();
        // The table check verifies the printed stroke and adjacent codes
        // before using an equally likely letter in a cropped identifier.
        if code
            && let Some(rest) = text.strip_prefix('1')
            && let Some(alt) = candidates.iter().nth(1)
            && alt.confidence() == candidate.confidence()
            && alt.string().to_string().strip_prefix('I') == Some(rest)
        {
            text = alt.string().to_string();
        }
        if !text.trim().is_empty() {
            let term = if matches!(pass, Pass::Auto | Pass::AutoCpu)
                && (candidate.confidence() < 0.7 || text.contains(" /"))
            {
                terms::area(&candidate, &text)
            } else {
                None
            };
            if matches!(pass, Pass::Auto | Pass::AutoCpu)
                && pixels.is_some()
                && checks.len() < 4
                && let Some(token) = inline::token(&text, &candidate, &observation)
            {
                checks.push((lines.len(), token));
            }
            let text = layout::spacing(&candidate, &text, pixels);
            lines.push(Line {
                term,
                bounds: unsafe { observation.boundingBox() },
                text,
                confidence: candidate.confidence(),
            });
        }
    }
    if let Some(img) = pixels {
        for (index, token) in checks {
            check_active(cancel)?;
            token.recheck(&mut lines, index, img, handler, cancel);
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};

    #[test]
    fn cancellation_precedes_decoding_and_vision_requests() {
        assert!(
            recognize_bytes_with_cancel(&[], &AtomicBool::new(true))
                .is_err_and(|error| error.to_string().contains("已停止"))
        );
    }

    #[test]
    fn waiting_ocr_can_stop_while_another_page_is_still_running() {
        let lock = Mutex::new(false);
        let held = lock.lock().unwrap();
        let cancel = AtomicBool::new(false);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let stopped =
                    acquire(&lock, &cancel).is_err_and(|e| e.to_string().contains("已停止"));
                tx.send(stopped).unwrap();
            });
            assert!(
                rx.recv_timeout(std::time::Duration::from_millis(30))
                    .is_err()
            );
            cancel.store(true, Ordering::Release);
            let result = rx.recv_timeout(std::time::Duration::from_secs(2));
            drop(held);
            assert_eq!(result, Ok(true));
        });
    }

    #[test]
    fn cold_vision_reader_can_fall_back_only_once() {
        let domain = "TextRecognition.CRImageReaderError";
        assert!(Pass::Auto.retry_on_cpu(domain, 1));
        assert!(!Pass::AutoCpu.retry_on_cpu(domain, 1));
        assert!(!Pass::English.retry_on_cpu(domain, 1));
        assert!(!Pass::Auto.retry_on_cpu(domain, 2));
        assert!(!Pass::Auto.retry_on_cpu("NSCocoaErrorDomain", 1));
    }

    #[test]
    fn warm_up_uses_a_small_decodable_fixture() {
        let image = image::load_from_memory(SAMPLE).unwrap();
        assert!(image.width() * image.height() <= 100_000);
    }

    fn line(x: f64, y: f64, text: &str, confidence: f32) -> Line {
        Line {
            term: None,
            bounds: CGRect::new(CGPoint::new(x, y), CGSize::new(0.4, 0.08)),
            text: text.into(),
            confidence,
        }
    }

    #[test]
    fn english_retry_can_drop_chinese_lines_and_reorder_columns() {
        let mut lines = [
            line(0., 0.8, "图书馆的一天", 0.5),
            line(0., 0.5, "A day at the liorary", 0.5),
            line(0.5, 0.5, "Gate B12", 0.5),
            line(0., 0.2, "本机 OCR", 0.3),
        ];
        refine_english(
            &mut lines,
            &[
                line(0.5, 0.5, "Gate B12", 1.),
                line(0., 0.5, "A day at the library", 1.),
                line(0., 0.2, "AA OCR", 1.),
            ],
        );
        assert_eq!(
            lines.map(|l| l.text),
            [
                "图书馆的一天",
                "A day at the library",
                "Gate B12",
                "本机 OCR"
            ]
        );
    }

    #[test]
    fn whole_line_retries_cannot_change_prices_quantities_or_units() {
        for (original, other) in [
            ("USD -1,234.50", "USD 1,234.50"),
            ("EUR 12.30", "EUR 12,30"),
            ("TOTAL DUE USD 123.45", "TOTAL DUE USD 128.45"),
            ("Dose 2 mg", "Dose 2 g"),
            ("Gate B12", "Gate 12"),
            ("Net cost", "Net cost $"),
        ] {
            let mut lines = [line(0., 0., original, 0.3)];
            assert!(!lines[0].check_language());
            refine_english(&mut lines, &[line(0., 0., other, 1.)]);
            assert_eq!(lines[0].text, original);
        }
    }

    #[test]
    fn ambiguous_or_unreliable_retry_preserves_the_original() {
        for retry in [
            vec![],
            vec![line(0., 0.3, "Gate 12", 1.)],
            vec![line(0., 0., "Gate 12", 0.5)],
            vec![line(0., 0., "Gate 17", 1.)],
            vec![line(0., 0., "门 12", 1.)],
            vec![line(0., 0., "Gate 12", 1.), line(0., 0., "Date 12", 1.)],
        ] {
            let mut original = [line(0., 0., "Gate B12", 0.5)];
            refine_english(&mut original, &retry);
            assert_eq!(original[0].text, "Gate B12");
        }
    }

    #[test]
    fn identifier_check_preserves_spacing_case_and_non_letters() {
        let mut row = line(0., 0., "服务 APP_ID 版本 4", 0.5);
        assert!(row.needs_identifier_check());
        for changed in [
            "服务 App_ID 版本 4",
            "服务 APl_ID 版本 4",
            "服务 API_ID 版本 5",
            "服务 API_ID 版本 4。",
            "服务 API-ID 版本 4",
        ] {
            row.check_letters(changed);
            assert_eq!(row.text, "服务 APP_ID 版本 4");
        }
        row.check_letters("服务API_ID版本4");
        assert_eq!(row.text, "服务 API_ID 版本 4");
        assert!(!line(0., 0., "服务 API_ID", 1.).needs_identifier_check());
        assert!(!line(0., 0., "API_ID", 0.3).needs_identifier_check());
    }

    #[test]
    fn skip_retry_for_confident_text_numbers_and_mixed_lines() {
        for item in [
            line(0., 0., "API_KEY", 0.7),
            line(0., 0., "18:45", 0.3),
            line(0., 0., "系统 OCR", 0.3),
        ] {
            assert!(!item.needs_retry());
        }
    }
}
