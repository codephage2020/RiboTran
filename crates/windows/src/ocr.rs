//! On-device text recognition with the Windows OCR engine (`Windows.Media.Ocr`).
//! Images never leave the machine; no model service is involved.

mod mixed;
mod pixels;

use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use regex::Regex;
use ribotran_ocr_layout::Region;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::{OcrEngine, OcrLine};
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows_future::AsyncOperationCompletedHandler;

struct RoGuard(bool);

impl RoGuard {
    fn init() -> Self {
        // WinRT needs an initialized apartment. The GUI and the capture worker call this on
        // different threads; ignoring RPC_E_CHANGED_MODE keeps an existing STA intact.
        let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
        Self(initialized)
    }
}

impl Drop for RoGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { RoUninitialize() };
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    #[error("找不到图片：{0}")]
    Missing(String),
    #[error("无法读取图片")]
    Unreadable,
    #[error("文字识别失败：{0}")]
    Failed(String),
}

fn validate_image_dimensions(width: u32, height: u32, limit: u32) -> Result<usize, OcrError> {
    if width == 0 || height == 0 {
        return Err(OcrError::Unreadable);
    }
    if width > limit || height > limit {
        return Err(OcrError::Failed(format!(
            "图片超过系统 OCR 的 {limit} 像素上限"
        )));
    }
    // File and capture inputs bypass the API's base64 image size check.
    let pixels = u64::from(width) * u64::from(height);
    if pixels > 24_000_000 {
        return Err(OcrError::Failed(
            "图片过大，请缩小到 2400 万像素以内。".into(),
        ));
    }
    usize::try_from(pixels * 4).map_err(|_| OcrError::Unreadable)
}

fn create_engine() -> Result<OcrEngine, OcrError> {
    // Chinese first: the interface and most screenshots are Chinese, and the user-profile
    // engine on an English Windows would quietly return an English recogniser.
    let mut fallback = None;
    if let Ok(languages) = OcrEngine::AvailableRecognizerLanguages() {
        let count = languages.Size().unwrap_or(0);
        for index in 0..count {
            let Ok(language) = languages.GetAt(index) else {
                continue;
            };
            let tag = language
                .LanguageTag()
                .map(|tag| tag.to_string())
                .unwrap_or_default();
            let Ok(engine) = OcrEngine::TryCreateFromLanguage(&language) else {
                continue;
            };
            if mixed::language_is(&tag, "zh") {
                return Ok(engine);
            }
            fallback.get_or_insert(engine);
        }
    }
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }
    if let Some(engine) = fallback {
        return Ok(engine);
    }
    Err(OcrError::Failed(
        "系统没有安装可用的 OCR 语言包（设置 → 时间和语言 → 语言 → 可选功能）".to_string(),
    ))
}

// Use an already installed English pack only alongside a Chinese recognizer.
// Keep the user-profile fallback intact on systems with other languages.
fn english_engine(primary: &OcrEngine) -> Option<OcrEngine> {
    let tag = primary.RecognizerLanguage().ok()?.LanguageTag().ok()?;
    if !mixed::language_is(&tag.to_string(), "zh") {
        return None;
    }
    let languages = OcrEngine::AvailableRecognizerLanguages().ok()?;
    (0..languages.Size().ok()?).find_map(|i| {
        let language = languages.GetAt(i).ok()?;
        let tag = language.LanguageTag().ok()?;
        if mixed::language_is(&tag.to_string(), "en") {
            OcrEngine::TryCreateFromLanguage(&language).ok()
        } else {
            None
        }
    })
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

// Wake immediately on WinRT completion, checking the stop flag during long runs.
fn wait_for_ocr(
    done: mpsc::Receiver<()>,
    cancel: &AtomicBool,
    request_cancel: impl FnOnce(),
) -> Result<(), OcrError> {
    loop {
        if let Err(stopped) = check_active(cancel) {
            request_cancel();
            return Err(stopped);
        }
        match done.recv_timeout(Duration::from_millis(25)) {
            Ok(()) => return check_active(cancel),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(OcrError::Failed("系统识别已中断。".into()));
            }
        }
    }
}

pub fn recognize_bytes_with_cancel(bytes: &[u8], cancel: &AtomicBool) -> Result<String, OcrError> {
    let text = match recognize_page(bytes, cancel)? {
        Page::Native(text) => text,
        Page::Regions(regions, _) => ribotran_ocr_layout::render(regions),
    };
    check_active(cancel)?;
    Ok(text)
}

fn recognize_page(bytes: &[u8], cancel: &AtomicBool) -> Result<Page, OcrError> {
    use image::ImageDecoder;
    check_active(cancel)?;
    let decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| OcrError::Unreadable)?
        .into_decoder()
        .map_err(|_| OcrError::Unreadable)?;
    let (width, height) = decoder.dimensions();

    let _ro = RoGuard::init();

    let limit = OcrEngine::MaxImageDimension().unwrap_or(10_000);
    let bytes_needed = validate_image_dimensions(width, height, limit)?;
    check_active(cancel)?;

    let has_alpha = decoder.color_type().has_alpha();
    let mut bgra = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| OcrError::Unreadable)?
        .into_rgba8()
        .into_raw();
    if bgra.len() != bytes_needed {
        return Err(OcrError::Unreadable);
    }
    pixels::prepare(&mut bgra, has_alpha, cancel)?;

    check_active(cancel)?;
    let failed = |error: windows::core::Error| OcrError::Failed(error.to_string());
    let writer = DataWriter::new().map_err(failed)?;
    writer.WriteBytes(&bgra).map_err(failed)?;
    drop(bgra);
    let buffer = writer.DetachBuffer().map_err(failed)?;
    drop(writer);
    check_active(cancel)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
    )
    .map_err(failed)?;
    drop(buffer);

    check_active(cancel)?;
    let engine = create_engine()?;
    let mut page = read_page(&engine, &bitmap, cancel)?;
    if let Page::Regions(regions, angle) = &mut page {
        mixed::refine(regions, cancel, || {
            let Some(english) = english_engine(&engine) else {
                return Ok(None);
            };
            let Page::Regions(page, other_angle) = read_page(&english, &bitmap, cancel)? else {
                return Ok(None);
            };
            Ok(mixed::same_coordinates(*angle, other_angle, width, height, &page).then_some(page))
        })?;
    }
    check_active(cancel)?;
    Ok(page)
}

enum Page {
    Regions(Vec<Region>, f64),
    Native(String),
}

fn read_page(
    engine: &OcrEngine,
    bitmap: &SoftwareBitmap,
    cancel: &AtomicBool,
) -> Result<Page, OcrError> {
    check_active(cancel)?;
    let failed = |error: windows::core::Error| OcrError::Failed(error.to_string());
    let operation = engine.RecognizeAsync(bitmap).map_err(failed)?;
    let (signal, done) = mpsc::channel();
    operation
        .SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
            // A late callback after cancellation owns only its channel sender.
            let _ = signal.send(());
            Ok(())
        }))
        .map_err(failed)?;
    wait_for_ocr(done, cancel, || {
        let _ = operation.Cancel();
    })?;
    let result = operation.GetResults().map_err(failed)?;
    drop(operation);
    check_active(cancel)?;
    // OcrResult.Text concatenates lines with spaces, losing paragraph boundaries.
    let lines = result.Lines().map_err(failed)?;
    // Each recognizer reports its own deskewed word coordinates.
    let angle = result
        .TextAngle()
        .and_then(|value| value.Value())
        .unwrap_or(0.);
    let mut regions = Some(Vec::new());
    let mut native = Vec::new();
    for index in 0..lines.Size().map_err(failed)? {
        check_active(cancel)?;
        let line = lines.GetAt(index).map_err(failed)?;
        let text = line.Text().map_err(failed)?.to_string();
        if let Some(page) = &mut regions {
            match native_line_regions(&line, text.trim(), cancel) {
                Some(parts) => page.extend(parts),
                // A partial layout would drop text. Keep every line in native order.
                None => regions = None,
            }
        }
        native.push(text);
    }
    check_active(cancel)?;
    Ok(match regions {
        Some(page) => Page::Regions(page, angle),
        None => Page::Native(
            native
                .iter()
                .map(|line| clean_line(line.trim()))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    })
}

fn native_line_regions(line: &OcrLine, text: &str, cancel: &AtomicBool) -> Option<Vec<Region>> {
    let words = line.Words().ok()?;
    let boxes = (0..words.Size().ok()?).map(|index| {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let word = words.GetAt(index).ok()?;
        let rect = word.BoundingRect().ok()?;
        Some(Region {
            left: rect.X.into(),
            top: rect.Y.into(),
            right: (rect.X + rect.Width).into(),
            bottom: (rect.Y + rect.Height).into(),
            text: word.Text().ok()?.to_string(),
        })
    });
    line_regions(text, boxes)
}

// Slice the original line at wide gutters. Joining word strings would change
// punctuation and the spacing of prices, identifiers and ordinary prose.
fn line_regions(text: &str, words: impl Iterator<Item = Option<Region>>) -> Option<Vec<Region>> {
    let mut parts: Vec<Region> = Vec::new();
    let mut remaining = text;
    let mut start = 0;
    let mut previous_left = 0.0;
    for word in words {
        let word = word?;
        if ![word.left, word.top, word.right, word.bottom]
            .into_iter()
            .all(f64::is_finite)
            || word.left < previous_left
            || word.top < 0.0
            || word.right <= word.left
            || word.bottom <= word.top
            || word.text.trim().is_empty()
        {
            return None;
        }
        previous_left = word.left;
        remaining = remaining.trim_start();
        let offset = text.len() - remaining.len();
        remaining = remaining.strip_prefix(word.text.trim())?;
        if let Some(group) = parts.last_mut() {
            let height = (group.bottom - group.top).max(word.bottom - word.top);
            if word.left - group.right < 2.0 * height {
                group.top = group.top.min(word.top);
                group.right = group.right.max(word.right);
                group.bottom = group.bottom.max(word.bottom);
                continue;
            }
            group.text = clean_line(text[start..offset].trim_end());
            start = offset;
        }
        parts.push(word);
    }
    if !remaining.trim().is_empty() {
        return None;
    }
    parts.last_mut()?.text = clean_line(&text[start..]);
    Some(parts)
}

// The Chinese language pack can split a clock or gate identifier into separate words.
// Keep unrelated numbers, Latin phrases and lists intact.
fn clean_line(line: &str) -> String {
    static CLOCK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b([01]?[0-9]|2[0-3]) *[:：] *([0-5][0-9])\b").unwrap());
    // In English prose the zh-CN engine also reads a full stop after a time
    // as a spaced middle dot. Keep actual separators in schedules and titles.
    static TIME_END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(\b(?i:at|by|until|before|after) (?:[01]?[0-9]|2[0-3]):[0-5][0-9]) +·( +[A-Z]|$)",
        )
        .unwrap()
    });
    static GATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(\bgate +|登机口 *)([a-z](?: *[0-9]){1,3})\b|\b([a-z](?: *[0-9]){1,3})( *登机口)",
        )
        .unwrap()
    });
    let text = collapse_cjk_spaces(line);
    let text = CLOCK.replace_all(&text, "$1:$2");
    let text = TIME_END.replace_all(&text, "$1.$2");
    GATE.replace_all(&text, |caps: &regex::Captures<'_>| {
        if let Some(code) = caps.get(2) {
            format!("{}{}", &caps[1], code.as_str().replace(' ', ""))
        } else {
            format!("{}{}", caps[3].replace(' ', ""), &caps[4])
        }
    })
    .into_owned()
}

fn is_cjk(character: char) -> bool {
    // Fullwidth digits, Latin letters and currency signs can delimit table cells.
    matches!(
        character as u32,
        0x3000..=0x303F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    ) || matches!(character, '，' | '！' | '？' | '：' | '；' | '（' | '）')
}

/// The Windows recognizer separates every Chinese word with a space. Those spaces are
/// not in the image and would be sent to the model as noise, so drop only the ones
/// surrounded by CJK on both sides; Latin word spacing is left alone.
fn collapse_cjk_spaces(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());
    for (index, character) in characters.iter().copied().enumerate() {
        if character == ' '
            && index > 0
            && index + 1 < characters.len()
            && is_cjk(characters[index - 1])
            && is_cjk(characters[index + 1])
        {
            continue;
        }
        output.push(character);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an installed Windows OCR language pack"]
    fn public_winrt_layout() {
        // Only these public fixtures can produce geometry diagnostics.
        let fixtures: [(&str, &[u8]); 2] = [
            (
                "ferry-log",
                include_bytes!("../../../tests/ocr/ferry-log.png"),
            ),
            (
                "workshop-handout",
                include_bytes!("../../../tests/ocr/workshop-handout.jpg"),
            ),
        ];
        for (id, bytes) in fixtures {
            let (width, height) = image::ImageReader::new(std::io::Cursor::new(bytes))
                .with_guessed_format()
                .unwrap()
                .into_dimensions()
                .unwrap();
            let (regions, angle) = match recognize_page(bytes, &AtomicBool::new(false))
                .unwrap_or_else(|_| panic!("WinRT failed on {id}"))
            {
                Page::Regions(regions, angle) => (regions, angle),
                Page::Native(text) => {
                    assert!(!text.trim().is_empty(), "{id}");
                    println!("WinRT layout {id} uses native line order");
                    continue;
                }
            };
            let rendered = ribotran_ocr_layout::render(regions.clone());
            assert!(!rendered.trim().is_empty() && angle.is_finite(), "{id}");
            // Allow for deskewed coordinates and one pixel of rounding.
            let (w, h) = (f64::from(width), f64::from(height));
            let skew = angle.to_radians().sin().abs();
            let mut cells: Vec<_> = rendered.split(['\n', '\t']).collect();
            println!(
                "\nWinRT layout {id} size={width}x{height} angle={angle:.4} count={}",
                regions.len()
            );
            for (index, r) in regions.iter().enumerate() {
                assert!(
                    0.0 <= r.left
                        && r.left < r.right
                        && r.right <= w + h * skew + 1.0
                        && 0.0 <= r.top
                        && r.top < r.bottom
                        && r.bottom <= h + w * skew + 1.0,
                    "{id} invalid bounds at index {index}"
                );
                // One-based rendered position. A joined fragment has no exact slot.
                let slot = cells
                    .iter()
                    .position(|&cell| cell == r.text)
                    .map_or(0, |i| {
                        cells[i] = "";
                        i + 1
                    });
                println!(
                    "WinRT box {id} index={index} slot={slot} ltrb={:.2},{:.2},{:.2},{:.2}",
                    r.left, r.top, r.right, r.bottom
                );
            }
        }
        println!("Verified public WinRT layout bounds");
    }

    fn word(text: &str, left: f64, right: f64) -> Region {
        Region {
            left,
            top: 10.0,
            right,
            bottom: 20.0,
            text: text.to_owned(),
        }
    }

    #[test]
    fn splits_wide_gutters_preserving_original_text_and_word_extents() {
        let mut code = word("3141", 22.0, 42.0);
        code.top = 8.0;
        let words = [
            word("INV", 0.0, 17.0),
            word("-", 17.0, 21.0),
            code,
            word("$", 78.0, 82.0),
            word("13.46", 82.0, 108.0),
            word("$", 130.0, 134.0),
            word("13.46", 134.0, 160.0),
        ];
        let parts = line_regions("INV-3141 $13.46 $13.46", words.into_iter().map(Some)).unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].text, "INV-3141");
        assert_eq!(
            (parts[0].left, parts[0].top, parts[0].right, parts[0].bottom),
            (0.0, 8.0, 42.0, 20.0)
        );
        assert_eq!(parts[1].text, "$13.46");
        assert_eq!(parts[2].text, "$13.46");
        assert_eq!((parts[1].left, parts[2].left), (78.0, 130.0));
    }

    #[test]
    fn keeps_native_spacing_inside_groups_and_splits_at_utf8_boundaries() {
        let words = [
            word("总", 0.0, 10.0),
            word("计", 12.0, 22.0),
            word("Batch", 53.0, 78.0),
            word("A", 81.0, 86.0),
            word("1", 90.0, 95.0),
            word("2", 99.0, 104.0),
        ];
        let parts = line_regions("总 计 Batch  A 1 2", words.into_iter().map(Some)).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, "总计");
        assert_eq!(parts[1].text, "Batch  A 1 2");
    }

    #[test]
    fn aligned_cells_keep_chinese_headers_and_prices_in_separate_columns() {
        let mut page = Vec::new();
        for (row, text) in ["商品 数量 金额", "铅笔 10 20.00", "胶带 12 13.80"]
            .into_iter()
            .enumerate()
        {
            let words = text.split_whitespace().enumerate().map(|(column, value)| {
                let x = column as f64 * 45.0;
                let mut cell = word(value, x, x + 25.0);
                cell.top += row as f64 * 16.0;
                cell.bottom += row as f64 * 16.0;
                Some(cell)
            });
            page.extend(line_regions(text, words).unwrap());
        }
        assert_eq!(
            ribotran_ocr_layout::render(page),
            "商品\t数量\t金额\n铅笔\t10\t20.00\n胶带\t12\t13.80"
        );
    }

    #[test]
    fn incomplete_invalid_or_reversed_word_boxes_request_native_order() {
        for words in [
            vec![],
            vec![Some(word("A", 0.0, 4.0)), None],
            vec![Some(word("A", 0.0, 4.0))],
            vec![Some(word("A", 0.0, 4.0)), Some(word("C", 9.0, 14.0))],
            vec![Some(word("A", 0.0, 4.0)), Some(word("B", 9.0, 9.0))],
            vec![Some(word("A", f64::NAN, 4.0)), Some(word("B", 9.0, 14.0))],
            vec![Some(word("A", 9.0, 14.0)), Some(word("B", 0.0, 4.0))],
        ] {
            assert!(line_regions("A B", words.into_iter()).is_none());
        }
    }

    #[test]
    fn a_cancelled_wait_requests_native_stop_and_ignores_late_completion() {
        let (signal, done) = mpsc::channel();
        let mut requested = false;
        let result = wait_for_ocr(done, &AtomicBool::new(true), || requested = true);
        assert!(requested);
        assert!(result.is_err_and(|error| error.to_string().contains("已停止")));
        assert!(signal.send(()).is_err());
    }

    #[test]
    fn completion_before_wait_and_disconnection_are_distinct() {
        let active = AtomicBool::new(false);
        let (signal, done) = mpsc::channel();
        signal.send(()).unwrap();
        wait_for_ocr(done, &active, || panic!("unexpected cancellation")).unwrap();

        let (signal, done) = mpsc::channel();
        drop(signal);
        assert!(wait_for_ocr(done, &active, || panic!("unexpected cancellation")).is_err());
    }

    #[test]
    fn cancellation_precedes_decoding_and_system_ocr() {
        assert!(
            recognize_bytes_with_cancel(&[], &AtomicBool::new(true))
                .is_err_and(|error| error.to_string().contains("已停止"))
        );
    }

    #[test]
    fn keeps_times_and_gate_codes_together_without_joining_unrelated_numbers() {
        assert_eq!(
            clean_line("Gate B 1 2 opens at 08 ： 46."),
            "Gate B12 opens at 08:46."
        );
        assert_eq!(
            clean_line("中 文 航 班 B 1 2 登 机 口"),
            "中文航班 B12 登机口"
        );
        assert_eq!(clean_line("A 1 2 3 · 77 ： 88"), "A 1 2 3 · 77 ： 88");
    }

    #[test]
    fn restores_sentence_breaks_after_times_but_preserves_schedule_separators() {
        assert_eq!(
            clean_line("Boarding starts at 08 ： 45 · Please bring your ID."),
            "Boarding starts at 08:45. Please bring your ID."
        );
        assert_eq!(
            clean_line("Gate B12 opens at 08:46 ·"),
            "Gate B12 opens at 08:46."
        );
        assert_eq!(clean_line("08:45 · Gate B12"), "08:45 · Gate B12");
    }

    #[test]
    fn removes_only_the_spaces_the_recognizer_inserts_between_han() {
        assert_eq!(
            collapse_cjk_spaces("新 的 存储 引擎 logs every write"),
            "新的存储引擎 logs every write"
        );
        assert_eq!(collapse_cjk_spaces("你好， 世界"), "你好，世界");
        assert_eq!(collapse_cjk_spaces("hello world"), "hello world");
    }

    #[test]
    fn fullwidth_identifiers_and_amounts_keep_their_separators() {
        assert_eq!(
            clean_line("编 号 Ａ １２ Ｂ ３４ 金 额 ￥１２．５０ ＄２０．００"),
            "编号 Ａ １２ Ｂ ３４ 金额 ￥１２．５０ ＄２０．００"
        );
        let words = [word("０１", 0.0, 20.0), word("０２", 39.0, 59.0)];
        let parts = line_regions("０１ ０２", words.into_iter().map(Some)).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].text, "０１ ０２");
    }

    #[test]
    fn large_images_respect_both_pixel_budget_and_device_limit() {
        assert_eq!(
            validate_image_dimensions(6000, 4000, 10_000).unwrap(),
            96_000_000
        );
        assert!(
            validate_image_dimensions(6000, 4001, 10_000)
                .is_err_and(|error| error.to_string().contains("2400 万"))
        );
        assert!(validate_image_dimensions(u32::MAX, u32::MAX, u32::MAX).is_err());
        assert!(validate_image_dimensions(1120, 5150, 5149).is_err());
        assert!(validate_image_dimensions(1120, 5150, 5150).is_ok());
    }

    #[test]
    fn validates_image_dimensions_before_decoding() {
        assert_eq!(
            validate_image_dimensions(800, 600, 10_000).unwrap(),
            800 * 600 * 4
        );
        assert!(matches!(
            validate_image_dimensions(0, 100, 10_000),
            Err(OcrError::Unreadable)
        ));
        assert!(matches!(
            validate_image_dimensions(10_001, 100, 10_000),
            Err(OcrError::Failed(_))
        ));
    }
}
