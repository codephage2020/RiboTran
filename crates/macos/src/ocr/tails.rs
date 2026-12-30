//! Recheck recurring stray letters at the ends of fixed-width numeric
//! cells. Never infer a digit from the rest of the column.
use super::Line;
use objc2_core_foundation::CGRect;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Decimal(usize),
    Timecode,
}

fn format(text: &str) -> Option<(Kind, usize)> {
    let (whole, frac) = text.split_once('.')?;
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    if !(1..=4).contains(&frac.len()) || !digits(frac) {
        return None;
    }
    let kind = if (1..=8).contains(&whole.len()) && digits(whole) {
        Kind::Decimal(whole.len())
    } else {
        let (h, rest) = whole.split_once(':')?;
        let (m, s) = rest.split_once(':')?;
        if ![h, m, s].iter().all(|part| part.len() == 2 && digits(part)) || m >= "60" || s >= "60" {
            return None;
        }
        Kind::Timecode
    };
    Some((kind, frac.len()))
}

fn suspect(text: &str) -> Option<(&str, &str)> {
    let (base, tail) = text.split_at(text.find(|c: char| !c.is_ascii())?);
    // Exclude footnotes, unit signs, mixed scripts and ordinary ASCII suffixes.
    ((1..=3).contains(&tail.chars().count())
        && tail
            .chars()
            .all(|c| ('À'..='ɏ').contains(&c) && c.is_alphabetic())
        && format(base).is_some())
    .then_some((base, tail))
}

fn aligned(a: CGRect, b: CGRect) -> bool {
    let w = a.size.width.min(b.size.width);
    (a.origin.x - b.origin.x).abs() < 0.08 * w
        && (a.size.width - b.size.width).abs() < 0.08 * w
        && (a.origin.y - b.origin.y).abs() > a.size.height.min(b.size.height)
}

// Require a consistent precision across clean peers, different stray tails,
// and at least one truncated field ending in multiple letters. A suffix on
// an already complete decimal could be the printed unit. Leave it alone.
fn column(lines: &[Line], b: CGRect, base: &str, tail: &str) -> Option<usize> {
    let (kind, n) = format(base)?;
    let mut clean = Vec::new();
    let mut precision = None;
    let mut different = false;
    let mut damaged = 0;
    let mut short = None;
    for line in lines.iter().filter(|l| aligned(b, l.bounds)) {
        if let Some((k, p)) = format(&line.text)
            && k == kind
        {
            if precision.replace(p).is_some_and(|prev| prev != p) {
                return None;
            }
            if clean.len() < 3 && clean.iter().all(|&prev| aligned(prev, line.bounds)) {
                clean.push(line.bounds);
            }
        } else if let Some((prefix, suffix)) = suspect(&line.text)
            && let Some((k, p)) = format(prefix)
            && k == kind
            && (kind == Kind::Timecode || (p == n && suffix.chars().count() >= 2))
        {
            different |= suffix != tail;
            damaged += 1;
            if suffix.chars().count() >= 2 {
                short = Some(short.map_or(p, |old: usize| old.min(p)));
            }
        }
    }
    let p = precision?;
    let missing = n + 1 == p && tail.chars().count() >= 2;
    let complete_time = kind == Kind::Timecode && n == p && short == Some(p - 1);
    (clean.len() == 3 && damaged >= 2 && different && (missing || complete_time)).then_some(p)
}

pub(super) fn recheck(lines: &mut [Line], mut read: impl FnMut(CGRect) -> Option<(Line, Line)>) {
    // Bound the number of full column scans and both local Vision requests.
    let mut changes = Vec::new();
    for (i, (base, tail)) in lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| Some((i, suspect(&l.text)?)))
        .take(8)
    {
        let b = lines[i].bounds;
        if let Some(p) = column(lines, b, base, tail)
            && let Some((roi, crop)) = read(b)
            && roi.confidence >= 0.9
            && crop.confidence >= 0.9
            && roi.text == crop.text
            && roi.text.starts_with(base)
            && format(&roi.text).is_some_and(|(_, n)| n == p)
        {
            changes.push((i, roi.text));
        }
    }
    for (i, text) in changes {
        lines[i].text = text;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};

    fn cell(i: usize, text: &str) -> Line {
        Line {
            term: None,
            bounds: CGRect::new(CGPoint::new(0.6, 0.05 * i as f64), CGSize::new(0.12, 0.03)),
            text: text.to_owned(),
            confidence: 1.,
        }
    }

    fn prices(old: &str) -> Vec<Line> {
        [old, "23.45", "30.83", "84.91", "20.7éç", "42.5ÍŠ"]
            .iter()
            .enumerate()
            .map(|(i, s)| cell(i, s))
            .collect()
    }

    #[test]
    fn correct_only_a_missing_final_digit_confirmed_twice() {
        for (roi, crop, score, expected) in [
            ("12.56", "12.56", 1., "12.56"),
            ("12.56", "12.56", 0.5, "12.5Øř"),
            ("12.56", "12.55", 1., "12.5Øř"),
            ("12.56", "12.56€", 1., "12.5Øř"),
            ("12.54€", "12.54€", 1., "12.5Øř"),
            ("12.43", "12.43", 1., "12.5Øř"),
            ("12.567", "12.567", 1., "12.5Øř"),
            ("12.5", "12.5", 1., "12.5Øř"),
        ] {
            let mut lines = prices("12.5Øř");
            recheck(&mut lines, |_| {
                let mut a = cell(0, roi);
                a.confidence = score;
                Some((a, cell(0, crop)))
            });
            assert_eq!(lines[0].text, expected);
            assert_eq!(lines[4].text, "20.7éç");
        }
    }

    #[test]
    fn timecodes_can_have_a_complete_or_truncated_fraction() {
        let mut lines: Vec<_> = [
            "01:02:03.123Ñ",
            "01:03:14.12Ðë",
            "01:04:05.036Ó",
            "01:05:10.888",
            "01:06:15.300",
            "01:07:20.004",
        ]
        .iter()
        .enumerate()
        .map(|(i, s)| cell(i, s))
        .collect();
        recheck(&mut lines, |b| {
            let s = if b.origin.y == 0. {
                "01:02:03.123"
            } else {
                "01:03:14.129"
            };
            Some((cell(0, s), cell(0, s)))
        });
        assert_eq!(lines[0].text, "01:02:03.123");
        assert_eq!(lines[1].text, "01:03:14.129");
        assert_eq!(lines[2].text, "01:04:05.036Ó");
    }

    #[test]
    fn leave_units_annotations_and_foreign_text_intact_even_in_a_noisy_column() {
        for s in [
            "12.50Å",
            "12.50ØÑ",
            "12.50",
            "12.5Å",
            "12.5€",
            "12.5Kč",
            "12.5zł",
            "12.5kr",
            "12.5₫",
            "12.5%",
            "12.5°C",
            "12.5μm",
            "12.5µ",
            "12.5¥",
            "12.5元",
            "12.5руб",
            "12.5§",
            "12.5¶",
            "12.5†",
            "12.5‡",
            "12.5¹",
            "12.5※",
            "12.5注",
            "12.5م",
            "12.5Σ",
            "12.5§§",
            "12.5号",
            "12.5 é",
            "$12.5Øř",
            "−12.5Øř",
            "1,212.5Øř",
            "12.5éçñå",
            "01:74:08.22Çñ",
        ] {
            let mut lines = prices(s);
            recheck(&mut lines, |b| {
                assert_ne!(b.origin.y, 0., "{s}");
                None
            });
            assert_eq!(lines[0].text, s);
        }
    }

    #[test]
    fn recurring_suffixes_on_complete_amounts_and_timecodes_are_not_damage() {
        let mut lines = prices("12.5Ůř");
        lines[4].text = "20.73ĲŜ".into();
        lines[5].text = "42.50Üš".into();
        recheck(&mut lines, |_| {
            panic!("complete values are not truncated peers")
        });
        let mut times: Vec<_> = [
            "01:02:03.123Å",
            "01:03:14.123Ø",
            "01:04:05.036ÍÍ",
            "01:05:10.888",
            "01:06:15.300",
            "01:07:20.004",
        ]
        .iter()
        .enumerate()
        .map(|(i, s)| cell(i, s))
        .collect();
        recheck(&mut times, |_| panic!("no truncated timecode"));
    }

    #[test]
    fn require_a_fixed_column_and_recurrent_distinct_noise() {
        for i in 0..6 {
            let mut lines = prices("12.5Øř");
            match i {
                0 => lines[3].bounds.origin.x += 0.03,
                1 => lines[3].bounds.size.width *= 1.3,
                2 => lines[3].bounds.origin.y = lines[2].bounds.origin.y,
                3 => lines[3].text = "84.9".into(),
                4 => lines[4].text = "20.71".into(),
                _ => {
                    lines[4].text = "20.7Øř".into();
                    lines[5].text = "42.5Øř".into();
                }
            }
            recheck(&mut lines, |b| {
                assert_ne!(b.origin.y, 0.);
                None
            });
            assert_eq!(lines[0].text, "12.5Øř");
        }
    }

    #[test]
    fn cap_reads_and_keep_the_original_on_cancellation_or_missing_evidence() {
        let mut lines = prices("12.5Øř");
        lines.extend((6..18).map(|i| cell(i, "67.8Ûå")));
        let mut count = 0;
        recheck(&mut lines, |_| {
            count += 1;
            None
        });
        assert_eq!(count, 8);
        assert_eq!(lines[0].text, "12.5Øř");
    }
}
