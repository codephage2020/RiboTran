//! Reading and writing the configuration file.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::config::Settings;

#[derive(Clone, Debug)]
pub struct Store {
    path: PathBuf,
}

/// Held across preference and credential updates, including rollback.
/// The empty lock file survives atomic replacement of the JSON file.
#[must_use]
pub struct SettingsEdit {
    target: Store,
    _lock: fs::File,
}

impl SettingsEdit {
    pub(crate) fn commit(&self, current: &Settings, next: &Settings) -> anyhow::Result<()> {
        // An external editor need not participate in RiboTran's lock.
        self.target.check_current(current)?;
        self.target.persist(next)
    }
}

impl Store {
    pub fn default_path() -> PathBuf {
        let root = std::env::var_os("RIBOTRAN_CONFIG_DIR")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")));
        root.join("RiboTran").join("config.json")
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn new() -> Self {
        Self::at(Self::default_path())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    pub fn load(&self) -> anyhow::Result<Settings> {
        match fs::read_to_string(&self.path) {
            Ok(text) => {
                // A Windows editor may write a UTF-8 signature at byte zero.
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                let settings: Settings = serde_json::from_str(text).map_err(|error| {
                    anyhow::anyhow!(
                        "配置文件 {} 无法解析，请检查第 {} 行第 {} 列附近的 JSON 格式和字段类型。",
                        self.path.display(),
                        error.line(),
                        error.column()
                    )
                })?;
                Ok(settings.normalized())
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && is_new_profile(&self.path) =>
            {
                Ok(Settings::default())
            }
            Err(error) => Err(anyhow::anyhow!(
                "无法读取配置文件 {}：{}",
                self.path.display(),
                match error.kind() {
                    kind if kind == std::io::ErrorKind::IsADirectory || self.path.is_dir() => {
                        "路径指向文件夹，请选择 JSON 文件。"
                    }
                    std::io::ErrorKind::PermissionDenied => "请检查读取权限。",
                    std::io::ErrorKind::InvalidData => "请使用 UTF-8 编码。",
                    _ => "请检查文件路径和访问权限。",
                }
            )),
        }
    }

    pub fn save(&self, settings: &Settings) -> anyhow::Result<()> {
        let edit = self.lock()?;
        edit.target.load()?;
        edit.target.persist(settings)
    }

    /// A watcher can still be waiting to deliver another window's change.
    /// Compare the same normalized preferences that the editor opened.
    pub fn save_change(&self, current: &Settings, next: &Settings) -> anyhow::Result<()> {
        self.lock()?.commit(current, next)
    }

    /// Hold this guard through a credential edit so another instance cannot
    /// replace the corresponding configuration between the check and write.
    pub fn lock_current(&self, current: &Settings) -> anyhow::Result<SettingsEdit> {
        let edit = self.lock()?;
        edit.target.check_current(current)?;
        Ok(edit)
    }

    fn lock(&self) -> anyhow::Result<SettingsEdit> {
        let open = || -> std::io::Result<_> {
            let target = if self.path.is_symlink() {
                Store::at(self.path.canonicalize()?)
            } else {
                self.clone()
            };
            fs::create_dir_all(parent_dir(&target.path))?;
            let file = fs::File::options()
                .write(true)
                .create(true)
                .truncate(false)
                .open(target.path.with_added_extension("lock"))?;
            Ok((target, file))
        };
        let (target, file) = open().map_err(save_error)?;
        file.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => {
                anyhow::anyhow!("另一处正在保存设置，请稍后重试。")
            }
            std::fs::TryLockError::Error(error) => save_error(error),
        })?;
        Ok(SettingsEdit {
            target,
            _lock: file,
        })
    }

    fn check_current(&self, current: &Settings) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.load()? == current.clone().normalized(),
            "配置已在其他位置更改。请重新打开设置，核对新配置后再保存。"
        );
        Ok(())
    }

    fn persist(&self, settings: &Settings) -> anyhow::Result<()> {
        let serialized = serde_json::to_string_pretty(settings)?;
        write_atomic(&self.path, format!("{serialized}\n").as_bytes()).map_err(save_error)
    }

    /// Commit a preference to disk before readers or automatic triggers see it.
    pub fn update(
        &self,
        settings: &mut Settings,
        edit: impl FnOnce(&mut Settings),
    ) -> anyhow::Result<()> {
        let mut next = settings.clone();
        edit(&mut next);
        self.save_change(settings, &next)?;
        *settings = next;
        Ok(())
    }

    pub fn reset(&self) -> anyhow::Result<Settings> {
        let settings = Settings::default();
        self.lock()?.target.persist(&settings)?;
        Ok(settings)
    }

    fn check_path(&self) -> PathBuf {
        self.path.with_file_name("check.json")
    }

    pub fn history_path(&self) -> PathBuf {
        self.path.with_file_name("history.json")
    }

    pub fn history_store(&self) -> crate::history::HistoryStore {
        crate::history::HistoryStore::at(self.history_path())
    }

    pub fn load_check_record(&self) -> Option<crate::provider::CheckRecord> {
        let text = fs::read_to_string(self.check_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save_check_record(&self, record: &crate::provider::CheckRecord) -> anyhow::Result<()> {
        let serialized = serde_json::to_string_pretty(record)?;
        Ok(write_atomic(
            &self.check_path(),
            format!("{serialized}\n").as_bytes(),
        )?)
    }
}

// An unavailable linked file or directory can be a temporarily disconnected
// profile. Preserve its policy instead of loading installation defaults.
fn is_new_profile(path: &Path) -> bool {
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(meta) => return !meta.is_symlink() || part.exists(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return false,
        }
    }
    true
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn save_error(error: std::io::Error) -> anyhow::Error {
    let message = match error.kind() {
        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotADirectory => {
            "配置目录被文件占用，请检查保存位置。"
        }
        std::io::ErrorKind::PermissionDenied => "请检查配置目录的写入权限。",
        _ => "请检查配置目录的写入权限和可用空间。",
    };
    anyhow::Error::new(error).context(message)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = parent_dir(path);
    if dir != Path::new(".") {
        fs::create_dir_all(dir)?;
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_profiles_switch_to_the_bundled_ocr_engine() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("config.json"));
        assert_eq!(store.load().unwrap().recognize_service, "rapid");
        assert!(!store.exists());
        for (json, expected) in [
            ("{}", "system"),
            (r#"{"recognize_service":"system"}"#, "system"),
            (r#"{"recognize_service":"qrcode"}"#, "qrcode"),
            (r#"{"recognize_service":"rapid"}"#, "rapid"),
            (r#"{"recognize_service":"baidu"}"#, "baidu"),
        ] {
            fs::write(store.path(), json).unwrap();
            let settings = store.load().unwrap();
            assert_eq!(settings.recognize_service, expected);
            assert_eq!(fs::read_to_string(store.path()).unwrap(), json);
            store.save(&settings).unwrap();
            assert_eq!(store.load().unwrap().recognize_service, expected);
        }
    }

    #[test]
    fn a_windows_bom_preserves_the_saved_processing_policy() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("config.json"));
        let bytes = b"\xef\xbb\xbf{\"local_only\":true,\"recognize_service\":\"qrcode\"}";
        fs::write(store.path(), bytes).unwrap();
        let mut settings = store.load().unwrap();
        assert!(settings.local_only);
        assert_eq!(settings.recognize_service, "qrcode");
        assert_eq!(fs::read(store.path()).unwrap(), bytes);
        store
            .update(&mut settings, |s| s.check_updates = true)
            .unwrap();
        assert_eq!(store.load().unwrap(), settings);
        fs::write(store.path(), "\u{feff}\u{feff}{}").unwrap();
        assert!(store.load().is_err());
    }

    #[test]
    fn stale_edits_preserve_external_privacy_and_engine_choices() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("config.json"));
        let other = Store::at(store.path().to_owned());
        let mut live = store.load().unwrap();
        for engine in ["qrcode", "system"] {
            let mut changed = other.load().unwrap();
            changed.recognize_service = engine.into();
            changed.local_only = true;
            other.save(&changed).unwrap();
            let bytes = fs::read(store.path()).unwrap();
            assert!(store.update(&mut live, |s| s.check_updates = true).is_err());
            assert!(!live.check_updates);
            assert_eq!(fs::read(store.path()).unwrap(), bytes);
            live = store.load().unwrap();
            assert_eq!(live, changed);
        }
        store.update(&mut live, |s| s.check_updates = true).unwrap();
        assert!(live.local_only && live.check_updates);
        assert_eq!(store.load().unwrap(), live);
    }

    #[test]
    fn malformed_profile_survives_normal_saves_until_explicit_reset() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("config.json"));
        let mut live = Settings {
            local_only: true,
            ..Settings::default()
        };
        store.save(&live).unwrap();
        for bytes in [
            br#"{"local_only":true,"secret":"private-value","#.as_slice(),
            br#"{"local_only":true,"recognize_service":null}"#,
            b"\xff",
        ] {
            fs::write(store.path(), bytes).unwrap();
            let error = store.load().unwrap_err().to_string();
            assert!(error.contains("config.json") && !error.contains("private-value"));
            assert!(store.update(&mut live, |s| s.local_only = false).is_err());
            assert!(live.local_only);
            assert_eq!(fs::read(store.path()).unwrap(), bytes);
        }
        let reset = store.reset().unwrap();
        assert_eq!(store.load().unwrap(), reset);
        store.save(&live).unwrap();
        assert!(store.load().unwrap().local_only);
    }

    #[cfg(unix)]
    #[test]
    fn broken_symlink_is_not_a_new_installation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("config.json"));
        std::os::unix::fs::symlink(dir.path().join("missing.json"), store.path()).unwrap();
        assert!(store.load().is_err());
        assert!(store.save(&Settings::default()).is_err());
        assert!(store.path().is_symlink());
        let target = dir.path().join("missing.json");
        fs::write(&target, r#"{"local_only":true}"#).unwrap();
        let mut current = store.load().unwrap();
        store
            .update(&mut current, |s| s.check_updates = true)
            .unwrap();
        assert!(store.path().is_symlink());
        assert_eq!(Store::at(target).load().unwrap(), current);

        let parent = dir.path().join("linked");
        std::os::unix::fs::symlink(dir.path().join("gone"), &parent).unwrap();
        assert!(Store::at(parent.join("config.json")).load().is_err());
    }

    #[test]
    fn loading_a_directory_suggests_selecting_a_json_file() {
        let dir = tempfile::tempdir().unwrap();
        let error = Store::at(dir.path()).load().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("路径指向文件夹，请选择 JSON 文件。")
        );
    }

    #[test]
    fn unavailable_config_directory_has_a_readable_error() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let store = Store::at(file.path().join("config.json"));
        let error = store.save(&Settings::default()).unwrap_err();
        assert!(error.to_string().contains("配置目录被文件占用"));
        assert!(error.downcast_ref::<std::io::Error>().is_some());
    }

    #[test]
    fn write_failure_keeps_the_previous_live_preferences() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let store = Store::at(file.path().join("config.json"));
        let mut settings = Settings::default();
        let initial = settings.clone();
        let result = store.update(&mut settings, |next| {
            next.clipboard_monitor = !next.clipboard_monitor;
            next.parallel_translation = !next.parallel_translation;
            next.actions.clear();
        });
        assert!(result.is_err());
        assert_eq!(settings, initial);
    }

    #[test]
    fn overlapping_writers_keep_one_consistent_profile() {
        use std::sync::Barrier;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("config.json"));
        let second = Store::at(store.path().to_owned());
        let mut a = store.load().unwrap();
        let mut b = a.clone();
        let hold = store.lock_current(&a).unwrap();
        assert!(second.save(&a).is_err());
        assert!(second.reset().is_err());
        assert!(second.lock_current(&b).is_err());
        assert!(!store.exists());
        drop(hold);
        let barrier = Barrier::new(2);
        let (first, other) = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                barrier.wait();
                store.update(&mut a, |s| {
                    s.local_only = true;
                    s.recognize_service = "qrcode".into();
                })
            });
            barrier.wait();
            let other = second.update(&mut b, |s| s.check_updates = true);
            (worker.join().unwrap(), other)
        });
        assert_ne!(first.is_ok(), other.is_ok());
        let winner = if first.is_ok() { a } else { b };
        assert_eq!(store.load().unwrap(), winner);
        second.save_change(&winner, &winner).unwrap();
    }

    #[test]
    fn round_trips_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("config.json"));
        let mut settings = Settings::default();
        settings.model.model = "test-model".into();
        store.save(&settings).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.model.model, "test-model");
        assert_eq!(loaded.actions.len(), 2);
        // Only the profile and its stable, empty lock file remain.
        assert_eq!(
            fs::metadata(store.path().with_added_extension("lock"))
                .unwrap()
                .len(),
            0
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn bare_relative_filename_resolves_to_current_directory() {
        assert_eq!(parent_dir(Path::new("config.json")), Path::new("."));
        assert_eq!(
            parent_dir(Path::new("/tmp/app/config.json")),
            Path::new("/tmp/app")
        );
    }
}
