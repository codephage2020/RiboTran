//! Preserve meaning when a short segment has lost its surrounding context.
mod clock;
mod dates;
pub mod weekdays;
pub use dates::Dates;

use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;

/// Standalone identifiers, displayed equations and scientific table rows have
/// no prose for a translator. Keep the exact notation, including superscripts.
pub fn is_literal(source: &str) -> bool {
    static CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[A-Za-z_]\w*\.)*[A-Za-z_]\w*\([\w .,=*+-]*\)(?:\s*[+−-]?\s*[a-zA-Z])?$")
            .unwrap()
    });
    static SCIENTIFIC: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d\s*[·×]\s*10[⁺⁻]?[⁰¹²³⁴⁵⁶⁷⁸⁹]+").unwrap());
    static EQUATION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{L}_][\w\p{N}]*(?:\([^=\n]*\))?\s*=\s*\S").unwrap());
    let s = source.trim();
    if CALL.is_match(s) || !s.chars().any(char::is_alphabetic) {
        return true;
    }
    // A standalone link is already usable in every language. Keep the full
    // path, query and fragment intact and out of translation requests.
    if s.contains("://")
        && !s.chars().any(char::is_whitespace)
        && url::Url::parse(s).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
    {
        return true;
    }
    if !s.contains(['=', '·', '×']) {
        return false;
    }
    let words = s
        .split_whitespace()
        .filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() > 2)
        .count();
    words <= 3
        && (EQUATION.is_match(s)
            || (SCIENTIFIC.is_match(s)
                && (words == 0
                    || SCIENTIFIC.find_iter(s).nth(1).is_some()
                    || s.split_whitespace()
                        .filter(|part| part.parse::<f64>().is_ok())
                        .count()
                        >= 2)))
}

static ML_CONTEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:BLEU|(?i:neural networks?|machine translation|sequence transduction|self[- ]attention|attention mechanism|language models?|ImageNet|ResNet|transformer architecture))\b").unwrap()
});

/// Keep a result and its training time together. The on-device model can repeat
/// the duration or attribute it to another experiment in a long abstract.
pub fn research_passages(source: &str) -> Vec<&str> {
    static DURATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b\d+(?:\.\d+)?\s*(?:seconds?|minutes?|hours?|days?|weeks?)\b").unwrap()
    });
    if source.len() < 600 || !ML_CONTEXT.is_match(source) || !DURATION.is_match(source) {
        return vec![source];
    }
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, sentence) in source.split_sentence_bound_indices() {
        if DURATION.is_match(sentence) {
            if start < i {
                parts.push(&source[start..i]);
            }
            parts.push(sentence);
            start = i + sentence.len();
        }
    }
    if start < source.len() {
        parts.push(&source[start..]);
    }
    parts
}

/// Use the source's units. Only correct a ratio if the same number was
/// explicitly given as a BLEU margin and the source contains no such ratio.
pub fn polish_research(source: &str, text: &mut String) {
    if !ML_CONTEXT.is_match(source) {
        return;
    }
    static MARGIN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\bby\s+(?:(?:more than|over|about|nearly)\s+)?(\d+(?:\.\d+)?)\s+BLEU\b")
            .unwrap()
    });
    static RATIO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?-u:\b)(\d+(?:\.\d+)?)\s*(?:BLEU\s*)?倍(?:\s*BLEU)?").unwrap()
    });
    if source.contains("Transformer") || source.contains("transformer") {
        *text = text
            .replace("变压器", "Transformer")
            .replace("变换器", "Transformer");
    }
    if text.contains('倍') && MARGIN.is_match(source) {
        *text = RATIO
            .replace_all(text.as_str(), |m: &regex::Captures<'_>| {
                if MARGIN.captures_iter(source).any(|c| c[1] == m[1])
                    && source.matches(&m[1]).count() == 1
                {
                    format!("{} BLEU 分", &m[1])
                } else {
                    m[0].to_owned()
                }
            })
            .into_owned();
    }
}

static BOARDING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(flight\s+[a-z0-9]{2,3}\s?\d{1,4}[a-z]?)\s*[•·・]\s*(gate\s+[a-z0-9]+)\b")
        .unwrap()
});

/// Different OCR engines use different punctuation for the same divider.
pub fn normalize_ocr(text: &str) -> String {
    BOARDING.replace_all(text, "$1 · $2").into_owned()
}

static RAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:train\s+(?:[a-z]{0,4}\d+|reservation|journey|station|departure)|railway|railroad|rail\s+journey)\b"
    ).unwrap()
});
static OTHER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:airline|airfare|airport|flight|plane|bus|ferry|concert|event|support|parking|lottery|cinema|museum|theater)\b"
    ).unwrap()
});
static TICKET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b((?:your|my|our|their|this|the|a)\s+)(tickets?)\b").unwrap()
});

/// Disambiguate standalone tickets for per-passage engines. Use only
/// nearby context and never send neighboring text along with the request.
pub fn travel_context<'a>(texts: &'a [String], index: usize) -> Cow<'a, str> {
    let Some(current) = texts.get(index) else {
        return Cow::Borrowed("");
    };
    if !TICKET.is_match(current) {
        return Cow::Borrowed(current);
    }
    for text in texts[index.saturating_sub(2)..=index].iter().rev() {
        if OTHER.is_match(text) {
            break;
        }
        if RAIL.is_match(text) {
            return TICKET.replace_all(current, "${1}train $2");
        }
    }
    Cow::Borrowed(current)
}

static RESTRICTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:please\s+)?(?:don't|don’t|do not)\s+(?P<verb>ship|release|deploy|publish|send|merge|start|submit|open|run)\s+(?P<object>[^!?\n;]+?)\s+until\s+(?P<condition>[^.!?\n;]+)(?P<stop>[.!?]|$)"
    ).unwrap()
});
static APPROVAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:signs? off|approves?|approved|approval|authorizes?|authorized|confirms?|confirmed|clears?|passes?|completes?|finished|ready)\b"
    ).unwrap()
});
static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^v?\d+(?:\.\d+)+\b").unwrap());

/// Convert only simple negative imperatives to the equivalent positive
/// prerequisite. Leave embedded quotations and multiple actions alone.
pub fn prerequisite(text: &str) -> Cow<'_, str> {
    let Some(m) = RESTRICTION.captures(text) else {
        return Cow::Borrowed(text);
    };

    let object = &m["object"];
    let condition = &m["condition"];
    if !APPROVAL.is_match(condition)
        || [object, condition].iter().any(|s| {
            s.contains([',', ';'])
                || s.to_ascii_lowercase()
                    .split_whitespace()
                    .any(|w| matches!(w, "and" | "or" | "unless" | "until" | "but"))
        })
        || object.as_bytes().windows(2).any(|s| s == b". ")
    {
        return Cow::Borrowed(text);
    }
    let mut verb = m["verb"].to_ascii_lowercase();
    if verb == "ship" && VERSION.is_match(object) {
        verb = "release".into();
    }
    Cow::Owned(format!(
        "Please {verb} {object} only after {condition}{}{}",
        &m["stop"],
        &text[m.get(0).unwrap().end()..]
    ))
}

static DUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bby\s+(?:\d|(?:monday|tuesday|wednesday|thursday|friday|saturday|sunday|jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|aug(?:ust)?|sep(?:tember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\b)").unwrap()
});
static PAY_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"请在\s*(\d{1,2}\s*月\s*\d{1,2}\s*日)\s*之?前付款").unwrap());

pub fn payment_deadline<'a>(source: &str, translation: &'a str) -> Cow<'a, str> {
    if DUE.is_match(source) && source.to_ascii_lowercase().contains("pay by ") {
        PAY_DATE.replace(translation, "请最迟于 $1 付款")
    } else {
        Cow::Borrowed(translation)
    }
}

static GATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bgate\s+([a-z]?\d{1,3}[a-z]?)\b").unwrap());

static FLIGHT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)\b(?:boarding|airports?|flights?|airlines?|departures?|aircraft|terminal\s+[a-z0-9]+)\b"
).unwrap()
});
static GATE_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bgates?\b").unwrap());
static NOON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:noon|midday)\b").unwrap());
static MIDNIGHT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bmidnight\b").unwrap());
static ZONE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u)\b(?:UTC|GMT|[ECMP][DS]T|CET|CEST|JST|KST)\b").unwrap());
static HEADS_UP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bheads[- ‑–]up\b").unwrap());

// A standalone casual sign-off has no appointment time. Keep this anchored
// so that "See you later this week" retains its time reference.
static FAREWELL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:see|catch)\s+(?:you|ya)\s+(?:again\s+)?(?:soon|later)(?:,\s*[\p{L}'’-]+)?[!.…]*$",
    )
    .unwrap()
});

/// Use the original announcement, even when the first draft got the term wrong.
pub fn airport_gate(source: &str) -> bool {
    GATE_WORD.is_match(source) && FLIGHT.is_match(source)
}

pub fn heads_up(source: &str) -> Option<&str> {
    HEADS_UP.find(source).map(|m| m.as_str())
}

pub fn context_hint(source: &str) -> &'static str {
    if source.contains('⟦') {
        "完整保留所有形如 ⟦0⟧ 的占位符，包括括号和编号。"
    } else if ML_CONTEXT.is_match(source) {
        "这是机器学习论文。保留 Transformer、BLEU 等模型和指标的英文名称。将 sequence transduction 译为序列转换。区分分数差、相对百分比和倍数，BLEU 的分差用 BLEU 分表示。各项数值、单位和公式按原文逐一对应，每个事实只译一次。"
    } else if airport_gate(source) {
        "此处是机场语境，gate 指登机口。保留原文中每个登机口编号、变更的前后顺序和时间。"
    } else if heads_up(source).is_some() {
        static REQUEST: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)\b(?:could|can|would|will)\s+you\s+(?:please\s+)?give\s+me\s+a\s+heads[- ‑–]up\b"
        ).unwrap()
        });
        if REQUEST.is_match(source) {
            "本句中，give me a heads-up 意为「提前提醒我」。保留问号与「你能……吗？」的委婉语气。"
        } else {
            "将 give someone a heads-up 理解为提前提醒某人。忠实保留原句的主语、受词及疑问语气。"
        }
    } else if FAREWELL.is_match(source.trim()) {
        "将日常告别语按照中文习惯表达，例如 See you later 可译作「回头见」。"
    } else if NOON.is_match(source) && !MIDNIGHT.is_match(source) {
        "此处 noon 指中午十二点。用「中午」表达 noon，精确保留时间。"
    } else if MIDNIGHT.is_match(source) && !NOON.is_match(source) {
        "此处 midnight 指午夜零点。用「午夜」表达 midnight，精确保留时间。"
    } else if CLOCK.is_match(source) && ZONE.is_match(source) {
        "原样保留具体时刻和时区缩写，使用 24 小时制。例如 09:05 UTC 仍写作 09:05 UTC。"
    } else {
        ""
    }
}

/// Numeric and written hours both count as clock references in scheduling messages.
pub fn english_hour(source: &str) -> bool {
    static HOUR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:at|by|until|around|from|before|after|past)\s+(?:[1-9]|1[0-2]|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve)\b"
    ).unwrap()
    });
    HOUR.is_match(source)
}

/// Without a time of day in the source, “at nine” must stay ambiguous.
pub fn keep_time_ambiguity<'a>(source: &str, text: &'a str) -> Cow<'a, str> {
    static PERIOD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:[ap]\.?m|morning|noon|midday|afternoon|evening|night|tonight|midnight)\b|\d\s*[ap]\.?m\b"
    ).unwrap()
    });
    static ADDED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?:早上|早晨|清晨|上午|中午|下午|傍晚|晚上|夜里|凌晨)\s*([一二三四五六七八九十零两0-9]{1,3}\s*[时点:：])"
    ).unwrap()
    });
    static ZH_HOUR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^0-9一二三四五六七八九十百])(?:[1-9]|1[0-2]|十[一二]?|[一二三四五六七八九两])\s*点(?:钟|半|[0-9一二三四五六七八九十]+分|[以之]?[前后]|左右|[开始到见出抵走准]|[，。！？、\s]|$)").unwrap()
    });
    static EN_PERIOD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i-u)\b([1-9]|1[0-2])(:[0-5][0-9])?\s*[ap]\.?m\b").unwrap());
    if ZH_HOUR.is_match(source)
        && !PERIOD.is_match(source)
        && !source.contains(['早', '午', '晚', '夜', '晨', '昏'])
    {
        EN_PERIOD.replace_all(text, "$1$2")
    } else if english_hour(source)
        && !PERIOD.is_match(source)
        && !source.contains(['早', '午', '晚', '夜'])
    {
        ADDED.replace_all(text, "$1")
    } else {
        Cow::Borrowed(text)
    }
}

// Compare the ordered identifiers, not substrings (B1 is not B12).
static GATE_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u)\b[a-z]?\d{1,3}[a-z]?\b").unwrap());
static CLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([01]?\d|2[0-3])\s*[:：点时]\s*([0-5]\d)").unwrap());

fn clocks(text: &str) -> Vec<(u8, u8)> {
    CLOCK
        .captures_iter(text)
        .filter_map(|m| Some((m[1].parse().ok()?, m[2].parse().ok()?)))
        .collect()
}

/// A selected word needs its definition, not the surrounding itinerary.
pub fn selected_meaning<'a>(
    source: &str,
    primary: &str,
    selection: &str,
    meaning: &'a str,
) -> &'a str {
    if selection.trim().eq_ignore_ascii_case("gate")
        && (airport_gate(source) || primary.contains("登机口") && GATE.is_match(source))
    {
        "登机口"
    } else {
        meaning
    }
}

/// A gloss of "do not ship" in isolation can lose the release condition.
pub fn release_note(source: &str, primary: &str, phrase: &str) -> Option<&'static str> {
    if !primary.contains("发布")
        || !phrase
            .split_whitespace()
            .any(|w| w.eq_ignore_ascii_case("ship"))
    {
        return None;
    }
    let source = source.trim();
    let m = RESTRICTION.captures(source)?;
    if !m["verb"].eq_ignore_ascii_case("ship")
        || !VERSION.is_match(&m["object"])
        || matches!(prerequisite(source), Cow::Borrowed(_))
    {
        return None;
    }
    Some(if phrase.trim().eq_ignore_ascii_case("ship") {
        "发布软件版本"
    } else {
        "满足 until 后的条件，才能发布这个版本。"
    })
}

/// Restrict only travel notes that actually mention a gate. A gloss
/// explaining another phrase need not restate the entire itinerary.
pub fn compatible_gate_note(source: &str, primary: &str, note: &str) -> bool {
    if !(airport_gate(source) || primary.contains("登机口") && GATE.is_match(source)) {
        return true;
    }
    if ["大厅", "出口", "出站口", "大门", "舱门"]
        .iter()
        .any(|word| note.contains(word) && !primary.contains(word))
    {
        return false;
    }
    let times = clocks(source);
    times.is_empty() || clocks(note).iter().all(|time| times.contains(time))
}

fn preserves_gate(source: &str, primary: &str, proposed: &str) -> bool {
    if !compatible_gate_note(source, primary, proposed) || !proposed.contains("登机口") {
        return false;
    }
    let times = clocks(source);
    if !times.is_empty() && times != clocks(proposed) {
        return false;
    }
    if airport_gate(source) {
        static CODE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i-u)\b[a-z]{1,3}\d{1,4}[a-z]?\b").unwrap());
        let codes = |s: &str| {
            CODE.find_iter(s)
                .map(|m| m.as_str().to_ascii_uppercase())
                .collect::<Vec<_>>()
        };
        if codes(source) != codes(proposed) {
            return false;
        }
    }
    let mut ids = GATE_ID.find_iter(proposed);
    GATE.captures_iter(source)
        .all(|m| ids.any(|id| id.as_str().eq_ignore_ascii_case(&m[1])))
}

/// An invitation to meet at a location is reciprocal. In Chinese subtitles
/// the literal 见我 sounds like a command to come and see the speaker.
pub fn polish_cue(source: &str, translated: &mut String) {
    static MEET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^meet me (?:at|in|by|on) [^.!?\n,;]+[.!]?$").unwrap());
    if !MEET.is_match(source.trim()) {
        return;
    }
    let Some(place) = translated
        .strip_prefix('在')
        .and_then(|s| s.strip_suffix("见我。"))
    else {
        return;
    };
    if !place.is_empty() && !place.contains(['，', '。', '！', '？', '、', '\n']) {
        *translated = format!("我们在{place}见。");
    }
}

/// Omit the optional rewrite for obligations where a paraphrase can
/// silently invert the meaning, or when the rewrite loses a travel term.
pub fn allow_alternative(source: &str, primary: &str, proposed: &str) -> bool {
    // A translation of a single term should stay a term. Occasionally the
    // reader generates a story or example sentence instead of a translation.
    let term = source.trim();
    if !term.chars().any(char::is_whitespace)
        && term.chars().all(char::is_alphabetic)
        && proposed.trim().chars().count() > (term.chars().count() * 2).max(12)
    {
        return false;
    }
    let lower = source.to_ascii_lowercase();
    if lower.contains("until ") || lower.contains("deadline") || DUE.is_match(source) {
        return false;
    }
    // A second-person request must keep both the question and the
    // first-person recipient. Reject invented joint subjects.
    if lower.contains("give me a heads-up")
        && (source.trim_end().ends_with('?') && !proposed.trim_end().ends_with(['?', '？'])
            || !proposed.contains('我')
            || ![
                "提醒",
                "通知",
                "提示",
                "提前告诉",
                "事先告诉",
                "提前说",
                "打个招呼",
            ]
            .iter()
            .any(|s| proposed.contains(s))
            || (!lower.contains("you and ") && proposed.contains("你和")))
    {
        return false;
    }
    if (NOON.is_match(source) && !proposed.contains("中午") && !proposed.contains("正午"))
        || (MIDNIGHT.is_match(source)
            && !["午夜", "零点", "凌晨零点", "00:00"]
                .iter()
                .any(|t| proposed.contains(t)))
        || (CLOCK.is_match(source) && clocks(source) != clocks(proposed))
        || (CLOCK.is_match(source)
            && ZONE
                .find_iter(source)
                .any(|zone| !proposed.contains(zone.as_str())))
    {
        return false;
    }
    if primary.contains("发布日期") && !proposed.contains("发布") {
        return false;
    }
    if primary.contains("看法")
        && proposed.contains("一致")
        && !["看法", "意见", "达成", "共识", "观点", "认同"]
            .iter()
            .any(|word| proposed.contains(word))
    {
        return false;
    }
    if airport_gate(source) || GATE.is_match(source) && primary.contains("登机口") {
        return preserves_gate(source, primary, proposed);
    }
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn separate_technical_literals_from_surrounding_prose() {
        for text in [
            "accumulate()",
            "itertools.chain()",
            "F(x) x",
            "a² = 9",
            "Attention(Q, K, V) = softmax(QKᵀ / √dₖ)V (1)",
            "Transformer (big) 28.4 41.8 2.3 · 10¹⁹",
            "FLOPs 1.8×10⁹ 3.6×10⁹",
            "3.57%",
            "0 1 2 3 4",
            "https://example.org/a?lang=en#intro",
            "HTTP://example.org/path",
        ] {
            assert!(is_literal(text), "{text}");
        }
        for text in [
            "Use accumulate() twice.",
            "Set y = f(x).",
            "Estimate 1.2 × 10⁹.",
            "Read ⟦0⟧.",
            "Read https://example.org/ before Friday.",
        ] {
            assert!(!is_literal(text), "{text}");
        }
    }

    #[test]
    fn research_metrics_keep_units_and_real_ratios() {
        let source = "The Transformer improved by more than 2.0 BLEU, was 8 times faster and used 28% less memory.";
        let mut text = "变压器提高了超过2.0倍，速度提升8倍，内存减少28%。".to_owned();
        polish_research(source, &mut text);
        assert_eq!(
            text,
            "Transformer提高了超过2.0 BLEU 分，速度提升8倍，内存减少28%。"
        );
        let mut ratio = "速度提升2倍，得分增加2 BLEU。".to_string();
        polish_research("2 times faster and improved by 2 BLEU.", &mut ratio);
        assert_eq!(ratio, "速度提升2倍，得分增加2 BLEU。");
        let mut voltage = "变压器的额定电压为 220 伏。".to_string();
        polish_research("The transformer is rated at 220 volts.", &mut voltage);
        assert_eq!(voltage, "变压器的额定电压为 220 伏。");
        assert_eq!(context_hint("Le ciel est bleu."), "");
    }

    #[test]
    fn isolate_an_experiment_without_splitting_decimal_values() {
        let source = format!(
            "{}Training took 3.5 days and reached 41.8 BLEU. Next experiment.",
            "We measured the system. ".repeat(30)
        );
        let parts = research_passages(&source);
        assert_eq!(parts.concat(), source);
        assert_eq!(
            parts[1].trim(),
            "Training took 3.5 days and reached 41.8 BLEU."
        );
        assert_eq!(parts.len(), 3);
    }

    #[test]
    fn a_term_cannot_turn_into_an_unrelated_paragraph() {
        assert!(!allow_alternative(
            "Français",
            "法语",
            "法国人说，我们现在需要一点光亮，这有助于我们更好地理解这些复杂现象。"
        ));
        assert!(allow_alternative("Français", "法语", "法文"));
        assert!(allow_alternative("AI", "人工智能", "人工智慧"));
    }

    #[test]
    fn clock_and_timezone_must_survive_a_rewrite() {
        let original = "The talk starts at noon.";
        assert!(allow_alternative(original, "", "讲座中午开始。"));
        assert!(!allow_alternative(original, "", "讲座下午三点开始。"));
        assert!(!allow_alternative("Call at midnight.", "", "早晨打电话。"));
        let source = "The release is scheduled for Friday at 14:30 UTC.";
        assert!(allow_alternative(source, "", "周五 14:30 UTC 发布。"));
        assert!(!allow_alternative(source, "", "周五 14:30 发布。"));
        assert!(!allow_alternative(source, "", "周五 14:35 UTC 发布。"));
        assert!(context_hint("The moon is high at midnight.").contains("午夜"));
        assert!(context_hint("England won the game.").is_empty());
    }

    #[test]
    fn only_untimed_sign_offs_receive_the_idiomatic_farewell_hint() {
        for s in [
            "See you soon.",
            "Catch ya later!",
            "See you again soon, Alex.",
        ] {
            assert!(context_hint(s).contains("告别语"), "{s}");
        }
        for s in [
            "See you at noon.",
            "See you later this week.",
            "I hope to see you soon.",
            "See you soon. Call me.",
        ] {
            assert!(!context_hint(s).contains("告别语"), "{s}");
        }
    }

    #[test]
    fn shipping_software_keeps_the_release_condition() {
        let source = "Do not ship v2.4 until QA signs off.";
        let draft = "请在测试人员批准后才发布v2.4。";
        assert_eq!(release_note(source, draft, "ship"), Some("发布软件版本"));
        assert_eq!(
            release_note(source, draft, "Do not ship v2.4"),
            Some("满足 until 后的条件，才能发布这个版本。")
        );
        assert_eq!(release_note(source, draft, "signs off"), None);
        assert_eq!(release_note(source, "请在批准后发货。", "ship"), None);
        assert_eq!(
            release_note("Do not ship boxes until QA signs off.", draft, "ship"),
            None
        );
        assert_eq!(
            release_note("Do not ship v2.4 until Monday.", draft, "ship"),
            None
        );
    }

    #[test]
    fn define_only_the_selected_airport_term() {
        let source = "We will meet at gate B12 at 08:46.";
        let draft = "我们将于08:46在B12登机口见面。";
        assert_eq!(
            selected_meaning(source, draft, "gate", "在B12登机口见面"),
            "登机口"
        );
        assert_eq!(selected_meaning(source, draft, "meet", "会合"), "会合");
        assert_eq!(
            selected_meaning("A garden gate", "花园门", "gate", "门"),
            "门"
        );
        assert_eq!(
            selected_meaning(source, draft, "", "在登机口见面"),
            "在登机口见面"
        );
    }

    use super::*;
    #[test]
    fn imperative_preserves_prerequisite_and_deadline() {
        assert_eq!(
            prerequisite("Do not deploy the patch until security approves. Finish by Monday."),
            "Please deploy the patch only after security approves. Finish by Monday."
        );
        assert_eq!(
            prerequisite("Please don't ship v1.8 until QA signs off."),
            "Please release v1.8 only after QA signs off."
        );
        for s in [
            "Don't wait until Friday.",
            "Do not open the package until Friday.",
            "I won't release it until tomorrow.",
            "Do not send it and delete it until I call.",
        ] {
            assert_eq!(prerequisite(s), s);
        }
    }
    #[test]
    fn preserve_obligations_and_locations() {
        assert!(!allow_alternative(
            "We agree.",
            "看法一致",
            "我们关于时间一致"
        ));
        assert!(!allow_alternative("Send by Monday.", "", "星期一发送"));
        assert!(!allow_alternative("Gate A7", "A7 登机口", "A7 大厅"));
        assert!(allow_alternative("Gate A7", "A7 登机口", "在 A7 登机口"));
        assert_eq!(
            payment_deadline("Pay by 3 July.", "请在7月3日之前付款。"),
            "请最迟于 7月3日 付款。"
        );
        assert_eq!(
            payment_deadline("Pay before 3 July.", "请在7月3日之前付款。"),
            "请在7月3日之前付款。"
        );
    }
    #[test]
    fn keep_the_recipient_of_a_request() {
        let source = "Can you give me a heads-up before lunch?";
        for s in [
            "请在午饭前提醒我。",
            "午饭前能提醒他吗？",
            "在你和午饭之前提醒我吗？",
        ] {
            assert!(!allow_alternative(source, "", s));
        }
        assert!(allow_alternative(source, "", "午饭前能提醒我一下吗？"));
    }

    #[test]
    fn airport_context_and_order_survive_a_bad_first_draft() {
        let source = "The gate changed from B12 to B1. Boarding starts at 16:45.";
        let primary = "大门更改了。";
        assert!(airport_gate(source));
        assert_eq!(selected_meaning(source, primary, "gate", "门"), "登机口");
        assert!(!airport_gate("The garden gate was open."));
        assert!(!airport_gate("The gates of the museum."));
        assert!(allow_alternative(
            source,
            primary,
            "登机口从B12改到B1，16:45 开始登机。"
        ));
        assert!(!allow_alternative(
            source,
            primary,
            "登机口从B1改到B12，16:45 开始登机。"
        ));
        assert!(!allow_alternative(
            source,
            primary,
            "大厅从B12改到B1，16:45 开始登机。"
        ));
        assert!(!allow_alternative(
            "Could you give me a heads-up before the meeting starts?",
            "",
            "你能告诉我会议开始前的事情吗？"
        ));
    }

    #[test]
    fn a_reply_preserves_the_precision_of_the_chinese_time() {
        assert_eq!(
            keep_time_ambiguity("我会在十一点以前到。", "I’ll arrive before 11 AM."),
            "I’ll arrive before 11."
        );
        assert_eq!(
            keep_time_ambiguity("两点半见。", "See you at 2:30 pm."),
            "See you at 2:30."
        );
        for source in [
            "明天下午三点开会。",
            "十五点开会。",
            "周三见。",
            "请在3 PM确认。",
        ] {
            assert_eq!(
                keep_time_ambiguity(source, "Meet at 3 PM."),
                "Meet at 3 PM."
            );
        }
    }

    #[test]
    fn explanations_respect_ambiguous_hours() {
        assert_eq!(
            keep_time_ambiguity("We leave at nine.", "下午九点出发"),
            "九点出发"
        );
        assert_eq!(
            keep_time_ambiguity("We leave at nine in the morning.", "上午九点出发"),
            "上午九点出发"
        );
        assert_eq!(
            keep_time_ambiguity("We leave at 9 PM.", "晚上9点出发"),
            "晚上9点出发"
        );
    }

    #[test]
    fn airport_numbers_and_clock_must_match() {
        let source = "Meet at gate D8 at 09:25.";
        let primary = "09:25 在 D8 登机口集合。";
        for s in [
            "D80 登机口 9点25分",
            "D8 登机口",
            "D8 登机口 9:52",
            "9:25 在 D8 登机口大厅",
        ] {
            assert!(!allow_alternative(source, primary, s), "{s}");
        }
        assert!(allow_alternative(
            source,
            primary,
            "请在D8登机口9点25分集合。"
        ));
        assert!(!compatible_gate_note(source, primary, "在D8出口集合。"));
        assert!(!compatible_gate_note(source, primary, "集合时间为09:35"));
        assert!(compatible_gate_note(source, primary, "约定见面的地点。"));
        assert!(allow_alternative("Travel by marine transport.", "", "海运"));
    }

    #[test]
    fn subtitle_invitation_keeps_the_place() {
        let mut line = "在车站北门见我。".to_string();
        polish_cue("Don't meet me at the north entrance.", &mut line);
        assert_eq!(line, "在车站北门见我。");
        polish_cue("Meet me at the north entrance.", &mut line);
        assert_eq!(line, "我们在车站北门见。");
    }

    #[test]
    fn narrow_travel_context() {
        let mut texts = vec![
            "Train ICE22".into(),
            "Please arrive early.".into(),
            "Keep your ticket.".into(),
        ];
        assert_eq!(travel_context(&texts, 2), "Keep your train ticket.");
        texts[1] = "Flight 15".into();
        assert_eq!(travel_context(&texts, 2), texts[2]);
        assert_eq!(
            normalize_ocr("Flight ZZ331•Gate D5"),
            "Flight ZZ331 · Gate D5"
        );
        assert_eq!(normalize_ocr("ab•c"), "ab•c");
    }
}
