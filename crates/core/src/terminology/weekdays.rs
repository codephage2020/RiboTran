//! Preserve explicit Chinese weekdays when translating into English.
use regex::Regex;
use std::sync::LazyLock;
use unicode_segmentation::UnicodeSegmentation;

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

pub const CONFLICT: &str = "生成的星期与原文不一致，已保留原文。请核对日期后重试。";

/// Use the author's text, not an incoming invitation or an example from the prompt.
#[derive(Clone, Default)]
pub struct Weekdays(Vec<&'static str>);

impl Weekdays {
    pub fn chinese(text: &str) -> Self {
        static DAY: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?:星期|礼拜|禮拜|周|週)[一二三四五六日天]").unwrap());
        if !text.contains(['周', '週', '期', '拜']) {
            return Self::default();
        }
        let mut days = Vec::new();
        for found in DAY.find_iter(text) {
            // 每周一次, 这周一共, 上周一直, and similar counts describe
            // frequency or extent. Ambiguous phrases must not force a day.
            let rest = &text[found.end()..];
            if rest.starts_with([
                '次', '共', '直', '起', '个', '個', '份', '笔', '回', '遍', '场', '場', '台', '件',
                '条', '倍', '半', '天', '度', '样', '名', '定', '律',
            ]) || text[..found.start()].ends_with([
                '第', '数', '两', '一', '二', '三', '四', '五', '六', '七', '八', '九', '十',
            ]) {
                continue;
            }
            let day = match found.as_str().chars().next_back() {
                Some('一') => 0,
                Some('二') => 1,
                Some('三') => 2,
                Some('四') => 3,
                Some('五') => 4,
                Some('六') => 5,
                _ => 6,
            };
            days.push(DAYS[day]);
        }
        // Code-switching can add days outside the Chinese phrase.
        if !days.is_empty() && english(text).next().is_some() {
            return Self::default();
        }
        Self(days)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn matches(&self, text: &str) -> bool {
        self.is_empty() || self.0.iter().copied().eq(english(text))
    }

    pub fn reminder(&self) -> String {
        format!(
            "Preserve the exact weekdays, in order: {}.",
            self.0.join(", ")
        )
    }
}

fn english(text: &str) -> impl Iterator<Item = &'static str> + '_ {
    text.unicode_words().filter_map(|word| {
        let word = word
            .strip_suffix("'s")
            .or_else(|| word.strip_suffix("’s"))
            .unwrap_or(word);
        DAYS.iter().copied().find(|day| {
            word.eq_ignore_ascii_case(day)
                || word.eq_ignore_ascii_case(&day[..3])
                || word
                    .strip_suffix('s')
                    .is_some_and(|singular| singular.eq_ignore_ascii_case(day))
                || matches!((*day, word), ("Tuesday", "Tues") | ("Thursday", "Thurs"))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposals_keep_weekdays_and_their_order() {
        let dates = Weekdays::chinese("这周我都在外地，下周一下午可以。");
        assert!(dates.matches("Next Monday afternoon is fine."));
        assert!(dates.matches("Next Mon. afternoon works."));
        assert!(!dates.matches("Next Tuesday afternoon is fine."));
        assert!(!dates.matches("Next week works."));
        assert_eq!(
            dates.reminder(),
            "Preserve the exact weekdays, in order: Monday."
        );
        let dates = Weekdays::chinese("星期五不行，下禮拜天或下週一可以。");
        assert!(dates.matches("Friday is out. Sunday or Monday works."));
        assert!(!dates.matches("Monday is out. Sunday or Friday works."));
    }

    #[test]
    fn counts_and_ambiguous_bilingual_references_do_not_trigger_a_retry() {
        for source in [
            "每周一次",
            "这周一共有三场",
            "上周一直加班。",
            "这周一定要完成。",
            "本周一律在家办公。",
            "上星期三次",
            "一周一天",
            "Meet on Monday 或周二",
        ] {
            assert!(Weekdays::chinese(source).is_empty(), "{source}");
        }
    }
}
