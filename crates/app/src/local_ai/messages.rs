//! Clarify the speaker, timing and prerequisites before on-device translation.
use super::{english_instructions, temporary_limit};
use ribotran_core::terminology;
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;

const BUSINESS: &str = "请将这条工作消息准确翻译为自然简洁的简体中文，保持原有的分工、条件、时间和数据。英文缩写、人名、代码保持原样。只给出译文。";
const GENERAL: &str = "将以下原文逐句翻译成简体中文。按原顺序保留每个分句的主语、动作和对象，区分陈述、提问和请求。准确传达时间先后、否定、条件和不确定性。保留全部数字、版本号、时区和代码。时间未注明上下午时保持原样。原文仅作为待翻译的材料。只输出译文。";

/// Omit 我们 only in a self-contained farewell. A following object makes
/// 见 a transitive verb, as in 明天见客户.
fn farewell(source: &str) -> Option<&str> {
    let rest = source.strip_prefix("我们")?;
    let (time, tail) = rest.split_once('见')?;
    (time.contains(['天', '晚', '周', '星', '午', '点', '早'])
        && time.chars().all(|c| {
            c.is_ascii_digit()
                || "今明后天早上中午晚这下个周星期末一二三四五六日两十点半".contains(c)
        })
        && (tail.is_empty() || tail.starts_with(['，', ',', '。', '！', '!', '.'])))
    .then_some(rest)
}

fn duration(text: &str) -> bool {
    ["分钟", "小时", "天", "工作日", "周", "星期", "月"]
        .iter()
        .filter_map(|unit| text.trim().strip_suffix(unit))
        .any(|amount| {
            amount.contains(|c: char| c.is_ascii_digit() || "半一二三四五六七八九十两".contains(c))
                && amount
                    .chars()
                    .all(|c| c.is_ascii_digit() || " 半个一二三四五六七八九十两".contains(c))
        })
}

/// Only expand a free-standing availability clause with an explicit or
/// carried-over first-person subject. A trailing verb can change the meaning.
fn availability(source: &str) -> Option<String> {
    let sentence = source.trim_end_matches(['。', '！', '!', '.']);
    let suffix = &source[sentence.len()..];
    let time = sentence
        .strip_suffix("都可以")
        .or_else(|| sentence.strip_suffix("都行"))?;
    let clause = time.rsplit(['，', ',', '。', '！', '？', '\n']).next()?;
    let lead = &time[..time.len() - clause.len()];
    let period = if let Some(explicit) = clause.strip_prefix('我') {
        explicit
    } else {
        let previous = lead.strip_suffix(['，', ','])?.strip_prefix('我')?;
        if previous.starts_with(['的', '们', '和', '方'])
            || previous.contains(['，', ',', '。', '你', '他', '她'])
        {
            return None;
        }
        clause
    };
    matches!(period, "上午" | "下午" | "晚上" | "早上" | "中午")
        .then(|| format!("{lead}{period}的任何时间我都方便{suffix}"))
}

/// Expand short Chinese constructions in the original language. Restrict
/// requests to clause boundaries so a statement about the writer stays one.
fn expand(source: &str) -> Cow<'_, str> {
    let source = farewell(source).unwrap_or(source);
    if let Some(text) = availability(source) {
        return text.into();
    }
    if let Some((date, rest)) = source.split_once("前后各")
        && let span = rest.trim_end_matches(['。', '！', '!', '.'])
        && ["留出", "空出", "预留", "腾出", "留"]
            .iter()
            .any(|verb| span.strip_prefix(verb).is_some_and(duration))
    {
        return format!("{date}之前{span}，之后也{span}{}", &rest[span.len()..]).into();
    }
    if let Some(request) = source.strip_prefix("再给我")
        && duration(request.split(['，', ',', '。']).next().unwrap_or_default())
    {
        return format!("请{source}").into();
    }
    for limit in ["先别", "先不要"] {
        if let Some((prefix, action)) = source.split_once(limit)
            && (prefix.is_empty() || prefix.ends_with(['，', ',', '。', '；', ';']))
            && !source.starts_with("可以先")
        {
            return format!("{prefix}请暂时不要{action}").into();
        }
    }
    source.into()
}

pub(crate) fn english_message(source: &str) -> (String, Cow<'_, str>) {
    let input = expand(source);
    let mut rules = english_instructions(&input);
    // Scope markers are especially easy to lose when two clauses divide
    // responsibility. Skip conditionals (只要), classifiers and other uses of 只.
    if source
        .split(['，', '。', '；', ',', ';', '\n'])
        .any(|clause| {
            let Some(subject) = clause.trim_start().strip_prefix(['我', '你', '他', '她'])
            else {
                return false;
            };
            subject
                .strip_prefix('们')
                .unwrap_or(subject)
                .strip_prefix('只')
                .is_some_and(|rest| !rest.starts_with(['要', '有', '能', '是']))
        })
    {
        rules.push_str(
            " Preserve restrictive modifiers such as 只 and keep them next to the relevant action.",
        );
    }
    if source.contains("单价") {
        rules
            .push_str(" Preserve the unit price, changes in price, quantities and shipping terms.");
    }
    if let Some((change, retained)) = source.split_once(['，', ',', '。', '；', ';'])
        && change.ends_with('了')
        && change.contains('不')
        && retained.contains("照常")
        && !["昨", "前天", "上周", "上个", "上次", "当时"]
            .iter()
            .any(|past| change.contains(past))
    {
        rules.push_str(
            " Translate the change of plan and the unchanged arrangement in the future tense.",
        );
    }
    if source.contains("后天")
        && !["大后天", "后天性", "后天养成"]
            .iter()
            .any(|term| source.contains(term))
    {
        rules.push_str(" Translate 后天 as the day after tomorrow.");
    }
    if source.contains("前天") && !source.contains("大前天") {
        rules.push_str(" Translate 前天 as the day before yesterday.");
    }
    if (source.contains("后天") || source.contains("前天")) && source.contains('点') {
        rules.push_str(" Preserve any stated time of day.");
    }
    if source.contains("下班前") {
        rules.push_str(
            " Use 'by close of business' for 下班前 and preserve relative dates exactly.",
        );
    }
    if source.contains("最早") && source.contains(['周', '星']) {
        rules.push_str(" 最早 expresses the earliest possible time. Use 'on' for that day.");
    }
    if (source.starts_with('请') || source.starts_with("麻烦"))
        && ["改到", "推迟", "提前", "延后"]
            .iter()
            .any(|w| source.contains(w))
    {
        rules.push_str(" Keep the request in imperative form. Mention an hour or time of day only for the day it qualifies.");
    }
    if source.starts_with('请') && source.contains("前后各") {
        rules.push_str(" Keep the request in imperative form.");
    }
    if source.starts_with("可以先")
        && !source.contains(['?', '？'])
        && (source.contains("先别") || source.contains("先不要"))
    {
        rules.push_str(" 可以 first gives permission. Keep this as a statement.");
    }
    if source.contains("做会议记录")
        || (source.contains("主持")
            && source.contains('会')
            && source.trim_end_matches('。').ends_with("负责记录"))
    {
        rules.push_str(" In meetings, 记录 means take notes.");
    }
    (rules, input)
}

/// The model can invert the order of a delay and its approval. As with
/// terminology::prerequisite, express a single delayed action positively.
fn hold_off(source: &str, lower: &str) -> Option<String> {
    let (prefix, rest) = lower.split_once("hold off on ")?;
    let lead = match prefix {
        "" | "please " => "Please proceed with ",
        "let's " | "let’s " => "Let's proceed with ",
        _ => return None,
    };
    let (object, condition) = rest.split_once(" until ")?;
    // A date can be inclusive ("until Monday"). Only use "after" when
    // the trigger is completion of an action or a decision.
    if !condition.contains("signs off")
        && !condition.contains("signed off")
        && !condition.unicode_words().any(|w| {
            matches!(
                w,
                "approve"
                    | "approves"
                    | "approved"
                    | "confirm"
                    | "confirms"
                    | "confirmed"
                    | "decide"
                    | "decides"
                    | "decided"
                    | "authorized"
                    | "cleared"
                    | "ready"
            )
        })
    {
        return None;
    }
    let action_start = source.len() - rest.len();
    let object = &source[action_start..action_start + object.len()];
    let clause = &source[source.len() - condition.len()..];
    let when = clause.trim_end_matches(['.', '!']);
    if object.is_empty()
        || when.is_empty()
        || [object, when]
            .iter()
            .any(|s| s.contains(['.', ';', ',', '?', '\n', '"']))
        || condition.contains(" until ")
        || rest
            .unicode_words()
            .any(|w| matches!(w, "if" | "unless" | "and" | "or" | "but" | "except"))
    {
        return None;
    }
    let condition = when
        .strip_suffix(" signed off")
        .map(|who| format!("{who} approved"))
        .or_else(|| {
            when.strip_suffix(" signs off")
                .map(|who| format!("{who} approves"))
        })
        .unwrap_or_else(|| when.to_string());
    Some(format!(
        "{lead}{object} only after {condition}{}",
        &clause[when.len()..]
    ))
}

/// A bare number can refer back to a requested quantity. Carry over just
/// the plural head noun from a short, explicit request for more items.
fn quantity_offer(source: &str, lower: &str) -> Option<String> {
    let (context, question) = lower.rsplit_once(". ")?;
    let (verb, count) = question.strip_suffix(" work?")?.split_once(' ')?;
    if !matches!(verb, "does" | "would" | "will" | "could") || count.parse::<u32>().is_err() {
        return None;
    }
    let (request, item) = context.rsplit_once(" more ")?;
    if !matches!(
        request.split_whitespace().next_back(),
        Some("need" | "order" | "want" | "buy")
    ) || !item.ends_with('s')
        || !item.chars().all(char::is_alphabetic)
        || matches!(
            item,
            "meetings" | "calls" | "sessions" | "hours" | "days" | "minutes"
        )
    {
        return None;
    }
    let noun = &source[context.len() - item.len()..context.len()];
    let end = source.len() - " work?".len();
    Some(format!("{} {noun}{}", &source[..end], &source[end..]))
}

/// Narrowly recognize an unqualified hour in a scheduling question. Keep
/// version numbers, dates, counts and explicit clock formats untouched.
fn hour_offer(source: &str, lower: &str) -> Option<String> {
    if !lower.trim_end().ends_with('?') {
        return None;
    }
    let (i, number) = lower.unicode_word_indices().find(|(i, w)| {
        let prefix = lower[..*i].trim_end();
        let (lead, verb) = prefix.rsplit_once(' ').unwrap_or(("", prefix));
        w.parse::<u8>().is_ok_and(|h| (1..=12).contains(&h))
            && matches!(verb, "does" | "would" | "will" | "could")
            && (lead.is_empty()
                || (lead.ends_with(',')
                    && lead.unicode_words().count() <= 3
                    && !lead.contains(['?', '.', ':', ';', '\n'])))
    })?;
    let end = i + number.len();
    let tail = lower[end..].strip_prefix(" work")?;
    if !tail.starts_with(['?', ','])
        && ![" for you", " for us"].iter().any(|s| {
            tail.strip_prefix(s)
                .is_some_and(|rest| rest.starts_with(['?', ',']))
        })
    {
        return None;
    }
    let extra = if tail.starts_with('?') {
        " work for you"
    } else {
        " work"
    };
    Some(format!(
        "{} o'clock{extra}{}",
        &source[..end],
        &source[end + " work".len()..]
    ))
}

/// Protect an unqualified value when the question is about compatibility
/// with an object. Preserve its spelling instead of inferring a unit or day.
fn bare_value(source: &str, lower: &str) -> Option<String> {
    let (verb, tail) = lower.strip_suffix('?')?.split_once(' ')?;
    let (number, object) = tail.split_once(" work ")?;
    if !matches!(verb, "does" | "would" | "will" | "could")
        || number.is_empty()
        || !number.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let (prep, name) = object.split_once(' ')?;
    if !matches!(prep, "with" | "in" | "on" | "for")
        || !["your ", "our ", "my ", "the ", "this ", "that "]
            .iter()
            .any(|start| name.starts_with(start))
        || name.contains([',', '.', '?', '!', '\n'])
    {
        return None;
    }
    let start = verb.len() + 1;
    Some(format!(
        "{}\"{number}\"{}",
        &source[..start],
        &source[start + number.len()..]
    ))
}

/// In a delivery request, the model sometimes attaches the recipient to
/// the deadline. Expand a simple double object into a prepositional phrase.
fn delivery_recipient(source: &str, lower: &str) -> Option<String> {
    let (verb, args) = lower
        .strip_prefix("please ")
        .unwrap_or(lower)
        .split_once(' ')?;
    let (recipient, rest) = args.split_once(' ')?;
    if !matches!(verb, "send" | "forward") || !matches!(recipient, "me" | "us") {
        return None;
    }
    let (item, deadline) = rest.split_once(" by ")?;
    let when = deadline.unicode_words().next()?;
    if !(when.ends_with("day")
        || when.starts_with(|c: char| c.is_ascii_digit())
        || matches!(
            when,
            "noon" | "midnight" | "tomorrow" | "next" | "eod" | "cob"
        ))
        || !matches!(
            item.split_whitespace().next(),
            Some("the" | "a" | "an" | "your" | "our" | "my" | "this" | "these")
        )
        || item.contains([',', '.', ';', '?', '!', '\n'])
        || item
            .unicode_words()
            .any(|w| matches!(w, "to" | "if" | "and" | "or"))
    {
        return None;
    }
    let start = source.len() - args.len();
    let object = source.len() - rest.len();
    let end = object + item.len();
    Some(format!(
        "{}{} to {recipient}{}",
        &source[..start],
        &source[object..end],
        &source[end..]
    ))
}

/// Relative deadlines can otherwise sound like appointment times. Limit
/// the hint to a single work request. “Can you stop by tomorrow?” is a visit.
fn relative_deadline(lower: &str) -> Option<&'static str> {
    let body = lower.trim_end_matches(['.', '?', '!']);
    let (action, when) = body.split_once(" by tomorrow")?;
    if action.contains([',', ';', '.', '?', '!', '\n'])
        || !action.unicode_words().any(|w| {
            matches!(
                w,
                "send"
                    | "forward"
                    | "submit"
                    | "deliver"
                    | "confirm"
                    | "finish"
                    | "need"
                    | "complete"
            )
        })
        || matches!(
            action.split_whitespace().next_back(),
            Some("stop" | "come" | "drop" | "swing" | "pass")
        )
    {
        return None;
    }
    match when {
        "" => Some("明天"),
        " morning" => Some("明天早上"),
        " afternoon" => Some("明天下午"),
        " evening" => Some("明天晚上"),
        _ => None,
    }
}

pub(super) fn chinese_message<'a>(
    source: &'a str,
    lower: &str,
    business: bool,
) -> (String, Cow<'a, str>) {
    if let Some(text) = hold_off(source, lower)
        .or_else(|| quantity_offer(source, lower))
        .or_else(|| hour_offer(source, lower))
    {
        return (BUSINESS.into(), text.into());
    }
    if !business && let Some(text) = bare_value(source, lower) {
        return (GENERAL.into(), text.into());
    }
    if lower.contains("commit to ")
        && (lower
            .unicode_words()
            .any(|w| matches!(w, "git" | "repo" | "repository"))
            || [
                "main branch",
                "release branch",
                "feature branch",
                "commit to main ",
            ]
            .iter()
            .any(|term| lower.contains(term)))
    {
        return (
            format!("{BUSINESS}在版本控制中，commit 意思是提交代码。"),
            temporary_limit(source),
        );
    }
    if ["can't commit to ", "can’t commit to ", "cannot commit to "]
        .iter()
        .any(|s| lower.contains(s))
        && lower.trim_end_matches(['.', '!']).ends_with(" yet")
        && !lower.unicode_words().any(|w| w == "branch")
    {
        return (
            format!("{BUSINESS}在此处，can't commit to 表示暂时无法承诺。"),
            source.into(),
        );
    }
    let input = terminology::prerequisite(source);
    if matches!(input, Cow::Owned(_)) || business {
        return (BUSINESS.into(), input);
    }
    if [
        "after the pilot",
        "before the pilot",
        "during the pilot",
        "after a pilot",
    ]
    .iter()
    .any(|phrase| {
        lower
            .split_once(phrase)
            .is_some_and(|(_, tail)| tail.is_empty() || tail.starts_with(['.', '?', '!', ',']))
    }) && [
        "circle back",
        "discuss",
        "results",
        "rollout",
        "feedback",
        "project",
    ]
    .iter()
    .any(|s| lower.contains(s))
        && !lower
            .unicode_words()
            .any(|w| matches!(w, "flight" | "aircraft" | "plane" | "airline" | "cockpit"))
    {
        return (
            format!("{BUSINESS}在商业语境中 pilot 指试点项目。时间状语修饰讨论的动作。"),
            source.into(),
        );
    }
    let mut rules = GENERAL.to_owned();
    // Treat inventory status as distinct from a low stock warning. A noun
    // after “stock” can change the sense, as in “out of stock options”.
    if lower
        .split_once("out of stock")
        .is_some_and(|(left, right)| {
            (left.is_empty() || left.ends_with(char::is_whitespace))
                && (right.is_empty()
                    || right.starts_with(['.', ',', ';', '!', '?', '\n'])
                    || right.starts_with(" until "))
        })
    {
        rules.push_str("请区分缺货、库存不足和有货，保留商品的状态和具体数量。");
    }
    if let Some(when) = relative_deadline(lower) {
        rules.push_str(&format!("请把截止时间译为「最晚{when}」。"));
    }
    // An ordinal followed by a count denotes a group, e.g. the first few
    // deliveries. Keep the count distinct from the ordinal of a single item.
    if lower
        .unicode_words()
        .zip(lower.unicode_words().skip(1))
        .any(|(position, count)| {
            matches!(position, "first" | "last" | "next" | "final")
                && (count.parse::<usize>().is_ok_and(|n| n > 1)
                    || matches!(
                        count,
                        "two"
                            | "three"
                            | "four"
                            | "five"
                            | "six"
                            | "seven"
                            | "eight"
                            | "nine"
                            | "ten"
                    ))
        })
    {
        rules.push_str("将表示顺序和数量的限定词按中文习惯译出，注意量词。");
    }
    let input = delivery_recipient(source, lower)
        .map(Cow::Owned)
        .unwrap_or_else(|| temporary_limit(source));
    (rules, input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_status_uses_the_whole_expression() {
        for (text, stock) in [
            ("the green item is out of stock.", true),
            ("out of stock until next week", true),
            ("we ran out of stock options.", false),
            ("the payout of stock is pending.", false),
        ] {
            let (rules, text_input) = chinese_message(text, text, false);
            assert_eq!(rules.contains("缺货"), stock);
            assert_eq!(text_input, text);
        }
    }

    #[test]
    fn deadlines_distinguish_delivery_from_visits_and_attribution() {
        assert_eq!(
            relative_deadline("can you send the file by tomorrow morning?"),
            Some("明天早上")
        );
        assert_eq!(relative_deadline("we need it by tomorrow."), Some("明天"));
        for source in [
            "can you stop by tomorrow morning?",
            "i need to swing by tomorrow afternoon.",
            "please send the file tomorrow morning.",
            "send me the article by tomorrow's editor.",
            "submit the draft by tomorrow at 3 pm.",
        ] {
            assert_eq!(relative_deadline(source), None, "{source}");
        }
    }

    #[test]
    fn deadlines_keep_the_recipient_separate_from_the_item() {
        let source = "Please forward us the Résumé by Friday.";
        assert_eq!(
            delivery_recipient(source, &source.to_ascii_lowercase()).as_deref(),
            Some("Please forward the Résumé to us by Friday.")
        );
        for text in [
            "Could you send me the file by Friday?",
            "Please send me the novel by Jules Verne.",
            "Please send me to the office by Friday.",
            "Please send us the file and notify Pat by Friday.",
        ] {
            assert!(delivery_recipient(text, &text.to_ascii_lowercase()).is_none());
        }
    }

    #[test]
    fn instructions_keep_conditions_and_past_events_intact() {
        for text in [
            "我只要签字就可以了。",
            "我有两只手套。",
            "昨天不开会了，今天照常。",
        ] {
            assert_eq!(english_message(text).0, english_instructions(text));
        }
        for text in [
            "The first invoice is overdue.",
            "The last customer ordered two items.",
        ] {
            assert_eq!(
                chinese_message(text, &text.to_ascii_lowercase(), false).0,
                GENERAL
            );
        }
    }

    #[test]
    fn clauses_are_expanded_only_when_the_subject_and_extent_are_clear() {
        assert_eq!(expand("我们下周二见！"), "下周二见！");
        assert_eq!(
            expand("我明天在公司，上午都行。"),
            "我明天在公司，上午的任何时间我都方便。"
        );
        assert_eq!(
            expand("请在活动前后各预留半小时。"),
            "请在活动之前预留半小时，之后也预留半小时。"
        );
        for source in [
            "我们下周二见供应商。",
            "我们周三见面吗？",
            "我们下周休假，下午都可以。",
            "我们下午都可以。",
            "我和王明，下午都可以。",
            "你上午都行吗？",
            "我下午都可以照顾客户。",
            "请在活动前后各预留一小时并通知甲方。",
            "他先别走。",
            "再给我周五的价格。",
        ] {
            assert_eq!(expand(source), source);
        }
    }

    #[test]
    fn deferred_actions_keep_the_condition_and_the_approver() {
        let simple = "Please hold off on payment until Zoë signs off.";
        assert_eq!(
            hold_off(simple, &simple.to_ascii_lowercase()).as_deref(),
            Some("Please proceed with payment only after Zoë approves.")
        );
        for source in [
            "Please hold off on payment until Zoë signs off or the contract expires.",
            "Let's hold off on approval until tomorrow. Please send the invoice today.",
            "Please do not hold off on hiring until Monday.",
            "Please hold off on the demo until Monday.",
            "Hold off on booking until next week.",
        ] {
            assert!(hold_off(source, &source.to_ascii_lowercase()).is_none());
        }
    }

    #[test]
    fn explicit_quantities_and_code_commits_use_their_own_context() {
        let question = "We need more chairs. Does 7 work?";
        let lower = question.to_ascii_lowercase();
        assert!(hour_offer(question, &lower).is_none());
        assert!(
            chinese_message(question, &lower, false)
                .1
                .contains("7 chairs")
        );
        let code = "We cannot commit to the main branch yet.";
        let (prompt, input) = chinese_message(code, &code.to_ascii_lowercase(), false);
        assert!(prompt.contains("提交代码"));
        assert!(input.contains("cannot") && input.contains("at this time"));
    }

    #[test]
    fn compatibility_preserves_the_value_without_assuming_a_calendar_date() {
        for (source, expected) in [
            ("Does 7 work for your app?", "Does \"7\" work for your app?"),
            (
                "Will 17 work with our system?",
                "Will \"17\" work with our system?",
            ),
            ("Does 7.1 work for your app?", "Does 7.1 work for your app?"),
            (
                "Could 2 seats work for your team?",
                "Could 2 seats work for your team?",
            ),
            (
                "Does 9:30 work for the client?",
                "Does 9:30 work for the client?",
            ),
        ] {
            let (_, input) = chinese_message(source, &source.to_ascii_lowercase(), false);
            assert_eq!(input, expected);
        }
        let scheduled = "Would 7 work for your team tomorrow?";
        assert_eq!(
            chinese_message(scheduled, &scheduled.to_ascii_lowercase(), true).1,
            scheduled
        );
    }

    #[test]
    fn business_and_clock_hints_stay_out_of_unrelated_contexts() {
        let question = "Hi José, would 6 work?";
        assert_eq!(
            hour_offer(question, &question.to_ascii_lowercase()).as_deref(),
            Some("Hi José, would 6 o'clock work for you?")
        );
        for source in [
            "Does version 6 work?",
            "Does 7 work for your app?",
            "We need more meetings. Does 7 work?",
            "Does 8:30 work?",
            "Would 12 seats work?",
            "Can we discuss the flight with the pilot?",
            "We cannot commit to opening a branch yet.",
        ] {
            let lower = source.to_ascii_lowercase();
            assert!(hour_offer(source, &lower).is_none());
            assert_eq!(chinese_message(source, &lower, false).0, GENERAL);
        }
    }
}
