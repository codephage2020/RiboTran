//! On-device text recognition with the Windows OCR engine (`Windows.Media.Ocr`).
//! Images never leave the machine; no model service is involved.

use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use regex::Regex;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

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
    usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok()?.checked_mul(w))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(OcrError::Unreadable)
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
                .unwrap_or_default()
                .to_ascii_lowercase();
            let Ok(engine) = OcrEngine::TryCreateFromLanguage(&language) else {
                continue;
            };
            if tag.starts_with("zh") {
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
    validate_image_dimensions(width, height, limit)?;

    let mut bgra = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| OcrError::Unreadable)?
        .into_rgba8()
        .into_raw();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    let writer = DataWriter::new().map_err(|error| OcrError::Failed(error.to_string()))?;
    writer
        .WriteBytes(&bgra)
        .map_err(|error| OcrError::Failed(error.to_string()))?;
    let buffer = writer
        .DetachBuffer()
        .map_err(|error| OcrError::Failed(error.to_string()))?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
    )
    .map_err(|error| OcrError::Failed(error.to_string()))?;

    let engine = create_engine()?;
    check_active(cancel)?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|error| OcrError::Failed(error.to_string()))?
        .get()
        .map_err(|error| OcrError::Failed(error.to_string()))?;
    check_active(cancel)?;
    // OcrResult.Text concatenates lines with spaces, losing paragraph boundaries.
    let failed = |error: windows::core::Error| OcrError::Failed(error.to_string());
    let lines = result.Lines().map_err(failed)?;
    let mut text = Vec::new();
    for index in 0..lines.Size().map_err(failed)? {
        let line = lines
            .GetAt(index)
            .and_then(|line| line.Text())
            .map_err(failed)?;
        text.push(clean_line(line.to_string().trim()));
    }
    Ok(text.join("\n"))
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
    matches!(
        character as u32,
        0x3000..=0x303F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF
    )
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
