//! Bounded LRU memory + disk cache and persistent user-imported lyrics / offset store.
//!
//! Guarantees that neither RAM nor disk usage can grow unbounded during long sessions.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::SyncedLyrics;

/// Maximum number of parsed `SyncedLyrics` held in RAM simultaneously.
pub const MAX_MEM_ENTRIES: usize = 64;
/// Maximum estimated serialized byte budget in RAM (4 MiB).
pub const MAX_MEM_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of cached lyrics JSON files retained on disk.
pub const MAX_DISK_ENTRIES: usize = 256;
/// Maximum total disk cache bytes (16 MiB).
pub const MAX_DISK_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum single user-imported lyrics file size (512 KiB).
pub const MAX_IMPORT_BYTES: usize = 512 * 1024;
/// Default positive cache TTL (30 days).
pub const DISK_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Default negative-result ("not found") cache TTL (24 hours).
pub const NEGATIVE_DISK_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Result of querying `BoundedLyricsCache::lookup`.
#[derive(Clone, Debug)]
pub enum CacheLookup {
    Hit(SyncedLyrics),
    NegativeHit,
    Miss,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DiskCacheRecord {
    Found { lyrics: SyncedLyrics },
    NotFound { providers_tried: Vec<String> },
}

#[derive(Clone, Debug)]
struct MemEntry {
    lyrics: Option<SyncedLyrics>,
    inserted_at: SystemTime,
    est_bytes: usize,
}

/// Bounded in-memory + on-disk LRU cache for parsed `SyncedLyrics`.
pub struct BoundedLyricsCache {
    mem: HashMap<String, MemEntry>,
    order: VecDeque<String>,
    mem_bytes: usize,
    max_mem_entries: usize,
    max_mem_bytes: usize,
    disk_dir: PathBuf,
    max_disk_entries: usize,
    max_disk_bytes: u64,
}

impl BoundedLyricsCache {
    pub fn new(disk_dir: PathBuf) -> Self {
        Self::with_limits(
            disk_dir,
            MAX_MEM_ENTRIES,
            MAX_MEM_BYTES,
            MAX_DISK_ENTRIES,
            MAX_DISK_BYTES,
        )
    }

    pub fn with_limits(
        disk_dir: PathBuf,
        max_mem_entries: usize,
        max_mem_bytes: usize,
        max_disk_entries: usize,
        max_disk_bytes: u64,
    ) -> Self {
        Self {
            mem: HashMap::new(),
            order: VecDeque::new(),
            mem_bytes: 0,
            max_mem_entries: max_mem_entries.max(1),
            max_mem_bytes: max_mem_bytes.max(1024),
            disk_dir,
            max_disk_entries: max_disk_entries.max(1),
            max_disk_bytes: max_disk_bytes.max(4096),
        }
    }

    pub fn mem_len(&self) -> usize {
        self.mem.len()
    }

    pub fn mem_bytes(&self) -> usize {
        self.mem_bytes
    }

    pub fn get(&mut self, key: &str) -> Option<SyncedLyrics> {
        match self.lookup(key) {
            CacheLookup::Hit(lyrics) => Some(lyrics),
            CacheLookup::NegativeHit | CacheLookup::Miss => None,
        }
    }

    /// Looks up positive OR negative cached results with distinct TTLs.
    pub fn lookup(&mut self, key: &str) -> CacheLookup {
        if let Some(entry) = self.mem.get(key) {
            let ttl = if entry.lyrics.is_some() {
                DISK_TTL
            } else {
                NEGATIVE_DISK_TTL
            };
            if entry.inserted_at.elapsed().unwrap_or(ttl) < ttl {
                let res = match &entry.lyrics {
                    Some(l) => CacheLookup::Hit(l.clone()),
                    None => CacheLookup::NegativeHit,
                };
                self.touch(key);
                return res;
            }
            self.invalidate_mem(key);
        }
        let path = self.disk_path(key);
        let Ok(meta) = std::fs::metadata(&path) else {
            return CacheLookup::Miss;
        };
        let Ok(modified) = meta.modified() else {
            return CacheLookup::Miss;
        };
        let elapsed = modified.elapsed().unwrap_or(DISK_TTL);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return CacheLookup::Miss;
        };
        if let Ok(record) = serde_json::from_str::<DiskCacheRecord>(&text) {
            match record {
                DiskCacheRecord::Found { lyrics } => {
                    if elapsed >= DISK_TTL {
                        let _ = std::fs::remove_file(&path);
                        return CacheLookup::Miss;
                    }
                    self.put_mem_opt(key.to_string(), Some(lyrics.clone()), modified);
                    return CacheLookup::Hit(lyrics);
                }
                DiskCacheRecord::NotFound { .. } => {
                    if elapsed >= NEGATIVE_DISK_TTL {
                        let _ = std::fs::remove_file(&path);
                        return CacheLookup::Miss;
                    }
                    self.put_mem_opt(key.to_string(), None, modified);
                    return CacheLookup::NegativeHit;
                }
            }
        }
        // Legacy Phase 0.3 raw `SyncedLyrics` JSON cache file compatibility.
        if elapsed >= DISK_TTL {
            let _ = std::fs::remove_file(&path);
            return CacheLookup::Miss;
        }
        if let Ok(parsed) = serde_json::from_str::<SyncedLyrics>(&text) {
            self.put_mem_opt(key.to_string(), Some(parsed.clone()), modified);
            return CacheLookup::Hit(parsed);
        }
        CacheLookup::Miss
    }

    pub fn put(&mut self, key: &str, lyrics: SyncedLyrics) {
        self.put_mem_opt(key.to_string(), Some(lyrics.clone()), SystemTime::now());
        let record = DiskCacheRecord::Found { lyrics };
        if let Ok(json) = serde_json::to_string(&record) {
            self.write_disk(key, &json);
        }
    }

    /// Stores a bounded negative-result ("not found") cache record when all providers
    /// responded cleanly with a miss (never called on transient network failures).
    pub fn put_negative(&mut self, key: &str, providers_tried: Vec<String>) {
        self.put_mem_opt(key.to_string(), None, SystemTime::now());
        let record = DiskCacheRecord::NotFound { providers_tried };
        if let Ok(json) = serde_json::to_string(&record) {
            self.write_disk(key, &json);
        }
    }

    fn write_disk(&self, key: &str, json: &str) {
        if self.disk_dir.exists() || std::fs::create_dir_all(&self.disk_dir).is_ok() {
            let path = self.disk_path(key);
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
            self.evict_disk_if_needed();
        }
    }

    pub fn invalidate(&mut self, key: &str) {
        self.invalidate_mem(key);
        let _ = std::fs::remove_file(self.disk_path(key));
    }

    fn invalidate_mem(&mut self, key: &str) {
        if let Some(old) = self.mem.remove(key) {
            self.mem_bytes = self.mem_bytes.saturating_sub(old.est_bytes);
            self.order.retain(|k| k != key);
        }
    }

    fn put_mem_opt(&mut self, key: String, lyrics: Option<SyncedLyrics>, inserted_at: SystemTime) {
        let est = lyrics.as_ref().map_or(128, estimate_bytes);
        if let Some(old) = self.mem.remove(&key) {
            self.mem_bytes = self.mem_bytes.saturating_sub(old.est_bytes);
            self.order.retain(|k| k != &key);
        }
        self.mem_bytes = self.mem_bytes.saturating_add(est);
        self.mem.insert(
            key.clone(),
            MemEntry {
                lyrics,
                inserted_at,
                est_bytes: est,
            },
        );
        self.order.push_back(key);

        while self.mem.len() > self.max_mem_entries
            || (self.mem_bytes > self.max_mem_bytes && self.mem.len() > 1)
        {
            if let Some(oldest) = self.order.pop_front() {
                if let Some(removed) = self.mem.remove(&oldest) {
                    self.mem_bytes = self.mem_bytes.saturating_sub(removed.est_bytes);
                }
            } else {
                break;
            }
        }
    }

    fn touch(&mut self, key: &str) {
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_string());
    }

    fn disk_path(&self, key: &str) -> PathBuf {
        let digest = Sha256::digest(key.as_bytes());
        let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
        self.disk_dir.join(format!("{hex}.json"))
    }

    fn evict_disk_if_needed(&self) {
        let Ok(rd) = std::fs::read_dir(&self.disk_dir) else {
            return;
        };
        let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total_bytes = 0u64;
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                total_bytes = total_bytes.saturating_add(len);
                files.push((p, len, mtime));
            }
        }
        if files.len() <= self.max_disk_entries && total_bytes <= self.max_disk_bytes {
            return;
        }
        // Oldest modified first
        files.sort_by_key(|(_, _, mtime)| *mtime);
        let mut count = files.len();
        for (path, len, _) in files {
            if count <= self.max_disk_entries && total_bytes <= self.max_disk_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                count = count.saturating_sub(1);
                total_bytes = total_bytes.saturating_sub(len);
            }
        }
    }
}

fn estimate_bytes(lyrics: &SyncedLyrics) -> usize {
    let mut total = 256usize;
    for l in &lyrics.lines {
        total += 64 + l.text.len();
        if let Some(r) = &l.romanized {
            total += r.len();
        }
        if let Some(t) = &l.translation {
            total += t.len();
        }
        for w in &l.words {
            total += 40 + w.text.len() + w.syllables.len() * 24;
        }
        for f in &l.furigana {
            total += 24 + f.surface.len() + f.reading.as_ref().map_or(0, String::len);
        }
    }
    total
}

/// Persistent per-track user overrides (imported `.ttml`/`.lrc`/`.elrc` files & manual timing offsets).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TrackLyricsOverride {
    #[serde(default)]
    pub offset_ms: i32,
    #[serde(default)]
    pub imported: Option<SyncedLyrics>,
}

/// Manages user-imported lyrics files and per-track timing offsets under `<state_dir>/lyrics_overrides/`.
pub struct UserLyricsStore {
    dir: PathBuf,
}

impl UserLyricsStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn path_for(&self, track_uri: &str) -> PathBuf {
        let digest = Sha256::digest(track_uri.as_bytes());
        let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
        self.dir.join(format!("{hex}.json"))
    }

    pub fn load(&self, track_uri: &str) -> Option<TrackLyricsOverride> {
        let raw = std::fs::read_to_string(self.path_for(track_uri)).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn save(&self, track_uri: &str, ov: &TrackLyricsOverride) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let path = self.path_for(track_uri);
        let tmp = path.with_extension("tmp");
        let body = serde_json::to_string_pretty(ov).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn remove_imported(&self, track_uri: &str) {
        if let Some(mut ov) = self.load(track_uri) {
            ov.imported = None;
            if ov.offset_ms == 0 {
                let _ = std::fs::remove_file(self.path_for(track_uri));
            } else {
                let _ = self.save(track_uri, &ov);
            }
        }
    }

    /// Reads and parses a user-selected lyrics file from disk with a strict 512 KiB size cap.
    pub fn import_from_file(
        &self,
        track_uri: &str,
        file_path: &Path,
    ) -> Result<SyncedLyrics, String> {
        let meta = std::fs::metadata(file_path)
            .map_err(|e| format!("Cannot read '{}': {e}", file_path.display()))?;
        if meta.len() == 0 || meta.len() > MAX_IMPORT_BYTES as u64 {
            return Err(format!(
                "Lyrics file size ({} bytes) must be between 1 byte and {} KiB.",
                meta.len(),
                MAX_IMPORT_BYTES / 1024
            ));
        }
        let bytes = std::fs::read(file_path)
            .map_err(|e| format!("Failed to read '{}': {e}", file_path.display()))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| "Imported lyrics file must be valid UTF-8.".to_string())?;
        let hint = file_path
            .extension()
            .and_then(|e| e.to_str())
            .map(super::parsers::LyricsFormatHint::from_extension)
            .unwrap_or(super::parsers::LyricsFormatHint::Auto);
        let mut parsed = super::parsers::parse_auto(&text, hint, super::LyricsSource::UserImport)
            .ok_or_else(|| "File contained no parseable lyrics.".to_string())?;
        parsed.annotate_language();

        let mut ov = self.load(track_uri).unwrap_or_default();
        ov.imported = Some(parsed.clone());
        self.save(track_uri, &ov)?;
        Ok(parsed)
    }
}
