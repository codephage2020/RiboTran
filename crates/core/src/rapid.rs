//! Offline recognition with the PP-OCRv6 Tiny files listed in NOTICE.
//! The same verified bytes ship in the CLI and both desktop applications.

mod ascii;
mod cells;
mod prefix;
mod retry;
mod shortcuts;
mod strips;

use std::sync::atomic::AtomicBool;
use std::sync::{LazyLock, Mutex, TryLockError};
use std::time::Duration;

use image::{DynamicImage, ImageDecoder, RgbImage};
use ribotran_ocr_layout::Region;
use sha2::{Digest, Sha256};

use crate::translate::{ServiceError, check_active};

const FILES: &[(&str, &[u8], &str)] = &[
    (
        "det.onnx",
        include_bytes!("../data/ppocrv6-tiny/det.onnx"),
        "f42c0fbd294d95eac1a550e131b277dac97462c8025fa4b6c3cec1b7894bd3d5",
    ),
    (
        "rec.onnx",
        include_bytes!("../data/ppocrv6-tiny/rec.onnx"),
        "e16e242de5937ad92609223f19bc2aff3727ee40b095f996907c24749bad251b",
    ),
    (
        "dict.txt",
        include_bytes!("../data/ppocrv6-tiny/dict.txt"),
        "c5cbe34ef40c29c4df07ed012bf96569cb69a2d2a01a07027e9f13cb832bd9cd",
    ),
];

static ENGINE: Mutex<Option<rusto::RustO>> = Mutex::new(None);

fn valid(bytes: &[u8], expected: &str) -> bool {
    format!("{:x}", Sha256::digest(bytes)) == expected
}

/// Inventory checks read only immutable program data, once per process.
pub fn check_files() -> Result<(), ServiceError> {
    static INTACT: LazyLock<bool> =
        LazyLock::new(|| FILES.iter().all(|(_, bytes, digest)| valid(bytes, digest)));
    if !*INTACT {
        return Err(ServiceError::Decode(
            "内置 OCR 模型校验失败，请重新安装应用。".into(),
        ));
    }
    Ok(())
}

// RustO takes paths and loads the models into memory during initialization.
// Prefer a private, content-addressed cache directory so repeated CLI/MCP
// invocations skip rewriting 6.1 MB on every launch. Fall back to a per-process
// tempdir when the cache directory is unavailable. Image data stays in memory.
fn cached_model_dir(cancel: &AtomicBool) -> Option<std::path::PathBuf> {
    let base = dirs::cache_dir()?
        .join("RiboTran")
        .join("ppocrv6-tiny-f42c0fbd");
    std::fs::create_dir_all(&base).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700));
    }
    for (name, bytes, _) in FILES {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let target = base.join(name);
        let intact = std::fs::metadata(&target)
            .ok()
            .is_some_and(|m| m.is_file() && m.len() == bytes.len() as u64);
        if !intact {
            let mut temp = tempfile::NamedTempFile::new_in(&base).ok()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = temp
                    .as_file()
                    .set_permissions(std::fs::Permissions::from_mode(0o600));
            }
            std::io::Write::write_all(&mut temp, bytes).ok()?;
            temp.persist(&target).ok()?;
        }
    }
    Some(base)
}

fn load(cancel: &AtomicBool) -> Result<rusto::RustO, ServiceError> {
    check_active(cancel)?;
    check_files()?;
    let io_error =
        |_| ServiceError::Decode("无法展开内置 OCR 模型，请检查临时目录权限和可用空间。".into());
    if let Some(dir) = cached_model_dir(cancel) {
        check_active(cancel)?;
        if let Ok(engine) = rusto::RustO::initialize(rusto::InitializeConfig::ppv6(
            dir.join("det.onnx"),
            dir.join("rec.onnx"),
            dir.join("dict.txt"),
        )) {
            check_active(cancel)?;
            return Ok(engine);
        }
    }
    let mut tmp = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = tmp.prefix("ribotran-ocr-").tempdir().map_err(io_error)?;
    for (name, bytes, _) in FILES {
        check_active(cancel)?;
        std::fs::write(dir.path().join(name), bytes).map_err(io_error)?;
    }
    check_active(cancel)?;
    let engine = rusto::RustO::initialize(rusto::InitializeConfig::ppv6(
        dir.path().join("det.onnx"),
        dir.path().join("rec.onnx"),
        dir.path().join("dict.txt"),
    ))
    .map_err(|_| ServiceError::Decode("本机 OCR 启动失败，请检查应用版本。".into()))?;
    check_active(cancel)?;
    Ok(engine)
}

fn with_engine<T>(
    cancel: &AtomicBool,
    run: impl FnOnce(&mut rusto::RustO) -> T,
) -> Result<T, ServiceError> {
    // RustO reuses mutable buffers. Let a queued image stop waiting during
    // initialization or a long inference, before allocating its own raster.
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
        None => slot.insert(load(cancel)?),
    };
    check_active(cancel)?;
    Ok(run(engine))
}

pub fn prepare() -> Result<(), ServiceError> {
    with_engine(&AtomicBool::new(false), |_| ())
}

// A 24 MP RGBA16 PNG would consume 192 MB before conversion. Strip the
// low byte per channel during decode so the raster stays within 96 MB.
fn color8(bytes: &[u8], width: u32, height: u32) -> Option<DynamicImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let size = reader.output_buffer_size()?;
    if size > 96_000_000 {
        return None;
    }
    let mut output = vec![0; size];
    let info = reader.next_frame(&mut output).ok()?;
    if info.width != width || info.height != height || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    match info.color_type {
        png::ColorType::Rgb => {
            RgbImage::from_raw(width, height, output).map(DynamicImage::ImageRgb8)
        }
        png::ColorType::Rgba => {
            image::RgbaImage::from_raw(width, height, output).map(DynamicImage::ImageRgba8)
        }
        _ => None,
    }
}

fn pixels(bytes: &[u8], cancel: &AtomicBool) -> Result<RgbImage, ServiceError> {
    let invalid = || ServiceError::Decode("无法读取图片，请使用有效的 PNG 或 JPEG 文件。".into());
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| invalid())?;
    let decoder = reader.into_decoder().map_err(|_| invalid())?;
    let (width, height) = decoder.dimensions();
    if width == 0
        || height == 0
        || width.max(height) > 16_384
        || u64::from(width) * u64::from(height) > 24_000_000
    {
        return Err(ServiceError::Decode(
            "图片尺寸无效，请将长边限制在 16,384 像素以内，总计最多 2400 万像素。".into(),
        ));
    }
    check_active(cancel)?;
    let image = if matches!(
        decoder.color_type(),
        image::ColorType::Rgb16 | image::ColorType::Rgba16
    ) {
        drop(decoder);
        color8(bytes, width, height).ok_or_else(invalid)?
    } else {
        if decoder.total_bytes() > 96_000_000 {
            return Err(invalid());
        }
        DynamicImage::from_decoder(decoder).map_err(|_| invalid())?
    };
    check_active(cancel)?;
    if !image.color().has_alpha() {
        return Ok(image.into_rgb8());
    }
    let mut rgba = image.into_rgba8();
    if !ribotran_ocr_layout::flatten_alpha(&mut rgba, cancel) {
        return Err(ServiceError::Decode("请求已停止。".into()));
    }
    Ok(DynamicImage::ImageRgba8(rgba).into_rgb8())
}

pub fn recognize(image: &[u8]) -> Result<String, ServiceError> {
    recognize_with_cancel(image, &AtomicBool::new(false))
}

pub(crate) fn recognize_with_cancel(
    image: &[u8],
    cancel: &AtomicBool,
) -> Result<String, ServiceError> {
    let text = with_engine(cancel, |engine| {
        let pixels = pixels(image, cancel)?;
        check_active(cancel)?;
        let mut result = strips::detect(engine, &pixels, cancel)?;
        retry::refine(engine, &pixels, &mut result, cancel);
        prefix::refine(&pixels, &mut result, cancel);
        ascii::refine(engine, &pixels, &mut result, cancel);
        shortcuts::refine(engine, &pixels, &mut result, cancel);
        check_active(cancel)?;
        // Render before unlocking so a queued request cannot overlap this raster.
        Ok::<_, ServiceError>(render_result(result, &pixels))
    })??;
    check_active(cancel)?;
    if text.is_empty() {
        return Err(ServiceError::Decode(
            "本机 OCR 没有识别到文字。".to_string(),
        ));
    }
    Ok(text)
}

fn render_result(result: rusto::DetectTextResult, pixels: &RgbImage) -> String {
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
            ribotran_ocr_layout::render_rgb(regions, pixels.width(), pixels.as_raw())
        }
        rusto::DetectTextResult::Spatial(text) => text.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn segment(left: f32, top: f32, width: f32, text: &str) -> rusto::TextResult {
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
            render_result(
                rusto::DetectTextResult::Structured(items),
                &RgbImage::default()
            ),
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
            render_result(
                rusto::DetectTextResult::Structured(items),
                &RgbImage::default()
            ),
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
            render_result(
                rusto::DetectTextResult::Structured(items),
                &RgbImage::default()
            ),
            "first\nsecond"
        );
        assert_eq!(
            render_result(
                rusto::DetectTextResult::Spatial("  X\tY\nA\tB\n".into()),
                &RgbImage::default()
            ),
            "X\tY\nA\tB"
        );
    }

    #[test]
    fn cancellation_precedes_model_initialization_and_inference() {
        let cancel = AtomicBool::new(true);
        assert!(
            load(&cancel)
                .err()
                .unwrap()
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
    fn cancelled_request_does_not_wait_for_an_active_engine() {
        let busy = ENGINE.lock().unwrap();
        let cancel = AtomicBool::new(false);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let stopped =
                    with_engine(&cancel, |_| ()).is_err_and(|e| e.explanation().contains("已停止"));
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
    fn bundled_models_are_verified_before_loading() {
        assert_eq!(
            FILES.iter().map(|(name, ..)| *name).collect::<Vec<_>>(),
            ["det.onnx", "rec.onnx", "dict.txt"]
        );
        check_files().unwrap();
        for (_, data, digest) in FILES {
            assert!(valid(data, digest));
            assert!(!valid(&data[1..], digest));
        }
    }

    #[test]
    fn transparent_text_is_visible_and_hidden_colors_are_dropped() {
        let mut buf = std::io::Cursor::new(Vec::new());
        let rgba = image::RgbaImage::from_raw(2, 1, vec![0, 0, 0, 255, 0, 0, 0, 0]).unwrap();
        rgba.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let pixels = pixels(buf.get_ref(), &AtomicBool::new(false)).unwrap();
        assert_eq!(pixels.as_raw(), &[0, 0, 0, 255, 255, 255]);
    }

    #[test]
    fn rgb_and_rgba_pngs_keep_the_high_bytes_at_16_bits() {
        let images = [
            DynamicImage::ImageRgb16(
                image::ImageBuffer::from_raw(1, 1, vec![0x01ff, 0x4411, 0xab12]).unwrap(),
            ),
            DynamicImage::ImageRgba16(
                image::ImageBuffer::from_raw(1, 1, vec![0x01ff, 0x4411, 0xab12, 0xffff]).unwrap(),
            ),
        ];
        for image in images {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            let png = bytes.get_ref();
            assert_eq!(
                pixels(png, &AtomicBool::new(false)).unwrap().as_raw(),
                &[1, 68, 171]
            );
            assert!(color8(png, 2, 1).is_none());
            assert!(color8(&png[..png.len() / 2], 1, 1).is_none());
        }
    }

    #[test]
    fn damaged_images_are_rejected() {
        assert!(pixels(b"not an image", &AtomicBool::new(false)).is_err());
    }
}
