//! A surrounding sentence can make Vision read a path or identifier as
//! ordinary prose. Recheck only the token's own glyphs.
use super::{Line, Pass, layout, read_lines};
use objc2_core_foundation::CGRect;
use objc2_vision::{VNImageRequestHandler, VNRecognizedText};
use std::sync::atomic::AtomicBool;

fn file_parts(s: &str) -> Option<(&str, &str)> {
    let (stem, ext) = s.rsplit_once('.')?;
    ((3..=90).contains(&stem.len())
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        && (2..=6).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphabetic()))
    .then_some((stem, ext))
}

pub(super) fn confirmed_file(line: &Line, crop: &Line, english: &[Line]) -> bool {
    let Some(name) = crop.text.split_whitespace().last() else {
        return false;
    };
    file_parts(name).is_some()
        && english.iter().any(|other| {
            other.bounds == line.bounds
                && other.confidence >= 0.5
                && other.text.split_whitespace().last() == Some(name)
        })
}

// A short label and a filename sometimes arrive in one rectangle, with
// Chinese strokes read as random ASCII before the filename.
pub(super) fn labelled_file(text: &str) -> Option<(&str, &str)> {
    let (label, file) = text.rsplit_once(' ')?;
    if !label.is_ascii()
        || label.len() > 18
        || !label.bytes().any(|b| b.is_ascii_digit())
        || !label.bytes().any(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    file_parts(file)
}

pub(super) fn check_file_labels(
    handler: &VNImageRequestHandler,
    lines: &mut [Line],
    zh: &[Line],
    cancel: &AtomicBool,
) {
    for line in lines
        .iter_mut()
        .filter(|l| labelled_file(&l.text).is_some())
        .take(2)
    {
        let b = line.bounds;
        let Some((stem, ext)) = labelled_file(&line.text) else {
            continue;
        };
        let Some(prefix) = zh
            .iter()
            .find(|r| r.bounds == b)
            .and_then(|r| r.text.split_whitespace().next())
            .filter(|s| s.chars().count() >= 2 && s.chars().all(layout::han))
        else {
            continue;
        };
        let Ok(read) = read_lines(handler, Pass::Row(b), None, cancel) else {
            continue;
        };
        let [label, file] = read.as_slice() else {
            continue;
        };
        if label.text != prefix
            || label.confidence < 0.9
            || file.confidence < 0.9
            || !file_parts(&file.text).is_some_and(|(s, e)| s == stem && e.len() == ext.len())
        {
            continue;
        }
        // Changing an extension requires confirmation at another crop size.
        let mut larger = b;
        larger.origin.x -= b.size.width * 0.03;
        larger.size.width *= 1.06;
        if let Ok(other) = read_lines(handler, Pass::Row(larger), None, cancel)
            && let [a, b] = other.as_slice()
            && a.text == label.text
            && b.text == file.text
        {
            line.text = format!("{} {}", label.text, file.text);
        }
    }
}

fn suffix(text: &str) -> Option<&str> {
    if let Some((_, path)) = text.rsplit_once(' ')
        && path.is_ascii()
        && (4..=96).contains(&path.len())
        && path.strip_prefix('/').is_some_and(|s| s.contains('/'))
    {
        return Some(path);
    }
    let (prefix, tail) = text.rsplit_once(|c: char| !c.is_ascii())?;
    let word = tail.trim();
    (prefix.chars().any(layout::han)
        && (4..=96).contains(&word.len())
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
        && word.contains(['/', '-'])
        && word.bytes().filter(u8::is_ascii_alphabetic).count() >= 3)
        .then_some(tail)
}

pub(super) fn area(candidate: &VNRecognizedText, text: &str) -> Option<CGRect> {
    let tail = suffix(text)?;
    let start = text.encode_utf16().count() - tail.len();
    layout::char_box(candidate, start, tail.len())
}

fn compatible(old: &str, new: &str, confirmed: bool) -> bool {
    if old.len() != new.len() || !new.is_ascii() {
        return false;
    }
    if old.eq_ignore_ascii_case(new) && (!old.starts_with('/') || confirmed) {
        return true;
    }
    // Require the English pass and the isolated crop to agree. Restrict
    // ambiguous characters to a version prefix or the initial letter of
    // an alphabetic filename. Preserve mixed identifiers and digit runs.
    if !confirmed || !old.contains('/') {
        return false;
    }
    let Some(i) = old.bytes().zip(new.bytes()).position(|(a, b)| a != b) else {
        return false;
    };
    if old[i + 1..] != new[i + 1..] {
        return false;
    }
    if old[..i].ends_with("/v") && new[i..].starts_with("1/") {
        return matches!(old.as_bytes()[i], b'l' | b'I' | b'i');
    }
    old[..i].ends_with('/')
        && old.as_bytes()[i] == b'1'
        && new[i..].starts_with('l')
        && new[i..].split_once('.').is_some_and(|(name, ext)| {
            name.len() >= 4
                && !ext.is_empty()
                && name
                    .bytes()
                    .chain(ext.bytes())
                    .all(|b| b.is_ascii_alphabetic())
        })
}

pub(super) fn check(
    handler: &VNImageRequestHandler,
    line: &mut Line,
    area: CGRect,
    english: &[Line],
    cancel: &AtomicBool,
) {
    let Some(old) = suffix(&line.text).map(str::trim) else {
        return;
    };
    if let Ok(crop) = read_lines(handler, Pass::Row(area), None, cancel)
        && let [candidate] = crop.as_slice()
        && candidate.confidence >= 0.9
    {
        let new = candidate.text.trim();
        let confirmed = english.iter().any(|other| {
            other.bounds == line.bounds && other.text.split_whitespace().last() == Some(new)
        });
        if compatible(old, new, confirmed)
            && let Some(start) = line.text.rfind(old)
        {
            line.text.replace_range(start..start + old.len(), new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_isolate_a_name_with_a_distinct_ascii_label() {
        assert_eq!(
            labelled_file("8QN+ topic_54.csv"),
            Some(("topic_54", "csv"))
        );
        for name in [
            "3.45 USD",
            "Report file.csv",
            "作业 3 file.csv",
            "5.37 memo.pdf",
            "A4 tmp/img.png",
            "Q3 40.50",
            "Q3 test.c5v",
        ] {
            assert!(labelled_file(name).is_none());
        }
    }

    #[test]
    fn crop_excludes_the_chinese_context_and_uses_utf16_offsets() {
        assert_eq!(suffix("归档🗂 在 bin/main.rs"), Some(" bin/main.rs"));
        assert_eq!(suffix("默认：zh-hant"), Some("zh-hant"));
        for s in [
            "a/b.lua",
            "编号：192-201",
            "日期 2026-12-31",
            "路径 foo/bar + code",
        ] {
            assert_eq!(suffix(s), None);
        }
    }

    #[test]
    fn a_path_correction_needs_two_readings_and_preserves_numbers() {
        assert!(compatible("pt-br", "pt-BR", false));
        assert_eq!(suffix("Read /api/fi/file"), Some("/api/fi/file"));
        assert!(!compatible("/api/fi/file", "/api/f1/file", false));
        assert!(compatible("/vi/images", "/v1/images", true));
        assert!(!compatible("/api/1/file", "/api/I/file", true));
        assert!(!compatible("log/1ist.csv", "log/list.csv", false));
        assert!(compatible("log/1ist.csv", "log/list.csv", true));
        for (old, new) in [
            ("/api/fi/file", "/api/f1/file"),
            ("log/a1b.csv", "log/alb.csv"),
            ("/v1/images", "/vl/images"),
            ("/v1alpha/foo", "/vlalpha/foo"),
            ("log/1a2b.rs", "log/la2b.rs"),
            ("log/21.csv", "log/2l.csv"),
            ("build-1", "build-I"),
            ("log/v1.0", "log/vl.0"),
            ("msg/1ocal", "msg/local"),
            ("1a/11b.rs", "1a/1lb.rs"),
            ("id/a.rs", "id/b.rs"),
            ("pt-br", "pt_BR"),
        ] {
            assert!(!compatible(old, new, true));
        }
    }
}
