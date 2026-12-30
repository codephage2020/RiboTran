//! Reading and writing the configuration file.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::config::Settings;

#[derive(Clone, Debug)]
pub struct Store {
    path: PathBuf,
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
                let settings: Settings = serde_json::from_str(&text).map_err(|error| {
                    anyhow::anyhow!(
                        "配置文件 {} 无法解析，请检查第 {} 行第 {} 列附近的 JSON 格式和字段类型。",
                        self.path.display(),
                        error.line(),
                        error.column()
                    )
                })?;
                Ok(settings.normalized())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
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
        self.write_settings(settings).map_err(|error| {
            let message = match error
                .downcast_ref::<std::io::Error>()
                .map(std::io::Error::kind)
            {
                Some(std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotADirectory) => {
                    "配置目录被文件占用，请检查保存位置。"
                }
                Some(std::io::ErrorKind::PermissionDenied) => "请检查配置目录的写入权限。",
                _ => "请检查配置目录的写入权限和可用空间。",
            };
            error.context(message)
        })
    }

    /// Commit a preference to disk before readers or automatic triggers see it.
    pub fn update(
        &self,
        settings: &mut Settings,
        edit: impl FnOnce(&mut Settings),
    ) -> anyhow::Result<()> {
        let mut next = settings.clone();
        edit(&mut next);
        self.save(&next)?;
        *settings = next;
        Ok(())
    }

    fn write_settings(&self, settings: &Settings) -> anyhow::Result<()> {
        let serialized = serde_json::to_string_pretty(settings)?;
        write_atomic(&self.path, format!("{serialized}\n").as_bytes())
    }

    pub fn reset(&self) -> anyhow::Result<Settings> {
        let settings = Settings::default();
        self.save(&settings)?;
        Ok(settings)
    }

    fn check_path(&self) -> PathBuf {
        self.path.with_file_name("check.json")
    }

    pub fn load_check_record(&self) -> Option<crate::provider::CheckRecord> {
        let text = fs::read_to_string(self.check_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save_check_record(&self, record: &crate::provider::CheckRecord) -> anyhow::Result<()> {
        let serialized = serde_json::to_string_pretty(record)?;
        write_atomic(&self.check_path(), format!("{serialized}\n").as_bytes())
    }
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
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
    fn round_trips_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("config.json"));
        let mut settings = Settings::default();
        settings.model.model = "test-model".into();
        store.save(&settings).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.model.model, "test-model");
        assert_eq!(loaded.actions.len(), 2);
        // Atomic writes leave no stray temporary files behind.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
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
