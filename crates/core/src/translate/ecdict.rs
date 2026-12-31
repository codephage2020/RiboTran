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

    fn read_page(&self, page: usize) -> Option<String> {
        if page >= self.words.len() {
            return None;
        }
        // Clones share read-only ZIP metadata, with separate read positions for parallel panels.
        let mut archive = self.archive.clone();
        let mut block = String::new();
        archive
            .by_name(&format!("{page}.tsv"))
            .ok()?
            .read_to_string(&mut block)
            .ok()?;
        Some(block)
    }

    fn lookup(&self, query: &str) -> Option<TranslationResult> {
        let page = self
            .words
            .partition_point(|word| word.as_str() <= query)
            .checked_sub(1)?;
        let block = self.read_page(page)?;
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
            .filter_map(|raw| parse_explanation(raw.trim()))
            .collect();
        Some(TranslationResult::from_dictionary(
            pronunciations,
            explanations,
            Vec::new(),
            Vec::new(),
        ))
    }

    /// Scan adjacent ECDICT blocks and curated modern headwords for close spellings.
    fn suggest(&self, query: &str) -> Vec<String> {
        if query.len() < 3 || query.len() > 32 || !query.is_ascii() || query.contains(' ') {
            return Vec::new();
        }
        let max_dist = if query.len() <= 5 { 1 } else { 2 };
        let center = self
            .words
            .partition_point(|word| word.as_str() <= query)
            .saturating_sub(1);
        let mut candidates: Vec<(usize, String)> = Vec::new();
        let mut consider = |word: &str| {
            if word.len().abs_diff(query.len()) > max_dist || word.contains(' ') {
                return;
            }
            let dist = damerau_levenshtein(query, word);
            if dist > 0 && dist <= max_dist {
                candidates.push((dist, word.to_owned()));
            }
        };
        for &word in workplace::SUGGESTION_HEADWORDS {
            consider(word);
        }
        let start = center.saturating_sub(1);
        let end = (center + 1).min(self.words.len().saturating_sub(1));
        for page in start..=end {
            if let Some(block) = self.read_page(page) {
                for line in block.lines() {
                    if let Some((headword, _)) = line.split_once('\t') {
                        consider(headword);
                    }
                }
            }
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        candidates.dedup_by(|a, b| a.1 == b.1);
        candidates.into_iter().take(3).map(|(_, w)| w).collect()
    }
}

/// Split standard ECDICT part-of-speech / domain prefixes (e.g. `n. 苹果`, `[医] 苹果`)
/// into structured `trait_name` + `explains`, keeping `Explanation::line()` identical.
fn parse_explanation(entry: &str) -> Option<Explanation> {
    if entry.is_empty() {
        return None;
    }
    if entry.starts_with('[')
        && let Some(end) = entry.find(']')
    {
        let tag = entry[..=end].trim();
        let body = entry[end + 1..].trim();
        if !body.is_empty() {
            return Some(Explanation {
                trait_name: tag.to_owned(),
                explains: vec![body.to_owned()],
            });
        }
    }
    if let Some((head, rest)) = entry.split_once(' ') {
        let head_trimmed = head.trim();
        let rest_trimmed = rest.trim();
        if is_pos_prefix(head_trimmed) && !rest_trimmed.is_empty() {
            return Some(Explanation {
                trait_name: head_trimmed.to_owned(),
                explains: vec![rest_trimmed.to_owned()],
            });
        }
    }
    Some(Explanation {
        trait_name: String::new(),
        explains: vec![entry.to_owned()],
    })
}

fn is_pos_prefix(token: &str) -> bool {
    matches!(
        token,
        "n." | "v."
            | "vt."
            | "vi."
            | "a."
            | "adj."
            | "ad."
            | "adv."
            | "prep."
            | "conj."
            | "pron."
            | "num."
            | "art."
            | "int."
            | "interj."
            | "abbr."
            | "aux."
            | "pl."
            | "phr."
            | "v.t."
            | "v.i."
            | "n./v."
            | "v./n."
            | "a./n."
            | "n./a."
    )
}

/// Generate simple English morphological base candidates only for a single word.
fn inflection_candidates(word: &str) -> Vec<String> {
    if word.len() < 4 || word.contains(' ') || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(stem) = word.strip_suffix("ies")
        && stem.len() >= 2
    {
        out.push(format!("{stem}y"));
    }
    if let Some(stem) = word.strip_suffix("es")
        && stem.len() >= 3
    {
        out.push(stem.to_owned());
    }
    if let Some(stem) = word.strip_suffix('s')
        && !word.ends_with("ss")
        && stem.len() >= 3
    {
        out.push(stem.to_owned());
    }
    if let Some(stem) = word.strip_suffix("ing")
        && stem.len() >= 3
    {
        out.push(stem.to_owned());
        out.push(format!("{stem}e"));
        if stem.len() >= 4 && stem.as_bytes()[stem.len() - 1] == stem.as_bytes()[stem.len() - 2] {
            out.push(stem[..stem.len() - 1].to_owned());
        }
    }
    if let Some(stem) = word.strip_suffix("ed")
        && stem.len() >= 3
    {
        out.push(stem.to_owned());
        out.push(format!("{stem}e"));
        if let Some(i_stem) = stem.strip_suffix('i')
            && i_stem.len() >= 2
        {
            out.push(format!("{i_stem}y"));
        }
    }
    out
}

fn damerau_levenshtein(a: &str, b: &str) -> usize {
    let a = a.as_bytes();
    let b = b.as_bytes();
    let (m, n) = (a.len(), b.len());
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for (i, row) in dp.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in dp[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(dp[i - 2][j - 2] + 1);
            }
            dp[i][j] = best;
        }
    }
    dp[m][n]
}

fn lookup_exact(dict: &Dictionary, word: &str) -> Option<TranslationResult> {
    let bundled = dict.lookup(word);
    if let Some(usage) = workplace::lookup(word) {
        let mut result = bundled.unwrap_or_default();
        result.explanations.insert(0, usage);
        return Some(TranslationResult::from_dictionary(
            result.pronunciations,
            result.explanations,
            result.associations,
            result.sentences,
        ));
    }
    bundled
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
        if let Some(result) = lookup_exact(dict, word) {
            return Ok(result);
        }
    }
    // Single-word morphological fallback (e.g. "webhooks", "quantizing").
    let clean = trimmed.trim_end_matches('.');
    for stem in inflection_candidates(clean) {
        if let Some(result) = lookup_exact(dict, &stem) {
            return Ok(result);
        }
    }
    let suggestions = dict.suggest(clean);
    if !suggestions.is_empty() {
        return Err(ServiceError::Unsupported(format!(
            "离线英汉词典未收录「{clean}」。您是否在找：{}？",
            suggestions.join("、")
        )));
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
    fn structured_pos_and_domain_tags_parse_cleanly() {
        let apple = lookup("apple").unwrap();
        assert_eq!(apple.explanations[0].trait_name, "n.");
        assert!(apple.explanations[0].explains[0].contains("苹果"));
        assert!(apple.text.contains("n. 苹果"));
        assert!(apple.explanations.iter().any(|e| e.trait_name == "[医]"));
    }

    #[test]
    fn modern_tech_ai_cloud_and_inflections_resolve_offline() {
        for (word, gloss) in [
            ("Kubernetes", "编排"),
            ("k8s", "Kubernetes"),
            ("MCP", "模型上下文协议"),
            ("webhooks", "网络钩子"),
            ("idempotent", "幂等"),
            ("LGTM", "同意合并"),
            ("postmortem", "故障复盘"),
            ("microservices", "微服务"),
            ("quantization", "量化"),
        ] {
            let result = lookup(word).unwrap();
            assert!(result.text.contains(gloss), "{word}: {}", result.text);
        }
    }

    #[test]
    fn misspelled_words_offer_offline_did_you_mean_suggestions() {
        let err = lookup("kubernets").unwrap_err().explanation();
        assert!(err.contains("kubernetes"), "{err}");
        let err = lookup("serendipiy").unwrap_err().explanation();
        assert!(err.contains("serendipity"), "{err}");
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
