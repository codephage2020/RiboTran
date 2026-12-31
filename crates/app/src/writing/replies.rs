//! Classify the request addressed to the recipient before choosing an offline reply.
use super::{REPLY_PRESETS, schedule_context};
use crate::local_ai::{english_instructions, english_message};
use ribotran_core::terminology;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq)]
enum ForRole {
    Empty,
    SelfOnly,
    Purpose,
    Other,
}

fn parenthetical_segment(words: &[&str]) -> bool {
    matches!(
        words,
        ["myself"]
            | ["ourselves"]
            | ["personally"]
            | ["honestly"]
            | ["frankly"]
            | ["indeed"]
            | ["certainly"]
            | ["definitely"]
            | ["surely"]
            | ["clearly"]
            | ["obviously"]
            | ["basically"]
            | ["actually"]
            | ["really"]
            | ["truly"]
            | ["simply"]
            | ["naturally"]
            | ["admittedly"]
            | ["however"]
            | ["therefore"]
            | ["meanwhile"]
            | ["instead"]
            | ["for", "one"]
            | ["of", "course"]
            | ["as", "you", "know"]
            | ["in", "person"]
            | ["if", "anything"]
            | ["if", "possible"]
            | ["without", "a", "doubt"]
            | ["to", "be", "fair"]
            | ["after", "all"]
            | ["by", "the", "way"]
            | ["as", "usual"]
            | ["in", "fact"]
            | ["in", "short"]
            | ["more", "importantly"]
            | ["as", "a", "result"]
    )
}

/// Remove comma-delimited discourse insertions so they cannot split an
/// otherwise continuous subject-predicate chain. Keep first-person emphasis
/// markers so they still establish an explicit personal pickup.
fn strip_parentheticals(sentence: &str) -> String {
    let tokens: Vec<_> = sentence.unicode_word_indices().collect();
    let token_end = |index: usize| tokens[index].0 + tokens[index].1.len();
    let comma_before = |index: usize| {
        (index > 0)
            .then(|| sentence[token_end(index - 1)..tokens[index].0].rfind(','))
            .flatten()
            .map(|offset| token_end(index - 1) + offset)
    };
    let comma_after = |index: usize| {
        let start = token_end(index);
        let end = tokens
            .get(index + 1)
            .map_or(sentence.len(), |(start, _)| *start);
        sentence[start..end].find(',').map(|offset| start + offset)
    };
    let mut spans = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let Some(before) = comma_before(index) else {
            index += 1;
            continue;
        };
        let mut end = index;
        let after = loop {
            if let Some(position) = comma_after(end) {
                break Some((end, position));
            }
            end += 1;
            if end >= tokens.len() {
                break None;
            }
        };
        let Some((end, after)) = after else {
            index += 1;
            continue;
        };
        let words: Vec<_> = tokens[index..=end].iter().map(|(_, word)| *word).collect();
        if parenthetical_segment(&words) {
            let keep = matches!(
                words.as_slice(),
                ["myself"] | ["ourselves"] | ["in", "person"]
            );
            spans.push((before, tokens[index].0, token_end(end), after, keep));
            index = end + 1;
        } else {
            index += 1;
        }
    }
    if spans.is_empty() {
        return sentence.to_owned();
    }
    let mut cleaned = String::with_capacity(sentence.len());
    for (offset, character) in sentence.char_indices() {
        let blank = spans.iter().any(|&(before, start, end, after, keep)| {
            offset == before || offset == after || !keep && (start..end).contains(&offset)
        });
        cleaned.push(if blank { ' ' } else { character });
    }
    cleaned
}

fn is_adverb_word(word: &str) -> bool {
    matches!(
        word,
        "actually"
            | "almost"
            | "already"
            | "also"
            | "always"
            | "basically"
            | "certainly"
            | "clearly"
            | "currently"
            | "definitely"
            | "directly"
            | "easily"
            | "eventually"
            | "ever"
            | "finally"
            | "frankly"
            | "gladly"
            | "happily"
            | "honestly"
            | "however"
            | "immediately"
            | "indeed"
            | "just"
            | "late"
            | "merely"
            | "naturally"
            | "never"
            | "normally"
            | "obviously"
            | "often"
            | "only"
            | "personally"
            | "politely"
            | "possibly"
            | "probably"
            | "promptly"
            | "quickly"
            | "really"
            | "recently"
            | "safely"
            | "simply"
            | "sometimes"
            | "still"
            | "surely"
            | "then"
            | "therefore"
            | "truly"
            | "usually"
            | "very"
            | "well"
            | "willingly"
    ) || word.len() > 2
        && word.ends_with("ly")
        && !matches!(
            word,
            "family" | "friendly" | "likely" | "lonely" | "lovely" | "orderly" | "weekly" | "daily"
        )
}

fn passive_before(words: &[&str], lower_bound: usize, index: usize) -> bool {
    let mut cursor = index;
    while cursor > lower_bound
        && (is_adverb_word(words[cursor - 1]) || matches!(words[cursor - 1], "not" | "never"))
    {
        cursor -= 1;
    }
    cursor > lower_bound
        && matches!(
            words[cursor - 1],
            "was"
                | "were"
                | "am"
                | "is"
                | "are"
                | "be"
                | "being"
                | "been"
                | "get"
                | "got"
                | "gets"
                | "i'm"
                | "i’m"
                | "we're"
                | "we’re"
                | "you're"
                | "you’re"
                | "he's"
                | "he’s"
                | "she's"
                | "she’s"
                | "it's"
                | "it’s"
                | "they're"
                | "they’re"
        )
}

fn self_subject(word: &str) -> bool {
    matches!(
        word,
        "i" | "we"
            | "i'll"
            | "i’ll"
            | "i'd"
            | "i’d"
            | "we'll"
            | "we’ll"
            | "we'd"
            | "we’d"
            | "i'm"
            | "i’m"
            | "i've"
            | "i’ve"
            | "we're"
            | "we’re"
            | "we've"
            | "we’ve"
            | "let's"
            | "let’s"
    )
}

fn other_subject(word: &str) -> bool {
    matches!(
        word,
        "you"
            | "he"
            | "she"
            | "it"
            | "they"
            | "you'll"
            | "you’ll"
            | "you'd"
            | "you’d"
            | "you're"
            | "you’re"
            | "he'll"
            | "he’ll"
            | "he'd"
            | "he’d"
            | "he's"
            | "he’s"
            | "she'll"
            | "she’ll"
            | "she'd"
            | "she’d"
            | "she's"
            | "she’s"
            | "it'll"
            | "it’ll"
            | "it'd"
            | "it’d"
            | "it's"
            | "it’s"
            | "they'll"
            | "they’ll"
            | "they'd"
            | "they’d"
            | "they're"
            | "they’re"
    )
}

fn subject_filler(word: &str) -> bool {
    is_adverb_word(word)
        || matches!(
            word,
            "not"
                | "never"
                | "both"
                | "all"
                | "each"
                | "either"
                | "neither"
                | "myself"
                | "ourselves"
                | "himself"
                | "herself"
                | "itself"
                | "themselves"
        )
}

fn opening_quote_before(sentence: &str, limit: usize) -> Option<usize> {
    let mut single = None;
    let mut double = None;
    let mut previous = None;
    for (offset, character) in sentence.char_indices() {
        if offset >= limit {
            break;
        }
        let next = sentence[offset + character.len_utf8()..].chars().next();
        match character {
            '"' => {
                double = if double.is_some() { None } else { Some(offset) };
            }
            '“' => double = Some(offset),
            '”' => double = None,
            '‘' => single = Some(offset),
            '\'' => {
                let apostrophe = previous.is_some_and(|c: char| c.is_alphanumeric())
                    && next.is_some_and(|c| c.is_alphanumeric());
                if !apostrophe {
                    single = if single.is_some() { None } else { Some(offset) };
                }
            }
            '’' => {
                let apostrophe = previous.is_some_and(|c: char| c.is_alphanumeric())
                    && next.is_some_and(|c| c.is_alphanumeric());
                if !apostrophe {
                    single = None;
                }
            }
            _ => {}
        }
        previous = Some(character);
    }
    double.or(single)
}

fn quote_speaker_is_self(prefix: &str) -> bool {
    let words: Vec<_> = prefix.unicode_words().collect();
    let speech_verb = |word: &str| {
        matches!(
            word,
            "say"
                | "says"
                | "said"
                | "tell"
                | "tells"
                | "told"
                | "ask"
                | "asks"
                | "asked"
                | "reply"
                | "replies"
                | "replied"
                | "answer"
                | "answers"
                | "answered"
                | "write"
                | "writes"
                | "wrote"
                | "shout"
                | "shouts"
                | "shouted"
                | "whisper"
                | "whispers"
                | "whispered"
                | "explain"
                | "explains"
                | "explained"
                | "mention"
                | "mentions"
                | "mentioned"
                | "claim"
                | "claims"
                | "claimed"
                | "insist"
                | "insists"
                | "insisted"
                | "add"
                | "adds"
                | "added"
                | "note"
                | "notes"
                | "noted"
                | "warn"
                | "warns"
                | "warned"
        )
    };
    if let Some(verb) = (0..words.len())
        .rev()
        .find(|&index| speech_verb(words[index]))
    {
        if passive_before(&words, 0, verb) {
            return false;
        }
        for &word in words[..verb].iter().rev() {
            if self_subject(word) {
                return true;
            }
            if other_subject(word) {
                return false;
            }
            if subject_filler(word)
                || matches!(
                    word,
                    "a" | "an"
                        | "the"
                        | "my"
                        | "our"
                        | "your"
                        | "his"
                        | "her"
                        | "their"
                        | "this"
                        | "that"
                        | "these"
                        | "those"
                        | "some"
                        | "any"
                        | "have"
                        | "has"
                        | "had"
                        | "be"
                        | "being"
                        | "been"
                )
            {
                continue;
            }
            return false;
        }
        return false;
    }
    if prefix
        .trim_matches(|c: char| !c.is_alphanumeric())
        .is_empty()
    {
        return true;
    }
    for &word in words.iter().rev() {
        if self_subject(word) || matches!(word, "me") {
            return true;
        }
        if other_subject(word) {
            return false;
        }
        if subject_filler(word)
            || matches!(
                word,
                "a" | "an"
                    | "the"
                    | "my"
                    | "our"
                    | "your"
                    | "his"
                    | "her"
                    | "their"
                    | "this"
                    | "that"
                    | "these"
                    | "those"
                    | "some"
                    | "any"
            )
        {
            continue;
        }
        return false;
    }
    false
}

fn direct_quote_blocks(sentence: &str, collect_start: usize) -> bool {
    opening_quote_before(sentence, collect_start)
        .is_some_and(|opening| !quote_speaker_is_self(&sentence[..opening]))
}

/// Require an explicit first-person collection of a physical order. A
/// merchant may instead be collecting payments, order numbers or forms.
pub(super) fn personal_pickup(intent: &str) -> bool {
    let lower = intent.to_ascii_lowercase();
    if !lower
        .unicode_words()
        .any(|word| word == "collect" || word == "collecting")
    {
        return false;
    }
    let words_all: Vec<_> = lower.unicode_words().collect();
    let certainty_exceptions: &[&[&str]] = &[
        &["no", "doubt"],
        &["no", "problem"],
        &["not", "only"],
        &["won't", "be", "late"],
        &["won’t", "be", "late"],
        &["don't", "mind"],
        &["don’t", "mind"],
        &["isn't", "a", "problem"],
        &["isn’t", "a", "problem"],
    ];
    let nonblocking = certainty_exceptions.iter().any(|phrase| {
        words_all
            .windows(phrase.len())
            .any(|window| window == *phrase)
    });
    let may_is_month = words_all.windows(2).any(|pair| pair == ["in", "may"]);
    let uncertainty = words_all.iter().any(|word| {
        matches!(
            *word,
            "doubt"
                | "doubts"
                | "doubted"
                | "doubtful"
                | "probably"
                | "uncertain"
                | "unsure"
                | "unlikely"
                | "wish"
                | "wishes"
                | "wished"
                | "wonder"
                | "wonders"
                | "wondered"
                | "hopefully"
                | "guarantee"
                | "thought"
        )
    }) && !(may_is_month && !words_all.contains(&"might"));
    if uncertainty && !nonblocking {
        return false;
    }
    let actor = |w: &str| matches!(w, "i" | "we");
    let contraction = |w: &str| {
        matches!(
            w,
            "i'll"
                | "i’ll"
                | "i'd"
                | "i’d"
                | "we'll"
                | "we’ll"
                | "we'd"
                | "we’d"
                | "i'm"
                | "i’m"
                | "i've"
                | "i’ve"
                | "we're"
                | "we’re"
                | "we've"
                | "we’ve"
        )
    };
    let negative = |w: &str| {
        matches!(
            w,
            "not"
                | "never"
                | "no"
                | "cannot"
                | "can't"
                | "can’t"
                | "won't"
                | "won’t"
                | "wouldn't"
                | "wouldn’t"
                | "don't"
                | "don’t"
                | "doesn't"
                | "doesn’t"
                | "didn't"
                | "didn’t"
                | "shouldn't"
                | "shouldn’t"
                | "couldn't"
                | "couldn’t"
                | "mustn't"
                | "mustn’t"
                | "unable"
                | "incapable"
        ) || w.contains("n't")
            || w.contains("n’t")
    };
    let chain_word = |w: &str| {
        matches!(
            w,
            "can"
                | "could"
                | "will"
                | "would"
                | "shall"
                | "should"
                | "may"
                | "might"
                | "must"
                | "do"
                | "does"
                | "did"
                | "am"
                | "is"
                | "are"
                | "was"
                | "were"
                | "have"
                | "has"
                | "had"
                | "be"
                | "being"
                | "been"
                | "want"
                | "wants"
                | "wanted"
                | "need"
                | "needs"
                | "needed"
                | "like"
                | "likes"
                | "love"
                | "loves"
                | "prefer"
                | "rather"
                | "happy"
                | "glad"
                | "able"
                | "plan"
                | "planning"
                | "intend"
                | "intends"
                | "going"
                | "gonna"
                | "expect"
                | "expects"
                | "expected"
                | "asking"
                | "try"
                | "trying"
                | "go"
                | "goes"
                | "went"
                | "come"
                | "coming"
                | "to"
                | "and"
                | "then"
                | "which"
                | "who"
                | "whose"
                | "that"
                | "just"
                | "only"
                | "simply"
                | "still"
                | "also"
                | "finally"
                | "eventually"
                | "gladly"
                | "happily"
                | "actually"
                | "basically"
                | "certainly"
                | "clearly"
                | "definitely"
                | "frankly"
                | "honestly"
                | "indeed"
                | "naturally"
                | "obviously"
                | "personally"
                | "really"
                | "surely"
                | "truly"
                | "here"
                | "in"
                | "person"
                | "of"
                | "course"
                | "for"
                | "one"
                | "myself"
                | "ourselves"
        )
    };
    let physical = |w: &str| {
        matches!(
            w,
            "deliver"
                | "delivery"
                | "meal"
                | "meals"
                | "takeaway"
                | "take-away"
                | "takeout"
                | "take-out"
                | "food"
                | "store"
                | "shop"
                | "lunch"
                | "dinner"
                | "breakfast"
                | "pickup"
                | "restaurant"
                | "bakery"
                | "grocery"
                | "groceries"
                | "cafe"
                | "café"
                | "supermarket"
                | "market"
                | "mall"
                | "pharmacy"
                | "deli"
                | "diner"
                | "pizzeria"
                | "counter"
                | "branch"
                | "depot"
                | "warehouse"
                | "outlet"
                | "kitchen"
                | "front"
                | "desk"
                | "reception"
                | "lobby"
                | "station"
                | "locker"
                | "curbside"
                | "post"
                | "office"
                | "collection"
                | "point"
                | "parcel"
                | "parcels"
                | "package"
                | "packages"
                | "prescription"
                | "prescriptions"
                | "medicine"
                | "cake"
                | "coffee"
                | "pizza"
                | "flower"
                | "flowers"
                | "goods"
                | "item"
                | "items"
                | "hot"
                | "cold"
                | "warm"
                | "fresh"
                | "freshly"
                | "special"
                | "healthy"
                | "delicious"
                | "gourmet"
                | "spicy"
                | "whole"
                | "extra"
                | "double"
                | "medium"
                | "boxed"
                | "packed"
                | "prepared"
                | "ready"
                | "vegetarian"
                | "vegan"
                | "family"
                | "large"
                | "small"
                | "kids"
                | "kid"
        )
    };
    let order_modifier = |w: &str| {
        !matches!(
            w,
            "or" | "but"
                | "at"
                | "from"
                | "in"
                | "on"
                | "to"
                | "for"
                | "with"
                | "by"
                | "me"
                | "us"
                | "you"
                | "he"
                | "she"
                | "it"
                | "they"
                | "myself"
                | "ourselves"
                | "can"
                | "could"
                | "will"
                | "would"
                | "shall"
                | "should"
                | "may"
                | "might"
                | "must"
                | "do"
                | "does"
                | "did"
                | "am"
                | "is"
                | "are"
                | "was"
                | "were"
                | "have"
                | "has"
                | "had"
                | "be"
                | "being"
                | "been"
                | "not"
                | "never"
                | "no"
                | "please"
                | "when"
                | "if"
                | "because"
                | "so"
                | "then"
                | "which"
                | "who"
                | "whose"
                | "that"
        ) && !matches!(
            w,
            "payment"
                | "payments"
                | "invoice"
                | "invoices"
                | "bill"
                | "bills"
                | "refund"
                | "refunds"
                | "form"
                | "forms"
                | "number"
                | "numbers"
                | "confirmation"
                | "confirmations"
                | "receipt"
                | "receipts"
                | "status"
                | "details"
                | "list"
                | "summary"
                | "paperwork"
                | "document"
                | "documents"
                | "report"
                | "reports"
                | "request"
                | "requests"
                | "instruction"
                | "instructions"
        )
    };
    let neutral = |w: &str| {
        matches!(
            w,
            "a" | "an"
                | "the"
                | "my"
                | "our"
                | "your"
                | "his"
                | "her"
                | "their"
                | "this"
                | "that"
                | "these"
                | "those"
                | "some"
                | "any"
                | "one"
                | "two"
                | "three"
                | "four"
                | "five"
                | "both"
                | "of"
                | "just"
                | "only"
        )
    };
    let self_word = |w: &str| matches!(w, "me" | "myself" | "us" | "ourselves");
    let purpose_for_object = |words: &[&str]| {
        words.iter().any(|word| {
            matches!(
                *word,
                "customer"
                    | "customers"
                    | "client"
                    | "clients"
                    | "team"
                    | "office"
                    | "company"
                    | "lunch"
                    | "dinner"
                    | "breakfast"
                    | "shipping"
                    | "parking"
                    | "now"
            )
        })
    };
    let organization = |w: &str| {
        let w = w
            .strip_suffix("'s")
            .or_else(|| w.strip_suffix("’s"))
            .unwrap_or(w);
        matches!(
            w,
            "team"
                | "department"
                | "company"
                | "office"
                | "client"
                | "clients"
                | "group"
                | "staff"
                | "workplace"
        )
    };
    let personal_relation = |w: &str| {
        let w = w
            .strip_suffix("'s")
            .or_else(|| w.strip_suffix("’s"))
            .unwrap_or(w);
        matches!(
            w,
            "parent"
                | "parents"
                | "colleague"
                | "colleagues"
                | "coworker"
                | "coworkers"
                | "boss"
                | "roommate"
                | "roommates"
                | "flatmate"
                | "flatmates"
                | "classmate"
                | "classmates"
                | "sister"
                | "brother"
                | "mother"
                | "father"
                | "mom"
                | "mum"
                | "dad"
                | "friend"
                | "friends"
                | "neighbor"
                | "neighbour"
                | "partner"
                | "spouse"
                | "wife"
                | "husband"
                | "son"
                | "daughter"
                | "child"
                | "children"
                | "family"
                | "guest"
                | "guests"
                | "aunt"
                | "uncle"
                | "cousin"
                | "boyfriend"
                | "girlfriend"
        )
    };
    let event = |w: &str| {
        matches!(
            w,
            "lunch"
                | "dinner"
                | "breakfast"
                | "brunch"
                | "meal"
                | "meeting"
                | "party"
                | "event"
                | "appointment"
                | "celebration"
                | "gathering"
                | "picnic"
                | "trip"
                | "visit"
                | "call"
                | "review"
                | "session"
                | "interview"
                | "presentation"
                | "conference"
                | "shopping"
                | "workshop"
                | "training"
                | "class"
                | "photo"
                | "photos"
                | "photoshoot"
                | "birthday"
                | "anniversary"
                | "wedding"
                | "project"
                | "fun"
                | "convenience"
                | "work"
                | "errand"
                | "errands"
                | "collection"
                | "delivery"
                | "pickup"
                | "takeout"
                | "shipping"
                | "parking"
                | "tip"
        )
    };
    let time_word = |w: &str| {
        matches!(
            w,
            "monday"
                | "tuesday"
                | "wednesday"
                | "thursday"
                | "friday"
                | "saturday"
                | "sunday"
                | "january"
                | "february"
                | "march"
                | "april"
                | "may"
                | "june"
                | "july"
                | "august"
                | "september"
                | "october"
                | "november"
                | "december"
                | "today"
                | "tomorrow"
                | "tonight"
                | "now"
                | "later"
                | "christmas"
                | "thanksgiving"
                | "halloween"
                | "easter"
        )
    };
    let merge = |left: ForRole, right: ForRole| match (left, right) {
        (ForRole::Other, _) | (_, ForRole::Other) => ForRole::Other,
        (ForRole::Purpose, _) | (_, ForRole::Purpose) => ForRole::Purpose,
        (ForRole::SelfOnly, _) | (_, ForRole::SelfOnly) => ForRole::SelfOnly,
        _ => ForRole::Empty,
    };
    for lower_sentence in lower.split(['.', '!', '?', ';', '\n']) {
        let sentence = strip_parentheticals(lower_sentence);
        let items: Vec<_> = sentence.unicode_word_indices().collect();
        if !items.iter().any(|(_, word)| {
            physical(word)
                || matches!(
                    *word,
                    "noon" | "midday" | "morning" | "afternoon" | "evening"
                )
        }) {
            continue;
        }
        let words: Vec<_> = items.iter().map(|(_, word)| *word).collect();
        let classify = |segment: &[&str]| {
            if segment.is_empty() {
                return ForRole::Empty;
            }
            if purpose_for_object(segment) && !segment.iter().any(|word| personal_relation(word)) {
                return ForRole::Purpose;
            }
            let has_purpose = segment
                .iter()
                .any(|word| event(word) || organization(word) || physical(word));
            let possessive_other = segment.iter().any(|word| {
                (word.ends_with("'s") || word.ends_with("’s"))
                    && !organization(word)
                    && !event(word)
            });
            let personal_other = segment.iter().any(|word| personal_relation(word));
            if has_purpose {
                let beneficiary_other = segment.iter().any(|word| personal_relation(word))
                    && !segment.iter().any(|word| matches!(*word, "with" | "and"));
                return if possessive_other || (personal_other && beneficiary_other) {
                    ForRole::Other
                } else {
                    ForRole::Purpose
                };
            }
            if personal_other
                && !segment
                    .iter()
                    .any(|word| matches!(*word, "with" | "and") || physical(word))
            {
                return ForRole::Other;
            }
            if segment.iter().any(|word| physical(word)) {
                return ForRole::Purpose;
            }
            if segment.iter().any(|word| self_word(word))
                && segment
                    .iter()
                    .all(|word| self_word(word) || neutral(word) || time_word(word))
            {
                return ForRole::SelfOnly;
            }
            if segment.iter().any(|word| time_word(word))
                && segment.iter().all(|word| time_word(word) || neutral(word))
            {
                return ForRole::Purpose;
            }
            ForRole::Other
        };
        let role_at = |start: usize| {
            let mut role = ForRole::Empty;
            let mut segment_start = start + 1;
            let mut index = start + 1;
            while index < words.len() {
                let word = words[index];
                if actor(word)
                    || contraction(word)
                    || matches!(
                        word,
                        "at" | "from"
                            | "in"
                            | "on"
                            | "by"
                            | "with"
                            | "after"
                            | "before"
                            | "until"
                            | "to"
                            | "when"
                            | "if"
                            | "because"
                            | "so"
                            | "but"
                            | "then"
                            | "he"
                            | "she"
                            | "they"
                            | "you"
                            | "please"
                    )
                {
                    break;
                }
                if matches!(word, "and" | "or" | "nor") {
                    if words
                        .get(index + 1)
                        .is_some_and(|next| actor(next) || contraction(next))
                    {
                        break;
                    }
                    role = merge(role, classify(&words[segment_start..index]));
                    segment_start = index + 1;
                }
                index += 1;
            }
            merge(role, classify(&words[segment_start..index]))
        };
        for (collect, word) in words.iter().enumerate() {
            if !matches!(*word, "collect" | "collecting") {
                continue;
            }
            let mut order = None;
            let mut physical_object = None;
            if words
                .get(collect + 1)
                .is_some_and(|word| matches!(*word, "my" | "our" | "the" | "this" | "an" | "a"))
            {
                let last = (collect + 9).min(words.len() - 1);
                for candidate in (collect + 2)..=last {
                    let word = words[candidate];
                    if word == "order"
                        || matches!(
                            word,
                            "food"
                                | "lunch"
                                | "dinner"
                                | "breakfast"
                                | "meal"
                                | "groceries"
                                | "grocery"
                                | "pizza"
                                | "cake"
                        )
                    {
                        if words[collect + 2..candidate]
                            .iter()
                            .all(|word| order_modifier(word))
                        {
                            if word == "order" {
                                order = Some(candidate);
                            } else {
                                physical_object = Some(candidate);
                            }
                        }
                        break;
                    }
                    if !order_modifier(word) {
                        break;
                    }
                }
            }
            let object = match (order, physical_object) {
                (Some(order), _) => {
                    if words.get(order + 1).is_some_and(|word| {
                        matches!(
                            *word,
                            "number"
                                | "numbers"
                                | "form"
                                | "forms"
                                | "confirmation"
                                | "confirmations"
                                | "receipt"
                                | "receipts"
                                | "details"
                                | "status"
                                | "list"
                                | "summary"
                                | "payment"
                                | "payments"
                                | "invoice"
                                | "invoices"
                                | "paperwork"
                                | "document"
                                | "documents"
                                | "report"
                                | "reports"
                                | "request"
                                | "requests"
                                | "instruction"
                                | "instructions"
                        )
                    }) {
                        continue;
                    }
                    order
                }
                (None, Some(object)) => object,
                (None, None) => continue,
            };
            let collect_start = items[collect].0;
            if direct_quote_blocks(&sentence, collect_start) {
                continue;
            }
            let mut boundary = sentence[..collect_start]
                .rfind([':', ';'])
                .or_else(|| {
                    sentence[..collect_start].rfind(',').filter(|&index| {
                        !sentence[index + 1..]
                            .unicode_words()
                            .next()
                            .is_some_and(|word| matches!(word, "which" | "who" | "whose" | "that"))
                    })
                })
                .map(|index| index + 1)
                .unwrap_or(0);
            for index in 0..collect {
                let starts_new_clause = matches!(words[index], "and" | "but" | "so" | "then")
                    || matches!(words[index], "because" | "since")
                        && words
                            .get(index + 1)
                            .is_some_and(|word| actor(word) || contraction(word));
                if starts_new_clause {
                    let next_is_actor = words
                        .get(index + 1)
                        .is_some_and(|word| actor(word) || contraction(word))
                        || words.get(index + 1) == Some(&"let")
                            && words
                                .get(index + 2)
                                .is_some_and(|word| matches!(*word, "me" | "us"))
                        || words
                            .get(index + 1)
                            .is_some_and(|word| matches!(*word, "let's" | "let’s"));
                    if next_is_actor {
                        boundary = boundary.max(items[index + 1].0);
                    }
                }
            }
            let mut clause_start = items
                .iter()
                .position(|(start, _)| *start >= boundary)
                .unwrap_or(collect);
            if clause_start >= collect {
                continue;
            }
            if !words[clause_start..collect]
                .iter()
                .any(|word| actor(word) || contraction(word) || matches!(*word, "let's" | "let’s"))
                && words[clause_start..collect]
                    .iter()
                    .all(|word| chain_word(word) || self_word(word))
                && let Some(previous) = (0..clause_start).rev().find(|&index| {
                    (actor(words[index]) || contraction(words[index]))
                        && words[index + 1..collect]
                            .iter()
                            .all(|word| chain_word(word) || self_word(word))
                })
            {
                clause_start = previous;
            }
            let mut explicit_self =
                words[clause_start..collect]
                    .iter()
                    .enumerate()
                    .any(|(index, word)| {
                        matches!(*word, "myself" | "ourselves")
                            || *word == "personally"
                            || *word == "alone"
                            || *word == "own"
                            || *word == "help" && words.get(clause_start + index + 1) == Some(&"at")
                            || *word == "in"
                                && words.get(clause_start + index + 1) == Some(&"person")
                    });
            if !explicit_self {
                for tail in object + 1..words.len() {
                    if matches!(words[tail], "and" | "but" | "so" | "then") {
                        break;
                    }
                    if matches!(words[tail], "myself" | "ourselves")
                        || matches!(words[tail], "personally" | "alone" | "own")
                        || words[tail] == "in" && words.get(tail + 1) == Some(&"person")
                    {
                        explicit_self = true;
                        break;
                    }
                }
            }
            let for_block = |index: usize, word: &&str| {
                if index <= collect || index == 0 || clause_start >= index {
                    return false;
                }
                let infinitive_subject = words[clause_start..index].contains(&"me")
                    && words[clause_start..index].contains(&"to")
                    && words[(index + 1).min(collect)..collect].is_empty();
                if infinitive_subject {
                    return false;
                }
                if matches!(words[index - 1], "and" | "but" | "so" | "then")
                    || sentence[items[index - 1].0..items[index].0]
                        .trim_start()
                        .starts_with(';')
                {
                    return false;
                }
                let relative_clause = words[..index].iter().rev().any(|previous| {
                    matches!(*previous, "which" | "who" | "whose" | "that")
                        || sentence[items[index - 1].0..items[index].0]
                            .trim_start()
                            .starts_with(',')
                            && matches!(
                                words.get(index + 1),
                                Some(&"which" | &"who" | &"whose" | &"that")
                            )
                });
                if relative_clause {
                    return false;
                }
                *word == "for"
                    && !(words.get(index + 1) == Some(&"me")
                        && words.get(index + 2).is_none_or(|next| *next == "to"))
                    && {
                        let follow = &words[index + 1..(index + 5).min(words.len())];
                        let possessive_other = follow.iter().any(|token| {
                            (token.ends_with("'s") || token.ends_with("’s"))
                                && !organization(token)
                                && !event(token)
                        });
                        !purpose_for_object(follow) || possessive_other
                    }
                    && !(words.get(index + 1) == Some(&"one")
                        && words.get(index + 2).is_some_and(|next| {
                            actor(next)
                                || contraction(next)
                                || matches!(
                                    *next,
                                    "will"
                                        | "would"
                                        | "can"
                                        | "could"
                                        | "shall"
                                        | "should"
                                        | "must"
                                        | "am"
                                        | "is"
                                        | "are"
                                        | "have"
                                        | "has"
                                )
                        }))
                    && role_at(index) == ForRole::Other
            };
            let for_blocked = words
                .iter()
                .enumerate()
                .any(|(index, word)| for_block(index, word));
            let prefix_for_beneficiary =
                (clause_start..collect).any(|index| for_block(index, &words[index]));
            let fronted_for_beneficiary = (0..clause_start).any(|index| {
                words[index] == "for"
                    && !purpose_for_object(&words[index + 1..(index + 5).min(words.len())])
                    && role_at(index) == ForRole::Other
            });
            let has_physical_claim = words[object + 1..]
                .iter()
                .any(|word| physical(word) || neutral(word));
            if (!explicit_self && !has_physical_claim)
                || for_blocked
                || prefix_for_beneficiary
                || fronted_for_beneficiary
            {
                continue;
            }

            let may_is_month = words_all.windows(2).any(|pair| pair == ["in", "may"]);
            if words[clause_start..collect]
                .iter()
                .enumerate()
                .any(|(index, word)| {
                    if *word == "may" && may_is_month {
                        return false;
                    }
                    if !negative(word) {
                        return false;
                    }
                    let position = clause_start + index;
                    !(nonblocking
                        || matches!(*word, "can't" | "can’t" | "cannot")
                            && words.get(position + 1) == Some(&"wait")
                            && words[position + 2..collect].contains(&"to"))
                })
            {
                continue;
            }

            let mut first_at: Option<usize> = None;
            let mut other_at: Option<usize> = None;
            let control = |w: &str| {
                matches!(
                    w,
                    "ask"
                        | "asks"
                        | "asked"
                        | "asking"
                        | "tell"
                        | "tells"
                        | "told"
                        | "invite"
                        | "invites"
                        | "invited"
                        | "remind"
                        | "reminds"
                        | "reminded"
                        | "allow"
                        | "allows"
                        | "allowed"
                        | "permit"
                        | "permits"
                        | "permitted"
                        | "want"
                        | "wants"
                        | "wanted"
                        | "need"
                        | "needs"
                        | "needed"
                        | "require"
                        | "requires"
                        | "required"
                        | "force"
                        | "forces"
                        | "forced"
                        | "order"
                        | "orders"
                        | "ordered"
                        | "instruct"
                        | "instructs"
                        | "instructed"
                        | "encourage"
                        | "encourages"
                        | "encouraged"
                        | "urge"
                        | "urges"
                        | "urged"
                        | "like"
                        | "prefer"
                        | "expect"
                        | "expects"
                        | "expected"
                )
            };
            let matched_control_object = |word: &str, index: usize| -> bool {
                control(word)
                    && !passive_before(&words, clause_start, index)
                    && ((index + 1..collect)
                        .find(|&cursor| words[cursor] == "to")
                        .filter(|&to| to - index <= 4)
                        .is_some_and(|to| {
                            words[to + 1..collect]
                                .iter()
                                .all(|word| chain_word(word) || physical(word) || neutral(word))
                        })
                        || matches!(
                            word,
                            "let"
                                | "have"
                                | "has"
                                | "had"
                                | "make"
                                | "makes"
                                | "made"
                                | "help"
                                | "helps"
                                | "helped"
                                | "like"
                                | "prefer"
                                | "expect"
                                | "expects"
                                | "want"
                                | "wants"
                                | "ask"
                                | "asked"
                                | "asking"
                        ))
            };
            let mut passive_agent = vec![false; words.len()];
            for index in clause_start..collect {
                if control(words[index]) && passive_before(&words, clause_start, index) {
                    if let Some(to) = ((index + 1)..collect)
                        .find(|&cursor| words[cursor] == "to")
                        .filter(|&to| to - index <= 8)
                    {
                        for slot in passive_agent.iter_mut().take(to).skip(index + 1) {
                            *slot = true;
                        }
                    } else {
                        passive_agent[index] = true;
                    }
                }
            }
            let passive_ask_by = (clause_start..collect).any(|index| {
                matches!(words[index], "asked" | "told")
                    && passive_before(&words, clause_start, index)
                    && (words[index + 1..collect].contains(&"by")
                        || words[index + 1..collect].iter().any(|word| control(word)))
            });
            let active_asking_first = (clause_start..collect)
                .any(|index| words[index] == "asking" && words[index + 1..collect].contains(&"me"));
            let nonblocking_for_me = (clause_start..collect)
                .any(|index| words[index] == "for" && words.get(index + 1) == Some(&"me"));
            let infinitive_subject = (clause_start..collect).any(|index| {
                words[index] == "to"
                    && words[clause_start..index].contains(&"me")
                    && words[clause_start..index]
                        .iter()
                        .all(|word| !actor(word) && !contraction(word))
                    && words[clause_start..index].iter().any(|word| {
                        matches!(
                            *word,
                            "problem" | "doubt" | "harm" | "issue" | "trouble" | "difficulty"
                        )
                    })
            });
            for index in clause_start..collect {
                let word = words[index];
                if passive_agent[index]
                    && !self_word(words[index])
                    && !passive_ask_by
                    && !active_asking_first
                {
                    continue;
                }
                if passive_agent[index] && self_word(word) {
                    let by_agent = words[(index + 1)..collect]
                        .iter()
                        .take_while(|word| **word != "to")
                        .any(|word| *word == "by");
                    if passive_ask_by || active_asking_first || !by_agent {
                        first_at = Some(index);
                    }
                }
                if word == "let"
                    && words
                        .get(index + 1)
                        .is_some_and(|word| matches!(*word, "me" | "us"))
                {
                    first_at = Some(index + 1);
                }
                if matches!(word, "you" | "he" | "she" | "it" | "they")
                    && !matched_control_object(word, index)
                    && !passive_ask_by
                {
                    other_at = Some(index);
                }
                if (actor(word) || contraction(word) || matches!(word, "let's" | "let’s"))
                    && (!passive_agent[index] || passive_ask_by || active_asking_first)
                    && (nonblocking
                        || nonblocking_for_me
                        || !words[clause_start..index].iter().any(|word| negative(word)))
                    && !(passive_agent[index]
                        && words[(index + 1)..collect]
                            .iter()
                            .take_while(|word| !matches!(**word, "to"))
                            .any(|word| matches!(*word, "by")))
                {
                    first_at = Some(index);
                }
                if chain_word(word)
                    && !matches!(word, "to" | "and" | "then")
                    && !matched_control_object(word, index)
                    && (!passive_ask_by
                        || (clause_start..index).any(|cursor| {
                            matches!(words[cursor], "asked" | "told")
                                && passive_before(&words, clause_start, cursor)
                        }))
                {
                    let mut previous = index;
                    while previous > clause_start
                        && chain_word(words[previous - 1])
                        && !matches!(words[previous - 1], "to" | "and" | "then")
                    {
                        previous -= 1;
                    }
                    if previous > clause_start {
                        let candidate = words[previous - 1];
                        if (actor(candidate) || contraction(candidate))
                            && !(passive_ask_by
                                && (clause_start..previous).any(|cursor| {
                                    matches!(words[cursor], "asked" | "told")
                                        && passive_before(&words, clause_start, cursor)
                                }))
                            && (nonblocking
                                || nonblocking_for_me
                                || !words[clause_start..previous]
                                    .iter()
                                    .any(|word| negative(word)))
                            && !matched_control_object(candidate, previous - 1)
                        {
                            first_at = Some(previous - 1);
                        } else if !(passive_ask_by
                            && (words[clause_start..previous].contains(&"by")
                                || words[clause_start..previous]
                                    .iter()
                                    .any(|word| control(word))))
                            && !(actor(candidate) || contraction(candidate))
                            && !nonblocking
                            && !self_word(candidate)
                            && (personal_relation(candidate)
                                || matches!(candidate, "you" | "he" | "she" | "it" | "they"))
                            && !matched_control_object(candidate, previous - 1)
                        {
                            other_at = Some(previous - 1);
                        }
                    }
                }
                if infinitive_subject && word == "to" && first_at.is_none() {
                    first_at = words[clause_start..index]
                        .iter()
                        .rposition(|token| self_word(token))
                        .map(|offset| clause_start + offset);
                }
                if control(word)
                    && !passive_before(&words, clause_start, index)
                    && let Some(to) = ((index + 1)..collect)
                        .find(|&cursor| words[cursor] == "to")
                        .filter(|&to| to - index <= 4)
                    && words[to + 1..collect]
                        .iter()
                        .all(|word| chain_word(word) || physical(word) || neutral(word))
                {
                    let object = &words[index + 1..to];
                    if let Some(me) = object
                        .iter()
                        .position(|word| matches!(*word, "me" | "us" | "myself" | "ourselves"))
                    {
                        first_at = Some(index + 1 + me);
                    } else if !object.is_empty() {
                        other_at = Some(index + 1);
                    }
                }
                if matches!(word, "send" | "get")
                    && !passive_before(&words, clause_start, index)
                    && let Some(agent) =
                        (index + 1..collect).find(|&cursor| personal_relation(words[cursor]))
                {
                    other_at = Some(agent);
                }
                if matches!(
                    word,
                    "let"
                        | "have"
                        | "has"
                        | "had"
                        | "make"
                        | "makes"
                        | "made"
                        | "help"
                        | "helps"
                        | "helped"
                        | "like"
                        | "prefer"
                        | "expect"
                        | "expects"
                        | "want"
                        | "wants"
                        | "ask"
                        | "asked"
                ) {
                    let object = &words[index + 1..collect];
                    if !object.is_empty()
                        && object.len() <= 3
                        && object.iter().all(|word| {
                            !matches!(
                                *word,
                                "to" | "and"
                                    | "or"
                                    | "at"
                                    | "from"
                                    | "in"
                                    | "on"
                                    | "by"
                                    | "with"
                                    | "for"
                                    | "can"
                                    | "could"
                                    | "will"
                                    | "would"
                                    | "not"
                                    | "never"
                            )
                        })
                    {
                        if let Some(me) = object
                            .iter()
                            .position(|word| matches!(*word, "me" | "us" | "myself" | "ourselves"))
                        {
                            first_at = Some(index + 1 + me);
                        } else if object
                            .iter()
                            .any(|word| matches!(*word, "me" | "us" | "myself" | "ourselves"))
                        {
                            first_at = Some(index + 1);
                        } else if !nonblocking {
                            other_at = Some(index + 1);
                        }
                    }
                }
            }
            if first_at.is_some()
                && other_at.is_none_or(|other| first_at.unwrap() >= other)
                && (!passive_agent[first_at.unwrap()] || passive_ask_by || active_asking_first)
            {
                return true;
            }
        }
    }
    false
}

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
            terminology::Dates::chinese(intent).append_clock_hint(&mut rules);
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
    fn first_person_pickup_is_distinct_from_collecting_for_the_shop() {
        for intent in [
            "If delivery is late, I can collect the order myself at noon.",
            "Can we collect our order in person at the shop?",
            "I will collect my order myself from the bakery at seven.",
            "If delivery is late, I'll collect my order myself at noon.",
            "I’ll collect our order in person at the shop.",
            "I can just collect the order myself at the bakery.",
            "We will still collect our order in person at the bakery.",
            "I can collect the order myself at the restaurant for lunch.",
            "I'll collect our order in person at the bakery for dinner.",
            "I would like to collect the order myself at the shop.",
            "I want to collect the order in person at the bakery.",
            "Please let me collect the order myself at the store.",
            "I can collect the order myself at the shop for myself.",
            "I can collect the order myself at the shop for me.",
            "I can collect the order myself at the store for a team lunch.",
            "I can collect the order myself at the store for a client meeting.",
            "I can collect the order myself at the store for the office party.",
            "I can collect the order myself at the store for my team's lunch.",
            "I can collect the order myself at the shop for a team workshop.",
            "I can collect the order myself at the shop for a team-building session.",
            "I can go and collect the order myself at the shop.",
            "I can finally collect the order myself at the shop.",
            "For lunch, I can collect the order myself at the shop.",
            "I can collect the order at the shop in person.",
            "I can collect the order from the bakery myself at seven.",
            "I'll collect the order at the restaurant myself.",
            "I can collect my order at the store in person.",
            "I can collect the order myself at the shop instead of the courier.",
            "I can't drive, but I can collect the order myself at the shop.",
            "Let me collect the order myself at the shop.",
            "Let us collect the order ourselves at the shop.",
            "I don't need help because I can collect the order myself at the shop.",
            "I'll bring a bag and collect the order myself at the shop.",
            "I can stop by the shop to collect the order myself.",
            "I can collect the food order myself at the restaurant.",
            "I myself will collect the order at the shop.",
            "I, myself, will collect the order at the shop.",
            "My sister asked me to collect the order myself at the shop.",
            "My sister wants me to collect the order myself at the shop.",
            "My sister told me to go and collect the order myself at the shop.",
            "I can collect the order myself at the shop for my team.",
            "Otherwise I can collect the order myself at noon.",
            "I can't wait to collect the order myself at the shop.",
            "I can collect the hot food order myself at the restaurant.",
            "I can collect the hot and fresh lunch order myself at the shop.",
        ] {
            assert!(personal_pickup(intent), "{intent}");
        }
        for intent in [
            "Our courier will collect the order in person at the store.",
            "I can collect the order myself for my sister at the shop.",
            "I can collect the order number myself at the store.",
            "I can collect the order myself. Please confirm payment at the store.",
            "The customer can collect the order in person at the bakery.",
            "We collect the order forms at the shop.",
            "I can collect the order myself.",
            "I'll collect the order myself for my sister at the shop.",
            "I can collect the order myself for David at the shop.",
            "I can collect the order myself for my roommate at the shop.",
            "For David, I can collect the order myself at the shop.",
            "For my sister, I can collect the order myself at the shop.",
            "I can collect the order myself at the shop for me and my sister.",
            "I can collect the order myself at the shop for my sister's lunch.",
            "I can wait outside, and my sister can collect the order in person at the shop.",
            "I don't think I can collect the order myself at noon at the shop.",
            "I don't know if I can collect the order myself at the shop.",
            "I can ask the courier to collect the order myself at the shop.",
            "I doubt I can collect the order myself at the shop.",
            "I'm doubtful I can collect the order myself at the shop.",
            "I wonder if I can collect the order myself at the shop.",
            "I wish I could collect the order myself at the shop.",
        ] {
            assert!(!personal_pickup(intent), "{intent}");
        }
    }

    #[test]
    fn pickup_tracks_the_collecting_actor_through_complex_grammar() {
        for intent in [
            "I, personally, will collect the order myself at the shop.",
            "I, for one, will collect the order myself at the shop.",
            "I, of course, will collect the order myself at the shop.",
            "I, as you know, will collect the order myself at the shop.",
            "I, in person, will collect the order myself at the shop.",
            "I was asked by my sister to collect the order myself at the shop.",
            "I was told by my sister to collect the order myself at the shop.",
            "My sister asked me whether I could collect the order myself at the shop.",
            "The restaurant asked us to collect the order ourselves at noon.",
            "I think I can collect the order myself at the shop.",
            "I said, 'I will collect the order myself at the shop.'",
            "I've been asked by my sister to collect the order myself at the shop.",
            "I can collect the large vegetarian family meal order myself at the restaurant.",
            "I can collect the special vegetarian lunch order myself at the restaurant.",
            "I can collect the large hot vegetarian food order myself at the restaurant.",
            "I can collect the freshly prepared meal order myself at the restaurant.",
            "I can collect the small vegetarian boxed lunch order myself at the bakery.",
            "I told myself to collect the order myself at the shop.",
            "I for one will collect the order myself at the shop.",
            "Maybe I can collect the order myself at the shop.",
            "Maybe, I can collect the order myself at the shop.",
            "Perhaps I can collect the order myself at the shop.",
            "I might collect the order myself at the shop.",
            "I may collect the order myself at the shop.",
            "I could possibly collect the order myself at the shop.",
        ] {
            assert!(personal_pickup(intent), "{intent}");
        }
        for intent in [
            "My sister said, 'I will collect the order myself at the shop.'",
            "My sister told me, 'I will collect the order myself at the shop.'",
            "My sister said she would collect the order at the shop.",
            "My sister told me that she would collect the order at the shop.",
            "My sister asked whether she could collect the order at the shop.",
            "The restaurant told the courier to collect the order in person at noon.",
            "My sister asked the courier to collect the order in person at noon.",
            "I'm not sure I can collect the order myself at the shop.",
            "I have doubts about whether I can collect the order myself at the shop.",
            "It is doubtful that I can collect the order myself at the shop.",
            "I am uncertain I can collect the order myself at the shop.",
            "There is no guarantee I can collect the order myself at the shop.",
            "I can't guarantee I can collect the order myself at the shop.",
            "I can have the courier collect the order myself at the shop.",
            "I can let my sister collect the order myself at the shop.",
        ] {
            assert!(!personal_pickup(intent), "{intent}");
        }
    }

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
