//! A recurring quantity column can locate a missed cell. Only matching
//! recognizer output from two crops of an actual glyph may fill it.
use super::{AtomicBool, RgbImage, RustO, ServiceError, TextResult, check_active, crop};
use rusto::Frame;

fn y(t: &TextResult) -> f32 {
    t.frame.top + t.frame.height * 0.5
}

fn right(t: &TextResult) -> f32 {
    t.frame.left + t.frame.width
}

// Restrict this pass to aligned item codes, descriptions and decimal prices.
fn trusted(left: &TextResult, desc: &TextResult, price: &TextResult) -> bool {
    let p = price
        .text
        .trim()
        .trim_start_matches(['-', '+', '$', '¥', '€', '£']);
    let Some((whole, fraction)) = p.split_once(['.', ',']) else {
        return false;
    };
    !whole.is_empty()
        && whole.bytes().all(|v| v.is_ascii_digit())
        && fraction.len() == 2
        && fraction.bytes().all(|v| v.is_ascii_digit())
        && left.text.chars().any(|c| c.is_ascii_digit())
        && desc.text.chars().any(char::is_alphabetic)
        && [left, desc, price]
            .iter()
            .all(|t| t.score >= 0.8 && t.frame.width >= t.frame.height)
}

// The same field must appear above and below. A real blank between two
// missed digits can leave three adjacent rows without a quantity box.
fn suspected(rows: &[(usize, &[TextResult])], i: usize) -> Option<(f32, f32, f32)> {
    let [left, desc, price] = rows[i].1 else {
        return None;
    };
    let h = left.frame.height;
    if !(16.0..=96.).contains(&h) || !trusted(left, desc, price) {
        return None;
    }
    let guide = |j: usize| {
        let [l, d, qty, p] = rows.get(j)?.1 else {
            return None;
        };
        if !trusted(l, d, p)
            || (left.frame.left - l.frame.left).abs() > 0.35 * h
            || (desc.frame.left - d.frame.left).abs() > 0.35 * h
            || (right(p) - right(price)).abs() > 0.35 * h
            || !(1..=2).contains(&qty.text.len())
            || !qty.text.bytes().all(|b| b.is_ascii_digit())
            || qty.score < 0.9
            || (qty.frame.height - h).abs() > 0.45 * h
        {
            return None;
        }
        let step = (y(l) - y(left)) / (j as f32 - i as f32);
        if !(0.75..=2.).contains(&(step / h)) {
            return None;
        }
        Some((qty, step))
    };
    let (a, step_a) = (1..=4).find_map(|k| guide(i.checked_sub(k)?))?;
    let (b, step_b) = (1..=4).find_map(|k| guide(i + k))?;
    if (step_a - step_b).abs() > 0.22 * h || (right(a) - right(b)).abs() > 0.33 * h {
        return None;
    }
    // Estimate the center of the rightmost character from both observed cells.
    let center = |q: &TextResult| right(q) - 0.5 * q.frame.width / q.text.len() as f32;
    let x = center(a).midpoint(center(b));
    if (x - right(desc)).min(price.frame.left - x) < h {
        return None;
    }
    Some((x, y(left).midpoint(y(price)), h))
}

// Require a clear border around the ink. A horizontal rule, isolated mark or a
// blank row between two marks should not trigger a recognition attempt.
fn ink(pixels: &RgbImage, (x, y, h): (f32, f32, f32), gap: std::ops::Range<u32>) -> Option<Frame> {
    let x1 = (x - h * 0.55).round() as u32;
    let x2 = (x + h * 0.55).round() as u32;
    let y1 = (y - h * 0.42).round() as u32;
    let y2 = (y + h * 0.42).round() as u32;
    // Two tight crops can both confirm the last digit of a wider quantity.
    // Reject other ink anywhere between the description and price, including
    // raised marks just above the digit. Skip unusually wide gaps outright.
    let top_guard = (y - h * 0.5).floor() as u32;
    let bottom_guard = (y + h * 0.5).floor() as u32;
    if gap.start >= x1
        || gap.end <= x2
        || gap.end > pixels.width()
        || gap.len() as f32 > 20. * h
        || bottom_guard > pixels.height()
        || y < h * 0.5
    {
        return None;
    }
    let luma = |x, y| {
        let [r, g, b] = pixels[(x, y)].0;
        (u16::from(r) + 2 * u16::from(g) + u16::from(b)) / 4
    };
    let bg = luma(x1, y1);
    let paper = pixels[(x1, y1)].0;
    let (mut left, mut top, mut right, mut bottom) = (x2, y2, x1, y1);
    let mut count = 0;
    for j in top_guard..bottom_guard {
        let mut any = false;
        for i in gap.clone() {
            if i <= x1 || i >= x2 || j <= y1 || j >= y2 {
                // Even a faint or coloured unit rules out a bare digit.
                if pixels[(i, j)]
                    .0
                    .into_iter()
                    .zip(paper)
                    .any(|(p, b)| p.abs_diff(b) >= 24)
                {
                    return None;
                }
                continue;
            }
            if luma(i, j).abs_diff(bg) >= 60 {
                left = left.min(i);
                top = top.min(j);
                right = right.max(i + 1);
                count += 1;
                any = true;
            }
        }
        if any {
            if j != top && bottom != j {
                return None;
            }
            bottom = j + 1;
        }
    }
    if count < 18 {
        return None;
    }
    let w = (right - left) as f32;
    let ht = (bottom - top) as f32;
    if !(0.27..=0.74).contains(&(ht / h))
        || !(0.25..=0.98).contains(&(w / ht))
        || !(0.15..=0.8).contains(&(count as f32 / (w * ht)))
    {
        return None;
    }
    Some(Frame::new(w, ht, top as f32, left as f32))
}

fn expand(frame: Frame, margin: f32) -> Frame {
    let pad = (frame.height * margin).round();
    Frame::new(
        frame.width + 2. * pad,
        frame.height + 2. * pad,
        frame.top - pad,
        frame.left - pad,
    )
}

fn confirmed(a: &str, b: &str, s1: f32, s2: f32) -> bool {
    a == b && s1 >= 0.99 && s2 >= 0.99 && matches!(a.as_bytes(), [c] if c.is_ascii_digit())
}

fn confirm(engine: &mut RustO, pixels: &RgbImage, ink: Frame) -> Option<TextResult> {
    let (small, large) = (expand(ink, 0.2), expand(ink, 0.3));
    if small.width == large.width {
        return None;
    }
    let crops = [crop(pixels, small)?, crop(pixels, large)?];
    let r = engine.rec.run(&crops, false).ok()?;
    let ([a, b], [sa, sb]) = (r.txts.as_slice(), r.scores.as_slice()) else {
        return None;
    };
    if !confirmed(a, b, *sa, *sb) {
        return None;
    }
    let (left, top) = (large.left, large.top);
    let (right, bottom) = (left + large.width, top + large.height);
    Some(TextResult {
        text: a.clone(),
        score: sa.min(*sb),
        frame: large,
        box_points: [(left, top), (right, top), (right, bottom), (left, bottom)],
    })
}

pub(super) fn recover(
    engine: &mut RustO,
    pixels: &RgbImage,
    items: &mut Vec<TextResult>,
    cancel: &AtomicBool,
) -> Result<(), ServiceError> {
    check_active(cancel)?;
    let mut rows = Vec::new();
    let mut start = 0;
    while let Some(first) = items.get(start) {
        let end = start
            + 1
            + items[start + 1..]
                .iter()
                .take_while(|r| (y(first) - y(r)).abs() <= first.frame.height * 0.3)
                .count();
        rows.push((start, &items[start..end]));
        start = end;
    }
    let mut added = Vec::new();
    for (i, (start, row)) in rows.iter().enumerate() {
        check_active(cancel)?;
        let Some(at) = suspected(&rows, i) else {
            continue;
        };
        let gap = right(&row[1]).ceil() as u32..row[2].frame.left.floor() as u32;
        let Some(glyph) = ink(pixels, at, gap) else {
            continue;
        };
        added.push((start + 2, glyph));
        if added.len() == 16 {
            break;
        }
    }
    for (index, glyph) in added.into_iter().rev() {
        check_active(cancel)?;
        if let Some(item) = confirm(engine, pixels, glyph) {
            items.insert(index, item);
        }
    }
    check_active(cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_numeric_guides_on_both_sides_of_a_receipt_gap() {
        let row = |top: f32, quantity: &str| {
            [
                (0., 50., "SKU12"),
                (65., 85., "String"),
                (205., 18., quantity),
                (290., 55., "12.50"),
            ]
            .into_iter()
            .filter(|(_, _, text)| !text.is_empty())
            .map(|(left, width, text)| TextResult {
                frame: Frame::new(width, 25., top, left),
                score: 1.,
                text: text.into(),
                box_points: [(0., 0.); 4],
            })
            .collect::<Vec<_>>()
        };
        let above = row(0., "1");
        let gap = row(30., "");
        let mut below = row(60., "6");
        let check = |r: &[TextResult]| suspected(&[(0, &above), (4, &gap), (7, r)], 1);
        assert!(check(&below).is_some());
        assert!(check(&gap).is_none());
        assert!(check(&row(60., "F")).is_none());
        assert!(check(&row(90., "6")).is_none());
        below[2].frame.left += 18.;
        assert!(check(&below).is_none());
    }

    #[test]
    fn blank_cells_thin_rules_and_scattered_marks_are_ineligible() {
        for bg in [0u8, 255] {
            let check = |mark: fn(u32, u32) -> bool| {
                let image = RgbImage::from_fn(60, 60, |x, y| {
                    image::Rgb([if mark(x, y) { 255 - bg } else { bg }; 3])
                });
                ink(&image, (30., 30., 36.), 0..60)
            };
            assert!(check(|_, _| false).is_none());
            assert!(check(|x, _| x == 30).is_none());
            assert!(check(|_, y| y == 30).is_none());
            assert!(check(|x, y| (25..32).contains(&x) && (y == 24 || y == 34)).is_none());
            assert!(
                check(|x, y| (25..35).contains(&x) && (23..37).contains(&y) && (x < 28 || y < 26))
                    .is_some()
            );
        }
    }

    #[test]
    fn a_confirmable_digit_must_be_the_only_ink_in_the_quantity_cell() {
        for paper in [0u8, 255] {
            let check = |mark: fn(u32, u32) -> bool| {
                let pixels = RgbImage::from_fn(200, 100, |x, y| {
                    let digit =
                        (96..106).contains(&x) && (43..57).contains(&y) && (x < 99 || y < 46);
                    image::Rgb(
                        [if digit || mark(x, y) {
                            255 - paper
                        } else {
                            paper
                        }; 3],
                    )
                });
                ink(&pixels, (100., 50., 40.), 25..175)
            };
            assert!(check(|_, _| false).is_some());
            // Spaced tens, trailing units, a minus sign and a raised note.
            assert!(check(|x, y| (68..72).contains(&x) && (44..56).contains(&y)).is_none());
            assert!(check(|x, y| (140..153).contains(&x) && (46..55).contains(&y)).is_none());
            assert!(check(|x, y| (36..46).contains(&x) && (49..51).contains(&y)).is_none());
            assert!(check(|x, y| (107..111).contains(&x) && (31..33).contains(&y)).is_none());
            // Other fields and neighbouring rows are outside this cell.
            assert!(check(|x, y| !(25..175).contains(&x) || !(30..70).contains(&y)).is_some());
        }
    }

    #[test]
    fn a_faint_or_coloured_unit_can_have_almost_the_same_luminance_as_the_paper() {
        let mut image = RgbImage::from_fn(200, 100, |x, y| {
            let digit = (96..106).contains(&x) && (43..57).contains(&y) && (x < 99 || y < 46);
            image::Rgb([if digit { 0 } else { 128 }; 3])
        });
        assert!(ink(&image, (100., 50., 40.), 25..175).is_some());
        for mark in [[164, 164, 164], [168, 128, 88]] {
            for i in 135..141 {
                image[(i, 50)] = image::Rgb(mark);
            }
            assert!(ink(&image, (100., 50., 40.), 25..175).is_none());
        }
    }

    #[test]
    fn both_crops_must_read_the_same_single_digit() {
        assert!(confirmed("7", "7", 0.99, 0.999));
        for (a, b) in [("7", "1"), ("00", "00"), ("O", "O"), ("", "")] {
            assert!(!confirmed(a, b, 1., 1.));
        }
        assert!(!confirmed("7", "7", 0.999, 0.98));
        assert!(!confirmed("7", "7", f32::NAN, 1.));
    }
}
