//! Resolve common ambiguities only when the message supplies a domain.
//! Keep the author's words intact, including proper names and quotations.
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn english_hints(source: &str, rules: &mut String) {
    if source.contains("车票")
        && ![
            "火车", "列车", "高铁", "动车", "铁路", "地铁", "客车", "大巴", "汽车", "公交", "巴士",
            "停车", "卧铺",
        ]
        .iter()
        .any(|mode| source.contains(mode))
    {
        rules.push_str(" Use the word ticket for 车票 and leave the mode of travel unspecified.");
    }
    // “一次” counts the entitlement. “第一次”, “上一次” and “一次性”
    // instead describe order, a past event or the nature of the payment.
    if source.contains("一次")
        && source
            .split(['，', '。', '；', ',', ';', '\n'])
            .any(|clause| {
                ["免费", "免手续费", "免收", "免服务费"]
                    .iter()
                    .any(|w| clause.contains(w))
                    && clause.split_once("一次").is_some_and(|(before, after)| {
                        !before.ends_with(['第', '上', '下', '每', '这', '那', '再', '又'])
                            && !after.starts_with('性')
                    })
            })
    {
        rules.push_str(" Preserve the exact number of free changes or services, using generic words for unspecified items.");
    }
}

fn garment(word: &str) -> bool {
    matches!(
        word.strip_suffix('s').unwrap_or(word),
        "shirt" | "trouser" | "jacket" | "skirt" | "coat" | "pant" | "blouse" | "sweater"
    ) || matches!(word, "dress" | "dresses")
}

pub(super) fn chinese_hints(source: &str, lower: &str, rules: &mut String) {
    if !["navy ", "size label", "placement test"]
        .iter()
        .any(|s| lower.contains(s))
    {
        return;
    }
    let words: Vec<_> = lower.unicode_words().collect();
    let has = |terms: &[&str]| words.iter().any(|w| terms.contains(w));
    let retail = has(&["size", "cost", "costs", "stock"]);
    let uniform = has(&[
        "captain", "crew", "military", "uniform", "uniforms", "sailor", "sailors", "fleet",
        "naval", "officer", "officers", "war", "army", "marines", "admiral", "arms",
    ]);
    if retail && !uniform && words.iter().any(|w| garment(w)) {
        let mut hints = Vec::new();
        let colour = source.unicode_word_indices().any(|(i, word)| {
            word.eq_ignore_ascii_case("navy")
                && source[i + word.len()..]
                    .trim_start()
                    .unicode_words()
                    .next()
                    .is_some_and(garment)
        });
        if colour {
            hints.push("navy 指深蓝色");
        }
        if lower.split(['.', '!', '?', ';', ',', '\n']).any(|clause| {
            (colour || clause.unicode_words().any(garment))
                && clause
                    .unicode_words()
                    .zip(clause.unicode_words().skip(1))
                    .any(|(a, b)| a == "size" && matches!(b, "label" | "labels"))
        }) {
            hints.push("size labels 指尺码标签");
        }
        if !hints.is_empty() {
            rules.push_str(&format!("服装用语中，{}。", hints.join("，")));
        }
    }

    // Job placement, Advanced Placement and equipment positioning can
    // appear in school correspondence as well.
    if has(&["class", "classes", "term", "semester", "course", "language"])
        && has(&[
            "students", "student", "level", "levels", "term", "semester", "course",
        ])
        && !has(&[
            "employment",
            "recruitment",
            "career",
            "internship",
            "advanced",
            "jobs",
            "job",
        ])
        && words.windows(2).enumerate().any(|(i, w)| {
            if !matches!(w, ["placement", "test" | "tests"]) {
                return false;
            }
            let before = &words[..i];
            let after = &words[i + 2..];
            let standalone = before.is_empty()
                || lower.contains("“placement test")
                || lower.contains("\"placement test")
                || before.last().is_some_and(|word| {
                    [
                        "a", "the", "your", "my", "our", "one", "two", "three", "this", "their",
                        "language",
                    ]
                    .contains(word)
                        || word.parse::<u16>().is_ok()
                });
            standalone
                && match after {
                    ["on", ..] => false,
                    ["for", ..] => after.iter().take(4).any(|w| {
                        ["course", "students", "student", "levels", "language"].contains(w)
                    }),
                    _ => true,
                }
        })
    {
        rules.push_str("教学中的 placement test 指分班测试。");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn zh(text: &str) -> String {
        let mut hints = String::new();
        chinese_hints(text, &text.to_ascii_lowercase(), &mut hints);
        hints
    }

    #[test]
    fn reserve_domain_terms_for_their_meaning_in_context() {
        assert_eq!(
            zh("The navy jackets have new size labels."),
            "服装用语中，navy 指深蓝色，size labels 指尺码标签。"
        );
        assert_eq!(
            zh("Navy jackets have new size labels."),
            "服装用语中，navy 指深蓝色，size labels 指尺码标签。"
        );
        assert_eq!(
            zh("How much does the navy dress cost?"),
            "服装用语中，navy 指深蓝色。"
        );
        assert_eq!(
            zh("The skirt has no size label."),
            "服装用语中，size labels 指尺码标签。"
        );
        assert!(zh("Students take two placement tests each term.").contains("分班测试"));
        for source in [
            "Navy jackets for the exhibition.",
            "All the navy coats from the war were black.",
            "The price of the navy coats of arms is unclear.",
            "These navy jackets belonged to a retired admiral.",
            "Students can run the placement test on the class projector this term.",
            "Ask each student to run a placement test for the class projector this semester.",
            "The navy jackets are part of a military uniform.",
            "The navy commissioned some coats.",
            "The captain ordered navy shirts for his crew.",
            "Each jar has a size label.",
            "We also sell shirts. Each jar has a size label.",
            "The size of the label on that shirt is wrong.",
            "Two students took the Advanced Placement test last term.",
            "Check projector placement tests in the language class.",
            "The placement test takes place at the employment centre next semester.",
        ] {
            assert!(zh(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn clarify_only_unspecified_tickets_and_explicit_free_allowances() {
        for (source, note) in [
            ("车票还在。", "ticket"),
            ("买两张车票。", "ticket"),
            ("每个账户可以免费换一次。", "free"),
            ("改一次地址免手续费。", "free"),
        ] {
            let mut rules = String::new();
            english_hints(source, &mut rules);
            assert!(rules.contains(note), "{source}");
        }
        for source in [
            "汽车票和火车票。",
            "地铁车票。",
            "这张车票是高铁的。",
            "帮我换公交车票。",
            "第一次免费。",
            "每一次都免费。",
            "免费试用一次性手套。",
            "上一次免费。",
            "她想改一次日期，原本周五免费。",
        ] {
            let mut rules = String::new();
            english_hints(source, &mut rules);
            assert!(rules.is_empty(), "{source}");
        }
    }
}
