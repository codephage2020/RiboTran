//! Recover isolated upright cells after RustO rotates tall boxes by 90 degrees.
//! Keep the original recognition threshold after inspecting these boxes.
mod missing;
use super::{ServiceError, check_active};
use image::RgbImage;
use rusto::{RustO, TextResult, image_impl::Mat};
use std::sync::atomic::AtomicBool;

fn cell(row: &[TextResult]) -> bool {
    let [before, item, after] = row else {
        return false;
    };
    let f = item.frame;
    if !(10.0..=96.0).contains(&f.height)
        || !(6.0..=80.0).contains(&f.width)
        || item.text.chars().nth(2).is_some()
        // Protect confident short codes and symbols from a one-character read.
        || (item.score >= 0.8 && (item.text.chars().nth(1).is_some()
            || !item.text.chars().all(char::is_alphanumeric)))
    {
        return false;
    }
    // Reproduce get_rotate_crop_image's *integer* side lengths. Box frames
    // use floating point extents and miss cells exactly on the 1.5 boundary.
    let p = item.box_points;
    let side = |i: usize, j: usize| (p[i].0 - p[j].0).hypot(p[i].1 - p[j].1);
    let width = side(0, 1).max(side(2, 3)).trunc();
    let height = side(0, 3).max(side(1, 2)).trunc();
    if !(1.5..=2.25).contains(&(height / width))
        || (p[1].1 - p[0].1).abs() > 0.15 * f.height
        || (p[3].0 - p[0].0).abs() > 0.15 * f.height
    {
        return false;
    }
    // Both adjacent fields must be horizontal, on this row and separated
    // from the isolated cell by whitespace.
    let aligned = |other: &TextResult| {
        let r = other.frame;
        (r.top + r.height * 0.5 - f.top - f.height * 0.5).abs() <= f.height * 0.3
            && other.score >= 0.8
            && (0.6..=1.6).contains(&(r.height / f.height))
            && r.width >= r.height
            && !other.text.trim().is_empty()
    };
    aligned(before)
        && aligned(after)
        && f.left - before.frame.left - before.frame.width >= f.height * 0.5
        && after.frame.left - f.left - f.width >= f.height * 0.5
}

fn crop(pixels: &RgbImage, f: rusto::Frame) -> Option<Mat> {
    if !(f.top >= 0.0 && f.left >= 0.0) {
        return None;
    }
    let (x, y) = (f.left.floor() as u32, f.top.floor() as u32);
    let right = (f.left + f.width).ceil() as u32;
    let bottom = (f.top + f.height).ceil() as u32;
    if right > pixels.width() || bottom > pixels.height() || right <= x || bottom <= y {
        return None;
    }
    let data = image::imageops::crop_imm(pixels, x, y, right - x, bottom - y)
        .to_image()
        .into_raw();
    Mat::from_rgb8(right - x, bottom - y, data).ok()
}

fn accepted(word: &str, score: f32) -> bool {
    score >= 0.98 && matches!(word.as_bytes(), [ch] if ch.is_ascii_alphanumeric())
}

pub(super) fn refine(
    engine: &mut RustO,
    pixels: &RgbImage,
    items: &mut Vec<TextResult>,
    cancel: &AtomicBool,
) -> Result<(), ServiceError> {
    let candidates: Vec<_> = items
        .windows(3)
        .enumerate()
        .filter(|(_, row)| cell(row))
        .map(|(i, _)| i + 1)
        .take(256)
        .collect();
    for indices in candidates.chunks(6) {
        check_active(cancel)?;
        let (ids, crops): (Vec<_>, Vec<_>) = indices
            .iter()
            .filter_map(|&i| Some((i, crop(pixels, items[i].frame)?)))
            .unzip();
        if crops.is_empty() {
            continue;
        }
        let Ok(read) = engine.rec.run(&crops, false) else {
            break;
        };
        check_active(cancel)?;
        for ((id, word), score) in ids.into_iter().zip(read.txts).zip(read.scores) {
            if accepted(&word, score) {
                items[id].text = word;
                items[id].score = score;
            }
        }
    }
    items.retain(|item| item.score >= engine.global.text_score);
    missing::recover(engine, pixels, items, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(left: f32, width: f32, height: f32, text: &str) -> TextResult {
        let right = left + width;
        let top = 20.;
        let bottom = top + height;
        let box_points = [(left, top), (right, top), (right, bottom), (left, bottom)];
        TextResult {
            text: text.into(),
            score: 0.99,
            box_points,
            frame: rusto::Frame::from_points(&box_points),
        }
    }
    fn row() -> [TextResult; 3] {
        [
            item(5., 80., 32., "Product"),
            item(120., 20.8, 30.1, "9"),
            item(180., 66., 33., "10.95"),
        ]
    }
    #[test]
    fn matches_the_integer_rotation_boundary() {
        let mut r = row();
        assert!(cell(&r));
        r[1] = item(120., 20.8, 29.9, "9");
        assert!(!cell(&r));
        r[1] = item(120., 12., 32., "9");
        assert!(!cell(&r));
        r[1] = item(120., 20., 32., "9");
        r[1].box_points[1].1 += 8.;
        assert!(!cell(&r));
    }
    #[test]
    fn requires_two_reliable_fields_on_the_same_row() {
        let mut r = row();
        assert!(!cell(&r[..2]));
        r[0].score = 0.3;
        assert!(!cell(&r));
        r = row();
        r[2].frame.top += 20.;
        assert!(!cell(&r));
        r = row();
        r[2].frame.left = 144.;
        assert!(!cell(&r));
        r = row();
        r[1].text = "08".into();
        assert!(!cell(&r));
        r[1].score = 0.65;
        assert!(cell(&r));
        r[1].text = "100".into();
        assert!(!cell(&r));
    }
    #[test]
    fn requires_one_unambiguous_alphanumeric_reading() {
        assert!(accepted("8", 0.99));
        assert!(accepted("F", 0.99));
        for s in ["", "-", "0.", " 1", "£5", "三", "11"] {
            assert!(!accepted(s, 1.));
        }
        assert!(!accepted("9", 0.95));
        assert!(!accepted("9", f32::NAN));
    }
    #[test]
    fn rejects_crops_outside_the_image() {
        let image = RgbImage::new(141, 51);
        assert!(crop(&image, row()[1].frame).is_some());
        assert!(crop(&image, item(121., 20.8, 30.1, "9").frame).is_none());
        assert!(crop(&image, item(-2., 20.8, 30.1, "9").frame).is_none());
        assert!(crop(&image, item(120., 20.8, 31.1, "9").frame).is_none());
    }
}
