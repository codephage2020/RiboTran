//! Language names, detection and the codes each translation service expects.
//!
//! The settings store languages as the user writes them ("简体中文", "English", "日本語").
//! Services want their own codes. This module is the single place that translates between
//! the two, so every adapter maps the same way.

use std::fmt;

/// A language RiboTran can name. The set follows what the built-in services accept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Auto,
    ZhCn,
    ZhTw,
    Yue,
    En,
    Ja,
    Ko,
    Fr,
    Es,
    Ru,
    De,
    It,
    Tr,
    PtPt,
    PtBr,
    Vi,
    Id,
    Th,
    Ms,
    Ar,
    Hi,
    MnCy,
    MnMo,
    Km,
    NbNo,
    NnNo,
    Fa,
    Uk,
    He,
    Pl,
    Nl,
    Sv,
    Da,
    Fi,
    Cs,
    El,
    Hu,
    Ro,
    Sk,
    Bg,
    Hr,
    Lt,
    Lv,
    Et,
    Sl,
}

impl Lang {
    /// Every language the parser understands, in a stable order for pickers.
    pub const ALL: [Self; 45] = [
        Self::Auto,
        Self::ZhCn,
        Self::ZhTw,
        Self::Yue,
        Self::En,
        Self::Ja,
        Self::Ko,
        Self::Fr,
        Self::Es,
        Self::Ru,
        Self::De,
        Self::It,
        Self::Tr,
        Self::PtPt,
        Self::PtBr,
        Self::Vi,
        Self::Id,
        Self::Th,
        Self::Ms,
        Self::Ar,
        Self::Hi,
        Self::MnCy,
        Self::MnMo,
        Self::Km,
        Self::NbNo,
        Self::NnNo,
        Self::Fa,
        Self::Uk,
        Self::He,
        Self::Pl,
        Self::Nl,
        Self::Sv,
        Self::Da,
        Self::Fi,
        Self::Cs,
        Self::El,
        Self::Hu,
        Self::Ro,
        Self::Sk,
        Self::Bg,
        Self::Hr,
        Self::Lt,
        Self::Lv,
        Self::Et,
        Self::Sl,
    ];

    /// The code RiboTran stores internally, matching the spelling pot-desktop uses.
    pub fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ZhCn => "zh_cn",
            Self::ZhTw => "zh_tw",
            Self::Yue => "yue",
            Self::En => "en",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::Ru => "ru",
            Self::De => "de",
            Self::It => "it",
            Self::Tr => "tr",
            Self::PtPt => "pt_pt",
            Self::PtBr => "pt_br",
            Self::Vi => "vi",
            Self::Id => "id",
            Self::Th => "th",
            Self::Ms => "ms",
            Self::Ar => "ar",
            Self::Hi => "hi",
            Self::MnCy => "mn_cy",
            Self::MnMo => "mn_mo",
            Self::Km => "km",
            Self::NbNo => "nb_no",
            Self::NnNo => "nn_no",
            Self::Fa => "fa",
            Self::Uk => "uk",
            Self::He => "he",
            Self::Pl => "pl",
            Self::Nl => "nl",
            Self::Sv => "sv",
            Self::Da => "da",
            Self::Fi => "fi",
            Self::Cs => "cs",
            Self::El => "el",
            Self::Hu => "hu",
            Self::Ro => "ro",
            Self::Sk => "sk",
            Self::Bg => "bg",
            Self::Hr => "hr",
            Self::Lt => "lt",
            Self::Lv => "lv",
            Self::Et => "et",
            Self::Sl => "sl",
        }
    }

    /// The name shown in the interface.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::ZhCn => "简体中文",
            Self::ZhTw => "繁體中文",
            Self::Yue => "粤语",
            Self::En => "English",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
            Self::Fr => "Français",
            Self::Es => "Español",
            Self::Ru => "Русский",
            Self::De => "Deutsch",
            Self::It => "Italiano",
            Self::Tr => "Türkçe",
            Self::PtPt => "Português",
            Self::PtBr => "Português (Brasil)",
            Self::Vi => "Tiếng Việt",
            Self::Id => "Bahasa Indonesia",
            Self::Th => "ไทย",
            Self::Ms => "Bahasa Melayu",
            Self::Ar => "العربية",
            Self::Hi => "हिन्दी",
            Self::MnCy => "Монгол",
            Self::MnMo => "Монгол",
            Self::Km => "ខ្មែរ",
            Self::NbNo => "Norsk bokmål",
            Self::NnNo => "Norsk nynorsk",
            Self::Fa => "فارسی",
            Self::Uk => "Українська",
            Self::He => "עברית",
            Self::Pl => "Polski",
            Self::Nl => "Nederlands",
            Self::Sv => "Svenska",
            Self::Da => "Dansk",
            Self::Fi => "Suomi",
            Self::Cs => "Čeština",
            Self::El => "Ελληνικά",
            Self::Hu => "Magyar",
            Self::Ro => "Română",
            Self::Sk => "Slovenčina",
            Self::Bg => "Български",
            Self::Hr => "Hrvatski",
            Self::Lt => "Lietuvių",
            Self::Lv => "Latviešu",
            Self::Et => "Eesti",
            Self::Sl => "Slovenščina",
        }
    }

    /// Parse a name, a code or a native spelling. Case and surrounding spaces are ignored.
    pub fn from_name(name: &str) -> Option<Self> {
        let value = name.trim().to_lowercase();
        if value.is_empty() {
            return None;
        }
        if let Some(lang) = Self::ALL.iter().find(|lang| lang.code() == value) {
            return Some(*lang);
        }
        let alias = match value.as_str() {
            "auto" | "自动" | "自動" | "自动检测" | "自動偵測" => Self::Auto,
            "zh" | "zh-cn" | "zh_cn" | "zh-hans" | "chinese" | "中文" | "简体" | "简体中文"
            | "簡體中文" | "汉语" | "漢語" | "华语" | "華語" | "普通话" | "普通話" => {
                Self::ZhCn
            }
            "zh-tw" | "zh_tw" | "zh-hant" | "繁體中文" | "繁体中文" | "繁體" | "台湾中文"
            | "台灣中文" => Self::ZhTw,
            "yue" | "cantonese" | "粤语" | "粵語" => Self::Yue,
            "en" | "en-us" | "en-gb" | "english" | "英文" | "英语" | "英語" => Self::En,
            "ja" | "jp" | "japanese" | "日本語" | "日语" | "日語" => Self::Ja,
            "ko" | "korean" | "한국어" | "韩语" | "韓語" => Self::Ko,
            "fr" | "french" | "français" | "francais" | "法语" | "法語" => Self::Fr,
            "es" | "spanish" | "español" | "espanol" | "西班牙语" | "西班牙語" => Self::Es,
            "ru" | "russian" | "русский" | "俄语" | "俄語" => Self::Ru,
            "de" | "german" | "deutsch" | "德语" | "德語" => Self::De,
            "it" | "italian" | "italiano" | "意大利语" | "意大利語" => Self::It,
            "tr" | "turkish" | "türkçe" | "turkce" | "土耳其语" | "土耳其語" => Self::Tr,
            "pt" | "pt-pt" | "pt_pt" | "portuguese" | "português" | "葡萄牙语" | "葡萄牙語" => {
                Self::PtPt
            }
            "pt-br" | "pt_br" | "brazilian" => Self::PtBr,
            "vi" | "vietnamese" | "tiếng việt" | "越南语" | "越南語" => Self::Vi,
            "id" | "indonesian" | "bahasa indonesia" | "印尼语" | "印尼語" => Self::Id,
            "th" | "thai" | "ไทย" | "泰语" | "泰語" => Self::Th,
            "ms" | "malay" | "bahasa melayu" | "马来语" | "馬來語" => Self::Ms,
            "ar" | "arabic" | "العربية" | "阿拉伯语" | "阿拉伯語" => Self::Ar,
            "hi" | "hindi" | "हिन्दी" | "印地语" | "印地語" => Self::Hi,
            "mn" | "mongolian" | "монгол" | "蒙古语" | "蒙古語" => Self::MnCy,
            "km" | "khmer" | "ខ្មែរ" | "高棉语" | "高棉語" => Self::Km,
            "nb" | "no" | "norwegian" | "norsk" | "挪威语" | "挪威語" => Self::NbNo,
            "fa" | "persian" | "farsi" | "فارسی" | "波斯语" | "波斯語" => Self::Fa,
            "uk" | "ukrainian" | "українська" | "乌克兰语" | "烏克蘭語" => {
                Self::Uk
            }
            "he" | "iw" | "hebrew" | "עברית" | "希伯来语" | "希伯來語" => Self::He,
            "pl" | "polish" | "polski" | "波兰语" | "波蘭語" => Self::Pl,
            "nl" | "dutch" | "nederlands" | "荷兰语" | "荷蘭語" => Self::Nl,
            "sv" | "swedish" | "svenska" | "瑞典语" | "瑞典語" => Self::Sv,
            "da" | "danish" | "dansk" | "丹麦语" | "丹麥語" => Self::Da,
            "fi" | "finnish" | "suomi" | "芬兰语" | "芬蘭語" => Self::Fi,
            "cs" | "czech" | "čeština" | "cestina" | "捷克语" | "捷克語" => Self::Cs,
            "el" | "greek" | "ελληνικά" | "希腊语" | "希臘語" => Self::El,
            "hu" | "hungarian" | "magyar" | "匈牙利语" | "匈牙利語" => Self::Hu,
            "ro" | "romanian" | "română" | "romana" | "罗马尼亚语" | "羅馬尼亞語" => {
                Self::Ro
            }
            "sk" | "slovak" | "slovenčina" | "slovencina" | "斯洛伐克语" | "斯洛伐克語" => {
                Self::Sk
            }
            "bg" | "bulgarian" | "български" | "保加利亚语" | "保加利亞語" => {
                Self::Bg
            }
            "hr" | "croatian" | "hrvatski" | "克罗地亚语" | "克羅地亞語" => Self::Hr,
            "lt" | "lithuanian" | "lietuvių" | "立陶宛语" | "立陶宛語" => Self::Lt,
            "lv" | "latvian" | "latviešu" | "拉脱维亚语" | "拉脫維亞語" => Self::Lv,
            "et" | "estonian" | "eesti" | "爱沙尼亚语" | "愛沙尼亞語" => Self::Et,
            "sl" | "slovenian" | "slovenščina" | "slovenscina" | "斯洛文尼亚语"
            | "斯洛文尼亞語" => Self::Sl,
            _ => return None,
        };
        Some(alias)
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// The code the given service wants for a language. `None` means the service cannot take
/// that language; callers fall back to the raw name for prompt-based services.
pub fn service_code(service: &str, lang: Lang) -> Option<&'static str> {
    if lang == Lang::Auto {
        return Some("auto");
    }
    Some(match service {
        "google" => match lang {
            Lang::ZhCn => "zh-CN",
            Lang::ZhTw => "zh-TW",
            Lang::Yue => "zh-CN",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt => "pt",
            Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::MnCy | Lang::MnMo => "mn",
            Lang::Km => "km",
            Lang::NbNo | Lang::NnNo => "no",
            Lang::Fa => "fa",
            Lang::Uk => "uk",
            Lang::He => "iw",
            Lang::Pl => "pl",
            Lang::Nl => "nl",
            Lang::Sv => "sv",
            Lang::Da => "da",
            Lang::Fi => "fi",
            Lang::Cs => "cs",
            Lang::El => "el",
            Lang::Hu => "hu",
            Lang::Ro => "ro",
            Lang::Sk => "sk",
            Lang::Bg => "bg",
            Lang::Hr => "hr",
            Lang::Lt => "lt",
            Lang::Lv => "lv",
            Lang::Et => "et",
            Lang::Sl => "sl",
            Lang::Auto => "auto",
        },
        "bing" | "bing_dict" => match lang {
            Lang::ZhCn => "zh-Hans",
            Lang::ZhTw => "zh-Hant",
            Lang::Yue => "zh-Hant",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::MnCy | Lang::MnMo => "mn-Cyrl",
            Lang::Km => "km",
            Lang::NbNo => "nb",
            Lang::NnNo => "nn",
            Lang::Fa => "fa",
            Lang::Uk => "uk",
            Lang::He => "he",
            Lang::Pl => "pl",
            Lang::Nl => "nl",
            Lang::Sv => "sv",
            Lang::Da => "da",
            Lang::Fi => "fi",
            Lang::Cs => "cs",
            Lang::El => "el",
            Lang::Hu => "hu",
            Lang::Ro => "ro",
            Lang::Sk => "sk",
            Lang::Bg => "bg",
            Lang::Hr => "hr",
            Lang::Lt => "lt",
            Lang::Lv => "lv",
            Lang::Et => "et",
            Lang::Sl => "sl",
            Lang::Auto => "auto",
        },
        "deepl" => match lang {
            Lang::ZhCn | Lang::ZhTw | Lang::Yue => "ZH",
            Lang::En => "EN",
            Lang::Ja => "JA",
            Lang::Ko => "KO",
            Lang::Fr => "FR",
            Lang::Es => "ES",
            Lang::Ru => "RU",
            Lang::De => "DE",
            Lang::It => "IT",
            Lang::Tr => "TR",
            Lang::PtPt | Lang::PtBr => "PT",
            Lang::Vi => "VI",
            Lang::Id => "ID",
            Lang::Th => "TH",
            Lang::Ms => "MS",
            Lang::Ar => "AR",
            Lang::Hi => "HI",
            Lang::NbNo | Lang::NnNo => "NB",
            Lang::Fa => "FA",
            Lang::Uk => "UK",
            Lang::He => "HE",
            Lang::Pl => "PL",
            Lang::Nl => "NL",
            Lang::Sv => "SV",
            Lang::Da => "DA",
            Lang::Fi => "FI",
            Lang::Cs => "CS",
            Lang::El => "EL",
            Lang::Hu => "HU",
            Lang::Ro => "RO",
            Lang::Sk => "SK",
            Lang::Bg => "BG",
            Lang::Hr => "HR",
            Lang::Lt => "LT",
            Lang::Lv => "LV",
            Lang::Et => "ET",
            Lang::Sl => "SL",
            Lang::Auto => "auto",
            _ => return None,
        },
        "baidu" | "baidu_field" => match lang {
            Lang::ZhCn => "zh",
            Lang::ZhTw | Lang::Yue => "cht",
            Lang::En => "en",
            Lang::Ja => "jp",
            Lang::Ko => "kor",
            Lang::Fr => "fra",
            Lang::Es => "spa",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vie",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "may",
            Lang::Ar => "ara",
            Lang::Hi => "hi",
            Lang::MnCy => "mon",
            Lang::Km => "khm",
            Lang::NbNo | Lang::NnNo => "nor",
            Lang::Fa => "per",
            Lang::Uk => "ukr",
            Lang::He => "heb",
            Lang::Pl => "pl",
            Lang::Nl => "nl",
            Lang::Sv => "swe",
            Lang::Da => "dan",
            Lang::Fi => "fin",
            Lang::Cs => "cs",
            Lang::El => "el",
            Lang::Hu => "hu",
            Lang::Ro => "rom",
            Lang::Sk => "sk",
            Lang::Bg => "bul",
            Lang::Hr => "hrv",
            Lang::Lt => "lit",
            Lang::Lv => "lav",
            Lang::Et => "est",
            Lang::Sl => "slo",
            Lang::Auto => "auto",
            _ => return None,
        },
        "youdao" => match lang {
            Lang::ZhCn => "zh-CHS",
            Lang::ZhTw | Lang::Yue => "zh-CHT",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::MnCy | Lang::MnMo => "mn",
            Lang::Km => "km",
            Lang::NbNo | Lang::NnNo => "no",
            Lang::Fa => "fa",
            Lang::Uk => "uk",
            Lang::He => "he",
            Lang::Pl => "pl",
            Lang::Nl => "nl",
            Lang::Sv => "sv",
            Lang::Da => "da",
            Lang::Fi => "fi",
            Lang::Cs => "cs",
            Lang::El => "el",
            Lang::Hu => "hu",
            Lang::Ro => "ro",
            Lang::Sk => "sk",
            Lang::Bg => "bg",
            Lang::Hr => "hr",
            Lang::Lt => "lt",
            Lang::Lv => "lv",
            Lang::Et => "et",
            Lang::Sl => "sl",
            Lang::Auto => "auto",
        },
        "tencent" | "transmart" => match lang {
            Lang::ZhCn => "zh",
            Lang::ZhTw => "zh-TW",
            Lang::Yue => "zh",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::MnCy | Lang::MnMo => "mn",
            Lang::Km => "km",
            Lang::NbNo | Lang::NnNo => "no",
            Lang::Fa => "fa",
            Lang::Uk => "uk",
            Lang::He => "he",
            Lang::Pl => "pl",
            Lang::Nl => "nl",
            Lang::Sv => "sv",
            Lang::Da => "da",
            Lang::Fi => "fi",
            Lang::Cs => "cs",
            Lang::El => "el",
            Lang::Hu => "hu",
            Lang::Ro => "ro",
            Lang::Sk => "sk",
            Lang::Bg => "bg",
            Lang::Hr => "hr",
            Lang::Lt => "lt",
            Lang::Lv => "lv",
            Lang::Et => "et",
            Lang::Sl => "sl",
            Lang::Auto => "auto",
        },
        "caiyun" => match lang {
            Lang::ZhCn => "zh",
            Lang::ZhTw | Lang::Yue => "zh-Hant",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::MnCy | Lang::MnMo => "mn",
            Lang::Km => "km",
            Lang::NbNo | Lang::NnNo => "no",
            Lang::Fa => "fa",
            Lang::Uk => "uk",
            Lang::He => "he",
            Lang::Pl => "pl",
            Lang::Nl => "nl",
            Lang::Sv => "sv",
            Lang::Da => "da",
            Lang::Fi => "fi",
            Lang::Cs => "cs",
            Lang::El => "el",
            Lang::Hu => "hu",
            Lang::Ro => "ro",
            Lang::Sk => "sk",
            Lang::Bg => "bg",
            Lang::Hr => "hr",
            Lang::Lt => "lt",
            Lang::Lv => "lv",
            Lang::Et => "et",
            Lang::Sl => "sl",
            Lang::Auto => "auto",
        },
        "volcengine" => match lang {
            Lang::ZhCn => "zh",
            Lang::ZhTw | Lang::Yue => "zh-Hant",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::Auto => "auto",
            _ => return None,
        },
        "alibaba" => match lang {
            Lang::ZhCn => "zh",
            Lang::ZhTw | Lang::Yue => "zh-tw",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::Auto => "auto",
            _ => return None,
        },
        "niutrans" => match lang {
            Lang::ZhCn => "zh",
            Lang::ZhTw | Lang::Yue => "cht",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::Auto => "auto",
            _ => return None,
        },
        "yandex" => match lang {
            Lang::ZhCn | Lang::ZhTw | Lang::Yue => "zh",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::NbNo | Lang::NnNo => "no",
            Lang::Fa => "fa",
            Lang::Uk => "uk",
            Lang::He => "he",
            Lang::Pl => "pl",
            Lang::Nl => "nl",
            Lang::Sv => "sv",
            Lang::Da => "da",
            Lang::Fi => "fi",
            Lang::Cs => "cs",
            Lang::El => "el",
            Lang::Hu => "hu",
            Lang::Ro => "ro",
            Lang::Sk => "sk",
            Lang::Bg => "bg",
            Lang::Hr => "hr",
            Lang::Lt => "lt",
            Lang::Lv => "lv",
            Lang::Et => "et",
            Lang::Sl => "sl",
            Lang::Auto => "auto",
            _ => return None,
        },
        "lingva" => match lang {
            Lang::ZhCn => "zh",
            Lang::ZhTw | Lang::Yue => "zh_HANT",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Ru => "ru",
            Lang::De => "de",
            Lang::It => "it",
            Lang::Tr => "tr",
            Lang::PtPt | Lang::PtBr => "pt",
            Lang::Vi => "vi",
            Lang::Id => "id",
            Lang::Th => "th",
            Lang::Ms => "ms",
            Lang::Ar => "ar",
            Lang::Hi => "hi",
            Lang::MnCy | Lang::MnMo => "mn",
            Lang::Km => "km",
            Lang::NbNo | Lang::NnNo => "no",
            Lang::Fa => "fa",
            Lang::Uk => "uk",
            Lang::He => "he",
            Lang::Pl => "pl",
            Lang::Nl => "nl",
            Lang::Sv => "sv",
            Lang::Da => "da",
            Lang::Fi => "fi",
            Lang::Cs => "cs",
            Lang::El => "el",
            Lang::Hu => "hu",
            Lang::Ro => "ro",
            Lang::Sk => "sk",
            Lang::Bg => "bg",
            Lang::Hr => "hr",
            Lang::Lt => "lt",
            Lang::Lv => "lv",
            Lang::Et => "et",
            Lang::Sl => "sl",
            Lang::Auto => "auto",
        },
        // Prompt-based services take the human name directly.
        _ => lang.display_name(),
    })
}

/// The service code for a language name typed by the user; unknown names pass through.
pub fn service_code_for_name(service: &str, name: &str) -> String {
    match Lang::from_name(name) {
        Some(lang) => service_code(service, lang)
            .map(str::to_string)
            .unwrap_or_else(|| name.trim().to_string()),
        None => name.trim().to_string(),
    }
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Chinese,
    English,
}

const SAMPLE_LIMIT: usize = 2_048;

/// Detect the language of a piece of text, for the panel's direction choice.
pub fn detect(text: &str) -> Option<Language> {
    let sample: String = text.chars().take(SAMPLE_LIMIT).collect();
    if sample.trim().is_empty() {
        return None;
    }
    if sample.chars().any(is_cjk) {
        return Some(Language::Chinese);
    }
    if sample.chars().any(char::is_alphabetic) {
        return Some(Language::English);
    }
    None
}

/// The same detection with the full language set, used by service-based translation.
pub fn detect_lang(text: &str) -> Option<Lang> {
    let sample: String = text.chars().take(SAMPLE_LIMIT).collect();
    let trimmed = sample.trim();
    if trimmed.is_empty() || is_non_prose_token(trimmed) {
        return None;
    }
    if sample.chars().any(is_kana) {
        return Some(Lang::Ja);
    }
    if sample.chars().any(is_hangul) {
        return Some(Lang::Ko);
    }
    if sample.chars().any(is_cjk) {
        return Some(if looks_traditional(&sample) {
            Lang::ZhTw
        } else {
            Lang::ZhCn
        });
    }
    // An autonym is often too short for reliable trigram detection. Match only
    // native spellings, not codes like "it" or English names like "French".
    if let Some(lang) = Lang::ALL.iter().find(|lang| {
        **lang != Lang::Auto && lang.display_name().eq_ignore_ascii_case(sample.trim())
    }) {
        return Some(*lang);
    }
    // Short greetings can score as German even at high confidence.
    let greeting = sample.trim().trim_end_matches(['.', '!', '?', ',']);
    if [
        "good morning",
        "good afternoon",
        "good evening",
        "good night",
    ]
    .iter()
    .any(|s| greeting.eq_ignore_ascii_case(s))
    {
        return Some(Lang::En);
    }
    // Trigram detection is unreliable on a word or two: "hello" reads as Danish. Short
    // Latin text is treated as English, which is what the direction choice needs.
    let letters = sample.chars().filter(|ch| ch.is_alphabetic()).count();
    if letters < 12
        && sample
            .chars()
            .all(|ch| !ch.is_alphabetic() || ch.is_ascii())
    {
        return Some(Lang::En);
    }
    // Very short messages can be classified with spurious high confidence.
    // Two distinct English function words are stronger evidence than a few trigrams.
    let info = whatlang::detect(&sample);
    if (letters <= 80 || info.as_ref().is_some_and(|d| d.confidence() < 0.3))
        && has_english_context(&sample)
    {
        return Some(Lang::En);
    }
    if let Some(info) = info {
        return Some(match info.lang() {
            whatlang::Lang::Cmn => Lang::ZhCn,
            whatlang::Lang::Eng => Lang::En,
            whatlang::Lang::Jpn => Lang::Ja,
            whatlang::Lang::Kor => Lang::Ko,
            whatlang::Lang::Fra => Lang::Fr,
            whatlang::Lang::Spa => Lang::Es,
            whatlang::Lang::Rus => Lang::Ru,
            whatlang::Lang::Deu => Lang::De,
            whatlang::Lang::Ita => Lang::It,
            whatlang::Lang::Tur => Lang::Tr,
            whatlang::Lang::Por => Lang::PtPt,
            whatlang::Lang::Vie => Lang::Vi,
            whatlang::Lang::Ind => Lang::Id,
            whatlang::Lang::Tha => Lang::Th,
            whatlang::Lang::Ara => Lang::Ar,
            whatlang::Lang::Hin => Lang::Hi,
            whatlang::Lang::Ukr => Lang::Uk,
            whatlang::Lang::Heb => Lang::He,
            whatlang::Lang::Pol => Lang::Pl,
            whatlang::Lang::Nld => Lang::Nl,
            whatlang::Lang::Swe => Lang::Sv,
            whatlang::Lang::Dan => Lang::Da,
            whatlang::Lang::Fin => Lang::Fi,
            whatlang::Lang::Ces => Lang::Cs,
            whatlang::Lang::Ell => Lang::El,
            whatlang::Lang::Hun => Lang::Hu,
            whatlang::Lang::Ron => Lang::Ro,
            whatlang::Lang::Slk => Lang::Sk,
            whatlang::Lang::Bul => Lang::Bg,
            whatlang::Lang::Hrv => Lang::Hr,
            whatlang::Lang::Lit => Lang::Lt,
            whatlang::Lang::Lav => Lang::Lv,
            whatlang::Lang::Est => Lang::Et,
            whatlang::Lang::Slv => Lang::Sl,
            whatlang::Lang::Nob => Lang::NbNo,
            _ => return None,
        });
    }
    if sample.chars().any(char::is_alphabetic) {
        return Some(Lang::En);
    }
    None
}

fn is_non_prose_token(trimmed: &str) -> bool {
    if trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    if trimmed.contains("://")
        && url::Url::parse(trimmed)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https" | "ftp" | "file" | "mailto"))
    {
        return true;
    }
    if let Some((local, domain)) = trimmed.split_once('@')
        && !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._%+-@".contains(&b))
    {
        return true;
    }
    false
}

fn has_english_context(sample: &str) -> bool {
    if sample.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
        return false;
    }
    let lower = sample.to_ascii_lowercase();
    let mut words = lower
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .filter(|word| {
            matches!(
                *word,
                "the"
                    | "that"
                    | "this"
                    | "these"
                    | "those"
                    | "we"
                    | "you"
                    | "they"
                    | "your"
                    | "our"
                    | "their"
                    | "us"
                    | "my"
                    | "me"
                    | "who"
                    | "when"
                    | "what"
                    | "where"
                    | "which"
                    | "why"
                    | "how"
                    | "will"
                    | "shall"
                    | "can"
                    | "could"
                    | "would"
                    | "should"
                    | "have"
                    | "has"
                    | "did"
                    | "does"
                    | "are"
                    | "were"
                    | "been"
                    | "going"
                    | "let"
                    | "not"
                    | "please"
                    | "thanks"
                    | "sorry"
                    | "hello"
                    | "see"
                    | "know"
                    | "before"
                    | "after"
                    | "until"
                    | "with"
                    | "and"
                    | "from"
                    | "for"
                    | "about"
                    | "at"
                    | "meet"
                    | "keep"
                    | "next"
                    | "week"
                    | "tomorrow"
                    | "today"
                    | "yesterday"
            )
        });
    words
        .next()
        .is_some_and(|first| words.any(|word| word != first))
}

/// The script the result needs; `None` before either shows up.
pub fn typography(text: &str) -> Option<Language> {
    let sample: String = text.chars().take(SAMPLE_LIMIT).collect();
    if sample
        .chars()
        .any(|ch| is_cjk(ch) || is_kana(ch) || is_hangul(ch))
    {
        return Some(Language::Chinese);
    }
    if sample.chars().any(char::is_alphabetic) {
        return Some(Language::English);
    }
    None
}

/// Whether `text` is written in the user's own language.
pub fn is_my_language(text: &str, my_language: &str) -> bool {
    matches_my_language(text, detect_lang(text), my_language)
}

/// Reuse the source language already detected for this text. User-defined
/// language names still need the original script for the fallback below.
pub fn matches_my_language(text: &str, detected: Option<Lang>, my_language: &str) -> bool {
    let Some(my) = Lang::from_name(my_language) else {
        // An unrecognized name: fall back to the two-language comparison.
        let my = my_language.trim().to_lowercase();
        let detected = detect(text);
        if my.contains("中文") || my.contains("english") || my.contains("英文") {
            return detected == Some(Language::Chinese) && my.contains("中文")
                || detected == Some(Language::English) && !my.contains("中文");
        }
        return false;
    };
    detected.is_some_and(|source| same_language(my, source))
}

fn same_language(a: Lang, b: Lang) -> bool {
    match (a, b) {
        (Lang::ZhCn | Lang::ZhTw | Lang::Yue, Lang::ZhCn | Lang::ZhTw | Lang::Yue) => true,
        (Lang::NbNo, Lang::NbNo | Lang::NnNo) | (Lang::NnNo, Lang::NbNo | Lang::NnNo) => true,
        (Lang::PtPt | Lang::PtBr, Lang::PtPt | Lang::PtBr) => true,
        (Lang::MnCy | Lang::MnMo, Lang::MnCy | Lang::MnMo) => true,
        (a, b) => a == b,
    }
}

fn looks_traditional(text: &str) -> bool {
    const TRADITIONAL: &[char] = &[
        '們', '這', '說', '國', '學', '時', '會', '來', '對', '開', '關', '麼', '樣', '進', '還',
        '個', '為', '與', '從', '沒', '現', '實', '發', '經', '過', '東', '車', '長', '門',
    ];
    text.chars().any(|ch| TRADITIONAL.contains(&ch))
}

fn is_kana(ch: char) -> bool {
    // OCR often substitutes the katakana middle dot for a Latin separator.
    ch != '・' && matches!(ch as u32, 0x3040..=0x30FF)
}

fn is_hangul(ch: char) -> bool {
    matches!(ch as u32, 0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF)
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_two_languages() {
        assert_eq!(detect("hello there"), Some(Language::English));
        assert_eq!(detect("你好，世界"), Some(Language::Chinese));
        assert_eq!(detect("こんにちは世界"), Some(Language::Chinese));
        assert_eq!(detect("1234 !!"), None);
        assert!(is_my_language("你好", "简体中文"));
        assert!(!is_my_language("hello", "简体中文"));
        assert!(is_my_language("hello", "English"));
    }

    #[test]
    fn parses_names_and_codes() {
        assert_eq!(Lang::from_name("简体中文"), Some(Lang::ZhCn));
        assert_eq!(Lang::from_name("English"), Some(Lang::En));
        assert_eq!(Lang::from_name("zh_tw"), Some(Lang::ZhTw));
        assert_eq!(Lang::from_name("日本語"), Some(Lang::Ja));
        assert_eq!(Lang::from_name(""), None);
    }

    #[test]
    fn maps_service_codes() {
        assert_eq!(service_code("google", Lang::ZhCn), Some("zh-CN"));
        assert_eq!(service_code("baidu", Lang::Ja), Some("jp"));
        assert_eq!(service_code("deepl", Lang::ZhCn), Some("ZH"));
        assert_eq!(service_code_for_name("google", "English"), "en".to_string());
        assert_eq!(
            service_code_for_name("google", "Klingon"),
            "Klingon".to_string()
        );
    }

    #[test]
    fn detects_english_around_code_and_contractions() {
        for text in [
            "Good afternoon.",
            "GOOD EVENING!",
            "Can we meet tomorrow?",
            "Can we talk this afternoon?",
            "Do not ship v2.4 until QA signs off.",
            "Do not merge PR #72 until CI passes.",
            "Run `git status --short` before editing src/main.rs. Keep API_KEY unchanged.",
            "We're on the same page about the launch date.",
        ] {
            assert_eq!(detect_lang(text), Some(Lang::En));
        }
        assert_eq!(detect_lang("Bonjour tout le monde"), Some(Lang::Fr));
    }

    #[test]
    fn distinguishes_flight_notices_from_kana_and_danish() {
        assert_eq!(detect_lang("Meet at gate B12 at 08:45."), Some(Lang::En));
        assert_eq!(
            detect_lang(
                "Flight AB217 ・ Gate B12\nBoarding starts at 08:45. Please bring your ID."
            ),
            Some(Lang::En)
        );
        assert_eq!(detect_lang("ゲート・B12"), Some(Lang::Ja));
        assert_eq!(detect_lang("Vi mødes ved B12 kl. 08:45."), Some(Lang::Da));
    }

    #[test]
    fn short_messages_use_more_than_trigrams() {
        for sample in [
            "Can you join us on Friday?",
            "What time works for you?",
            "Do you have a minute?",
            "Let's talk next week.",
            "Thanks for your help!",
            "We are running late.",
            "See you tomorrow.",
            "Please let me know.",
            "Could I have your notes?",
            "When should we leave?",
            "Sorry for the delay.",
        ] {
            assert_eq!(detect_lang(sample), Some(Lang::En), "{sample}");
        }
        for sample in [
            "Vi ses i morgen",
            "Vous pouvez venir demain",
            "Voi siete pronti",
            "¿Me ayudas con esto?",
            "Wir haben einen Termin",
            "ThisThisThis",
            "for for for",
        ] {
            assert!(!has_english_context(sample), "{sample}");
        }
    }

    #[test]
    fn native_language_names_are_more_reliable_than_short_trigrams() {
        assert_eq!(detect_lang("Français"), Some(Lang::Fr));
        assert_eq!(detect_lang("Español"), Some(Lang::Es));
        assert_eq!(detect_lang("it"), Some(Lang::En));
        assert_eq!(detect_lang("French"), Some(Lang::En));
    }

    #[test]
    fn detects_more_than_chinese_and_english() {
        assert_eq!(detect_lang("こんにちは"), Some(Lang::Ja));
        assert_eq!(detect_lang("안녕하세요"), Some(Lang::Ko));
        assert_eq!(detect_lang("Bonjour tout le monde"), Some(Lang::Fr));
        assert!(is_my_language("これは日本語です", "日本語"));
    }

    #[test]
    fn urls_and_emails_are_not_misclassified_as_natural_language() {
        assert_eq!(detect_lang("https://example.com/foo?bar=1"), None);
        assert_eq!(detect_lang("http://127.0.0.1:60828/v1/services"), None);
        assert_eq!(detect_lang("alice.smith@example.org"), None);
    }
}
