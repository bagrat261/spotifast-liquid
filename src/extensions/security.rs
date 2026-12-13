//! Security policy, resource quotas, path validation, and SSRF guards for the
//! sandboxed JavaScript extension runtime.

use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Per-extension resource limits enforced on every isolated QuickJS runtime.
#[derive(Clone, Debug)]
pub struct ResourceLimits {
    /// Hard C-heap limit passed to `rquickjs::Runtime::set_memory_limit`.
    /// Default: 8 MiB per extension.
    pub max_memory_bytes: usize,
    /// Maximum JS call-stack size passed to `rquickjs::Runtime::set_max_stack_size`.
    /// Default: 512 KiB per extension.
    pub max_stack_bytes: usize,
    /// Maximum wall-clock duration allowed for a single synchronous JS evaluation,
    /// event dispatch, or timer callback before `set_interrupt_handler` aborts it.
    pub max_sync_exec: Duration,
    /// Maximum wall-clock duration allowed for draining queued Promise/microtask jobs.
    pub max_microtask_exec: Duration,
    /// Maximum microtasks/Promise callbacks permitted in a single execution turn.
    pub max_microtasks_per_turn: usize,
    /// Maximum host events emitted by a single extension in a single execution turn.
    pub max_events_per_turn: usize,
    /// Maximum concurrent in-flight asynchronous CosmosAsync requests per extension.
    pub max_in_flight_requests_per_ext: usize,
    /// Maximum concurrently scheduled timers (`setTimeout`/`setInterval`) per extension.
    pub max_active_timers: usize,
    /// Minimum repeating interval enforced on `setInterval` to prevent busy-spin DoS.
    pub min_interval_ms: u64,
    /// Maximum cumulative `LocalStorage` bytes writable by a single extension.
    pub max_storage_bytes_per_ext: usize,
    /// Maximum total `LocalStorage` bytes across all extensions.
    pub max_storage_bytes_total: usize,
    /// Consecutive execution timeouts or fatal faults before auto-quarantining an extension.
    pub max_consecutive_faults: u32,
    /// Maximum console log entries retained in memory per extension for UI diagnostics.
    pub max_console_entries: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_memory_bytes: 8 * 1024 * 1024,
            max_stack_bytes: 512 * 1024,
            max_sync_exec: Duration::from_millis(50),
            max_microtask_exec: Duration::from_millis(25),
            max_microtasks_per_turn: 4_096,
            max_events_per_turn: 128,
            max_in_flight_requests_per_ext: 8,
            max_active_timers: 64,
            min_interval_ms: 10,
            max_storage_bytes_per_ext: 2 * 1024 * 1024,
            max_storage_bytes_total: 8 * 1024 * 1024,
            max_consecutive_faults: 5,
            max_console_entries: 100,
        }
    }
}

/// Network access policy enforced on extension `fetch()` / `WebSocket` calls.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NetworkPolicy {
    /// Block all direct network access from JavaScript extensions (default).
    #[default]
    DenyByDefault,
    /// Permit HTTPS-only requests to explicitly allowlisted public hostnames.
    /// Loopback, link-local, RFC1918 private IPs, and non-HTTPS schemes remain blocked.
    HttpsAllowlist(Vec<String>),
}

/// Result of validating an outbound URL against the sandbox network & SSRF policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkDecision {
    Allowed,
    Denied(String),
}

/// Validates a URL requested by an extension against `policy` and SSRF rules.
pub fn validate_network_url(raw_url: &str, policy: &NetworkPolicy) -> NetworkDecision {
    let trimmed = raw_url.trim();
    let lower = trimmed.to_ascii_lowercase();

    if lower.starts_with("file:") || lower.starts_with("data:") || lower.starts_with("javascript:")
    {
        return NetworkDecision::Denied(format!(
            "blocked disallowed URI scheme in '{trimmed}'"
        ));
    }

    match policy {
        NetworkPolicy::DenyByDefault => NetworkDecision::Denied(format!(
            "direct network access denied by default sandbox policy for '{trimmed}'"
        )),
        NetworkPolicy::HttpsAllowlist(allowed_hosts) => {
            if !lower.starts_with("https://") {
                return NetworkDecision::Denied(format!(
                    "only https:// URLs are permitted when allowlisted: '{trimmed}'"
                ));
            }
            let after_scheme = &trimmed[8..];
            let authority = after_scheme
                .split(&['/', '?', '#'][..])
                .next()
                .unwrap_or("");
            if authority.is_empty() || authority.contains('@') {
                return NetworkDecision::Denied(format!(
                    "malformed or credential-bearing authority in '{trimmed}'"
                ));
            }
            let host = extract_host(authority).to_ascii_lowercase();
            if host.is_empty() || is_private_or_local_host(&host) {
                return NetworkDecision::Denied(format!(
                    "SSRF protection blocked private/local host '{host}'"
                ));
            }
            if allowed_hosts
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&host))
            {
                NetworkDecision::Allowed
            } else {
                NetworkDecision::Denied(format!(
                    "host '{host}' is not in the configured HTTPS allowlist"
                ))
            }
        }
    }
}

fn extract_host(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    }
}

/// Capability permissions governing what a sandboxed extension may call via
/// `Spicetify.CosmosAsync`, `Spicetify.GraphQL`, or playback/library mediators.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ExtensionPermission {
    SpotifyCatalogRead,
    SpotifyPlaylistRead,
    SpotifyPlaylistWrite,
    SpotifyLibraryRead,
    SpotifyLibraryWrite,
    SpotifyPlayerWrite,
    ExternalHttps(String),
}

impl ExtensionPermission {
    pub fn as_key(&self) -> String {
        match self {
            Self::SpotifyCatalogRead => "spotify:catalog:read".into(),
            Self::SpotifyPlaylistRead => "spotify:playlist:read".into(),
            Self::SpotifyPlaylistWrite => "spotify:playlist:write".into(),
            Self::SpotifyLibraryRead => "spotify:library:read".into(),
            Self::SpotifyLibraryWrite => "spotify:library:write".into(),
            Self::SpotifyPlayerWrite => "spotify:player:write".into(),
            Self::ExternalHttps(host) => format!("net:https:{}", host.to_ascii_lowercase()),
        }
    }

    pub fn parse_key(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().to_ascii_lowercase();
        match trimmed.as_str() {
            "spotify:catalog:read" => Some(Self::SpotifyCatalogRead),
            "spotify:playlist:read" => Some(Self::SpotifyPlaylistRead),
            "spotify:playlist:write" => Some(Self::SpotifyPlaylistWrite),
            "spotify:library:read" => Some(Self::SpotifyLibraryRead),
            "spotify:library:write" => Some(Self::SpotifyLibraryWrite),
            "spotify:player:write" => Some(Self::SpotifyPlayerWrite),
            _ => trimmed
                .strip_prefix("net:https:")
                .map(str::trim)
                .filter(|h| !h.is_empty() && !is_private_or_local_host(h))
                .map(|h| Self::ExternalHttps(h.to_string())),
        }
    }

    /// Safe read-only Spotify metadata permissions enabled by default when an
    /// extension is enabled by the user. Write scopes and external HTTPS hosts
    /// always require explicit user approval.
    pub fn is_default_allowed(&self) -> bool {
        matches!(
            self,
            Self::SpotifyCatalogRead | Self::SpotifyPlaylistRead | Self::SpotifyLibraryRead
        )
    }

    pub fn human_label(&self) -> String {
        match self {
            Self::SpotifyCatalogRead => "Read Spotify catalog (tracks, albums, artists)".into(),
            Self::SpotifyPlaylistRead => "Read Spotify playlists".into(),
            Self::SpotifyPlaylistWrite => "Create and modify Spotify playlists".into(),
            Self::SpotifyLibraryRead => "Read Liked Songs / library state".into(),
            Self::SpotifyLibraryWrite => "Save or remove Liked Songs".into(),
            Self::SpotifyPlayerWrite => "Control playback and queue".into(),
            Self::ExternalHttps(host) => format!("External HTTPS requests to {host}"),
        }
    }
}

/// Optional JSON manifest (`<stem>.manifest.json`) accompanying a `.js` extension.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExtensionManifestFile {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// Parsed metadata & SHA-256 provenance for a discovered or pending `.js` extension.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionMetadata {
    pub name: String,
    pub author: String,
    pub description: String,
    pub version: String,
    pub source_bytes: usize,
    pub source_sha256: String,
    pub declared_permissions: Vec<String>,
}

/// Parses Spicetify comment headers (`// NAME:`, `// AUTHOR:`, `// DESCRIPTION:`,
/// `// VERSION:`, `// PERMISSIONS:`) plus optional companion `<stem>.manifest.json`.
pub fn parse_extension_metadata(path: &Path, source: &str) -> ExtensionMetadata {
    let mut meta = ExtensionMetadata {
        name: path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("extension")
            .to_string(),
        source_bytes: source.len(),
        source_sha256: {
            let digest = Sha256::digest(source.as_bytes());
            digest.iter().map(|b| format!("{b:02x}")).collect()
        },
        ..Default::default()
    };

    let mut perms = BTreeSet::new();
    for line in source.lines().take(40) {
        let trimmed = line.trim().trim_start_matches("//").trim_start_matches('*').trim();
        if let Some(v) = trimmed.strip_prefix("NAME:").or_else(|| trimmed.strip_prefix("@name ")) {
            let v = v.trim();
            if !v.is_empty() {
                meta.name = v.to_string();
            }
        } else if let Some(v) = trimmed
            .strip_prefix("AUTHOR:")
            .or_else(|| trimmed.strip_prefix("AUTHORS:"))
            .or_else(|| trimmed.strip_prefix("@author "))
        {
            let v = v.trim();
            if !v.is_empty() {
                meta.author = v.to_string();
            }
        } else if let Some(v) = trimmed
            .strip_prefix("DESCRIPTION:")
            .or_else(|| trimmed.strip_prefix("@description "))
        {
            let v = v.trim();
            if !v.is_empty() {
                meta.description = v.to_string();
            }
        } else if let Some(v) = trimmed
            .strip_prefix("VERSION:")
            .or_else(|| trimmed.strip_prefix("@version "))
        {
            let v = v.trim();
            if !v.is_empty() {
                meta.version = v.to_string();
            }
        } else if let Some(v) = trimmed
            .strip_prefix("PERMISSIONS:")
            .or_else(|| trimmed.strip_prefix("@permissions "))
        {
            for token in v.split(',') {
                if let Some(p) = ExtensionPermission::parse_key(token) {
                    perms.insert(p.as_key());
                }
            }
        }
    }

    // Load optional companion `<stem>.manifest.json` next to the `.js` file.
    let manifest_path = path.with_extension("manifest.json");
    if let Ok(raw) = std::fs::read_to_string(&manifest_path)
        && let Ok(mf) = serde_json::from_str::<ExtensionManifestFile>(&raw)
    {
        if let Some(n) = mf.name.filter(|s| !s.trim().is_empty()) {
            meta.name = n;
        }
        if let Some(a) = mf.author.filter(|s| !s.trim().is_empty()) {
            meta.author = a;
        }
        if let Some(d) = mf.description.filter(|s| !s.trim().is_empty()) {
            meta.description = d;
        }
        if let Some(v) = mf.version.filter(|s| !s.trim().is_empty()) {
            meta.version = v;
        }
        for p in mf.permissions {
            if let Some(parsed) = ExtensionPermission::parse_key(&p) {
                perms.insert(parsed.as_key());
            }
        }
    }

    meta.declared_permissions = perms.into_iter().collect();
    meta
}

/// Checks whether a single resolved IP address is globally routable (not private/loopback/link-local/metadata).
pub fn is_ip_private_or_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                // Carrier-grade NAT 100.64.0.0/10
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
                // 0.0.0.0/8 "this network"
                || v4.octets()[0] == 0
                // Benchmark / reserved 198.18.0.0/15 & 240.0.0.0/4
                || (v4.octets()[0] == 198 && (v4.octets()[1] & 0xfe) == 18)
                || v4.octets()[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_ip_private_or_local(IpAddr::V4(mapped_v4));
            }
            let seg = v6.segments();
            // Deprecated IPv4-compatible IPv6 (::w.x.y.z)
            if seg[0..6] == [0, 0, 0, 0, 0, 0] && (seg[6] != 0 || seg[7] > 1) {
                let compat = std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8,
                    (seg[6] & 0xff) as u8,
                    (seg[7] >> 8) as u8,
                    (seg[7] & 0xff) as u8,
                );
                return is_ip_private_or_local(IpAddr::V4(compat));
            }
            // NAT64 well-known prefix 64:ff9b::/96 embedding an IPv4 address
            if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6] == [0, 0, 0, 0] {
                let embedded = std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8,
                    (seg[6] & 0xff) as u8,
                    (seg[7] >> 8) as u8,
                    (seg[7] & 0xff) as u8,
                );
                return is_ip_private_or_local(IpAddr::V4(embedded));
            }
            // 6to4 prefix 2002::/16 embedding an IPv4 address
            if seg[0] == 0x2002 {
                let embedded = std::net::Ipv4Addr::new(
                    (seg[1] >> 8) as u8,
                    (seg[1] & 0xff) as u8,
                    (seg[2] >> 8) as u8,
                    (seg[2] & 0xff) as u8,
                );
                if is_ip_private_or_local(IpAddr::V4(embedded)) {
                    return true;
                }
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // Unique local fc00::/7 or link-local fe80::/10 or site-local fec0::/10
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
                || (seg[0] & 0xffc0) == 0xfec0
                // Documentation 2001:db8::/32 & discard-only 100::/64
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)
                || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0)
        }
    }
}

/// Resolves `(host, port)` via system DNS and rejects if ANY returned IP is non-global.
pub fn resolve_and_validate_ssrf(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    if host.is_empty() || is_private_or_local_host(host) {
        return Err(format!("SSRF protection blocked private/local host '{host}'"));
    }
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for '{host}': {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("DNS resolution returned no addresses for '{host}'"));
    }
    for addr in &addrs {
        if is_ip_private_or_local(addr.ip()) {
            return Err(format!(
                "SSRF protection blocked host '{host}' resolving to private/local IP {}",
                addr.ip()
            ));
        }
    }
    Ok(addrs)
}

/// Returns true if `host` refers to localhost, loopback, link-local, or RFC1918 private space.
pub fn is_private_or_local_host(host: &str) -> bool {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
    if h.is_empty()
        || h.eq_ignore_ascii_case("localhost")
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h.ends_with(".home.arpa")
    {
        return true;
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return is_ip_private_or_local(ip);
    }
    false
}

/// Safely resolves extension `.js` files strictly inside `dir` (no traversal, no non-JS files).
pub fn discover_extension_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let canonical_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_js = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("js"));
        if !is_js {
            continue;
        }
        // Reject symlinks or paths escaping the configured extensions directory.
        if let Ok(canon) = std::fs::canonicalize(&path)
            && canon.starts_with(&canonical_dir)
            && !path
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// Validates that a relative extension ID contains no path separators or traversal components.
pub fn sanitize_extension_id(file_name: &str) -> String {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
        .collect();
    cleaned.trim_start_matches('.').replace("..", ".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_policy_denies_by_default_and_blocks_ssrf() {
        assert!(matches!(
            validate_network_url("https://api.spotify.com/v1/me", &NetworkPolicy::DenyByDefault),
            NetworkDecision::Denied(_)
        ));
        let allow = NetworkPolicy::HttpsAllowlist(vec![
            "en.wikipedia.org".into(),
            "127.0.0.1".into(),
            "localhost".into(),
        ]);
        assert_eq!(
            validate_network_url("https://en.wikipedia.org/w/api.php", &allow),
            NetworkDecision::Allowed
        );
        assert!(matches!(
            validate_network_url("http://en.wikipedia.org/w/api.php", &allow),
            NetworkDecision::Denied(_)
        ));
        assert!(matches!(
            validate_network_url("https://127.0.0.1:8080/secret", &allow),
            NetworkDecision::Denied(_)
        ));
        assert!(matches!(
            validate_network_url("https://localhost/admin", &allow),
            NetworkDecision::Denied(_)
        ));
        assert!(matches!(
            validate_network_url("https://169.254.169.254/latest/meta-data", &allow),
            NetworkDecision::Denied(_)
        ));
        assert!(matches!(
            validate_network_url("file:///C:/Windows/win.ini", &allow),
            NetworkDecision::Denied(_)
        ));
    }
}
