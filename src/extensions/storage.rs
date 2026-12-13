//! Quota-enforced atomic JSON persistence for `Spicetify.LocalStorage` and
//! extension enablement state (`extensions.json`).
//!
//! All disk writes run exclusively on the background `spotifast-ext-host`
//! thread (never on the `egui` UI thread) and exclusively inside Spotifast's
//! own isolated state/config directories.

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
    entries: BTreeMap<String, String>,
    #[serde(default)]
    owners: BTreeMap<String, String>,
}

/// Shared key-value store backing `Spicetify.LocalStorage` and `window.localStorage`.
#[derive(Clone)]
pub struct LocalStorageService {
    inner: Arc<Mutex<StorageInner>>,
}

struct StorageInner {
    path: PathBuf,
    entries: BTreeMap<String, String>,
    owners: BTreeMap<String, String>,
    max_per_ext: usize,
    max_total: usize,
}

impl LocalStorageService {
    /// Loads existing storage from `path` (or initializes an empty store if missing).
    pub fn open(path: PathBuf, max_per_ext: usize, max_total: usize) -> Self {
        let persisted = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedStorage>(&raw).ok())
            .unwrap_or_default();
        Self {
            inner: Arc::new(Mutex::new(StorageInner {
                path,
                entries: persisted.entries,
                owners: persisted.owners,
                max_per_ext,
                max_total,
            })),
        }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        let guard = self.inner.lock().ok()?;
        guard.entries.get(key).cloned()
    }

    pub fn set(&self, ext_id: &str, key: String, value: String) -> Result<(), StorageQuotaError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| StorageQuotaError("storage lock poisoned".into()))?;

        let existing_key_bytes = guard
            .entries
            .get(&key)
            .map(|v| key.len() + v.len())
            .unwrap_or(0);
        let new_key_bytes = key.len() + value.len();

        let total_bytes: usize = guard
            .entries
            .iter()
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
            .entries
            .iter()
            .filter(|(k, _)| guard.owners.get(*k).map(String::as_str) == Some(ext_id))
            .map(|(k, v)| k.len() + v.len())
            .sum();
        let existing_owned = if guard.owners.get(&key).map(String::as_str) == Some(ext_id) {
            existing_key_bytes
        } else {
            0
        };
        let projected_ext = ext_bytes - existing_owned + new_key_bytes;
        if projected_ext > guard.max_per_ext {
            return Err(StorageQuotaError(format!(
                "LocalStorage per-extension quota exceeded for '{ext_id}' ({projected_ext} > {} bytes)",
                guard.max_per_ext
            )));
        }

        guard.entries.insert(key.clone(), value);
        guard.owners.insert(key, ext_id.to_string());
        guard.persist_atomic();
        Ok(())
    }

    pub fn remove(&self, key: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            if guard.entries.remove(key).is_some() {
                guard.owners.remove(key);
                guard.persist_atomic();
            }
        }
    }

    pub fn clear_for_extension(&self, ext_id: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            let owned: Vec<String> = guard
                .owners
                .iter()
                .filter(|(_, owner)| owner.as_str() == ext_id)
                .map(|(k, _)| k.clone())
                .collect();
            for k in owned {
                guard.entries.remove(&k);
                guard.owners.remove(&k);
            }
            guard.persist_atomic();
        }
    }

    pub fn keys(&self) -> Vec<String> {
        self.inner
            .lock()
            .map(|g| g.entries.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.inner.lock().map(|g| g.entries.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl StorageInner {
    fn persist_atomic(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let payload = PersistedStorage {
            entries: self.entries.clone(),
            owners: self.owners.clone(),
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

/// Separate configuration file (`<dirs.config>/extensions.json`) storing which
/// discovered extensions are disabled by the user, avoiding any modifications
/// to upstream `src/settings.rs`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExtensionRegistryConfig {
    #[serde(default)]
    pub disabled_ids: BTreeSet<String>,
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
    fn local_storage_persists_and_enforces_quota() {
        let dir = std::env::temp_dir().join(format!("spotifast-storage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ext_storage.json");
        let store = LocalStorageService::open(path.clone(), 64, 128);
        assert_eq!(store.get("k1"), None);
        store.set("extA", "k1".into(), "hello".into()).unwrap();
        assert_eq!(store.get("k1").as_deref(), Some("hello"));

        // Exceed per-extension 64-byte quota
        let err = store.set("extA", "big".into(), "x".repeat(80));
        assert!(err.is_err());

        // Reopen from disk and verify persistence
        let reopened = LocalStorageService::open(path, 64, 128);
        assert_eq!(reopened.get("k1").as_deref(), Some("hello"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
