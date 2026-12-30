//! Reread ambiguous fragments on the original pixels. Each alternate crop
//! must independently return identical text. Never synthesize a replacement.
use std::sync::{
    LazyLock,
    atomic::{AtomicBool, Ordering},
};

use image::{RgbImage, imageops};
use regex::Regex;
use rusto::{DetectTextResult, Frame, RustO, TextResult, image_impl::Mat};

pub(super) fn refine(
    engine: &mut RustO,
    pixels: &RgbImage,
    result: &mut DetectTextResult,
    cancel: &AtomicBool,
) {
    let DetectTextResult::Structured(items) = result else {
        return;
    };
    // A maximum of six small recognition passes, independent of document length.
    let mut budget = 3;
    for i in (0..items.len()).rev() {
        if budget == 0 || cancel.load(Ordering::Acquire) {
            break;
        }
        let Some(check) = candidate(items, i, pixels) else {
            continue;
        };
        budget -= 1;
        let Some((text, score)) = confirm(engine, pixels, items, i, check, cancel) else {
            continue;
        };
        if let Check::Gap(frame) = check {
            let Frame {
                left: x,
                top: y,
                width: w,
                height: h,
            } = frame;
            items[i].frame = frame;
            items[i].box_points = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
            items.remove(i + 1);
        }
        items[i].text = text;
        items[i].score = score;
    }
}

#[derive(Clone, Copy)]
enum Check {
    Gap(Frame),
    Glyph(usize, u8),
}

fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}')
}

fn candidate(items: &[TextResult], i: usize, pixels: &RgbImage) -> Option<Check> {
    let a = items.get(i)?;
    // Clock digits and uppercase commands before a path are only triggers
    // for a fresh read. Identifiers and arbitrary mixed-case words stay intact.
    static MIXED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:[01]?[0-9]|2[0-3]):[0-5]([oO])\b|^[A-Z]{1,5}(o)[A-Z]{1,5}\s+/").unwrap()
    });
    if a.score < 0.99
        && a.text.contains(['o', 'O'])
        && let Some(c) = MIXED.captures(&a.text)
    {
        return if let Some(m) = c.get(1) {
            Some(Check::Glyph(m.start(), b'0'))
        } else {
            Some(Check::Glyph(c.get(2)?.start(), b'O'))
        };
    }
    let b = items.get(i + 1)?;
    let first = a.text.trim();
    let last = b.text.trim();
    if !(1..=2).contains(&first.chars().count())
        || !first.chars().all(han)
        || !last.starts_with(han)
        || last.chars().filter(|c| han(*c)).take(3).count() < 3
    {
        return None;
    }
    let (a, b) = (a.frame, b.frame);
    let h = a.height.max(b.height);
    let width = b.left + b.width - a.left;
    let top = a.top.min(b.top);
    let height = (a.top + a.height).max(b.top + b.height) - top;
    let gap = b.left - a.left - a.width;
    if !(10.0..=160.0).contains(&h)
        || a.height.min(b.height) < 0.65 * h
        || (a.top - b.top).abs() > 0.25 * h
        || !(0.5..=2.5).contains(&(gap / h))
        || height > 1.25 * h
        || !(1.0..=24.0).contains(&(width / h))
        || a.left < 0.0
        || top < 0.0
        || b.left + b.width > pixels.width() as f32
        || top + height > pixels.height() as f32
    {
        return None;
    }
    // A real column boundary rarely has continuous text over the gap
    // in the same column on both sides of the current row.
    let covers = |item: &TextResult, side: f32| {
        let r = item.frame;
        (r.left - a.left).abs() < 0.65 * h
            && r.left + r.width > b.left + 0.5 * h
            && (0.75..=3.2).contains(&((r.top - a.top) * side / h))
    };
    if !items[..i].iter().rev().take(16).any(|r| covers(r, -1.0))
        || !items[i + 2..].iter().take(16).any(|r| covers(r, 1.0))
    {
        return None;
    }
    let x = (a.left + a.width + 0.2 * gap) as u32;
    let y = (top + height * 0.25) as u32;
    let crop = imageops::crop_imm(pixels, x, y, (gap * 0.6) as u32, (height * 0.5) as u32);
    let gray = imageops::grayscale(&*crop);
    let levels = gray.as_raw();
    if levels.iter().max()? - levels.iter().min()? < 50 {
        return None;
    }
    Some(Check::Gap(Frame::new(width, height, top, a.left)))
}

fn confirm(
    engine: &mut RustO,
    pixels: &RgbImage,
    items: &[TextResult],
    i: usize,
    check: Check,
    cancel: &AtomicBool,
) -> Option<(String, f32)> {
    let item = &items[i];
    let frame = match check {
        Check::Gap(merged) => merged,
        Check::Glyph(..) => item.frame,
    };
    let edge = (frame.height / 8.0).round() as i32;
    if !(1..=20).contains(&edge) {
        return None;
    }
    // Tilted line bounds include extra blank rows at the corners.
    let skew = (item.box_points[1].1 - item.box_points[0].1).abs();
    let variants = match check {
        Check::Gap(_) => [(0, 0), (0, -edge)],
        Check::Glyph(..) if skew > frame.height * 0.15 => [(edge, 0), (edge, -edge / 2)],
        Check::Glyph(..) => [(edge, edge), (0, edge * 3 / 2)],
    };
    let mut bounds = None;
    let mut first = None;
    let mut confidence = 1.0_f32;
    for (px, py) in variants {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let x = (frame.left.floor() as u32).saturating_sub(px as u32);
        let y = (frame.top.floor() as u32).saturating_add_signed(-py);
        let right = ((frame.left + frame.width).ceil() as u32)
            .saturating_add_signed(px)
            .min(pixels.width());
        let bottom = ((frame.top + frame.height).ceil() as u32)
            .saturating_add_signed(py)
            .min(pixels.height());
        let (w, h) = (right.checked_sub(x)?, bottom.checked_sub(y)?);
        if bounds.replace((x, y, w, h)) == Some((x, y, w, h))
            || !(8..=192).contains(&h)
            || !(8..=1792).contains(&w)
            || w > 32 * h
        {
            return None;
        }
        let data = imageops::crop_imm(pixels, x, y, w, h).to_image().into_raw();
        let mat = Mat::from_rgb8(w, h, data).ok()?;
        let output = engine.rec.run(&[mat], true).ok()?;
        let line = output.txts.into_iter().next()?;
        let score = output.scores.into_iter().next()?;
        let conf = output.word_infos.into_iter().next()??.confs;
        if !accepts(items, i, check, &line, score, &conf)
            || first.as_ref().is_some_and(|old| old != &line)
        {
            return None;
        }
        confidence = confidence.min(score);
        first = Some(line);
    }
    Some((first?, confidence))
}

fn accepts(
    items: &[TextResult],
    i: usize,
    check: Check,
    line: &str,
    score: f32,
    conf: &[f32],
) -> bool {
    let old = &items[i].text;
    if conf.len() != line.chars().count() {
        return false;
    }
    match check {
        Check::Gap(_) => line
            .strip_prefix(old.trim())
            .and_then(|s| s.strip_suffix(items[i + 1].text.trim()))
            .is_some_and(|mid| {
                score >= 0.97
                    && conf.iter().all(|&v| v >= 0.8)
                    && (1..=4).contains(&mid.chars().count())
                    && mid.chars().any(han)
                    && mid
                        .chars()
                        .all(|c| han(c) || matches!(c, '，' | '、' | '。' | '！' | '？'))
            }),
        Check::Glyph(at, expected) => {
            score >= 0.95
                && line.as_bytes().get(at) == Some(&expected)
                && line.as_bytes()[..at] == old.as_bytes()[..at]
                && line.as_bytes()[at + 1..] == old.as_bytes()[at + 1..]
                && conf
                    .get(old[..at].chars().count())
                    .is_some_and(|&v| v >= 0.96)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, left: f32, top: f32, width: f32) -> TextResult {
        TextResult {
            text: text.into(),
            score: 0.93,
            frame: Frame::new(width, 20., top, left),
            box_points: [(0., 0.); 4],
        }
    }

    #[test]
    fn gap_needs_ink_and_continuous_text_above_and_below() {
        let mut items = [
            item("记得带上外套", 10., 10., 120.),
            item("山", 10., 40., 20.),
            item("风吹得很大", 60., 40., 85.),
            item("到山顶再喝水", 10., 70., 120.),
        ];
        let mut pixels = RgbImage::new(160, 100);
        assert!(candidate(&items, 1, &pixels).is_none());
        pixels.put_pixel(45, 50, image::Rgb([255; 3]));
        let check = candidate(&items, 1, &pixels).unwrap();
        let Check::Gap(f) = check else { panic!() };
        assert_eq!((f.left, f.top, f.width, f.height), (10., 40., 135., 20.));
        let read = |s: &str| accepts(&items, 1, check, s, 0.99, &vec![0.98; s.chars().count()]);
        assert!(read("山上，风吹得很大"));
        assert!(!read("山，风吹得很大"));
        assert!(!read("山1风吹得很大"));
        assert!(!read("山上风吹得很小"));
        assert!(!accepts(
            &items,
            1,
            check,
            "山上风吹得很大",
            0.99,
            &[0.75; 7]
        ));
        items[3].frame.top = 11.;
        assert!(candidate(&items, 1, &pixels).is_none());
        items[3] = item("独立列", 10., 70., 20.);
        assert!(candidate(&items, 1, &pixels).is_none());
    }

    #[test]
    fn requires_the_model_to_read_only_one_confident_changed_glyph() {
        let pixels = RgbImage::new(200, 50);
        for (initial, read, wrong) in [
            ("到站 09:4o", "到站 09:40", "到站 09:50"),
            ("MoVE /files", "MOVE /files", "MOVE /file"),
        ] {
            let items = [item(initial, 10., 10., 150.)];
            let check = candidate(&items, 0, &pixels).unwrap();
            let confirmed = |s: &str, score: f32| {
                accepts(&items, 0, check, s, 0.98, &vec![score; s.chars().count()])
            };
            assert!(confirmed(read, 0.99));
            assert!(!confirmed(initial, 0.99));
            assert!(!confirmed(wrong, 0.99));
            assert!(!confirmed(read, 0.8));
            assert!(!accepts(&items, 0, check, read, 0.99, &[]));
        }
    }

    #[test]
    fn ignores_ordinary_words_and_identifiers() {
        let pixels = RgbImage::new(200, 50);
        for s in [
            "MoVE notes",
            "BoOk /shelf",
            "QO-4o",
            "12:6o",
            "25:3o",
            "A03:2oB",
        ] {
            assert!(candidate(&[item(s, 10., 10., 150.)], 0, &pixels).is_none());
        }
        let mut item = item("12:4o", 10., 10., 150.);
        item.score = 0.999;
        assert!(candidate(&[item], 0, &pixels).is_none());
    }
}
