//! Optional English translation preference. Apply before restoring the user's
//! own words. Only unambiguous, lower-case prose is eligible for substitution.
use super::{Lang, LazyLock, PROTECTED, Regex, terminology};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnglishSpelling {
    #[default]
    Original,
    American,
    British,
}

impl EnglishSpelling {
    pub fn original(&self) -> bool {
        *self == Self::Original
    }

    pub fn for_target(self, to: Option<Lang>) -> Self {
        if to == Some(Lang::En) {
            self
        } else {
            Self::Original
        }
    }

    pub fn apply(self, text: String) -> String {
        if self.original() || terminology::is_literal(&text) {
            return text;
        }
        static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[a-z]{4,20}\b").unwrap());
        let mut protected = PROTECTED.find_iter(&text).peekable();
        let mut out = String::new();
        let mut cursor = 0;
        for word in WORD.find_iter(&text) {
            let Some(replacement) = self.replace(word.as_str()) else {
                continue;
            };
            while protected.peek().is_some_and(|r| r.end() <= word.start()) {
                protected.next();
            }
            let before = &text[..word.start()];
            let after = &text[word.end()..];
            if protected.peek().is_some_and(|r| r.start() < word.end())
                || before.ends_with(['@', '#', '$', '/', '-', '<', '\\', '.', ':', '"', '`'])
                || after.starts_with(['(', ')', '=', '/', '-', '>', ':', '"', '`'])
            {
                continue;
            }
            out.push_str(&text[cursor..word.start()]);
            out.push_str(replacement);
            cursor = word.end();
        }
        if cursor == 0 {
            return text;
        }
        out.push_str(&text[cursor..]);
        out
    }

    fn replace(self, word: &str) -> Option<&'static str> {
        // No substitutions for context-dependent pairs such as licence/license,
        // programme/program or practise/practice.
        const SPELLINGS: &[(&str, &str)] = &[
            ("analyze", "analyse"),
            ("analyzed", "analysed"),
            ("analyzing", "analysing"),
            ("apologize", "apologise"),
            ("apologized", "apologised"),
            ("behavior", "behaviour"),
            ("behaviors", "behaviours"),
            ("canceled", "cancelled"),
            ("canceling", "cancelling"),
            ("center", "centre"),
            ("centers", "centres"),
            ("color", "colour"),
            ("colors", "colours"),
            ("colored", "coloured"),
            ("customize", "customise"),
            ("customized", "customised"),
            ("favor", "favour"),
            ("favorite", "favourite"),
            ("favorites", "favourites"),
            ("finalize", "finalise"),
            ("finalized", "finalised"),
            ("finalizing", "finalising"),
            ("fulfill", "fulfil"),
            ("fulfillment", "fulfilment"),
            ("labeled", "labelled"),
            ("labeling", "labelling"),
            ("labor", "labour"),
            ("neighbor", "neighbour"),
            ("optimize", "optimise"),
            ("optimized", "optimised"),
            ("optimization", "optimisation"),
            ("organize", "organise"),
            ("organized", "organised"),
            ("organizing", "organising"),
            ("organization", "organisation"),
            ("organizations", "organisations"),
            ("prioritize", "prioritise"),
            ("prioritized", "prioritised"),
            ("recognize", "recognise"),
            ("recognized", "recognised"),
            ("summarize", "summarise"),
            ("summarized", "summarised"),
            ("traveling", "travelling"),
            ("traveled", "travelled"),
        ];
        SPELLINGS.iter().find_map(|&(us, gb)| match self {
            Self::American if gb == word => Some(us),
            Self::British if us == word => Some(gb),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::EnglishSpelling::*;
    use super::Lang;
    #[test]
    fn regional_spelling_is_explicit_and_english_only() {
        let us = "We canceled the meeting to finalize the color of our new center.";
        let gb = "We cancelled the meeting to finalise the colour of our new centre.";
        assert_eq!(British.for_target(Some(Lang::En)).apply(us.into()), gb);
        assert_eq!(American.apply(gb.into()), us);
        assert_eq!(Original.apply(us.into()), us);
        assert_eq!(British.for_target(Some(Lang::ZhCn)).apply(us.into()), us);
        assert_eq!(British.for_target(None).apply(us.into()), us);
    }
    #[test]
    fn spelling_never_edits_code_names_addresses_or_ambiguous_spellings() {
        let text = r#"Color Center #color @color --color my_color ColorLab color.txt /color center@example.org `use color` color() { "color": "color" } RTTERM0X. https://example.com/color program license"#;
        assert_eq!(British.apply(text.into()), text);
        assert_eq!(British.apply("color = 0xeeeeee".into()), "color = 0xeeeeee");
        assert_eq!(
            British.apply("favorite `color` in the center.".into()),
            "favourite `color` in the centre."
        );
    }
}
