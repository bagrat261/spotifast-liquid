//! Security policy, resource quotas, path validation, and SSRF guards for the
//! sandboxed JavaScript extension runtime.

use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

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

/// Returns true if `host` refers to localhost, loopback, link-local, or RFC1918 private space.
pub fn is_private_or_local_host(host: &str) -> bool {
    let h = host.trim_end_matches('.');
    if h.eq_ignore_ascii_case("localhost")
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
    {
        return true;
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    // Carrier-grade NAT 100.64.0.0/10
                    || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    // Unique local fc00::/7 or link-local fe80::/10
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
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
    file_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
        .collect()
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
