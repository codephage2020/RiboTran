//! Lossless source boundaries for recovering from a provider's length rejection.
//!
//! The algorithm prefers a paragraph break, then a sentence boundary, then whitespace, and
//! finally any grapheme boundary near the middle.

use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePartition {
    pub first: String,
    pub separator: String,
    pub second: String,
}

impl SourcePartition {
    pub fn split(text: &str, preserve_placeholders: bool) -> Option<Self> {
        let characters: Vec<&str> = text.graphemes(true).collect();
        if characters.len() <= 1 {
            return None;
        }

        let mut protected = vec![false; characters.len()];
        // A decimal point in a score is not a sentence boundary. Keep the
        // entire number and its percent sign together even on the fallback.
        for (i, pair) in characters.windows(2).enumerate() {
            let numeric = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
            if (numeric(pair[0]) && (numeric(pair[1]) || matches!(pair[1], "." | "%" | "％")))
                || (pair[0] == "." && numeric(pair[1]))
            {
                protected[i + 1] = true;
            }
        }
        if preserve_placeholders {
            for start in 0..characters.len() {
                if characters[start] != "⟦" {
                    continue;
                }
                let mut end = start + 1;
                while end < characters.len() && characters[end].chars().all(|c| c.is_ascii_digit())
                {
                    end += 1;
                }
                if end > start + 1 && end < characters.len() && characters[end] == "⟧" {
                    for slot in protected.iter_mut().take(end + 1).skip(start + 1) {
                        *slot = true;
                    }
                }
            }
        }

        let middle = characters.len() / 2;
        let lower = (characters.len() / 4).max(1);
        let upper = (characters.len() * 3 / 4).min(characters.len() - 1);

        let nearest = |predicate: &dyn Fn(usize) -> bool| {
            let mut best: Option<usize> = None;
            for (index, is_protected) in protected.iter().enumerate().take(upper + 1).skip(lower) {
                if !is_protected && predicate(index) {
                    match best {
                        None => best = Some(index),
                        Some(current) if index.abs_diff(middle) < current.abs_diff(middle) => {
                            best = Some(index)
                        }
                        Some(_) => {}
                    }
                }
            }
            best
        };

        let preferred = nearest(&|index| characters[index - 1] == "\n")
            .or_else(|| {
                nearest(&|index| {
                    matches!(
                        characters[index - 1],
                        "." | "!" | "?" | "。" | "！" | "？" | "；" | ";"
                    )
                })
            })
            .or_else(|| nearest(&|index| characters[index].trim().is_empty()));
        let fallback = (1..characters.len())
            .filter(|index| !protected[*index])
            .min_by_key(|index| index.abs_diff(middle));
        let boundary = preferred.or(fallback)?;

        let mut start = boundary;
        let mut end = boundary;
        while start > 0 && characters[start - 1].trim().is_empty() {
            start -= 1;
        }
        while end < characters.len() && characters[end].trim().is_empty() {
            end += 1;
        }
        if start == 0 || end == characters.len() {
            return Some(Self {
                first: characters[..boundary].concat(),
                separator: String::new(),
                second: characters[boundary..].concat(),
            });
        }
        Some(Self {
            first: characters[..start].concat(),
            separator: characters[start..end].concat(),
            second: characters[end..].concat(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_a_paragraph_boundary() {
        let parts = SourcePartition::split("one two.\n\nthree four.", false).unwrap();
        assert_eq!(parts.first, "one two.");
        assert_eq!(parts.separator, "\n\n");
        assert_eq!(parts.second, "three four.");
    }

    #[test]
    fn keeps_fractional_percentages_whole() {
        let input = "Their error was 3.57% on the test set.";
        let parts = SourcePartition::split(input, true).unwrap();
        assert!(parts.first.contains("3.57%") || parts.second.contains("3.57%"));
        assert_eq!(
            format!("{}{}{}", parts.first, parts.separator, parts.second),
            input
        );
    }

    #[test]
    fn keeps_placeholders_whole() {
        let text = format!("{}⟦12⟧{}", "a".repeat(30), "b".repeat(30));
        let parts = SourcePartition::split(&text, true).unwrap();
        assert!(parts.first.contains("⟦12⟧") || parts.second.contains("⟦12⟧"));
        assert!(!parts.first.ends_with('⟦'));
    }

    #[test]
    fn never_returns_an_empty_side() {
        let parts = SourcePartition::split("abcdefgh", false).unwrap();
        assert!(!parts.first.is_empty());
        assert!(!parts.second.is_empty());
        assert_eq!(parts.first, "abcd");
    }
}
