//! Reading order and spacing of text recognised in screen captures.
use super::Line;
use image::{DynamicImage, GrayImage, ImageDecoder, ImageFormat};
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
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return None;
    }
    let decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if !fits(w, h, decoder.total_bytes()) {
        return None;
    }
    Some(grayscale(DynamicImage::from_decoder(decoder).ok()?))
}

fn fits(w: u32, h: u32, bytes: u64) -> bool {
    let limit = if super::scroll::needed(w, h) {
        24_000_000
    } else {
        10_000_000
    };
    w > 0
        && h > 0
        && w <= 8192
        && h <= 16_384
        && bytes <= 96_000_000
        && u64::from(w) * u64::from(h) <= limit
}

// Cropped strips and padded banners use these pixels as the OCR input.
// Dropping alpha alone would turn black ink on transparent black into an
// empty page. Choose a contrasting backdrop from the visible pixels.
fn grayscale(image: DynamicImage) -> GrayImage {
    if !image.color().has_alpha() {
        return image.into_luma8();
    }
    let lum = image.into_luma_alpha8();
    let (w, h) = lum.dimensions();
    let mut data = lum.into_raw();
    let mut balance = 0_i64;
    for p in data.as_chunks::<2>().0 {
        balance += (i64::from(p[0]) - 128) * i64::from(p[1]);
    }
    let bg = if balance <= 0 { 255 } else { 0 };
    for i in 0..data.len() / 2 {
        let ink = u32::from(data[i * 2]);
        let alpha = u32::from(data[i * 2 + 1]);
        data[i] = ((ink * alpha + bg * (255 - alpha) + 127) / 255) as u8;
    }
    data.truncate(data.len() / 2);
    GrayImage::from_raw(w, h, data).expect("one luminance per source pixel")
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

pub(super) fn render(mut lines: Vec<Line>, pixels: Option<&GrayImage>) -> String {
    if lines.len() > 1
        && let Some(img) = pixels
    {
        lines.retain(|line| line.text != "く" || !is_tick(img, line.bounds));
        for line in &mut lines {
            if line.text.ends_with(['v', 'V', '～', '~'])
                && line.text.chars().count() > 2
                && down_chevron(img, line.bounds)
            {
                line.text.pop();
                line.text.truncate(line.text.trim_end().len());
            }
        }
    }
    let (w, h) = pixels.map_or((1, 1), GrayImage::dimensions);
    let regions = lines
        .into_iter()
        .map(|line| {
            let b = line.bounds;
            ribotran_ocr_layout::Region {
                left: b.origin.x * f64::from(w),
                right: (b.origin.x + b.size.width) * f64::from(w),
                top: (1. - b.origin.y - b.size.height) * f64::from(h),
                bottom: (1. - b.origin.y) * f64::from(h),
                text: line.text,
            }
        })
        .collect();
    let text = ribotran_ocr_layout::render(regions);
    if !text.contains('（') {
        return text;
    }
    // A wrapped unit or identifier can end an open full-width parenthesis.
    let mut out = String::with_capacity(text.len());
    let mut open = false;
    for line in text.lines() {
        if !out.is_empty() {
            out.push('\n');
        }
        if open
            && let Some(prefix) = line.strip_suffix(')')
            && !line.contains(['(', '\t'])
        {
            out.push_str(prefix);
            out.push('）');
        } else {
            out.push_str(line);
        }
        open = !line.contains('\t')
            && line
                .rsplit_once('（')
                .is_some_and(|(_, tail)| !tail.contains('）'));
    }
    out
}

// A dropdown arrow adjacent to a label can be transcribed as a final V.
// Require a detached, shallow, symmetric stroke. A printed V is taller.
fn down_chevron(img: &GrayImage, rect: CGRect) -> bool {
    let (w, h) = img.dimensions();
    let left = (rect.origin.x * f64::from(w)) as u32;
    let right = (((rect.origin.x + rect.size.width) * f64::from(w)).ceil() as u32).min(w);
    let top = ((1. - rect.origin.y - rect.size.height) * f64::from(h)) as u32;
    let bottom = (((1. - rect.origin.y) * f64::from(h)).ceil() as u32).min(h);
    let height = bottom.saturating_sub(top);
    if height < 12 || right.saturating_sub(left) < 2 * height {
        return false;
    }
    let mut stroke = Vec::new();
    let mut gap = 0;
    for x in (left.max(right.saturating_sub(2 * height))..right).rev() {
        let bg = img[(x, top)][0];
        let mut ink = (top..bottom).filter(|&y| img[(x, y)][0].abs_diff(bg) > 65);
        if let Some(a) = ink.next() {
            if gap > 0 {
                break;
            }
            let b = ink.next_back().unwrap_or(a);
            if b - a > height / 4 {
                return false;
            }
            stroke.push((a + b) / 2);
        } else if !stroke.is_empty() {
            gap += 1;
        }
    }
    let n = stroke.len();
    if n < 9 || gap * 3 < height {
        return false;
    }
    let rise = stroke[n / 2].saturating_sub(stroke[0].max(stroke[n - 1]));
    stroke[0].abs_diff(stroke[n - 1]) <= height / 8
        && (n as u32 * 3..=n as u32 * 6).contains(&(10 * rise))
        && rise * 2 <= height
        && stroke.windows(2).all(|p| p[0].abs_diff(p[1]) <= 2)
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

pub(super) fn char_box(candidate: &VNRecognizedText, offset: usize, len: usize) -> Option<CGRect> {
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

    #[test]
    fn only_tiled_images_receive_the_larger_decode_budget() {
        assert!(fits(1440, 9000, 51_840_000));
        assert!(fits(2000, 12000, 96_000_000));
        assert!(!fits(2000, 12001, 24_002_000));
        assert!(!fits(4000, 3000, 48_000_000));
        assert!(!fits(1440, 9000, 103_680_000));
        assert!(!fits(1024, 16_385, 16_778_240));
    }

    #[test]
    fn transparent_pngs_retain_light_and_dark_ink_in_tiles() {
        for ink in [0_u8, 255] {
            let mut png = Cursor::new(Vec::new());
            let image = image::RgbaImage::from_fn(3, 1, |i, _| {
                image::Rgba([ink, ink, ink, [0, 128, 255][i as usize]])
            });
            image.write_to(&mut png, ImageFormat::Png).unwrap();
            let pixels = load_pixels(png.get_ref()).unwrap();
            assert_eq!(
                pixels.as_raw(),
                &[255 - ink, if ink == 0 { 127 } else { 128 }, ink]
            );
        }
    }
    use objc2_core_foundation::{CGPoint, CGSize};

    fn bounds(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn line(text: &str, x: f64, y: f64) -> Line {
        Line {
            term: None,
            bounds: bounds(x, y, 0.2, 0.08),
            text: text.into(),
            confidence: 1.,
        }
    }

    #[test]
    fn rows_read_left_to_right_even_when_baselines_differ() {
        let lines = vec![
            line("已连接", 0.8, 0.81),
            line("双语", 0.6, 0.6),
            line("RiboTran", 0.1, 0.8),
            line("译文", 0.2, 0.59),
        ];
        assert_eq!(render(lines, None), "RiboTran\n已连接\n译文\n双语");
    }

    #[test]
    fn row_tolerance_does_not_chain_across_lines() {
        let lines = vec![
            line("B", 0.7, 0.8),
            line("A", 0.4, 0.77),
            line("C", 0.1, 0.74),
        ];
        assert_eq!(render(lines, None).lines().last(), Some("C"));
    }

    #[test]
    fn a_wrapped_chinese_parenthesis_does_not_change_code() {
        let lines = vec![
            line("下载模型（约 6", 0., 0.7),
            line("MB)", 0., 0.5),
            line("open(x)", 0., 0.3),
        ];
        assert_eq!(render(lines, None), "下载模型（约 6\nMB）\nopen(x)");
    }

    #[test]
    fn a_detached_chevron_must_not_remove_a_real_v() {
        for bg in [0, 255] {
            for (left, scale, arrow) in [(60, 1, true), (50, 1, false), (60, 2, false)] {
                let mut img = GrayImage::from_pixel(84, 32, Luma([bg]));
                for x in 35..46 {
                    img[(x, 15)] = Luma([255 - bg]);
                }
                for x in 0_u32..=20 {
                    let y = 5 + scale * (10 - x.abs_diff(10));
                    img[(left + x, y)] = Luma([255 - bg]);
                }
                assert_eq!(down_chevron(&img, bounds(0., 0., 1., 1.)), arrow);
            }
        }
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
