//! Reconcile two local WinRT reads in image coordinates. A second pass can
//! change line order, split a phrase, or merge adjacent cells.

use super::{AtomicBool, OcrError, Region, check_active};

pub(super) fn language_is(tag: &str, language: &str) -> bool {
    tag.split('-')
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case(language))
}

// A different deskew angle can move a cell over the next row, even when
// its coordinates look like an exact match. Bound the shift at the corners.
pub(super) fn same_coordinates(
    primary: f64,
    secondary: f64,
    width: u32,
    height: u32,
    page: &[Region],
) -> bool {
    let diagonal = f64::from(width).hypot(f64::from(height));
    let shift = (primary - secondary).to_radians().abs() * diagonal * 0.5;
    page.iter().all(|r| shift <= (r.bottom - r.top) * 0.5)
}

fn eligible(text: &str) -> bool {
    text.bytes()
        .filter(u8::is_ascii_alphanumeric)
        .nth(1)
        .is_some()
        && text
            .chars()
            .all(|c| c.is_ascii() || !c.is_alphanumeric() || matches!(c, '一' | '丨'))
}

fn centre(r: &Region) -> f64 {
    r.top.midpoint(r.bottom)
}

fn overlap(a: &Region, b: &Region) -> f64 {
    a.right.min(b.right) - a.left.max(b.left)
}

pub(super) fn refine(
    primary: &mut [Region],
    cancel: &AtomicBool,
    read_english: impl FnOnce() -> Result<Option<Vec<Region>>, OcrError>,
) -> Result<(), OcrError> {
    check_active(cancel)?;
    if !primary.iter().any(|r| eligible(&r.text)) {
        return Ok(());
    }
    let retry = read_english();
    // Failure of the optional recognizer keeps the complete first read.
    // Cancellation during either request still stops the whole operation.
    check_active(cancel)?;
    let Ok(Some(mut english)) = retry else {
        return Ok(());
    };
    english.sort_unstable_by(|a, b| centre(a).total_cmp(&centre(b)));

    let mut matched = vec![None; primary.len()];
    let mut owners = vec![0usize; english.len()];
    let (mut latin, mut other) = (0usize, 0usize);
    for (i, line) in primary.iter().enumerate() {
        check_active(cancel)?;
        for c in line.text.chars() {
            latin += usize::from(c.is_ascii_alphabetic());
            other += usize::from(c.is_alphabetic() && !c.is_ascii());
        }
        let start = english.partition_point(|r| centre(r) < line.top);
        let end = english.partition_point(|r| centre(r) <= line.bottom);
        // Bound the work on pathological boxes covering hundreds of lines.
        if end - start > 256 {
            return Ok(());
        }
        let mut hits = 0;
        for j in start..end {
            let r = &english[j];
            if (centre(line) - centre(r)).abs() <= 0.5 * (r.bottom - r.top)
                && overlap(line, r) >= 0.5 * (line.right - line.left).min(r.right - r.left)
            {
                hits += 1;
                owners[j] += 1;
                matched[i] = Some(j);
            }
        }
        if hits != 1 {
            matched[i] = None;
        }
    }

    let latin_page = latin >= 8 && latin >= 3 * other;
    for (line, index) in primary.iter_mut().zip(matched) {
        check_active(cancel)?;
        let Some(j) = index else { continue };
        let r = &mut english[j];
        if owners[j] == 1
            && overlap(line, r) >= 0.65 * (line.right - line.left).max(r.right - r.left)
            && prefer(&line.text, &r.text, latin_page)
        {
            // Keep primary coordinates and cell boundaries. Only complete
            // observed strings can win, never stitched or guessed digits.
            std::mem::swap(&mut line.text, &mut r.text);
        }
    }
    Ok(())
}

// Only normalize punctuation when the second read found the corresponding mark.
fn mark(c: char) -> char {
    match c {
        '％' => '%',
        '￥' => '¥',
        '−' => '-',
        '．' | '。' => '.',
        '，' => ',',
        '：' => ':',
        '！' => '!',
        '？' => '?',
        '；' => ';',
        '（' => '(',
        '）' => ')',
        _ => c,
    }
}

fn can_join(left: &str, right: &str, next: char, prose: bool) -> bool {
    // Both pieces come from split_whitespace.
    let a = left.chars().next_back().unwrap();
    let b = right.chars().next().unwrap();
    let separator = |c| matches!(c, '.' | '．' | '·' | ',' | '，' | ':' | '：' | '/');
    if a.is_ascii_digit() {
        return separator(b) || mark(b) == '%' || matches!(right, "-" | "−");
    }
    if b.is_ascii_digit() {
        return separator(a) || matches!(left, "-" | "−" | "$" | "£" | "€" | "¥" | "￥" | "+");
    }
    // Repair a single broken-off letter or an internal I misread for l.
    // Keep whole words, articles, identifiers and command arguments distinct.
    prose
        && a.is_ascii_alphabetic()
        && ((left.len() == 1 && !matches!(a, 'a' | 'A' | 'I' | 'i') && b.is_ascii_lowercase())
            || (b == 'I'
                && next == 'l'
                && a.is_ascii_lowercase()
                && right.chars().nth(1).is_some_and(|c| c.is_ascii_lowercase())))
}

fn prefer(first: &str, second: &str, latin_page: bool) -> bool {
    if first == second
        || !eligible(first)
        || first.contains(['\r', '\n', '\t'])
        || second.contains(['\r', '\n', '\t'])
    {
        return false;
    }
    // Chinese OCR sometimes sees an isolated dash or capital I as a Han
    // stroke. Require the complete observed Latin code, including every digit.
    if first.contains(['一', '丨']) {
        return latin_page
            && first
                .split_whitespace()
                .all(|s| s.is_ascii() || matches!(s, "一" | "丨"))
            && second.split_once('-').is_some_and(|(prefix, suffix)| {
                !prefix.is_empty()
                    && !suffix.is_empty()
                    && prefix.bytes().all(|b| b.is_ascii_uppercase())
                    && suffix.bytes().all(|b| b.is_ascii_digit())
            })
            && first
                .chars()
                .filter(|c| !c.is_whitespace())
                .map(|c| match c {
                    '一' => '-',
                    '丨' => 'I',
                    other => other,
                })
                .eq(second.chars());
    }

    // A matching box alone cannot establish which amount, time or identifier
    // is correct. Compare in order and consume every character of both reads.
    let prose = first.chars().all(|c| {
        c.is_ascii_alphabetic()
            || c.is_whitespace()
            || matches!(mark(c), ',' | '.' | ';' | ':' | '!' | '?')
    });
    let mut input = first.split_whitespace();
    for word in second.split_whitespace() {
        let mut out = word.chars().peekable();
        let mut left = "";
        let mut previous = None;
        while let Some(&next) = out.peek() {
            let Some(piece) = input.next() else {
                return false;
            };
            if !left.is_empty() && !can_join(left, piece, next, prose) {
                return false;
            }
            for c in piece.chars() {
                let Some(observed) = out.next() else {
                    return false;
                };
                let inner_l = prose
                    && c == 'I'
                    && observed == 'l'
                    && previous.is_some_and(|c: char| c.is_ascii_alphabetic())
                    && (out.peek().is_some_and(|c| c.is_ascii_lowercase())
                        || previous.is_some_and(|c| c.is_ascii_lowercase()));
                let decimal = c == '·'
                    && observed == '.'
                    && previous.is_some_and(|c| c.is_ascii_digit())
                    && out.peek().is_some_and(|c| c.is_ascii_digit());
                if c != observed && mark(c) != observed && !inner_l && !decimal {
                    return false;
                }
                previous = Some(observed);
            }
            left = piece;
        }
    }
    input.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn cell(x: f64, y: f64, text: &str) -> Region {
        Region {
            left: x,
            top: y,
            right: x + 60.,
            bottom: y + 12.,
            text: text.to_owned(),
        }
    }

    fn run(page: &mut [Region], other: Vec<Region>) {
        refine(page, &AtomicBool::new(false), || Ok(Some(other))).unwrap();
    }

    #[test]
    fn language_tags_match_whole_primary_subtags() {
        assert!(language_is("ZH-Hans-CN", "zh"));
        assert!(language_is("en-GB", "en"));
        assert!(language_is("en", "en"));
        assert!(!language_is("eng", "en"));
        assert!(!language_is("zh-Hans", "en"));
        assert!(!language_is("fr-EN", "en"));
    }

    #[test]
    fn rotation_must_not_move_a_cell_into_the_next_row() {
        let line = [cell(0., 0., "Example")];
        assert!(same_coordinates(3., 3., 1000, 6000, &line));
        assert!(same_coordinates(3., 3.1, 1000, 1000, &line));
        assert!(!same_coordinates(3., 4., 1000, 6000, &line));
        assert!(!same_coordinates(0., f64::NAN, 800, 1000, &line));
    }

    #[test]
    fn pure_chinese_skips_the_second_read_and_mixed_lines_stay_intact() {
        let mut page = [
            cell(0., 0., "下周开放"),
            cell(0., 16., "编号 AC-101，请核实。"),
        ];
        refine(&mut page, &AtomicBool::new(false), || {
            panic!("unexpected retry")
        })
        .unwrap();
        let mut page = page.to_vec();
        page.push(cell(0., 32., "HeIlo!"));
        let original = page.clone();
        run(
            &mut page,
            vec![
                cell(0., 32., "Hello!"),
                cell(0., 15., "AC-101"),
                cell(0., 0., "Not here"),
            ],
        );
        assert_eq!(page[..2], original[..2]);
        assert_eq!(page[2].text, "Hello!");
    }

    #[test]
    fn uniquely_matched_cells_keep_layout_when_languages_return_different_orders() {
        let mut page = Vec::new();
        let mut other = Vec::new();
        for (i, (a, b)) in [
            (
                ["Reference", "Detai Is", "Price"],
                ["Reference", "Details", "Price"],
            ),
            (
                ["NP 一 014", "FIoor mat", "18 · 00"],
                ["NP-014", "Floor mat", "18.00"],
            ),
            (
                ["丨 B 一 21", "Door mat", "18 · 99"],
                ["IB-21", "Door mat", "18.90"],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            for j in 0..3 {
                let (x, y) = (j as f64 * 120., i as f64 * 20.);
                page.push(cell(x, y, a[j]));
                other.push(cell(x + 2., y + 1., b[j]));
            }
        }
        other.reverse();
        run(&mut page, other);
        assert_eq!(page[0].left, 0.);
        assert_eq!(page[4].top, 20.);
        assert_eq!(
            ribotran_ocr_layout::render(page),
            "Reference\tDetails\tPrice\nNP-014\tFloor mat\t18.00\nIB-21\tDoor mat\t18 · 99"
        );
    }

    #[test]
    fn mixed_script_units_and_non_latin_content_are_never_overwritten() {
        for source in [
            "2 kg 大米",
            "每日10次",
            "AB一类",
            "A一B",
            "Ⅱ ABC",
            "A列42",
            "版本AB-12",
            "メモ 1A",
            "월 42",
        ] {
            assert!(!prefer(source, "AB-12", true), "{source}");
        }
        assert!(!prefer("A一1", "A-1", false));
        assert!(!prefer("AB 一 12", "AB-13", true));
        assert!(!prefer("AB 一 12", "AB12", true));
    }

    #[test]
    fn signed_amounts_times_and_structural_punctuation_need_a_complete_read() {
        for (a, b) in [
            ("-12.50", "12.50"),
            ("$14.50", "14.50"),
            ("14.50", "145.0"),
            ("12.35", "98.76"),
            ("12345", "55555"),
            ("12.35", "1 2 · 35"),
            ("Total $12.50", "Total $-12.50"),
            ("Total 12.50", "Total 125.0"),
            ("USD 12", "USD -12"),
            ("6 · 55", "655"),
            ("42.1%", "42.1"),
            ("12:10", "1210"),
            ("AB-12", "AB-13"),
            ("AB-12", "AB12"),
            ("me@example.org", "meexample.org"),
            ("a_b.c", "ab.c"),
            ("A+B", "AB"),
            ("Task 1/3", "Task 13"),
            ("More!", "More"),
            ("Note： Ready。", "Note Ready"),
            ("Call（Alex）", "Call Alex"),
            ("12 kg × 10", "12 kg 10"),
            ("Delivery status", "Delta"),
            ("Complete", "Com"),
        ] {
            assert!(!prefer(a, b, true), "{a} -> {b}");
        }
        assert!(prefer("1 ． 2 ％", "1.2%", false));
        assert!(!prefer("11.25", "11.35", false));
        assert!(prefer("S tatus: ready.", "Status: ready.", true));
        assert!(prefer("S tatus： ready。", "Status: ready.", true));
    }

    #[test]
    fn matching_positions_do_not_authorize_a_different_value_or_identifier() {
        for (initial, alternative) in [
            ("$12.34", "$19.94"),
            ("88.50", "98.50"),
            ("555321", "555129"),
            ("18 · 99", "18.90"),
            ("08:59", "09:89"),
            ("10 ： 98 ： 23", "10:08:23"),
            ("2026-12-31", "2026-12-21"),
            ("06 00", "0600"),
            ("12 -34", "12-34"),
            ("AB-19", "BA-19"),
            ("AB-19", "ab-19"),
            ("AI-19", "Al-19"),
            ("AB 12", "AB12"),
            ("A一1", "A-1"),
            ("USD 29", "US 29"),
        ] {
            let mut page = [cell(0., 0., "Availability"), cell(0., 20., initial)];
            run(&mut page, vec![cell(0., 20., alternative)]);
            assert_eq!(page[1].text, initial, "{initial} -> {alternative}");
        }
    }

    #[test]
    fn prose_requires_complete_ordered_words_and_punctuation() {
        for (first, second) in [
            ("ON", "NO"),
            ("STOP", "POST"),
            ("NO ACCESS", "ACCESS"),
            ("DO NOT DELETE", "DO DELETE"),
            ("DO NOT DELETE", "DONOT DELETE"),
            ("safe release", "unsafe release"),
            ("Workshops", "Work shops"),
            ("a board", "aboard"),
            ("When I leave", "Whenl leave"),
            ("GET /data", "GET //data"),
            ("inbox@example.com", "inbox@exampel.com"),
            ("ID\tValue", "ID Value"),
            ("Plan A", "Plan A!"),
        ] {
            assert!(!prefer(first, second, true), "{first} -> {second}");
        }
        assert!(prefer("FIoor mat", "Floor mat", true));
        assert!(prefer("Detai Is", "Details", true));
        assert!(prefer("$ 45 · 50", "$45.50", true));
        assert!(prefer("10 ： 08 ： 23", "10:08:23", true));
        assert!(prefer("AB 一 12", "AB-12", true));
    }

    #[test]
    fn split_and_merged_lines_never_duplicate_or_drop_cells() {
        let parts = vec![cell(0., 0., "Rat e"), cell(61., 0., "11.96")];
        let mut merged = cell(0., 1., "Rate 11.96");
        merged.right = 121.;
        let mut first = parts.clone();
        run(&mut first, vec![merged.clone()]);
        assert_eq!(first, parts);
        let mut first = vec![merged.clone()];
        run(&mut first, parts);
        assert_eq!(first, [merged]);

        let mut first = [cell(0., 0., "FIoor mat")];
        run(
            &mut first,
            vec![cell(0., 0., "Floor mat"), cell(1., 0., "Floor mat")],
        );
        assert_eq!(first[0].text, "FIoor mat");
    }

    #[test]
    fn unavailable_failed_empty_and_distant_reads_fall_back_to_the_original() {
        let mut page = [cell(0., 0., "HeIlo there")];
        let original = page.clone();
        for retry in [
            Ok(None),
            Err(OcrError::Unreadable),
            Ok(Some(vec![])),
            Ok(Some(vec![cell(0., 22., "Hello there")])),
        ] {
            refine(&mut page, &AtomicBool::new(false), || retry).unwrap();
            assert_eq!(page, original);
        }
        run(&mut page, vec![cell(0., 0., "Hello there"); 300]);
        assert_eq!(page, original);
    }

    #[test]
    fn cancelling_a_failed_second_pass_cannot_return_an_apparently_successful_page() {
        let mut page = [cell(0., 0., "HeIlo there")];
        let stopped = AtomicBool::new(false);
        let result = refine(&mut page, &stopped, || {
            stopped.store(true, Ordering::Release);
            Err(OcrError::Unreadable)
        });
        assert!(result.is_err());
        assert!(refine(&mut page, &stopped, || panic!("unexpected retry")).is_err());
    }
}
