//! Keychain storage for the model key and each service's secrets.

use std::collections::BTreeMap;

use crate::config::{MODEL_SERVICE, ModelAuthentication, ModelConfig, Settings};
use crate::service::{self, ServiceKind};

const SERVICE: &str = "com.ribotran.RiboTran";
const ACCOUNT: &str = "api-key";
const SERVER_TOKEN_ACCOUNT: &str = "server-token";

/// Never keep or display backend error payloads. Some keyring errors contain
/// raw credential bytes. The numeric OSStatus is enough for local diagnosis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeychainError {
    #[error("系统凭据存储暂时不可用")]
    Unavailable,
    #[error("系统拒绝了密钥访问")]
    Denied,
    #[error("已保存的凭据格式异常")]
    Invalid,
    #[cfg(target_os = "macos")]
    #[error("钥匙串操作失败（{0}）")]
    Mac(i32),
}

impl From<keyring::Error> for KeychainError {
    fn from(error: keyring::Error) -> Self {
        match error {
            keyring::Error::BadEncoding(_) | keyring::Error::BadDataFormat(_, _) => Self::Invalid,
            keyring::Error::PlatformFailure(source) | keyring::Error::NoStorageAccess(source) => {
                #[cfg(target_os = "macos")]
                if let Some(native) = source.downcast_ref::<security_framework::base::Error>() {
                    return Self::Mac(native.code());
                }
                drop(source);
                Self::Denied
            }
            _ => Self::Unavailable,
        }
    }
}

impl KeychainError {
    #[cfg(target_os = "macos")]
    pub fn can_open_keychain(self) -> bool {
        !matches!(self, Self::Mac(-128 | -34018))
    }

    pub fn recovery(self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Self::Mac(-128) => "已取消授权。点「重试」可再次请求访问。",
            #[cfg(target_os = "macos")]
            Self::Mac(-25293 | -2147416032) => {
                "请解锁「登录」钥匙串后重试。若已解锁，可锁定后重新解锁。"
            }
            #[cfg(target_os = "macos")]
            Self::Mac(-25308 | -25315) => "请解锁 Mac，回到 RiboTran 点「重试」并确认系统授权。",
            #[cfg(target_os = "macos")]
            Self::Mac(-34018) => "当前版本缺少钥匙串权限，请检查应用签名与授权。",
            Self::Invalid => "请核对系统中保存的凭据。",
            #[cfg(target_os = "macos")]
            _ => "请检查「钥匙串访问」中的登录钥匙串，然后重试。",
            #[cfg(not(target_os = "macos"))]
            _ => "请检查系统凭据管理器的访问权限，然后重试。",
        }
    }

    pub fn guidance(self) -> String {
        format!("{self}。{}", self.recovery())
    }
}

pub fn load_api_key() -> Result<Option<String>, KeychainError> {
    load_secret(ACCOUNT)
}

/// A request with authentication disabled can run even with a locked keychain.
pub fn load_model_key(model: &ModelConfig) -> Result<Option<String>, KeychainError> {
    if model.resolved_auth() == ModelAuthentication::None {
        return Ok(None);
    }
    load_api_key()
}

pub fn save_api_key(value: &str) -> Result<(), KeychainError> {
    save_secret(ACCOUNT, value)
}

pub fn delete_api_key() -> Result<(), KeychainError> {
    delete_secret(ACCOUNT)
}

pub fn load_server_token() -> Result<Option<String>, KeychainError> {
    load_secret(SERVER_TOKEN_ACCOUNT)
}

pub fn save_server_token(value: &str) -> Result<(), KeychainError> {
    save_secret(SERVER_TOKEN_ACCOUNT, value)
}

pub fn delete_server_token() -> Result<(), KeychainError> {
    delete_secret(SERVER_TOKEN_ACCOUNT)
}

/// Generate a random bearer token (`rt_` followed by 48 lowercase hex characters).
pub fn generate_server_token() -> String {
    format!(
        "rt_{}{}",
        uuid::Uuid::new_v4().simple(),
        &uuid::Uuid::new_v4().simple().to_string()[..16]
    )
}

fn entry_for(account: &str) -> Result<keyring::Entry, KeychainError> {
    keyring::Entry::new(SERVICE, account).map_err(KeychainError::from)
}

/// The keychain account a service field uses. Secrets stay out of the configuration file.
///
/// The kind is part of the account: 腾讯翻译 and 腾讯 OCR share the id `tencent` and the
/// field names `secret_id`/`secret_key`, so without it one service's credentials would
/// overwrite the other's.
pub fn service_account(kind: ServiceKind, service: &str, field: &str) -> String {
    format!("service:{}:{service}:{field}", kind.key())
}

/// Accounts written before the kind was part of the name. Read as a fallback so existing
/// configurations keep working; new saves always use [`service_account`].
fn legacy_account(service: &str, field: &str) -> String {
    format!("service:{service}:{field}")
}

pub fn load_service_secret(
    kind: ServiceKind,
    service: &str,
    field: &str,
) -> Result<Option<String>, KeychainError> {
    match load_secret(&service_account(kind, service, field))? {
        Some(value) => Ok(Some(value)),
        None => load_secret(&legacy_account(service, field)),
    }
}

pub fn save_service_secret(
    kind: ServiceKind,
    service: &str,
    field: &str,
    value: &str,
) -> Result<(), KeychainError> {
    save_secret(&service_account(kind, service, field), value)
}

pub fn delete_service_secret(
    kind: ServiceKind,
    service: &str,
    field: &str,
) -> Result<(), KeychainError> {
    delete_secret(&service_account(kind, service, field))?;
    // Otherwise the fallback above would bring the value back on the next load.
    delete_secret(&legacy_account(service, field))
}

pub fn load_secret(account: &str) -> Result<Option<String>, KeychainError> {
    match entry_for(account)?.get_password() {
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn save_secret(account: &str, value: &str) -> Result<(), KeychainError> {
    if value.is_empty() {
        return delete_secret(account);
    }
    entry_for(account)?
        .set_password(value)
        .map_err(KeychainError::from)
}

pub fn delete_secret(account: &str) -> Result<(), KeychainError> {
    match entry_for(account)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Credentials edited in one settings form. An empty entry deletes that exact
/// account. The pending values and their backups only live in memory.
#[derive(Default)]
pub struct SecretChanges(BTreeMap<String, String>);

impl SecretChanges {
    pub fn set_model_key(&mut self, value: &str) {
        self.0.insert(ACCOUNT.to_owned(), value.to_owned());
    }

    pub fn set_server_token(&mut self, value: &str) {
        self.0
            .insert(SERVER_TOKEN_ACCOUNT.to_owned(), value.to_owned());
    }

    pub fn remove_server_token(&mut self) {
        self.0
            .insert(SERVER_TOKEN_ACCOUNT.to_owned(), String::new());
    }

    pub fn set_service_field(
        &mut self,
        kind: ServiceKind,
        service: &str,
        field: &str,
        value: String,
    ) {
        self.0.insert(service_account(kind, service, field), value);
    }

    pub fn remove_service_field(&mut self, kind: ServiceKind, service: &str, field: &str) {
        self.set_service_field(kind, service, field, String::new());
        self.0.insert(legacy_account(service, field), String::new());
    }

    /// Publish the settings only after all keychain writes succeed. A failed
    /// write or config rename rolls back accounts still holding our changes.
    pub fn save_change(
        self,
        store: &crate::Store,
        current: &Settings,
        next: &Settings,
    ) -> anyhow::Result<()> {
        let edit = store.lock_current(current)?;
        self.apply(load_secret, save_secret, || edit.commit(current, next))
    }

    fn apply(
        self,
        mut read: impl FnMut(&str) -> Result<Option<String>, KeychainError>,
        mut write: impl FnMut(&str, &str) -> Result<(), KeychainError>,
        persist: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let mut backups = Vec::new();
        let result = (|| {
            for (account, value) in self.0 {
                // Read the actual account, including the distinction between a
                // missing per-kind key and a value inherited from a legacy key.
                let old = read(&account)?.unwrap_or_default();
                if old != value {
                    write(&account, &value)?;
                    backups.push((account, old, value));
                }
            }
            persist()
        })();
        if let Err(error) = result {
            let mut restored = true;
            for (account, old, written) in backups.into_iter().rev() {
                // A different editor may have replaced this key meanwhile.
                // Leave a newer or unreadable value untouched.
                let Ok(current) = read(&account) else {
                    restored = false;
                    continue;
                };
                let current = current.as_deref().unwrap_or_default();
                if current == old {
                    continue;
                }
                if current != written || write(&account, &old).is_err() {
                    restored = false;
                }
            }
            if !restored {
                return Err(error.context("保存失败，部分密钥未能恢复。请核对服务地址和密钥。"));
            }
            return Err(error);
        }
        Ok(())
    }
}

pub type ServiceSecrets = BTreeMap<(ServiceKind, String, String), String>;

pub type ServiceErrors = BTreeMap<(ServiceKind, String), KeychainError>;

/// A headless request should only access credentials for its chosen service.
/// On refusal stop before a request can run without the configured credentials.
pub fn secrets_for(kind: ServiceKind, id: &str) -> Result<ServiceSecrets, KeychainError> {
    let mut secrets = ServiceSecrets::new();
    if let Some(definition) = service::definition(kind, id) {
        for field in definition.fields.iter().filter(|field| field.secret) {
            if let Some(value) = load_service_secret(kind, id, field.key)? {
                secrets.insert((kind, id.into(), field.key.into()), value);
            }
        }
    }
    Ok(secrets)
}

/// Track failed reads separately. A missing entry is a normal first-use
/// condition, and a denied OCR key should never be reported on a model row.
pub fn read_service_secrets(settings: &Settings) -> (ServiceSecrets, ServiceErrors) {
    collect_secrets(settings, None, load_service_secret)
}

/// Refresh only failed providers. Successful accounts can remain in use
/// while the system is waiting for the user to grant access to another one.
pub fn retry_service_secrets(
    settings: &Settings,
    failed: &ServiceErrors,
) -> (ServiceSecrets, ServiceErrors) {
    collect_secrets(settings, Some(failed), load_service_secret)
}

/// A stopped credential reader is a failed read for each requested field.
pub fn unavailable_service_secrets(settings: &Settings) -> (ServiceSecrets, ServiceErrors) {
    collect_secrets(settings, None, |_, _, _| Err(KeychainError::Unavailable))
}

/// Check the same fields used by the reader before scheduling work. With
/// no credential reads, the listener can start with its final snapshot.
pub fn needs_credential_read(settings: &Settings) -> bool {
    settings.server_auth_required
        || settings.model.resolved_auth() != ModelAuthentication::None
        || service_secret_fields(settings).next().is_some()
}

fn service_secret_fields(
    settings: &Settings,
) -> impl Iterator<Item = (ServiceKind, &str, &'static str)> {
    [
        (ServiceKind::Translate, &settings.translate_service),
        (ServiceKind::Recognize, &settings.recognize_service),
        (ServiceKind::Tts, &settings.tts_service),
        (ServiceKind::Collection, &settings.collection_service),
    ]
    .into_iter()
    .flat_map(move |(kind, selected)| {
        // Settings::normalized already deduplicates entries within each kind.
        let ids = settings
            .services
            .iter()
            .filter(move |entry| entry.kind == kind && entry.id != *selected)
            .map(|entry| entry.id.as_str())
            .chain(std::iter::once(selected.as_str()));
        ids.filter(|id| *id != MODEL_SERVICE).flat_map(move |id| {
            service::definition(kind, id)
                .into_iter()
                .flat_map(|definition| definition.fields)
                .filter(|field| field.secret)
                .map(move |field| (kind, id, field.key))
        })
    })
}

fn collect_secrets(
    settings: &Settings,
    retry: Option<&ServiceErrors>,
    mut read: impl FnMut(ServiceKind, &str, &str) -> Result<Option<String>, KeychainError>,
) -> (ServiceSecrets, ServiceErrors) {
    let mut secrets = ServiceSecrets::new();
    let mut errors = ServiceErrors::new();
    for (kind, id, field) in service_secret_fields(settings) {
        if retry.is_some_and(|failed| !failed.contains_key(&(kind, id.to_owned()))) {
            continue;
        }
        match read(kind, id, field) {
            Ok(Some(value)) if !value.is_empty() => {
                secrets.insert((kind, id.to_string(), field.to_string()), value);
            }
            Ok(_) => {}
            Err(error) => {
                errors.entry((kind, id.into())).or_insert(error);
            }
        }
    }
    (secrets, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_messages_never_format_the_secret_or_the_backend_payload() {
        let secret = "fixture-sensitive-value";
        for error in [
            keyring::Error::BadEncoding(secret.as_bytes().to_owned()),
            keyring::Error::PlatformFailure(Box::new(std::io::Error::other(secret))),
        ] {
            let issue = KeychainError::from(error);
            assert!(!format!("{issue:?} {}", issue.guidance()).contains(secret));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_keychain_status_survives_the_keyring_error_wrapper() {
        let source = security_framework::base::Error::from_code(-25293);
        let issue = KeychainError::from(keyring::Error::NoStorageAccess(Box::new(source)));
        assert_eq!(issue, KeychainError::Mac(-25293));
        assert!(issue.guidance().contains("登录"));
        assert!(KeychainError::Mac(-128).recovery().contains("取消"));
    }

    #[test]
    fn startup_tracks_selected_services_optional_accounts_and_tokens() {
        let mut settings = Settings {
            model: ModelConfig {
                auth: Some(ModelAuthentication::None),
                ..Default::default()
            },
            translate_service: "google".into(),
            collection_service: "anki".into(),
            services: vec![service::ServiceEntry::new(ServiceKind::Translate, "qwen3")],
            ..Settings::default()
        };
        assert!(!needs_credential_read(&settings));
        let _ = collect_secrets(&settings, None, |_, _, _| {
            panic!("unexpected credential read")
        });
        settings.server_auth_required = true;
        assert!(needs_credential_read(&settings));
        settings.server_auth_required = false;
        settings.model.auth = Some(ModelAuthentication::Bearer);
        assert!(needs_credential_read(&settings));
        settings.model.auth = Some(ModelAuthentication::None);
        settings.services.push(service::ServiceEntry::new(
            ServiceKind::Recognize,
            "tencent",
        ));
        assert!(needs_credential_read(&settings));
        settings.services.clear();
        settings.collection_service = "eudic".into();
        assert!(needs_credential_read(&settings));
    }

    #[test]
    fn retry_skips_healthy_accounts_even_if_provider_ids_match() {
        let settings = Settings {
            translate_service: "tencent".into(),
            recognize_service: "tencent".into(),
            ..Default::default()
        };
        let failed = ServiceErrors::from([(
            (ServiceKind::Recognize, "tencent".to_owned()),
            KeychainError::Denied,
        )]);
        let (keys, errors) = collect_secrets(&settings, Some(&failed), |kind, id, _| {
            assert_eq!((kind, id), (ServiceKind::Recognize, "tencent"));
            Ok(Some("fixture".to_owned()))
        });
        assert_eq!(keys.len(), 2);
        assert!(errors.is_empty());
    }

    #[test]
    fn a_missing_service_field_is_distinct_from_refused_access() {
        let settings = Settings {
            translate_service: "tencent".into(),
            services: vec![service::ServiceEntry {
                kind: ServiceKind::Translate,
                id: "tencent".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut calls = 0;
        let (empty, errors) = collect_secrets(&settings, None, |_, _, _| {
            calls += 1;
            Ok(None)
        });
        assert!(errors.is_empty() && empty.is_empty());
        assert_eq!(calls, 2, "the active service should be read only once");
        let (partial, errors) = collect_secrets(&settings, None, |_, _, field| {
            if field == "secret_id" {
                Ok(Some("example".into()))
            } else {
                Err(KeychainError::Denied)
            }
        });
        assert_eq!(
            errors.get(&(ServiceKind::Translate, "tencent".into())),
            Some(&KeychainError::Denied)
        );
        assert_eq!(partial.len(), 1);
    }

    fn account_reads<const N: usize>(
        values: [Option<&str>; N],
    ) -> impl FnMut(&str) -> Result<Option<String>, KeychainError> {
        let mut values = values.into_iter();
        move |_| {
            Ok(values
                .next()
                .expect("unexpected account read")
                .map(str::to_owned))
        }
    }

    #[test]
    fn failed_config_save_restores_the_model_key_including_an_empty_account() {
        for previous in [None, Some("old")] {
            let mut edits = SecretChanges::default();
            edits.set_model_key("new");
            let mut writes = Vec::new();
            let result = edits.apply(
                account_reads([previous, Some("new")]),
                |account, value| {
                    assert_eq!(account, ACCOUNT);
                    writes.push(value.to_owned());
                    Ok(())
                },
                || anyhow::bail!("config write failed"),
            );
            assert!(result.is_err());
            assert_eq!(writes, ["new", previous.unwrap_or_default()]);
        }
    }

    #[test]
    fn rollback_preserves_a_changed_or_unreadable_key_and_restores_other_accounts() {
        for latest in [
            Ok(Some("changed elsewhere".to_owned())),
            Ok(None),
            Err(KeychainError::Denied),
        ] {
            let mut edits = SecretChanges::default();
            edits.set_model_key("draft");
            edits.set_server_token("new token");
            let mut reads = [
                Ok(None),
                Ok(Some("old token".into())),
                latest,
                Ok(Some("draft".into())),
            ]
            .into_iter();
            let mut writes = Vec::new();
            let error = edits
                .apply(
                    |_| reads.next().unwrap(),
                    |account, value| {
                        writes.push((account.to_owned(), value.to_owned()));
                        Ok(())
                    },
                    || anyhow::bail!("configuration changed"),
                )
                .unwrap_err();
            assert!(error.to_string().contains("密钥未能恢复"));
            assert_eq!(
                writes,
                [
                    (ACCOUNT.to_owned(), "draft".to_owned()),
                    (SERVER_TOKEN_ACCOUNT.to_owned(), "new token".to_owned()),
                    (ACCOUNT.to_owned(), String::new()),
                ]
            );
        }
    }

    #[test]
    fn rollback_of_a_deletion_keeps_a_newly_created_token() {
        let mut edits = SecretChanges::default();
        edits.remove_server_token();
        let mut writes = Vec::new();
        let error = edits
            .apply(
                account_reads([Some("old"), Some("new")]),
                |_, value| {
                    writes.push(value.to_owned());
                    Ok(())
                },
                || anyhow::bail!("configuration changed"),
            )
            .unwrap_err();
        assert!(error.to_string().contains("密钥未能恢复"));
        assert_eq!(writes, [""]);
    }

    #[test]
    fn a_rejected_service_field_reverts_earlier_writes_without_publishing() {
        let mut edits = SecretChanges::default();
        for field in ["first", "second"] {
            edits.set_service_field(ServiceKind::Translate, "sample", field, "draft".into());
        }
        let mut writes = Vec::new();
        let result = edits.apply(
            account_reads([Some("saved"), Some("saved"), Some("draft")]),
            |account, value| {
                if account.ends_with(":second") {
                    return Err(KeychainError::Denied);
                }
                writes.push(value.to_owned());
                Ok(())
            },
            || panic!("config must stay unchanged"),
        );
        assert!(result.is_err());
        assert_eq!(writes, ["draft", "saved"]);
    }

    #[test]
    fn failed_removal_restores_only_the_original_legacy_account() {
        let mut edits = SecretChanges::default();
        edits.remove_service_field(ServiceKind::Recognize, "sample", "token");
        let legacy = legacy_account("sample", "token");
        let mut writes = Vec::new();
        let mut legacy_values = account_reads([Some("prior"), None]);
        let result = edits.apply(
            |account| {
                if account == legacy {
                    legacy_values(account)
                } else {
                    Ok(None)
                }
            },
            |account, value| {
                assert_eq!(account, legacy);
                writes.push(value.to_owned());
                Ok(())
            },
            || anyhow::bail!("cannot remove service"),
        );
        assert!(result.is_err());
        assert_eq!(writes, ["", "prior"]);
    }

    #[test]
    fn successful_save_keeps_the_new_key_and_reports_failed_restoration() {
        for success in [true, false] {
            let mut edits = SecretChanges::default();
            edits.set_model_key("replacement");
            let result = edits.apply(
                account_reads([None, Some("replacement")]),
                |_, value| {
                    if value.is_empty() {
                        return Err(KeychainError::Denied);
                    }
                    Ok(())
                },
                || {
                    anyhow::ensure!(success, "config write failed");
                    Ok(())
                },
            );
            if success {
                assert!(result.is_ok());
            } else {
                assert!(result.unwrap_err().to_string().contains("密钥未能恢复"));
            }
        }
    }

    #[test]
    fn unauthenticated_requests_ignore_saved_keys() {
        let model = ModelConfig {
            auth: Some(ModelAuthentication::None),
            ..Default::default()
        };
        assert_eq!(load_model_key(&model).unwrap(), None);
        assert_eq!(model.fingerprint("unused"), model.fingerprint(""));
    }

    #[test]
    fn updates_keep_the_same_keychain_namespace_and_accounts() {
        assert_eq!(SERVICE, "com.ribotran.RiboTran");
        assert_eq!(ACCOUNT, "api-key");
        assert_eq!(SERVER_TOKEN_ACCOUNT, "server-token");
        assert_eq!(
            legacy_account("deepl", "auth_key"),
            "service:deepl:auth_key"
        );
        assert_eq!(
            service_account(ServiceKind::Translate, "deepl", "auth_key"),
            "service:translate:deepl:auth_key"
        );
    }

    #[test]
    fn denied_access_cannot_replace_or_erase_an_unread_account() {
        for new_value in ["replacement", ""] {
            let mut changes = SecretChanges::default();
            changes.set_model_key(new_value);
            let result = changes.apply(
                |_| Err(KeychainError::Denied),
                |_, _| panic!("unread credential was modified"),
                || panic!("settings changed during a denied read"),
            );
            assert!(result.is_err());
        }
    }

    #[test]
    fn the_same_service_id_keeps_its_credentials_apart_per_kind() {
        assert_ne!(
            service_account(ServiceKind::Translate, "tencent", "secret_id"),
            service_account(ServiceKind::Recognize, "tencent", "secret_id"),
        );
        assert_eq!(
            service_account(ServiceKind::Recognize, "tencent", "secret_id"),
            "service:recognize:tencent:secret_id"
        );
    }

    #[test]
    fn generated_server_tokens_have_expected_prefix_entropy_and_uniqueness() {
        let first = generate_server_token();
        let second = generate_server_token();
        assert_ne!(first, second);
        let hex = first.strip_prefix("rt_").expect("rt_ prefix");
        assert_eq!(hex.len(), 48);
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
    }
}
