//! A word in running text may be read differently in isolation. Require
//! the native crop and the full image ROI to agree exactly.
use super::{Line, Pass, detail, layout, read_lines};
use image::GrayImage;
use objc2_core_foundation::CGRect;
use objc2_vision::{VNImageRequestHandler, VNRecognizedText, VNRecognizedTextObservation};
use std::sync::atomic::AtomicBool;

pub(super) struct Token {
    old: String,
    expected: String,
    area: CGRect,
}

fn shortcut(s: &str) -> bool {
    s.split('+')
        .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric()))
}

// These are hypotheses only. Every character in the replacement must
// actually be recognized in both independent reads below.
fn suggestion(word: &str, prev: &str) -> Option<String> {
    if !(3..=24).contains(&word.len()) {
        return None;
    }
    if let Some(digits) = word.strip_prefix('×') {
        return (prev.len() >= 2
            && prev.bytes().all(|c| c.is_ascii_alphabetic())
            && digits.bytes().all(|c| c.is_ascii_digit()))
        .then(|| format!("x{digits}"));
    }
    if let Some(tag) = word
        .strip_prefix(['「', '『', '【', '（', '('])
        .and_then(|s| s.strip_suffix([']', '］']))
    {
        return (tag.starts_with(|c: char| c.is_ascii_alphabetic())
            && tag
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)))
        .then(|| format!("[{tag}]"));
    }
    let (modifier, key) = word.split_once('+')?;
    let (head, tail) = modifier.split_at_checked(1)?;
    (head.as_bytes()[0].is_ascii_uppercase()
        && tail.bytes().all(|c| c.is_ascii_alphabetic())
        && tail.bytes().any(|c| c.is_ascii_lowercase())
        && tail.bytes().filter(u8::is_ascii_uppercase).count() == 1
        && shortcut(key))
    .then(|| format!("{head}{}+{key}", tail.to_ascii_lowercase()))
}

pub(super) fn token(
    text: &str,
    candidate: &VNRecognizedText,
    observation: &VNRecognizedTextObservation,
) -> Option<Token> {
    let mut prev = "";
    for word in text.split_whitespace() {
        let Some(expected) = suggestion(word, prev) else {
            prev = word;
            continue;
        };
        if text.matches(word).count() != 1 {
            return None;
        }
        // A multiplication sign is legitimate. Require a tied alternative
        // for the complete line, with every surrounding character unchanged.
        if word.starts_with('×') {
            let other = text.replacen(word, &expected, 1);
            if !observation.topCandidates(4).iter().any(|alt| {
                alt.confidence() == candidate.confidence() && alt.string().to_string() == other
            }) {
                return None;
            }
        }
        let offset = text[..text.find(word)?].encode_utf16().count();
        let area = layout::char_box(candidate, offset, word.encode_utf16().count())?;
        return Some(Token {
            old: word.into(),
            expected,
            area,
        });
    }
    None
}

// A modifier needs two other distinct shortcuts with the exact spelling.
fn repeated<'a>(expected: &str, lines: impl Iterator<Item = &'a str>) -> bool {
    let Some((modifier, _)) = expected.split_once('+') else {
        return true;
    };
    let mut keys = lines
        .flat_map(str::split_whitespace)
        .filter_map(|s| s.strip_prefix(modifier)?.strip_prefix('+'))
        .filter(|s| shortcut(s));
    keys.next()
        .is_some_and(|first| keys.any(|other| other != first))
}

impl Token {
    pub(super) fn recheck(
        &self,
        lines: &mut [Line],
        index: usize,
        img: &GrayImage,
        handler: &VNImageRequestHandler,
        cancel: &AtomicBool,
    ) {
        if repeated(&self.expected, lines.iter().map(|l| l.text.as_str()))
            && let Some(tight) = detail::crop(img, self.area, 0., cancel)
            && tight.confidence >= 0.5
            && tight.text == self.expected
            && let Ok(row) = read_lines(handler, Pass::Row(self.area), None, cancel)
            && let [other] = row.as_slice()
            && other.confidence >= 0.5
            && other.text == tight.text
        {
            lines[index].text = lines[index].text.replacen(&self.old, &tight.text, 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_complete_tag_is_never_rewritten() {
        for word in [
            "[ko]",
            "［ja］",
            "「de」",
            "【us】",
            "(en)",
            "「译］",
            "「0］",
            "「a+b］",
        ] {
            assert_eq!(suggestion(word, ""), None);
        }
        assert_eq!(suggestion("「pt-BR］", "").as_deref(), Some("[pt-BR]"));
    }

    #[test]
    fn digits_and_numeric_operands_are_preserved() {
        for (word, prev) in [
            ("×16", "9"),
            ("×24", "1.2"),
            ("×8", "S"),
            ("×", "Gain"),
            ("×2/3", "Ruler"),
            ("x86", "Linux"),
        ] {
            assert_eq!(suggestion(word, prev), None);
        }
        assert_eq!(suggestion("×86", "Linux").as_deref(), Some("x86"));
    }

    #[test]
    fn only_one_case_error_and_two_distinct_siblings_permit_a_modifier() {
        for word in [
            "Shift+K", "ALT+M", "SUpeR+D", "F+X", "C++", "Fn+4", "AlT++T", "AlT+(X)", "按+X",
        ] {
            assert_eq!(suggestion(word, ""), None);
        }
        let s = suggestion("ShIft+Alt+7", "").unwrap();
        assert_eq!(s, "Shift+Alt+7");
        assert!(repeated(
            &s,
            ["press Shift+F", "Shift+Alt+5 now"].into_iter()
        ));
        for sibling in [
            "Shift+F", "SHIFT+M", "Shift++", "Shift+", "Shift+K.", "XShift+N",
        ] {
            assert!(!repeated(&s, ["Shift+F", sibling].into_iter()));
        }
    }
}
