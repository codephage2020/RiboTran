//! Launch at login.
//!
//! macOS uses a per-user LaunchAgent, which gives a developer build the behaviour without
//! an entitlement or a signed bundle. Windows uses the standard per-user `Run` key, which
//! every installed build can write without elevation.

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;

    const LABEL: &str = "com.ribotran.RiboTran";

    fn plist_path() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist"))
        })
    }

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    fn launch_agent_plist(path: &std::path::Path) -> Result<String, String> {
        let executable = path
            .to_str()
            .filter(|path| {
                // XML 1.0 permits these three control characters in text nodes.
                path.chars().all(|c| match c {
                    '\t' | '\n' | '\r' => true,
                    '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => false,
                    _ => true,
                })
            })
            .ok_or_else(|| "应用路径包含启动项不支持的字符，请移动应用后重试。".to_string())?
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\r', "&#13;");
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{executable}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
  <key>LimitLoadToSessionType</key>
  <string>Aqua</string>
</dict>
</plist>
"#
        ))
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        let Some(path) = plist_path() else {
            return Err("找不到用户目录".to_string());
        };
        if enabled {
            let Some(parent) = path.parent() else {
                return Err("找不到 LaunchAgents 目录".to_string());
            };
            std::fs::create_dir_all(parent)
                .map_err(|_| "请检查用户目录和 LaunchAgents 文件夹的权限。".to_string())?;
            let executable = std::env::current_exe().map_err(|error| error.to_string())?;
            let plist = launch_agent_plist(&executable)?;
            std::fs::write(&path, plist).map_err(|_| {
                "无法写入启动项，请检查 LaunchAgents 文件夹的写入权限。".to_string()
            })?;
            // Replace any previous registration so a moved binary takes effect.
            let _ = std::process::Command::new("/bin/launchctl")
                .args(["bootout", &format!("gui/{}/{}", uid(), LABEL)])
                .status();
            let status = std::process::Command::new("/bin/launchctl")
                .args([
                    "bootstrap",
                    &format!("gui/{}", uid()),
                    &path.display().to_string(),
                ])
                .status()
                .map_err(|error| error.to_string())?;
            if !status.success() {
                return Err("launchctl 无法加载这个 LaunchAgent".to_string());
            }
            Ok(())
        } else {
            let _ = std::process::Command::new("/bin/launchctl")
                .args(["bootout", &format!("gui/{}/{}", uid(), LABEL)])
                .status();
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error.to_string()),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::Write;
        use std::process::{Command, Stdio};

        #[test]
        fn launch_agent_preserves_the_executable_path() {
            let path = "/Applications/中文 & <QA>/RiboTran.app/Contents/MacOS/ribotran";
            let plist = launch_agent_plist(path.as_ref()).unwrap();
            let mut plutil = Command::new("/usr/bin/plutil")
                .args(["-convert", "json", "-o", "-", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            plutil
                .stdin
                .take()
                .unwrap()
                .write_all(plist.as_bytes())
                .unwrap();
            let output = plutil.wait_with_output().unwrap();
            assert!(output.status.success());
            let item: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(item["ProgramArguments"], serde_json::json!([path]));
            assert_eq!(item["Label"], LABEL);
            assert_eq!(item["RunAtLoad"], true);
        }

        #[test]
        fn launch_agent_rejects_invalid_xml_characters() {
            assert!(launch_agent_plist("/Apps/invalid\u{1}/ribotran".as_ref()).is_err());
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::os::windows::process::CommandExt;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "RiboTran";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        if !enabled {
            return crate::platform::app::remove_login_item(RUN_KEY, VALUE)
                .map_err(|error| error.to_string());
        }
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let command = format!("\"{}\"", executable.display());
        let key = format!(r"HKCU\{RUN_KEY}");
        let status = std::process::Command::new("reg")
            .args([
                "add", &key, "/v", VALUE, "/t", "REG_SZ", "/d", &command, "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|error| error.to_string())?;
        if !status.success() {
            return Err("无法写入开机启动的注册表项".to_string());
        }
        Ok(())
    }
}

pub use imp::set_enabled;
