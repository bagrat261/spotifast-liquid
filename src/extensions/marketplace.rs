//! Native Extension & Theme Marketplace with Spicetify `manifest.json` compatibility,
//! SHA-256 package integrity verification, path-traversal & zip-slip defense,
//! SSRF-hardened DNS-pinned downloads, explicit user approval before execution,
//! version pinning, Safe Mode integration, and atomic rollback.
//!
//! Security & licensing invariants:
//! - Downloaded JavaScript is NEVER written to `extensions_dir` or executed in QuickJS
//!   without explicit user approval after inspecting permissions, license, and SHA-256.
//! - Zero AGPL-3.0 or LGPL-2.1 source code is embedded in the Spotifast binary.
//! - The QuickJS sandbox (`ResourceLimits`, `DenyByDefault` network policy, zero OAuth
//!   token exposure) is never weakened for Marketplace packages.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::extensions::cosmos::{MAX_REDIRECT_HOPS, build_pinned_hop_client, validate_resolved_addrs};
use crate::extensions::security::{
    ExtensionMetadata, is_private_or_local_host, resolve_and_validate_ssrf, sanitize_extension_id,
};

/// Maximum allowed size for a single downloaded JS extension or theme bundle (2 MiB).
pub const MAX_MARKETPLACE_PACKAGE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum uncompressed size permitted when extracting a ZIP archive (4 MiB).
pub const MAX_ZIP_UNCOMPRESSED_BYTES: usize = 4 * 1024 * 1024;
/// Maximum file entries permitted inside a ZIP archive.
pub const MAX_ZIP_ENTRIES: usize = 64;
/// Maximum size for a downloaded `manifest.json` index (512 KiB).
pub const MAX_MANIFEST_BYTES: usize = 512 * 1024;
/// Timeout for Marketplace HTTPS metadata/package fetches.
const MARKETPLACE_HTTP_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MarketplaceKind {
    Extension,
    Theme,
}

impl MarketplaceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Extension => "Extension",
            Self::Theme => "Theme",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MarketplaceCategory {
    Playback,
    Queue,
    UiStatus,
    Utilities,
    Lyrics,
    Themes,
    Keyboard,
}

impl MarketplaceCategory {
    pub const ALL: [Self; 7] = [
        Self::Playback,
        Self::Queue,
        Self::UiStatus,
        Self::Utilities,
        Self::Lyrics,
        Self::Themes,
        Self::Keyboard,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Playback => "Playback",
            Self::Queue => "Queue",
            Self::UiStatus => "UI & Status",
            Self::Utilities => "Utilities",
            Self::Lyrics => "Lyrics",
            Self::Themes => "Themes",
            Self::Keyboard => "Keyboard",
        }
    }
}

/// Transparent compatibility classification required for every Marketplace entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MarketplaceCompat {
    /// Verified working end-to-end on Spotifast's native runtime without weakening the sandbox.
    FullySupported,
    /// Runs in Spotifast, but some features rely on restricted Spotify endpoints or missing DOM.
    PartiallySupported,
    /// Original extension requires Chromium React/CSS/DOM or AGPL code; Spotifast ships a native equivalent.
    NativeEquivalent,
    /// Requires blocked internal endpoints (`sp://`), DOM rewriting, or ReactDOM unavailable in native mode.
    Unsupported,
    /// Imported externally or not yet verified against Spotifast's automated compatibility suite.
    Untested,
}

impl MarketplaceCompat {
    pub const ALL: [Self; 5] = [
        Self::FullySupported,
        Self::PartiallySupported,
        Self::NativeEquivalent,
        Self::Unsupported,
        Self::Untested,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FullySupported => "Fully Supported",
            Self::PartiallySupported => "Partially Supported",
            Self::NativeEquivalent => "Native Equivalent",
            Self::Unsupported => "Unsupported",
            Self::Untested => "Untested",
        }
    }
}

/// Preview visual style rendered natively on each Marketplace card (no tracking requests).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewStyle {
    Karaoke,
    LiquidGlass,
    OledTheme,
    EmeraldTheme,
    NordicTheme,
    PlayerControl,
    QueueBadge,
    ModalTool,
    KeyboardTool,
}

/// Action to open a built-in native equivalent when an upstream extension is `NativeEquivalent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeEquivalentTarget {
    AdvancedLyrics,
    LiquidGlass,
    ThemeManager,
}

/// Source of a Marketplace package payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackageSource {
    /// Clean-room MIT starter extension embedded directly in Spotifast (works offline & in demo mode).
    BuiltinExtension {
        file_name: String,
        source: String,
        #[serde(default)]
        update_version: Option<String>,
        #[serde(default)]
        update_source: Option<String>,
    },
    /// Clean-room MIT native theme or Spicetify `color.ini` preset applied via Theme Manager.
    BuiltinTheme {
        preset_id: String,
        #[serde(default)]
        color_ini: Option<String>,
    },
    /// Remote HTTPS `.js`, `.ini`, or `.zip` package fetched on demand via SSRF-hardened DNS pinning.
    RemoteHttps {
        url: String,
        file_name: String,
        #[serde(default)]
        expected_sha256: Option<String>,
    },
    /// Upstream entry documented for transparency where only a native Spotifast feature applies.
    NativeOnly(NativeEquivalentTarget),
}

/// A catalog entry displayed in the native Marketplace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketplaceEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub repo_url: String,
    pub license: String,
    pub kind: MarketplaceKind,
    pub category: MarketplaceCategory,
    pub compat: MarketplaceCompat,
    pub description: String,
    pub compat_notes: String,
    pub preview_style: PreviewStyle,
    #[serde(default)]
    pub preview_image_url: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub required_permissions: Vec<String>,
    pub source: PackageSource,
}

impl MarketplaceEntry {
    pub fn has_available_update(&self, installed: &InstalledPackage) -> bool {
        if installed.version != self.version {
            return true;
        }
        if let PackageSource::BuiltinExtension {
            update_version: Some(uv),
            ..
        } = &self.source
        {
            return installed.version != *uv;
        }
        false
    }

    pub fn next_update_version(&self, installed: &InstalledPackage) -> Option<String> {
        if let PackageSource::BuiltinExtension {
            update_version: Some(uv),
            ..
        } = &self.source
            && installed.version != *uv
        {
            return Some(uv.clone());
        }
        if installed.version != self.version {
            return Some(self.version.clone());
        }
        None
    }
}

/// Previous installed version kept in `<state_dir>/marketplace_backups/<id>/` for atomic rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageBackup {
    pub version: String,
    pub sha256: String,
    pub backup_rel_path: String,
    pub backed_up_at_unix: u64,
}

/// Disk integrity check result for an installed Marketplace extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageIntegrityStatus {
    /// On-disk `.js` file matches the recorded SHA-256 digest from approval time.
    Verified,
    /// On-disk `.js` bytes were modified outside Marketplace after installation.
    ModifiedOnDisk {
        expected_sha256: String,
        actual_sha256: String,
    },
    /// Recorded `.js` file is missing from `extensions_dir`.
    MissingOnDisk,
}

/// Persistent installation metadata & provenance for a Marketplace-managed extension.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPackage {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub file_name: String,
    pub sha256: String,
    pub pinned: bool,
    pub installed_at_unix: u64,
    #[serde(default)]
    pub approved_at_unix: u64,
    #[serde(default)]
    pub source_origin: String,
    #[serde(default)]
    pub digest_pinned: bool,
    #[serde(default)]
    pub previous_sha256: Option<String>,
    #[serde(default)]
    pub backups: Vec<PackageBackup>,
}

/// Verifies that an installed Marketplace package's on-disk `.js` file still matches its
/// approved SHA-256 digest (detecting out-of-band tampering or accidental deletion).
pub fn verify_installed_integrity(
    pkg: &InstalledPackage,
    extensions_dir: &Path,
) -> PackageIntegrityStatus {
    let safe_file = sanitize_extension_id(&pkg.file_name);
    if safe_file.is_empty() {
        return PackageIntegrityStatus::MissingOnDisk;
    }
    let path = extensions_dir.join(&safe_file);
    let Ok(bytes) = std::fs::read(&path) else {
        return PackageIntegrityStatus::MissingOnDisk;
    };
    let actual_sha256 = compute_sha256_hex(&bytes);
    if actual_sha256 == pkg.sha256.to_ascii_lowercase() {
        PackageIntegrityStatus::Verified
    } else {
        PackageIntegrityStatus::ModifiedOnDisk {
            expected_sha256: pkg.sha256.clone(),
            actual_sha256,
        }
    }
}

/// Audits every installed Marketplace extension on disk against recorded SHA-256 digests.
pub fn audit_installed_packages(
    state: &MarketplaceState,
    extensions_dir: &Path,
) -> BTreeMap<String, PackageIntegrityStatus> {
    state
        .installed
        .iter()
        .map(|(id, pkg)| (id.clone(), verify_installed_integrity(pkg, extensions_dir)))
        .collect()
}

/// Persistent Marketplace state stored at `<state_dir>/marketplace_state.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketplaceState {
    #[serde(default)]
    pub installed: BTreeMap<String, InstalledPackage>,
    /// Custom Spicetify `manifest.json` repositories imported by the user.
    #[serde(default)]
    pub imported_entries: Vec<MarketplaceEntry>,
}

impl MarketplaceState {
    pub fn load(state_dir: &Path) -> Self {
        let path = state_dir.join("marketplace_state.json");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, state_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(state_dir)
            .map_err(|e| format!("Failed to create state directory: {e}"))?;
        let path = state_dir.join("marketplace_state.json");
        let tmp = state_dir.join("marketplace_state.json.tmp");
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize marketplace state: {e}"))?;
        std::fs::write(&tmp, json)
            .map_err(|e| format!("Failed to write marketplace state: {e}"))?;
        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }
        std::fs::rename(&tmp, &path)
            .map_err(|e| format!("Failed to commit marketplace state: {e}"))
    }
}

/// Staged package awaiting explicit user review & approval before touching disk or QuickJS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingMarketplaceApproval {
    pub entry_id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub compat: MarketplaceCompat,
    pub file_name: String,
    pub source_bytes: Vec<u8>,
    pub sha256: String,
    pub expected_sha256: Option<String>,
    pub metadata: ExtensionMetadata,
    pub detected_apis: Vec<String>,
    pub detected_external_hosts: Vec<String>,
    pub uses_react_dom: bool,
    pub is_update: bool,
    pub source_origin: String,
}

impl PendingMarketplaceApproval {
    /// Returns `true` when this staged package came from an external HTTPS URL without a
    /// manifest-pinned `expected_sha256`, requiring explicit user acknowledgement before install.
    pub fn unpinned_remote_digest(&self) -> bool {
        self.expected_sha256.is_none() && self.source_origin.starts_with("https://")
    }
}

/// Author block inside Spicetify's `manifest.json` specification.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpicetifyAuthor {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
}

/// Raw entry format used by Spicetify Marketplace `manifest.json` repositories.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpicetifyManifestEntry {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub main: Option<String>,
    #[serde(default)]
    pub usercss: Option<String>,
    #[serde(default)]
    pub schemes: Option<String>,
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub authors: Vec<SpicetifyAuthor>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

/// Computes lowercase hex SHA-256 digest of arbitrary bytes.
pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Verifies `bytes` strictly against a 64-character hex SHA-256 digest.
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<String, String> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!(
            "security:integrity-invalid-digest: expected 64-char hex SHA-256, got '{}'",
            expected_hex
        ));
    }
    let actual = compute_sha256_hex(bytes);
    if actual != expected {
        return Err(format!(
            "security:integrity-mismatch: SHA-256 mismatch (expected {expected}, got {actual})"
        ));
    }
    Ok(actual)
}

/// Validates and normalizes a relative archive/manifest path, blocking path traversal (`..`),
/// absolute roots, Windows drive prefixes, UNC paths, NUL bytes, and control characters.
pub fn sanitize_relpath(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("security:path-traversal: empty relative path".into());
    }
    if trimmed.bytes().any(|b| b == 0 || b < 0x20) {
        return Err("security:path-traversal: path contains NUL or control characters".into());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(format!(
            "security:path-traversal: absolute path rejected: '{trimmed}'"
        ));
    }
    // Explicitly reject Windows drive letters (`C:...`) even when parsed on non-Windows hosts.
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "security:path-traversal: drive-qualified path rejected: '{trimmed}'"
        ));
    }
    let normalized = trimmed.replace('\\', "/");
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return Err(format!(
                "security:path-traversal: traversal segment rejected in '{trimmed}'"
            ));
        }
        let p = Path::new(part);
        for comp in p.components() {
            match comp {
                Component::Normal(seg) => out.push(seg),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(format!(
                        "security:path-traversal: unsafe component rejected in '{trimmed}'"
                    ));
                }
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(format!(
            "security:path-traversal: path resolved to empty: '{trimmed}'"
        ));
    }
    Ok(out)
}

/// Safely extracts files from an in-memory ZIP archive while defending against:
/// - Zip-Slip path traversal (`../`, absolute paths, Windows drive prefixes)
/// - Symbolic link entries (`0o120000` Unix mode)
/// - Zip bombs (enforces strict streaming byte limit `max_total_bytes` & `max_entries`)
pub fn safe_extract_zip_entries(
    zip_bytes: &[u8],
    max_total_bytes: usize,
    max_entries: usize,
) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let cursor = std::io::Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|e| format!("Invalid ZIP archive: {e}"))?;
    if archive.len() > max_entries {
        return Err(format!(
            "security:zip-bomb: archive has {} entries (limit {max_entries})",
            archive.len()
        ));
    }

    let mut extracted = Vec::new();
    let mut total_bytes: usize = 0;

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("Failed reading ZIP entry #{i}: {e}"))?;
        let raw_name = entry
            .name()
            .map_err(|e| format!("Invalid ZIP entry name #{i}: {e}"))?
            .into_owned();

        // Reject Unix symlinks (S_IFLNK = 0o120000).
        if let Some(mode) = entry.unix_mode()
            && (mode & 0o170000) == 0o120000
        {
            return Err(format!(
                "security:zip-symlink: symbolic link entry rejected: '{raw_name}'"
            ));
        }

        if entry.is_dir() {
            // Still validate directory name for traversal!
            let dir_trimmed = raw_name.trim_end_matches(['/', '\\']);
            if !dir_trimmed.is_empty() {
                sanitize_relpath(dir_trimmed)?;
            }
            continue;
        }

        let safe_path = sanitize_relpath(&raw_name)?;
        let remaining = max_total_bytes.saturating_sub(total_bytes);
        let mut buf = Vec::new();
        // Read at most remaining + 1 bytes so spoofed headers cannot cause OOM!
        entry
            .take((remaining as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| format!("Failed decompressing ZIP entry '{raw_name}': {e}"))?;

        if buf.len() > remaining {
            return Err(format!(
                "security:zip-bomb: uncompressed size exceeds limit of {max_total_bytes} bytes"
            ));
        }
        total_bytes = total_bytes.saturating_add(buf.len());
        extracted.push((safe_path, buf));
    }

    Ok(extracted)
}

/// Validates a Marketplace HTTPS URL (HTTPS-only, port 443, no userinfo, no private/local host).
pub fn validate_marketplace_https_url(raw_url: &str) -> Result<(Url, String), String> {
    let trimmed = raw_url.trim();
    let parsed = Url::parse(trimmed)
        .map_err(|e| format!("security:invalid-url: malformed URL '{trimmed}': {e}"))?;
    if parsed.scheme() != "https" {
        return Err(format!(
            "security:disallowed-scheme: Marketplace only permits https:// URLs (got '{}')",
            parsed.scheme()
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("security:credential-bearing-url: URLs with credentials are rejected".into());
    }
    if let Some(port) = parsed.port()
        && port != 443
    {
        return Err(format!(
            "security:disallowed-port: non-standard HTTPS port {port} rejected"
        ));
    }
    let host = parsed
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| "security:invalid-url: URL missing hostname".to_string())?;
    if is_private_or_local_host(&host) {
        return Err(format!(
            "security:ssrf-blocked: private or local host '{host}' rejected"
        ));
    }
    Ok((parsed, host))
}

/// Fetches bytes over HTTPS with DNS-rebinding TOCTOU pinning, manual hop-by-hop SSRF
/// redirect validation, zero credentials, and a hard byte cap.
pub fn fetch_marketplace_https_bytes(raw_url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut current_url = raw_url.trim().to_string();

    for hop in 0..=MAX_REDIRECT_HOPS {
        let (parsed, host) = validate_marketplace_https_url(&current_url)?;
        let resolved = resolve_and_validate_ssrf(&host, 443)
            .and_then(|addrs| validate_resolved_addrs(&host, addrs))
            .map_err(|e| format!("security:ssrf-blocked: {e}"))?;
        let client = build_pinned_hop_client(&host, &resolved, MARKETPLACE_HTTP_TIMEOUT)
            .map_err(|e| format!("{}: {}", e.code, e.message))?;

        let resp = client
            .get(parsed.as_str())
            .header(reqwest::header::USER_AGENT, "Spotifast-Marketplace/0.4")
            .send()
            .map_err(|e| format!("Network request failed: {}", e.without_url()))?;
        let status = resp.status();

        if status.is_redirection() {
            if hop == MAX_REDIRECT_HOPS {
                return Err("Too many HTTP redirects".into());
            }
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "Redirect response missing Location header".to_string())?;
            let next = parsed
                .join(loc)
                .map_err(|e| format!("Invalid redirect URL: {e}"))?;
            current_url = next.to_string();
            continue;
        }

        if !status.is_success() {
            return Err(format!("HTTP {} downloading Marketplace resource", status.as_u16()));
        }

        let mut buf = Vec::new();
        resp.take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| format!("Failed reading Marketplace payload: {e}"))?;
        if buf.len() > max_bytes {
            return Err(format!(
                "security:size-limit: payload exceeded maximum allowed {} bytes",
                max_bytes
            ));
        }
        return Ok(buf);
    }

    Err("Redirect loop aborted".into())
}

/// Parses a Spicetify Marketplace `manifest.json` (either a single object or an array of entries)
/// into Spotifast `MarketplaceEntry` items marked `Untested` with sanitized relative paths.
pub fn parse_spicetify_manifest(
    raw_json: &str,
    repo_owner: Option<&str>,
    repo_name: Option<&str>,
    default_branch: Option<&str>,
) -> Result<Vec<MarketplaceEntry>, String> {
    let raw_entries: Vec<SpicetifyManifestEntry> =
        if let Ok(list) = serde_json::from_str::<Vec<SpicetifyManifestEntry>>(raw_json) {
            list
        } else {
            let single: SpicetifyManifestEntry = serde_json::from_str(raw_json)
                .map_err(|e| format!("Invalid Spicetify manifest.json: {e}"))?;
            vec![single]
        };

    if raw_entries.is_empty() {
        return Err("Spicetify manifest.json contains no entries".into());
    }

    let mut out = Vec::with_capacity(raw_entries.len());
    for (idx, item) in raw_entries.into_iter().enumerate() {
        let name = item.name.trim();
        if name.is_empty() {
            return Err(format!("Manifest entry #{idx} has empty name"));
        }
        let branch = item
            .branch
            .as_deref()
            .filter(|b| !b.trim().is_empty())
            .or(default_branch)
            .unwrap_or("main");
        let author = if item.authors.is_empty() {
            repo_owner.unwrap_or("Community").to_string()
        } else {
            item.authors
                .iter()
                .map(|a| a.name.trim())
                .filter(|n| !n.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let repo_url = match (repo_owner, repo_name) {
            (Some(owner), Some(repo)) => format!("https://github.com/{owner}/{repo}"),
            _ => item
                .authors
                .first()
                .map(|a| a.url.clone())
                .unwrap_or_default(),
        };

        let raw_base = match (repo_owner, repo_name) {
            (Some(owner), Some(repo)) => {
                Some(format!("https://raw.githubusercontent.com/{owner}/{repo}/{branch}"))
            }
            _ => None,
        };

        let is_theme = item.usercss.is_some() || item.schemes.is_some();
        let (kind, category, source) = if let Some(main_rel) = item.main.as_deref() {
            let safe_rel = sanitize_relpath(main_rel)?;
            let rel_posix = safe_rel.to_string_lossy().replace('\\', "/");
            let base_file = safe_rel
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("extension.js");
            let file_name = sanitize_extension_id(base_file);
            if !file_name.ends_with(".js") {
                return Err(format!(
                    "Manifest entry '{}' main file '{}' must end with .js",
                    name, main_rel
                ));
            }
            let url = if main_rel.starts_with("https://") {
                validate_marketplace_https_url(main_rel)?;
                main_rel.to_string()
            } else if let Some(base) = &raw_base {
                format!("{base}/{rel_posix}")
            } else {
                return Err(format!(
                    "Manifest entry '{}' uses relative main path '{}' without repository owner/name",
                    name, main_rel
                ));
            };
            (
                MarketplaceKind::Extension,
                MarketplaceCategory::Utilities,
                PackageSource::RemoteHttps {
                    url,
                    file_name,
                    expected_sha256: item.sha256.clone(),
                },
            )
        } else if is_theme {
            let target_rel = item
                .schemes
                .as_deref()
                .or(item.usercss.as_deref())
                .ok_or_else(|| format!("Theme manifest '{}' missing schemes/usercss", name))?;
            let safe_rel = sanitize_relpath(target_rel)?;
            let rel_posix = safe_rel.to_string_lossy().replace('\\', "/");
            let base_file = safe_rel
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("color.ini");
            let url = if target_rel.starts_with("https://") {
                validate_marketplace_https_url(target_rel)?;
                target_rel.to_string()
            } else if let Some(base) = &raw_base {
                format!("{base}/{rel_posix}")
            } else {
                return Err(format!(
                    "Theme manifest '{}' uses relative path '{}' without repository owner/name",
                    name, target_rel
                ));
            };
            (
                MarketplaceKind::Theme,
                MarketplaceCategory::Themes,
                PackageSource::RemoteHttps {
                    url,
                    file_name: sanitize_extension_id(base_file),
                    expected_sha256: item.sha256.clone(),
                },
            )
        } else {
            return Err(format!(
                "Manifest entry '{}' has neither 'main' (extension) nor 'schemes'/'usercss' (theme)",
                name
            ));
        };

        let preview_image_url = item.preview.as_deref().and_then(|p| {
            if p.starts_with("https://") {
                validate_marketplace_https_url(p).ok().map(|_| p.to_string())
            } else {
                let safe = sanitize_relpath(p).ok()?;
                let posix = safe.to_string_lossy().replace('\\', "/");
                raw_base.as_ref().map(|b| format!("{b}/{posix}"))
            }
        });

        let slug = sanitize_extension_id(&name.to_ascii_lowercase().replace(' ', "-"));
        out.push(MarketplaceEntry {
            id: format!("imported-{slug}-{idx}"),
            name: name.to_string(),
            version: item.version.unwrap_or_else(|| "unversioned".into()),
            author,
            repo_url,
            license: item.license.unwrap_or_else(|| "Unspecified (verify upstream)".into()),
            kind,
            category,
            compat: MarketplaceCompat::Untested,
            description: if item.description.trim().is_empty() {
                "Imported from Spicetify manifest.json.".into()
            } else {
                item.description.trim().to_string()
            },
            compat_notes: "Imported from external Spicetify manifest.json. Not yet verified on Spotifast; review detected APIs and SHA-256 carefully before approving.".into(),
            preview_style: if kind == MarketplaceKind::Theme {
                PreviewStyle::LiquidGlass
            } else {
                PreviewStyle::ModalTool
            },
            preview_image_url,
            tags: item.tags,
            required_permissions: Vec::new(),
            source,
        });
    }

    Ok(out)
}

/// Extracts GitHub `(owner, repo, branch)` from a `raw.githubusercontent.com` or `github.com` manifest URL.
pub fn parse_github_manifest_coords(url: &str) -> (Option<String>, Option<String>, Option<String>) {
    let Ok(parsed) = Url::parse(url.trim()) else {
        return (None, None, None);
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let segs: Vec<&str> = parsed.path_segments().map(|s| s.collect()).unwrap_or_default();
    if host == "raw.githubusercontent.com" && segs.len() >= 4 {
        return (
            Some(segs[0].to_string()),
            Some(segs[1].to_string()),
            Some(segs[2].to_string()),
        );
    }
    if host == "github.com" && segs.len() >= 2 {
        let branch = if segs.len() >= 4 && (segs[2] == "blob" || segs[2] == "raw") {
            Some(segs[3].to_string())
        } else {
            Some("main".to_string())
        };
        return (Some(segs[0].to_string()), Some(segs[1].to_string()), branch);
    }
    (None, None, None)
}

/// Stages an extension payload in memory for explicit user review and approval.
///
/// Never writes files to disk or executes any JavaScript. Validates UTF-8, size bounds,
/// filename sanitization, optional SHA-256 digest, and runs static API/host/React detection.
pub fn stage_extension_for_approval(
    entry: &MarketplaceEntry,
    file_name: &str,
    version: &str,
    bytes: Vec<u8>,
    expected_sha256: Option<&str>,
    is_update: bool,
    source_origin: &str,
) -> Result<PendingMarketplaceApproval, String> {
    if bytes.is_empty() || bytes.len() > MAX_MARKETPLACE_PACKAGE_BYTES {
        return Err(format!(
            "Package size ({} bytes) must be between 1 byte and {} MiB.",
            bytes.len(),
            MAX_MARKETPLACE_PACKAGE_BYTES / (1024 * 1024)
        ));
    }

    let safe_name = sanitize_extension_id(file_name);
    if !safe_name.ends_with(".js") || safe_name.len() < 4 {
        return Err(format!("Sanitized filename '{safe_name}' must end with .js"));
    }

    let sha256 = if let Some(exp) = expected_sha256 {
        verify_sha256(&bytes, exp)?
    } else {
        compute_sha256_hex(&bytes)
    };

    let inspected = crate::extensions::inspect_extension_bytes(
        &safe_name,
        &bytes,
        PathBuf::from(&safe_name),
    )?;

    Ok(PendingMarketplaceApproval {
        entry_id: entry.id.clone(),
        name: entry.name.clone(),
        version: version.to_string(),
        author: entry.author.clone(),
        license: entry.license.clone(),
        compat: entry.compat,
        file_name: safe_name,
        source_bytes: bytes,
        sha256,
        expected_sha256: expected_sha256.map(|s| s.to_ascii_lowercase()),
        metadata: inspected.metadata,
        detected_apis: inspected.detected_apis,
        detected_external_hosts: inspected.detected_external_hosts,
        uses_react_dom: inspected.uses_react_dom,
        is_update,
        source_origin: source_origin.to_string(),
    })
}

/// Commits an explicitly user-approved extension package into `extensions_dir`, backing up
/// any previously installed version for atomic rollback, and persisting `marketplace_state.json`.
pub fn commit_approved_extension(
    pending: PendingMarketplaceApproval,
    extensions_dir: &Path,
    state_dir: &Path,
    state: &mut MarketplaceState,
) -> Result<InstalledPackage, String> {
    if pending.is_update
        && let Some(existing) = state.installed.get(&pending.entry_id)
        && existing.pinned
    {
        return Err(format!(
            "Package '{}' is version-pinned at v{}. Unpin it before updating.",
            existing.name, existing.version
        ));
    }

    // Re-verify SHA-256 integrity right before writing to disk.
    let actual_sha = compute_sha256_hex(&pending.source_bytes);
    if actual_sha != pending.sha256 {
        return Err("security:integrity-mismatch: staged bytes changed before commit".into());
    }
    if let Some(exp) = &pending.expected_sha256 {
        verify_sha256(&pending.source_bytes, exp)?;
    }

    let safe_file = sanitize_extension_id(&pending.file_name);
    if !safe_file.ends_with(".js") || safe_file.len() < 4 {
        return Err("Invalid destination extension filename".into());
    }

    std::fs::create_dir_all(extensions_dir)
        .map_err(|e| format!("Failed creating extensions directory: {e}"))?;
    let canon_ext_dir = std::fs::canonicalize(extensions_dir)
        .unwrap_or_else(|_| extensions_dir.to_path_buf());
    let dest_path = extensions_dir.join(&safe_file);

    // Ensure destination cannot escape extensions_dir.
    if dest_path
        .parent()
        .and_then(|p| std::fs::canonicalize(p).ok())
        .is_some_and(|p| p != canon_ext_dir)
    {
        return Err("security:path-traversal: destination escapes extensions directory".into());
    }

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut backups = state
        .installed
        .get(&pending.entry_id)
        .map(|p| p.backups.clone())
        .unwrap_or_default();

    // If updating an existing installed file, back up its exact bytes for rollback.
    if let Some(existing) = state.installed.get(&pending.entry_id)
        && dest_path.exists()
        && let Ok(prev_bytes) = std::fs::read(&dest_path)
    {
        let prev_sha = compute_sha256_hex(&prev_bytes);
        let safe_id = sanitize_extension_id(&pending.entry_id);
        let safe_ver = sanitize_extension_id(&existing.version);
        let backup_rel = format!("marketplace_backups/{safe_id}/{now_unix}_{safe_ver}.js");
        let backup_rel_path = sanitize_relpath(&backup_rel)?;
        let backup_full = state_dir.join(&backup_rel_path);
        if let Some(parent) = backup_full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating backup directory: {e}"))?;
        }
        std::fs::write(&backup_full, &prev_bytes)
            .map_err(|e| format!("Failed writing rollback backup: {e}"))?;
        backups.push(PackageBackup {
            version: existing.version.clone(),
            sha256: prev_sha,
            backup_rel_path: backup_rel,
            backed_up_at_unix: now_unix,
        });
        // Keep last 5 backups per package.
        if backups.len() > 5 {
            backups.drain(0..(backups.len() - 5));
        }
    }

    // Atomic temp-file write into extensions_dir.
    let tmp_path = extensions_dir.join(format!(".{safe_file}.tmp"));
    std::fs::write(&tmp_path, &pending.source_bytes)
        .map_err(|e| format!("Failed writing extension file: {e}"))?;
    if dest_path.exists() {
        let _ = std::fs::remove_file(&dest_path);
    }
    std::fs::rename(&tmp_path, &dest_path)
        .map_err(|e| format!("Failed installing extension file: {e}"))?;

    let previous_sha256 = state.installed.get(&pending.entry_id).map(|p| p.sha256.clone());
    let installed = InstalledPackage {
        id: pending.entry_id.clone(),
        name: pending.name,
        version: pending.version,
        author: pending.author,
        license: pending.license,
        file_name: safe_file,
        sha256: pending.sha256,
        pinned: state
            .installed
            .get(&pending.entry_id)
            .is_some_and(|p| p.pinned),
        installed_at_unix: now_unix,
        approved_at_unix: now_unix,
        source_origin: pending.source_origin,
        digest_pinned: pending.expected_sha256.is_some(),
        previous_sha256,
        backups,
    };

    state.installed.insert(pending.entry_id, installed.clone());
    state.save(state_dir)?;
    Ok(installed)
}

/// Restores the most recent verified backup of an installed Marketplace extension.
pub fn rollback_installed_package(
    entry_id: &str,
    extensions_dir: &Path,
    state_dir: &Path,
    state: &mut MarketplaceState,
) -> Result<InstalledPackage, String> {
    let existing = state
        .installed
        .get(entry_id)
        .cloned()
        .ok_or_else(|| format!("Package '{entry_id}' is not installed"))?;
    let mut updated = existing;
    let backup = updated
        .backups
        .pop()
        .ok_or_else(|| format!("No previous version backup exists for '{}'", updated.name))?;

    let safe_rel = sanitize_relpath(&backup.backup_rel_path)?;
    let backup_path = state_dir.join(&safe_rel);
    let backup_bytes = std::fs::read(&backup_path)
        .map_err(|e| format!("Failed reading rollback backup: {e}"))?;
    verify_sha256(&backup_bytes, &backup.sha256)?;

    let safe_file = sanitize_extension_id(&updated.file_name);
    let dest_path = extensions_dir.join(&safe_file);
    let tmp_path = extensions_dir.join(format!(".{safe_file}.rollback.tmp"));
    std::fs::create_dir_all(extensions_dir)
        .map_err(|e| format!("Failed creating extensions directory: {e}"))?;
    std::fs::write(&tmp_path, &backup_bytes)
        .map_err(|e| format!("Failed writing rollback file: {e}"))?;
    if dest_path.exists() {
        let _ = std::fs::remove_file(&dest_path);
    }
    std::fs::rename(&tmp_path, &dest_path)
        .map_err(|e| format!("Failed committing rollback file: {e}"))?;

    updated.previous_sha256 = Some(updated.sha256.clone());
    updated.version = backup.version;
    updated.sha256 = backup.sha256;
    state.installed.insert(entry_id.to_string(), updated.clone());
    state.save(state_dir)?;
    Ok(updated)
}

/// Uninstalls a Marketplace-managed extension cleanly from `extensions_dir` and updates state.
pub fn uninstall_package(
    entry_id: &str,
    extensions_dir: &Path,
    state_dir: &Path,
    state: &mut MarketplaceState,
) -> Result<InstalledPackage, String> {
    let removed = state
        .installed
        .remove(entry_id)
        .ok_or_else(|| format!("Package '{entry_id}' is not installed"))?;

    let safe_file = sanitize_extension_id(&removed.file_name);
    if !safe_file.is_empty() {
        let target = extensions_dir.join(&safe_file);
        if target.exists() {
            let canon_dir = std::fs::canonicalize(extensions_dir)
                .unwrap_or_else(|_| extensions_dir.to_path_buf());
            let canon_target = std::fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
            if canon_target.starts_with(&canon_dir) {
                std::fs::remove_file(&target)
                    .map_err(|e| format!("Failed removing extension file: {e}"))?;
            }
        }
    }

    // Safely prune per-package rollback backup directory inside `<state_dir>/marketplace_backups/`.
    let safe_id = sanitize_extension_id(&removed.id);
    if !safe_id.is_empty() {
        let backups_root = state_dir.join("marketplace_backups");
        let pkg_backup_dir = backups_root.join(&safe_id);
        if pkg_backup_dir.is_dir()
            && let (Ok(canon_root), Ok(canon_pkg)) = (
                std::fs::canonicalize(&backups_root),
                std::fs::canonicalize(&pkg_backup_dir),
            )
            && canon_pkg.starts_with(&canon_root)
            && canon_pkg != canon_root
        {
            let _ = std::fs::remove_dir_all(&canon_pkg);
        }
    }

    state.save(state_dir)?;
    Ok(removed)
}

/// Toggles version pinning on an installed Marketplace extension.
pub fn set_package_pinned(
    entry_id: &str,
    pinned: bool,
    state_dir: &Path,
    state: &mut MarketplaceState,
) -> Result<bool, String> {
    let pkg = state
        .installed
        .get_mut(entry_id)
        .ok_or_else(|| format!("Package '{entry_id}' is not installed"))?;
    pkg.pinned = pinned;
    state.save(state_dir)?;
    Ok(pinned)
}

const STARTER_NOW_PLAYING_V100: &str = r#"// NAME: Now Playing Toast
// AUTHOR: Spotifast Team
// DESCRIPTION: Shows a subtle native notification when the active track changes.
// VERSION: 1.0.0
(function () {
    let enabled = Spicetify.LocalStorage.get("sf_np_toast_enabled") !== "0";
    new Spicetify.Menu.Item("Now Playing Toast", enabled, (item) => {
        enabled = !enabled;
        Spicetify.LocalStorage.set("sf_np_toast_enabled", enabled ? "1" : "0");
        item.setState(enabled);
        Spicetify.showNotification(enabled ? "Now Playing Toast enabled" : "Now Playing Toast paused");
    }).register();
    Spicetify.Player.addEventListener("songchange", () => {
        if (!enabled) return;
        const item = Spicetify.Player.data && Spicetify.Player.data.item;
        if (item && item.name) {
            const artist = item.artists && item.artists[0] ? item.artists[0].name : "";
            Spicetify.showNotification(artist ? `${item.name} — ${artist}` : item.name);
        }
    });
})();
"#;

const STARTER_NOW_PLAYING_V110: &str = r#"// NAME: Now Playing Toast
// AUTHOR: Spotifast Team
// DESCRIPTION: Shows a native notification with album context when the active track changes.
// VERSION: 1.1.0
(function () {
    let enabled = Spicetify.LocalStorage.get("sf_np_toast_enabled") !== "0";
    new Spicetify.Menu.Item("Now Playing Toast (v1.1)", enabled, (item) => {
        enabled = !enabled;
        Spicetify.LocalStorage.set("sf_np_toast_enabled", enabled ? "1" : "0");
        item.setState(enabled);
        Spicetify.showNotification(enabled ? "Now Playing Toast v1.1 enabled" : "Now Playing Toast paused");
    }).register();
    Spicetify.Player.addEventListener("songchange", () => {
        if (!enabled) return;
        const item = Spicetify.Player.data && Spicetify.Player.data.item;
        if (item && item.name) {
            const artist = item.artists && item.artists[0] ? item.artists[0].name : "";
            const album = item.album && item.album.name ? ` (${item.album.name})` : "";
            Spicetify.showNotification(artist ? `${item.name} — ${artist}${album}` : item.name);
        }
    });
})();
"#;

const STARTER_QUICK_SEEK_V100: &str = r#"// NAME: Quick Seek Controls
// AUTHOR: Spotifast Team
// DESCRIPTION: Adds Playbar skip-back/forward 15s buttons and bracket keyboard shortcuts.
// VERSION: 1.0.0
(function () {
    const jump = (deltaMs) => {
        const cur = Spicetify.Player.getProgress();
        const dur = Spicetify.Player.getDuration();
        const next = Math.max(0, Math.min(dur > 0 ? dur : cur + deltaMs, cur + deltaMs));
        Spicetify.Player.seek(next);
    };
    new Spicetify.Playbar.Button("Rewind 15s", "skip-back", () => jump(-15000));
    new Spicetify.Playbar.Button("Forward 15s", "skip-forward", () => jump(15000));
    Spicetify.Mousetrap.bind("[", () => jump(-15000));
    Spicetify.Mousetrap.bind("]", () => jump(15000));
})();
"#;

const STARTER_QUEUE_BADGE_V100: &str = r##"// NAME: Queue Summary Badge
// AUTHOR: Spotifast Team
// DESCRIPTION: Displays upcoming queue track count and remaining playback time in the Queue header.
// VERSION: 1.0.0
(function () {
    const refresh = () => {
        const next = (Spicetify.Queue && Spicetify.Queue.nextTracks) || [];
        const totalMs = next.reduce((acc, t) => acc + ((t.contextTrack && Number(t.contextTrack.metadata && t.contextTrack.metadata.duration)) || t.duration_ms || 0), 0);
        const mins = Math.round(totalMs / 60000);
        const el = document.querySelector("#queue-panel");
        if (el) {
            el.setAttribute("data-queue-badge", next.length > 0 ? `${next.length} queued · ${mins} min` : "Queue empty");
        }
    };
    Spicetify.Player.addEventListener("songchange", refresh);
    refresh();
})();
"##;

const COLOR_INI_MIDNIGHT_EMERALD: &str = r#"[MidnightEmerald]
text = EBF8F2
subtext = 8AA89C
main = 0A1210
sidebar = 070D0B
player = 0D1815
card = 12211D
button = 1AD982
button-active = 29F096
notification = 172B26
"#;

const COLOR_INI_NORDIC_SLATE: &str = r#"[NordicSlate]
text = ECEFF4
subtext = 98A4B8
main = 161B24
sidebar = 11161E
player = 1A202B
card = 212836
button = 88C0D0
button-active = 8FBCBB
notification = 273042
"#;

/// Returns the curated built-in Marketplace catalog combining clean-room MIT starter packages,
/// verified upstream Spicetify extensions (fetched via HTTPS on demand), native themes, and
/// transparently labeled Native Equivalent / Partially Supported / Unsupported entries.
pub fn builtin_marketplace_catalog() -> Vec<MarketplaceEntry> {
    vec![
        // 1. Built-in clean-room MIT starter extensions (offline & demo ready, with update flow!)
        MarketplaceEntry {
            id: "spotifast-now-playing-toast".into(),
            name: "Now Playing Toast".into(),
            version: "1.0.0".into(),
            author: "Spotifast Team".into(),
            repo_url: "https://github.com/crmne/spotifast".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Playback,
            compat: MarketplaceCompat::FullySupported,
            description: "Shows a native toast notification on every track change with a quick Account Menu toggle. Includes a v1.1.0 update to test Update, Pin, and Rollback.".into(),
            compat_notes: "Built-in clean-room MIT starter extension verified on QuickJS with zero DOM polling and < 120 KiB heap.".into(),
            preview_style: PreviewStyle::PlayerControl,
            preview_image_url: None,
            tags: vec!["starter".into(), "offline".into(), "notifications".into()],
            required_permissions: vec!["spotify:catalog:read".into()],
            source: PackageSource::BuiltinExtension {
                file_name: "spotifast-now-playing-toast.js".into(),
                source: STARTER_NOW_PLAYING_V100.into(),
                update_version: Some("1.1.0".into()),
                update_source: Some(STARTER_NOW_PLAYING_V110.into()),
            },
        },
        MarketplaceEntry {
            id: "spotifast-quick-seek".into(),
            name: "Quick Seek Controls".into(),
            version: "1.0.0".into(),
            author: "Spotifast Team".into(),
            repo_url: "https://github.com/crmne/spotifast".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Keyboard,
            compat: MarketplaceCompat::FullySupported,
            description: "Adds native Playbar ±15s jump buttons and `[` / `]` keyboard shortcuts using Spicetify.Player & Mousetrap.".into(),
            compat_notes: "Clean-room MIT starter extension; fully event-driven with 0% idle CPU.".into(),
            preview_style: PreviewStyle::KeyboardTool,
            preview_image_url: None,
            tags: vec!["starter".into(), "keyboard".into(), "seek".into()],
            required_permissions: vec!["spotify:player:write".into()],
            source: PackageSource::BuiltinExtension {
                file_name: "spotifast-quick-seek.js".into(),
                source: STARTER_QUICK_SEEK_V100.into(),
                update_version: None,
                update_source: None,
            },
        },
        MarketplaceEntry {
            id: "spotifast-queue-summary".into(),
            name: "Queue Summary Badge".into(),
            version: "1.0.0".into(),
            author: "Spotifast Team".into(),
            repo_url: "https://github.com/crmne/spotifast".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Queue,
            compat: MarketplaceCompat::FullySupported,
            description: "Projects remaining queue track count and minutes into the native Queue panel header.".into(),
            compat_notes: "Uses Spotifast's semantic `#queue-panel` Virtual DOM projection without polling.".into(),
            preview_style: PreviewStyle::QueueBadge,
            preview_image_url: None,
            tags: vec!["starter".into(), "queue".into(), "badge".into()],
            required_permissions: vec!["spotify:catalog:read".into()],
            source: PackageSource::BuiltinExtension {
                file_name: "spotifast-queue-summary.js".into(),
                source: STARTER_QUEUE_BADGE_V100.into(),
                update_version: None,
                update_source: None,
            },
        },
        // 2. Native & Spicetify color.ini Themes
        MarketplaceEntry {
            id: "theme-liquid-glass-oled".into(),
            name: "Liquid Glass OLED".into(),
            version: "0.4.0".into(),
            author: "Spotifast Team".into(),
            repo_url: "https://github.com/crmne/spotifast".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Theme,
            category: MarketplaceCategory::Themes,
            compat: MarketplaceCompat::FullySupported,
            description: "True-black OLED canvas with translucent frosted obsidian glass panels, refractive specular edges, and subtle album aurora shader.".into(),
            compat_notes: "100% native OpenGL shader + egui surfaces; zero Chromium overhead.".into(),
            preview_style: PreviewStyle::OledTheme,
            preview_image_url: None,
            tags: vec!["oled".into(), "dark".into(), "glass".into()],
            required_permissions: Vec::new(),
            source: PackageSource::BuiltinTheme {
                preset_id: "liquid-glass-oled".into(),
                color_ini: None,
            },
        },
        MarketplaceEntry {
            id: "theme-midnight-emerald".into(),
            name: "Midnight Emerald (color.ini)".into(),
            version: "1.0.0".into(),
            author: "Spotifast Team".into(),
            repo_url: "https://github.com/crmne/spotifast".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Theme,
            category: MarketplaceCategory::Themes,
            compat: MarketplaceCompat::FullySupported,
            description: "Deep pine glass surfaces paired with crisp emerald accents, imported through Spotifast's Spicetify color.ini parser.".into(),
            compat_notes: "Applies immediately in Theme Manager; exportable as Spicetify color.ini or Spotifast JSON.".into(),
            preview_style: PreviewStyle::EmeraldTheme,
            preview_image_url: None,
            tags: vec!["color.ini".into(), "dark".into(), "emerald".into()],
            required_permissions: Vec::new(),
            source: PackageSource::BuiltinTheme {
                preset_id: "midnight-emerald".into(),
                color_ini: Some(COLOR_INI_MIDNIGHT_EMERALD.into()),
            },
        },
        MarketplaceEntry {
            id: "theme-nordic-slate".into(),
            name: "Nordic Slate (color.ini)".into(),
            version: "1.0.0".into(),
            author: "Spotifast Team".into(),
            repo_url: "https://github.com/crmne/spotifast".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Theme,
            category: MarketplaceCategory::Themes,
            compat: MarketplaceCompat::FullySupported,
            description: "Arctic slate backdrop with frost-cyan interactive accents imported via Spicetify color.ini.".into(),
            compat_notes: "Works both with Liquid Glass enabled or on standard native Spotifast surfaces.".into(),
            preview_style: PreviewStyle::NordicTheme,
            preview_image_url: None,
            tags: vec!["color.ini".into(), "nord".into(), "slate".into()],
            required_permissions: Vec::new(),
            source: PackageSource::BuiltinTheme {
                preset_id: "nordic-slate".into(),
                color_ini: Some(COLOR_INI_NORDIC_SLATE.into()),
            },
        },
        // 3. High-priority Lyrics & Glass upstream entries (honestly marked Native Equivalent!)
        MarketplaceEntry {
            id: "upstream-liquid-lyrics".into(),
            name: "Liquid Lyrics".into(),
            version: "upstream".into(),
            author: "NMWplays".into(),
            repo_url: "https://github.com/NMWplays/Liquid-Lyrics".into(),
            license: "AGPL-3.0".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Lyrics,
            compat: MarketplaceCompat::NativeEquivalent,
            description: "Apple Music-inspired animated karaoke lyrics with dynamic album-art backdrop and word-by-word highlighting.".into(),
            compat_notes: "Original script depends on Chromium DOM, Web Animations CSS, and AGPL-3.0 code. Use Spotifast's built-in clean-room MIT Native Advanced Lyrics engine (word/syllable sync, feathered glow, 240 Hz VSync, LRCLIB + TTML + Sync Editor).".into(),
            preview_style: PreviewStyle::Karaoke,
            preview_image_url: None,
            tags: vec!["lyrics".into(), "karaoke".into(), "native-equivalent".into()],
            required_permissions: Vec::new(),
            source: PackageSource::NativeOnly(NativeEquivalentTarget::AdvancedLyrics),
        },
        MarketplaceEntry {
            id: "upstream-spicy-lyrics".into(),
            name: "Spicy Lyrics".into(),
            version: "upstream".into(),
            author: "Spikerko".into(),
            repo_url: "https://github.com/Spikerko/spicy-lyrics".into(),
            license: "AGPL-3.0".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Lyrics,
            compat: MarketplaceCompat::NativeEquivalent,
            description: "Rich syllable-synced karaoke presentation with cinema fullscreen view and animated blurred album art.".into(),
            compat_notes: "Original package uses Chromium WebGL/DOM and AGPL-3.0 sources. Spotifast provides a native clean-room MIT equivalent via Advanced Lyrics + Cinema mode.".into(),
            preview_style: PreviewStyle::Karaoke,
            preview_image_url: None,
            tags: vec!["lyrics".into(), "cinema".into(), "native-equivalent".into()],
            required_permissions: Vec::new(),
            source: PackageSource::NativeOnly(NativeEquivalentTarget::AdvancedLyrics),
        },
        MarketplaceEntry {
            id: "upstream-liquify".into(),
            name: "Liquify (Liquid Glass Theme)".into(),
            version: "upstream".into(),
            author: "NMWplays".into(),
            repo_url: "https://github.com/NMWplays/Liquify".into(),
            license: "AGPL-3.0".into(),
            kind: MarketplaceKind::Theme,
            category: MarketplaceCategory::Themes,
            compat: MarketplaceCompat::NativeEquivalent,
            description: "Translucent Liquid Glass shell with floating playback pill, specular refraction borders, and animated album backdrop.".into(),
            compat_notes: "Original theme relies on Chromium CSS backdrop-filter/SVG displacement filters and AGPL-3.0 sources. Spotifast includes a native GPU-shader Liquid Glass Dark/OLED/Light equivalent.".into(),
            preview_style: PreviewStyle::LiquidGlass,
            preview_image_url: None,
            tags: vec!["glass".into(), "theme".into(), "native-equivalent".into()],
            required_permissions: Vec::new(),
            source: PackageSource::NativeOnly(NativeEquivalentTarget::LiquidGlass),
        },
        // 4. Verified upstream Spicetify extensions (live HTTPS download on user click -> approval gate!)
        MarketplaceEntry {
            id: "upstream-play-next".into(),
            name: "Play Next".into(),
            version: "upstream-main".into(),
            author: "Daksh777".into(),
            repo_url: "https://github.com/Daksh777/SpotifyNoControl".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Queue,
            compat: MarketplaceCompat::FullySupported,
            description: "Adds a 'Play Next' item to track and album context menus to insert songs at the front of the queue.".into(),
            compat_notes: "Verified unmodified against Spotifast Phase 0.2/0.4 test corpus via Spicetify.ContextMenu + Platform.PlayerAPI.".into(),
            preview_style: PreviewStyle::QueueBadge,
            preview_image_url: None,
            tags: vec!["queue".into(), "context-menu".into(), "verified".into()],
            required_permissions: vec!["spotify:player:write".into()],
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/Daksh777/SpotifyNoControl/main/playNext.js".into(),
                file_name: "playNext.js".into(),
                expected_sha256: None,
            },
        },
        MarketplaceEntry {
            id: "upstream-wikify".into(),
            name: "Wikify".into(),
            version: "upstream-main".into(),
            author: "CharlieS1103".into(),
            repo_url: "https://github.com/CharlieS1103/spicetify-extensions".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Utilities,
            compat: MarketplaceCompat::PartiallySupported,
            description: "Opens Wikipedia biographies and track articles inside a native modal via Spicetify.CosmosAsync.".into(),
            compat_notes: "UI & modal work natively; requires explicit user grant of 'net:https:en.wikipedia.org' in Extensions Manager -> Permissions and an authenticated Spotify session for catalog lookups.".into(),
            preview_style: PreviewStyle::ModalTool,
            preview_image_url: None,
            tags: vec!["wikipedia".into(), "modal".into(), "cosmos".into()],
            required_permissions: vec!["net:https:en.wikipedia.org".into()],
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/CharlieS1103/spicetify-extensions/main/wikify/wikify.js".into(),
                file_name: "wikify.js".into(),
                expected_sha256: None,
            },
        },
        MarketplaceEntry {
            id: "upstream-volume-percentage".into(),
            name: "Volume Percentage".into(),
            version: "upstream-main".into(),
            author: "OhItsTom".into(),
            repo_url: "https://github.com/OhItsTom/spicetify-extensions".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::UiStatus,
            compat: MarketplaceCompat::FullySupported,
            description: "Displays the exact numeric volume percentage alongside the playback volume bar.".into(),
            compat_notes: "Verified unmodified via Spotifast's semantic `.main-nowPlayingBar-volumeBar` Virtual DOM projection.".into(),
            preview_style: PreviewStyle::PlayerControl,
            preview_image_url: None,
            tags: vec!["volume".into(), "playbar".into(), "verified".into()],
            required_permissions: Vec::new(),
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/OhItsTom/spicetify-extensions/main/volumePercentage/volumePercentage.js".into(),
                file_name: "volumePercentage.js".into(),
                expected_sha256: None,
            },
        },
        MarketplaceEntry {
            id: "upstream-queue-time".into(),
            name: "Queue Time".into(),
            version: "upstream-main".into(),
            author: "OhItsTom".into(),
            repo_url: "https://github.com/OhItsTom/spicetify-extensions".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Queue,
            compat: MarketplaceCompat::FullySupported,
            description: "Shows total remaining time of queued tracks in the Queue view header.".into(),
            compat_notes: "Verified unmodified via Spicetify.Queue + semantic `#queue-panel` header badge.".into(),
            preview_style: PreviewStyle::QueueBadge,
            preview_image_url: None,
            tags: vec!["queue".into(), "duration".into(), "verified".into()],
            required_permissions: Vec::new(),
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/OhItsTom/spicetify-extensions/main/queueTime/queueTime.js".into(),
                file_name: "queueTime.js".into(),
                expected_sha256: None,
            },
        },
        MarketplaceEntry {
            id: "upstream-autoskip-explicit".into(),
            name: "Auto Skip Explicit".into(),
            version: "upstream-main".into(),
            author: "Spicetify Contributors".into(),
            repo_url: "https://github.com/spicetify/cli".into(),
            license: "LGPL-2.1".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Playback,
            compat: MarketplaceCompat::FullySupported,
            description: "Automatically skips tracks tagged as explicit when enabled in the Account Menu.".into(),
            compat_notes: "Verified unmodified (LGPL-2.1 downloaded on demand by user, never bundled into Spotifast binary).".into(),
            preview_style: PreviewStyle::PlayerControl,
            preview_image_url: None,
            tags: vec!["playback".into(), "filter".into(), "verified".into()],
            required_permissions: vec!["spotify:player:write".into()],
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/spicetify/cli/main/Extensions/autoSkipExplicit.js".into(),
                file_name: "autoSkipExplicit.js".into(),
                expected_sha256: None,
            },
        },
        MarketplaceEntry {
            id: "upstream-loopy-loop".into(),
            name: "Loopy Loop".into(),
            version: "upstream-main".into(),
            author: "Spicetify Contributors".into(),
            repo_url: "https://github.com/spicetify/cli".into(),
            license: "LGPL-2.1".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Playback,
            compat: MarketplaceCompat::Unsupported,
            description: "Set A-B loop start and end markers on any track to repeat a section continuously.".into(),
            compat_notes: "Loads safely without crashing, but requires pixel geometry on Spotify Web's .playback-bar__progress-time-elapsed DOM element (backed off / auto-suspended at 0% idle CPU).".into(),
            preview_style: PreviewStyle::PlayerControl,
            preview_image_url: None,
            tags: vec!["loop".into(), "playback".into(), "verified".into()],
            required_permissions: vec!["spotify:player:write".into()],
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/spicetify/cli/main/Extensions/loopyLoop.js".into(),
                file_name: "loopyLoop.js".into(),
                expected_sha256: None,
            },
        },
        MarketplaceEntry {
            id: "upstream-trashbin".into(),
            name: "Trashbin".into(),
            version: "upstream-main".into(),
            author: "Spicetify Contributors".into(),
            repo_url: "https://github.com/spicetify/cli".into(),
            license: "LGPL-2.1".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Playback,
            compat: MarketplaceCompat::FullySupported,
            description: "Skip blacklisted songs and artists automatically with right-click management and LocalStorage persistence.".into(),
            compat_notes: "Verified unmodified via ContextMenu, LocalStorage, and Player events.".into(),
            preview_style: PreviewStyle::PlayerControl,
            preview_image_url: None,
            tags: vec!["blocklist".into(), "playback".into(), "verified".into()],
            required_permissions: vec!["spotify:player:write".into()],
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/spicetify/cli/main/Extensions/trashbin.js".into(),
                file_name: "trashbin.js".into(),
                expected_sha256: None,
            },
        },
        // 5. Partially Supported & Unsupported entries (honest classification!)
        MarketplaceEntry {
            id: "upstream-songstats".into(),
            name: "Song Stats".into(),
            version: "upstream-main".into(),
            author: "CharlieS1103".into(),
            repo_url: "https://github.com/CharlieS1103/spicetify-extensions".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Utilities,
            compat: MarketplaceCompat::PartiallySupported,
            description: "Displays audio features (tempo, key, danceability, energy) for the active track in a modal.".into(),
            compat_notes: "UI & modal work cleanly, but Spotify deprecated /v1/audio-features for standard apps. Spotifast returns an honest 403 diagnostic instead of fabricating metrics.".into(),
            preview_style: PreviewStyle::ModalTool,
            preview_image_url: None,
            tags: vec!["stats".into(), "audio-features".into(), "partial".into()],
            required_permissions: vec!["spotify:catalog:read".into()],
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/CharlieS1103/spicetify-extensions/main/songstats/songstats.js".into(),
                file_name: "songstats.js".into(),
                expected_sha256: None,
            },
        },
        MarketplaceEntry {
            id: "upstream-feature-shuffle".into(),
            name: "Feature Shuffle".into(),
            version: "upstream-main".into(),
            author: "CharlieS1103".into(),
            repo_url: "https://github.com/CharlieS1103/spicetify-extensions".into(),
            license: "MIT".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Playback,
            compat: MarketplaceCompat::PartiallySupported,
            description: "Builds playlists filtered by Spotify audio features (energy, valence, tempo).".into(),
            compat_notes: "Settings UI renders natively, but live /v1/audio-features requests are restricted by Spotify policy and are not mocked in production.".into(),
            preview_style: PreviewStyle::ModalTool,
            preview_image_url: None,
            tags: vec!["shuffle".into(), "audio-features".into(), "partial".into()],
            required_permissions: vec!["spotify:catalog:read".into(), "spotify:playlist:write".into()],
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/CharlieS1103/spicetify-extensions/main/featureshuffle/featureshuffle.js".into(),
                file_name: "featureshuffle.js".into(),
                expected_sha256: None,
            },
        },
        MarketplaceEntry {
            id: "upstream-shuffle-plus".into(),
            name: "Shuffle+".into(),
            version: "upstream-main".into(),
            author: "Spicetify Contributors".into(),
            repo_url: "https://github.com/spicetify/cli".into(),
            license: "LGPL-2.1".into(),
            kind: MarketplaceKind::Extension,
            category: MarketplaceCategory::Queue,
            compat: MarketplaceCompat::Unsupported,
            description: "Fisher-Yates playlist and collection shuffler via internal Spotify sp:// endpoints.".into(),
            compat_notes: "Unsupported: relies on undocumented internal `sp://core-playlist` endpoints blocked by Spotifast's security allowlist.".into(),
            preview_style: PreviewStyle::QueueBadge,
            preview_image_url: None,
            tags: vec!["shuffle".into(), "unsupported".into()],
            required_permissions: Vec::new(),
            source: PackageSource::RemoteHttps {
                url: "https://raw.githubusercontent.com/spicetify/cli/main/Extensions/shuffle+.js".into(),
                file_name: "shuffle+.js".into(),
                expected_sha256: None,
            },
        },
    ]
}
