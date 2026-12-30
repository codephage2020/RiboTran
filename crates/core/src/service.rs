//! The service registry: which translation, recognition, speech and wordbook services
//! exist, what each one needs configured, and how a service entry is stored.
//!
//! Only identifiers and configuration live here. The requests themselves are built in
//! `translate`, `recognize`, `tts` and `collection`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum ServiceKind {
    #[default]
    Translate,
    Recognize,
    Tts,
    Collection,
}

impl ServiceKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Translate => "translate",
            Self::Recognize => "recognize",
            Self::Tts => "tts",
            Self::Collection => "collection",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Translate => "翻译",
            Self::Recognize => "截图识别",
            Self::Tts => "朗读",
            Self::Collection => "生词本",
        }
    }
}

/// One configuration field a service may need.
#[derive(Clone, Copy, Debug)]
pub struct ServiceField {
    pub key: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub default: &'static str,
    /// Secret fields are stored in the keychain, never in the configuration file.
    pub secret: bool,
}

impl ServiceField {
    pub const fn text(
        key: &'static str,
        label: &'static str,
        placeholder: &'static str,
        default: &'static str,
    ) -> Self {
        Self {
            key,
            label,
            placeholder,
            default,
            secret: false,
        }
    }

    pub const fn secret(key: &'static str, label: &'static str, placeholder: &'static str) -> Self {
        Self {
            key,
            label,
            placeholder,
            default: "",
            secret: true,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ServiceDefinition {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: ServiceKind,
    /// A short line under the name in Settings.
    pub note: &'static str,
    pub fields: &'static [ServiceField],
    /// The service works without any account or key.
    pub free: bool,
}

impl ServiceDefinition {
    pub fn field(&self, key: &str) -> Option<&'static ServiceField> {
        self.fields.iter().find(|field| field.key == key)
    }

    pub fn is_dictionary(&self) -> bool {
        self.kind == ServiceKind::Translate && self.id.ends_with("dict")
    }

    /// Only built-in, fixed local routes qualify. A custom gateway may forward to a cloud.
    pub fn is_local(&self) -> bool {
        self.ollama_model().is_some()
            || matches!(
                (self.kind, self.id),
                (ServiceKind::Translate, "ecdict")
                    | (ServiceKind::Recognize, "system" | "rapid" | "qrcode")
                    | (ServiceKind::Tts, "system" | "kokoro")
            )
    }

    /// Keep model tags out of incoming tool arguments and the command line.
    pub fn ollama_model(&self) -> Option<&'static str> {
        match (self.kind, self.id) {
            (ServiceKind::Translate, "translategemma") => Some("translategemma:4b"),
            (ServiceKind::Translate, "qwen3") => Some("qwen3:1.7b"),
            (ServiceKind::Translate, "qwen3-small") => Some("qwen3:0.6b"),
            (ServiceKind::Recognize, "glm-ocr") => Some("glm-ocr:q8_0"),
            (ServiceKind::Tts, "phonon") => Some("phonon"),
            _ => None,
        }
    }
}

const NONE: &[ServiceField] = &[];
const OLLAMA_PORT: ServiceField = ServiceField::text("port", "本机端口", "11434", "11434");

pub(crate) const TRANSMART_ENDPOINT: &str = "https://transmart.qq.com/api/imt";

pub const TRANSLATE_SERVICES: &[ServiceDefinition] = &[
    ServiceDefinition {
        id: "qwen3",
        name: "Qwen3 1.7B",
        kind: ServiceKind::Translate,
        note: "日常翻译、语境解读和写作。使用本机 Ollama，约 1.4 GB。",
        fields: &[OLLAMA_PORT],
        free: true,
    },
    ServiceDefinition {
        id: "qwen3-small",
        name: "Qwen3 0.6B",
        kind: ServiceKind::Translate,
        note: "适合短句和校对。建议复核时间与否定语气。使用本机 Ollama，约 523 MB。",
        fields: &[OLLAMA_PORT],
        free: true,
    },
    ServiceDefinition {
        id: "translategemma",
        name: "TranslateGemma 4B",
        kind: ServiceKind::Translate,
        note: "专用翻译模型，使用本机 Ollama。模型约 3.3 GB。",
        fields: &[OLLAMA_PORT],
        free: true,
    },
    ServiceDefinition {
        id: "google",
        name: "Google",
        kind: ServiceKind::Translate,
        note: "免费接口，可替换为自建地址",
        fields: &[ServiceField::text(
            "custom_url",
            "地址",
            "https://translate.google.com",
            "https://translate.google.com",
        )],
        free: true,
    },
    ServiceDefinition {
        id: "bing",
        name: "微软翻译（Azure）",
        kind: ServiceKind::Translate,
        note: "Microsoft Translator，使用 Azure 资源密钥",
        fields: &[
            ServiceField::secret("key", "Azure 密钥", "Translator 资源密钥"),
            ServiceField::text("region", "区域", "全局资源留空，如 eastasia", ""),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "deepl",
        name: "DeepL",
        kind: ServiceKind::Translate,
        note: "API Free 需免费密钥，也支持 Pro 和 DeepLX",
        fields: &[
            ServiceField::text("type", "方式", "free / api / deeplx", "free"),
            ServiceField::secret("auth_key", "API Key", "API Free 密钥以 :fx 结尾"),
            ServiceField::text(
                "custom_url",
                "DeepLX 地址",
                "http://127.0.0.1:1188/translate",
                "",
            ),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "baidu",
        name: "百度翻译",
        kind: ServiceKind::Translate,
        note: "通用文本翻译",
        fields: &[
            ServiceField::secret("appid", "APP ID", "百度翻译 APP ID"),
            ServiceField::secret("secret", "密钥", "百度翻译密钥"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "baidu_field",
        name: "百度翻译（领域）",
        kind: ServiceKind::Translate,
        note: "按领域优化的翻译",
        fields: &[
            ServiceField::secret("appid", "APP ID", "百度翻译 APP ID"),
            ServiceField::secret("secret", "密钥", "百度翻译密钥"),
            ServiceField::text("field", "领域", "it / finance / machinery", "it"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "youdao",
        name: "有道翻译",
        kind: ServiceKind::Translate,
        note: "文本与单词释义",
        fields: &[
            ServiceField::secret("appkey", "应用 ID", "有道应用 ID"),
            ServiceField::secret("key", "应用密钥", "有道应用密钥"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "caiyun",
        name: "彩云小译",
        kind: ServiceKind::Translate,
        note: "文本翻译",
        fields: &[ServiceField::secret("token", "Token", "彩云小译 Token")],
        free: false,
    },
    ServiceDefinition {
        id: "tencent",
        name: "腾讯翻译君",
        kind: ServiceKind::Translate,
        note: "腾讯云机器翻译",
        fields: &[
            ServiceField::secret("secret_id", "SecretId", "腾讯云 SecretId"),
            ServiceField::secret("secret_key", "SecretKey", "腾讯云 SecretKey"),
            ServiceField::text("region", "区域", "ap-beijing", "ap-beijing"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "transmart",
        name: "腾讯交互翻译",
        kind: ServiceKind::Translate,
        note: "使用腾讯在线接口，也可连接自建兼容服务",
        fields: &[
            ServiceField::text("username", "用户名", "可选", ""),
            ServiceField::secret("token", "Token", "可选"),
            ServiceField::text(
                "request_path",
                "接口地址",
                "自建接口仅匿名请求",
                TRANSMART_ENDPOINT,
            ),
        ],
        free: true,
    },
    ServiceDefinition {
        id: "volcengine",
        name: "火山翻译",
        kind: ServiceKind::Translate,
        note: "火山引擎机器翻译",
        fields: &[
            ServiceField::secret("appid", "Access Key", "火山引擎 Access Key"),
            ServiceField::secret("secret", "Secret Key", "火山引擎 Secret Key"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "alibaba",
        name: "阿里翻译",
        kind: ServiceKind::Translate,
        note: "阿里云机器翻译",
        fields: &[
            ServiceField::secret("accesskey_id", "AccessKey ID", "阿里云 AccessKey ID"),
            ServiceField::secret(
                "accesskey_secret",
                "AccessKey Secret",
                "阿里云 AccessKey Secret",
            ),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "niutrans",
        name: "小牛翻译",
        kind: ServiceKind::Translate,
        note: "文本翻译",
        fields: &[
            ServiceField::secret("apikey", "API Key", "小牛翻译 API Key"),
            ServiceField::text("https", "使用 HTTPS", "true", "true"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "yandex",
        name: "Yandex",
        kind: ServiceKind::Translate,
        note: "免费接口",
        fields: NONE,
        free: true,
    },
    ServiceDefinition {
        id: "lingva",
        name: "Lingva",
        kind: ServiceKind::Translate,
        note: "请填写可信的 Lingva 实例地址",
        fields: &[ServiceField::text(
            "request_path",
            "地址",
            "https://your-instance.example",
            "",
        )],
        free: true,
    },
    ServiceDefinition {
        id: "ecdict",
        name: "离线英汉词典",
        kind: ServiceKind::Translate,
        note: "查询单词和短语",
        fields: NONE,
        free: true,
    },
    ServiceDefinition {
        id: "bing_dict",
        name: "Bing 词典",
        kind: ServiceKind::Translate,
        note: "单词释义、发音与变形",
        fields: NONE,
        free: true,
    },
    ServiceDefinition {
        id: "cambridge_dict",
        name: "剑桥词典",
        kind: ServiceKind::Translate,
        note: "英汉单词释义",
        fields: NONE,
        free: true,
    },
    ServiceDefinition {
        id: "gemini",
        name: "Gemini",
        kind: ServiceKind::Translate,
        note: "Google Gemini 翻译",
        fields: &[
            ServiceField::secret("api_key", "API Key", "Gemini API Key"),
            ServiceField::text("model", "模型", "gemini-pro", "gemini-pro"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "chatglm",
        name: "智谱 AI",
        kind: ServiceKind::Translate,
        note: "GLM 系列模型",
        fields: &[
            ServiceField::secret("api_key", "API Key", "智谱 API Key"),
            ServiceField::text("model", "模型", "glm-4-flash", "glm-4-flash"),
        ],
        free: false,
    },
];

pub const RECOGNIZE_SERVICES: &[ServiceDefinition] = &[
    ServiceDefinition {
        id: "system",
        name: "系统 OCR",
        kind: ServiceKind::Recognize,
        #[cfg(target_os = "windows")]
        note: "在本机识别，依赖已安装的 OCR 语言包。中英混排和票据建议用内置 Rapid OCR。",
        #[cfg(not(target_os = "windows"))]
        note: "在本机识别，效果随系统版本而异。中英混排和票据建议用内置 Rapid OCR。",
        fields: NONE,
        free: true,
    },
    ServiceDefinition {
        id: "rapid",
        name: "Rapid OCR",
        kind: ServiceKind::Recognize,
        note: "已内置 PP-OCRv6 Tiny，可直接在本机离线识别截图和图片。",
        fields: NONE,
        free: true,
    },
    ServiceDefinition {
        id: "glm-ocr",
        name: "GLM-OCR",
        kind: ServiceKind::Recognize,
        note: "识别复杂版面中的文字，使用本机 Ollama。模型约 1.8 GB。",
        fields: &[OLLAMA_PORT],
        free: true,
    },
    ServiceDefinition {
        id: "qrcode",
        name: "二维码",
        kind: ServiceKind::Recognize,
        note: "本机解码二维码，图片不上传",
        fields: NONE,
        free: true,
    },
    ServiceDefinition {
        id: "baidu",
        name: "百度 OCR",
        kind: ServiceKind::Recognize,
        note: "通用文字识别",
        fields: &[
            ServiceField::secret("client_id", "API Key", "百度 OCR API Key"),
            ServiceField::secret("client_secret", "Secret Key", "百度 OCR Secret Key"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "baidu_accurate",
        name: "百度 OCR（高精度）",
        kind: ServiceKind::Recognize,
        note: "高精度文字识别",
        fields: &[
            ServiceField::secret("client_id", "API Key", "百度 OCR API Key"),
            ServiceField::secret("client_secret", "Secret Key", "百度 OCR Secret Key"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "baidu_img",
        name: "百度图片翻译",
        kind: ServiceKind::Recognize,
        note: "识别并直接翻译图中的文字",
        fields: &[
            ServiceField::secret("appid", "APP ID", "百度翻译 APP ID"),
            ServiceField::secret("secret", "密钥", "百度翻译密钥"),
            ServiceField::text("from", "源语言", "auto", "auto"),
            ServiceField::text("to", "目标语言", "zh", "zh"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "tencent",
        name: "腾讯 OCR",
        kind: ServiceKind::Recognize,
        note: "通用印刷体识别",
        fields: &[
            ServiceField::secret("secret_id", "SecretId", "腾讯云 SecretId"),
            ServiceField::secret("secret_key", "SecretKey", "腾讯云 SecretKey"),
            ServiceField::text("region", "区域", "ap-beijing", "ap-beijing"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "tencent_accurate",
        name: "腾讯 OCR（高精度）",
        kind: ServiceKind::Recognize,
        note: "高精度印刷体识别",
        fields: &[
            ServiceField::secret("secret_id", "SecretId", "腾讯云 SecretId"),
            ServiceField::secret("secret_key", "SecretKey", "腾讯云 SecretKey"),
            ServiceField::text("region", "区域", "ap-beijing", "ap-beijing"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "tencent_img",
        name: "腾讯图片翻译",
        kind: ServiceKind::Recognize,
        note: "识别并直接翻译图中的文字",
        fields: &[
            ServiceField::secret("secret_id", "SecretId", "腾讯云 SecretId"),
            ServiceField::secret("secret_key", "SecretKey", "腾讯云 SecretKey"),
            ServiceField::text("region", "区域", "ap-beijing", "ap-beijing"),
            ServiceField::text("from", "源语言", "auto", "auto"),
            ServiceField::text("to", "目标语言", "zh", "zh"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "volcengine",
        name: "火山 OCR",
        kind: ServiceKind::Recognize,
        note: "通用文字识别",
        fields: &[
            ServiceField::secret("appid", "Access Key", "火山引擎 Access Key"),
            ServiceField::secret("secret", "Secret Key", "火山引擎 Secret Key"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "xfyun",
        name: "讯飞 OCR",
        kind: ServiceKind::Recognize,
        note: "中文与英文混排的印刷体识别",
        fields: &[
            ServiceField::secret("appid", "APPID", "讯飞开放平台 APPID"),
            ServiceField::secret("apikey", "APIKey", "讯飞开放平台 APIKey"),
            ServiceField::secret("apisecret", "APISecret", "讯飞开放平台 APISecret"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "simple_latex",
        name: "Simple LaTeX",
        kind: ServiceKind::Recognize,
        note: "公式识别",
        fields: &[ServiceField::secret("token", "Token", "SimpleTex Token")],
        free: false,
    },
    ServiceDefinition {
        id: "ocrspace",
        name: "OCR.Space",
        kind: ServiceKind::Recognize,
        note: "通用文字识别，可免费使用",
        fields: &[
            ServiceField::secret("api_key", "API Key", "helloworld 可试用"),
            ServiceField::text("language", "语言", "chs", "chs"),
        ],
        free: true,
    },
];

pub const TTS_SERVICES: &[ServiceDefinition] = &[
    ServiceDefinition {
        id: "system",
        name: "系统语音",
        kind: ServiceKind::Tts,
        note: "使用系统朗读，不联网",
        fields: NONE,
        free: true,
    },
    ServiceDefinition {
        id: "kokoro",
        name: "Kokoro 82M",
        kind: ServiceKind::Tts,
        note: "请先启动本机 Kokoro-FastAPI。声线填 auto 时按语种选择。",
        fields: &[
            ServiceField::text("port", "本机端口", "8880", "8880"),
            ServiceField::text("voice", "声线", "auto / zf_xiaobei / af_heart", "auto"),
            ServiceField::text("speed", "语速", "0.5–2", "1"),
        ],
        free: true,
    },
    ServiceDefinition {
        id: "phonon",
        name: "Phonon 31M",
        kind: ServiceKind::Tts,
        note: "英文朗读，使用本机 Ollama 的语音功能。模型约 113 MB。",
        fields: &[
            OLLAMA_PORT,
            ServiceField::text("voice", "声线", "default / Zoey / Easton", "default"),
        ],
        free: true,
    },
    ServiceDefinition {
        id: "lingva",
        name: "Lingva 语音",
        kind: ServiceKind::Tts,
        note: "请填写可信的 Lingva 实例地址",
        fields: &[ServiceField::text(
            "request_path",
            "地址",
            "https://your-instance.example",
            "",
        )],
        free: true,
    },
];

pub const COLLECTION_SERVICES: &[ServiceDefinition] = &[
    ServiceDefinition {
        id: "anki",
        name: "Anki",
        kind: ServiceKind::Collection,
        note: "通过 AnkiConnect 写入卡片",
        fields: &[
            ServiceField::text(
                "endpoint",
                "AnkiConnect 地址",
                "http://127.0.0.1:8765",
                "http://127.0.0.1:8765",
            ),
            ServiceField::text("deck", "牌组", "RiboTran", "RiboTran"),
            ServiceField::text("model", "笔记类型", "Basic", "Basic"),
            ServiceField::text("front", "正面模板", "{{text}}", "{{text}}"),
            ServiceField::text("back", "背面模板", "{{translation}}", "{{translation}}"),
        ],
        free: true,
    },
    ServiceDefinition {
        id: "eudic",
        name: "欧路词典",
        kind: ServiceKind::Collection,
        note: "写入欧路生词本",
        fields: &[
            ServiceField::secret("token", "授权 Token", "欧路开放 API Token"),
            ServiceField::text("language", "语言", "en", "en"),
        ],
        free: false,
    },
    ServiceDefinition {
        id: "webhook",
        name: "自定义接口",
        kind: ServiceKind::Collection,
        note: "POST JSON 到你自己的地址",
        fields: &[
            ServiceField::text("endpoint", "地址", "https://example.com/wordbook", ""),
            ServiceField::secret("token", "Token", "可选"),
        ],
        free: true,
    },
];

pub fn definitions(kind: ServiceKind) -> &'static [ServiceDefinition] {
    match kind {
        ServiceKind::Translate => TRANSLATE_SERVICES,
        ServiceKind::Recognize => RECOGNIZE_SERVICES,
        ServiceKind::Tts => TTS_SERVICES,
        ServiceKind::Collection => COLLECTION_SERVICES,
    }
}

pub fn definition(kind: ServiceKind, id: &str) -> Option<&'static ServiceDefinition> {
    definitions(kind).iter().find(|entry| entry.id == id)
}

/// The saved configuration of one service. Secrets are not here.
///
/// The kind is part of the identity: several services share an id across kinds (Baidu
/// translation and Baidu OCR, Lingva translation and Lingva speech), and their settings are
/// separate.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServiceEntry {
    pub id: String,
    pub kind: ServiceKind,
    /// Whether the service takes part in translation, recognition or synthesis.
    pub enabled: bool,
    pub options: BTreeMap<String, String>,
}

impl ServiceEntry {
    pub fn new(kind: ServiceKind, id: &str) -> Self {
        Self {
            id: id.to_string(),
            kind,
            enabled: false,
            options: BTreeMap::new(),
        }
    }

    pub fn option<'a>(&'a self, definition: &'static ServiceDefinition, key: &str) -> &'a str {
        self.options
            .get(key)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
            .or_else(|| definition.field(key).map(|field| field.default))
            .unwrap_or("")
    }

    /// Only a host belongs in a confirmation. Paths and query strings can contain credentials.
    pub fn endpoint_host(&self, def: &'static ServiceDefinition) -> Option<String> {
        if def.id == "deepl" && self.option(def, "type").trim() != "deeplx" {
            return None;
        }
        ["custom_url", "request_path", "endpoint"]
            .into_iter()
            .filter(|key| def.field(key).is_some_and(|field| !field.secret))
            .find_map(|key| {
                let url = url::Url::parse(self.option(def, key).trim()).ok()?;
                url.host_str().map(str::to_owned)
            })
    }

    pub fn option_bool(&self, definition: &'static ServiceDefinition, key: &str) -> bool {
        matches!(
            self.option(definition, key)
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "yes" | "on"
        )
    }
}

/// Read a service entry from the settings list, creating a disabled default when absent.
pub fn entry_for(list: &[ServiceEntry], kind: ServiceKind, id: &str) -> ServiceEntry {
    list.iter()
        .find(|entry| entry.kind == kind && entry.id == id)
        .cloned()
        .unwrap_or_else(|| ServiceEntry::new(kind, id))
}

/// Insert or replace an entry in a settings list.
pub fn set_entry(list: &mut Vec<ServiceEntry>, entry: ServiceEntry) {
    if let Some(existing) = list
        .iter_mut()
        .find(|item| item.kind == entry.kind && item.id == entry.id)
    {
        *existing = entry;
    } else {
        list.push(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_has_a_unique_id_and_a_known_kind() {
        for kind in [
            ServiceKind::Translate,
            ServiceKind::Recognize,
            ServiceKind::Tts,
            ServiceKind::Collection,
        ] {
            let mut seen = std::collections::HashSet::new();
            for service in definitions(kind) {
                assert_eq!(service.kind, kind);
                assert!(seen.insert(service.id), "duplicate {}", service.id);
                assert!(!service.name.is_empty());
            }
        }
    }

    #[test]
    fn options_fall_back_to_the_definition_default() {
        let entry = ServiceEntry::new(ServiceKind::Translate, "google");
        let service = definition(ServiceKind::Translate, "google").unwrap();
        assert_eq!(
            entry.option(service, "custom_url"),
            "https://translate.google.com"
        );
    }

    #[test]
    fn entries_replace_in_place() {
        let mut list = vec![ServiceEntry::new(ServiceKind::Translate, "google")];
        let mut entry = ServiceEntry::new(ServiceKind::Translate, "google");
        entry.enabled = true;
        set_entry(&mut list, entry);
        assert_eq!(list.len(), 1);
        assert!(list[0].enabled);
    }

    #[test]
    fn the_same_id_in_two_kinds_keeps_two_entries() {
        let mut list = vec![
            ServiceEntry::new(ServiceKind::Translate, "baidu"),
            ServiceEntry::new(ServiceKind::Recognize, "baidu"),
        ];
        let mut ocr = ServiceEntry::new(ServiceKind::Recognize, "baidu");
        ocr.options
            .insert("client_id".to_string(), "ocr-key".to_string());
        set_entry(&mut list, ocr);
        assert_eq!(list.len(), 2);
        assert!(list[0].options.is_empty());
        assert_eq!(
            entry_for(&list, ServiceKind::Recognize, "baidu").options["client_id"],
            "ocr-key"
        );
    }
}
