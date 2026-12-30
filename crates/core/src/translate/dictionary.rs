//! Online dictionary page fetching and entry extraction for Bing and Cambridge.

use std::sync::atomic::AtomicBool;

use super::{
    Explanation, HttpRequest, Lang, Pronunciation, ServiceDefinition, ServiceError,
    TranslationResult, check_active, percent_encode, send,
};

pub(super) fn bing_dict(
    text: &str,
    from: Lang,
    to: Lang,
    cancel: &AtomicBool,
) -> Result<TranslationResult, ServiceError> {
    if from != Lang::Auto && from == to {
        return Ok(TranslationResult::plain(text));
    }
    let url = format!(
        "https://www.bing.com/dict/search?q={}",
        percent_encode(text)
    );
    let html = dictionary_page(&url, cancel)?;
    parse_bing_dict(&html)
}

fn dictionary_page(url: &str, cancel: &AtomicBool) -> Result<String, ServiceError> {
    check_active(cancel)?;
    let page = send(&HttpRequest::get(url).header("Accept", "text/html").header(
        "User-Agent",
        concat!("RiboTran/", env!("CARGO_PKG_VERSION")),
    ));
    check_active(cancel)?;
    page.map_err(|error| match error {
        ServiceError::Http {
            status: 403 | 429, ..
        } => ServiceError::Unsupported(
            "词典网站暂时限制访问。请稍后重试，或改用离线英汉词典。".into(),
        ),
        other => other,
    })
}

fn parse_bing_dict(html: &str) -> Result<TranslationResult, ServiceError> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let select = |css: &str| Selector::parse(css).expect("static dictionary selector");
    let mut pronunciations = Vec::new();
    for element in doc.select(&select(".qdef .hd_prUS, .qdef .hd_pr")) {
        let text = element.text().collect::<String>();
        if let Some((region, symbol)) = text.trim().split_once('[') {
            pronunciations.push(Pronunciation {
                region: region.trim().into(),
                symbol: format!("[{symbol}"),
            });
        }
    }
    let mut explanations = Vec::new();
    let part = select(".pos");
    let meaning = select(".def");
    for row in doc.select(&select(".qdef li")) {
        let Some(definition) = row.select(&meaning).next() else {
            continue;
        };
        let body = definition.text().collect::<String>();
        if body.trim().is_empty() {
            continue;
        }
        let name = row
            .select(&part)
            .next()
            .map(|p| p.text().collect::<String>())
            .unwrap_or_default();
        explanations.push(Explanation {
            trait_name: name,
            explains: vec![body.trim().to_owned()],
        });
    }
    if explanations.is_empty() {
        return Err(ServiceError::Unsupported(
            "Bing 词典没有找到释义，请检查拼写或改用本机词典。".into(),
        ));
    }
    let associations = doc
        .select(&select(".qdef .hd_if"))
        .map(|el| el.text().collect::<String>().trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect();
    Ok(TranslationResult::from_dictionary(
        pronunciations,
        explanations,
        associations,
        Vec::new(),
    ))
}

pub(super) fn cambridge(
    _definition: &'static ServiceDefinition,
    text: &str,
    from: Lang,
    to: Lang,
    cancel: &AtomicBool,
) -> Result<TranslationResult, ServiceError> {
    if !matches!(from, Lang::Auto | Lang::En) {
        return Err(ServiceError::UnsupportedLanguage(
            from.display_name().into(),
        ));
    }
    let edition = match to {
        Lang::ZhCn => "english-chinese-simplified",
        Lang::ZhTw | Lang::Yue => "english-chinese-traditional",
        _ => return Err(ServiceError::UnsupportedLanguage(to.display_name().into())),
    };
    let term = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    if term.len() > 180 || !term.chars().any(char::is_alphabetic) {
        return Err(ServiceError::Unsupported(
            "请输入要查询的英文单词或短语。".into(),
        ));
    }
    let url = format!(
        "https://dictionary.cambridge.org/dictionary/{edition}/{}",
        percent_encode(&term)
    );
    parse_cambridge(&dictionary_page(&url, cancel)?)
}

fn parse_cambridge(html: &str) -> Result<TranslationResult, ServiceError> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let selector =
        Selector::parse(".trans.dtrans-se:not(.hdb)").expect("static translation selector");
    let mut explanations = Vec::new();
    for block in doc.select(&selector) {
        // A definition may be split between several anchors and text nodes.
        let body = block.text().collect::<String>();
        let explains: Vec<String> = body
            .split(['；', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if !explains.is_empty() {
            let item = Explanation {
                trait_name: String::new(),
                explains,
            };
            if !explanations.contains(&item) {
                explanations.push(item);
            }
        }
    }
    if explanations.is_empty() {
        return Err(ServiceError::Unsupported(
            "剑桥词典没有找到释义，请检查拼写或改用本机词典。".into(),
        ));
    }
    Ok(TranslationResult::from_dictionary(
        Vec::new(),
        explanations,
        Vec::new(),
        Vec::new(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bing_dictionary_reply_flattens_meanings() {
        let html = r#"<div class="qdef"><div class="hd_prUS">美&nbsp;[hi]</div><ul><li><span class="pos">n.</span><span class="def b_regtxt"><a>你好</a>；<a>喂</a></span></li></ul></div>"#;
        let result = parse_bing_dict(html).unwrap();
        assert!(result.text.contains("你好；喂"));
        assert_eq!(result.pronunciations[0].symbol, "[hi]");
        assert!(parse_bing_dict("<title>Error</title>").is_err());
    }

    #[test]
    fn cambridge_extracts_translation_spans() {
        let html = r#"<span class="trans dtrans dtrans-se break-cj"><a><span>你好</span></a></span><span class="trans dtrans dtrans-se break-cj">喂</span><span class="trans dtrans-se hdb">例句</span>"#;
        let result = parse_cambridge(html).unwrap();
        assert_eq!(result.explanations.len(), 2);
        assert_eq!(result.text, "你好\n喂");
    }
}
