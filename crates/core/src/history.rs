//! Local privacy-first translation, lookup, and writing history.
//!
//! Entries stay strictly on this computer in `history.json` beside `config.json`
//! (with `0600` permissions on Unix). Secrets, credentials, and raw images are
//! never recorded.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

pub const MAX_ENTRIES: usize = 500;
const MAX_FIELD_CHARS: usize = 8_192;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    /// Unix timestamp in seconds (UTC).
    pub timestamp: i64,
    /// Operation kind: `"translate"`, `"lookup"`, `"improve"`, `"reply"`, `"rewrite"`, `"explain"`, or a custom action ID.
    pub kind: String,
    pub source: String,
    pub result: String,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub pinned: bool,
}

impl HistoryEntry {
    pub fn new(
        kind: impl Into<String>,
        source: impl Into<String>,
        result: impl Into<String>,
        service: impl Into<String>,
        target: impl Into<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4().simple().to_string(),
            timestamp: OffsetDateTime::now_utc().unix_timestamp(),
            kind: kind.into(),
            source: truncate_chars(&source.into(), MAX_FIELD_CHARS),
            result: truncate_chars(&result.into(), MAX_FIELD_CHARS),
            service: truncate_chars(&service.into(), 128),
            target: truncate_chars(&target.into(), 64),
            pinned: false,
        }
    }

    pub fn matches_query(&self, query: &str) -> bool {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return true;
        }
        self.source.to_lowercase().contains(&needle)
            || self.result.to_lowercase().contains(&needle)
            || self.service.to_lowercase().contains(&needle)
            || self.kind.to_lowercase().contains(&needle)
            || self.target.to_lowercase().contains(&needle)
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    trimmed.chars().take(max_chars).collect()
}

#[derive(Clone, Debug)]
pub struct HistoryStore {
    path: PathBuf,
}

impl HistoryStore {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Vec<HistoryEntry> {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        serde_json::from_str::<Vec<HistoryEntry>>(text).unwrap_or_default()
    }

    pub fn save(&self, entries: &[HistoryEntry]) -> anyhow::Result<()> {
        let serialized = serde_json::to_string_pretty(entries)?;
        write_private_atomic(&self.path, format!("{serialized}\n").as_bytes())?;
        Ok(())
    }

    /// Record a new completed translation/lookup/draft. Empty source or result is ignored.
    /// Identical `(kind, source, result)` updates its timestamp and moves to the top instead
    /// of duplicating. Pinned entries are preserved during capacity pruning.
    pub fn record(
        &self,
        kind: impl Into<String>,
        source: impl Into<String>,
        result: impl Into<String>,
        service: impl Into<String>,
        target: impl Into<String>,
    ) -> anyhow::Result<Option<HistoryEntry>> {
        let kind = kind.into();
        let source = source.into();
        let result = result.into();
        if source.trim().is_empty() || result.trim().is_empty() {
            return Ok(None);
        }
        let mut entry = HistoryEntry::new(kind, source, result, service, target);
        let mut entries = self.load();
        if let Some(pos) = entries.iter().position(|e| {
            e.kind == entry.kind && e.source == entry.source && e.result == entry.result
        }) {
            let existing = entries.remove(pos);
            entry.id = existing.id;
            entry.pinned = existing.pinned;
        }
        entries.insert(0, entry.clone());
        prune(&mut entries, MAX_ENTRIES);
        self.save(&entries)?;
        Ok(Some(entry))
    }

    pub fn query(
        &self,
        search: Option<&str>,
        kind: Option<&str>,
        pinned_only: bool,
        limit: usize,
    ) -> Vec<HistoryEntry> {
        let mut entries = self.load();
        entries.retain(|entry| {
            if pinned_only && !entry.pinned {
                return false;
            }
            if let Some(filter_kind) = kind.map(str::trim).filter(|k| !k.is_empty())
                && !entry.kind.eq_ignore_ascii_case(filter_kind)
            {
                return false;
            }
            search.is_none_or(|q| entry.matches_query(q))
        });
        // Pinned entries sort first, then newest timestamp.
        entries.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.timestamp.cmp(&a.timestamp))
        });
        if limit > 0 && entries.len() > limit {
            entries.truncate(limit);
        }
        entries
    }

    pub fn toggle_pin(&self, id: &str) -> anyhow::Result<Option<bool>> {
        let mut entries = self.load();
        let Some(entry) = entries.iter_mut().find(|e| e.id == id) else {
            return Ok(None);
        };
        entry.pinned = !entry.pinned;
        let pinned = entry.pinned;
        self.save(&entries)?;
        Ok(Some(pinned))
    }

    pub fn remove(&self, id: &str) -> anyhow::Result<bool> {
        let mut entries = self.load();
        let before = entries.len();
        entries.retain(|e| e.id != id);
        if entries.len() == before {
            return Ok(false);
        }
        self.save(&entries)?;
        Ok(true)
    }

    pub fn clear(&self, keep_pinned: bool) -> anyhow::Result<usize> {
        let mut entries = self.load();
        let before = entries.len();
        if keep_pinned {
            entries.retain(|e| e.pinned);
        } else {
            entries.clear();
        }
        let removed = before - entries.len();
        if entries.is_empty() {
            let _ = fs::remove_file(&self.path);
        } else {
            self.save(&entries)?;
        }
        Ok(removed)
    }

    pub fn count(&self) -> usize {
        self.load().len()
    }
}

fn prune(entries: &mut Vec<HistoryEntry>, max: usize) {
    if entries.len() <= max {
        return;
    }
    let mut excess = entries.len() - max;
    // Remove oldest unpinned entries from the tail first.
    let mut idx = entries.len();
    while excess > 0 && idx > 0 {
        idx -= 1;
        if !entries[idx].pinned {
            entries.remove(idx);
            excess -= 1;
        }
    }
    // If even pinned entries exceed the hard cap, trim from the tail.
    if entries.len() > max {
        entries.truncate(max);
    }
}

fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if dir != Path::new(".") {
        fs::create_dir_all(dir)?;
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_deduplicates_searches_pins_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStore::at(dir.path().join("history.json"));

        assert!(store.load().is_empty());
        assert!(
            store
                .record("translate", "   ", "你好", "google", "zh")
                .unwrap()
                .is_none()
        );

        let first = store
            .record("lookup", "code review", "代码审查", "ecdict", "zh_cn")
            .unwrap()
            .unwrap();
        let second = store
            .record("translate", "Good morning", "早上好", "qwen3", "zh_cn")
            .unwrap()
            .unwrap();
        assert_eq!(store.count(), 2);

        // Recording the same entry refreshes and keeps it deduplicated.
        let refreshed = store
            .record("lookup", "code review", "代码审查", "ecdict", "zh_cn")
            .unwrap()
            .unwrap();
        assert_eq!(refreshed.id, first.id);
        assert_eq!(store.count(), 2);

        // Pinning keeps entries first in query and survives keep_pinned clear.
        assert_eq!(store.toggle_pin(&second.id).unwrap(), Some(true));
        let all = store.query(None, None, false, 10);
        assert_eq!(all[0].id, second.id);
        assert!(all[0].pinned);

        let search = store.query(Some("审查"), None, false, 10);
        assert_eq!(search.len(), 1);
        assert_eq!(search[0].source, "code review");

        assert_eq!(store.clear(true).unwrap(), 1);
        assert_eq!(store.count(), 1);
        assert_eq!(store.load()[0].id, second.id);

        assert_eq!(store.clear(false).unwrap(), 1);
        assert_eq!(store.count(), 0);
        assert!(!store.path().exists());
    }

    #[test]
    fn pruning_preserves_pinned_entries_over_oldest_unpinned() {
        let mut entries: Vec<HistoryEntry> = (0..5)
            .map(|i| {
                HistoryEntry::new(
                    "translate",
                    format!("src {i}"),
                    format!("dst {i}"),
                    "m",
                    "zh",
                )
            })
            .collect();
        entries[4].pinned = true;
        prune(&mut entries, 3);
        assert_eq!(entries.len(), 3);
        assert!(entries.iter().any(|e| e.source == "src 4" && e.pinned));
        assert!(!entries.iter().any(|e| e.source == "src 3"));
    }

    #[cfg(unix)]
    #[test]
    fn history_file_is_written_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStore::at(dir.path().join("history.json"));
        store
            .record("translate", "secret", "秘密", "system", "zh_cn")
            .unwrap();
        let mode = fs::metadata(store.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
