//! Use bounded strips for long receipts and panoramic screenshots.
//! RustO's default detector scales the short side up to 736 px, even after
//! reducing the long side. Avoid re-expanding a long, narrow input.
use super::{ServiceError, check_active};
use image::RgbImage;
use rusto::{DetectTextResult, DetectionRunOptions, OcrRunOptions, RustO, TextResult};
use std::sync::atomic::AtomicBool;

const STRIP: u32 = 1600;
const SEARCH: u32 = 128;
const CONTEXT: u32 = 96;

pub(super) fn detect(
    engine: &mut RustO,
    pixels: &RgbImage,
    cancel: &AtomicBool,
) -> Result<DetectTextResult, ServiceError> {
    let (w, h) = pixels.dimensions();
    let (long, short) = (w.max(h), w.min(h));
    if short < 3 {
        return Ok(DetectTextResult::Structured(Vec::new()));
    }
    let wide = w > h;
    let count = if long > 2000 && (long >= short * 5 || long > 4096 && long >= short * 2) {
        long.div_ceil(STRIP)
    } else {
        1
    };
    let check_cells = h > 2000 && h / 2 >= w;
    let mut all = Vec::new();
    let mut single_line = wide;
    let mut start = 0;
    for index in 1..=count {
        check_active(cancel)?;
        let end = if index == count {
            long
        } else {
            cut(pixels, wide, long * index / count)
        };
        // For a vertical cut a single continuous line can span several
        // screens. Split it in a gap, without copying words on both sides.
        // On a scroll, give the detector context above and below each line.
        let (x, y, width, height) = if wide {
            (start, 0, end - start, h)
        } else {
            let top = start.saturating_sub(CONTEXT);
            (0, top, w, (end + CONTEXT).min(h) - top)
        };
        let offset = ((y * w + x) * 3) as usize;
        let mut options = options(width, height);
        // Keep the geometry of low-scoring sideways glyphs until the upright
        // check applies RustO's original confidence threshold.
        if check_cells {
            options.text_score = Some(0.0);
        }
        let result = engine
            .detect_text_rgb(
                &pixels.as_raw()[offset..],
                width,
                height,
                w as usize * 3,
                &options,
            )
            .map_err(|_| {
                ServiceError::Decode("本机 OCR 处理失败，请检查图片或更换图片。".into())
            })?;
        check_active(cancel)?;
        if count == 1 && !check_cells {
            return Ok(result);
        }
        let DetectTextResult::Structured(items) = result else {
            return Err(ServiceError::Decode("本机 OCR 未返回文字位置。".into()));
        };
        single_line &= items.len() == 1;
        for mut item in items {
            shift(&mut item, x, y);
            let center = item.frame.top + 0.5 * item.frame.height;
            if wide || (start as f32..end as f32).contains(&center) {
                all.push(item);
            }
        }
        start = end;
    }
    if check_cells {
        super::cells::refine(engine, pixels, &mut all, cancel)?;
    }
    if single_line {
        join_line(&mut all);
    }
    Ok(DetectTextResult::Structured(all))
}

// Restore a continuous single-line banner. Each strip must contain one
// long run on the same baseline extending right up to the next strip.
// Separate labels, amounts and multi-row grids keep their original boxes.
fn join_line(items: &mut Vec<TextResult>) {
    if items.len() < 2
        || items.iter().any(|r| {
            r.frame.width < 6. * r.frame.height
                || r.text
                    .chars()
                    .filter(|c| c.is_alphabetic())
                    .nth(5)
                    .is_none()
        })
        || items.windows(2).any(|pair| {
            let (a, b) = (pair[0].frame, pair[1].frame);
            let height = a.height.min(b.height);
            (a.top + a.height * 0.5 - b.top - b.height * 0.5).abs() > 0.2 * height
                || (a.height - b.height).abs() > 0.3 * height
                || (b.left - a.left - a.width).abs() > 0.45 * height
        })
    {
        return;
    }
    let (first, rest) = items.split_first_mut().unwrap();
    for next in rest {
        if first
            .text
            .ends_with(|c: char| c.is_ascii() && !c.is_whitespace())
            && next.text.starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            first.text.push(' ');
        }
        first.text.push_str(&next.text);
        first.score = first.score.min(next.score);
        first.box_points[1] = next.box_points[1];
        first.box_points[2] = next.box_points[2];
    }
    first.frame = rusto::Frame::from_points(&first.box_points);
    items.truncate(1);
}

fn shift(item: &mut TextResult, x: u32, y: u32) {
    item.frame.left += x as f32;
    item.frame.top += y as f32;
    for (px, py) in &mut item.box_points {
        *px += x as f32;
        *py += y as f32;
    }
}

fn options(width: u32, height: u32) -> OcrRunOptions {
    let short = width.min(height);
    let long = width.max(height);
    if long <= 3 * short {
        return OcrRunOptions::default();
    }
    OcrRunOptions {
        // Keep all box coordinates relative to the original strip. Automatic
        // vertical padding after rescaling can move boxes outside the source.
        width_height_ratio: Some(-1.),
        min_side_len: Some(1.),
        min_height: Some(1.),
        detection: Some(DetectionRunOptions {
            limit_side_len: Some((2000 * short / long).clamp(16, 736) as i32),
            ..Default::default()
        }),
        ..Default::default()
    }
}

// Look for a gutter or line gap near the target. Counting transitions instead
// of white pixels also works with dark backgrounds and alternating row colors.
fn cut(pixels: &RgbImage, wide: bool, target: u32) -> u32 {
    let across = if wide {
        pixels.height()
    } else {
        pixels.width()
    };
    let cost = |i| {
        let mut previous = None;
        let mut changes = 0u32;
        for j in 0..across {
            let [r, g, b] = if wide {
                pixels[(i, j)].0
            } else {
                pixels[(j, i)].0
            };
            let luma = (u16::from(r) + 2 * u16::from(g) + u16::from(b)) / 4;
            if let Some(last) = previous
                && luma.abs_diff(last) > 30
            {
                changes += 1;
            }
            previous = Some(luma);
        }
        changes
    };
    let scores: Vec<_> = (target - SEARCH..=target + SEARCH).map(cost).collect();
    if wide {
        // Keep small marks (especially punctuation) away from a crop edge.
        let mut first = 0;
        let mut best = None;
        for (i, &value) in scores.iter().enumerate() {
            if value > 0 {
                first = i + 1;
            } else if i + 1 - first >= 4 {
                let mid = target - SEARCH + (first + i + 1) as u32 / 2;
                best = best.max(Some((
                    (i + 1 - first).min(64),
                    std::cmp::Reverse(mid.abs_diff(target)),
                    mid,
                )));
            }
        }
        if let Some((_, _, position)) = best {
            return position;
        }
    }
    // Prefer the middle of a wide low-ink band, then the closest such gap.
    let mut best = (u32::MAX, u32::MAX, u32::MAX, u32::MAX);
    let mut pos = target;
    for i in 16..scores.len() - 16 {
        let current = target - SEARCH + i as u32;
        let key = (
            scores[i],
            scores[i - 3..=i + 3].iter().sum(),
            scores[i - 16..=i + 16].iter().sum(),
            current.abs_diff(target),
        );
        if key < best {
            best = key;
            pos = current;
        }
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::super::tests::segment;
    use super::*;

    #[test]
    fn adjacent_runs_share_one_baseline_and_preserve_script_spacing() {
        for (left, right, expected) in [
            (
                "Window seats",
                "available today",
                "Window seats available today",
            ),
            (
                "靠窗的阅读区",
                "增加了两排长桌。",
                "靠窗的阅读区增加了两排长桌。",
            ),
        ] {
            let mut parts = vec![segment(7., 4., 120., left), segment(2., 4., 150., right)];
            parts[1].score = 0.85;
            shift(&mut parts[1], 128, 0);
            join_line(&mut parts);
            assert_eq!(parts.len(), 1);
            assert_eq!(parts[0].text, expected);
            assert_eq!(parts[0].score, 0.85);
            assert_eq!(parts[0].frame.width, 273.);
            assert_eq!(parts[0].box_points[2], (280., 14.));
        }
    }

    #[test]
    fn separate_rows_gaps_and_numeric_fields_keep_their_boxes() {
        for next in [
            segment(102., 9., 100., "Dispatch"),
            segment(148., 5., 100., "Dispatch"),
            segment(102., 5., 100., "INV-10129"),
            segment(102., 5., 100., "$1,236.95"),
        ] {
            let mut parts = vec![segment(0., 5., 100., "Receiving"), next];
            join_line(&mut parts);
            assert_eq!(parts.len(), 2);
            shift(&mut parts[0], 0, 1738);
            assert_eq!(parts[0].frame.top, 1743.);
            assert_eq!(parts[0].box_points[3], (0., 1753.));
        }
    }

    #[test]
    fn cut_prefers_a_clear_gap_on_either_axis_and_background() {
        for background in [0, 255] {
            let page = RgbImage::from_fn(400, 60, |x, y| {
                let ink = !(226..266).contains(&x) && y % 12 < 7;
                image::Rgb([if ink { 255 - background } else { background }; 3])
            });
            assert_eq!(cut(&page, true, 200), 246);
            let rotated = image::imageops::rotate90(&page);
            assert!((242..250).contains(&cut(&rotated, false, 200)));
        }
    }

    #[test]
    fn ordinary_pages_keep_defaults_and_narrow_strips_bound_upscaling() {
        assert!(options(1200, 1600).detection.is_none());
        for (width, height, limit) in [(1600, 80, 100), (240, 1500, 320), (1600, 3, 16)] {
            let opts = options(width, height);
            assert_eq!(opts.width_height_ratio, Some(-1.));
            assert_eq!(opts.detection.unwrap().limit_side_len, Some(limit));
        }
    }
}
