//! Local handoff for agents with terminal access. Only an explicit Settings
//! action writes a personal skill. Web and MCP clients never see local paths.
use crate::mcp;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const GUIDE: &str = include_str!("../../../skills/ribotran/SKILL.md");
// Frozen copy of the original guide. Match the entire rendered file before
// offering an explicit update, even when the app has also moved.
const PREVIOUS_GUIDE: &str = include_str!("agent/previous.md");
const FALLBACK: &str = "Use `ribotran` from PATH, or the Mac application binary at `/Applications/RiboTran.app/Contents/MacOS/ribotran`.";
const LOCATION: &str = "The executable on this computer is given as a JSON path.\n\n```json\n";

pub fn handoff(listener: Option<(u16, bool)>) -> Result<String, String> {
    let command = mcp::cli_command(&mcp::executable_path()?);
    let http = match listener {
        Some((port, protected)) => {
            let access = if protected {
                "用本机环境变量 RIBOTRAN_TOKEN 做 Bearer 认证，避免输出令牌。"
            } else {
                ""
            };
            format!(
                "如需 HTTP，先确认 http://127.0.0.1:{port}/ 返回 RiboTran，再读取 http://127.0.0.1:{port}/skill.md。{access}\n"
            )
        }
        None => String::new(),
    };
    Ok(format!(
        "请用这台电脑上的 RiboTran 完成我的任务。可以直接调用已连接的 ribotran_* 工具，或运行下面的命令查看接入方法。\n\n{command} skill\n\n\
         {http}仅在本机处理，保留原文件。支持本机模式的命令加 --local-only，工具请求使用 \"local_only\": true。按用途跟随 RiboTran 的默认服务，省略 service 和 translate_service。设置变更后重新查询服务清单，遵守桌面端的「仅限本机处理」和当前连接权限。外发或写入生词本前，先说明内容和去向，等我确认。若我只发了这条说明，请用离线词典 ecdict 查 apple，告诉我查到的释义。"
    ))
}

pub fn skill() -> Result<String, String> {
    Ok(render(GUIDE, &mcp::executable_path()?))
}

fn render(guide: &str, exe: &str) -> String {
    let literal = serde_json::json!(exe);
    guide.replacen(FALLBACK, &format!("{LOCATION}{literal}\n```"), 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    Codex,
    Claude,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Available,
    Installed,
    Moved,
    Conflict,
    Unavailable,
}

impl Client {
    pub const ALL: [Self; 2] = [Self::Codex, Self::Claude];

    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
        }
    }

    fn directory(self) -> &'static str {
        match self {
            Self::Codex => ".agents",
            Self::Claude => ".claude",
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::Codex => "~/.agents/skills/ribotran/SKILL.md",
            Self::Claude => "~/.claude/skills/ribotran/SKILL.md",
        }
    }

    pub fn status(self) -> Status {
        self.installation()
            .and_then(|skill| skill.status())
            .unwrap_or(Status::Unavailable)
    }

    fn installation(self) -> io::Result<Installation> {
        let home = dirs::home_dir()
            .filter(|dir| dir.is_absolute())
            .ok_or_else(|| io::Error::other("找不到个人目录"))?;
        let exe = mcp::executable_path().map_err(io::Error::other)?;
        Ok(Installation::new(self, &home, &exe))
    }

    pub fn apply(self, observed: Status) -> Result<(), String> {
        self.installation()
            .and_then(|skill| skill.apply(observed))
            .map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => {
                    "技能文件有变化，已保留现有内容。请查看最新状态。".into()
                }
                _ => format!("请检查 {} 的写入权限。", self.path()),
            })
    }
}

struct Installation {
    base: PathBuf,
    file: PathBuf,
    contents: String,
}

impl Installation {
    fn new(client: Client, home: &Path, exe: &str) -> Self {
        let base = home.join(client.directory());
        let file = base.join("skills/ribotran/SKILL.md");
        Self {
            base,
            file,
            contents: render(GUIDE, exe),
        }
    }

    fn status(&self) -> io::Result<Status> {
        // Leave existing symlinks, junctions and other user-managed entries alone.
        for path in [
            &self.base,
            &self.base.join("skills"),
            self.file.parent().unwrap(),
            &self.file,
        ] {
            let meta = match path.symlink_metadata() {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Status::Available),
                Err(e) => return Err(e),
            };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Ok(Status::Conflict);
                }
            }
            if path == self.file {
                if !meta.is_file() || meta.len() > 128 * 1024 {
                    return Ok(Status::Conflict);
                }
            } else if !meta.is_dir() {
                return Ok(Status::Conflict);
            }
        }
        let bytes = fs::read(&self.file)?;
        if bytes == self.contents.as_bytes() {
            return Ok(Status::Installed);
        }
        // A matching header, name or path alone never authorizes replacement.
        if let Ok(other) = std::str::from_utf8(&bytes)
            && let Some((_, rest)) = other.split_once(LOCATION)
            && let Some(line) = rest.lines().next()
            && let Ok(previous) = serde_json::from_str::<String>(line)
            && !previous.contains(['\r', '\n'])
            && (render(GUIDE, &previous) == other
                || (Path::new(&previous).is_absolute()
                    && render(PREVIOUS_GUIDE, &previous) == other))
        {
            return Ok(Status::Moved);
        }
        Ok(Status::Conflict)
    }

    fn apply(&self, observed: Status) -> io::Result<()> {
        let conflict = || io::Error::from(io::ErrorKind::AlreadyExists);
        if self.status()? != observed {
            return Err(conflict());
        }
        let parent = self.file.parent().unwrap();
        match observed {
            Status::Available | Status::Moved => {
                fs::create_dir_all(parent)?;
                let mut temp = tempfile::NamedTempFile::new_in(parent)?;
                temp.write_all(self.contents.as_bytes())?;
                temp.flush()?;
                if observed == Status::Available {
                    temp.persist_noclobber(&self.file)?;
                } else {
                    if self.status()? != Status::Moved {
                        return Err(conflict());
                    }
                    temp.persist(&self.file)?;
                }
            }
            Status::Installed => {
                fs::remove_file(&self.file)?;
                // A directory with any other file belongs to the user.
                let _ = fs::remove_dir(parent);
            }
            Status::Conflict | Status::Unavailable => return Err(conflict()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_advertises_only_a_running_listener_and_never_needs_a_token_value() {
        let offline = handoff(None).unwrap();
        let command = mcp::cli_command(&mcp::executable_path().unwrap());
        assert!(offline.contains(&format!("\n{command} skill\n")));
        assert!(offline.contains("apple"));
        assert!(offline.contains("省略 service 和 translate_service"));
        assert!(offline.contains("--local-only"));
        assert!(offline.contains(r#""local_only": true"#));
        assert!(offline.contains("仅限本机处理"));
        assert!(offline.contains("外发或写入生词本前"));
        assert!(offline.contains("等我确认"));
        assert!(!offline.contains("http://"));
        let open = handoff(Some((50137, false))).unwrap();
        assert!(open.contains("http://127.0.0.1:50137/skill.md"));
        assert!(!open.contains("RIBOTRAN_TOKEN"));
        let protected = handoff(Some((50138, true))).unwrap();
        assert!(protected.contains("http://127.0.0.1:50138/skill.md"));
        assert!(protected.contains("RIBOTRAN_TOKEN"));
    }

    #[test]
    fn generated_guide_checks_effective_permissions_and_keeps_reply_context_local() {
        let guide = skill().unwrap();
        for instruction in [
            "仅限本机处理",
            "services --local-only --check",
            "tools/list",
            "ribotran_services",
            "requires_remote",
            "can_collect",
            "lookup --local-only --service ecdict apple",
            "personal terms first",
            r#"reply --source "Does Friday at noon work for you?" --to en --local-only accept"#,
        ] {
            assert!(guide.contains(instruction), "missing {instruction}");
        }
        assert!(!guide.contains("--allow-remote"));
        assert!(!guide.contains("--allow-collection"));
    }

    #[test]
    fn installed_skills_use_the_local_binary_and_keep_other_files() {
        let home = tempfile::tempdir().unwrap();
        for client in Client::ALL {
            let exe = r#"/路径/Li's "Test" directory/RiboTran"#;
            let skill = Installation::new(client, home.path(), exe);
            assert_eq!(skill.file, home.path().join(&client.path()[2..]));
            assert_eq!(skill.status().unwrap(), Status::Available);
            skill.apply(Status::Available).unwrap();
            let data = fs::read_to_string(&skill.file).unwrap();
            assert!(data.starts_with("---\nname: ribotran\n"));
            let path = data.split_once(LOCATION).unwrap().1.lines().next().unwrap();
            assert_eq!(serde_json::from_str::<String>(path).unwrap(), exe);
            assert_eq!(skill.status().unwrap(), Status::Installed);
            assert!(skill.apply(Status::Available).is_err());
            let moved = Installation::new(client, home.path(), "/new/app");
            assert_eq!(moved.status().unwrap(), Status::Moved);
            moved.apply(Status::Moved).unwrap();
            assert_eq!(moved.status().unwrap(), Status::Installed);
            let other = moved.file.with_file_name("notes.md");
            fs::write(&other, "personal notes").unwrap();
            moved.apply(Status::Installed).unwrap();
            assert_eq!(moved.status().unwrap(), Status::Available);
            assert_eq!(fs::read_to_string(other).unwrap(), "personal notes");
        }
    }

    #[test]
    fn only_an_exact_previous_guide_can_be_explicitly_updated() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join("旧应用/Li's RiboTran/ribotran");
        let new = home.path().join("Applications/RiboTran/ribotran");
        let old = old.to_str().unwrap();
        let original = render(PREVIOUS_GUIDE, old);
        for (client, exe) in [
            (Client::Codex, old),
            (Client::Claude, new.to_str().unwrap()),
        ] {
            let skill = Installation::new(client, home.path(), exe);
            fs::create_dir_all(skill.file.parent().unwrap()).unwrap();
            fs::write(&skill.file, &original).unwrap();
            assert_eq!(skill.status().unwrap(), Status::Moved);
            assert_eq!(fs::read_to_string(&skill.file).unwrap(), original);
            assert!(skill.apply(Status::Installed).is_err());
            for edited in [
                original.replacen("apple", "orange", 1),
                format!("{original}\n"),
                render(PREVIOUS_GUIDE, "relative/ribotran"),
                render(PREVIOUS_GUIDE, &format!("{old}\nother command")),
                PREVIOUS_GUIDE.to_string(),
            ] {
                fs::write(&skill.file, &edited).unwrap();
                assert_eq!(skill.status().unwrap(), Status::Conflict);
                assert!(skill.apply(Status::Moved).is_err());
                assert_eq!(fs::read_to_string(&skill.file).unwrap(), edited);
            }
            fs::write(&skill.file, &original).unwrap();
            skill.apply(Status::Moved).unwrap();
            assert_eq!(skill.status().unwrap(), Status::Installed);
            assert_eq!(fs::read_to_string(&skill.file).unwrap(), render(GUIDE, exe));
        }
    }

    #[test]
    fn edited_skill_and_stale_controls_are_protected() {
        let home = tempfile::tempdir().unwrap();
        let skill = Installation::new(Client::Codex, home.path(), "/app");
        skill.apply(Status::Available).unwrap();
        let edited = format!("{}User preference", skill.contents);
        fs::write(&skill.file, &edited).unwrap();
        assert_eq!(skill.status().unwrap(), Status::Conflict);
        for action in [
            Status::Installed,
            Status::Available,
            Status::Moved,
            Status::Conflict,
        ] {
            assert!(skill.apply(action).is_err());
        }
        assert_eq!(fs::read_to_string(&skill.file).unwrap(), edited);
    }

    #[test]
    #[cfg(unix)]
    fn linked_directories_and_files_are_left_to_the_user() {
        let home = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let skill = Installation::new(Client::Claude, home.path(), "/app");
        std::os::unix::fs::symlink(other.path(), &skill.base).unwrap();
        assert!(skill.apply(Status::Available).is_err());
        assert!(other.path().read_dir().unwrap().next().is_none());
        fs::remove_file(&skill.base).unwrap();
        fs::create_dir_all(skill.file.parent().unwrap()).unwrap();
        let target = other.path().join("guide");
        fs::write(&target, &skill.contents).unwrap();
        std::os::unix::fs::symlink(&target, &skill.file).unwrap();
        assert_eq!(skill.status().unwrap(), Status::Conflict);
        assert!(skill.apply(Status::Installed).is_err());
        assert!(target.is_file());
    }
}
