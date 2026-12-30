//! Classify the request addressed to the recipient before choosing an offline reply.
use super::{REPLY_PRESETS, schedule_context};
use crate::local_ai::{english_instructions, english_message};
use ribotran_core::terminology;
use unicode_segmentation::UnicodeSegmentation;

/// A direct instruction with a pronoun still addresses the recipient.
/// Feeding in the earlier question can make the model answer on their behalf.
pub(super) fn imperative(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let mut words = lower.unicode_words();
    let first = match words.next() {
        Some("please" | "only") => words.next(),
        word => word,
    };
    matches!(
        first,
        Some(
            "call"
                | "ask"
                | "contact"
                | "send"
                | "forward"
                | "email"
                | "notify"
                | "tell"
                | "invite"
        )
    ) && matches!(words.next(), Some("him" | "her" | "them" | "it"))
}

/// Translating a self-contained reply with extra context can accidentally
/// reproduce the incoming question as part of the reply. Keep context for
/// explicit references to other people or objects.
pub(super) fn needs_reference(text: &str) -> bool {
    if text.contains(['它', '他', '她', '这', '那', '其', '该']) || text.contains("对方") {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    let mut words = lower.unicode_word_indices().peekable();
    while let Some((index, word)) = words.next() {
        if word == "this"
            && let Some(&(next, "morning" | "afternoon" | "evening" | "week" | "month")) =
                words.peek()
            && lower[index + word.len()..next]
                .chars()
                .all(|c| matches!(c, ' ' | '\t'))
        {
            continue;
        }
        // Unicode word segmentation keeps pronouns and contractions together.
        let pronoun = word.split(['\'', '’']).next().unwrap_or(word);
        if matches!(
            pronoun,
            "it" | "he"
                | "she"
                | "her"
                | "him"
                | "his"
                | "they"
                | "them"
                | "their"
                | "that"
                | "those"
                | "this"
                | "these"
        ) {
            return true;
        }
    }
    false
}

/// A repeated weekday immediately following a handover points back to
/// that date. In Japanese, a literal deadline can turn a temporary
/// arrangement into a request to complete something by that day.
pub(super) fn handover(text: &str) -> Option<String> {
    let (first, rest) = text.split_once('。')?;
    let (day, following) = rest.split_once("之前")?;
    if !first.contains(day) || first.matches('周').count() + first.matches("星期").count() != 1 {
        return None;
    }
    let (stem, weekday) = day.split_at(day.char_indices().next_back()?.0);
    let prefix = stem
        .strip_suffix('周')
        .or_else(|| stem.strip_suffix("星期"))?;
    if matches!(prefix, "" | "这" | "下" | "本") && "一二三四五六日天".contains(weekday)
    {
        return Some(format!("{first}。在那之前{following}"));
    }
    None
}

/// A proposed date supplied by the author takes priority over the sender's date.
fn changed_weekday(incoming: &str, reply: &str) -> bool {
    // A full first-person answer can select just one of several shifts.
    // Short comparisons such as "Sunday is better" still use context.
    terminology::weekdays::Weekdays::chinese(reply).changes_offer(incoming, reply.contains('我'))
}

/// Two explicit subjects can redefine an earlier division of work. Only
/// count names at the start of a clause, so "I'll ask Lee to send it" can
/// still pick up the missing object from the incoming message.
fn shared_assignment(incoming: &str, intent: &str) -> bool {
    let mut subjects = 0;
    let mut named = false;
    for clause in intent.split(['，', '。', ',', '；', ';', '\n']) {
        let clause = clause.trim();
        if clause.starts_with(['我', '你']) {
            subjects += 1;
            continue;
        }
        let Some(name) = clause.unicode_words().next() else {
            continue;
        };
        if name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.chars().all(|c| c.is_ascii_alphabetic())
            && clause.chars().any(|c| matches!(c, '\u{3400}'..='\u{9fff}'))
            && incoming
                .unicode_words()
                .any(|word| word.eq_ignore_ascii_case(name))
        {
            subjects += 1;
            named = true;
        }
    }
    named && subjects >= 2
}

/// 点 can count suggestions or soften an adjective. Only treat it as an
/// hour before a time suffix, a scheduling expression or a clause boundary.
fn clock_reference(intent: &str) -> bool {
    let number = |c: char| c.is_ascii_digit() || "一二三四五六七八九十两".contains(c);
    intent.match_indices(['点', ':', '：']).any(|(i, marker)| {
        if !intent[..i].ends_with(number) {
            return false;
        }
        let rest = &intent[i + marker.len()..];
        rest.starts_with(number)
            || marker == "点"
                && (rest.is_empty()
                    || rest.starts_with(|c: char| {
                        c.is_whitespace() || "，,。.!？?！半钟前后见才吗".contains(c)
                    })
                    || ["左右", "可以", "不行", "之前", "之后", "以后", "以前"]
                        .iter()
                        .any(|suffix| rest.starts_with(suffix)))
    })
}

/// Accepting attendance at a named event does not commit the author to
/// the sender's requested duties. An implicit event can still use context.
fn explicit_attendance(intent: &str) -> bool {
    let first = intent
        .split(['，', '。', '；', ',', ';', '\n'])
        .next()
        .unwrap_or_default();
    first.split_once("参加").is_some_and(|(subject, event)| {
        subject.starts_with('我')
            && !event.is_empty()
            && !needs_reference(event)
            && !event.starts_with(['了', '吗', '吧', '的', '？', '?'])
    })
}

/// Preserve an explicit counterproposal or reassignment without competing
/// instructions from the incoming message.
pub(super) fn standalone(incoming: &str, intent: &str) -> Option<(String, String)> {
    let request = intent.strip_prefix('请').unwrap_or(intent).trim_start();
    for limit in ["先不要", "先别"] {
        if request.starts_with(limit) {
            return Some((
                english_instructions(intent),
                intent.replacen(limit, "暂时不要", 1),
            ));
        }
    }
    if changed_weekday(incoming, intent)
        || shared_assignment(incoming, intent)
        || explicit_attendance(intent)
        || (intent.contains("明细")
            && intent.contains(['税', '费', '价'])
            && !needs_reference(intent))
    {
        let (rules, text) = english_message(intent);
        return Some((rules, text.into_owned()));
    }
    if clock_reference(intent) {
        let lower = incoming.to_ascii_lowercase();
        if terminology::english_hour(&lower)
            || lower
                .unicode_words()
                .any(|w| matches!(w, "noon" | "midday" | "midnight"))
            || lower.chars().any(|c| c.is_ascii_digit())
                && (lower.contains([':', '：', '点'])
                    || lower.unicode_words().any(|w| {
                        matches!(w, "at" | "am" | "pm" | "meet" | "meeting" | "time" | "call")
                    }))
        {
            let mut rules = english_instructions(intent);
            if intent.contains('点') {
                rules.push_str(" All mentions of 点 are clock times.");
            }
            if intent.trim_end_matches(['。', '.']).ends_with("后可以") {
                rules.push_str(" 可以 in a scheduling proposal expresses availability.");
            }
            return Some((rules, intent.to_string()));
        }
    }
    None
}

fn event(words: &[&str]) -> bool {
    let object = match words {
        ["a" | "an" | "our" | "the", rest @ ..] => rest,
        _ => words,
    };
    matches!(
        object,
        [
            "meeting"
                | "call"
                | "session"
                | "workshop"
                | "demo"
                | "lunch"
                | "dinner"
                | "conference"
                | "webinar",
            ..
        ]
    )
}

fn invitation(question: &str) -> bool {
    // Follow the recipient's verb. "Could you ask someone to join us?"
    // delegates a task even though it mentions an invitation.
    let words: Vec<_> = question.unicode_words().collect();
    let direct = (0..words.len()).any(|i| match &words[i..] {
        ["invite", "you", "to", activity @ ..] | ["you", "are", "invited", "to", activity @ ..] => {
            matches!(activity, ["join" | "attend" | "meet", ..]) || event(activity)
        }
        ["you", action @ ..] => {
            let verb = match action {
                [
                    "like" | "able" | "want" | "free" | "available",
                    "to",
                    rest @ ..,
                ]
                | ["be", "able", "to", rest @ ..]
                | ["please", rest @ ..] => rest,
                _ => action,
            };
            matches!(verb, ["attend"] | ["join", "us" | "me", ..])
                || matches!(verb, ["join", object @ ..] if event(object))
                || matches!(verb, ["attend", object, ..] if *object != "to")
        }
        ["we" | "let's" | "let’s", "meet", rest @ ..] => matches!(
            rest,
            [] | [
                "on" | "at" | "for" | "after" | "tomorrow" | "this" | "next",
                ..
            ]
        ),
        _ => false,
    });
    let chinese = question.trim().trim_start_matches("请问");
    direct || ["邀请你参加", "邀请您参加", "邀请你来", "邀请您来"]
        .iter().any(|s| chinese.contains(s))
        || ["可以参加", "能参加", "能来参加", "一起吃", "一起开会", "有空来", "可以出席"]
            .iter().any(|verb| chinese.split_once(verb).is_some_and(|(before, _)| {
                // A direct question can omit 你 after a date. A named third
                // party or the writer asking permission needs a neutral reply.
                before.chars().all(|ch| ch.is_ascii_digit() || ch.is_whitespace()
                    || "你您昨今明后本这下个周星期天日一二三四五六七八九十两早上中下午晚年月点半:：，、".contains(ch))
            }))
}

/// Keep these replies available even with no writing service configured.
pub(super) fn preset(source: &str, text: &str) -> Option<(&'static str, &'static str)> {
    let index = REPLY_PRESETS
        .iter()
        .position(|(_, message, _)| *message == text)?;
    if index == 2 {
        return Some((
            "我先确认一下，再回复你。",
            "Let me check and get back to you.",
        ));
    }
    let lower = source.to_ascii_lowercase();
    let question = lower
        .unicode_sentences()
        .filter(|s| s.trim_end().ends_with(['?', '？']))
        .last()
        .unwrap_or(&lower);
    let has = |fragments: &[&str]| fragments.iter().any(|s| question.contains(s));
    let choice = question.unicode_words().any(|word| word == "or")
        || has(&["或者", "二选一", "哪一个", "哪个时间"])
        || question.split_once("还是").is_some_and(|(before, _)| {
            !before.is_empty() && !before.ends_with(['你', '您', '我', '们'])
        });
    // A precondition needs a following clause. "Once more" and "once a
    // week" are instead requests about repetition and frequency.
    let mut words = question.unicode_words();
    let once = words.any(|word| word == "once")
        && !matches!(
            words.next(),
            Some("a" | "an" | "per" | "every" | "again" | "more")
        )
        && words.next().is_some();
    let conditional =
        once || has(&[
            "provided that ",
            "as long as ",
            "subject to ",
            "如果",
            "只要",
            "前提",
            "批准后",
            "确认后",
        ]) || (question.unicode_words().any(|word| word == "if")
            && !has(&["know if ", "check if ", "confirm if ", "see if "]));
    let move_event = has(&["move ", "push "]);
    let reschedule = has(&["reschedule", "改期", "改个时间", "改时间"])
        || ["会议", "面谈", "见面"].iter().any(|event| {
            question.split_once(event).is_some_and(|(before, after)| {
                let after = after.trim_start_matches("可以").trim_start_matches('能');
                before.ends_with("推迟")
                    || before.ends_with("提前")
                    || ["改到", "改成", "推迟", "提前"].iter().any(|change| {
                        after.starts_with(change)
                            || after.starts_with('从') && after.contains(change)
                    })
            })
        })
        || move_event
            && question
                .unicode_words()
                .zip(question.unicode_words().skip(1))
                .any(|(event, direction)| {
                    matches!(event, "meeting" | "call" | "appointment")
                        && matches!(
                            direction,
                            "up" | "back" | "from" | "to" | "earlier" | "later" | "forward"
                        )
                });
    let task = has(&["available to ", "free to "]);
    let schedule = (schedule_context(question) && !task && !move_event)
        || has(&["时间可以", "时间方便", "时间合适"]);
    let invited = invitation(question);
    Some(match index {
        // An affirmative preset alone never establishes a preference or
        // confirms that a prerequisite has already been met.
        0 if choice => (
            "可以，你更倾向于哪个选项？",
            "Sure. Which option would you prefer?",
        ),
        0 if conditional => (
            "可以，条件满足就行。",
            "Yes, provided that condition is met.",
        ),
        0 if reschedule => ("可以，改个时间没问题。", "Sure, I'm happy to reschedule."),
        0 if invited => (
            "谢谢邀请，我很乐意参加。",
            "Thanks for inviting me. I'd be happy to join.",
        ),
        0 if schedule => ("可以，这个时间我方便。", "Yes, that time works for me."),
        0 if task || has(&["can you ", "could you ", "would you ", "你能", "可以帮"]) => {
            ("可以，我来处理。", "Sure, I can do that.")
        }
        0 => ("当然可以。", "Sure, that works for me."),
        1 if choice => (
            "能具体说说各个选项吗？",
            "Could you share more details about the options?",
        ),
        1 if invited => (
            "方便再说说具体安排吗？",
            "Could you share a few more details about the plans?",
        ),
        3 if !invited => (
            "谢谢，这次恐怕不行。",
            "Thanks for asking, but I'm afraid I can't this time.",
        ),
        _ => (REPLY_PRESETS[index].1, REPLY_PRESETS[index].2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_acceptance_keeps_only_the_shifts_chosen_by_the_author() {
        let incoming = "Can you cover Thursday and Friday and lead training next Monday?";
        for reply in ["周五我可以值班。", "我星期四和星期五都可以。"] {
            assert_eq!(standalone(incoming, reply).unwrap().1, reply);
        }
        assert!(!changed_weekday(incoming, "周五更好。"));
        assert!(!changed_weekday("On Friday?", "我周五可以。"));
        assert!(!changed_weekday(incoming, "我每周一次。"));
        assert!(changed_weekday("Thu or Fri?", "我礼拜五可以。"));
    }

    #[test]
    fn implicit_references_keep_context_and_dates_must_be_unambiguous() {
        for text in [
            "Please send it.",
            "She’ll cover the front desk. Can Nia take over at 11?",
            "They've agreed to take the morning shift.",
            "Is that okay?",
            "我会转告她。",
            "What about this? Morning or afternoon?",
        ] {
            assert!(needs_reference(text));
        }
        assert!(!needs_reference("Please send the files by noon."));
        assert!(!needs_reference("I'll cover the front desk this morning."));
        assert_eq!(
            handover("下周二我值班。下周二之前请联系同事。").as_deref(),
            Some("下周二我值班。在那之前请联系同事。")
        );
        for text in [
            "周三或周四值班。周三之前请联系我。",
            "周二我就来。周一之前请联系同事。",
            "周一我可以。确认之前请联系同事。",
        ] {
            assert!(handover(text).is_none(), "{text}");
        }
    }

    #[test]
    fn incoming_assignments_are_not_reused_for_a_new_division_of_work() {
        let incoming = "Lou will prepare the charts. Could you send the report?";
        assert!(shared_assignment(incoming, "我来准备图表，Lou 发送报告。"));
        assert!(!shared_assignment(incoming, "我会让 Lou 发送报告。"));
        assert!(!shared_assignment(incoming, "谢谢，我会让 Lou 发送。"));
        assert!(!shared_assignment(incoming, "我来准备图表，Max 发送报告。"));
    }

    #[test]
    fn joining_someone_and_joining_tables_have_different_recipients() {
        for text in [
            "can you join us tomorrow?",
            "would you like to join the workshop?",
            "are you able to attend the briefing?",
            "may i invite you to our workshop?",
            "you are invited to join us on friday.",
            "下周三上午可以参加会议吗？",
            "请问你能来参加分享会吗？",
        ] {
            assert!(invitation(text), "{text}");
        }
        for text in [
            "could you ask Lee to join us tomorrow?",
            "can you join the tables?",
            "can we meet the sales target?",
            "can i invite you to comment on this draft?",
            "you are invited to complete a survey.",
            "我能参加你们的活动吗？",
            "小周明天能参加会议吗？",
            "你可以问问许宁能参加会议吗？",
        ] {
            assert!(!invitation(text), "{text}");
        }
    }

    #[test]
    fn attendance_preserves_the_authors_offer() {
        assert!(explicit_attendance("我能参加彩排，但演出当天我在外地。"));
        assert!(explicit_attendance(
            "我明天可以参加培训，但没办法帮忙主持。"
        ));
        for text in [
            "我能参加。",
            "我可以参加这个吗？",
            "我能参加吗？",
            "你能参加彩排吗？",
        ] {
            assert!(!explicit_attendance(text), "{text}");
        }
    }

    #[test]
    fn quantities_keep_the_context_and_clock_times_can_override_it() {
        for incoming in [
            "Could we meet on Friday at eleven?",
            "Can I call at noon?",
            "Could I come around ten?",
        ] {
            let (_, message) = standalone(incoming, "周五上午我有课，下午两点后可以。").unwrap();
            assert_eq!(message, "周五上午我有课，下午两点后可以。");
            assert!(standalone(incoming, "我有两点建议。").is_none());
        }
        let incoming = "Can we discuss this at 4 PM?";
        for text in ["我有两点建议。", "有三点需要改。", "我有一点担心。"] {
            assert!(standalone(incoming, text).is_none(), "{text}");
        }
        for text in ["三点半可以吗？", "最早十点才行。", "我 15:20 能到。"] {
            assert!(standalone(incoming, text).is_some(), "{text}");
        }
    }

    #[test]
    fn a_frequency_is_distinct_from_a_condition() {
        let yes = REPLY_PRESETS[0].1;
        for text in [
            "Can you check this once more?",
            "Could you do this once a week?",
        ] {
            assert_eq!(preset(text, yes).unwrap().1, "Sure, I can do that.");
        }
        assert!(
            preset("Can you start once Legal signs off?", yes)
                .unwrap()
                .1
                .contains("condition")
        );
    }

    #[test]
    fn alternatives_and_rescheduling_keep_the_choice_open() {
        let yes = REPLY_PRESETS[0].1;
        assert!(
            preset("Do you prefer remote or in person?", yes)
                .unwrap()
                .1
                .contains('?')
        );
        assert!(
            !preset("我们还是按原计划开会吗？", yes)
                .unwrap()
                .0
                .contains('？')
        );
        for message in [
            "Could you move the meeting notes to the archive?",
            "可以把会议记录提前发给我吗？",
        ] {
            assert!(!preset(message, yes).unwrap().1.contains("reschedule"));
        }
    }
}
