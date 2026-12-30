//! Show exactly what changed in a suggested edit. The checklist is a hint,
//! never a decision to accept a draft. Both strings stay unmodified.
use regex::Regex;
use std::{ops::Range, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug)]
pub struct Changes {
    pub original: Vec<Range<usize>>,
    pub edited: Vec<Range<usize>>,
    pub hint: String,
}

impl Changes {
    pub fn compare(original: &str, edited: &str) -> Self {
        let (left, right) = differences(original, edited);
        Self {
            original: left,
            edited: right,
            hint: checklist(original, edited),
        }
    }
}

fn checklist(original: &str, edited: &str) -> String {
    // Compare sequences, not sets. "$50 and €40" and "€50 and $40" deserve
    // attention even if all four tokens are present on both sides.
    static CHECKS: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
        [
            ("数字", r"\p{N}+(?:[.,:，：/]\p{N}+)*|[零一二三四五六七八九十百千万亿两]+[人个件份台倍次天周月年万亿]"),
            ("金额", r"[$€£¥￥₹₩]|(?i:\b(?:USD|CNY|RMB|GBP|EUR|JPY|HKD|AUD|CAD|dollars?|pounds?|euros?|yen)\b)|[零一二三四五六七八九十百千万亿两]*(?:美元|欧元|英镑|人民币|日元|元|块钱)"),
            ("时间", r"(?i:\b(?:today|tonight|yesterday|tomorrow|noon|midnight|morning|afternoon|evening|before|after|until|by|next|last|mon(?:day)?|tue(?:sday)?|wed(?:nesday)?|thu(?:rsday)?|fri(?:day)?|sat(?:urday)?|sun(?:day)?|january|february|march|april|may|june|july|august|september|october|november|december|utc|[epcm][sd]t)\b|\d+[:：]\d+|(?:\d+\s*)[ap]\.?m\b)|[上本这下]?(?:周|星期)[一二三四五六日天末]|[今明后昨前][天早晚日]|中午|夜里|凌晨|[上下]午|[零一二三四五六七八九十百两\d]+[点时年月日号分]|之前|之后|最晚|最迟|截至|截止"),
            ("否定", r"(?i:n['’]t\b|\b(?:no|not|neither|nor|never|without|unable|cannot|won't|avoid|unless|none|nothing|nobody)\b)|[不没无未别勿拒]|禁止|取消"),
            ("人名和分工", r"@[\w.-]+|[\w.+-]+@[\w.-]+|\b[A-Z][a-z]+(?:[-'][A-Z][a-z]+)?\b|(?i:\b(?:i|we|you|she|he|they|me|us|her|him|them|our|my|your|their|owner|responsible|assigned)\b)|[我你您他她它]们?|[\p{Han}]{1,3}(?:老师|同学|经理|总监|先生|女士)|负责|提交人|负责人|由|交给|请示"),
            ("承诺", r"(?i:\b(?:will|would|can|could|must|should|shall|might|may|promise|guarantee|intend|plan|expect|agreed|confirmed|tentative|probably|possibly)\b|['’]ll\b)|必须|一定|保证|确认|答应|承诺|可能|可以|预计|计划|务必|尽量|已经|已完成|需要|应该|将|会|能"),
        ].into_iter().map(|(name, pattern)| (name,Regex::new(pattern).unwrap())).collect()
    });
    let labels: Vec<_> = CHECKS
        .iter()
        .filter(|(_, pattern)| {
            pattern
                .find_iter(original)
                .map(|m| m.as_str())
                .ne(pattern.find_iter(edited).map(|m| m.as_str()))
        })
        .map(|(name, _)| *name)
        .collect();
    if labels.is_empty() {
        "请核对人名、时间和承诺".into()
    } else {
        format!("请核对{}", labels.join("、"))
    }
}

type Token<'a> = (usize, &'a str);

fn mark(out: &mut Vec<Range<usize>>, (start, word): Token<'_>) {
    let end = start + word.len();
    if let Some(last) = out.last_mut()
        && last.end == start
    {
        last.end = end;
    } else {
        out.push(start..end);
    }
}

/// Bound both memory and time on long selections. After removing the common
/// prefix and suffix, use a word-level longest common subsequence for short
/// edits and highlight the whole changed middle for large rewrites.
fn differences(a: &str, b: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let left: Vec<_> = a.split_word_bound_indices().collect();
    let right: Vec<_> = b.split_word_bound_indices().collect();
    let prefix = left
        .iter()
        .zip(&right)
        .take_while(|(a, b)| a.1 == b.1)
        .count();
    let (left, right) = (&left[prefix..], &right[prefix..]);
    let suffix = left
        .iter()
        .rev()
        .zip(right.iter().rev())
        .take_while(|(a, b)| a.1 == b.1)
        .count();
    let (left, right) = (&left[..left.len() - suffix], &right[..right.len() - suffix]);
    let width = right.len() + 1;
    let cells = (left.len() + 1).saturating_mul(width);
    let (mut old, mut new) = (Vec::new(), Vec::new());
    if cells > 256 * 1024 || left.is_empty() || right.is_empty() {
        for token in left {
            mark(&mut old, *token);
        }
        for token in right {
            mark(&mut new, *token);
        }
        return (old, new);
    }
    let mut lcs = vec![0u16; cells];
    for i in (0..left.len()).rev() {
        for j in (0..right.len()).rev() {
            let k = i * width + j;
            lcs[k] = if left[i].1 == right[j].1 {
                1 + lcs[k + width + 1]
            } else {
                lcs[k + width].max(lcs[k + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < left.len() || j < right.len() {
        let k = i * width + j;
        if i < left.len() && j < right.len() && left[i].1 == right[j].1 {
            i += 1;
            j += 1;
        } else if j == right.len() || (i < left.len() && lcs[k + width] >= lcs[k + 1]) {
            mark(&mut old, left[i]);
            i += 1;
        } else {
            mark(&mut new, right[j]);
            j += 1;
        }
    }
    (old, new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_hint_also_works_in_copy_only_previews() {
        let changes = Changes::compare("We is ready.", "We are ready.");
        assert_eq!(changes.hint, "请核对人名、时间和承诺");
    }

    #[test]
    fn checks_changes_to_amounts_owners_negation_modality_and_times_together() {
        let changes = Changes::compare(
            "Maria might not send $100 on Friday.",
            "Jon will send €120 on Monday.",
        );
        for label in ["人名", "数字", "金额", "时间", "否定", "承诺"] {
            assert!(changes.hint.contains(label), "{label}");
        }
        assert!(changes.original[0].contains(&0) && changes.original[0].contains(&4));
        assert!(changes.edited[0].contains(&0) && changes.edited[0].contains(&2));
        for (a, b, label) in [
            ("We can’t go", "We can go", "否定"),
            ("未付款", "已付款", "否定"),
            ("I will go", "He will go", "分工"),
            ("我预计周二付三万元", "你保证周三付三千元", "金额"),
            ("周五前发", "周四前发", "时间"),
            ("Meet at 1:30", "Meet at 13:0", "数字"),
            ("pay USD 9", "pay JPY 9", "金额"),
            ("send it to @anna", "send it to @mei", "人名"),
        ] {
            assert!(checklist(a, b).contains(label), "{a} -> {b}");
        }
    }
    #[test]
    fn spans_are_exact_utf8_boundaries_including_insertions_and_deletions() {
        for (a, b, removed, inserted) in [
            ("你好👋，周五见！", "你好👋，周一见！", "五", "一"),
            ("Please send this.", "Please send only this.", "", "only "),
            ("We can’t go.", "We can go.", "can’t", "can"),
            ("one two one", "one one", "two ", ""),
            ("a", "a", "", ""),
            ("", "hello", "", "hello"),
            ("👍🏽", "", "👍🏽", ""),
        ] {
            let (old, new) = differences(a, b);
            assert_eq!(old.into_iter().map(|r| &a[r]).collect::<String>(), removed);
            assert_eq!(new.into_iter().map(|r| &b[r]).collect::<String>(), inserted);
        }
    }
    #[test]
    fn long_edits_keep_the_common_edges() {
        let (old, new) = differences(
            &format!("a {}b", "春 ".repeat(3000)),
            &format!("a {}b", "winter ".repeat(3000)),
        );
        assert_eq!(old.len(), 1);
        assert_eq!(new.len(), 1);
        assert_eq!(old[0].start, 2);
        assert_eq!(new[0].start, 2);
    }
}
