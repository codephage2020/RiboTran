//! A small glyph can disappear when Vision scales a full page. Recheck
//! uncertain short lines at native resolution, keeping the page geometry.
use super::{Line, Pass, check_active, layout::han, read_lines};
use image::{GrayImage, ImageFormat};
use objc2::AnyThread;
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSData, NSDictionary};
use objc2_vision::VNImageRequestHandler;
use std::{io::Cursor, sync::atomic::AtomicBool};

pub(super) fn crop(img: &GrayImage, b: CGRect, side: f64, cancel: &AtomicBool) -> Option<Line> {
    check_active(cancel).ok()?;
    let (w, h) = img.dimensions();
    let height = b.size.height * f64::from(h);
    let x = (b.origin.x * f64::from(w) - height * side).floor() as u32;
    let y = ((1. - b.origin.y - b.size.height) * f64::from(h) - height * 0.1).floor() as u32;
    let right = ((b.origin.x + b.size.width) * f64::from(w) + height * side).ceil() as u32;
    let bottom = ((1. - b.origin.y) * f64::from(h) + height * 0.1).ceil() as u32;
    let width = right.min(w).checked_sub(x)?;
    let height = bottom.min(h).checked_sub(y)?;
    if !(12..=128).contains(&height) || !(16..=1024).contains(&width) {
        return None;
    }
    let tile = image::imageops::crop_imm(img, x, y, width, height).to_image();
    let mut data = Cursor::new(Vec::new());
    tile.write_to(&mut data, ImageFormat::Png).ok()?;
    let handler = VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &NSData::with_bytes(data.get_ref()),
        &NSDictionary::new(),
    );
    let mut read = read_lines(&handler, Pass::AutoCpu, None, cancel).ok()?;
    (read.len() == 1).then(|| read.remove(0))
}

fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

// Replace one interior Han character. Retain all original whitespace,
// punctuation, digit runs and the surrounding text.
fn replacement(original: &str, candidate: &str) -> Option<String> {
    let mut chars = candidate.chars().filter(|c| !c.is_whitespace());
    let mut change = None;
    for (i, c) in original.char_indices().filter(|(_, c)| !c.is_whitespace()) {
        let new = chars.next()?;
        if new != c {
            if change.is_some()
                || !han(c)
                || !han(new)
                || !original[..i].ends_with(han)
                || !original[i + c.len_utf8()..].starts_with(han)
            {
                return None;
            }
            change = Some((i..i + c.len_utf8(), new));
        }
    }
    let (range, new) = change?;
    let mut out = original.to_owned();
    out.replace_range(range, &new.to_string());
    chars.next().is_none().then_some(out)
}

pub(super) fn sentences(lines: &mut [Line], img: &GrayImage, cancel: &AtomicBool) {
    let weak = |line: &&mut Line| {
        let s = &line.text;
        // A score tie is usable only with a fixed numeric anchor. Check
        // that at least one side has space for a genuinely wider crop.
        line.confidence <= 0.5
            && (line.confidence < 0.5 || s.bytes().any(|b| b.is_ascii_digit()))
            && (1. - line.bounds.size.width) * f64::from(img.width())
                >= line.bounds.size.height * f64::from(img.height())
            && s.chars().count() <= 24
            && s.strip_suffix(['。', '！', '？']).is_some_and(|t| {
                t.chars()
                    .all(|c| han(c) || c.is_ascii_digit() || c.is_whitespace())
                    && t.chars().filter(|&c| han(c)).nth(3).is_some()
            })
    };
    for line in lines.iter_mut().filter(weak).take(2) {
        // Require agreement with a second crop containing a full character
        // of extra context on either side, while keeping nearby rows out.
        let threshold = if line.text.bytes().any(|b| b.is_ascii_digit()) {
            0.5
        } else {
            0.9
        };
        if let Some(tight) = crop(img, line.bounds, 0.1, cancel)
            && tight.confidence >= threshold
            && let Some(text) = replacement(&line.text, &tight.text)
            && let Some(wide) = crop(img, line.bounds, 1., cancel)
            && wide.confidence >= threshold
            && compact(&tight.text) == compact(&wide.text)
        {
            line.text = text;
        }
    }
}

// A second language can recover a missing interior letter in a Latin
// name. Both words must also be visible in the original image crop.
fn name(original: &str, english: &str) -> Option<String> {
    let (prefix, last) = original.rsplit_once(' ')?;
    let prev = prefix.split_whitespace().next_back()?;
    let mut words = english.split_whitespace().rev();
    let new = words.next()?;
    if words.next() != Some(prev)
        || !prev.bytes().any(|b| b.is_ascii_alphabetic())
        || !prev.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
        || original.chars().any(char::is_numeric)
        || last.len() < 4
        || new.len() != last.len() + 1
        || !last
            .bytes()
            .chain(new.bytes())
            .all(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    let i = last.bytes().zip(new.bytes()).position(|(x, y)| x != y)?;
    (i > 0 && new.as_bytes()[i].is_ascii_lowercase() && last[i..] == new[i + 1..])
        .then(|| format!("{prefix} {new}"))
}

// An ASCII x in a measurement is ambiguous. The English observation
// must show a multiplication sign with the exact two operands.
fn dimension(original: &str, english: &str) -> Option<String> {
    fn operands(text: &str, separator: char) -> Option<(&str, &str)> {
        let (a, b) = text.split_once(separator)?;
        let left = a.trim_end().rsplit(|c: char| !c.is_ascii_digit()).next()?;
        let right = b.trim_start().split(|c: char| !c.is_ascii_digit()).next()?;
        (!left.is_empty() && !right.is_empty() && !left.starts_with('0') && !b.contains(separator))
            .then_some((left, right))
    }
    (operands(original, 'x')? == operands(english, '×')?).then(|| original.replacen('x', "×", 1))
}

pub(super) fn bilingual(
    lines: &mut [Line],
    english: &[Line],
    img: &GrayImage,
    cancel: &AtomicBool,
) {
    if lines.len() > 500 || english.len() > 500 {
        return;
    }
    let mut budget = 2;
    for line in lines
        .iter_mut()
        .filter(|l| l.confidence <= 0.5 && l.text.chars().any(han))
    {
        let mut matches = english.iter().filter(|l| l.bounds == line.bounds);
        let Some(other) = matches.next() else {
            continue;
        };
        if matches.next().is_some() || other.confidence < 0.5 {
            continue;
        }
        let Some(text) =
            name(&line.text, &other.text).or_else(|| dimension(&line.text, &other.text))
        else {
            continue;
        };
        if let Some(c) = crop(img, line.bounds, 0., cancel)
            && c.confidence >= line.confidence
            && compact(&c.text).replace('✕', "×") == compact(&text)
        {
            line.text = text;
        }
        budget -= 1;
        if budget == 0 {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_han_character_between_matching_neighbors_can_change() {
        assert_eq!(
            replacement("已收到 33 件样木单。", "已收到33件样本单。").as_deref(),
            Some("已收到 33 件样本单。")
        );
        assert_eq!(
            replacement("已经𠀀交付。", "已经可交付。").as_deref(),
            Some("已经可交付。")
        );
        for second in [
            "已收到 33 件样木单。",
            "已收到 38 件样本单。",
            "已收到 33 件样本单！",
            "已收到 33 件样本表。",
            "已收到 33 件样本。",
            "已收到 33 件样木单。好",
            "已收到 33 个样木单。",
            "已收到 33 件样A单。",
            "未收到 33 件样木单。",
        ] {
            assert!(
                replacement("已收到 33 件样木单。", second).is_none(),
                "{second}"
            );
        }
    }

    #[test]
    fn names_need_two_matching_words_and_only_a_single_inserted_letter() {
        let text = "地名 North Hilside";
        assert_eq!(
            name(text, "N. North Hillside").as_deref(),
            Some("地名 North Hillside")
        );
        for en in [
            "South Hillside",
            "Hillside",
            "North Hill5ide",
            "North HILlside",
            "North HilsideS",
            "North AHilside",
            "North Hillsides",
            "North Hil-side",
        ] {
            assert!(name(text, en).is_none(), "{en}");
        }
        assert!(name("区号 9 North Hilside", "North Hillside").is_none());
    }

    #[test]
    fn dimensions_require_matching_operands_without_overwriting_identifiers() {
        assert_eq!(
            dimension("成品为 20 x15cm。", "20 × 15 cm.").as_deref(),
            Some("成品为 20 ×15cm。")
        );
        for (old, new) in [
            ("成品 20 x 15", "120 × 15"),
            ("成品 20 x 15", "20 × 150"),
            ("成品 20 x 15", "20 x 15"),
            ("成品 20 x 15", "15 × 20"),
            ("成品 20 x 15 x 8", "20 × 15"),
            ("指针 0x10", "0 × 10"),
            ("架构 x86", "×86"),
            ("系数 x", "×"),
        ] {
            assert!(dimension(old, new).is_none(), "{old} -> {new}");
        }
    }

    #[test]
    fn cancelled_or_out_of_range_crops_skip_recognition() {
        use objc2_core_foundation::{CGPoint, CGSize};
        let page = GrayImage::new(512, 160);
        let bounds = CGRect::new(CGPoint::new(0.1, 0.2), CGSize::new(0.5, 0.2));
        assert!(crop(&page, bounds, 0.1, &AtomicBool::new(true)).is_none());
        for x in [0., 0.01, 1.01] {
            let b = CGRect::new(CGPoint::new(x, x), CGSize::new(0.5, x));
            assert!(crop(&page, b, 0., &AtomicBool::new(false)).is_none());
        }
    }
}
