//! The copied image: the source and its result as one card, always light, with no controls
//! or watermark. AppKit lays out the text, so mixed Chinese and Latin use the system fonts.
//!
//! The card follows the panel's own light tokens — ivory above, paper below, one hairline
//! between them, the panel's rounded edge and contact shadow. It is rasterized at three
//! pixels per point so a phone showing it full screen still sets the result at a readable
//! size.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSAttributedStringNSExtendedStringDrawing, NSBezierPath, NSBitmapImageFileType,
    NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSGraphicsContext, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSShadow, NSStringDrawingOptions,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSAttributedString, NSAttributedStringKey, NSDictionary, NSInteger, NSSize, NSString,
};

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

/// Card width in points; narrower than the panel so a phone shows it at a readable size.
const CARD_WIDTH: f64 = 480.0;
/// Transparent margin around the card, room for the contact shadow.
const MARGIN: f64 = 10.0;
/// The panel's horizontal inset, so both panes start where the panel's text starts.
const INSET: f64 = 28.0;
/// The panel's vertical inset inside each pane.
const PADDING_Y: f64 = 22.0;
const HAIRLINE: f64 = 1.0;
const RADIUS: f64 = 22.0;
/// Pixels per point. The bitmap is three times the card's points.
const SCALE: f64 = 3.0;
/// Taller cards are refused: nobody reads a longer image in a chat, and the bitmap would
/// run to hundreds of megabytes.
const MAX_CARD_HEIGHT: f64 = 6_000.0;
/// A document past this many UTF-16 units always sets taller than `MAX_CARD_HEIGHT`
/// (even narrow Latin text wraps at about a hundred units a line), so it is refused
/// without laying it out.
const MAX_UTF16_LENGTH: usize = 40_000;

pub fn render(
    source: &str,
    result: &str,
    incomplete: Option<Incomplete>,
    cjk: bool,
) -> Result<ShareCard, ShareCardError> {
    if source.encode_utf16().count() + result.encode_utf16().count() > MAX_UTF16_LENGTH {
        return Err(ShareCardError::TooLong);
    }
    let Some(_marker) = MainThreadMarker::new() else {
        return Err(ShareCardError::Failed("必须在主线程绘制".to_string()));
    };

    objc2::rc::autoreleasepool(|_| render_inner(source, result, incomplete, cjk))
}

fn render_inner(
    source: &str,
    result: &str,
    incomplete: Option<Incomplete>,
    cjk: bool,
) -> Result<ShareCard, ShareCardError> {
    let text_width = CARD_WIDTH - INSET * 2.0;
    let (source_font, source_line) = (NSFont::systemFontOfSize(16.0), 26.0);
    let serif_name = if cjk { "Songti SC" } else { "Georgia" };
    let serif_size = if cjk { 17.0 } else { 17.5 };
    let serif_line = if cjk { 31.0 } else { 29.0 };
    let result_font = NSFont::fontWithName_size(&NSString::from_str(serif_name), serif_size)
        .or_else(|| NSFont::fontWithName_size(&NSString::from_str("Georgia"), serif_size))
        .unwrap_or_else(|| NSFont::systemFontOfSize(serif_size));
    let note_font = NSFont::systemFontOfSize(12.0);

    // Keep print ink neutral for consistent Vision readback of simplified Han.
    let ink = color(0x1D, 0x1D, 0x1F, 1.0);
    let secondary = color(0x63, 0x5B, 0x52, 1.0);
    let paper = color(0xFC, 0xFA, 0xF6, 1.0);
    let surface = color(0xF4, 0xF0, 0xE8, 1.0);
    let border = color(0x1C, 0x18, 0x13, 0.14);
    let edge = color(0x1C, 0x18, 0x13, 0.14);
    let shadow = color(0x30, 0x24, 0x1D, 0.15);

    let source_attr = attributed(source, &source_font, &ink, source_line);
    let result_text = if incomplete.is_some() {
        format!("{result}…")
    } else {
        result.to_string()
    };
    let result_attr = attributed(&result_text, &result_font, &ink, serif_line);
    let mark_attr = incomplete.map(|mark| attributed(mark.text(), &note_font, &secondary, 17.0));
    let mark_gap = 14.0;

    let source_text_height = text_height(&source_attr, text_width).max(source_line);
    let result_text_height = text_height(&result_attr, text_width).max(serif_line);
    let mark_height = mark_attr
        .as_ref()
        .map(|attr| text_height(attr, text_width) + mark_gap)
        .unwrap_or(0.0);

    let source_pane = source_text_height + PADDING_Y * 2.0;
    let result_pane = result_text_height + PADDING_Y * 2.0 + mark_height;
    let card_height = (source_pane + HAIRLINE + result_pane).ceil();
    if card_height > MAX_CARD_HEIGHT {
        return Err(ShareCardError::TooLong);
    }

    let width = CARD_WIDTH + MARGIN * 2.0;
    let height = card_height + MARGIN * 2.0;
    let pixels_w = (width * SCALE).round() as NSInteger;
    let pixels_h = (height * SCALE).round() as NSInteger;
    let bytes_per_row = pixels_w
        .checked_mul(4)
        .ok_or_else(|| ShareCardError::Failed("位图尺寸溢出".to_string()))?;
    let byte_len = usize::try_from(bytes_per_row)
        .ok()
        .and_then(|row| usize::try_from(pixels_h).ok()?.checked_mul(row))
        .ok_or_else(|| ShareCardError::Failed("位图尺寸溢出".to_string()))?;
    // Pass NULL planes so AppKit allocates and owns the pixel storage for the
    // bitmap's entire lifetime (including any autoreleased context references).
    let Some(bitmap) = (unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            pixels_w,
            pixels_h,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            bytes_per_row,
            32,
        )
    }) else {
        return Err(ShareCardError::Failed("无法创建位图".to_string()));
    };
    // Zero the AppKit-owned buffer so the margin is truly transparent; the rep
    // draws over it with premultiplied alpha.
    let data = bitmap.bitmapData();
    if data.is_null() {
        return Err(ShareCardError::Failed("无法访问位图缓冲区".to_string()));
    }
    unsafe {
        std::ptr::write_bytes(data, 0, byte_len);
    }
    // The bitmap is three times the card, but laid out and drawn in points.
    bitmap.setSize(NSSize::new(width, height));
    let Some(context) = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap) else {
        return Err(ShareCardError::Failed("无法创建绘图上下文".to_string()));
    };

    let previous = NSGraphicsContext::currentContext();
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));

    let card = CGRect::new(
        CGPoint::new(MARGIN, MARGIN),
        CGSize::new(CARD_WIDTH, card_height),
    );
    let outline = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(card, RADIUS, RADIUS);

    // The panel shadow's contact layer only: its ambient layer lifts the panel off the
    // desktop, and an image has no desktop under it.
    NSGraphicsContext::saveGraphicsState_class();
    let contact = NSShadow::new();
    contact.setShadowOffset(NSSize::new(0.0, -2.0));
    contact.setShadowBlurRadius(6.0);
    contact.setShadowColor(Some(&shadow));
    contact.set();
    surface.setFill();
    outline.fill();
    NSGraphicsContext::restoreGraphicsState_class();

    NSGraphicsContext::saveGraphicsState_class();
    outline.addClip();
    let result_top = MARGIN + source_pane + HAIRLINE;
    border.setFill();
    NSBezierPath::fillRect(flip(
        MARGIN,
        MARGIN + source_pane,
        CARD_WIDTH,
        HAIRLINE,
        height,
    ));
    paper.setFill();
    NSBezierPath::fillRect(flip(
        MARGIN,
        result_top,
        CARD_WIDTH,
        card_height - source_pane - HAIRLINE,
        height,
    ));
    draw(
        &source_attr,
        INSET + MARGIN,
        MARGIN + PADDING_Y,
        text_width,
        source_text_height,
        height,
    );
    draw(
        &result_attr,
        INSET + MARGIN,
        result_top + PADDING_Y,
        text_width,
        result_text_height,
        height,
    );
    if let Some(attr) = &mark_attr {
        draw(
            attr,
            INSET + MARGIN,
            result_top + PADDING_Y + result_text_height + mark_gap,
            text_width,
            mark_height - mark_gap,
            height,
        );
    }
    NSGraphicsContext::restoreGraphicsState_class();

    // `panel-edge` hugs the card from outside.
    let edge_rect = CGRect::new(
        CGPoint::new(MARGIN - 0.5, MARGIN - 0.5),
        CGSize::new(CARD_WIDTH + 1.0, card_height + 1.0),
    );
    let edge_path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        edge_rect,
        RADIUS + 0.5,
        RADIUS + 0.5,
    );
    edge_path.setLineWidth(1.0);
    edge.setStroke();
    edge_path.stroke();

    NSGraphicsContext::restoreGraphicsState_class();
    NSGraphicsContext::setCurrentContext(previous.as_deref());

    let Some(tiff) = bitmap.TIFFRepresentation() else {
        return Err(ShareCardError::Failed("无法编码 TIFF".to_string()));
    };
    let properties = NSDictionary::new();
    let Some(png) = (unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties)
    }) else {
        return Err(ShareCardError::Failed("无法编码 PNG".to_string()));
    };
    Ok(ShareCard {
        png: png.to_vec(),
        tiff: tiff.to_vec(),
        width,
        height,
    })
}

fn color(red: u8, green: u8, blue: u8, alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        red as f64 / 255.0,
        green as f64 / 255.0,
        blue as f64 / 255.0,
        alpha,
    )
}

fn attributed(
    text: &str,
    font: &NSFont,
    color: &NSColor,
    line_height: f64,
) -> Retained<NSAttributedString> {
    let style = NSMutableParagraphStyle::new();
    style.setMinimumLineHeight(line_height);
    style.setMaximumLineHeight(line_height);
    let keys: [&NSAttributedStringKey; 3] = unsafe {
        [
            NSFontAttributeName,
            NSForegroundColorAttributeName,
            NSParagraphStyleAttributeName,
        ]
    };
    let values: [&AnyObject; 3] = [
        unsafe { &*(font as *const NSFont as *const AnyObject) },
        unsafe { &*(color as *const NSColor as *const AnyObject) },
        unsafe { &*(&*style as *const _ as *const AnyObject) },
    ];
    let attributes = NSDictionary::from_slices(&keys, &values);
    let string = NSString::from_str(text);
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &string,
            Some(&attributes),
        )
    }
}

fn text_height(attributed: &NSAttributedString, width: f64) -> f64 {
    let bounds = attributed.boundingRectWithSize_options_context(
        CGSize::new(width, 10_000.0),
        NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::UsesFontLeading,
        None,
    );
    bounds.size.height.ceil()
}

/// The drawing context counts from the bottom left, while the card is laid out from the
/// top like the panel; flip a top-left rect into it.
fn flip(x: f64, top: f64, width: f64, height: f64, total: f64) -> CGRect {
    CGRect::new(
        CGPoint::new(x, total - top - height),
        CGSize::new(width, height),
    )
}

fn draw(attributed: &NSAttributedString, x: f64, top: f64, width: f64, height: f64, total: f64) {
    attributed.drawWithRect_options_context(
        flip(x, top, width, height, total),
        NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::UsesFontLeading,
        None,
    );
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
}
