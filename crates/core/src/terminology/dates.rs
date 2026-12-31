//! Check dates against the writer's words, independently of the incoming message.
use super::{clock::Limit, weekdays::Weekdays};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq)]
enum Relative {
    Yesterday,
    Today,
    Tomorrow,
    BeforeYesterday,
    AfterTomorrow,
    ThreeAgo,
    ThreeAhead,
}

impl Relative {
    fn adjacent(self) -> bool {
        matches!(self, Self::Yesterday | Self::Today | Self::Tomorrow)
    }

    fn phrase(self) -> &'static str {
        match self {
            Self::Yesterday => "yesterday",
            Self::Today => "today",
            Self::Tomorrow => "tomorrow",
            Self::BeforeYesterday => "the day before yesterday",
            Self::AfterTomorrow => "the day after tomorrow",
            Self::ThreeAgo => "three days ago",
            Self::ThreeAhead => "three days from today",
        }
    }
}

fn chinese(text: &str) -> Vec<(&'static str, Relative)> {
    if !text.contains('天') {
        return vec![];
    }
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("大?[前后後]天|[昨今明]天").unwrap());
    static ACQUIRED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:性|的?(?:[养養]成|[习習]得|培[养養]|努力|形成的|[环環]境))").unwrap()
    });
    RE.find_iter(text)
        .filter_map(|m| {
            // Match whole expressions locally. In particular 大后天 must not
            // suppress an independent 后天 elsewhere in the same paragraph.
            let end = &text[m.end()..];
            let prefix = &text[..m.start()];
            // Words can meet at 雨后/天晴, 以后/天天 or 发货后/天数.
            // Keep 可以/后天见 and 后天/天气.
            if end.starts_with(['气', '氣', '空', '赋', '賦', '数', '數'])
                || (prefix.ends_with(['以', '之'])
                    && end
                        .strip_prefix('天')
                        .is_some_and(|s| !s.starts_with(['气', '氣'])))
                || (prefix.ends_with(['雨', '雪', '以', '之', '午'])
                    && end
                        .trim_start_matches(['就', '才', '又', '已'])
                        .starts_with(['晴', '黑', '亮', '冷', '暖', '热', '熱']))
                || (matches!(m.as_str(), "后天" | "後天") && ACQUIRED.is_match(end))
            {
                return None;
            }
            use Relative::*;
            Some(match m.as_str() {
                "昨天" => ("昨天", Yesterday),
                "今天" => ("今天", Today),
                "明天" => ("明天", Tomorrow),
                "大前天" => ("大前天", ThreeAgo),
                "大后天" => ("大后天", ThreeAhead),
                "大後天" => ("大後天", ThreeAhead),
                "前天" if !prefix.ends_with(['目', '当', '當', '以', '之']) => {
                    ("前天", BeforeYesterday)
                }
                "后天" => ("后天", AfterTomorrow),
                "後天" => ("後天", AfterTomorrow),
                _ => return None,
            })
        })
        .collect()
}

fn english(text: &str, adjacent: bool) -> impl Iterator<Item = (regex::Match<'_>, Relative)> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?ix)\b(?:",
            r"(day\s+before\s+yesterday|(?:two|2)\s+days\s+(?:ago|before\s+today))|",
            r"(day\s+after\s+tomorrow|(?:two|2)\s+days\s+(?:from|after)\s+(?:today|now)|in\s+(?:two|2)\s+days)|",
            r"((?:three|3)\s+days\s+(?:ago|before\s+today))|",
            r"((?:three|3)\s+days\s+(?:from|after)\s+(?:today|now)|in\s+(?:three|3)\s+days)|",
            r"(yesterday)|(today)|(tomorrow)",
            r")\b"
        ))
        .unwrap()
    });
    // Each branch consumes a whole date, including "tomorrow" inside
    // "the day after tomorrow" and "from today" inside a numeric offset.
    use Relative::*;
    let days = [
        BeforeYesterday,
        AfterTomorrow,
        ThreeAgo,
        ThreeAhead,
        Yesterday,
        Today,
        Tomorrow,
    ];
    RE.captures_iter(text).filter_map(move |m| {
        let day = days[m.iter().skip(1).position(|g| g.is_some())?];
        (adjacent || !day.adjacent()).then_some((m.get(0)?, day))
    })
}

pub struct Dates {
    weekdays: Weekdays,
    relative: Vec<(&'static str, Relative)>,
    change: Option<Change>,
    limit: Option<Limit>,
}

#[derive(Clone, Copy)]
enum Change {
    Relative,
    Mixed(bool),
}

fn change(text: &str) -> Option<[&str; 2]> {
    static CHANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[从從]([^，,。；;！？!?\n]+?)改[到至为為]([^，,。；;！？!?\n]+)").unwrap()
    });
    Some(CHANGE.captures(text)?.extract().1)
}

impl Dates {
    pub fn chinese(text: &str) -> Self {
        let mut relative = chinese(text);
        let weekdays = Weekdays::chinese(text);
        // Include yesterday, today and tomorrow only for a single explicit
        // move between two relative dates. Keep other messages unchanged.
        let endpoints = change(text);
        let pair = matches!((endpoints, relative.as_slice()),
            (Some([from, to]), [(a, _), (b, _)])
                if weekdays.is_empty() && from.contains(*a) && to.contains(*b));
        if !pair {
            relative.retain(|(_, d)| !d.adjacent());
        }
        // A second offset (三天后) can legitimately add an English date.
        // Durations (为期三天) and longer numbers (12天后) do not.
        static OFFSET: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"(?:^|[^\d一二三四五六七八九十百千两兩])\s*[两兩二三23]\s*天[之以]?[前后後]",
            )
            .unwrap()
        });
        if !relative.is_empty() && (english(text, pair).next().is_some() || OFFSET.is_match(text)) {
            relative.clear();
        }
        let change = match (endpoints, relative.as_slice(), weekdays.single()) {
            (_, [_, _], _) if pair => Some(Change::Relative),
            (Some([from, to]), [(name, _)], Some(_)) => {
                let origin = from.contains(*name);
                let other = if origin { to } else { from };
                ((origin || to.contains(*name)) && !Weekdays::chinese(other).is_empty())
                    .then_some(Change::Mixed(origin))
            }
            _ => None,
        };
        Self {
            weekdays,
            relative,
            change,
            limit: Limit::chinese(text),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.weekdays.is_empty() && self.relative.is_empty() && self.limit.is_none()
    }

    pub fn matches(&self, output: &str) -> bool {
        if self.limit.is_some_and(|limit| !limit.matches(output)) {
            return false;
        }
        // "to B from A" expresses the same move as "from A to B".
        if matches!(self.change, Some(Change::Relative)) {
            let mut actual = english(output, true);
            let (Some((first, a)), Some((second, b)), None) =
                (actual.next(), actual.next(), actual.next())
            else {
                return false;
            };
            let has =
                |s: &str, word: &str| s.split_whitespace().any(|w| w.eq_ignore_ascii_case(word));
            let reversed = has(&output[..first.start()], "to")
                && has(&output[first.end()..second.start()], "from");
            return self.relative.iter().map(|&(_, d)| d).eq(if reversed {
                [b, a]
            } else {
                [a, b]
            });
        }
        if !self.weekdays.matches(output)
            || (!self.relative.is_empty()
                && !self
                    .relative
                    .iter()
                    .map(|&(_, day)| day)
                    .eq(english(output, false).map(|(_, d)| d)))
        {
            return false;
        }
        let Some(Change::Mixed(origin)) = self.change else {
            return true;
        };
        static FROM_TO: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\bfrom\s+([^,;!?\n]+?)\s+to\s+([^,;!?\n]+)").unwrap()
        });
        static TO_FROM: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\bto\s+([^,;!?\n]+?)\s+from\s+([^,;!?\n]+)").unwrap()
        });
        for (pattern, first) in [(&FROM_TO, origin), (&TO_FROM, !origin)] {
            if let Some(pair) = pattern.captures(output) {
                let (day, offset) = if first { (1, 2) } else { (2, 1) };
                if self.weekdays.matches(&pair[day])
                    && english(&pair[offset], false).next().is_some()
                {
                    return false;
                }
            }
        }
        true
    }

    pub fn append_hints(&self, rules: &mut String) {
        for (i, &(name, day)) in self.relative.iter().enumerate() {
            if !self.relative[..i].iter().any(|&(_, seen)| seen == day) {
                rules.push_str(&format!(" Translate {name} as {}.", day.phrase()));
            }
        }
    }

    pub fn append_clock_hint(&self, rules: &mut String) {
        if let Some(limit) = self.limit {
            rules.push_str(limit.hint());
        }
    }

    pub fn reminder(&self) -> String {
        let mut hint = self.date_reminder();
        self.append_clock_hint(&mut hint);
        hint
    }

    fn date_reminder(&self) -> String {
        let change = match (
            self.change,
            self.weekdays.single(),
            self.relative.as_slice(),
        ) {
            (Some(Change::Relative), _, [(_, a), (_, b)]) => Some((a.phrase(), b.phrase())),
            (Some(Change::Mixed(true)), Some(day), [(_, offset)]) => Some((offset.phrase(), day)),
            (Some(Change::Mixed(false)), Some(day), [(_, offset)]) => Some((day, offset.phrase())),
            _ => None,
        };
        if let Some((from, to)) = change {
            return format!(
                "Use {from} as the original date and {to} as the new date. Preserve week and time qualifiers."
            );
        }
        let mut hint = String::new();
        if !self.weekdays.is_empty() {
            hint = self.weekdays.reminder();
        }
        if !self.relative.is_empty() {
            let phrases: Vec<_> = self.relative.iter().map(|&(_, d)| d.phrase()).collect();
            hint.push_str(&format!(
                " Preserve relative dates in order: {}.",
                phrases.join(", ")
            ));
        }
        hint
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_relative_days_locally_and_in_order() {
        let dates = Dates::chinese("周二改期。后天布场，大后天开放。");
        assert!(
            dates.matches("Rescheduled on Tuesday. Set up the day after tomorrow. Open in 3 days.")
        );
        assert!(dates.matches("Tuesday. In two days, then three days from now."));
        assert!(!dates.matches("Tuesday. Tomorrow, then three days from today."));
        assert!(!dates.matches("Tuesday. In three days, then the day after tomorrow."));
        assert!(!dates.matches("Monday. In 2 days, then in three days."));
        let mut hints = String::new();
        dates.append_hints(&mut hints);
        assert!(hints.contains(" Translate 后天 as the day after tomorrow."));
        assert!(hints.contains(" Translate 大后天 as three days from today."));
        let past = Dates::chinese("大前天通知，前天已发货。");
        assert!(past.matches("Notified three days ago, shipped the day before yesterday."));
        assert!(!past.matches("Notified the day before yesterday, shipped yesterday."));
        assert!(Dates::chinese("大後天、後天").matches("In 3 days and in 2 days."));
    }

    #[test]
    fn avoid_non_calendar_senses_and_mixed_offsets() {
        for input in [
            "后天性",
            "后天养成",
            "雨后天就晴了。",
            "以後天黑就關門。",
            "後天形成的習慣。",
            "先天条件和后天的努力。",
            "我们以后天天核对库存。",
            "之後天天開會。",
            "请按发货后天数计算运费。",
            "目前天气",
            "之後天空",
            "前天和 two days ago",
            "后天开始，三天后结束",
            "後天出貨，2 天之後送達。",
        ] {
            assert!(Dates::chinese(input).is_empty(), "{input}");
        }
        assert!(!Dates::chinese("后天开课，讨论后天习得的技能。").matches("Tomorrow."));
        for input in ["可以后天见。", "後天天氣怎樣？", "这场雨后天会停。"] {
            assert!(Dates::chinese(input).matches("The day after tomorrow."));
            assert!(!Dates::chinese(input).matches("Tomorrow."));
        }
    }

    #[test]
    fn durations_leave_the_actual_date_intact() {
        for (source, right) in [
            (
                "后天开会，为期两天。",
                "We meet the day after tomorrow for two days.",
            ),
            (
                "後天開始，為期三天。",
                "We start in two days for three days.",
            ),
            (
                "后天发货，账期12天。",
                "We ship in two days with 12-day payment terms.",
            ),
            (
                "后天发货，十二天后付款。",
                "Ship the day after tomorrow and pay 12 days later.",
            ),
        ] {
            let dates = Dates::chinese(source);
            assert!(dates.matches(right), "{source}");
            assert!(!dates.matches("Tomorrow."), "{source}");
        }
    }

    #[test]
    fn relative_reschedules_follow_the_prepositions_in_both_orders() {
        for (source, a, b) in [
            (
                "请把会议从明天改到后天。",
                "tomorrow",
                "the day after tomorrow",
            ),
            (
                "從後天上午改至明天下午。",
                "the day after tomorrow",
                "tomorrow",
            ),
            ("从昨天改为前天。", "yesterday", "the day before yesterday"),
            ("从今天改到明天。", "today", "tomorrow"),
            (
                "从后天改到大后天。",
                "the day after tomorrow",
                "three days from today",
            ),
        ] {
            let dates = Dates::chinese(source);
            assert!(
                dates
                    .reminder()
                    .contains(&format!("{a} as the original date and {b} as the new date"))
            );
            assert!(
                dates.matches(&format!("Move it from {a} to {b}.")),
                "{source}"
            );
            assert!(
                dates.matches(&format!("Move it to {b} from {a}.")),
                "{source}"
            );
            assert!(
                !dates.matches(&format!("Move it from {b} to {a}.")),
                "{source}"
            );
            assert!(
                !dates.matches(&format!("Move it to {a} from {b}.")),
                "{source}"
            );
            assert!(!dates.matches(&format!("Move it to {b}.")), "{source}");
        }
        let dates = Dates::chinese("从明天改到后天。");
        assert!(dates.matches("I want to move it from tomorrow morning to two days from now."));
        assert!(!dates.matches("Move it from today to the day after tomorrow."));
        for source in [
            "今天寄出。",
            "明天见。",
            "昨天通知，明天出发。",
            "从明天开始改变。",
        ] {
            let dates = Dates::chinese(source);
            assert!(dates.is_empty(), "{source}");
            let mut hints = String::new();
            dates.append_hints(&mut hints);
            assert!(hints.is_empty());
        }
        assert!(
            Dates::chinese("明天见，后天出发。")
                .matches("See you tomorrow. Leave the day after tomorrow.")
        );
    }

    #[test]
    fn mixed_reschedules_require_the_same_origin_and_destination() {
        for source in ["从周五改到后天。", "請從禮拜五改至後天。"] {
            let dates = Dates::chinese(source);
            assert!(dates.reminder().contains(
                "Friday as the original date and the day after tomorrow as the new date"
            ));
            assert!(dates.matches("Move it from Friday to the day after tomorrow."));
            assert!(dates.matches("Move it to the day after tomorrow from Friday."));
            assert!(dates.matches("Two days from now works better than Friday."));
            assert!(!dates.matches("Move it from the day after tomorrow to Friday."));
            assert!(!dates.matches("Move it to Friday from the day after tomorrow."));
        }
        let dates = Dates::chinese("从大后天改到下周二。");
        assert!(
            dates
                .reminder()
                .contains("three days from today as the original date and Tuesday as the new date")
        );
        assert!(dates.matches("Move it from three days from now to next Tuesday."));
        assert!(!dates.matches("Move it from Tuesday to three days from now."));
        let dates = Dates::chinese("周二休息，后天开工。");
        assert!(dates.matches("We start the day after tomorrow and take Tuesday off."));
    }
}
