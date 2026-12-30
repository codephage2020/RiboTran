//! Text recognition with PP-OCR models that run here, through the pure Rust `rten` engine.
//!
//! The models come from the RapidOCR collection on ModelScope. They are downloaded once into
//! the app data directory, and from then on a screenshot never leaves the machine.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, TryLockError};
use std::time::Duration;

use ribotran_ocr_layout::Region;
use sha2::{Digest, Sha256};

use crate::translate::{ServiceError, check_active, download_model};

/// Validate the detector, recognizer and dictionary together before loading them.
const FILES: &[(&str, &str, &str)] = &[
    (
        "det.onnx",
        "onnx%2FPP-OCRv6%2Fdet%2FPP-OCRv6_det_tiny.onnx",
        "f42c0fbd294d95eac1a550e131b277dac97462c8025fa4b6c3cec1b7894bd3d5",
    ),
    (
        "rec.onnx",
        "onnx%2FPP-OCRv6%2Frec%2FPP-OCRv6_rec_tiny.onnx",
        "e16e242de5937ad92609223f19bc2aff3727ee40b095f996907c24749bad251b",
    ),
    (
        "dict.txt",
        "paddle%2FPP-OCRv6%2Frec%2FPP-OCRv6_rec_tiny%2Fppocrv6_tiny_dict.txt",
        "c5cbe34ef40c29c4df07ed012bf96569cb69a2d2a01a07027e9f13cb832bd9cd",
    ),
];

/// A few megabytes on a slow connection needs more than the request timeout.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

const BASE: &str =
    "https://www.modelscope.cn/api/v1/models/RapidAI/RapidOCR/repo?Revision=master&FilePath=";

pub fn models_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("RiboTran")
        .join("models")
        .join("ppocrv6-tiny")
}

// RustO reuses mutable inference buffers. Serialize access and leave the slot empty
// on a failed setup so a later request can retry without restarting the application.
static ENGINE: Mutex<Option<rusto::RustO>> = Mutex::new(None);

fn load(download_missing: bool, cancel: &AtomicBool) -> Result<rusto::RustO, ServiceError> {
    let dir = ensure_models(download_missing, cancel)?;
    check_active(cancel)?;
    rusto::RustO::initialize(rusto::InitializeConfig::ppv6(
        dir.join("det.onnx"),
        dir.join("rec.onnx"),
        dir.join("dict.txt"),
    ))
    .map_err(|_| ServiceError::Decode("本机 OCR 启动失败，请检查识别模型文件。".into()))
}

/// Verify the cache without creating directories, downloading or warming the engine.
pub fn check_files() -> Result<(), ServiceError> {
    ensure_models(false, &AtomicBool::new(false)).map(|_| ())
}

fn with_engine<T>(
    download_missing: bool,
    cancel: &AtomicBool,
    run: impl FnOnce(&mut rusto::RustO) -> T,
) -> Result<T, ServiceError> {
    // A first run can be downloading a model. A newer request that was
    // cancelled while queued must not wait for the entire download.
    let mut slot = loop {
        check_active(cancel)?;
        match ENGINE.try_lock() {
            Ok(slot) => break slot,
            Err(TryLockError::Poisoned(error)) => break error.into_inner(),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    check_active(cancel)?;
    let engine = match slot.as_mut() {
        Some(engine) => engine,
        None => slot.insert(load(download_missing, cancel)?),
    };
    check_active(cancel)?;
    Ok(run(engine))
}

pub fn prepare(download_missing: bool) -> Result<(), ServiceError> {
    with_engine(download_missing, &AtomicBool::new(false), |_| ())
}

pub fn recognize(image: &[u8]) -> Result<String, ServiceError> {
    recognize_with_cancel(image, &AtomicBool::new(false))
}

pub(crate) fn recognize_with_cancel(
    image: &[u8],
    cancel: &AtomicBool,
) -> Result<String, ServiceError> {
    check_active(cancel)?;
    let result = with_engine(true, cancel, |engine| {
        let source = rusto::ImageSource::Bytes(image.to_vec());
        engine.detect_text(&source, &rusto::OcrRunOptions::default())
    })?
    .map_err(|error| {
        ServiceError::Decode(
            match error {
                rusto::EngineError::ImageError(_) => {
                    "无法读取图片，请使用有效的 PNG 或 JPEG 文件。"
                }
                _ => "本机 OCR 处理失败，请检查识别模型或更换图片。",
            }
            .into(),
        )
    })?;
    check_active(cancel)?;
    let text = render_result(result);
    check_active(cancel)?;
    if text.is_empty() {
        return Err(ServiceError::Decode(
            "本机 OCR 没有识别到文字。".to_string(),
        ));
    }
    Ok(text)
}

fn render_result(result: rusto::DetectTextResult) -> String {
    match result {
        rusto::DetectTextResult::Structured(items) => {
            // RustO returns line segments in row order. Keep their original pixel
            // bounds so the shared layout can distinguish columns from tables.
            let regions = items
                .into_iter()
                .map(|item| {
                    let frame = item.frame;
                    Region {
                        left: frame.left.into(),
                        top: frame.top.into(),
                        right: (frame.left + frame.width).into(),
                        bottom: (frame.top + frame.height).into(),
                        text: item.text.trim().to_owned(),
                    }
                })
                .collect();
            ribotran_ocr_layout::render(regions)
        }
        rusto::DetectTextResult::Spatial(text) => text.trim().to_owned(),
    }
}

fn valid(bytes: &[u8], expected: &str) -> bool {
    format!("{:x}", Sha256::digest(bytes)) == expected
}

fn ensure_models(download_missing: bool, cancel: &AtomicBool) -> Result<PathBuf, ServiceError> {
    let dir = models_dir();
    for (name, path, digest) in FILES {
        check_active(cancel)?;
        let file = dir.join(name);
        if file
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() <= 8 * 1024 * 1024)
            && std::fs::read(&file).is_ok_and(|bytes| valid(&bytes, digest))
        {
            continue;
        }
        if !download_missing {
            return Err(ServiceError::Decode(
                "请先在设置的「截图」中准备 Rapid OCR 模型。".into(),
            ));
        }
        check_active(cancel)?;
        std::fs::create_dir_all(&dir).map_err(|_| {
            ServiceError::Decode("无法创建 OCR 模型目录，请检查存储位置和写入权限。".into())
        })?;
        check_active(cancel)?;
        download(&format!("{BASE}{path}"), &file, digest)?;
    }
    Ok(dir)
}

/// Write beside the target and rename, so an interrupted download never looks complete.
fn download(url: &str, file: &Path, digest: &str) -> Result<(), ServiceError> {
    let bytes = download_model(url, DOWNLOAD_TIMEOUT).map_err(|error| {
        ServiceError::Decode(match error {
            ServiceError::Http { status: 404, .. } => {
                "下载 OCR 模型失败，找不到模型文件，请检查应用更新。".into()
            }
            _ => format!("下载 OCR 模型失败：{}", error.explanation()),
        })
    })?;
    if !valid(&bytes, digest) {
        return Err(ServiceError::Decode(format!(
            "OCR 模型 {} 校验失败，请检查网络或更新应用。",
            file.file_name().unwrap_or_default().to_string_lossy()
        )));
    }
    write_model_file(file, &bytes)
}

fn write_model_file(file: &Path, bytes: &[u8]) -> Result<(), ServiceError> {
    let dir = file
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut partial = tempfile::NamedTempFile::new_in(dir).map_err(|_| {
        ServiceError::Decode("无法写入 OCR 模型，请检查磁盘空间和写入权限。".into())
    })?;
    partial
        .write_all(bytes)
        .and_then(|()| partial.as_file().sync_all())
        .map_err(|_| {
            ServiceError::Decode("无法写入 OCR 模型，请检查磁盘空间和写入权限。".into())
        })?;
    partial
        .persist(file)
        .map_err(|_| ServiceError::Decode("无法保存 OCR 模型，请检查目录权限。".into()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(left: f32, top: f32, width: f32, text: &str) -> rusto::TextResult {
        let right = left + width;
        let bottom = top + 10.0;
        let box_points = [(left, top), (right, top), (right, bottom), (left, bottom)];
        rusto::TextResult {
            text: text.to_owned(),
            score: 1.0,
            frame: rusto::Frame::from_points(&box_points),
            box_points,
        }
    }

    #[test]
    fn interleaved_paragraphs_read_down_each_column() {
        let mut items = Vec::new();
        for row in 0..4 {
            let top = row as f32 * 15.0;
            items.push(segment(8.0, top, 115.0, &format!("Left column {row}")));
            items.push(segment(152.0, top, 115.0, &format!("Right column {row}")));
        }
        assert_eq!(
            render_result(rusto::DetectTextResult::Structured(items)),
            "Left column 0\nLeft column 1\nLeft column 2\nLeft column 3\n\
             Right column 0\nRight column 1\nRight column 2\nRight column 3"
        );
    }

    #[test]
    fn aligned_invoice_rows_keep_prices_with_their_identifiers() {
        let mut items = Vec::new();
        for (row, cells) in [
            [" 编号 ", "Description", "金额"],
            ["BK-137", "Oak  bookends", "$13.46"],
            ["LT-852", "Reading light", "$128.00"],
        ]
        .into_iter()
        .enumerate()
        {
            for (column, text) in cells.into_iter().enumerate() {
                items.push(segment(
                    column as f32 * 120.0,
                    row as f32 * 18.0,
                    80.0,
                    text,
                ));
            }
        }
        assert_eq!(
            render_result(rusto::DetectTextResult::Structured(items)),
            "编号\tDescription\t金额\nBK-137\tOak  bookends\t$13.46\nLT-852\tReading light\t$128.00"
        );
    }

    #[test]
    fn unavailable_bounds_and_formatted_text_keep_native_order() {
        let items = vec![
            segment(15.0, 45.0, 20.0, " first "),
            segment(0.0, 6.0, 0.0, "second"),
            segment(5.0, 8.0, 20.0, "  "),
        ];
        assert_eq!(
            render_result(rusto::DetectTextResult::Structured(items)),
            "first\nsecond"
        );
        assert_eq!(
            render_result(rusto::DetectTextResult::Spatial("  X\tY\nA\tB\n".into())),
            "X\tY\nA\tB"
        );
    }

    #[test]
    fn cancellation_precedes_automatic_model_downloads_and_inference() {
        let cancel = AtomicBool::new(true);
        assert!(
            ensure_models(true, &cancel)
                .unwrap_err()
                .explanation()
                .contains("已停止")
        );
        assert!(
            recognize_with_cancel(&[], &cancel)
                .unwrap_err()
                .explanation()
                .contains("已停止")
        );
    }

    #[test]
    fn cancelled_request_does_not_wait_for_an_active_download() {
        let busy = ENGINE.lock().unwrap();
        let cancel = AtomicBool::new(false);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let stopped = with_engine(false, &cancel, |_| ())
                    .is_err_and(|e| e.explanation().contains("已停止"));
                tx.send(stopped).unwrap();
            });
            assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
            cancel.store(true, std::sync::atomic::Ordering::Release);
            let result = rx.recv_timeout(Duration::from_secs(2));
            drop(busy);
            assert_eq!(result, Ok(true));
        });
    }

    #[test]
    fn the_models_live_under_the_app_data_directory() {
        let dir = models_dir();
        assert!(dir.ends_with("RiboTran/models/ppocrv6-tiny"));
    }

    #[test]
    fn every_model_file_has_a_repository_path() {
        assert_eq!(FILES.len(), 3);
        assert_eq!(
            FILES.iter().map(|(name, ..)| *name).collect::<Vec<_>>(),
            ["det.onnx", "rec.onnx", "dict.txt"]
        );
        for (_, _, digest) in FILES {
            assert_eq!(digest.len(), 64);
            assert!(!valid(&[0; 4096], digest));
        }
    }

    #[test]
    fn model_writes_replace_atomically_without_leaving_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dict.txt");
        write_model_file(&target, b"hello model").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"hello model");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
