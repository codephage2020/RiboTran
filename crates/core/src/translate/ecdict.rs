//! One independently compressed block per lookup. No network or first-run download.
//! See scripts/pack-ecdict.py for the data source and NOTICE for the license.
use super::{Explanation, Pronunciation, ServiceError, TranslationResult};
use std::io::{Cursor, Read};
use std::sync::OnceLock;
use zip::ZipArchive;

mod workplace;

type Archive = ZipArchive<Cursor<&'static [u8]>>;

struct Dictionary {
    words: Vec<String>,
    archive: Archive,
}

impl Dictionary {
    fn open() -> Option<Self> {
        let data = include_bytes!("../../data/ecdict.zip").as_slice();
        let mut archive = ZipArchive::new(Cursor::new(data)).ok()?;
        let mut index = String::new();
        archive
            .by_name("index")
            .ok()?
            .read_to_string(&mut index)
            .ok()?;
        Some(Self {
            words: index.lines().map(str::to_owned).collect(),
            archive,
        })
    }

    fn lookup(&self, query: &str) -> Option<TranslationResult> {
        let page = self
            .words
            .partition_point(|word| word.as_str() <= query)
            .checked_sub(1)?;
        // Clones share read-only ZIP metadata, with separate read positions for parallel panels.
        let mut archive = self.archive.clone();
        let mut block = String::new();
        archive
            .by_name(&format!("{page}.tsv"))
            .ok()?
            .read_to_string(&mut block)
            .ok()?;
        let row = block
            .lines()
            .find_map(|line| line.strip_prefix(query)?.strip_prefix('\t'))?;
        let (ipa, text) = row.split_once('\t')?;
        let pronunciations = if ipa.is_empty() {
            Vec::new()
        } else {
            vec![Pronunciation {
                region: String::new(),
                symbol: format!("/{ipa}/"),
            }]
        };
        let explanations = text
            .split("\\n")
            .filter(|v| !v.trim().is_empty())
            .map(|v| Explanation {
                trait_name: String::new(),
                explains: vec![v.trim().to_string()],
            })
            .collect();
        Some(TranslationResult::from_dictionary(
            pronunciations,
            explanations,
            Vec::new(),
            Vec::new(),
        ))
    }
}

pub(super) fn lookup(text: &str) -> Result<TranslationResult, ServiceError> {
    static DICTIONARY: OnceLock<Option<Dictionary>> = OnceLock::new();
    let dict = DICTIONARY
        .get_or_init(Dictionary::open)
        .as_ref()
        .ok_or_else(|| ServiceError::Decode("内置词典损坏，请重新安装 RiboTran。".into()))?;
    let query = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace(['‐', '‑', '‒', '–'], "-")
        .replace(['‘', '’'], "'");
    // Try the selection itself first. A final dot is part of some headwords
    // (e.g. "U.S.") and should survive when stripping surrounding quotes.
    let trimmed = query.trim_matches(|ch: char| {
        ch.is_whitespace() || ",;:!?…\"'“”()[]{}<>，。；：！？（）【】《》「」『』".contains(ch)
    });
    let mut candidates = vec![query.as_str(), trimmed, trimmed.trim_end_matches('.')];
    candidates.dedup();
    for word in candidates.into_iter().filter(|s| !s.is_empty()) {
        let bundled = dict.lookup(word);
        if let Some(usage) = workplace::lookup(word) {
            let mut result = bundled.unwrap_or_default();
            result.explanations.insert(0, usage);
            return Ok(TranslationResult::from_dictionary(
                result.pronunciations,
                result.explanations,
                result.associations,
                result.sentences,
            ));
        }
        if let Some(result) = bundled {
            return Ok(result);
        }
    }
    Err(ServiceError::Unsupported(
        "离线英汉词典未收录此词。请检查英文拼写，或切换到整句翻译。".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_words_phrases_and_misses() {
        for (word, gloss) in [
            (" Coffee ", "咖啡"),
            ("coffee   shop", "咖啡店"),
            ("Friday", "星期五"),
            ("zebra", "斑马"),
        ] {
            assert!(lookup(word).unwrap().text.contains(gloss), "{word}");
        }
        assert!(lookup("ribotran-unlisted-word-123").is_err());
    }

    #[test]
    fn workplace_and_engineering_senses_include_common_variants() {
        for (word, gloss) in [
            ("“Circle\tback.”", "跟进"),
            ("code review", "代码审查"),
            ("Pull Requests!", "拉取请求"),
            ("PR", "拉取请求"),
            ("OAuth 2.0.", "授权"),
            ("“budget,”", "预算"),
            ("standup", "站会"),
            ("Daily stand‑up", "站会"),
            ("embedding", "向量"),
            ("embeddings", "向量"),
            ("deployment", "部署"),
            ("Heads–up!", "提前提醒"),
            ("heads up", "提前提醒"),
            ("push back", "推迟"),
            ("pushing back", "异议"),
            ("[pushback]", "反对意见"),
            ("sign off on", "批准"),
            ("CI/CD", "持续集成"),
            ("MVP", "最小可行产品"),
            ("acceptance criteria", "验收标准"),
            ("LLMs", "大语言模型"),
            ("LL.M.", "法学硕士"),
        ] {
            let result = lookup(word).unwrap();
            assert!(result.text.contains(gloss), "{word}: {}", result.text);
            assert!(
                result
                    .explanations
                    .iter()
                    .any(|e| e.explains.iter().any(|s| s.contains(gloss)))
            );
        }
    }

    #[test]
    fn new_readings_keep_older_senses_and_pronunciations() {
        for (word, current, traditional) in [
            ("LLM", "大语言模型", "法学硕士"),
            ("standup", "站会", "直立领"),
            ("embedding", "嵌入", "包埋"),
            ("PR", "拉取请求", "公关"),
            ("MVP", "最小可行产品", "最优秀选手"),
        ] {
            let result = lookup(word).unwrap();
            assert!(result.explanations[0].explains[0].contains(current));
            assert!(result.text.contains(traditional), "{word}");
        }
        let dict = Dictionary::open().unwrap();
        for word in ["budget", "embedding", "standup"] {
            let original = dict.lookup(word).unwrap();
            let enriched = lookup(word).unwrap();
            assert_eq!(enriched.pronunciations, original.pronunciations);
            assert!(enriched.explanations.ends_with(&original.explanations));
        }
    }

    #[test]
    fn sentence_punctuation_keeps_abbreviations_and_never_guesses_a_partial_match() {
        for (source, word) in [
            ("coffee.", "coffee"),
            ("(Coffee shop),", "coffee shop"),
            ("「Friday！」", "Friday"),
            ("“U.S.”", "U.S."),
            ("e.g.,", "e.g."),
        ] {
            assert_eq!(lookup(source).unwrap(), lookup(word).unwrap(), "{source}");
        }
        for input in [
            "...",
            "！",
            "code reviews xyz",
            "please circle back tomorrow",
        ] {
            assert!(lookup(input).is_err(), "{input}");
        }
    }
}
