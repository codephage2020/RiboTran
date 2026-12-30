//! The copied image: the source and its result as one card, always light, with no controls
//! or watermark. GDI+ lays out the text, so mixed Chinese and Latin use the system fonts
//! and the result is rasterized at three pixels per point.
//!
//! The card follows the panel's own light tokens — ivory above, paper below, one hairline
//! between them, the panel's rounded edge and a contact shadow.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::GdiPlus::{
    CombineModeIntersect, FillModeAlternate, FontStyleRegular, GdipAddPathArc, GdipClosePathFigure,
    GdipCreateBitmapFromScan0, GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont,
    GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDeleteStringFormat, GdipDisposeImage, GdipDrawPath, GdipDrawString, GdipFillPath,
    GdipFillRectangle, GdipGetImageGraphicsContext, GdipGraphicsClear, GdipMeasureString,
    GdipResetClip, GdipSaveImageToFile, GdipSetClipPath, GdipSetSmoothingMode,
    GdipSetStringFormatTrimming, GdipSetTextRenderingHint, GdiplusStartup, GdiplusStartupInput,
    GpBitmap, GpBrush, GpFont, GpFontFamily, GpGraphics, GpImage, GpPath, GpPen, GpStringFormat,
    RectF, SmoothingModeAntiAlias, StringTrimmingNone, TextRenderingHintAntiAlias, UnitPixel,
};
use windows::core::BOOL;
use windows::core::{GUID, PCWSTR};

#[derive(Debug)]
pub struct ShareCard {
    pub png: Vec<u8>,
    pub tiff: Vec<u8>,
    /// Points, including the transparent margin around the card.
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum ShareCardError {
    #[error("结果太长，排成图片会超过 6000pt")]
    TooLong,
    #[error("无法生成图片：{0}")]
    Failed(String),
}

/// How a share card marks a result the panel never finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Incomplete {
    Interrupted,
    Stopped,
}

impl Incomplete {
    fn text(self) -> &'static str {
        match self {
            Self::Interrupted => "未完成 · 请求中断",
            Self::Stopped => "未完成 · 生成时已停止",
        }
    }
}

const CARD_WIDTH: f64 = 480.0;
const MARGIN: f64 = 10.0;
const INSET: f64 = 28.0;
const PADDING_Y: f64 = 22.0;
const HAIRLINE: f64 = 1.0;
const RADIUS: f64 = 22.0;
const SCALE: f64 = 3.0;
const MAX_CARD_HEIGHT: f64 = 6_000.0;
const MAX_UTF16_LENGTH: usize = 40_000;

const PNG_ENCODER: GUID = GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
const TIFF_ENCODER: GUID = GUID::from_u128(0x557cf405_1a04_11d3_9a73_0000f81ef32e);
const PIXEL_FORMAT_ARGB: i32 = 0x0026_200a;

static GDIPLUS_TOKEN: Mutex<Option<usize>> = Mutex::new(None);
static CARD_SEQ: AtomicU64 = AtomicU64::new(0);

fn startup() -> bool {
    let mut guard = GDIPLUS_TOKEN.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_some() {
        return true;
    }
    let input = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: BOOL(0),
        SuppressExternalCodecs: BOOL(0),
    };
    let mut token = 0usize;
    let status = unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
    if status.0 != 0 {
        return false;
    }
    *guard = Some(token);
    true
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn color(argb: u32) -> u32 {
    argb
}

struct Resources {
    bitmap: *mut GpBitmap,
    graphics: *mut GpGraphics,
    path: *mut GpPath,
    format: *mut GpStringFormat,
    brushes: Vec<*mut GpBrush>,
    pens: Vec<*mut GpPen>,
    fonts: Vec<*mut GpFont>,
    families: Vec<*mut GpFontFamily>,
}

impl Resources {
    fn create() -> Result<Self, ShareCardError> {
        unsafe {
            let mut bitmap = std::ptr::null_mut();
            if GdipCreateBitmapFromScan0(1, 1, 0, PIXEL_FORMAT_ARGB, None, &mut bitmap).0 != 0 {
                return Err(ShareCardError::Failed("无法创建位图".to_string()));
            }
            let mut graphics = std::ptr::null_mut();
            if GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics).0 != 0 {
                let _ = GdipDisposeImage(bitmap as *mut GpImage);
                return Err(ShareCardError::Failed("无法创建绘图上下文".to_string()));
            }
            let mut path = std::ptr::null_mut();
            if GdipCreatePath(FillModeAlternate, &mut path).0 != 0 {
                let _ = GdipDeleteGraphics(graphics);
                let _ = GdipDisposeImage(bitmap as *mut GpImage);
                return Err(ShareCardError::Failed("无法创建圆角路径".to_string()));
            }
            let mut format = std::ptr::null_mut();
            if GdipCreateStringFormat(0, 0, &mut format).0 != 0 {
                let _ = GdipDeletePath(path);
                let _ = GdipDeleteGraphics(graphics);
                let _ = GdipDisposeImage(bitmap as *mut GpImage);
                return Err(ShareCardError::Failed("无法创建文字格式".to_string()));
            }
            let _ = GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            let _ = GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAlias);
            let _ = GdipSetStringFormatTrimming(format, StringTrimmingNone);
            Ok(Self {
                bitmap,
                graphics,
                path,
                format,
                brushes: Vec::new(),
                pens: Vec::new(),
                fonts: Vec::new(),
                families: Vec::new(),
            })
        }
    }

    fn brush(&mut self, argb: u32) -> Result<*mut GpBrush, ShareCardError> {
        let mut brush = std::ptr::null_mut();
        if unsafe { GdipCreateSolidFill(color(argb), &mut brush) }.0 != 0 {
            return Err(ShareCardError::Failed("无法创建颜色".to_string()));
        }
        let brush = brush as *mut GpBrush;
        self.brushes.push(brush);
        Ok(brush)
    }

    fn pen(&mut self, argb: u32, width: f32) -> Result<*mut GpPen, ShareCardError> {
        let mut pen = std::ptr::null_mut();
        if unsafe { GdipCreatePen1(color(argb), width, UnitPixel, &mut pen) }.0 != 0 {
            return Err(ShareCardError::Failed("无法创建描边".to_string()));
        }
        self.pens.push(pen);
        Ok(pen)
    }

    fn font(&mut self, family: &str, size: f32) -> Result<*mut GpFont, ShareCardError> {
        let mut font_family = std::ptr::null_mut();
        let name = wide(family);
        let status = unsafe {
            GdipCreateFontFamilyFromName(
                PCWSTR(name.as_ptr()),
                std::ptr::null_mut(),
                &mut font_family,
            )
        };
        if status.0 != 0 {
            return Err(ShareCardError::Failed(format!("找不到字体：{family}")));
        }
        self.families.push(font_family);
        let mut font = std::ptr::null_mut();
        if unsafe { GdipCreateFont(font_family, size, FontStyleRegular.0, UnitPixel, &mut font) }.0
            != 0
        {
            return Err(ShareCardError::Failed("无法创建字体".to_string()));
        }
        self.fonts.push(font);
        Ok(font)
    }

    fn font_with_fallback(
        &mut self,
        families: &[&str],
        size: f32,
    ) -> Result<*mut GpFont, ShareCardError> {
        let mut last_error = None;
        for family in families {
            match self.font(family, size) {
                Ok(font) => return Ok(font),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| ShareCardError::Failed("无法创建字体".to_string())))
    }

    fn reset_path(&mut self) -> Result<(), ShareCardError> {
        unsafe {
            if !self.path.is_null() {
                let _ = GdipDeletePath(self.path);
                self.path = std::ptr::null_mut();
            }
            let mut path = std::ptr::null_mut();
            if GdipCreatePath(FillModeAlternate, &mut path).0 != 0 || path.is_null() {
                return Err(ShareCardError::Failed("无法创建圆角路径".to_string()));
            }
            self.path = path;
        }
        Ok(())
    }

    fn rounded_path(&mut self, x: f32, y: f32, width: f32, height: f32, radius: f32) -> bool {
        let d = radius * 2.0;
        unsafe {
            GdipAddPathArc(self.path, x, y, d, d, 180.0, 90.0).0 == 0
                && GdipAddPathArc(self.path, x + width - d, y, d, d, 270.0, 90.0).0 == 0
                && GdipAddPathArc(self.path, x + width - d, y + height - d, d, d, 0.0, 90.0).0 == 0
                && GdipAddPathArc(self.path, x, y + height - d, d, d, 90.0, 90.0).0 == 0
                && GdipClosePathFigure(self.path).0 == 0
        }
    }

    fn measure(&self, text: &str, font: *mut GpFont, width: f32) -> f32 {
        let wide = wide(text);
        let layout = RectF {
            X: 0.0,
            Y: 0.0,
            Width: width,
            Height: 100_000.0,
        };
        let mut bounds = RectF::default();
        let mut fitted = 0i32;
        let mut lines = 0i32;
        let status = unsafe {
            GdipMeasureString(
                self.graphics,
                PCWSTR(wide.as_ptr()),
                -1,
                font,
                &layout,
                self.format,
                &mut bounds,
                &mut fitted,
                &mut lines,
            )
        };
        if status.0 != 0 {
            0.0
        } else {
            bounds.Height.max(0.0)
        }
    }

    fn draw_text(&self, text: &str, font: *mut GpFont, brush: *mut GpBrush, rect: RectF) {
        let wide = wide(text);
        let rect = RectF {
            Height: rect.Height.max(1.0),
            ..rect
        };
        unsafe {
            let _ = GdipDrawString(
                self.graphics,
                PCWSTR(wide.as_ptr()),
                -1,
                font,
                &rect,
                self.format,
                brush,
            );
        }
    }

    fn dispose(&mut self) {
        unsafe {
            for font in self.fonts.drain(..) {
                let _ = GdipDeleteFont(font);
            }
            for family in self.families.drain(..) {
                let _ = GdipDeleteFontFamily(family);
            }
            for brush in self.brushes.drain(..) {
                let _ = GdipDeleteBrush(brush);
            }
            for pen in self.pens.drain(..) {
                let _ = GdipDeletePen(pen);
            }
            if !self.format.is_null() {
                let _ = GdipDeleteStringFormat(self.format);
                self.format = std::ptr::null_mut();
            }
            if !self.path.is_null() {
                let _ = GdipDeletePath(self.path);
                self.path = std::ptr::null_mut();
            }
            if !self.graphics.is_null() {
                let _ = GdipDeleteGraphics(self.graphics);
                self.graphics = std::ptr::null_mut();
            }
            if !self.bitmap.is_null() {
                let _ = GdipDisposeImage(self.bitmap as *mut GpImage);
                self.bitmap = std::ptr::null_mut();
            }
        }
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn save(bitmap: *mut GpBitmap, encoder: &GUID) -> Option<Vec<u8>> {
    let seq = CARD_SEQ.fetch_add(1, Ordering::Relaxed);
    let path: PathBuf = std::env::temp_dir().join(format!(
        "ribotran-card-{}-{}-{seq}.img",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let wide_path = wide(&path.to_string_lossy());
    let status = unsafe {
        GdipSaveImageToFile(
            bitmap as *mut GpImage,
            PCWSTR(wide_path.as_ptr()),
            encoder,
            std::ptr::null(),
        )
    };
    if status.0 != 0 {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let bytes = std::fs::read(&path).ok();
    let _ = std::fs::remove_file(&path);
    bytes
}

pub fn render(
    source: &str,
    result: &str,
    incomplete: Option<Incomplete>,
    cjk: bool,
) -> Result<ShareCard, ShareCardError> {
    if source.encode_utf16().count() + result.encode_utf16().count() > MAX_UTF16_LENGTH {
        return Err(ShareCardError::TooLong);
    }
    if !startup() {
        return Err(ShareCardError::Failed("无法初始化 GDI+".to_string()));
    }

    let source_families: &[&str] = if cjk {
        &["Microsoft YaHei", "Segoe UI", "Arial"]
    } else {
        &["Segoe UI", "Arial"]
    };
    let serif_families: &[&str] = if cjk {
        &["SimSun", "Microsoft YaHei", "Georgia", "Segoe UI", "Arial"]
    } else {
        &["Georgia", "Segoe UI", "Arial"]
    };
    let source_size = (16.0 * SCALE) as f32;
    let serif_size = ((if cjk { 17.0 } else { 17.5 }) * SCALE) as f32;
    let note_size = (12.0 * SCALE) as f32;
    let text_width = ((CARD_WIDTH - INSET * 2.0) * SCALE) as f32;
    let margin = (MARGIN * SCALE) as f32;
    let card_width = (CARD_WIDTH * SCALE) as f32;
    let inset = (INSET * SCALE) as f32;
    let padding_y = (PADDING_Y * SCALE) as f32;
    let hairline = (HAIRLINE * SCALE) as f32;
    let radius = (RADIUS * SCALE) as f32;

    let mut resources = Resources::create()?;
    let source_font = resources.font_with_fallback(source_families, source_size)?;
    let result_font = resources.font_with_fallback(serif_families, serif_size)?;
    let note_font = resources.font_with_fallback(source_families, note_size)?;

    let result_text = if incomplete.is_some() {
        format!("{result}…")
    } else {
        result.to_string()
    };
    let source_height = resources
        .measure(source, source_font, text_width)
        .max(source_size * 1.2);
    let result_height = resources
        .measure(&result_text, result_font, text_width)
        .max(serif_size * 1.2);
    let mark_gap = 14.0 * SCALE as f32;
    let mark_height = incomplete
        .map(|mark| resources.measure(mark.text(), note_font, text_width) + mark_gap)
        .unwrap_or(0.0);

    let source_pane = source_height + padding_y * 2.0;
    let result_pane = result_height + padding_y * 2.0 + mark_height;
    let card_height = (source_pane + hairline + result_pane).ceil();
    if card_height as f64 > MAX_CARD_HEIGHT * SCALE {
        return Err(ShareCardError::TooLong);
    }
    let width = card_width + margin * 2.0;
    let height = card_height + margin * 2.0;
    let pixel_width = width.round() as i32;
    let pixel_height = height.round() as i32;

    unsafe {
        // Delete the graphics context before disposing the bitmap it is bound to.
        let _ = GdipDeleteGraphics(resources.graphics);
        resources.graphics = std::ptr::null_mut();
        let _ = GdipDisposeImage(resources.bitmap as *mut GpImage);
        resources.bitmap = std::ptr::null_mut();
        let mut bitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromScan0(
            pixel_width,
            pixel_height,
            0,
            PIXEL_FORMAT_ARGB,
            None,
            &mut bitmap,
        )
        .0 != 0
        {
            return Err(ShareCardError::Failed("无法创建位图".to_string()));
        }
        resources.bitmap = bitmap;
        let mut graphics = std::ptr::null_mut();
        if GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics).0 != 0 {
            return Err(ShareCardError::Failed("无法创建绘图上下文".to_string()));
        }
        resources.graphics = graphics;
        let _ = GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
        let _ = GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAlias);
        let _ = GdipGraphicsClear(graphics, 0x0000_0000);
    }

    let ink = resources.brush(0xFF1D1D1F)?;
    let secondary = resources.brush(0xFF635B52)?;
    let paper = resources.brush(0xFFFCFAF6)?;
    let surface = resources.brush(0xFFF4_F0E8)?;
    let border = resources.brush(0x231C_1813)?;
    let shadow = resources.brush(0x2630_241D)?;
    let edge_pen = resources.pen(0x231C_1813, SCALE as f32)?;

    // Contact shadow: the ambient layer would lift the card off a desktop it does not have.
    if resources.rounded_path(
        margin,
        margin + 2.0 * SCALE as f32,
        card_width,
        card_height,
        radius,
    ) {
        let _ = unsafe { GdipFillPath(resources.graphics, shadow, resources.path) };
    }
    unsafe { GdipResetClip(resources.graphics) };
    // Rebuild the path; `rounded_path` appends to the same path.
    resources.reset_path()?;
    if !resources.rounded_path(margin, margin, card_width, card_height, radius) {
        return Err(ShareCardError::Failed("无法创建卡片路径".to_string()));
    }
    unsafe {
        let _ = GdipFillPath(resources.graphics, surface, resources.path);
        let _ = GdipSetClipPath(resources.graphics, resources.path, CombineModeIntersect);
        let result_top = margin + source_pane + hairline;
        let _ = GdipFillRectangle(
            resources.graphics,
            paper,
            margin,
            result_top,
            card_width,
            card_height - source_pane - hairline,
        );
        let _ = GdipResetClip(resources.graphics);
    }

    unsafe {
        let _ = GdipFillRectangle(
            resources.graphics,
            border,
            margin,
            margin + source_pane,
            card_width,
            hairline,
        );
    }

    let text_x = margin + inset;
    resources.draw_text(
        source,
        source_font,
        ink,
        RectF {
            X: text_x,
            Y: margin + padding_y,
            Width: text_width,
            Height: source_height,
        },
    );
    let result_top = margin + source_pane + hairline;
    resources.draw_text(
        &result_text,
        result_font,
        ink,
        RectF {
            X: text_x,
            Y: result_top + padding_y,
            Width: text_width,
            Height: result_height,
        },
    );
    if let Some(mark) = incomplete {
        resources.draw_text(
            mark.text(),
            note_font,
            secondary,
            RectF {
                X: text_x,
                Y: result_top + padding_y + result_height + mark_gap,
                Width: text_width,
                Height: mark_height - mark_gap,
            },
        );
    }

    // The edge hugs the card from outside, like `panel-edge`.
    unsafe {
        let _ = GdipResetClip(resources.graphics);
    }
    resources.reset_path()?;
    if resources.rounded_path(
        margin - 0.5 * SCALE as f32,
        margin - 0.5 * SCALE as f32,
        card_width + SCALE as f32,
        card_height + SCALE as f32,
        radius + 0.5 * SCALE as f32,
    ) {
        let _ = unsafe { GdipDrawPath(resources.graphics, edge_pen, resources.path) };
    }

    let png = save(resources.bitmap, &PNG_ENCODER);
    let tiff = save(resources.bitmap, &TIFF_ENCODER);
    drop(resources);
    let png = png.ok_or_else(|| ShareCardError::Failed("无法编码 PNG".to_string()))?;
    let tiff = tiff.ok_or_else(|| ShareCardError::Failed("无法编码 TIFF".to_string()))?;
    Ok(ShareCard {
        png,
        tiff,
        width: width as f64 / SCALE,
        height: height as f64 / SCALE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_documents_that_cannot_fit() {
        let long = "a".repeat(MAX_UTF16_LENGTH + 1);
        let error = render(&long, "", None, false).unwrap_err();
        assert!(matches!(error, ShareCardError::TooLong));
    }

    #[test]
    fn renders_a_light_card_with_both_representations() {
        let card = render("Hello world", "你好，世界。", None, true).unwrap();
        assert_eq!(&card.png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(card.width > 480.0 && card.height > 20.0);
        assert!(!card.tiff.is_empty());
    }
}
