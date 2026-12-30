//! Speech on Windows: the SAPI voice through PowerShell, and audio playback through the
//! media stack PowerShell already carries.

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
static SPEECH_SEQ: AtomicU64 = AtomicU64::new(0);

// Windows PowerShell's Console.In uses the system code page. Rust always writes UTF-8.
const READ_TEXT: &str = "$text = [IO.StreamReader]::new([Console]::OpenStandardInput(), \
                         [Text.Encoding]::UTF8, $false).ReadToEnd();";

/// Read `text` with the system voice, preferring one that speaks `language` (a tag like
/// `zh`). With no matching voice installed the default voice reads it, which is what the
/// rest of Windows does.
pub fn speak(text: &str, language: &str) -> Result<(), String> {
    synthesize(text, language, None)
}

pub fn render_wav(text: &str, language: &str, path: &std::path::Path) -> Result<(), String> {
    synthesize(text, language, Some(path))
}

fn synthesize(text: &str, language: &str, output: Option<&std::path::Path>) -> Result<(), String> {
    let script = "Add-Type -AssemblyName System.Speech; \
                  $voice = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
                  $lang = $env:RIBOTRAN_SPEECH_LANG; \
                  if ($lang) { \
                    $match = @($voice.GetInstalledVoices() | Where-Object { \
                      $_.Enabled -and $_.VoiceInfo.Culture.Name.ToLower().StartsWith($lang) }); \
                    if ($match.Count -gt 0) { $voice.SelectVoice($match[0].VoiceInfo.Name) } \
                  }; \
                  try { \
                    if ($env:RIBOTRAN_WAV) { $voice.SetOutputToWaveFile($env:RIBOTRAN_WAV) }; \
                    $voice.Speak($text) \
                  } finally { $voice.Dispose() }";
    run_speech(text, language, script, output)
}

fn run_speech(
    text: &str,
    language: &str,
    action: &str,
    output: Option<&std::path::Path>,
) -> Result<(), String> {
    let script = format!("$ErrorActionPreference = 'Stop'; {READ_TEXT} {action}");
    let mut child = Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .env(
            "RIBOTRAN_WAV",
            output.map(|p| p.as_os_str()).unwrap_or_default(),
        )
        .env("RIBOTRAN_SPEECH_LANG", language_tag(language))
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("无法启动系统朗读：{error}"))?;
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
        .map_err(|error| format!("系统朗读没有完成：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        // A PowerShell exception can contain file paths and the command itself.
        Err("系统朗读失败，请检查 Windows 语音包和 PowerShell 设置。".into())
    }
}

/// Play an audio file returned by a service.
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
    if let Err(error) = std::fs::write(&path, audio) {
        let _ = std::fs::remove_file(&path);
        return Err(format!("无法写入音频文件：{error}"));
    }
    let script = "$ErrorActionPreference = 'Stop'; \
         Add-Type -AssemblyName PresentationCore; \
         $player = New-Object System.Windows.Media.MediaPlayer; \
         try { \
         $player.Open([Uri]::new($env:RIBOTRAN_SPEECH_PATH)); \
         $player.Play(); \
         $limit = 0; \
         while (-not $player.NaturalDuration.HasTimeSpan -and $limit -lt 60) \
         { Start-Sleep -Milliseconds 100; $limit++ }; \
         if (-not $player.NaturalDuration.HasTimeSpan) { throw 'Unable to open audio' }; \
         Start-Sleep -Milliseconds ([int]$player.NaturalDuration.TimeSpan.TotalMilliseconds) \
         } finally { $player.Close() }";
    let status = Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .env("RIBOTRAN_SPEECH_PATH", &path)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("无法播放音频：{error}"));
    let _ = std::fs::remove_file(&path);
    let status = status?;
    if status.success() {
        Ok(())
    } else {
        Err("音频没有播放完".to_string())
    }
}

/// A language tag safe to hand to the voice lookup: `zh`, `en-GB`, or empty.
fn language_tag(language: &str) -> String {
    language
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .collect::<String>()
        .to_ascii_lowercase()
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
    fn speech_reads_utf8_independently_of_the_windows_code_page() {
        let text = "中文航班 B12，08:46。\r\n✈️";
        let expected: Vec<_> = text.encode_utf16().map(|unit| unit.to_string()).collect();
        let check = format!(
            "if (([int[]]$text.ToCharArray() -join ',') -ne '{}') {{ throw 'Encoding mismatch' }}",
            expected.join(",")
        );
        run_speech(text, "zh-CN", &check, None).unwrap();
    }

    #[test]
    fn invalid_audio_is_not_reported_as_played() {
        assert!(play(b"invalid audio", "audio/wav").is_err());
    }
}
