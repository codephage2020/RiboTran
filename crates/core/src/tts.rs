//! Built-in speech synthesis services.

use std::sync::atomic::AtomicBool;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::Value;

use crate::language::{self, Lang, service_code};
use crate::service::{ServiceDefinition, ServiceEntry};
use crate::translate::{
    JsonRequests, SecretSource, ServiceError, check_active, lingva_base, lingva_response,
    percent_encode,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Speech {
    pub audio: Vec<u8>,
    pub media_type: String,
}

impl Speech {
    /// Streaming WAV encoders can leave both sizes unknown. Finalize the buffered
    /// recording for file readers, allowing other chunks between fmt and data.
    pub fn wav(mut audio: Vec<u8>) -> Result<Self, ServiceError> {
        let invalid = || ServiceError::Decode("朗读服务返回了无效的 WAV 音频。".into());
        if audio.len() < 44
            || audio.len() > 32 * 1024 * 1024
            || &audio[..4] != b"RIFF"
            || &audio[8..12] != b"WAVE"
        {
            return Err(invalid());
        }
        let len = audio.len();
        let mut offset = 12;
        let mut format = false;
        while let Some(header) = audio.get(offset..offset + 8) {
            let size = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
            if &header[..4] == b"data" && format {
                let remaining = len - offset - 8;
                if remaining == 0 {
                    return Err(invalid());
                }
                if size == u32::MAX as usize || size == 0 {
                    audio[offset + 4..offset + 8]
                        .copy_from_slice(&(remaining as u32).to_le_bytes());
                } else if size > remaining {
                    return Err(invalid());
                }
                audio[4..8].copy_from_slice(&((len - 8) as u32).to_le_bytes());
                return Ok(Self {
                    audio,
                    media_type: "audio/wav".into(),
                });
            }
            if size > len - offset - 8 {
                return Err(invalid());
            }
            if &header[..4] == b"fmt " {
                let fmt = &audio[offset + 8..offset + 8 + size];
                if fmt.len() < 16
                    || fmt[..2] == [0; 2]
                    || fmt[2..4] == [0; 2]
                    || fmt[4..8] == [0; 4]
                    || fmt[12..14] == [0; 2]
                {
                    return Err(invalid());
                }
                format = true;
            }
            offset += 8 + size + size % 2;
        }
        Err(invalid())
    }

    pub fn audio_base64(&self) -> String {
        BASE64.encode(&self.audio)
    }
}

/// Detect once and preserve the user's regional preference for the matching language.
pub fn speech_language(text: &str, mine: &str, foreign: &str) -> String {
    let detected = language::detect_lang(text);
    [mine, foreign]
        .into_iter()
        .find(|name| language::matches_my_language(text, detected, name))
        .or_else(|| detected.map(Lang::display_name))
        .unwrap_or(foreign)
        .to_owned()
}

pub fn voice_tag(language: &str) -> String {
    if matches!(language.to_ascii_lowercase().as_str(), "en-us" | "en-gb") {
        return language.to_owned();
    }
    Lang::from_name(language)
        .map(Lang::code)
        .unwrap_or(language)
        .replace('_', "-")
}

/// Synthesize speech. `None` means the platform's own voice should be used.
pub fn synthesize(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    secrets: &dyn SecretSource,
    text: &str,
    language: &str,
) -> Result<Option<Speech>, ServiceError> {
    synthesize_with_cancel(
        definition,
        entry,
        secrets,
        text,
        language,
        &AtomicBool::new(false),
    )
}

pub fn synthesize_with_cancel(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
    _secrets: &dyn SecretSource,
    text: &str,
    language: &str,
    cancel: &AtomicBool,
) -> Result<Option<Speech>, ServiceError> {
    check_active(cancel)?;
    if text.trim().is_empty() {
        return Err(ServiceError::Decode("请提供朗读文字。".into()));
    }
    match definition.id {
        "system" => Ok(None),
        "kokoro" | "phonon" => {
            if text.chars().count() > 4096 {
                return Err(ServiceError::Decode(
                    "本机语音模型每次最多朗读 4096 个字符，请分段朗读。".into(),
                ));
            }
            let (voice, speed) = voice_options(definition, entry, language)?;
            let audio = crate::local::speech(definition, entry, text, voice, speed, cancel)?;
            Speech::wav(audio).map(Some)
        }
        "lingva" => lingva(
            entry,
            definition,
            text,
            language,
            &JsonRequests::new(cancel),
        )
        .map(Some),
        other => Err(ServiceError::Unsupported(format!(
            "没有实现服务「{other}」"
        ))),
    }
}

fn voice_options<'a>(
    definition: &'static ServiceDefinition,
    entry: &'a ServiceEntry,
    language: &str,
) -> Result<(&'a str, Option<f64>), ServiceError> {
    let lang = Lang::from_name(language).unwrap_or(Lang::Auto);
    let voice = entry.option(definition, "voice").trim();
    if definition.id == "phonon" {
        if !matches!(lang, Lang::En | Lang::Auto) {
            return Err(ServiceError::Decode(
                "Phonon 31M 适合英文。中文可选择系统语音或 Kokoro。".into(),
            ));
        }
        return Ok((voice, None));
    }
    let speed = kokoro_speed(definition, entry)?;
    let voice = if voice.eq_ignore_ascii_case("auto") || voice.is_empty() {
        match lang {
            Lang::ZhCn | Lang::ZhTw => "zf_xiaobei",
            Lang::En | Lang::Auto => "af_heart",
            Lang::Ja => "jf_alpha",
            Lang::Fr => "ff_siwis",
            Lang::Es => "ef_dora",
            Lang::It => "if_sara",
            Lang::PtBr | Lang::PtPt => "pf_dora",
            Lang::Hi => "hf_alpha",
            _ => return Err(ServiceError::UnsupportedLanguage(language.into())),
        }
    } else {
        voice
    };
    Ok((voice, Some(speed)))
}

pub(crate) fn kokoro_speed(
    definition: &'static ServiceDefinition,
    entry: &ServiceEntry,
) -> Result<f64, ServiceError> {
    entry
        .option(definition, "speed")
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|s| (0.5..=2.).contains(s))
        .ok_or_else(|| ServiceError::Decode("Kokoro 语速请填写 0.5 到 2 之间的数字。".into()))
}

fn lingva(
    entry: &ServiceEntry,
    definition: &'static ServiceDefinition,
    text: &str,
    language: &str,
    requests: &JsonRequests<'_>,
) -> Result<Speech, ServiceError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ServiceError::Decode("朗读内容不能为空。".to_string()));
    }
    let base = lingva_base(entry, definition)?;
    let code = crate::language::Lang::from_name(language)
        .and_then(|lang| service_code("lingva", lang))
        .unwrap_or("auto");
    let url = format!("{base}/api/v1/audio/{code}/{}", percent_encode(text));
    let value = lingva_response(url, requests)?;
    parse_lingva(&value)
}

fn parse_lingva(value: &Value) -> Result<Speech, ServiceError> {
    let Some(items) = value.get("audio").and_then(Value::as_array) else {
        return Err(ServiceError::Provider("Lingva 没有返回音频".to_string()));
    };
    let mut audio = Vec::with_capacity(items.len());
    for item in items {
        let Some(byte) = item.as_u64().and_then(|value| u8::try_from(value).ok()) else {
            return Err(ServiceError::Provider(
                "Lingva 返回的音频格式不对".to_string(),
            ));
        };
        audio.push(byte);
    }
    if audio.is_empty() {
        return Err(ServiceError::Provider("Lingva 返回了空音频".to_string()));
    }
    Ok(Speech {
        audio,
        media_type: "audio/mpeg".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{ServiceKind, definition};

    #[test]
    fn wav_repairs_stream_lengths_after_padded_chunks_but_rejects_truncation() {
        let mut wav = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0".to_vec();
        wav.extend_from_slice(b"JUNK\x01\0\0\0x\0data\xff\xff\xff\xff\x01\0\x02\0");
        let fixed = Speech::wav(wav).unwrap();
        assert_eq!(fixed.media_type, "audio/wav");
        assert_eq!(
            fixed.audio[4..8],
            (fixed.audio.len() as u32 - 8).to_le_bytes()
        );
        assert_eq!(fixed.audio[50..54], 4_u32.to_le_bytes());
        assert!(Speech::wav(fixed.audio[..57].to_owned()).is_err());
        let mut broken = fixed.audio;
        broken[22] = 0;
        assert!(Speech::wav(broken).is_err());
        assert!(Speech::wav(b"<html>server error</html>".to_vec()).is_err());
    }

    #[test]
    fn local_voice_options_handle_language_and_reject_invalid_rates() {
        let def = definition(ServiceKind::Tts, "kokoro").unwrap();
        let mut entry = ServiceEntry::new(ServiceKind::Tts, "kokoro");
        for (lang, voice) in [
            ("zh", "zf_xiaobei"),
            ("English", "af_heart"),
            ("ja", "jf_alpha"),
        ] {
            assert_eq!(
                voice_options(def, &entry, lang).unwrap(),
                (voice, Some(1.0))
            );
        }
        assert!(voice_options(def, &entry, "de").is_err());
        entry.options.insert("voice".into(), "af_bella".into());
        assert_eq!(voice_options(def, &entry, "en").unwrap().0, "af_bella");
        for speed in ["0", "2.01", "NaN", "fast"] {
            entry.options.insert("speed".into(), speed.into());
            assert!(crate::local::validate(def, &entry).is_err());
        }
        let phonon = definition(ServiceKind::Tts, "phonon").unwrap();
        let entry = ServiceEntry::new(ServiceKind::Tts, "phonon");
        assert!(voice_options(phonon, &entry, "中文").is_err());
        assert_eq!(
            voice_options(phonon, &entry, "en").unwrap(),
            ("default", None)
        );
    }

    #[test]
    fn native_voice_tags_keep_supported_regional_preferences() {
        assert_eq!(voice_tag("繁體中文"), "zh-tw");
        assert_eq!(voice_tag("en-GB"), "en-GB");
        assert_eq!(
            speech_language("这是我的书。", "简体中文", "English"),
            "简体中文"
        );
        assert_eq!(
            speech_language("The train is here.", "简体中文", "English"),
            "English"
        );
    }

    #[test]
    fn system_speech_stays_in_the_platform() {
        let service = definition(ServiceKind::Tts, "system").unwrap();
        let entry = ServiceEntry::new(ServiceKind::Tts, "system");
        assert!(
            synthesize(
                service,
                &entry,
                &crate::translate::NoSecrets,
                "hi",
                "English"
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn cancellation_blocks_platform_speech_and_the_lingva_request() {
        let cancel = AtomicBool::new(true);
        let system = definition(ServiceKind::Tts, "system").unwrap();
        let error = synthesize_with_cancel(
            system,
            &ServiceEntry::new(system.kind, system.id),
            &crate::translate::NoSecrets,
            "private text",
            "English",
            &cancel,
        )
        .unwrap_err();
        assert!(error.explanation().contains("已停止"));

        let service = definition(ServiceKind::Tts, "lingva").unwrap();
        let mut entry = ServiceEntry::new(service.kind, service.id);
        entry
            .options
            .insert("request_path".into(), "https://example.org".into());
        let requests = JsonRequests {
            cancel: &cancel,
            send: &|_| panic!("cancelled speech reached the transport"),
        };
        let error = lingva(&entry, service, "private text", "English", &requests).unwrap_err();
        assert!(error.explanation().contains("已停止"));
    }

    #[test]
    fn lingva_audio_arrays_become_bytes() {
        let value: Value = serde_json::from_str(r#"{"audio":[73,68,51]}"#).unwrap();
        assert_eq!(parse_lingva(&value).unwrap().audio, b"ID3");
        assert!(parse_lingva(&serde_json::json!({"audio": []})).is_err());
        assert!(parse_lingva(&serde_json::json!({"audio": [256]})).is_err());
    }

    #[test]
    fn lingva_rejects_empty_speech_text() {
        let service = definition(ServiceKind::Tts, "lingva").unwrap();
        let mut entry = ServiceEntry::new(ServiceKind::Tts, "lingva");
        entry
            .options
            .insert("request_path".into(), "https://example.org".into());
        let error = synthesize(
            service,
            &entry,
            &crate::translate::NoSecrets,
            "   ",
            "English",
        )
        .unwrap_err();
        assert!(matches!(error, ServiceError::Decode(_)));
    }
}
