//! Reading order and spacing of text recognised in screen captures.
use super::Line;
use image::{GrayImage, ImageDecoder, ImageFormat};
use objc2::rc::Retained;
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSError, NSRange};
use objc2_vision::{VNRecognizedText, VNRectangleObservation};
use std::io::Cursor;

pub(super) fn load_pixels(bytes: &[u8]) -> Option<GrayImage> {
    // Supplemental layout hints are optional. Leave other image formats and
    // oversized inputs to Vision without allocating another full raster.
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if reader.format() != Some(ImageFormat::Png) {
        return None;
    }
    let decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > 10_000_000 || w > 8192 {
        return None;
    }
    Some(
        image::DynamicImage::from_decoder(decoder)
            .ok()?
            .into_luma8(),
    )
}

pub(super) fn pad_banner(image: &GrayImage) -> Option<(GrayImage, Vec<u8>)> {
    let (w, h) = image.dimensions();
    if h == 0 || w < 8 * h {
        return None;
    }
    let mut canvas = GrayImage::from_pixel(w, w / 5, *image.get_pixel(0, 0));
    image::imageops::replace(&mut canvas, image, 0, i64::from((w / 5 - h) / 2));
    let mut out = Cursor::new(Vec::new());
    canvas.write_to(&mut out, ImageFormat::Png).ok()?;
    Some((canvas, out.into_inner()))
}

fn middle(rect: CGRect) -> f64 {
    rect.origin.y + rect.size.height / 2.
}

pub(super) fn arrange(lines: &mut Vec<Line>, pixels: Option<&GrayImage>) {
    if lines.len() > 1
        && let Some(img) = pixels
    {
        lines.retain(|line| line.text != "く" || !is_tick(img, line.bounds));
    }
    // Compare each row to a fixed anchor so near neighbours cannot chain
    // together or make the sort comparator non-transitive.
    lines.sort_by(|a, b| middle(b.bounds).total_cmp(&middle(a.bounds)));
    let mut rest = lines.as_mut_slice();
    while let Some(first) = rest.first() {
        let anchor = first.bounds;
        let count = rest
            .iter()
            .take_while(|l| {
                (middle(anchor) - middle(l.bounds)).abs()
                    <= 0.45 * anchor.size.height.min(l.bounds.size.height)
            })
            .count()
            .max(1);
        let (row, next) = rest.split_at_mut(count);
        row.sort_by(|a, b| a.bounds.origin.x.total_cmp(&b.bounds.origin.x));
        rest = next;
    }
    // A wrapped unit or identifier can end an open full-width parenthesis.
    for i in 1..lines.len() {
        let prev = &lines[i - 1].text;
        if prev
            .rsplit_once('（')
            .is_some_and(|(_, tail)| !tail.contains('）'))
            && lines[i].text.ends_with(')')
            && !lines[i].text.contains('(')
        {
            lines[i].text.pop();
            lines[i].text.push('）');
        }
    }
}

fn is_tick(img: &GrayImage, b: CGRect) -> bool {
    let (w, h) = img.dimensions();
    let left = (b.origin.x * w as f64) as u32;
    let top = ((1. - b.origin.y - b.size.height) * h as f64) as u32;
    let right = (((b.origin.x + b.size.width) * w as f64).ceil() as u32).min(w);
    let bottom = (((1. - b.origin.y) * h as f64).ceil() as u32).min(h);
    if right.saturating_sub(left) <= 4 || bottom.saturating_sub(top) <= 4 {
        return false;
    }
    let bg = img[(left, top)][0];
    let mut ys = Vec::new();
    for x in left..right {
        let mut count = 0;
        let mut sum = 0u64;
        for y in top..bottom {
            if img[(x, y)][0].abs_diff(bg) > 55 {
                count += 1;
                sum += u64::from(y);
            }
        }
        if count > 0 {
            ys.push(sum as f32 / count as f32);
        }
    }
    // A check descends to an off-centre vertex, then rises along a longer arm.
    // The kana く opens to the right with both ends at roughly the same x.
    let n = ys.len();
    if n < 6 {
        return false;
    }
    let valley = ys[n / 4..n / 2].iter().copied().fold(0., f32::max);
    let height = (bottom - top) as f32;
    valley - ys[0] > height * 0.14 && valley - ys[n - 1] > height * 0.38 && ys[0] > ys[n - 1]
}

pub(super) fn han(c: char) -> bool {
    matches!(c,'㐀'..='鿿'|'𠀀'..='𯨟')
}

fn char_box(candidate: &VNRecognizedText, offset: usize, len: usize) -> Option<CGRect> {
    // VNRecognizedText exposes this selector in the SDK but not in objc2-vision.
    // SAFETY: offsets are UTF-16 code units in this exact candidate's string.
    let rect: Option<Retained<VNRectangleObservation>> = unsafe {
        objc2::msg_send![
            candidate,
            boundingBoxForRange: NSRange::new(offset, len),
            error: std::ptr::null_mut::<*mut NSError>()
        ]
    };
    Some(unsafe { rect?.boundingBox() })
}

// Vision's approximate character boxes often touch even across a real space.
// Look for a blank vertical strip near the boundary, in units of line height.
fn gap(img: &GrayImage, b: CGRect) -> bool {
    let (w, h) = img.dimensions();
    let x = (b.origin.x * w as f64).round() as u32;
    let top = ((1. - b.origin.y - b.size.height) * h as f64).round() as u32;
    let bottom = (((1. - b.origin.y) * h as f64).round() as u32).min(h);
    if bottom.saturating_sub(top) <= 7 || x >= w {
        return false;
    }
    let height = bottom - top;
    let radius = height * 2 / 5;
    let mut run = 0;
    for col in x.saturating_sub(radius)..(x + radius).min(w) {
        let (mut lo, mut hi) = (255, 0);
        for y in top..bottom {
            let p = img[(col, y)][0];
            lo = lo.min(p);
            hi = hi.max(p);
        }
        if hi - lo < 40 {
            run += 1;
        } else {
            run = 0;
        }
        if run * 100 >= height * 15 && (col - run / 2).abs_diff(x) * 4 <= height {
            return true;
        }
    }
    false
}

// A curved apostrophe slants back at the bottom. Leave straight quotes,
// code delimiters and uncertain strokes as recognised.
fn curved(img: &GrayImage, b: CGRect) -> bool {
    let (w, h) = img.dimensions();
    let left = (b.origin.x * w as f64).round() as u32;
    let top = ((1. - b.origin.y - b.size.height) * h as f64).round() as u32;
    let right = (((b.origin.x + b.size.width) * w as f64).round() as u32).min(w);
    let bottom = (((1. - b.origin.y) * h as f64).round() as u32).min(h);
    if right.saturating_sub(left) < 5 || bottom.saturating_sub(top) < 12 {
        return false;
    }
    let bg = img[(left, top)][0];
    let mut centers = Vec::new();
    for y in top..top + (bottom - top) * 2 / 3 {
        let mut sum = 0u64;
        let mut count = 0;
        for x in left..right {
            if img[(x, y)][0].abs_diff(bg) > 70 {
                sum += u64::from(x);
                count += 1;
            }
        }
        if count > 0 {
            centers.push(sum as f32 / count as f32);
        } else if !centers.is_empty() {
            break;
        }
    }
    let n = centers.len();
    n >= 5 && centers[n / 5] - centers[n * 4 / 5] > 0.9
}

pub(super) fn spacing(
    candidate: &VNRecognizedText,
    text: &str,
    pixels: Option<&GrayImage>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut offset = 0;
    let mut prev = ' ';
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().unwrap_or(' ');
        if let Some(img) = pixels
            && ((han(prev) && c.is_ascii_alphanumeric())
                || (han(c) && prev.is_ascii_alphanumeric())
                || (prev.is_ascii_digit() && c.is_ascii_uppercase()))
            && let Some(b) = char_box(candidate, offset, c.len_utf16())
            && gap(img, b)
        {
            out.push(' ');
        }
        match c {
            ' ' if matches!(next, '（' | '）' | '。' | '，' | '！' | '？' | '：')
                || prev == '（' => {}
            '・' | '•' if han(next) && (han(prev) || prev.is_ascii_alphanumeric()) => {
                out.push_str(" · ")
            }
            '／' if prev == ' ' && next == ' ' => out.push('/'),
            '\'' if prev.is_ascii_alphabetic()
                && next.is_ascii_lowercase()
                && pixels.is_some_and(|img| {
                    char_box(candidate, offset, 1).is_some_and(|b| curved(img, b))
                }) =>
            {
                out.push('’')
            }
            _ => out.push(c),
        }
        prev = c;
        offset += c.len_utf16();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;
    use objc2_core_foundation::{CGPoint, CGSize};

    fn bounds(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn line(text: &str, x: f64, y: f64) -> Line {
        Line {
            bounds: bounds(x, y, 0.2, 0.08),
            text: text.into(),
            confidence: 1.,
        }
    }

    #[test]
    fn rows_read_left_to_right_even_when_baselines_differ() {
        let mut lines = vec![
            line("已连接", 0.8, 0.81),
            line("双语", 0.6, 0.6),
            line("RiboTran", 0.1, 0.8),
            line("译文", 0.2, 0.59),
        ];
        arrange(&mut lines, None);
        assert_eq!(
            lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            ["RiboTran", "已连接", "译文", "双语"]
        );
    }

    #[test]
    fn row_tolerance_does_not_chain_across_lines() {
        let mut lines = vec![
            line("B", 0.7, 0.8),
            line("A", 0.4, 0.77),
            line("C", 0.1, 0.74),
        ];
        arrange(&mut lines, None);
        assert_eq!(lines[2].text, "C");
    }

    #[test]
    fn a_wrapped_chinese_parenthesis_does_not_change_code() {
        let mut lines = vec![
            line("下载模型（约 6", 0., 0.7),
            line("MB)", 0., 0.5),
            line("open(x)", 0., 0.3),
        ];
        arrange(&mut lines, None);
        assert_eq!(lines[1].text, "MB）");
        assert_eq!(lines[2].text, "open(x)");
    }

    #[test]
    fn a_tick_and_a_kana_have_different_stroke_directions() {
        let b = bounds(0., 0., 1., 1.);
        let mut img = GrayImage::new(30, 24);
        for x in 3_u32..27 {
            img[(x, 21 - x.abs_diff(11))] = Luma([255])
        }
        assert!(is_tick(&img, b));
        let mut kana = GrayImage::new(30, 24);
        for y in 2_u32..22 {
            kana[(5 + y.abs_diff(12), y)] = Luma([255])
        }
        assert!(!is_tick(&kana, b));
        assert!(!is_tick(&kana, bounds(2., 2., 0.1, 0.1)));
    }

    #[test]
    fn a_real_gap_is_wider_than_side_bearings() {
        let b = bounds(0.5, 0., 0.2, 1.);
        for (width, expected) in [(2, false), (9, true)] {
            let mut img = GrayImage::new(80, 40);
            for x in 0_u32..80 {
                if x.abs_diff(40) > width / 2 {
                    img[(x, 16)] = Luma([200]);
                }
            }
            assert_eq!(gap(&img, b), expected);
        }
    }

    #[test]
    fn banner_padding_preserves_source_pixels() {
        let mut img = GrayImage::new(320, 24);
        img[(10, 7)] = Luma([150]);
        let (canvas, _) = pad_banner(&img).unwrap();
        assert_eq!(canvas[(10, 27)], img[(10, 7)]);
        assert!(pad_banner(&canvas).is_none());
    }
}
