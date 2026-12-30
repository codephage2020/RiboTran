//! Speech: the system voice and playback of audio returned by a speech service.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static SPEECH_SEQ: AtomicU64 = AtomicU64::new(0);

use objc2::runtime::AnyObject;
// AppKit supplies the same voice identifiers for RiboSpeech and the command-line fallback.
#[allow(deprecated)]
use objc2_app_kit::{
    NSSpeechSynthesizer, NSVoiceAttributeKey, NSVoiceIdentifier, NSVoiceLocaleIdentifier,
};
use objc2_foundation::{NSDictionary, NSString};

/// Read `text` with the system voice, preferring one that speaks `language` (a tag like
/// `zh`). With no matching voice the default one reads it, as `say` would on its own.
pub fn speak(text: &str, language: &str) -> Result<(), String> {
    run_speech(text, language, None)
}

/// Render without starting playback. The caller owns the private output directory.
pub fn render_wav(text: &str, language: &str, path: &std::path::Path) -> Result<(), String> {
    run_speech(text, language, Some(path))
}

fn run_speech(text: &str, language: &str, output: Option<&std::path::Path>) -> Result<(), String> {
    let voice = objc2::rc::autoreleasepool(|_| voice_for(language));
    // Packaged builds have an AVFoundation helper. Keep bare Cargo binaries usable too.
    if let Some(helper) = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join("RiboSpeech")))
        .filter(|path| path.is_file())
    {
        let mut command = Command::new(helper);
        command.arg(voice.as_deref().unwrap_or_default());
        if let Some(path) = output {
            command.arg(path);
        }
        return send_text(command, text);
    }
    let mut command = Command::new("/usr/bin/say");
    if let Some(path) = output {
        command
            .args(["--file-format=WAVE", "--data-format=LEI16@22050", "-o"])
            .arg(path);
    }
    if let Some(voice) = voice {
        command.arg("-v").arg(voice);
    }
    send_text(command, text)
}

fn send_text(mut command: Command, text: &str) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动系统朗读，请检查系统语音设置。".to_string())?;
    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(text.as_bytes()).is_err()
    {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Err("无法把文字交给系统朗读，请缩短内容后重试。".into());
    }
    let status = child
        .wait()
        .map_err(|_| "系统朗读没有完成，请重试。".to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("系统朗读失败，请更换系统语音后重试。".to_string())
    }
}

/// An installed voice that speaks `language`, chosen by quality rather than by position in
/// the list. `say -v ?` prints the novelty voices first — for `zh` that is Eddy, whose
/// eloquence timbre is what makes the system voice sound like an old man.
#[allow(deprecated)]
fn voice_for(language: &str) -> Option<String> {
    let code = language.trim().to_ascii_lowercase().replace('-', "_");
    if code.is_empty() || code == "auto" {
        return None;
    }
    let wanted = language_code(&code);
    objc2::rc::autoreleasepool(|_| {
        let mut best: Option<(u8, i32, String)> = None;
        for voice in NSSpeechSynthesizer::availableVoices().iter() {
            let attributes = NSSpeechSynthesizer::attributesForVoice(&voice);
            let Some(identifier) = attribute(&attributes, unsafe { NSVoiceIdentifier }) else {
                continue;
            };
            let Some(locale) = attribute(&attributes, unsafe { NSVoiceLocaleIdentifier }) else {
                continue;
            };
            let locale = locale.to_ascii_lowercase().replace('-', "_");
            let rank = voice_rank(&identifier);
            if rank < 0 {
                continue;
            }
            let exact = locale == code;
            if !exact && language_code(&locale) != wanted {
                continue;
            }
            let score = (u8::from(exact), rank);
            if best
                .as_ref()
                .is_none_or(|current| score > (current.0, current.1))
            {
                best = Some((score.0, score.1, identifier));
            }
        }
        best.map(|(_, _, identifier)| identifier)
    })
}

/// The language part of a locale tag: `zh_cn` is `zh`, `en_gb` is `en`.
fn language_code(locale: &str) -> &str {
    locale.split('_').next().unwrap_or(locale)
}

/// The quality tier a voice identifier names; the same voice exists as a compact, enhanced
/// or premium download and only the identifier says which one is installed. Negative means
/// never choose it.
fn voice_rank(identifier: &str) -> i32 {
    if identifier.starts_with("com.apple.voice.premium.") {
        4
    } else if identifier.starts_with("com.apple.voice.enhanced.") {
        3
    } else if identifier.starts_with("com.apple.voice.compact.") {
        2
    } else if identifier.starts_with("com.apple.eloquence.") {
        // Eddy, Flo, Grandma, Grandpa, Reed, Rocko, Sandy and Shelley. They are listed
        // first for every language and none of them sounds like a voice reading a text to
        // you.
        -1
    } else {
        1
    }
}

#[allow(deprecated)]
fn attribute(
    attributes: &NSDictionary<NSVoiceAttributeKey, AnyObject>,
    key: &NSVoiceAttributeKey,
) -> Option<String> {
    attributes
        .objectForKey(key)?
        .downcast_ref::<NSString>()
        .map(|value| value.to_string())
}

/// Play an audio file returned by a service. `afplay` handles MP3 and WAV.
pub fn play(audio: &[u8], media_type: &str) -> Result<(), String> {
    let extension = match media_type {
        "audio/wav" | "audio/x-wav" => "wav",
        _ => "mp3",
    };
    let seq = SPEECH_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "ribotran-speech-{}-{}-{seq}.{extension}",
        std::process::id(),
        now_millis()
    ));
    if std::fs::write(&path, audio).is_err() {
        let _ = std::fs::remove_file(&path);
        return Err("无法写入音频文件，请检查磁盘空间和临时目录权限。".to_string());
    }
    let status = Command::new("afplay")
        .arg(&path)
        .status()
        .map_err(|_| "无法播放音频，请检查系统播放器和音频格式。".to_string());
    let _ = std::fs::remove_file(&path);
    let status = status?;
    if status.success() {
        Ok(())
    } else {
        Err("音频没有播放完".to_string())
    }
}

fn now_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_beats_position_in_the_voice_list() {
        assert!(
            voice_rank("com.apple.voice.premium.zh-CN.Tingting")
                > voice_rank("com.apple.voice.enhanced.zh-CN.Tingting")
        );
        assert!(
            voice_rank("com.apple.voice.enhanced.zh-CN.Tingting")
                > voice_rank("com.apple.voice.compact.zh-CN.Tingting")
        );
        assert!(
            voice_rank("com.apple.voice.compact.zh-CN.Tingting")
                > voice_rank("com.apple.speech.synthesis.voice.Kathy")
        );
        // The novelty voices are never chosen, however early the list puts them.
        for voice in [
            "Eddy", "Flo", "Grandma", "Grandpa", "Reed", "Rocko", "Sandy", "Shelley",
        ] {
            let identifier = format!("com.apple.eloquence.zh-CN.{voice}");
            assert!(voice_rank(&identifier) < 0, "{identifier}");
        }
    }

    #[test]
    fn a_locale_is_judged_by_its_language_part() {
        assert_eq!(language_code("zh_cn"), "zh");
        assert_eq!(language_code("en_gb"), "en");
        assert_eq!(language_code("yue"), "yue");
    }
}
