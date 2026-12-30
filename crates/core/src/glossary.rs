//! Target-specific personal terminology. Keep the list on this computer.
//! Only opaque identifiers travel through a translator. Lost, duplicated or
//! invented identifiers make the draft unusable instead of changing a name.
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{language::Lang, terminology};

mod spelling;
pub use spelling::EnglishSpelling;

const LIMIT: usize = 500;
const TERM_LENGTH: usize = 128;
const TOKEN: &str = "RTTERM";
static MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)RTTERM([0-9]+)X").unwrap());
static PROTECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?s:`{3}.*?`{3})|`[^`\n]+`|(?:[a-z]+://|www\.)[^\s<>，。！？；、]+|[a-z_][a-z0-9_]*\(\)|[\w.+-]+@[\w.-]+\.\w+|(?:[a-z]:)?[/\\][\w./\\-]+|[a-z0-9_-]+\.[a-z][a-z0-9_-]*").unwrap()
});

pub const INSTRUCTION: &str = "Preserve each RTTERM<number>X identifier exactly once in its proper position in the translation.";

pub fn language_sample(text: &str) -> Cow<'_, str> {
    if text.contains(TOKEN) {
        MARKER.replace_all(text, " ")
    } else {
        Cow::Borrowed(text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Term {
    pub source: String,
    pub translation: String,
    /// Stored independently from the current language pair.
    pub to: String,
}

pub fn parse(input: &str, default: &str) -> Result<Vec<Term>, String> {
    let mut terms = Vec::new();
    let mut keys = HashSet::new();
    for (index, line) in input.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let number = index + 1;
        let (code, pair) = if let Some(rest) = line.strip_prefix('[') {
            rest.split_once(']')
                .ok_or_else(|| format!("第 {number} 行缺少语言标记的右括号 ]"))?
        } else {
            (default, line)
        };
        let lang = Lang::from_name(code)
            .filter(|lang| *lang != Lang::Auto)
            .ok_or_else(|| format!("第 {number} 行需要有效的目标语言，如 [en]"))?;
        let Some((left, right)) = pair.split_once('=') else {
            return Err(format!("第 {number} 行请使用「原词 = 译法」"));
        };
        let (source, translation) = (left.trim(), right.trim());
        if [source, translation].iter().any(|text| {
            text.is_empty()
                || text.chars().any(char::is_control)
                || text.chars().count() > TERM_LENGTH
        }) {
            return Err(format!(
                "第 {number} 行的原词和译法各需 1–{TERM_LENGTH} 个字符"
            ));
        }
        if !keys.insert((lang, source.to_ascii_lowercase())) {
            return Err(format!("第 {number} 行的原词在该语言中已有译法"));
        }
        if terms.len() >= LIMIT {
            return Err(format!("最多可保存 {LIMIT} 条术语"));
        }
        terms.push(Term {
            source: source.into(),
            translation: translation.into(),
            to: lang.code().into(),
        });
    }
    Ok(terms)
}

pub fn format_entries(terms: &[Term]) -> String {
    terms
        .iter()
        .map(|term| format!("[{}] {} = {}", term.to, term.source, term.translation))
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Default)]
pub struct Matcher<'a> {
    by_initial: HashMap<char, Vec<&'a Term>>,
}

impl<'a> Matcher<'a> {
    pub fn new(terms: &'a [Term], target: Lang) -> Self {
        let mut matcher = Self::default();
        for term in terms.iter().take(LIMIT) {
            if term.translation.trim().is_empty()
                || term.source.trim().is_empty()
                || Lang::from_name(&term.to) != Some(target)
            {
                continue;
            }
            let key = term.source.chars().next().unwrap().to_ascii_lowercase();
            matcher.by_initial.entry(key).or_default().push(term);
        }
        for group in matcher.by_initial.values_mut() {
            group.sort_by_key(|term| std::cmp::Reverse(term.source.len()));
        }
        matcher
    }

    pub fn is_empty(&self) -> bool {
        self.by_initial.is_empty()
    }

    /// Uppercase letters mark names and abbreviations as case-sensitive, so a
    /// mapping for US never rewrites the word "us".
    pub fn prepare(&self, input: &str) -> Option<Prepared> {
        if self.is_empty() || terminology::is_literal(input) {
            return None;
        }
        let mut protected = PROTECTED.find_iter(input).peekable();
        // A pasted example may itself contain an identifier. Reserve a slot for
        // that literal instead of silently disabling the rest of the glossary.
        let mut literals = MARKER.find_iter(input).peekable();
        let mut slots = Vec::new();
        let mut translations = HashMap::<&str, Arc<str>>::new();
        let mut masked = String::new();
        let mut copied = 0;
        let mut exact = true;
        for (index, initial) in input.char_indices() {
            if index < copied {
                continue;
            }
            if let Some(literal) = literals.next_if(|m| m.start() == index) {
                let gap = &input[copied..index];
                exact &= !gap.chars().any(char::is_alphanumeric);
                masked.push_str(gap);
                masked.push_str(&format!("{TOKEN}{}X", slots.len()));
                slots.push(Arc::from(literal.as_str()));
                copied = literal.end();
                continue;
            }
            let Some(group) = self.by_initial.get(&initial.to_ascii_lowercase()) else {
                continue;
            };
            while protected.peek().is_some_and(|range| range.end() <= index) {
                protected.next();
            }
            let Some(term) = group.iter().find(|term| {
                let end = index + term.source.len();
                if protected.peek().is_some_and(|range| range.start() < end)
                    || literals.peek().is_some_and(|range| range.start() < end)
                {
                    return false;
                }
                let Some(part) = input.get(index..end) else {
                    return false;
                };
                let matches = part == term.source
                    || (!term.source.chars().any(|c| c.is_ascii_uppercase())
                        && part.eq_ignore_ascii_case(&term.source));
                matches
                    && !joins(input[..index].chars().next_back(), Some(initial))
                    && !joins(part.chars().next_back(), input[end..].chars().next())
            }) else {
                continue;
            };
            let gap = &input[copied..index];
            exact &= !gap.chars().any(char::is_alphanumeric);
            masked.push_str(gap);
            masked.push_str(&format!("{TOKEN}{}X", slots.len()));
            let value = translations
                .entry(&term.translation)
                .or_insert_with(|| Arc::from(term.translation.as_str()));
            slots.push(Arc::clone(value));
            copied = index + term.source.len();
        }
        if translations.is_empty() {
            return None;
        }
        let tail = &input[copied..];
        exact &= !tail.chars().any(char::is_alphanumeric);
        masked.push_str(tail);
        Some(Prepared {
            masked,
            slots,
            exact,
        })
    }
}

// Keep identifiers whole and allow adjacent Chinese words without spaces.
fn joins(a: Option<char>, b: Option<char>) -> bool {
    let word = |c: char| {
        c == '_'
            || (c.is_alphanumeric()
                && !matches!(c,'\u{3040}'..='\u{30ff}'|'\u{3400}'..='\u{9fff}'|'\u{ac00}'..='\u{d7af}'))
    };
    a.is_some_and(word) && b.is_some_and(word)
}

fn joins_han(left: &str, right: &str) -> bool {
    let han = |c: char| matches!(c, '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{2fa1f}');
    left.chars().next_back().is_some_and(han) && right.chars().next().is_some_and(han)
}

#[derive(Clone, Debug)]
pub struct Prepared {
    pub masked: String,
    slots: Vec<Arc<str>>,
    exact: bool,
}

impl Prepared {
    pub fn local(&self) -> Option<String> {
        self.exact
            .then(|| self.restore(&self.masked).ok())
            .flatten()
    }

    pub fn restore(&self, output: &str) -> Result<String, String> {
        let failed = || "译文中的术语位置有变化，请重试或切换翻译引擎。".to_owned();
        let mut used = vec![false; self.slots.len()];
        let mut result = String::with_capacity(output.len());
        let mut copied = 0;
        for capture in MARKER.captures_iter(output) {
            let token = capture.get(0).unwrap();
            let index = capture[1].parse::<usize>().map_err(|_| failed())?;
            let flag = used.get_mut(index).ok_or_else(failed)?;
            if std::mem::replace(flag, true) {
                return Err(failed());
            }
            let gap = &output[copied..token.start()];
            let value = &self.slots[index];
            result.push_str(gap);
            // Translators often pad an ASCII identifier with spaces. Remove
            // only single joining spaces at a restored Chinese word boundary.
            if let Some(left) = result.strip_suffix(' ')
                && joins_han(left, value)
            {
                result.pop();
            }
            result.push_str(value);
            copied = token.end();
            if let Some(right) = output[copied..].strip_prefix(' ')
                && joins_han(value, right)
            {
                copied += 1;
            }
        }
        if !used.iter().all(|v| *v) {
            return Err(failed());
        }
        result.push_str(&output[copied..]);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_aliases_and_errors_retain_the_original_line_number() {
        let terms = parse("  code review = 代码评审\n[en] 爬虫 = crawler", "简体中文").unwrap();
        assert_eq!(parse(&format_entries(&terms), "日本語").unwrap(), terms);
        for invalid in [
            "\nmissing",
            "\n[unknown] a = b",
            "a = b\nA = c",
            "\n= x",
            "\na = ",
        ] {
            assert!(parse(invalid, "zh").unwrap_err().contains("第 2 行"));
        }
    }

    #[test]
    fn longest_phrase_first_target_scoped_and_no_recursive_substitutions() {
        let terms = parse(
            "review = 复核\ncode review = 代码评审\n[en] 代码评审 = code review\nUS = 美国",
            "zh",
        )
        .unwrap();
        let zh = Matcher::new(&terms, Lang::ZhCn);
        assert_eq!(
            zh.prepare(" Code review! ").unwrap().local().unwrap(),
            " 代码评审! "
        );
        let task = zh
            .prepare("Ask us to review the code review for US")
            .unwrap();
        assert_eq!(task.masked, "Ask us to RTTERM0X the RTTERM1X for RTTERM2X");
        assert_eq!(
            task.restore("请我们为 RTTERM2X 的 RTTERM1X 做 RTTERM0X")
                .unwrap(),
            "请我们为美国的代码评审做复核"
        );
        assert!(task.local().is_none());
        assert!(Matcher::new(&terms, Lang::Ja).prepare("review").is_none());
        assert_eq!(
            Matcher::new(&terms, Lang::En)
                .prepare("需要代码评审")
                .unwrap()
                .masked,
            "需要RTTERM0X"
        );
    }

    #[test]
    fn code_links_identifiers_and_marker_collisions_stay_literal() {
        let terms = parse("review = 复核", "zh").unwrap();
        let m = Matcher::new(&terms, Lang::ZhCn);
        for item in [
            "`review`",
            "review()",
            "reviewer",
            "_review",
            "review_all",
            "a@review.io",
            "https://example.org/review",
            "review.md",
            "RTTERM0X",
        ] {
            assert!(m.prepare(item).is_none(), "{item}");
        }
        assert_eq!(
            m.prepare("review /foo/review and `review`").unwrap().masked,
            "RTTERM0X /foo/review and `review`"
        );
        assert_eq!(
            m.prepare("Call review() or https://demo.test/review，执行 review")
                .unwrap()
                .masked,
            "Call review() or https://demo.test/review，执行 RTTERM0X"
        );
        let input = m.prepare("review and rtterm0x then REVIEW").unwrap();
        assert_eq!(input.masked, "RTTERM0X and RTTERM1X then RTTERM2X");
        assert_eq!(
            input
                .restore("RTTERM1X 前后都要 RTTERM0X 和 RTTERM2X")
                .unwrap(),
            "rtterm0x 前后都要复核和复核"
        );
        assert!(input.restore("RTTERM0X RTTERM2X").is_err());
    }

    #[test]
    fn remove_only_spaces_touching_restored_han_terms() {
        let terms = parse("MoonShadow = 月影\nHaloView = 光晕", "zh").unwrap();
        let pair = Matcher::new(&terms, Lang::ZhCn)
            .prepare("MoonShadow and HaloView")
            .unwrap();
        assert_eq!(
            pair.restore("RTTERM0X 和 RTTERM1X 明天就绪。").unwrap(),
            "月影和光晕明天就绪。"
        );
        assert_eq!(
            pair.restore("A RTTERM0X  旧  版\nRTTERM1X 3.2").unwrap(),
            "A 月影  旧  版\n光晕 3.2"
        );
        assert_eq!(pair.restore("RTTERM0X RTTERM1X").unwrap(), "月影光晕");
    }

    #[test]
    fn malformed_drafts_never_expose_partial_replacements() {
        let terms = parse("review = 复核", "zh").unwrap();
        let prepared = Matcher::new(&terms, Lang::ZhCn)
            .prepare("review and review")
            .unwrap();
        for output in [
            "",
            "RTTERM0X",
            "RTTERM1X rtterm1x",
            "RTTERM0X RTTERM1X RTTERM3X",
        ] {
            assert!(prepared.restore(output).is_err());
        }
    }
}
