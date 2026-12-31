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

pub const CONFLICT: &str =
    "生成的星期、相对日期或时间限制与原文不一致，已保留原文。请核对时间后重试。";

/// Use the author's text, not an incoming invitation or an example from the prompt.
#[derive(Clone, Default)]
pub struct Weekdays(Vec<&'static str>);

impl Weekdays {
    pub fn chinese(text: &str) -> Self {
        static DAY: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?:星期|[礼禮]拜|[周週])([一二三四五六日天]",
                r"(?:[、和及或至到与與/][一二三四五六日])*)"
            ))
            .unwrap()
        });
        // A range may also describe a frequency, e.g. 每周三到五次.
        static COUNT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"^(?:[、或到至~～-]?[一二三四五六七八九十百两兩]+)?",
                r"(?:[次个個份笔筆遍场場台臺件条條倍半度名位家]|天(?:$|[^气氣]))"
            ))
            .unwrap()
        });
        // In 周五到日本 and 周五和三方 the connector introduces a noun.
        // This check only applies to a day without its own weekday prefix.
        static NOUN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:日[本方语語文程期历曆报報常]|[一二三四五六][点點号號楼樓层層线線方群组組队隊周週月年])").unwrap()
        });
        if !text.contains(['周', '週', '期', '拜']) {
            return Self::default();
        }
        let mut days = Vec::new();
        for found in DAY.captures_iter(text) {
            let prefix = &text[..found.get(0).unwrap().start()];
            let list = found.get(1).unwrap();
            let rest = &text[list.end()..];
            // 一共, 一直 and 一定 belong to the preceding week. A blanket
            // suffix exclusion would also discard 周五定稿 or 周三回来.
            let lead = prefix.trim_end_matches(|c| "每本这這那上下个個".contains(c));
            if prefix.ends_with(|c| "第数數两兩一二三四五六七八九十".contains(c))
                || (prefix.ends_with('每')
                    && rest
                        .strip_prefix('回')
                        .is_some_and(|s| !s.starts_with(char::is_alphabetic)))
                || (list.as_str() == "一"
                    && lead.len() < prefix.len()
                    && rest.starts_with(|c| "共直起样樣定律".contains(c))
                    && !lead.ends_with(['自', '从', '從']))
            {
                continue;
            }
            // 周一、三、五 shares one prefix. In 周三和一位同事 only 周三
            // is a day, so check the classifier after each numeral.
            for (i, c) in list.as_str().char_indices().step_by(2) {
                let item = &text[list.start() + i..];
                if COUNT.is_match(&item[c.len_utf8()..]) || (i > 0 && NOUN.is_match(item)) {
                    break;
                }
                let index = "一二三四五六".chars().position(|n| n == c).unwrap_or(6);
                days.push(DAYS[index]);
            }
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

    pub(super) fn single(&self) -> Option<&'static str> {
        match self.0.as_slice() {
            [name] => Some(*name),
            _ => None,
        }
    }

    pub fn matches(&self, text: &str) -> bool {
        self.is_empty() || self.0.iter().copied().eq(english(text))
    }

    /// A complete response may accept just one of several suggested dates.
    pub fn changes_offer(&self, incoming: &str, complete: bool) -> bool {
        if self.is_empty() {
            return false;
        }
        let mut offered = [false; 7];
        for day in english(incoming) {
            offered[DAYS.iter().position(|&d| d == day).unwrap()] = true;
        }
        offered.contains(&true)
            && DAYS.iter().enumerate().any(|(i, day)| {
                let chosen = self.0.contains(day);
                (chosen && !offered[i]) || (complete && offered[i] && !chosen)
            })
    }

    pub fn reminder(&self) -> String {
        format!(
            "Preserve the exact weekdays, in order: {}.",
            self.0.join(", ")
        )
    }
}

fn english(text: &str) -> impl Iterator<Item = &'static str> + '_ {
    let mut previous = "";
    text.unicode_words().filter_map(move |word| {
        // Ordinary words in "we sat in the sun" are not a weekend offer.
        // Keep lowercase abbreviations in short answers and day lists.
        let before = std::mem::replace(&mut previous, word);
        if (word == "sun" && before.eq_ignore_ascii_case("the"))
            || (matches!(word, "sat" | "wed")
                && ["I", "you", "he", "she", "it", "we", "they"]
                    .iter()
                    .any(|s| before.eq_ignore_ascii_case(s)))
        {
            return None;
        }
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
    fn abbreviated_lists_and_verbs_keep_all_weekdays() {
        for (source, right) in [
            ("周一我们坐在阳光下。", "We sat in the sun on Monday."),
            ("週六、日都行。", "sat and sun both work."),
            (
                "每周一、三、五开会。",
                "We meet on Mondays, Wednesdays and Fridays.",
            ),
            ("禮拜二和四有空。", "Tuesday and Thursday work."),
            ("星期一到五营业。", "Open Monday through Friday."),
            ("周三出发，周五回来。", "Leave Wednesday and return Friday."),
            (
                "周四确认，周五定稿。",
                "Confirm Thursday and finalize Friday.",
            ),
            ("從下週一起至週日。", "From next Monday to Sunday."),
            ("周五天气如何？", "How is the weather on Friday?"),
            ("周三和一位客户见面。", "Meet a client on Wednesday."),
            ("周五到三点。", "Until three on Friday."),
            (
                "周五到日本出差，下周二返回。",
                "Fly to Japan on Friday and return next Tuesday.",
            ),
            (
                "周三和一线同事开会。",
                "Meet the front-line staff on Wednesday.",
            ),
            (
                "周五和三方确认合同。",
                "Verify the contract with all three parties on Friday.",
            ),
            ("週三到四樓開會。", "Meet on the fourth floor on Wednesday."),
            ("週六及日早上開門。", "Open Saturday and Sunday mornings."),
        ] {
            let weekdays = Weekdays::chinese(source);
            assert!(weekdays.matches(right), "{source}");
            assert!(!weekdays.matches("Tuesday."), "{source}");
        }
    }

    #[test]
    fn counts_and_ambiguous_bilingual_references_do_not_trigger_a_retry() {
        for source in [
            "每周一次",
            "每周三到五次",
            "每星期一兩次",
            "每周三四次",
            "每週二至三場",
            "每周三回。",
            "每周五天",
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
