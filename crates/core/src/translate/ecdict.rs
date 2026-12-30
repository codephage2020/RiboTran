//! One independently compressed block per lookup. No network or first-run download.
//! See scripts/pack-ecdict.py for the data source and NOTICE for the license.
use super::{Explanation, Pronunciation, ServiceError, TranslationResult};
use std::io::{Cursor, Read};
use std::sync::OnceLock;
use zip::ZipArchive;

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
        .to_lowercase();
    dict.lookup(&query).ok_or_else(|| {
        ServiceError::Unsupported(
            "离线英汉词典未收录此词。请检查英文拼写，或切换到整句翻译。".into(),
        )
    })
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
}
