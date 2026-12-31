//! Distinguish a single earliest arrival from a deadline. An incoming
//! invitation may specify a completely different time from the writer's.
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq)]
enum Direction {
    Earliest,
    Latest,
}

#[derive(Clone, Copy, PartialEq)]
enum MentionBound {
    Neutral,
    Earliest,
    Latest,
    Conflict,
}

#[derive(Clone, Copy)]
struct Clock {
    hours: u32,
    minute: u8,
}

impl Clock {
    fn compatible(self, other: Self) -> bool {
        self.minute == other.minute && self.hours & other.hours != 0
    }

    fn hour_mask(hour: u32, period: Option<&str>) -> Option<Self> {
        if hour > 23 {
            return None;
        }
        let hour = match period {
            Some("凌晨" | "早上" | "上午") => {
                if hour > 12 {
                    return None;
                }
                0x1 << if hour == 12 { 0 } else { hour }
            }
            Some("下午") => {
                if hour > 12 {
                    return None;
                }
                0x1 << if hour < 12 { hour + 12 } else { 12 }
            }
            Some("晚上" | "夜里" | "夜裡") => {
                if hour > 12 {
                    return None;
                }
                0x1 << if hour == 0 || hour == 12 {
                    0
                } else {
                    hour + 12
                }
            }
            Some("午夜" | "半夜") => {
                if hour > 12 {
                    return None;
                }
                0x1 << if hour == 12 { 0 } else { hour }
            }
            Some("中午") => {
                let resolved = if hour == 12 {
                    12
                } else if (1..=5).contains(&hour) {
                    hour + 12
                } else {
                    hour
                };
                0x1 << resolved
            }
            Some(_) => return None,
            None if hour == 0 => 0x1,
            None if hour == 12 => 0x1 | (0x1 << 12),
            None if hour < 12 => (0x1 << hour) | (0x1 << (hour + 12)),
            None => 0x1 << hour,
        };
        Some(Self {
            hours: hour,
            minute: 0,
        })
    }

    fn with_minute(mut self, minute: u8) -> Option<Self> {
        if minute < 60 {
            self.minute = minute;
            Some(self)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Limit {
    direction: Direction,
    clock: Clock,
}

fn number(text: &str) -> Option<u32> {
    let text = text.trim();
    if let Ok(value) = text.parse() {
        return Some(value);
    }
    fn digit(c: char) -> Option<u32> {
        Some(match c {
            '零' | '〇' => 0,
            '一' => 1,
            '二' | '两' | '兩' => 2,
            '三' => 3,
            '四' => 4,
            '五' => 5,
            '六' => 6,
            '七' => 7,
            '八' => 8,
            '九' => 9,
            _ => return None,
        })
    }
    if let Some((tens, ones)) = text.split_once('十') {
        if ones.contains('十') || text.chars().count() > 3 {
            return None;
        }
        let tens = if tens.is_empty() {
            1
        } else {
            let mut chars = tens.chars();
            let value = digit(chars.next()?)?;
            if chars.next().is_some() {
                return None;
            }
            value
        };
        let ones = if ones.is_empty() {
            0
        } else {
            let mut chars = ones.chars();
            let value = digit(chars.next()?)?;
            if chars.next().is_some() {
                return None;
            }
            value
        };
        return (tens > 0 && ones < 10).then_some(tens * 10 + ones);
    }
    let mut chars = text.chars();
    let first = digit(chars.next()?)?;
    match chars.next() {
        None => Some(first),
        Some('零' | '〇') => {
            let ones = digit(chars.next()?)?;
            chars.next().is_none().then_some(first * 10 + ones)
        }
        Some(next) if first == 0 => {
            let ones = digit(next)?;
            chars.next().is_none().then_some(ones)
        }
        Some(_) => None,
    }
}

fn english_hour(text: &str) -> Option<u32> {
    let text = text.to_ascii_lowercase().replace('-', " ");
    match text.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["zero"] => Some(0),
        ["one"] => Some(1),
        ["two"] => Some(2),
        ["three"] => Some(3),
        ["four"] => Some(4),
        ["five"] => Some(5),
        ["six"] => Some(6),
        ["seven"] => Some(7),
        ["eight"] => Some(8),
        ["nine"] => Some(9),
        ["ten"] => Some(10),
        ["eleven"] => Some(11),
        ["twelve"] => Some(12),
        ["thirteen"] => Some(13),
        ["fourteen"] => Some(14),
        ["fifteen"] => Some(15),
        ["sixteen"] => Some(16),
        ["seventeen"] => Some(17),
        ["eighteen"] => Some(18),
        ["nineteen"] => Some(19),
        ["twenty"] => Some(20),
        ["twenty", "one"] => Some(21),
        ["twenty", "two"] => Some(22),
        ["twenty", "three"] => Some(23),
        _ => None,
    }
}

fn english_minute(text: &str) -> Option<u8> {
    fn small(word: &str) -> Option<u8> {
        Some(match word {
            "one" => 1,
            "two" => 2,
            "three" => 3,
            "four" => 4,
            "five" => 5,
            "six" => 6,
            "seven" => 7,
            "eight" => 8,
            "nine" => 9,
            "ten" => 10,
            "eleven" => 11,
            "twelve" => 12,
            "thirteen" => 13,
            "fourteen" => 14,
            "fifteen" => 15,
            "sixteen" => 16,
            "seventeen" => 17,
            "eighteen" => 18,
            "nineteen" => 19,
            _ => return None,
        })
    }
    fn tens(word: &str) -> Option<u8> {
        Some(match word {
            "twenty" => 20,
            "thirty" => 30,
            "forty" => 40,
            "fifty" => 50,
            _ => return None,
        })
    }
    let text = text.to_ascii_lowercase().replace('-', " ");
    let words: Vec<_> = text.split_whitespace().collect();
    let value = match words.as_slice() {
        [word] => small(word).or_else(|| tens(word))?,
        [prefix, word] if matches!(*prefix, "oh" | "o" | "zero") => {
            let ones = small(word)?;
            (ones < 10).then_some(ones)?
        }
        [left, right] => {
            let ones = small(right)?;
            if ones >= 10 {
                return None;
            }
            tens(left)? + ones
        }
        _ => return None,
    };
    (1..60).contains(&value).then_some(value)
}

fn minute_before(text: &str, suffixes: &[&str]) -> Option<u8> {
    let text = text.trim().to_ascii_lowercase().replace('-', " ");
    let text = suffixes
        .iter()
        .find_map(|suffix| text.strip_suffix(suffix).map(str::trim))?;
    let text = text
        .strip_suffix("minutes")
        .or_else(|| text.strip_suffix("minute"))
        .unwrap_or(text)
        .trim();
    text.parse::<u8>()
        .ok()
        .filter(|minute| (1..60).contains(minute))
        .or_else(|| english_minute(text))
}

fn fractional_tail(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(chars.next(), Some('.' | ',' | '/'))
        && chars.next().is_some_and(|c| c.is_ascii_digit())
}

#[derive(Clone, Copy, PartialEq)]
enum LocalBound {
    Earliest,
    Latest,
    Until,
    Neutral,
    Reject,
}

fn local_bound(marker: &str) -> LocalBound {
    match marker {
        "no earlier than" | "no sooner than" | "starting at" | "starting from" | "beginning at"
        | "beginning from" | "no less than" | "at or after" | "on or after" | "only after"
        | "just after" | "right after" | "as early as" | "from" | "after" | "later than"
        | "past" | "beyond" => LocalBound::Earliest,
        "no later than" | "at or before" | "on or before" | "by or before" | "before or at"
        | "before or on" | "before or by" | "as late as" | "up to" | "prior to" | "ahead of"
        | "no more than" | "not more than" | "at most" | "before" | "by" | "earlier than"
        | "sooner than" => LocalBound::Latest,
        "until" | "till" => LocalBound::Until,
        _ => LocalBound::Neutral,
    }
}

static QUALIFIER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:\s+(?:about|around|near|right|just|approximately|roughly|circa|nearly|almost|exactly|precisely|some))+$",
    )
    .unwrap()
});

static MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:^|[^a-z])(?<marker>",
        r"starting\s+(?:at|from)|beginning\s+(?:at|from)|",
        r"at\s+or\s+after|on\s+or\s+after|at\s+or\s+before|on\s+or\s+before|by\s+or\s+before|",
        r"before\s+or\s+(?:at|on|by)|",
        r"no\s+(?:earlier|sooner|later|less)\s+than|no\s+more\s+than|",
        r"not\s+more\s+than|at\s+most|",
        r"(?:only|just|right)\s+after|",
        r"as\s+(?:early|late)\s+as|",
        r"up\s+to|prior\s+to|ahead\s+of|",
        r"earlier\s+than|later\s+than|sooner\s+than|",
        r"from|after|before|until|till|by|at|on|around|about|approximately|roughly|circa|near|past|beyond",
        r")\s*$"
    ))
    .unwrap()
});

static NEGATOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:\b(?:not|never|no|none|nothing|nobody|nowhere|neither|cannot|unable|",
        r"incapable|impossible|without|nor|",
        r"fail(?:s|ed)?\s+to|refus(?:e|es|ed)\s+to)\b|\b\w+n['’]t\b)"
    ))
    .unwrap()
});

static DEADLINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:",
        r"\b(?:the\s+)?(?:deadline|due\s+date|cut[-\s]?off(?:\s+time)?|closing\s+time)",
        r"(?:\s+(?:is|are|was|were|be|been|has|have|had|set|moved|changed|pushed|",
        r"extended|scheduled|due|at|on|of|for|to|by|approximately|about|around|roughly|",
        r"circa|nearly|almost|right|just|exactly|precisely|some|near))*\s*$",
        r"|",
        r"\b(?:before|by)\s+(?:the\s+)?(?:deadline|due\s+date|cut[-\s]?off(?:\s+time)?)(?:\s+(?:of|at))?",
        r"|",
        r"\b(?:is|are|was|were|be)\s+(?:due\s+(?:at|by)|scheduled\s+(?:at|for))\s*$",
        r")\s*$"
    ))
    .unwrap()
});

fn next_words(text: &str, limit: usize) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .filter(|word| !word.is_empty())
        .take(limit)
        .map(str::to_ascii_lowercase)
        .collect()
}

fn preceded_by_negation(text: &str) -> bool {
    let Some(word) = text
        .split(|c: char| !(c.is_ascii_alphabetic() || c == '\'' || c == '’'))
        .rfind(|word| !word.is_empty())
    else {
        return false;
    };
    let word = word.to_ascii_lowercase();
    matches!(
        word.as_str(),
        "not"
            | "never"
            | "no"
            | "none"
            | "nothing"
            | "nobody"
            | "nowhere"
            | "neither"
            | "cannot"
            | "unable"
            | "incapable"
            | "impossible"
            | "without"
            | "nor"
    ) || word.ends_with("n't")
        || word.ends_with("n’t")
}

fn negated_before(text: &str) -> bool {
    static NEW_CLAUSE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:but|yet|so)\s+",
            r"(?:i|we|you|they|he|she|it|there|",
            r"will|would|can|could|should|may|must|do|does|is|are|was|were)\b",
            r"|\b(?:if|whether)\b",
            r"|\b(?:until|till)\b"
        ))
        .unwrap()
    });
    NEGATOR.captures_iter(text).any(|capture| {
        let negator = capture.get(0).unwrap();
        let word = negator.as_str().to_ascii_lowercase();
        let tail = &text[negator.end()..];
        let tail_words = next_words(tail, 4);
        let next = tail_words.first().map(String::as_str).unwrap_or("");
        let negated_aux = word == "not"
            || word == "never"
            || word == "no"
            || word.ends_with("n't")
            || word.ends_with("n’t");
        static UNCERTAINTY: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?i)^(?:",
                r"(?:be\s+)?(?:(?:100\s*(?:%|percent|per\s*cent)|completely|entirely|fully|really|quite|so|too|absolutely|necessarily|at\s+all)\s+)*",
                r"(?:sure|certain|confident|convinced)\b",
                r"|(?:say|tell)\b[^,.!?;]{0,20}\bfor\s+(?:sure|certain|a\s+certainty)\b",
                r"|(?:(?:really|honestly|actually|personally|seriously|fully|necessarily)\s+)*",
                r"(?:know|think|believe|expect|suppose|guess|guarantee|promise)\b",
                r"(?:\s+that)?\s+(?:i|we|you|he|she|they|it|this|that|there)\b",
                r"|(?:(?:really|honestly|actually|personally|seriously|fully|necessarily)\s+)*",
                r"feel\b(?:\s+like)?\s+(?:i|we|you|he|she|they|it|this|that|there)\b",
                r")"
            ))
            .unwrap()
        });
        if NEW_CLAUSE.is_match(tail) {
            return false;
        }
        if negated_aux && UNCERTAINTY.is_match(tail.trim_start())
        {
            return false;
        }
        if negated_aux
            && matches!(
                next,
                "mind"
                    | "minds"
                    | "object"
                    | "objects"
                    | "objection"
                    | "objections"
                    | "doubt"
                    | "doubts"
            )
        {
            return false;
        }
        if negated_aux && next == "a" && tail_words.get(1).map(String::as_str) == Some("problem")
        {
            return false;
        }
        if (negated_aux || matches!(word.as_str(), "nothing" | "none" | "nobody"))
            && matches!(
                next,
                "preventing"
                    | "prevent"
                    | "prevents"
                    | "stopping"
                    | "stop"
                    | "stops"
                    | "blocking"
                    | "block"
                    | "blocks"
            )
        {
            return false;
        }
        if word == "no"
            && next == "reason"
            && tail_words
                .windows(2)
                .any(|pair| pair[0] == "not" && pair[1] == "to")
        {
            return false;
        }
        if negated_aux
            && next == "to"
            && tail_words.get(1).map(String::as_str) == Some("be")
            && tail_words.get(2).map(String::as_str) == Some("late")
        {
            return false;
        }
        if negated_aux
            && next == "to"
            && text[..negator.start()]
                .split(|c: char| !(c.is_ascii_alphabetic() || c == '\'' || c == '’'))
                .rfind(|part| !part.is_empty())
                .is_some_and(|part| part.eq_ignore_ascii_case("reason"))
        {
            return false;
        }
        if word == "without" && matches!(next, "fail" | "failing") {
            return false;
        }
        if word == "without"
            && (matches!(next, "question" | "doubt")
                || (next == "a" && tail_words.get(1).map(String::as_str) == Some("doubt")))
        {
            return false;
        }
        if word == "without"
            && tail_words
                .iter()
                .find(|w| {
                    !matches!(
                        w.as_str(),
                        "any"
                            | "further"
                            | "undue"
                            | "unnecessary"
                            | "additional"
                            | "extra"
                            | "more"
                            | "much"
                            | "serious"
                            | "being"
                    )
                })
                .is_some_and(|w| {
                    matches!(
                        w.as_str(),
                        "delay"
                            | "delaying"
                            | "fail"
                            | "failing"
                            | "exception"
                            | "exceptions"
                            | "hesitation"
                            | "hesitating"
                            | "late"
                    )
                })
        {
            return false;
        }
        if word == "no"
            && tail_words
                .iter()
                .find(|w| {
                    !matches!(
                        w.as_str(),
                        "any"
                            | "further"
                            | "undue"
                            | "unnecessary"
                            | "additional"
                            | "extra"
                            | "more"
                            | "much"
                            | "serious"
                    )
                })
                .is_some_and(|w| {
                    matches!(
                        w.as_str(),
                        "delay" | "delaying" | "exception" | "exceptions" | "hesitation"
                    )
                })
        {
            return false;
        }
        if (word == "not" || word.ends_with("n't") || word.ends_with("n’t"))
            && matches!(next, "delay" | "delaying" | "wait" | "waiting" | "hold")
        {
            return false;
        }
        if negated_aux
            && matches!(
                next,
                "forget" | "forgetting" | "fail" | "hesitate" | "hesitating"
            )
        {
            return false;
        }
        if negated_aux
            && next == "help"
            && matches!(
                tail_words.get(1).map(String::as_str),
                Some("but" | "thinking" | "wondering")
            )
        {
            return false;
        }
        if word.starts_with("fail") && preceded_by_negation(&text[..negator.start()]) {
            return false;
        }
        if word == "no"
            && matches!(
                next,
                "problem"
                    | "doubt"
                    | "question"
                    | "issue"
                    | "worry"
                    | "worries"
                    | "need"
                    | "guarantee"
            )
        {
            return false;
        }
        if word == "not" && matches!(next, "only" | "just") {
            return false;
        }
        true
    })
}

fn prefix_local(before: &str) -> Option<LocalBound> {
    let trimmed = before.trim_end();
    let core = QUALIFIER.replace(trimmed, "");
    if DEADLINE.is_match(trimmed) || DEADLINE.is_match(&core) {
        return Some(LocalBound::Latest);
    }
    let had_qualifier = core.len() != trimmed.len();
    if let Some(cap) = MARKER.captures(&core)
        && let Some(marker) = cap.name("marker")
    {
        let raw = marker
            .as_str()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let mut local = local_bound(&raw);
        if had_qualifier && local == LocalBound::Earliest {
            return Some(LocalBound::Reject);
        }
        if matches!(raw.as_str(), "until" | "till") {
            static WAIT_UNTIL: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(
                    r"(?i)\b(?:do(?:es)?\s+not|don['’]t|won['’]t|wouldn['’]t|never)\s+wait\s*$",
                )
                .unwrap()
            });
            if WAIT_UNTIL.is_match(&core[..marker.start()]) {
                return Some(LocalBound::Latest);
            }
        }
        if raw == "as early as" {
            return Some(LocalBound::Earliest);
        }
        if !raw.starts_with("no ") && negated_before(&core[..marker.start()]) {
            local = match local {
                LocalBound::Earliest => LocalBound::Latest,
                LocalBound::Latest => LocalBound::Earliest,
                LocalBound::Until => LocalBound::Earliest,
                LocalBound::Neutral => LocalBound::Neutral,
                LocalBound::Reject => LocalBound::Reject,
            };
        }
        return Some(local);
    }
    had_qualifier.then_some(LocalBound::Neutral)
}

fn suffix_direction(after: &str) -> Option<Direction> {
    static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^\s*(?:",
            r"(?<early>or\s+(?:a\s+)?(?:(?:little|bit|touch)\s+)?(?:later|after)|onwards?|and\s+(?:later|after)|",
            r"at\s+(?:the\s+)?(?:(?:very|absolute)\s+){0,2}(?:earliest|soonest))\b",
            r"|",
            r"(?<latest>or\s+(?:a\s+)?(?:(?:little|bit|touch)\s+)?(?:earlier|sooner|before)|and\s+(?:earlier|sooner|before)|",
            r"at\s+(?:the\s+)?(?:(?:very|absolute)\s+){0,2}latest)\b",
            r")"
        ))
        .unwrap()
    });
    let cap = SUFFIX.captures(after)?;
    if cap.name("early").is_some() {
        Some(Direction::Earliest)
    } else if cap.name("latest").is_some() {
        Some(Direction::Latest)
    } else {
        None
    }
}

fn clause_before(text: &str) -> &str {
    let mut part = text
        .rsplit(['.', '!', '?', ';', '\n', '。', '！', '？', '；'])
        .next()
        .unwrap_or(text);
    while let Some(index) = part.rfind([',', '，', ':', '：']) {
        let delimiter = part[index..].chars().next().unwrap();
        let right = &part[index + delimiter.len_utf8()..];
        let cleaned = right
            .trim()
            .trim_matches(|c: char| matches!(c, ',' | '，' | ':' | '：'));
        let qualifier_only = cleaned.is_empty()
            || cleaned.split_whitespace().all(|word| {
                matches!(
                    word.to_ascii_lowercase().as_str(),
                    "about"
                        | "around"
                        | "near"
                        | "right"
                        | "just"
                        | "approximately"
                        | "roughly"
                        | "circa"
                        | "nearly"
                        | "almost"
                        | "exactly"
                        | "precisely"
                        | "some"
                        | "at"
                        | "on"
                )
            });
        if !qualifier_only {
            break;
        }
        part = &part[..index];
    }
    part
}

static UNITS: &[&str] = &[
    "percent",
    "percentage",
    "point",
    "points",
    "dollar",
    "dollars",
    "euro",
    "euros",
    "pound",
    "pounds",
    "yuan",
    "unit",
    "units",
    "item",
    "items",
    "people",
    "person",
    "persons",
    "hour",
    "hours",
    "day",
    "days",
    "minute",
    "minutes",
    "week",
    "weeks",
    "month",
    "months",
    "year",
    "years",
    "copy",
    "copies",
    "file",
    "files",
    "box",
    "boxes",
    "mile",
    "miles",
    "kilometer",
    "kilometers",
    "km",
    "kilogram",
    "kilograms",
    "kg",
    "gram",
    "grams",
    "degree",
    "degrees",
    "cent",
    "cents",
    "hundred",
    "hundreds",
    "thousand",
    "thousands",
    "million",
    "millions",
    "billion",
    "billions",
    "dozen",
    "dozens",
    "time",
    "times",
    "fold",
    "glance",
    "another",
    "of",
];

static QUANTITY_VERBS: &[&str] = &[
    "rise",
    "rising",
    "rose",
    "risen",
    "increase",
    "increasing",
    "increased",
    "increases",
    "decrease",
    "decreasing",
    "decreased",
    "decreases",
    "grow",
    "growing",
    "grew",
    "grown",
    "growth",
    "drop",
    "dropping",
    "dropped",
    "drops",
    "fall",
    "falling",
    "fell",
    "fallen",
    "falls",
    "reduce",
    "reduced",
    "reduces",
    "cut",
    "cutting",
    "raise",
    "raising",
    "raised",
    "improve",
    "improving",
    "improved",
    "higher",
    "lower",
    "more",
    "less",
    "larger",
    "smaller",
    "longer",
    "shorter",
    "earlier",
    "later",
    "older",
    "younger",
    "faster",
    "slower",
    "ahead",
    "behind",
    "differ",
    "differed",
    "difference",
    "under",
    "exceed",
    "exceeded",
    "outnumber",
    "outnumbered",
    "surge",
    "surging",
    "surged",
    "jump",
    "jumping",
    "jumped",
    "climb",
    "climbing",
    "climbed",
    "decline",
    "declining",
    "declined",
    "shrink",
    "shrinking",
    "shrank",
    "shrunk",
    "win",
    "won",
    "lose",
    "lost",
    "lead",
    "led",
    "leading",
    "trailing",
    "trail",
    "trailed",
    "multiply",
    "multiplying",
    "multiplied",
    "multiplies",
    "divide",
    "dividing",
    "divided",
    "divides",
    "add",
    "adding",
    "added",
    "adds",
    "subtract",
    "subtracting",
    "subtracted",
    "subtracts",
    "change",
    "changing",
    "changed",
    "changes",
    "double",
    "doubling",
    "doubled",
    "triple",
    "tripling",
    "tripled",
    "halve",
    "halving",
    "halved",
];

fn next_word(text: &str) -> String {
    text.trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .flat_map(char::to_lowercase)
        .collect()
}

fn range_is_quantity(text: &str) -> bool {
    let trimmed = text.trim_start();
    let rest = if let Some(rest) = trimmed.strip_prefix(['-', '–', '—', '~']) {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("to ") {
        rest
    } else {
        return false;
    };
    let digits = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .count();
    if digits == 0 {
        return false;
    }
    let after = rest[digits..].trim_start();
    after.starts_with('%') || UNITS.contains(&next_word(after).as_str())
}

fn numeric_range_tail(text: &str) -> bool {
    let rest = text.trim_start();
    let rest = if let Some(rest) = rest.strip_prefix("to ") {
        rest
    } else if let Some(rest) = rest.strip_prefix(['-', '–', '—', '~']) {
        rest
    } else {
        return false;
    };
    rest.trim_start()
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
}

fn preceded_by_quantity_verb(text: &str) -> bool {
    let words: Vec<_> = text
        .split(|c: char| !(c.is_ascii_alphabetic() || c == '\'' || c == '’'))
        .filter(|token| !token.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut end = words.len();
    if words.last().is_some_and(|word| word == "by") {
        end -= 1;
    }
    let scan = &words[..end];
    for index in (0..scan.len()).rev().take(12) {
        let word = scan[index].as_str();
        if matches!(word, "and" | "but" | "so" | "then") {
            if index + 1 < scan.len() {
                return false;
            }
            continue;
        }
        if matches!(
            word,
            "i" | "we"
                | "you"
                | "they"
                | "he"
                | "she"
                | "it"
                | "can"
                | "could"
                | "will"
                | "would"
                | "shall"
                | "should"
                | "may"
                | "might"
                | "must"
                | "please"
        ) {
            return false;
        }
        if matches!(word, "up" | "down") {
            let Some(previous) = index.checked_sub(1).and_then(|i| scan.get(i)) else {
                return false;
            };
            let previous = previous.as_str();
            return matches!(
                previous,
                "is" | "are" | "was" | "were" | "been" | "go" | "goes" | "going" | "went" | "gone"
            ) || QUANTITY_VERBS.contains(&previous);
        }
        if QUANTITY_VERBS.contains(&word) {
            return true;
        }
        if word.len() > 3 && word.ends_with("ly") {
            continue;
        }
        if matches!(word, "much" | "far" | "lot") {
            continue;
        }
    }
    false
}

impl Limit {
    pub(super) fn chinese(source: &str) -> Option<Self> {
        if !source.contains('最') {
            return None;
        }
        static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?:(?:凌晨|早上|上午|中午|下午|晚上|夜里|夜裡|午夜|半夜)\s*)?",
                r"(?:",
                r"(?<hour>[0-9]{1,2}|[零〇一二三四五六七八九十两兩]{1,3})\s*[点點]",
                r"(?:(?<half>半)|(?:过\s*)?(?<quarter>[一三]刻)|",
                r"差\s*(?:(?<beforequarter>[一三]刻)|(?<beforeminute>[0-9]{1,2}|[零〇一二三四五六七八九十两兩]{1,3})\s*分?)|",
                r"(?:过\s*)?(?<minute>[0-9]{1,2}|[零〇一二三四五六七八九十两兩]{1,3})\s*分?)?",
                r"|",
                r"(?<hour24>[01]?[0-9]|2[0-3])\s*[:：]\s*(?<minute24>[0-5][0-9])",
                r"|",
                r"(?<noonword>中午|正午)",
                r"|",
                r"(?<midnightword>午夜|半夜)",
                r")"
            ))
            .unwrap()
        });
        static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(最早|最迟|最遲|最晚)\s*",
                r"(?:(?:在|到)?\s*(?:今天|明天|后天|後天|大后天|大後天|今晚|今早|明早|明晚|",
                r"(?:本|这|這|下|上)?(?:周|週|星期|礼拜|禮拜)[一二三四五六日天]|",
                r"[0-9]{1,2}\s*月\s*[0-9]{1,2}\s*[日号號]?))?\s*",
                r"(?:在|到)?\s*(?:上午|下午|早上|晚上|中午|凌晨)?\s*$"
            ))
            .unwrap()
        });
        static MEASURE_NOUN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"^(?:意见|意見|建议|建議|要求|问题|問題|理由|想法|办法|辦法|方法|",
                r"原则|原則|内容|內容|说明|說明|区别|區別|不同|优势|優勢|好处|好處|",
                r"坏处|壞處|风险|風險|变化|變化|补充|補充|信息|数据|數據|事实|事實|",
                r"结论|結論|看法|观点|觀點|疑问|疑問|任务|任務|事项|事項|措施|规定|規定|",
                r"条件|條件|作用|意义|意義|影响|影響|特点|特點|差别|差別|注意事项|注意事項)"
            ))
            .unwrap()
        });
        static PREDICATE_CUE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:就|才|会|會|能|可|将|將|要|需|需要|应|應|必须|必須|得|便|即)").unwrap()
        });
        static TOPIC_NOUN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:问题|問題|数据|數據|信息|内容|內容|任务|任務|事项|事項)").unwrap()
        });
        static MEASURED_RESULT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:已经|已經|已|都|全部|均|被|了|过|過|记录|記錄|采纳|採納)").unwrap()
        });
        let mut bounded_clocks = 0usize;
        let mut limit = None;
        for clock in CLOCK.captures_iter(source) {
            let time = clock.get(0).unwrap();
            let after = source[time.end()..].trim_start();
            if clock.name("hour").is_some() {
                // 点 also counts suggestions and other nouns. Keep those
                // quantity readings out while accepting ordinary verbs and
                // schedule qualifiers after a clock time.
                let bare_hour = clock.name("half").is_none()
                    && clock.name("quarter").is_none()
                    && clock.name("beforequarter").is_none()
                    && clock.name("beforeminute").is_none()
                    && clock.name("minute").is_none();
                if after.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                    continue;
                }
                if bare_hour && let Some(noun) = MEASURE_NOUN.find(after).filter(|m| m.start() == 0)
                {
                    let rest = after[noun.end()..]
                        .trim_start_matches([' ', '\t', '，', ',', '。', '；', ';']);
                    let time_predicate = PREDICATE_CUE.is_match(rest)
                        || (TOPIC_NOUN.is_match(after) && !MEASURED_RESULT.is_match(rest));
                    if !time_predicate {
                        continue;
                    }
                }
            }
            let Some(prefix) = PREFIX.captures(&source[..time.start()]) else {
                if after.starts_with("前")
                    || after.starts_with("之前")
                    || after.starts_with("以前")
                    || after.starts_with("后")
                    || after.starts_with("之后")
                    || after.starts_with("之後")
                    || after.starts_with("以后")
                    || after.starts_with("以後")
                {
                    return None;
                }
                continue;
            };
            bounded_clocks += 1;
            if bounded_clocks > 1 {
                return None;
            }
            let direction = match &prefix[1] {
                "最早" => Direction::Earliest,
                _ => Direction::Latest,
            };
            if matches!(direction, Direction::Earliest)
                && ((after.starts_with('前')
                    && !after.starts_with("前后")
                    && !after.starts_with("前後"))
                    || after.starts_with("之前")
                    || after.starts_with("以前"))
            {
                continue;
            }
            let before =
                clock.name("beforequarter").is_some() || clock.name("beforeminute").is_some();
            let minute = if let Some(value) = clock.name("minute24") {
                value.as_str().parse().ok()?
            } else if let Some(value) = clock.name("beforeminute") {
                let subtract = u8::try_from(number(value.as_str())?).ok()?;
                if !(1..60).contains(&subtract) {
                    continue;
                }
                60 - subtract
            } else if clock.name("beforequarter").is_some() {
                if clock
                    .name("beforequarter")
                    .is_some_and(|m| m.as_str() == "一刻")
                {
                    45
                } else {
                    15
                }
            } else if let Some(value) = clock.name("minute") {
                u8::try_from(number(value.as_str())?).ok()?
            } else if clock.name("quarter").is_some_and(|m| m.as_str() == "一刻") {
                15
            } else if clock.name("quarter").is_some() {
                45
            } else if clock.name("half").is_some() {
                30
            } else {
                0
            };
            let period = [
                "凌晨", "早上", "上午", "中午", "下午", "晚上", "夜里", "夜裡", "午夜", "半夜",
            ]
            .into_iter()
            .find(|period| time.as_str().starts_with(period));
            let parsed = if clock.name("noonword").is_some() {
                Clock {
                    hours: 1 << 12,
                    minute: 0,
                }
            } else if clock.name("midnightword").is_some() {
                Clock {
                    hours: 1 << 0,
                    minute: 0,
                }
            } else if let Some(value) = clock.name("hour24") {
                Clock::hour_mask(value.as_str().parse().ok()?, period)?.with_minute(minute)?
            } else {
                let hour = number(clock.name("hour")?.as_str())?;
                let clock = Clock::hour_mask(hour, period)?.with_minute(minute)?;
                if before {
                    let mut hours = 0;
                    for value in 0..24 {
                        if clock.hours & (1 << value) != 0 {
                            hours |= 1 << if value == 0 { 23 } else { value - 1 };
                        }
                    }
                    Clock {
                        hours,
                        minute: clock.minute,
                    }
                } else {
                    clock
                }
            };
            limit = Some(Self {
                direction,
                clock: parsed,
            });
        }
        if bounded_clocks == 1 { limit } else { None }
    }

    pub(super) fn hint(self) -> &'static str {
        match self.direction {
            Direction::Earliest => {
                " Use “no earlier than” for the earliest possible time. Preserve any separate deadlines."
            }
            Direction::Latest => {
                " Preserve the deadline using “no later than” with the clock time."
            }
        }
    }

    pub(super) fn matches(self, output: &str) -> bool {
        macro_rules! hour_word {
            () => {
                r"twenty[-\s]+(?:one|two|three)|twenty|nineteen|eighteen|seventeen|sixteen|fifteen|fourteen|thirteen|twelve|eleven|ten|nine|eight|seven|six|five|four|three|two|one|zero"
            };
        }
        macro_rules! minute_word {
            () => {
                r"(?:fifty[-\s]+(?:one|two|three|four|five|six|seven|eight|nine)|fifty|forty[-\s]+(?:one|two|three|four|five|six|seven|eight|nine)|forty|thirty[-\s]+(?:one|two|three|four|five|six|seven|eight|nine)|thirty|twenty[-\s]+(?:one|two|three|four|five|six|seven|eight|nine)|twenty|nineteen|eighteen|seventeen|sixteen|fifteen|fourteen|thirteen|twelve|eleven|ten|nine|eight|seven|six|five|four|three|two|one)"
            };
        }
        static TIME: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?i)\b(?:",
                r"(?:(?<halfpast>half\s+past)|",
                r"(?<halfidiom>half)|",
                r"(?<quarterpast>(?:a\s+)?quarter\s+(?:past|after))|",
                r"(?<quarterto>(?:a\s+)?quarter\s+(?:to|before|till|til|of))|",
                r"(?<minutepast>(?:\d{1,2}|",
                minute_word!(),
                r")(?:\s+minutes?)?\s+(?:past|after))|",
                r"(?<minuteto>(?:\d{1,2}|",
                minute_word!(),
                r")(?:\s+minutes?)?\s+(?:to|before|till|til|of)))\s+",
                r"(?<idiomhour>[01]?[0-9]|2[0-3]|",
                hour_word!(),
                r")",
                r"|(?<hour>[01]?[0-9]|2[0-3])(?<minute>[:：][0-5][0-9])?",
                r"|(?<hourword>",
                hour_word!(),
                r")(?<wordminute>[:：][0-5][0-9])?(?<spokenminute>[-\s]+(?:(?:oh|o|zero)[-\s]+)?",
                minute_word!(),
                r")?\b",
                r"|(?<noon>noon|midday)\b",
                r"|(?<midnight>midnight)\b",
                r")",
                r"(?<period>\s*(?:",
                r"o['’]clock(?:\s*(?:a\.?m\.?|p\.?m\.?|in\s+the\s+(?:morning|afternoon|evening)|at\s+night|tonight))?",
                r"|a\.?m\.?|p\.?m\.?",
                r"|in\s+the\s+(?:morning|afternoon|evening)",
                r"|at\s+night|tonight|noon|midday|midnight",
                r"))?"
            ))
            .unwrap()
        });
        let clocks: Vec<_> =
            TIME.captures_iter(output)
                .filter_map(|capture| {
                    let time = capture.get(0)?;
                    let (start, end) = (time.start(), time.end());
                    let hour_capture = capture.name("hour");
                    let hourword = capture.name("hourword");
                    let idiomhour = capture.name("idiomhour");
                    let minute_capture = capture
                        .name("minute")
                        .or_else(|| capture.name("wordminute"));
                    let spokenminute = capture.name("spokenminute");
                    let period_capture = capture.name("period");
                    let noon = capture.name("noon").is_some();
                    let midnight = capture.name("midnight").is_some();
                    let halfpast =
                        capture.name("halfpast").is_some() || capture.name("halfidiom").is_some();
                    let quarterpast = capture.name("quarterpast").is_some();
                    let quarterto = capture.name("quarterto").is_some();
                    let minutepast = capture.name("minutepast");
                    let minuteto = capture.name("minuteto");
                    if let Some(hour) = hour_capture {
                        if output[..hour.start()].chars().next_back().is_some_and(|c| {
                            c.is_ascii_digit() || matches!(c, '.' | ',' | ':' | '：')
                        }) {
                            return None;
                        }
                        let after_hour = &output[hour.end()..];
                        let tail = if let Some(minute) = minute_capture {
                            &output[minute.end()..]
                        } else {
                            let lower = after_hour.to_ascii_lowercase();
                            if after_hour.starts_with([':', '：'])
                                || after_hour.starts_with(|c: char| c.is_ascii_digit())
                                || lower.starts_with("st")
                                || lower.starts_with("nd")
                                || lower.starts_with("rd")
                                || lower.starts_with("th")
                                || fractional_tail(after_hour)
                                || (period_capture.is_none()
                                    && after_hour
                                        .chars()
                                        .next()
                                        .is_some_and(|c| c.is_ascii_alphabetic()))
                            {
                                return None;
                            }
                            after_hour
                        };
                        if tail.starts_with([':', '：']) || fractional_tail(tail) {
                            return None;
                        }
                    }
                    if let Some(hourword) = hourword {
                        let after_word = &output[hourword.end()..];
                        if minute_capture.is_none()
                            && spokenminute.is_none()
                            && (after_word.starts_with([':', '：'])
                                || after_word
                                    .chars()
                                    .next()
                                    .is_some_and(|c| c.is_ascii_digit())
                                || fractional_tail(after_word)
                                || after_word.strip_prefix('-').is_some_and(|rest| {
                                    rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                                }))
                        {
                            return None;
                        }
                    }
                    if let Some(idiomhour) = idiomhour {
                        let after_idiom = &output[idiomhour.end()..];
                        if after_idiom.starts_with([':', '：'])
                            || after_idiom
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_ascii_digit())
                            || fractional_tail(after_idiom)
                            || (period_capture.is_none()
                                && after_idiom
                                    .chars()
                                    .next()
                                    .is_some_and(|c| c.is_ascii_alphabetic()))
                        {
                            return None;
                        }
                    }
                    let has_detail = minute_capture.is_some()
                        || spokenminute.is_some()
                        || period_capture.is_some()
                        || noon
                        || midnight
                        || halfpast
                        || quarterpast
                        || quarterto
                        || minutepast.is_some()
                        || minuteto.is_some();
                    let before = clause_before(&output[..start]);
                    let after = &output[end..];
                    let pre_local = prefix_local(before);
                    let suf = suffix_direction(after);
                    if !has_detail && pre_local.is_none() && suf.is_none() {
                        return None;
                    }
                    if !has_detail {
                        let trimmed = after.trim_start();
                        if trimmed.starts_with('%')
                            || UNITS.contains(&next_word(trimmed).as_str())
                            || range_is_quantity(trimmed)
                        {
                            return None;
                        }
                        let core = QUALIFIER.replace(before.trim_end(), "");
                        if let Some(cap) = MARKER.captures(&core)
                            && let Some(marker) = cap.name("marker")
                            && (marker.as_str().eq_ignore_ascii_case("by")
                                || marker.as_str().eq_ignore_ascii_case("from")
                                || core[..marker.start()]
                                    .split_whitespace()
                                    .next_back()
                                    .is_some_and(|word| word.eq_ignore_ascii_case("by")))
                            && preceded_by_quantity_verb(&core[..marker.start()])
                            && (!marker.as_str().eq_ignore_ascii_case("from")
                                || numeric_range_tail(after))
                        {
                            return None;
                        }
                    }
                    let hour: u32 = if let Some(value) = hour_capture {
                        value.as_str().parse().ok()?
                    } else if let Some(value) = hourword {
                        english_hour(value.as_str())?
                    } else if let Some(value) = idiomhour {
                        value
                            .as_str()
                            .parse::<u32>()
                            .ok()
                            .or_else(|| english_hour(value.as_str()))?
                    } else if noon {
                        12
                    } else if midnight {
                        0
                    } else {
                        return None;
                    };
                    let mut hour = hour;
                    let minute: u8 = if halfpast {
                        30
                    } else if quarterpast {
                        15
                    } else if quarterto {
                        hour = if hour == 1 {
                            12
                        } else if hour == 0 {
                            23
                        } else {
                            hour - 1
                        };
                        45
                    } else if let Some(value) = minutepast {
                        minute_before(value.as_str(), &["past", "after"])?
                    } else if let Some(value) = minuteto {
                        let minute =
                            minute_before(value.as_str(), &["to", "before", "till", "til", "of"])?;
                        hour = if hour == 1 {
                            12
                        } else if hour == 0 {
                            23
                        } else {
                            hour - 1
                        };
                        60 - minute
                    } else if let Some(value) = minute_capture {
                        value
                            .as_str()
                            .trim_start_matches([':', '：'])
                            .parse()
                            .ok()?
                    } else if let Some(value) = spokenminute {
                        english_minute(value.as_str())?
                    } else {
                        0
                    };
                    let period_text =
                        period_capture.map(|value| value.as_str().trim().to_ascii_lowercase());
                    let leading_zero_hour = hour_capture.is_some_and(|value| {
                        let text = value.as_str();
                        text.len() == 2 && text.starts_with('0')
                    });
                    let clock = if noon || matches!(period_text.as_deref(), Some("noon" | "midday"))
                    {
                        Clock {
                            hours: 1 << 12,
                            minute,
                        }
                    } else if midnight || matches!(period_text.as_deref(), Some("midnight")) {
                        Clock { hours: 1, minute }
                    } else {
                        let value = period_text.as_deref().unwrap_or("");
                        let evening = value.contains("evening")
                            || value.contains("night")
                            || value.contains("tonight");
                        let morning = value.contains("morning")
                            || value.starts_with("am")
                            || value.starts_with("a.m")
                            || value.contains(" a.m")
                            || value.contains(" am");
                        let afternoon = value.contains("afternoon")
                            || value.starts_with("pm")
                            || value.starts_with("p.m")
                            || value.contains(" p.m")
                            || value.contains(" pm");
                        if period_text.is_none() && leading_zero_hour {
                            Clock {
                                hours: 1 << hour,
                                minute,
                            }
                        } else if evening && hour == 12 {
                            Clock { hours: 1, minute }
                        } else {
                            let period = if evening || afternoon {
                                Some("下午")
                            } else if morning {
                                Some("上午")
                            } else {
                                None
                            };
                            Clock::hour_mask(hour, period)?.with_minute(minute)?
                        }
                    };
                    let pre = match pre_local {
                        Some(LocalBound::Earliest) => Some(Direction::Earliest),
                        Some(LocalBound::Latest) => Some(Direction::Latest),
                        Some(LocalBound::Until) => Some(Direction::Latest),
                        Some(LocalBound::Reject) => return None,
                        _ => None,
                    };
                    let bound = match (pre, suf) {
                        (None, None) => MentionBound::Neutral,
                        (Some(direction), None) | (None, Some(direction)) => match direction {
                            Direction::Earliest => MentionBound::Earliest,
                            Direction::Latest => MentionBound::Latest,
                        },
                        (Some(a), Some(b)) if a == b => match a {
                            Direction::Earliest => MentionBound::Earliest,
                            Direction::Latest => MentionBound::Latest,
                        },
                        (Some(_), Some(_)) => MentionBound::Conflict,
                    };
                    Some((clock, bound))
                })
                .collect();
        if clocks.is_empty() {
            return false;
        }
        let compatible: Vec<_> = clocks
            .iter()
            .filter(|(clock, _)| self.clock.compatible(*clock))
            .map(|(_, bound)| *bound)
            .collect();
        if compatible.is_empty() {
            return false;
        }
        compatible
            .into_iter()
            .all(|bound| match (self.direction, bound) {
                (_, MentionBound::Neutral) => true,
                (_, MentionBound::Conflict) => false,
                (Direction::Earliest, MentionBound::Earliest) => true,
                (Direction::Earliest, MentionBound::Latest) => false,
                (Direction::Latest, MentionBound::Earliest) => false,
                (Direction::Latest, MentionBound::Latest) => true,
            })
    }
}

#[cfg(test)]
mod tests {
    use crate::terminology::Dates;

    #[test]
    fn a_deadline_cannot_replace_an_earliest_arrival() {
        for source in [
            "最早下午两点半能取件。",
            "我最早 14:30 到。得先去接人，能帮我留个位子吗？",
            "他最早在下午兩點半才到。",
        ] {
            let limit = Dates::chinese(source);
            assert!(!limit.is_empty(), "{source}");
            assert!(limit.reminder().contains("no earlier than"));
            for valid in [
                "No earlier than 2:30 pm.",
                "2:30 at the earliest.",
                "At 2:30 p.m. by bus.",
                "I won't be there until 14:30.",
            ] {
                assert!(limit.matches(valid), "{valid}");
            }
            for wrong in [
                "I can get there by 14:30.",
                "By 2:30 p.m. at the earliest.",
                "At 2:30 PM at the latest.",
                "No later than 2:30 PM.",
            ] {
                assert!(!limit.matches(wrong), "{wrong}");
            }
        }
    }

    #[test]
    fn a_deadline_can_coexist_with_a_weekday_or_a_relative_date() {
        let days = Dates::chinese("周四最晚十点到，后天先联系我。");
        assert!(days.matches("Arrive by 10 a.m. on Thursday. Contact me the day after tomorrow."));
        assert!(
            !days.matches("Arrive by 10 a.m. on Wednesday. Contact me the day after tomorrow.")
        );
        assert!(!days.matches(
            "Arrive at 10 AM at the earliest on Thursday. Contact me the day after tomorrow."
        ));
        let deadline = Dates::chinese("请最迟 09：30 签收。");
        assert!(deadline.matches("Please sign by 9:30."));
        assert!(!deadline.matches("Please sign no earlier than 09:30."));
    }

    #[test]
    fn avoid_global_time_constraints_for_multiple_actors_and_unrelated_numbers() {
        for text in [
            "我最早九点能到，你最晚八点走。",
            "最早 10:15 到，16:00 前把材料给我。",
            "他最早提出这三点意见。",
            "最早三点建议已经采纳。",
            "最迟五个工作日，支付比例是 1:2。",
            "最早到的是我。下午三点再电话联系。",
        ] {
            assert!(Dates::chinese(text).is_empty(), "{text}");
        }
        let days = Dates::chinese("最早十点能到。");
        assert!(days.matches("The price went up by 12 percent. I'll arrive at 10 am."));
        assert!(days.matches("I can get there at 10:00. You should leave by 13:00."));
    }

    #[test]
    fn bare_hours_and_repeated_boundaries_still_check_the_direction() {
        let earliest = Dates::chinese("我最早八点能到。");
        assert!(!earliest.matches("I can arrive by 8."));
        assert!(earliest.matches("I can arrive at 8."));
        assert!(!earliest.matches("I can arrive by 8:40. I can arrive by 8:40."));
        assert!(earliest.matches("The fee rose by 8 percent. I can arrive at 8."));

        let latest = Dates::chinese("请最迟八点交。");
        assert!(!latest.matches("Please submit no earlier than 8."));
        assert!(latest.matches("Please submit by 8."));

        let dated = Dates::chinese("最晚明天八点交，最迟周四下午三点前确认。");
        assert!(!dated.reminder().contains("no earlier than"));
        assert!(!dated.reminder().contains("no later than"));
        let tomorrow = Dates::chinese("最晚明天八点交。");
        assert!(!tomorrow.matches("Submit no earlier than 8 tomorrow."));
        let thursday = Dates::chinese("最迟周四下午三点前确认。");
        assert!(!thursday.matches("Confirm no earlier than 3 PM on Thursday."));
        let before = Dates::chinese("最迟八点前交。");
        assert!(before.reminder().contains("no later than"));
        assert!(!before.matches("Submit no earlier than 8."));
        let around = Dates::chinese("最早八点左右到。");
        assert!(around.reminder().contains("no earlier than"));
        assert!(!around.matches("Arrive by 8."));
        let leave = Dates::chinese("最早八点走。");
        assert!(leave.reminder().contains("no earlier than"));
        let midnight = Dates::chinese("最早零点到。");
        assert!(midnight.reminder().contains("no earlier than"));
        assert!(!midnight.matches("Arrive by 0:00."));
    }

    #[test]
    fn common_chinese_time_followers_still_carry_the_limit() {
        for (source, opposite, same) in [
            (
                "最迟八点之前提交。",
                "Submit no earlier than 8.",
                "Submit by 8.",
            ),
            (
                "最晚十点以前到。",
                "Arrive no earlier than 10.",
                "Arrive by 10.",
            ),
            ("最早八点集合。", "Meet by 8.", "Meet no earlier than 8."),
            (
                "最早八点上班。",
                "Start by 8.",
                "Start at 8 at the earliest.",
            ),
            (
                "最迟八点准备。",
                "Be ready no earlier than 8.",
                "Be ready by 8.",
            ),
            (
                "最迟八点提交。",
                "Submit no earlier than 8.",
                "Submit by 8.",
            ),
            (
                "最早八点必须到。",
                "Arrive by 8.",
                "Arrive no earlier than 8.",
            ),
            (
                "最迟八点务必提交。",
                "Submit no earlier than 8.",
                "Submit by 8.",
            ),
            (
                "最早八点下班。",
                "Leave by 8.",
                "Leave at 8 at the earliest.",
            ),
            (
                "最迟九点抵达。",
                "Arrive no earlier than 9.",
                "Arrive by 9.",
            ),
        ] {
            let dates = Dates::chinese(source);
            assert!(!dates.is_empty(), "{source}");
            assert!(!dates.matches(opposite), "{source}: {opposite}");
            assert!(dates.matches(same), "{source}: {same}");
        }
        for source in [
            "最早三点建议已经采纳。",
            "最早三点意见已经记录。",
            "最迟四点要求提交。",
            "最早六点问题已经解决。",
        ] {
            assert!(Dates::chinese(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn repeated_incompatible_clocks_cannot_hide_an_opposite_bound() {
        let earliest = Dates::chinese("最早八点能到。");
        assert!(!earliest.matches("I can arrive by 9. I can arrive by 10."));
        assert!(!earliest.matches("I can arrive no later than 9. I can arrive no later than 10."));
        assert!(!earliest.matches("I can arrive at 9. I can arrive at 10."));

        let latest = Dates::chinese("最迟八点交。");
        assert!(
            !latest.matches("Please submit no earlier than 9. Please submit no earlier than 10.")
        );
        assert!(!latest.matches("Please submit not before 9. Please submit not before 10."));
        assert!(!latest.matches("Please submit at 9. Please submit at 10."));

        let ten = Dates::chinese("最早十点能到。");
        assert!(ten.matches("I can get there at 10:00. You should leave by 13:00."));
        assert!(ten.matches("I can get there no earlier than 10:00. Leave by 13:00."));
    }

    #[test]
    fn decimals_thousands_and_quantity_verbs_are_not_bare_clocks() {
        let earliest = Dates::chinese("最早八点能到。");
        for valid in [
            "The fee rose by 8.5. I can arrive at 8.",
            "The fee rose by 9. I can arrive at 8.",
            "The fee rose by 8. I can arrive at 8.",
            "The fee rose by 8,000. I can arrive at 8.",
            "I can arrive at 8. You can leave by 9.",
            "The fee increased by 8. I can arrive at 8.",
        ] {
            assert!(earliest.matches(valid), "{valid}");
        }
        assert!(!earliest.matches("I can arrive by 8."));
        assert!(!earliest.matches("I can arrive no later than 8."));
    }

    #[test]
    fn english_hours_negated_until_and_positive_after_bounds_are_understood() {
        let earliest = Dates::chinese("最早八点能到。");
        for valid in [
            "I won't arrive until eight.",
            "Please arrive only after eight.",
            "Please arrive starting at eight.",
            "Arrive eight or later.",
            "I can't get there until 8.",
            "I cannot arrive before 8.",
            "The fee rose by eight. I can arrive at eight.",
            "I can arrive at eight.",
            "I can arrive at 8 a.m.",
        ] {
            assert!(earliest.matches(valid), "{valid}");
        }
        for wrong in [
            "I can arrive by eight.",
            "I can arrive before eight.",
            "No later than eight.",
            "Arrive eight or earlier.",
            "Arrive at eight at the latest.",
        ] {
            assert!(!earliest.matches(wrong), "{wrong}");
        }

        let latest = Dates::chinese("最迟八点交。");
        for valid in [
            "Please submit by eight.",
            "Please submit before eight.",
            "Please submit no later than eight.",
            "Submit at eight at the latest.",
            "Submit 8 or earlier.",
        ] {
            assert!(latest.matches(valid), "{valid}");
        }
        for wrong in [
            "I won't submit until eight.",
            "Please submit only after eight.",
            "Please submit starting at eight.",
            "Please submit no earlier than eight.",
            "Please submit not before eight.",
            "Submit eight or later.",
        ] {
            assert!(!latest.matches(wrong), "{wrong}");
        }
    }

    #[test]
    fn noon_midnight_and_conflicting_bounds_are_explicit() {
        let noon = Dates::chinese("最迟中午十二点到。");
        assert!(noon.matches("Arrive by noon."));
        assert!(!noon.matches("Arrive no earlier than noon."));
        let midnight = Dates::chinese("最早零点到。");
        assert!(midnight.matches("Arrive at midnight."));
        assert!(!midnight.matches("Arrive by midnight."));
        assert!(!midnight.matches("Arrive no later than midnight."));
        assert!(!midnight.matches("No later than 0:00."));
    }
    #[test]
    fn english_clock_idioms_qualifiers_and_negation_flip_bounds() {
        let earliest_half = Dates::chinese("最早八点半能到。");
        assert!(!earliest_half.matches("I can arrive by half past eight."));
        assert!(earliest_half.matches("I can arrive no earlier than half past eight."));
        assert!(earliest_half.matches("I can arrive at half past eight."));
        let latest_half = Dates::chinese("最迟八点半交。");
        assert!(!latest_half.matches("Please submit no earlier than half past eight."));
        assert!(latest_half.matches("Please submit by half past eight."));

        let earliest = Dates::chinese("最早八点能到。");
        for wrong in [
            "I can arrive by quarter past eight.",
            "I can arrive earlier than 8.",
            "I can arrive no later than approximately 8.",
            "I can arrive by approximately 8.",
            "I can arrive by roughly 8.",
            "I can arrive up to 8.",
            "I can arrive as late as 8.",
            "I can arrive before or at 8.",
            "I don't arrive after 8.",
        ] {
            assert!(!earliest.matches(wrong), "{wrong}");
        }
        for valid in [
            "I won't arrive by 8.",
            "I am unable to arrive before 8.",
            "I can arrive at 8.",
            "The cost rose by about 8. I can arrive at 8.",
            "The cost rose sharply by 8. I can arrive at 8.",
            "Multiply by 8. I can arrive at 8.",
            "Divide by 8. I can arrive at 8.",
            "The price changed by 8-10 percent. I can arrive at 8.",
        ] {
            assert!(earliest.matches(valid), "{valid}");
        }

        let latest = Dates::chinese("最迟八点交。");
        for wrong in [
            "I won't submit by 8.",
            "I am unable to submit before 8.",
            "I am unable to submit until 8.",
            "Please submit no earlier than approximately 8.",
            "Please submit no earlier than around 8.",
            "Please submit later than 8.",
        ] {
            assert!(!latest.matches(wrong), "{wrong}");
        }
        for valid in [
            "Please submit by 8.",
            "I don't know, but I will submit before 8.",
            "I don't arrive after 8.",
        ] {
            assert!(latest.matches(valid), "{valid}");
        }
    }

    #[test]
    fn chinese_noons_counted_nouns_and_following_predicates_keep_their_time_limit() {
        let problem = Dates::chinese("最迟三点问题就能解决。");
        assert!(
            problem.reminder().contains("no later than"),
            "{}",
            problem.reminder()
        );
        assert!(!problem.matches("The problem can be solved no earlier than 3."));
        assert!(problem.matches("The problem can be solved by 3."));

        let data = Dates::chinese("最早三点数据会更新。");
        assert!(data.reminder().contains("no earlier than"));
        assert!(!data.matches("The data will update by 3."));
        assert!(data.matches("The data will update no earlier than 3."));

        let noon = Dates::chinese("最迟中午到。");
        assert!(noon.reminder().contains("no later than"));
        assert!(!noon.matches("Please arrive no earlier than around noon."));
        assert!(noon.matches("Please arrive by noon."));

        let midnight = Dates::chinese("最早午夜能到。");
        assert!(midnight.reminder().contains("no earlier than"));
        assert!(!midnight.matches("Please arrive by midnight."));
        assert!(midnight.matches("Please arrive at midnight."));

        let suggestion = Dates::chinese("我最早八点到，请先看这三点建议。");
        assert!(suggestion.reminder().contains("no earlier than"));
        assert!(!suggestion.matches("I can arrive by 8."));
        assert!(suggestion.matches("I can arrive no earlier than 8."));
    }

    #[test]
    fn phrasal_verbs_positives_and_deadline_forms_keep_the_exact_bound() {
        let earliest = Dates::chinese("最早八点能到。");
        for wrong in [
            "I will show up by 8.",
            "I can meet up by 8.",
            "I can pick you up by 8.",
            "Please finish up by 8.",
            "I will turn it down by 8.",
            "I can arrive at 8 at the absolute latest.",
            "The deadline is 8.",
            "I can arrive 8 and earlier.",
            "Finish before the deadline of 8.",
        ] {
            assert!(!earliest.matches(wrong), "{wrong}");
        }
        for valid in [
            "I won't arrive by 8.",
            "I am unable to arrive before 8.",
            "Nobody can arrive before 8.",
            "Neither of us can arrive before 8.",
            "Prices are rising by 8. I can arrive at 8.",
            "The gap is growing by 8. I can arrive at 8.",
            "The price rose very sharply by 8. I can arrive at 8.",
            "Multiply each of the numbers by 8. I can arrive at 8.",
            "The price rose by no more than 8. I can arrive at 8.",
        ] {
            assert!(earliest.matches(valid), "{valid}");
        }

        let latest = Dates::chinese("最迟八点交。");
        for wrong in [
            "Please submit at 8 at the very earliest.",
            "Please submit no less than 8.",
        ] {
            assert!(!latest.matches(wrong), "{wrong}");
        }
        for valid in [
            "Please don't forget to submit by 8.",
            "I will not forget to submit by 8.",
            "Please submit without delay by 8.",
            "There is no problem so submit by 8.",
            "Nobody can submit after 8.",
            "None of us can submit after 8.",
        ] {
            assert!(latest.matches(valid), "{valid}");
        }
    }

    #[test]
    fn topic_predicates_after_a_chinese_hour_still_carry_the_limit() {
        for (source, opposite, same) in [
            (
                "最迟三点问题需要解决。",
                "Please finish no earlier than 3.",
                "Please finish by 3.",
            ),
            (
                "最迟三点问题解决。",
                "Please finish no earlier than 3.",
                "Please finish by 3.",
            ),
            (
                "最早三点数据更新。",
                "The data will update by 3.",
                "The data will update no earlier than 3.",
            ),
        ] {
            let limit = Dates::chinese(source);
            assert!(!limit.is_empty(), "{source}");
            assert!(!limit.matches(opposite), "{source}: {opposite}");
            assert!(limit.matches(same), "{source}: {same}");
        }
    }

    #[test]
    fn reviewed_clocks_keep_value_direction_and_natural_scope() {
        let ten_past = Dates::chinese("最迟八点十分交。");
        for valid in [
            "Please submit at ten past eight.",
            "Please submit ten past eight.",
            "Please submit before ten past eight.",
            "Please submit by 8:10.",
            "Please submit by ten minutes past eight.",
        ] {
            assert!(ten_past.matches(valid), "{valid}");
        }
        assert!(!ten_past.matches("Please submit no earlier than ten past eight."));
        assert!(!ten_past.matches("Please submit by twenty past eight."));

        let earliest = Dates::chinese("最早八点四十才能到。");
        let with_lunch = Dates::chinese(
            "我要先把孩子送到学校，最早八点四十才能到补给站。要是还有人愿意负责开场，我可以一直帮忙到中午。",
        );
        assert!(!with_lunch.is_empty());
        assert!(!with_lunch.matches(
            "I need to drop the child off at school, and I can only arrive at the supply station by 8:40 AM at the earliest."
        ));
        assert!(with_lunch.matches(
            "I need to drop the child off at school, and I can only arrive at the supply station no earlier than 8:40 AM."
        ));
        for valid in [
            "I can arrive no earlier than 8:40.",
            "I can arrive at 8:40 at the earliest.",
            "I can arrive no earlier than eight forty.",
            "I can arrive at eight forty.",
        ] {
            assert!(earliest.matches(valid), "{valid}");
        }
        for wrong in [
            "I can arrive no earlier than 9:40.",
            "I can arrive no earlier than 9.",
            "The cutoff is 8:40.",
            "The cutoff time is 8:40 p.m.",
            "Payment is due at 8:40.",
            "I can arrive not more than 8:40.",
            "I can arrive at most 8:40.",
        ] {
            assert!(!earliest.matches(wrong), "{wrong}");
        }
        assert!(
            !Dates::chinese("最早八点能到。").matches("I can arrive no earlier than eight forty.")
        );

        let latest_half = Dates::chinese("最迟十一点半到。");
        assert!(latest_half.matches("Arrive by 11:30."));
        assert!(!latest_half.matches("Arrive by 10:30."));

        let around = Dates::chinese("最早一点前后能到。");
        assert!(!around.is_empty());
        assert!(!around.matches("I can arrive by 1."));
        assert!(around.matches("I can arrive around 1."));

        let latest = Dates::chinese("最迟八点交。");
        for valid in [
            "The price rose from 8 to 10. Please submit by 8.",
            "Please submit without any delay by 8.",
            "Please submit without any extra delay by 8.",
            "Please submit with no delay by 8.",
            "I don't know if I can submit by 8.",
            "I can't fail to submit by 8.",
            "I can't help but think we should submit by 8.",
        ] {
            assert!(latest.matches(valid), "{valid}");
        }
        let eight = Dates::chinese("最早八点能到。");
        assert!(!eight.matches("I need to be up by 8."));
        assert!(eight.matches("Nobody will arrive until after 8."));

        let nine_fifty = Dates::chinese("最迟九点五十交。");
        assert!(nine_fifty.matches("Please submit by ten to ten."));
        assert!(nine_fifty.matches("Please submit by nine fifty."));
        assert!(!nine_fifty.matches("Please submit by ten past nine."));
        assert!(!nine_fifty.matches("Please submit by ten to nine."));

        let leading_zero = Dates::chinese("最迟八点零五交。");
        assert!(leading_zero.matches("Please submit by 8:05."));
        assert!(!leading_zero.matches("Please submit by 7:05."));
        let past_five = Dates::chinese("最迟八点过五分交。");
        assert!(past_five.matches("Please submit by 8:05."));
        assert!(!past_five.matches("Please submit by 8:00."));
    }

    #[test]
    fn reviewed_clock_boundaries_cover_spoken_half_hours_until_and_prompting_phrases() {
        let earliest = Dates::chinese("最早八点能到。");
        for valid in [
            "I can't arrive as early as 8.",
            "I won't arrive as early as 8.",
            "I am unable to arrive as early as 8.",
        ] {
            assert!(earliest.matches(valid), "{valid}");
        }
        assert!(!earliest.matches("I can arrive until 8."));

        let half_nine = Dates::chinese("最早九点半到。");
        assert!(half_nine.matches("I can arrive at half nine."));
        let latest_half_nine = Dates::chinese("最迟九点半交。");
        assert!(latest_half_nine.matches("Please submit by half nine."));

        let latest = Dates::chinese("最迟八点交。");
        for valid in [
            "Please submit without much delay by 8.",
            "Please submit without question by 8.",
            "Please submit without a doubt by 8.",
            "Please submit without any serious delay by 8.",
            "Please submit with no serious delay by 8.",
            "Please submit, without question, by 8.",
        ] {
            assert!(latest.matches(valid), "{valid}");
        }

        let afternoon_spoken = Dates::chinese("最迟下午两点半交。");
        assert!(!afternoon_spoken.matches("Please submit by 02:30."));
        let afternoon_digits = Dates::chinese("最迟下午2:30交。");
        assert!(!afternoon_digits.matches("Please submit by 02:30."));
    }

    #[test]
    fn reviewed_clocks_reject_omission_and_preserve_wait_until_and_night_midnight() {
        let earliest = Dates::chinese("最早八点能到。");
        let latest = Dates::chinese("最迟八点交。");
        assert!(!earliest.matches("I can arrive."));
        assert!(!latest.matches("Please submit."));
        assert!(latest.matches("Please don't wait until 8 to submit."));
        assert!(!earliest.matches("Please don't wait until 8 to arrive."));
        for uncertain in [
            "I'm not sure I can submit by 8.",
            "I'm not 100% sure I can submit by 8.",
            "I'm not really sure I can submit by 8.",
            "I don't think I can submit by 8.",
            "I don't think that I can submit by 8.",
            "I don't really think I can submit by 8.",
            "I am not certain I can submit by 8.",
            "I am not confident I can submit by 8.",
            "I can't say for certain that I can submit by 8.",
            "I don't know that I can submit by 8.",
        ] {
            assert!(latest.matches(uncertain), "{uncertain}");
            assert!(
                !earliest.matches(&uncertain.replace("submit", "arrive")),
                "{uncertain}"
            );
        }
        for vague_deadline in [
            "The deadline is approximately 8.",
            "The deadline is around 8.",
            "The deadline is at about 8.",
            "The due date is roughly 8.",
            "The cutoff is near 8.",
            "The deadline is right around 8.",
            "The deadline is just about 8.",
        ] {
            assert!(!earliest.matches(vague_deadline), "{vague_deadline}");
        }

        let night_midnight = Dates::chinese("最早晚上十二点能到。");
        assert!(night_midnight.matches("I can arrive at midnight."));
        assert!(!night_midnight.matches("I can arrive at noon."));
        let explicit_midnight = Dates::chinese("最早午夜十二点到。");
        assert!(explicit_midnight.matches("I can arrive at 12:00 a.m."));
        assert!(!explicit_midnight.matches("I can arrive at 12:00 noon."));
        let noon = Dates::chinese("最早中午十二点到。");
        assert!(noon.matches("I can arrive at 12:00 p.m."));
        assert!(!noon.matches("I can arrive at 12:00 midnight."));
    }

    #[test]
    fn spoken_quarter_hours_and_nonblocking_negation_keep_the_exact_deadline() {
        let past_quarter = Dates::chinese("最迟八点过一刻交。");
        assert!(past_quarter.matches("Please submit by 8:15."));
        assert!(!past_quarter.matches("Please submit by 8:00."));

        let before_five = Dates::chinese("最迟八点差五分交。");
        assert!(before_five.matches("Please submit by 7:55."));
        assert!(!before_five.matches("Please submit by 8:00."));

        let latest = Dates::chinese("最迟八点交。");
        for valid in [
            "Please don't delay and submit by 8.",
            "Please submit without exception by 8.",
            "Please submit with no exceptions by 8.",
        ] {
            assert!(latest.matches(valid), "{valid}");
        }
    }
}
