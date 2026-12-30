//! Recheck aligned fields against their original image regions. Recover
//! missed digits only in genuinely empty cells.
use super::Line;
use image::GrayImage;
use objc2_core_foundation::CGRect;

fn integer(s: &str) -> bool {
    !s.is_empty() && s.len() <= 8 && s.bytes().all(|c| c.is_ascii_digit())
}

pub(super) fn likely_table(lines: &[Line]) -> bool {
    lines.len() <= 2000 && lines.iter().filter(|l| integer(&l.text)).nth(3).is_some()
}

fn clock(text: &str) -> bool {
    let Some((h, m)) = text.split_once(':') else {
        return false;
    };
    h.len() == 2 && m.len() == 2 && integer(h) && integer(m) && h < "24" && m < "60"
}

fn decimal(text: &str) -> bool {
    text.split_once('.')
        .is_some_and(|(a, b)| integer(a) && integer(b) && b.len() <= 4)
}

pub(super) fn ambiguous_clock(text: &str) -> bool {
    text.len() == 5 && text.starts_with('O') && text.as_bytes()[2] == b':'
}

// A high confidence score alone is unreliable on small decimals. Require a
// conflicting reading of the same box, a repeated column, and a separate crop.
// Never use a computed total, a neighbouring value or an expected sequence.
pub(super) fn recheck_values(
    lines: &mut [Line],
    retry: &[Line],
    mut read: impl FnMut(CGRect) -> Option<Line>,
) {
    if lines.len() > 2000 || retry.len() > 2000 {
        return;
    }
    let mut remaining = 2;
    let mut changes = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let old = line.text.as_str();
        let is_clock = ambiguous_clock(old);
        if !is_clock && !decimal(old) {
            continue;
        }
        let b = line.bounds;
        let mut matches = retry.iter().filter(|r| r.bounds == b);
        let Some(other) = matches.next() else {
            continue;
        };
        let new = other.text.as_str();
        if other.confidence < 0.5 || matches.next().is_some() || old.len() != new.len() {
            continue;
        }
        if is_clock {
            if !clock(new) || !new.starts_with('0') || old[1..] != new[1..] {
                continue;
            }
        } else if !decimal(new)
            || old.find('.') != new.find('.')
            || old.bytes().zip(new.bytes()).filter(|(a, b)| a != b).count() != 1
        {
            continue;
        }
        let peers = lines.iter().filter(|r| {
            (r.bounds.origin.y - b.origin.y).abs() > b.size.height
                && (r.bounds.origin.x - b.origin.x).abs() < 0.12 * b.size.width
                && if is_clock {
                    clock(&r.text)
                } else {
                    decimal(&r.text)
                }
        });
        if peers.take(2).count() < 2 {
            continue;
        }
        if let Some(crop) = read(b)
            && crop.confidence >= 0.9
            && crop.text == new
        {
            changes.push((index, crop.text));
        }
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
    for (index, text) in changes {
        lines[index].text = text;
    }
}

// Look for a digit misread in a recurring alphabetic prefix. Keep the
// separator and the serial number byte-for-byte. Neither the column
// pattern nor the second language reading alone may change an ID.
fn alternate_prefix<'a>(old: &str, other: &'a str) -> Option<&'a str> {
    let (a, id) = old.split_once('-')?;
    let (b, serial) = other.split_once('-')?;
    if id != serial
        || !integer(id)
        || !(2..=5).contains(&a.len())
        || a.len() != b.len()
        || !b.bytes().all(|c| c.is_ascii_uppercase())
    {
        return None;
    }
    let mut diff = a.bytes().zip(b.bytes()).filter(|(x, y)| x != y);
    let pair = diff.next()?;
    (diff.next().is_none()
        && matches!(
            pair,
            (b'0', b'O') | (b'1', b'I') | (b'2', b'Z') | (b'5', b'S') | (b'8', b'B')
        ))
    .then_some(b)
}

pub(super) fn recheck_codes(
    lines: &mut [Line],
    retry: &[Line],
    pixels: Option<&GrayImage>,
    mut read: impl FnMut(CGRect) -> Option<Line>,
) {
    if retry.len() > 2000 {
        return;
    }
    let mut changes = Vec::new();
    let mut budget = 2;
    for (index, line) in lines.iter().enumerate() {
        if !line.text.contains('-') {
            continue;
        }
        let b = line.bounds;
        // Different language models can move a box by a fraction of a pixel.
        let mut matches = retry.iter().filter(|r| {
            let a = r.bounds;
            (a.origin.x - b.origin.x).abs() < b.size.width * 0.05
                && (a.size.width - b.size.width).abs() < b.size.width * 0.05
                && (a.origin.y - b.origin.y).abs() < b.size.height * 0.05
                && (a.size.height - b.size.height).abs() < b.size.height * 0.05
        });
        let Some(next) = matches.next() else {
            continue;
        };
        if next.confidence < 0.5 || matches.next().is_some() {
            continue;
        }
        let vertical = line.text == next.text
            && line.text.starts_with('1')
            && line
                .text
                .split_once('-')
                .is_some_and(|(a, id)| (2..=5).contains(&a.len()) && integer(a) && integer(id))
            && pixels.is_some_and(|img| starts_with_bar(img, b));
        let Some(prefix) = alternate_prefix(&line.text, &next.text).or(vertical.then_some("I"))
        else {
            continue;
        };
        let mut peers = lines.iter().filter(|l| {
            (l.bounds.origin.x - b.origin.x).abs() < 0.08 * b.size.width
                && (l.bounds.origin.y - b.origin.y).abs() > b.size.height
                && l.text.split_once('-').is_some_and(|(p, id)| {
                    integer(id)
                        && if vertical {
                            p.starts_with('I')
                                && p.bytes().all(|c| c.is_ascii_uppercase())
                                && line.text.find('-') == Some(p.len())
                        } else {
                            p == prefix
                        }
                })
        });
        let Some(first) = peers.next() else { continue };
        if !peers.any(|peer| peer.text != first.text) {
            continue;
        }
        if let Some(crop) = read(b)
            && crop.confidence >= 0.9
            && if vertical {
                crop.text.strip_prefix('I') == line.text.strip_prefix('1')
            } else {
                crop.text == next.text
            }
        {
            changes.push((index, crop.text));
        }
        budget -= 1;
        if budget == 0 {
            break;
        }
    }
    for (index, text) in changes {
        lines[index].text = text;
    }
}

// The digit 1 normally has a sloping top or a foot. Require a detached
// straight stroke, with enough resolution to see those features.
fn starts_with_bar(img: &GrayImage, b: CGRect) -> bool {
    let (w, h) = img.dimensions();
    let left = (b.origin.x * f64::from(w)).round() as u32;
    let top = ((1. - b.origin.y - b.size.height) * f64::from(h)).round() as u32;
    let bottom = (((1. - b.origin.y) * f64::from(h)).round() as u32).min(h);
    let right = (((b.origin.x + b.size.width) * f64::from(w)).round() as u32).min(w);
    if bottom.saturating_sub(top) < 16 || right.saturating_sub(left) < 12 {
        return false;
    }
    let mut widths = 0;
    let mut height = 0;
    for x in left..right {
        let bg = img[(x, top)][0];
        let n = (top..bottom)
            .filter(|&y| img[(x, y)][0].abs_diff(bg) > 100)
            .count();
        if n == 0 {
            if widths > 0 {
                return widths >= 2 && widths * 5 <= height;
            }
        } else if n < 12 || (height > 0 && n.abs_diff(height) > 1) {
            return false;
        } else {
            height = n;
            widths += 1;
        }
    }
    false
}

fn empty_cell(lines: &[Line], candidate: &Line) -> bool {
    if candidate.confidence < 0.9 || !integer(&candidate.text) {
        return false;
    }
    let b = candidate.bounds;
    let (x, y) = (b.origin.x + b.size.width, b.origin.y + b.size.height / 2.);
    let (mut left, mut right, mut above, mut below) = (false, false, false, false);
    for line in lines {
        let other = line.bounds;
        let dy = other.origin.y + other.size.height / 2. - y;
        let edge = other.origin.x + other.size.width;
        let height = b.size.height.max(other.size.height);
        if dy.abs() < height * 0.6 {
            if edge < b.origin.x {
                left = true;
            } else if other.origin.x > x {
                right = true;
            } else {
                return false;
            }
        } else if dy.abs() < height * 4.
            && (edge - x).abs() < b.size.width / candidate.text.len() as f64 * 0.55
            && integer(&line.text)
        {
            above |= dy > 0.;
            below |= dy < 0.;
        }
    }
    left && right && above && below
}

pub(super) fn recover(lines: &mut Vec<Line>, retry: Vec<Line>) {
    // Never infer another cell from a newly added one. Two overlapping
    // candidates are ambiguous, regardless of the detector's return order.
    if retry.len() > 2000 {
        return;
    }
    let cells: Vec<_> = retry.into_iter().filter(|l| empty_cell(lines, l)).collect();
    let mut ambiguous = vec![false; cells.len()];
    for (i, candidate) in cells.iter().enumerate() {
        let a = candidate.bounds;
        for (j, other) in cells[..i].iter().enumerate() {
            let b = other.bounds;
            if a.origin.x < b.origin.x + b.size.width
                && b.origin.x < a.origin.x + a.size.width
                && a.origin.y < b.origin.y + b.size.height
                && b.origin.y < a.origin.y + a.size.height
            {
                ambiguous[i] = true;
                ambiguous[j] = true;
            }
        }
    }
    lines.extend(
        cells
            .into_iter()
            .zip(ambiguous)
            .filter_map(|(cell, conflict)| (!conflict).then_some(cell)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};

    fn cell(x: f64, y: f64, text: &str) -> Line {
        Line {
            term: None,
            bounds: CGRect::new(CGPoint::new(x, y), CGSize::new(0.05, 0.03)),
            text: text.into(),
            confidence: 1.,
        }
    }

    #[test]
    fn columns_do_not_vote_on_the_value_of_a_cell() {
        for (old, alt, crop, expected) in [
            ("3.16", "3.76", "3.76", "3.76"),
            ("3.16", "3.76", "3.16", "3.16"),
            ("3.16", "3.76", "3.78", "3.16"),
            ("3.16", "31.6", "31.6", "3.16"),
            ("-3.16", "3.16", "3.16", "-3.16"),
            ("3.16", "4.79", "4.79", "3.16"),
            ("O8:52", "08:52", "08:52", "08:52"),
            ("O8:52", "08:53", "08:53", "O8:52"),
            ("O8:92", "08:92", "08:92", "O8:92"),
        ] {
            for aligned in [false, true] {
                let peer = if old.contains(':') { "09:45" } else { "7.29" };
                let mut lines = [
                    cell(0.2, 0.3, old),
                    cell(0.2, 0.4, peer),
                    cell(if aligned { 0.2 } else { 0.6 }, 0.5, peer),
                ];
                recheck_values(&mut lines, &[cell(0.2, 0.3, alt)], |_| {
                    Some(cell(0.2, 0.3, crop))
                });
                assert_eq!(lines[0].text, if aligned { expected } else { old });
            }
        }
    }

    #[test]
    fn recheck_only_repeated_code_prefixes_with_a_matching_crop() {
        for (before, after) in [
            ("AB-381", "A8-381"),
            ("A8-381", "AB-318"),
            ("A8-381", "AC-381"),
            ("18-381", "IB-381"),
            ("8-381", "B-381"),
            ("A8-3.81", "AB-3.81"),
        ] {
            assert_eq!(alternate_prefix(before, after), None);
        }
        for (x, reread, expected) in [
            (0.1, "AB-381", "AB-381"),
            (0.6, "AB-381", "A8-381"),
            (0.1, "A8-381", "A8-381"),
            (0.1, "AB-382", "A8-381"),
        ] {
            let mut table = [
                cell(0.1, 0.8, "A8-381"),
                cell(0.1, 0.4, "AB-217"),
                cell(x, 0.2, "AB-040"),
            ];
            recheck_codes(&mut table, &[cell(0.1, 0.7997, "AB-381")], None, |_| {
                Some(cell(0.1, 0.8, reread))
            });
            assert_eq!(table[0].text, expected);
        }
    }

    #[test]
    fn a_leading_digit_has_a_flag_or_a_foot() {
        let mut img = GrayImage::new(96, 40);
        let b = CGRect::new(CGPoint::new(0., 0.), CGSize::new(1., 1.));
        for y in 8..30 {
            for x in 6..9 {
                img[(x, y)] = image::Luma([255]);
            }
        }
        assert!(starts_with_bar(&img, b));
        for x in 2..6 {
            img[(x, 14 - x)] = image::Luma([255]);
        }
        assert!(!starts_with_bar(&img, b));
    }

    #[test]
    fn only_restore_a_located_digit_with_four_neighbours() {
        let mut table = vec![
            cell(0.1, 0.5, "line"),
            cell(0.8, 0.5, "16.20"),
            cell(0.49, 0.45, "4"),
            cell(0.5, 0.55, "7"),
        ];
        let mut uncertain = cell(0.5, 0.5, "5");
        uncertain.confidence = 0.3;
        recover(
            &mut table,
            vec![
                uncertain,
                cell(0.2, 0.5, "3"),
                cell(0.5, 0.4, "8"),
                cell(0.5, 0.5, "-2"),
                cell(0.5, 0.5, "O"),
                cell(0.5, 0.5, "2"),
                cell(0.5, 0.5, "9"),
            ],
        );
        assert_eq!(table.len(), 4);
        recover(&mut table, vec![cell(0.5, 0.5, "9"), cell(0.49, 0.5, "2")]);
        assert_eq!(table.len(), 4);
        recover(&mut table, vec![cell(0.5, 0.5, "2")]);
        assert_eq!(table.len(), 5);
        assert_eq!(table[4].text, "2");
    }
}
