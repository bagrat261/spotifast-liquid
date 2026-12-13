//! Quota-enforced atomic JSON persistence for `Spicetify.LocalStorage` and
//! extension registry/permission state (`extensions.json`).
//!
//! All disk writes run exclusively on the background `spotifast-ext-host`
//! thread (never on the `egui` UI thread) and exclusively inside Spotifast's
//! own isolated state/config directories.
//!
//! Phase 0.2 security hardening: storage keys are strictly partitioned by
//! `ext_id` (`namespaces[ext_id][key]`), preventing any cross-extension reads,
//! enumerations, overwrites, or deletions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// Error returned when a `LocalStorage` write violates configured byte quotas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageQuotaError(pub String);

impl std::fmt::Display for StorageQuotaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct PersistedStorage {
    /// Phase 0.2 per-extension isolated key-value namespaces.
    #[serde(default)]
    namespaces: BTreeMap<String, BTreeMap<String, String>>,
    /// Legacy Phase 0.1 flat entries (migrated automatically into `namespaces` on load).
    #[serde(default, skip_serializing)]
    entries: BTreeMap<String, String>,
    /// Legacy Phase 0.1 ownership map (migrated automatically on load).
    #[serde(default, skip_serializing)]
    owners: BTreeMap<String, String>,
}

/// Strictly isolated per-extension key-value store backing `Spicetify.LocalStorage`
/// and `window.localStorage`.
#[derive(Clone)]
pub struct LocalStorageService {
    inner: Arc<Mutex<StorageInner>>,
}

struct StorageInner {
    path: PathBuf,
    namespaces: BTreeMap<String, BTreeMap<String, String>>,
    max_per_ext: usize,
    max_total: usize,
}

impl LocalStorageService {
    /// Loads existing storage from `path` (migrating legacy Phase 0.1 flat format if present).
    pub fn open(path: PathBuf, max_per_ext: usize, max_total: usize) -> Self {
        let mut persisted = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedStorage>(&raw).ok())
            .unwrap_or_default();

        // Migrate any Phase 0.1 flat keys into their owner's namespace cleanly.
        if !persisted.entries.is_empty() {
            for (key, value) in std::mem::take(&mut persisted.entries) {
                let owner = persisted
                    .owners
                    .remove(&key)
                    .unwrap_or_else(|| "__legacy__".to_string());
                persisted
                    .namespaces
                    .entry(owner)
                    .or_default()
                    .entry(key)
                    .or_insert(value);
            }
        }

        Self {
            inner: Arc::new(Mutex::new(StorageInner {
                path,
                namespaces: persisted.namespaces,
                max_per_ext,
                max_total,
            })),
        }
    }

    pub fn get(&self, ext_id: &str, key: &str) -> Option<String> {
        let guard = self.inner.lock().ok()?;
        guard.namespaces.get(ext_id)?.get(key).cloned()
    }

    pub fn set(&self, ext_id: &str, key: String, value: String) -> Result<(), StorageQuotaError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| StorageQuotaError("storage lock poisoned".into()))?;

        let existing_key_bytes = guard
            .namespaces
            .get(ext_id)
            .and_then(|ns| ns.get(&key))
            .map(|v| key.len() + v.len())
            .unwrap_or(0);
        let new_key_bytes = key.len() + value.len();

        let total_bytes: usize = guard
            .namespaces
            .values()
            .flat_map(|ns| ns.iter())
            .map(|(k, v)| k.len() + v.len())
            .sum();
        let projected_total = total_bytes - existing_key_bytes + new_key_bytes;
        if projected_total > guard.max_total {
            return Err(StorageQuotaError(format!(
                "LocalStorage global quota exceeded ({projected_total} > {} bytes)",
                guard.max_total
            )));
        }

        let ext_bytes: usize = guard
            .namespaces
            .get(ext_id)
            .map(|ns| ns.iter().map(|(k, v)| k.len() + v.len()).sum())
            .unwrap_or(0);
        let projected_ext = ext_bytes - existing_key_bytes + new_key_bytes;
        if projected_ext > guard.max_per_ext {
            return Err(StorageQuotaError(format!(
                "LocalStorage per-extension quota exceeded for '{ext_id}' ({projected_ext} > {} bytes)",
                guard.max_per_ext
            )));
        }

        guard
            .namespaces
            .entry(ext_id.to_string())
            .or_default()
            .insert(key, value);
        guard.persist_atomic();
        Ok(())
    }

    pub fn remove(&self, ext_id: &str, key: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            let removed = guard
                .namespaces
                .get_mut(ext_id)
                .and_then(|ns| ns.remove(key))
                .is_some();
            if removed {
                guard.persist_atomic();
            }
        }
    }

    pub fn clear_for_extension(&self, ext_id: &str) {
        if let Ok(mut guard) = self.inner.lock()
            && guard.namespaces.remove(ext_id).is_some()
        {
            guard.persist_atomic();
        }
    }

    pub fn keys(&self, ext_id: &str) -> Vec<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.namespaces.get(ext_id).map(|ns| ns.keys().cloned().collect()))
            .unwrap_or_default()
    }

    pub fn bytes_for_extension(&self, ext_id: &str) -> usize {
        self.inner
            .lock()
            .ok()
            .and_then(|g| {
                g.namespaces
                    .get(ext_id)
                    .map(|ns| ns.iter().map(|(k, v)| k.len() + v.len()).sum())
            })
            .unwrap_or(0)
    }

    pub fn len_for_extension(&self, ext_id: &str) -> usize {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.namespaces.get(ext_id).map(BTreeMap::len))
            .unwrap_or(0)
    }
}

impl StorageInner {
    fn persist_atomic(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let payload = PersistedStorage {
            namespaces: self.namespaces.clone(),
            entries: BTreeMap::new(),
            owners: BTreeMap::new(),
        };
        let Ok(bytes) = serde_json::to_vec_pretty(&payload) else {
            return;
        };
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }
}

fn default_true() -> bool {
    true
}

/// Separate configuration file (`<dirs.config>/extensions.json`) storing
/// extension enablement, global kill-switch, safe mode, hot-reload, adaptive
/// suspension, and per-extension permission grants — avoiding any edits to
/// upstream `src/settings.rs`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExtensionRegistryConfig {
    #[serde(default = "default_true")]
    pub global_enabled: bool,
    #[serde(default)]
    pub safe_mode: bool,
    #[serde(default = "default_true")]
    pub auto_suspend_incompatible: bool,
    #[serde(default = "default_true")]
    pub hot_reload: bool,
    #[serde(default)]
    pub disabled_ids: BTreeSet<String>,
    /// Explicitly granted permission strings per `ext_id`.
    #[serde(default)]
    pub granted_permissions: BTreeMap<String, BTreeSet<String>>,
    /// Explicitly denied permission strings per `ext_id`.
    #[serde(default)]
    pub denied_permissions: BTreeMap<String, BTreeSet<String>>,
}

impl Default for ExtensionRegistryConfig {
    fn default() -> Self {
        Self {
            global_enabled: true,
            safe_mode: false,
            auto_suspend_incompatible: true,
            hot_reload: true,
            disabled_ids: BTreeSet::new(),
            granted_permissions: BTreeMap::new(),
            denied_permissions: BTreeMap::new(),
        }
    }
}

impl ExtensionRegistryConfig {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_atomic(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_storage_persists_enforces_quota_and_isolates_extensions() {
        let dir = std::env::temp_dir().join(format!(
            "spotifast-storage-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ext_storage.json");
        let store = LocalStorageService::open(path.clone(), 64, 128);

        assert_eq!(store.get("extA", "k1"), None);
        store.set("extA", "k1".into(), "secretA".into()).unwrap();
        assert_eq!(store.get("extA", "k1").as_deref(), Some("secretA"));

        // Cross-extension isolation: extB cannot read, enumerate, overwrite, or clear extA's keys.
        assert_eq!(store.get("extB", "k1"), None);
        assert!(store.keys("extB").is_empty());
        store.remove("extB", "k1");
        store.clear_for_extension("extB");
        assert_eq!(store.get("extA", "k1").as_deref(), Some("secretA"));

        // Independent namespace with same key name works without colliding.
        store.set("extB", "k1".into(), "valueB".into()).unwrap();
        assert_eq!(store.get("extA", "k1").as_deref(), Some("secretA"));
        assert_eq!(store.get("extB", "k1").as_deref(), Some("valueB"));

        // Exceed per-extension 64-byte quota
        let err = store.set("extA", "big".into(), "x".repeat(80));
        assert!(err.is_err());

        // Reopen from disk and verify isolated persistence
        let reopened = LocalStorageService::open(path, 64, 128);
        assert_eq!(reopened.get("extA", "k1").as_deref(), Some("secretA"));
        assert_eq!(reopened.get("extB", "k1").as_deref(), Some("valueB"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_phase_0_1_storage_migrates_into_isolated_namespaces() {
        let dir = std::env::temp_dir().join(format!(
            "spotifast-storage-migrate-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy.json");
        std::fs::write(
            &path,
            r#"{"entries":{"SkipLikedSongs":"true"},"owners":{"SkipLikedSongs":"skipOrPlayLikedSongs.js"}}"#,
        )
        .unwrap();

        let store = LocalStorageService::open(path, 1024, 4096);
        assert_eq!(
            store.get("skipOrPlayLikedSongs.js", "SkipLikedSongs").as_deref(),
            Some("true")
        );
        assert_eq!(store.get("other.js", "SkipLikedSongs"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
