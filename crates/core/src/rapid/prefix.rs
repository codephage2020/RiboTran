//! Match an ambiguous leading vertical stroke against same-column letters and digits.
//! Only use clean, separable printed ink. Ambiguous or non-matching evidence abstains.
use image::{RgbImage, imageops};
use rusto::{DetectTextResult, TextResult};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn refine(pixels: &RgbImage, result: &mut DetectTextResult, cancel: &AtomicBool) {
    let DetectTextResult::Structured(items) = result else {
        return;
    };
    // Only original OCR labels can act as references. Never propagate a correction.
    let mut edits = Vec::new();
    let mut budget = 3;
    for i in 0..items.len() {
        if budget == 0 || cancel.load(Ordering::Acquire) {
            break;
        }
        let item = &items[i];
        if !(0.90..0.99).contains(&item.score) || !item.text.starts_with('1') {
            continue;
        }
        let Some(prefix) = code(&item.text) else {
            continue;
        };
        if !prefix.bytes().all(|x| x.is_ascii_digit()) {
            continue;
        }
        budget -= 1;
        let Some(stroke) = glyph(pixels, item, 0) else {
            continue;
        };
        if !stroke.stem() {
            continue;
        }
        let mut first: Option<&TextResult> = None;
        let mut letters = false;
        let mut digit = false;
        // Require two distinct letter examples and a visibly different digit in the same column.
        for r in &items[i.saturating_sub(48)..(i + 49).min(items.len())] {
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let Some(head) = code(&r.text) else { continue };
            if head.len() != prefix.len()
                || r.text.len() != item.text.len()
                || r.score < 0.90
                || (r.frame.left - item.frame.left).abs() > 3.
                || (r.frame.top - item.frame.top).abs() < item.frame.height
                || (r.frame.height / item.frame.height - 1.).abs() > 0.2
            {
                continue;
            }
            if head.starts_with('I') && glyph(pixels, r, 0).as_ref() == Some(&stroke) {
                if let Some(prev) = first {
                    letters |= prev.text != r.text
                        && (prev.frame.top - r.frame.top).abs() >= item.frame.height;
                } else {
                    first = Some(r)
                }
            }
            if r.score >= 0.99
                && let Some(n) = r.text.find('1')
                && n > prefix.len()
                && let Some(one) = glyph(pixels, r, n)
            {
                digit |= one.rows.len().abs_diff(stroke.rows.len()) <= 1
                    && one.width >= 2 * stroke.width
                    && one.rows.iter().any(|r| r.count_ones() < one.width);
            }
        }
        if letters
            && digit
            && let Some(reference) = first
        {
            edits.push((i, reference.text.as_bytes()[0] as char));
        }
    }
    if !cancel.load(Ordering::Acquire) {
        for (i, letter) in edits {
            items[i].text.replace_range(..1, &letter.to_string());
        }
    }
}

fn code(text: &str) -> Option<&str> {
    let (prefix, suffix) = text.split_once('-')?;
    ((2..=4).contains(&prefix.len())
        && (2..=6).contains(&suffix.len())
        && prefix
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && suffix.bytes().all(|c| c.is_ascii_digit()))
    .then_some(prefix)
}

#[derive(PartialEq)]
struct Ink {
    left: u32,
    width: u32,
    rows: Vec<u32>,
}
impl Ink {
    fn stem(&self) -> bool {
        let h = self.rows.len();
        h >= 12
            && self.width >= 2
            && self.width as usize * 4 <= h
            && self.rows[1..h - 1]
                .iter()
                .all(|r| r.count_ones() == self.width)
    }
}

fn glyph(pixels: &RgbImage, item: &TextResult, at: usize) -> Option<Ink> {
    let f = item.frame;
    let (x, y, w, h) = (
        f.left.floor() as u32,
        f.top.floor() as u32,
        f.width.ceil() as u32,
        f.height.ceil() as u32,
    );
    if f.top < 0.0
        || f.left < 0.0
        || !(20..=480).contains(&w)
        || !(16..=96).contains(&h)
        || x.checked_add(w)? > pixels.width()
        || y.checked_add(h)? > pixels.height()
    {
        return None;
    }
    let image = imageops::grayscale(&*imageops::crop_imm(pixels, x, y, w, h));
    let levels = image.as_raw();
    let lo = *levels.iter().min()?;
    let hi = *levels.iter().max()?;
    if hi - lo < 128 {
        return None;
    }
    let threshold = lo + (hi - lo) / 2;
    let light = image.get_pixel(0, 0)[0] > threshold;
    let ink = |i, j| (image.get_pixel(i, j)[0] <= threshold) == light;
    // Split on blank columns. An interior digit needs an unambiguous glyph index.
    let mut runs = Vec::new();
    let occupied = |i| (0..h).any(|j| ink(i, j));
    let mut i = 0;
    while i < w {
        if !occupied(i) {
            i += 1;
            continue;
        }
        let left = i;
        while i < w && occupied(i) {
            i += 1;
        }
        runs.push(left..i);
    }
    if runs.len() < 3
        || (at > 0 && runs.len() != item.text.len())
        || runs[0].start == 0
        || runs.last()?.end == w
    {
        return None;
    }
    let span = runs.get(at)?;
    let width = span.end - span.start;
    if width > 32 {
        return None;
    }
    let rows: Vec<u32> = (0..h)
        .map(|j| {
            span.clone()
                .fold(0, |mask, i| (mask << 1) | u32::from(ink(i, j)))
        })
        .collect();
    let top = rows.iter().position(|&v| v != 0)?;
    let bottom = rows.iter().rposition(|&v| v != 0)?;
    if top == 0 || bottom + 1 == rows.len() {
        return None;
    }
    Some(Ink {
        left: x + span.start,
        width,
        rows: rows[top..=bottom].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;
    use rusto::Frame;

    fn sheet() -> (RgbImage, Vec<TextResult>) {
        let mut page = RgbImage::new(48, 112);
        let mut rows = Vec::new();
        for (index, text) in ["18-74", "IA-23", "IK-35", "AV-12"].into_iter().enumerate() {
            let top = index as u32 * 28;
            for (j, x) in [4, 12, 20, 28, 36].into_iter().enumerate() {
                let hooked = index == 3 && j == 3;
                for y in 4..20 {
                    let width = if hooked && y < 7 { 6 } else { 2 };
                    for i in x..x + width {
                        page.put_pixel(i, top + y, Rgb([255; 3]));
                    }
                }
            }
            rows.push(TextResult {
                frame: Frame::new(48., 24., top as f32, 0.),
                score: if index == 3 { 0.999 } else { 0.96 },
                text: text.into(),
                box_points: [(0., 0.); 4],
            });
        }
        (page, rows)
    }

    fn observed(page: &RgbImage, items: &[TextResult], stop: bool) -> String {
        let mut detected = DetectTextResult::Structured(items.to_vec());
        refine(page, &mut detected, &AtomicBool::new(stop));
        let DetectTextResult::Structured(result) = detected else {
            panic!()
        };
        assert_eq!(result[1..], items[1..]);
        result[0].text.clone()
    }

    #[test]
    fn copies_only_the_shared_stem_with_a_different_digit_in_view() {
        let (mut page, rows) = sheet();
        assert_eq!(observed(&page, &rows, false), "I8-74");
        assert_eq!(observed(&page, &rows, true), "18-74");
        assert_eq!(observed(&page, &rows[..3], false), "18-74");
        for x in 6..10 {
            page.put_pixel(x, 4, Rgb([255; 3]));
        }
        assert_eq!(observed(&page, &rows, false), "18-74");
    }

    #[test]
    fn needs_two_distinct_matching_references_and_unclipped_ink() {
        let (mut page, mut rows) = sheet();
        rows[2].text = "IA-23".into();
        assert_eq!(observed(&page, &rows, false), "18-74");
        rows[2].text = "IK-35".into();
        page.put_pixel(4, 60, Rgb([0; 3]));
        assert_eq!(observed(&page, &rows, false), "18-74");
        rows[1].frame.left = -1.;
        assert!(glyph(&page, &rows[1], 0).is_none());
        rows[0].frame.width = f32::INFINITY;
        assert!(glyph(&page, &rows[0], 0).is_none());
    }
}
