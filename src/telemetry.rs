//! Anonymous Sentry crash/stability telemetry and 1-click GitHub Issues diagnostics.
//!
//! Zero new Cargo crates: uses existing `reqwest`, `serde`, `serde_json`, `jiff`,
//! `rand`, and `percent-encoding`.
//!
//! Privacy guarantees:
//! - Compile-time DSN only (`option_env!("SPOTIFAST_SENTRY_DSN")`); never hardcoded.
//!   When unset or empty, telemetry is a complete no-op with zero HTTP requests.
//! - Every string is passed through [`scrub_text`] / [`scrub_json`] before writing
//!   `pending_crash.json`, before sending any Sentry envelope, and before building
//!   GitHub Issue diagnostics.
//! - Never includes Spotify usernames, account IDs, OAuth tokens, Client IDs,
//!   currently playing track/artist/playlist names, or raw user proxy URLs.
//! - When `telemetry.enabled == false`, `pending_crash.json` is immediately deleted
//!   with zero HTTP requests and no operational events are emitted.
//! - Network uploads always run asynchronously on the backend runtime using
//!   `effective_non_spotify_proxy()` (never on the UI thread, failing closed when
//!   experimental SNI is probing or failed).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Sentry SDK identifier reported in envelope headers.
pub const SDK_NAME: &str = "spotifast-liquid";
/// Maximum operational telemetry events sent per session (crashes handled separately).
pub const MAX_SESSION_EVENTS: usize = 10;
/// Maximum byte length of a scrubbed panic/error message.
pub const MAX_MESSAGE_BYTES: usize = 2_048;
/// Maximum byte length of a scrubbed panic backtrace.
pub const MAX_BACKTRACE_BYTES: usize = 12 * 1024;
/// Maximum byte length accepted when reading `pending_crash.json` from disk.
pub const MAX_PENDING_CRASH_FILE_BYTES: u64 = 64 * 1024;
/// Maximum total URL length for 1-click GitHub Issues reporting (safe for Windows `ShellExecute`).
pub const MAX_GITHUB_ISSUE_URL_LEN: usize = 1_950;
/// GitHub Issues new-issue endpoint for Spotifast Liquid.
pub const GITHUB_ISSUES_NEW_URL: &str = "https://github.com/bagrat261/spotifast-liquid/issues/new";
/// HTTP timeout for background Sentry uploads.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(8);
/// Upper bound on raw input passed into the scrubber to prevent pathological allocations.
const MAX_SCRUB_INPUT_BYTES: usize = 256 * 1024;

/// RFC 3986 unreserved character set (`ALPHA / DIGIT / "-" / "." / "_" / "~"`).
const RFC3986_QUERY_VALUE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Sensitive JSON object keys whose values are unconditionally redacted by [`scrub_json`].
const SENSITIVE_JSON_KEYS: &[&str] = &[
    "access_token",
    "refresh_token",
    "client_secret",
    "client_id",
    "sp_dc",
    "password",
    "passwd",
    "secret",
    "token",
    "authorization",
    "cookie",
    "set-cookie",
    "proxy",
    "proxy_url",
    "code",
];

/// Sensitive key prefixes matched in URLs/logs/text (`key=value` and `key: value`).
const SENSITIVE_KV_KEYS: &[&str] = &[
    "access_token",
    "refresh_token",
    "client_secret",
    "client_id",
    "sp_dc",
    "password",
    "passwd",
    "secret",
    "token",
];

static PANIC_HOOK_ONCE: Once = Once::new();

/// Returns the compile-time Sentry DSN, if configured and non-empty.
pub fn configured_dsn() -> Option<SentryDsn> {
    let raw = option_env!("SPOTIFAST_SENTRY_DSN")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    SentryDsn::parse(trimmed).ok()
}

/// Parsed Sentry DSN with validated scheme, public key, host, optional port, and project ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentryDsn {
    raw: String,
    scheme: String,
    public_key: String,
    host: String,
    port: Option<u16>,
    project_id: String,
}

impl SentryDsn {
    /// Parses a production Sentry DSN. Strictly requires `https://`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        Self::parse_inner(raw, false)
    }

    /// Parses a Sentry DSN for unit/mock-server tests, additionally allowing `http://`
    /// on loopback hosts (`127.0.0.1`, `localhost`, `[::1]`).
    #[cfg(test)]
    pub fn parse_for_test(raw: &str) -> Result<Self, String> {
        Self::parse_inner(raw, true)
    }

    fn parse_inner(raw: &str, allow_loopback_http: bool) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("empty Sentry DSN".into());
        }
        if trimmed.contains(char::is_whitespace) || trimmed.contains('?') || trimmed.contains('#') {
            return Err("invalid characters in Sentry DSN".into());
        }
        let (scheme, rest) = trimmed
            .split_once("://")
            .ok_or_else(|| "missing scheme in Sentry DSN".to_owned())?;
        let scheme = scheme.to_ascii_lowercase();
        let (authority, path) = rest
            .split_once('/')
            .ok_or_else(|| "missing project ID path in Sentry DSN".to_owned())?;
        let project_id = path.trim_end_matches('/');
        if project_id.is_empty() || !project_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid Sentry project ID".into());
        }

        let (public_key, host_port) = authority
            .split_once('@')
            .ok_or_else(|| "missing public key in Sentry DSN".to_owned())?;
        // Strip optional secret part (`key:secret@host`) — never store or emit secret keys.
        let public_key = public_key
            .split_once(':')
            .map_or(public_key, |(k, _)| k);
        if public_key.is_empty()
            || !public_key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("invalid Sentry public key".into());
        }

        let (host, port) = parse_host_port(host_port)?;
        if host.is_empty() {
            return Err("missing host in Sentry DSN".into());
        }

        match scheme.as_str() {
            "https" => {}
            "http" if allow_loopback_http && is_loopback_host(&host) => {}
            _ => return Err("Sentry DSN must use https://".into()),
        }

        Ok(Self {
            raw: format!("{scheme}://{public_key}@{host_port}/{project_id}"),
            scheme,
            public_key: public_key.to_owned(),
            host,
            port,
            project_id: project_id.to_owned(),
        })
    }

    /// Exact Sentry Envelope ingest endpoint:
    /// `https://<host>[:<port>]/api/<project_id>/envelope/`
    pub fn envelope_url(&self) -> String {
        match self.port {
            Some(port) => format!(
                "{}://{}:{}/api/{}/envelope/",
                self.scheme, self.host, port, self.project_id
            ),
            None => format!(
                "{}://{}/api/{}/envelope/",
                self.scheme, self.host, self.project_id
            ),
        }
    }

    /// Exact `X-Sentry-Auth` header value for envelope submissions.
    pub fn auth_header(&self) -> String {
        self.auth_header_for_version(env!("CARGO_PKG_VERSION"))
    }

    pub fn auth_header_for_version(&self, version: &str) -> String {
        format!(
            "Sentry sentry_version=7, sentry_key={}, sentry_client={SDK_NAME}/{version}",
            self.public_key
        )
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }
}

fn parse_host_port(host_port: &str) -> Result<(String, Option<u16>), String> {
    if host_port.is_empty() {
        return Err("missing host in Sentry DSN".into());
    }
    if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (addr, rest) = after_bracket
            .split_once(']')
            .ok_or_else(|| "unclosed IPv6 host in Sentry DSN".to_owned())?;
        if addr.is_empty() {
            return Err("empty IPv6 host in Sentry DSN".into());
        }
        let port = if rest.is_empty() {
            None
        } else if let Some(port_str) = rest.strip_prefix(':') {
            let p: u16 = port_str
                .parse()
                .map_err(|_| "invalid port in Sentry DSN".to_owned())?;
            if p == 0 {
                return Err("port cannot be 0 in Sentry DSN".into());
            }
            Some(p)
        } else {
            return Err("invalid IPv6 host/port in Sentry DSN".into());
        };
        return Ok((format!("[{addr}]"), port));
    }

    if let Some((host, port_str)) = host_port.rsplit_once(':') {
        let port: u16 = port_str
            .parse()
            .map_err(|_| "invalid port in Sentry DSN".to_owned())?;
        if port == 0 {
            return Err("port cannot be 0 in Sentry DSN".into());
        }
        validate_hostname(host)?;
        Ok((host.to_ascii_lowercase(), Some(port)))
    } else {
        validate_hostname(host_port)?;
        Ok((host_port.to_ascii_lowercase(), None))
    }
}

fn validate_hostname(host: &str) -> Result<(), String> {
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err("invalid host in Sentry DSN".into());
    }
    Ok(())
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// Sentry event severity level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TelemetryLevel {
    Info,
    Warning,
    Error,
    Fatal,
}

impl TelemetryLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Fatal => "fatal",
        }
    }
}

/// Non-identifying runtime feature flags attached as Sentry tags.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryTags {
    /// `"off"` or `"auto"`.
    pub sni_mode: String,
    pub soloist_only: bool,
    pub liquid_glass: bool,
    pub discord_rpc: bool,
}

/// An operational telemetry event queued from the UI thread to the backend runtime.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TelemetryEvent {
    pub enabled: bool,
    pub install_id: String,
    pub level: TelemetryLevel,
    pub category: String,
    pub message: String,
    pub tags: TelemetryTags,
    pub extra: BTreeMap<String, Value>,
}

/// Scrubbed crash report saved to `pending_crash.json` by the panic hook.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingCrash {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub timestamp_unix: f64,
    pub message: String,
    pub location: Option<String>,
    pub backtrace: String,
}

impl PendingCrash {
    /// Short single-line summary safe for GitHub Issues diagnostics.
    pub fn summary(&self) -> String {
        let mut out = scrub_text_capped(&self.message, 256);
        if let Some(loc) = &self.location {
            let loc = scrub_text_capped(loc, 160);
            if !loc.is_empty() {
                out.push_str(&format!(" ({loc})"));
            }
        }
        out
    }

    fn scrubbed(mut self) -> Self {
        self.version = scrub_text_capped(&self.version, 64);
        self.os = scrub_text_capped(&self.os, 32);
        self.arch = scrub_text_capped(&self.arch, 32);
        self.message = scrub_text_capped(&self.message, MAX_MESSAGE_BYTES);
        self.location = self
            .location
            .map(|l| scrub_text_capped(&l, 512))
            .filter(|l| !l.is_empty());
        self.backtrace = scrub_text_capped(&self.backtrace, MAX_BACKTRACE_BYTES);
        self
    }
}

/// Strictly non-PII diagnostic snapshot for 1-click GitHub Issues reports.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiagnosticsSnapshot {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub gpu_adapter: Option<String>,
    pub dedicated_vram_mib: Option<f64>,
    pub shared_gpu_mib: Option<f64>,
    pub sni_mode: String,
    pub sni_status: String,
    pub soloist_only: bool,
    pub liquid_glass: bool,
    pub liquid_karaoke: bool,
    pub discord_rpc: bool,
    pub last_error: Option<String>,
    pub pending_crash: Option<String>,
}

/// Per-session operational event rate limiter (max [`MAX_SESSION_EVENTS`]).
#[derive(Debug, Default)]
pub struct TelemetryLimiter {
    sent: AtomicUsize,
}

impl TelemetryLimiter {
    pub const fn new() -> Self {
        Self {
            sent: AtomicUsize::new(0),
        }
    }

    /// Attempts to consume one slot. Returns `true` if allowed, `false` if capped.
    pub fn try_acquire(&self) -> bool {
        let mut current = self.sent.load(Ordering::Relaxed);
        loop {
            if current >= MAX_SESSION_EVENTS {
                return false;
            }
            match self.sent.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(next) => current = next,
            }
        }
    }

    pub fn count(&self) -> usize {
        self.sent.load(Ordering::Relaxed)
    }
}

/// Generates a random UUID v4 formatted as hyphenated lowercase hex (`8-4-4-4-12`).
pub fn generate_uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

/// Generates a 32-character lowercase hex Sentry `event_id` (UUID v4 without hyphens).
pub fn generate_event_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Validates a persisted installation ID (non-empty ASCII hex/hyphen string, 16..=64 chars).
pub fn is_valid_install_id(id: &str) -> bool {
    let trimmed = id.trim();
    (16..=64).contains(&trimmed.len())
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// Returns `"beta"` when `version` contains a pre-release hyphen (e.g. `0.19.0-liquid.1`),
/// otherwise `"release"`.
pub fn environment_for_version(version: &str) -> &'static str {
    if version.contains('-') {
        "beta"
    } else {
        "release"
    }
}

/// Current Unix timestamp in seconds (fractional).
pub fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// UTF-8 safe truncation to at most `max_bytes`.
pub fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

/// Scrubs PII, credentials, tokens, Spotify URIs, OS home usernames, emails, and proxy
/// credentials from `input`, then safely truncates to `max_bytes` on a UTF-8 boundary.
pub fn scrub_text_capped(input: &str, max_bytes: usize) -> String {
    let scrubbed = scrub_text(input);
    if scrubbed.len() <= max_bytes {
        scrubbed
    } else {
        truncate_utf8(&scrubbed, max_bytes).to_owned()
    }
}

/// Scrubs PII, credentials, tokens, Spotify URIs, OS home usernames, emails, and proxy
/// credentials from `input`.
///
/// Order matters:
/// 1. Proxy URL credentials (`scheme://user:pass@host`) are redacted before email scrubbing.
/// 2. Authorization / Cookie / Set-Cookie headers and `Bearer <token>` values.
/// 3. Sensitive key-value pairs (`access_token`, `refresh_token`, `client_id`, `sp_dc`, `code=...`, etc.).
/// 4. Spotify URIs and `open.spotify.com` links.
/// 5. OS home directory paths (`C:\Users\<name>`, `C:/Users/<name>`, `/home/<name>`, `/Users/<name>`).
/// 6. Email addresses (requiring an alphabetic TLD of >= 2 letters so release strings like
///    `spotifast-liquid@0.19.0-liquid.1` are preserved).
pub fn scrub_text(input: &str) -> String {
    let bounded = if input.len() > MAX_SCRUB_INPUT_BYTES {
        truncate_utf8(input, MAX_SCRUB_INPUT_BYTES)
    } else {
        input
    };
    let s = redact_proxy_url_credentials(bounded);
    let s = redact_headers(&s);
    let s = redact_bearer(&s);
    let s = redact_sensitive_kv(&s);
    let s = redact_spotify_uris(&s);
    let s = redact_home_paths(&s);
    redact_emails(&s)
}

/// Recursively scrubs a JSON value in-place: redacts sensitive keys unconditionally and
/// runs [`scrub_text`] on every string value.
pub fn scrub_json(value: &mut Value) {
    match value {
        Value::String(s) => {
            *s = scrub_text_capped(s, MAX_BACKTRACE_BYTES);
        }
        Value::Array(items) => {
            for item in items {
                scrub_json(item);
            }
        }
        Value::Object(map) => {
            let mut updated = Map::with_capacity(map.len());
            for (key, mut val) in std::mem::take(map) {
                let lower = key.to_ascii_lowercase();
                if SENSITIVE_JSON_KEYS.contains(&lower.as_str()) {
                    val = Value::String("[redacted]".to_owned());
                } else {
                    scrub_json(&mut val);
                }
                updated.insert(scrub_text_capped(&key, 128), val);
            }
            *map = updated;
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn redact_proxy_url_credentials(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(scheme_len) = match_proxy_scheme(&input[i..]) {
            let prefix_end = i + scheme_len;
            let rest = &input[prefix_end..];
            // Find end of authority segment (first '/', '?', '#', whitespace, or quote/delimiter).
            let auth_end = rest
                .find(|c: char| {
                    c.is_whitespace()
                        || matches!(c, '/' | '?' | '#' | '"' | '\'' | ')' | ']' | '}' | ',' | ';')
                })
                .unwrap_or(rest.len());
            let authority = &rest[..auth_end];
            if let Some(at_pos) = authority.rfind('@') {
                out.push_str(&input[i..prefix_end]);
                out.push_str("[redacted-creds]@");
                out.push_str(&authority[at_pos + 1..]);
                i = prefix_end + auth_end;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_proxy_scheme(s: &str) -> Option<usize> {
    const SCHEMES: &[&str] = &[
        "https://",
        "http://",
        "socks5h://",
        "socks5://",
        "socks4a://",
        "socks4://",
    ];
    for scheme in SCHEMES {
        if starts_with_ignore_ascii_case(s, scheme) {
            return Some(scheme.len());
        }
    }
    None
}

fn redact_headers(input: &str) -> String {
    const HEADERS: &[&str] = &["set-cookie", "authorization", "cookie"];
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let mut matched = None;
        let prev_ok = i == 0 || {
            let prev = input[..i].chars().next_back().unwrap();
            !prev.is_ascii_alphanumeric() && prev != '_' && prev != '-'
        };
        if prev_ok {
            for h in HEADERS {
                if starts_with_ignore_ascii_case(&input[i..], h) {
                    let rest = input[i + h.len()..].trim_start_matches(['\\', '"', '\'', ' ', '\t']);
                    if rest.starts_with(':') {
                        matched = Some(input.len() - rest.len() + 1 - i);
                        break;
                    }
                }
            }
        }
        if let Some(len) = matched {
            out.push_str(&input[i..i + len]);
            let mut j = i + len;
            // Skip spaces/tabs immediately after ':'.
            while j < input.len() && matches!(input.as_bytes()[j], b' ' | b'\t') {
                out.push(input.as_bytes()[j] as char);
                j += 1;
            }
            // If quoted value, stop before closing quote; otherwise consume to line/delimiter end.
            let quoted = input.as_bytes().get(j).copied();
            if matches!(quoted, Some(b'"' | b'\'')) {
                let q = quoted.unwrap() as char;
                out.push(q);
                j += 1;
                out.push_str("[redacted]");
                while j < input.len() {
                    let c = input[j..].chars().next().unwrap();
                    if c == q || c == '\r' || c == '\n' {
                        break;
                    }
                    j += c.len_utf8();
                    if c == '\\' && let Some(escaped) = input[j..].chars().next() {
                        j += escaped.len_utf8();
                    }
                }
            } else {
                out.push_str("[redacted]");
                while j < input.len() {
                    let c = input[j..].chars().next().unwrap();
                    if c == '\r' || c == '\n' {
                        break;
                    }
                    j += c.len_utf8();
                }
            }
            i = j;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_bearer(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let prev_ok = i == 0 || {
            let prev = input[..i].chars().next_back().unwrap();
            !prev.is_ascii_alphanumeric() && prev != '_'
        };
        if prev_ok && starts_with_ignore_ascii_case(&input[i..], "bearer") {
            let after_word = i + 6;
            if let Some(ws_len) = leading_inline_ws(&input[after_word..]) {
                let tok_start = after_word + ws_len;
                let tok_end = token_end(input, tok_start);
                if tok_end > tok_start {
                    out.push_str(&input[i..tok_start]);
                    out.push_str("[redacted]");
                    i = tok_end;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_sensitive_kv(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let prev_char = if i == 0 {
            None
        } else {
            input[..i].chars().next_back()
        };
        let prev_is_ident = prev_char.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !prev_is_ident {
            let mut handled = false;
            // Named sensitive keys support both `key=val`, `key: val`, and `"key": "val"`.
            for key in SENSITIVE_KV_KEYS {
                if starts_with_ignore_ascii_case(&input[i..], key) {
                    let after_key = i + key.len();
                    if let Some((prefix_end, val_end)) = match_kv_value(input, after_key) {
                        out.push_str(&input[i..prefix_end]);
                        out.push_str("[redacted]");
                        i = val_end;
                        handled = true;
                        break;
                    }
                }
            }
            // Query/form parameter `code=...` (explicit `=` only, so prose like "exit code: 1" stays readable).
            if !handled
                && starts_with_ignore_ascii_case(&input[i..], "code=")
                && prev_char.is_none_or(|c| {
                    matches!(c, '?' | '&' | ';' | ' ' | '\t' | '\n' | '\r' | '"' | '\'' | '(' | '[')
                })
            {
                let prefix_end = i + 5;
                let val_end = kv_value_end(input, prefix_end);
                out.push_str(&input[i..prefix_end]);
                out.push_str("[redacted]");
                i = val_end;
                continue;
            }
            if handled {
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Matches `=value`, `: value`, `": "value"`, `":"value"`, returning `(value_start, value_end)`.
fn match_kv_value(input: &str, after_key: usize) -> Option<(usize, usize)> {
    let bytes = input.as_bytes();
    let mut j = after_key;
    // Allow optional closing quote if the key was JSON-quoted (`"access_token": "xyz"`).
    if matches!(bytes.get(j), Some(b'"' | b'\'')) {
        j += 1;
    }
    while matches!(bytes.get(j), Some(b' ' | b'\t')) {
        j += 1;
    }
    let sep = *bytes.get(j)?;
    if sep != b'=' && sep != b':' {
        return None;
    }
    j += 1;
    while matches!(bytes.get(j), Some(b' ' | b'\t')) {
        j += 1;
    }
    if j >= bytes.len() {
        return None;
    }
    if matches!(bytes[j], b'"' | b'\'') {
        let q = bytes[j];
        let val_start = j + 1;
        let mut k = val_start;
        while k < bytes.len() {
            if bytes[k] == b'\\' && k + 1 < bytes.len() {
                k += 2;
                continue;
            }
            if bytes[k] == q || bytes[k] == b'\r' || bytes[k] == b'\n' {
                break;
            }
            k += 1;
        }
        if k > val_start {
            Some((val_start, k))
        } else {
            None
        }
    } else {
        let val_end = kv_value_end(input, j);
        if val_end > j {
            Some((j, val_end))
        } else {
            None
        }
    }
}

fn kv_value_end(input: &str, start: usize) -> usize {
    let mut k = start;
    while k < input.len() {
        let c = input[k..].chars().next().unwrap();
        if c.is_whitespace()
            || matches!(c, '&' | ';' | ',' | '"' | '\'' | ')' | ']' | '}' | '#' | '\\')
        {
            break;
        }
        k += c.len_utf8();
    }
    k
}

fn redact_spotify_uris(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let prev_ok = i == 0 || {
            let prev = input[..i].chars().next_back().unwrap();
            !prev.is_ascii_alphanumeric() && prev != '_' && prev != '-'
        };
        if prev_ok && starts_with_ignore_ascii_case(&input[i..], "spotify:") {
            let mut end = i + 8;
            let mut colons = 0;
            while end < input.len() {
                let c = input[end..].chars().next().unwrap();
                if c == ':' {
                    colons += 1;
                    end += 1;
                    continue;
                }
                if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '%' | '.') {
                    end += c.len_utf8();
                } else {
                    break;
                }
            }
            if colons >= 1 && end > i + 8 {
                out.push_str("[redacted-spotify-uri]");
                i = end;
                continue;
            }
        }
        let mut matched = false;
        for prefix in ["https://open.spotify.com", "http://open.spotify.com"] {
            if starts_with_ignore_ascii_case(&input[i..], prefix) {
                let after = i + prefix.len();
                let next_ok = input.as_bytes().get(after).is_none_or(|b| {
                    matches!(
                        b,
                        b'/' | b'?' | b'#' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b')' | b']' | b'}' | b','
                    )
                });
                if next_ok {
                    let mut end = after;
                    while end < input.len() {
                        let c = input[end..].chars().next().unwrap();
                        if c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | '}' | ',' | ';') {
                            break;
                        }
                        end += c.len_utf8();
                    }
                    out.push_str("[redacted-spotify-uri]");
                    i = end;
                    matched = true;
                    break;
                }
            }
        }
        if matched {
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_home_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Windows: `C:\Users\<name>` or `C:/Users/<name>`
        if bytes[i].is_ascii_alphabetic() && bytes.get(i + 1) == Some(&b':') {
            // Debug-formatted paths can contain doubled separators.
            let tail = &input[i + 2..];
            let users = tail.trim_start_matches(['\\', '/']);
            if users.len() < tail.len() && starts_with_ignore_ascii_case(users, "users") {
                let rest = &users[5..];
                let name = rest.trim_start_matches(['\\', '/']);
                if name.len() < rest.len() {
                    let user_start = input.len() - name.len();
                    let user_end = path_segment_end(input, user_start);
                    out.push_str(&input[i..user_start]);
                    out.push_str("[user]");
                    i = user_end;
                    continue;
                }
            }
        }
        // Unix/macOS: `/home/<name>` or `/Users/<name>`
        let prev_ok = i == 0 || {
            let prev = input[..i].chars().next_back().unwrap();
            !prev.is_ascii_alphanumeric() && prev != '_'
        };
        if prev_ok {
            let mut matched = false;
            for prefix in ["/home/", "/Users/"] {
                if starts_with_ignore_ascii_case(&input[i..], prefix) {
                    let user_start = i + prefix.len();
                    let user_end = path_segment_end(input, user_start);
                    if user_end > user_start {
                        out.push_str(&input[i..user_start]);
                        out.push_str("[user]");
                        i = user_end;
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn path_segment_end(input: &str, start: usize) -> usize {
    let mut k = start;
    while k < input.len() {
        let c = input[k..].chars().next().unwrap();
        if matches!(
            c,
            '\\' | '/' | '"' | '\'' | '\r' | '\n' | '\t' | ':' | ';' | ',' | ')' | ']' | '}' | '?' | '#'
        ) {
            break;
        }
        k += c.len_utf8();
    }
    k
}

fn redact_emails(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if let Some(end) = match_email_at(input, i) {
            out.push_str("[redacted-email]");
            i = end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_email_at(input: &str, start: usize) -> Option<usize> {
    if start > 0 {
        let prev = input[..start].chars().next_back()?;
        if is_email_local_char(prev) {
            return None;
        }
    }
    let bytes = input.as_bytes();
    let mut j = start;
    while j < bytes.len() && is_email_local_char(bytes[j] as char) {
        j += 1;
    }
    if j == start || j >= bytes.len() || bytes[j] != b'@' {
        return None;
    }
    let local = &input[start..j];
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return None;
    }
    let domain_start = j + 1;
    let mut k = domain_start;
    while k < bytes.len() {
        let b = bytes[k];
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'.' {
            k += 1;
        } else {
            break;
        }
    }
    if k == domain_start {
        return None;
    }
    let domain = &input[domain_start..k];
    if !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return None;
    }
    // Require an alphabetic TLD of at least 2 ASCII letters so version strings like
    // `spotifast-liquid@0.19.0-liquid.1` are never misclassified as emails.
    let tld = domain.rsplit('.').next()?;
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    Some(k)
}

fn is_email_local_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-')
}

fn starts_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack.len() >= needle.len() && haystack.as_bytes()[..needle.len()].eq_ignore_ascii_case(needle.as_bytes())
}

fn leading_inline_ws(s: &str) -> Option<usize> {
    let mut n = 0;
    for b in s.bytes() {
        if b == b' ' || b == b'\t' {
            n += 1;
        } else {
            break;
        }
    }
    (n > 0).then_some(n)
}

fn token_end(input: &str, start: usize) -> usize {
    let mut k = start;
    while k < input.len() {
        let c = input[k..].chars().next().unwrap();
        if c.is_whitespace()
            || matches!(c, '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '&' | '#')
        {
            break;
        }
        k += c.len_utf8();
    }
    k
}

/// Builds the 3-line newline-separated Sentry Envelope body (`application/x-sentry-envelope`).
pub fn build_envelope(
    dsn: &SentryDsn,
    event_id: &str,
    install_id: &str,
    version: &str,
    level: TelemetryLevel,
    message: &str,
    exception: Option<(&str, &str, Option<&str>)>,
    tags: &TelemetryTags,
    mut extra: Value,
) -> String {
    let sent_at = jiff::Timestamp::now().to_string();
    let timestamp = now_unix_secs();
    let scrubbed_msg = scrub_text_capped(message, MAX_MESSAGE_BYTES);
    scrub_json(&mut extra);

    let header = json!({
        "event_id": event_id,
        "dsn": dsn.raw(),
        "sent_at": sent_at,
        "sdk": {
            "name": SDK_NAME,
            "version": version,
        }
    });
    let item_header = json!({
        "type": "event",
        "content_type": "application/json"
    });

    let mut event = Map::new();
    event.insert("event_id".into(), json!(event_id));
    event.insert("timestamp".into(), json!(timestamp));
    event.insert("platform".into(), json!("native"));
    event.insert("level".into(), json!(level.as_str()));
    event.insert("release".into(), json!(format!("{SDK_NAME}@{version}")));
    event.insert(
        "environment".into(),
        json!(environment_for_version(version)),
    );
    event.insert(
        "user".into(),
        json!({ "id": scrub_text_capped(install_id, 64) }),
    );
    event.insert(
        "tags".into(),
        json!({
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "version": version,
            "sni_mode": scrub_text_capped(&tags.sni_mode, 32),
            "soloist_only": tags.soloist_only.to_string(),
            "liquid_glass": tags.liquid_glass.to_string(),
            "discord_rpc": tags.discord_rpc.to_string(),
        }),
    );
    event.insert("message".into(), json!(scrubbed_msg));

    if let Some((exc_type, exc_value, backtrace)) = exception {
        let mut exc_obj = Map::new();
        exc_obj.insert("type".into(), json!(scrub_text_capped(exc_type, 128)));
        exc_obj.insert(
            "value".into(),
            json!(scrub_text_capped(exc_value, MAX_MESSAGE_BYTES)),
        );
        if let Some(bt) = backtrace {
            let bt_clean = scrub_text_capped(bt, MAX_BACKTRACE_BYTES);
            if !bt_clean.is_empty() {
                event.insert(
                    "extra".into(),
                    merge_backtrace_extra(extra, bt_clean),
                );
            } else {
                event.insert("extra".into(), extra);
            }
        } else {
            event.insert("extra".into(), extra);
        }
        event.insert(
            "exception".into(),
            json!({
                "values": [Value::Object(exc_obj)]
            }),
        );
    } else {
        event.insert("extra".into(), extra);
    }

    format!(
        "{}\n{}\n{}",
        serde_json::to_string(&header).unwrap_or_default(),
        serde_json::to_string(&item_header).unwrap_or_default(),
        serde_json::to_string(&Value::Object(event)).unwrap_or_default(),
    )
}

fn merge_backtrace_extra(mut extra: Value, backtrace: String) -> Value {
    match &mut extra {
        Value::Object(map) => {
            map.insert("backtrace".into(), Value::String(backtrace));
            extra
        }
        _ => json!({ "backtrace": backtrace }),
    }
}

/// Builds a Sentry envelope from a [`PendingCrash`].
pub fn build_crash_envelope(
    dsn: &SentryDsn,
    install_id: &str,
    crash: &PendingCrash,
    tags: &TelemetryTags,
) -> String {
    let crash = crash.clone().scrubbed();
    let event_id = generate_event_id();
    let mut extra = Map::new();
    extra.insert("crash_os".into(), json!(crash.os));
    extra.insert("crash_arch".into(), json!(crash.arch));
    extra.insert("crash_timestamp_unix".into(), json!(crash.timestamp_unix));
    if let Some(loc) = &crash.location {
        extra.insert("location".into(), json!(loc));
    }
    build_envelope(
        dsn,
        &event_id,
        install_id,
        &crash.version,
        TelemetryLevel::Fatal,
        &crash.message,
        Some(("Panic", &crash.message, Some(&crash.backtrace))),
        tags,
        Value::Object(extra),
    )
}

/// Builds a Sentry envelope from an operational [`TelemetryEvent`].
pub fn build_event_envelope(dsn: &SentryDsn, event: &TelemetryEvent) -> String {
    let event_id = generate_event_id();
    let mut extra = Map::new();
    extra.insert(
        "category".into(),
        json!(scrub_text_capped(&event.category, 64)),
    );
    for (k, v) in &event.extra {
        extra.insert(k.clone(), v.clone());
    }
    let mut extra_val = Value::Object(extra);
    scrub_json(&mut extra_val);
    build_envelope(
        dsn,
        &event_id,
        &event.install_id,
        env!("CARGO_PKG_VERSION"),
        event.level,
        &event.message,
        None,
        &event.tags,
        extra_val,
    )
}

static CAPTURE_CRASHES: AtomicBool = AtomicBool::new(false);

/// Apply the user's choice immediately, before asynchronous preference writes.
pub fn set_crash_capture(enabled: bool) {
    CAPTURE_CRASHES.store(enabled && configured_dsn().is_some(), Ordering::Release);
}

/// Installs a chained panic hook that writes a strictly scrubbed `pending_crash.json`
/// to `state_dir`. Safe to call only once; never double-panics.
pub fn install_panic_hook(state_dir: PathBuf) {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if !CAPTURE_CRASHES.load(Ordering::Acquire) {
                    return;
                }
                let raw_msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
                    (*s).to_owned()
                } else if let Some(s) = info.payload().downcast_ref::<String>() {
                    s.clone()
                } else {
                    "non-string panic payload".to_owned()
                };
                let location = info
                    .location()
                    .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
                let backtrace = std::backtrace::Backtrace::force_capture().to_string();
                let crash = PendingCrash {
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                    os: std::env::consts::OS.to_owned(),
                    arch: std::env::consts::ARCH.to_owned(),
                    timestamp_unix: now_unix_secs(),
                    message: raw_msg,
                    location,
                    backtrace,
                }
                .scrubbed();
                let _ = write_pending_crash(&state_dir.join("pending_crash.json"), &crash);
            }));
            prev(info);
        }));
    });
}

/// Atomically writes a scrubbed `pending_crash.json` (best-effort; caller ensures non-UI thread).
pub fn write_pending_crash(path: &Path, crash: &PendingCrash) -> std::io::Result<()> {
    let scrubbed = crash.clone().scrubbed();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = serde_json::to_vec_pretty(&scrubbed)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &body)?;
    std::fs::rename(&tmp, path)
}

/// Handles `pending_crash.json` asynchronously on startup:
/// - If `enabled == false`: immediately deletes `path` with ZERO HTTP requests and returns `None`.
/// - Builds without a DSN discard old reports without attempting upload.
/// - If file is missing: returns `None`.
/// - If file is oversized or malformed: deletes `path` and returns `None`.
/// - If `enabled == true` and `dsn` is `Some`: uploads as a `fatal` Sentry event via `client`;
///   deletes `path` only after a 2xx response.
/// Returns a scrubbed summary of the crash (if any) for diagnostics UI.
pub async fn process_pending_crash(
    path: &Path,
    enabled: bool,
    install_id: &str,
    tags: &TelemetryTags,
    dsn: Option<&SentryDsn>,
    client: Option<&reqwest::Client>,
) -> Option<String> {
    if !enabled || dsn.is_none() {
        let _ = tokio::fs::remove_file(path).await;
        return None;
    }

    let meta = tokio::fs::metadata(path).await.ok()?;
    if meta.len() > MAX_PENDING_CRASH_FILE_BYTES {
        log::warn!("removing oversized pending_crash.json ({} bytes)", meta.len());
        let _ = tokio::fs::remove_file(path).await;
        return None;
    }
    let bytes = tokio::fs::read(path).await.ok()?;
    let crash: PendingCrash = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(err) => {
            log::warn!("removing malformed pending_crash.json: {err}");
            let _ = tokio::fs::remove_file(path).await;
            return None;
        }
    };
    let crash = crash.scrubbed();
    let summary = crash.summary();

    if let (Some(dsn), Some(client)) = (dsn, client) {
        let body = build_crash_envelope(dsn, install_id, &crash, tags);
        match send_envelope(client, dsn, body).await {
            Ok(()) => {
                let _ = tokio::fs::remove_file(path).await;
            }
            Err(err) => {
                log::debug!("deferred pending crash upload: {}", scrub_text(&err));
            }
        }
    }

    Some(summary)
}

/// Sends a single pre-built Sentry envelope over `client` with `application/x-sentry-envelope`.
pub async fn send_envelope(
    client: &reqwest::Client,
    dsn: &SentryDsn,
    body: String,
) -> Result<(), String> {
    let response = client
        .post(dsn.envelope_url())
        .timeout(UPLOAD_TIMEOUT)
        .header(reqwest::header::CONTENT_TYPE, "application/x-sentry-envelope")
        .header("X-Sentry-Auth", dsn.auth_header())
        .body(body)
        .send()
        .await
        .map_err(|err| err.without_url().to_string())?;
    let status = response.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("Sentry rejected envelope with HTTP {}", status.as_u16()))
    }
}

/// Builds a concise, strictly scrubbed Markdown diagnostics block for GitHub Issues.
pub fn build_diagnostics_markdown(snapshot: &DiagnosticsSnapshot) -> String {
    let version = scrub_text_capped(&snapshot.version, 64);
    let os = scrub_text_capped(&snapshot.os, 32);
    let arch = scrub_text_capped(&snapshot.arch, 32);
    let sni_mode = scrub_text_capped(&snapshot.sni_mode, 32);
    let sni_status = scrub_text_capped(&snapshot.sni_status, 180);

    let mut md = String::with_capacity(512);
    md.push_str("### Environment\n");
    md.push_str(&format!("- **Spotifast Liquid:** `{version}`\n"));
    md.push_str(&format!("- **OS / Arch:** `{os}` / `{arch}`\n"));
    if let Some(adapter) = &snapshot.gpu_adapter {
        let adapter = scrub_text_capped(adapter, 96);
        match (snapshot.dedicated_vram_mib, snapshot.shared_gpu_mib) {
            (Some(ded), Some(shared)) => md.push_str(&format!(
                "- **GPU / Process VRAM:** `{adapter}` (dedicated: `{ded:.1} MiB`, shared: `{shared:.1} MiB`)\n"
            )),
            _ => md.push_str(&format!("- **GPU:** `{adapter}`\n")),
        }
    }
    md.push_str(&format!("- **SNI mode:** `{sni_mode}` ({sni_status})\n"));
    md.push_str(&format!(
        "- **Soloist-only:** `{}`\n",
        if snapshot.soloist_only { "yes" } else { "no" }
    ));
    md.push_str(&format!(
        "- **Liquid Glass:** `{}` | **Liquid Karaoke:** `{}` | **Discord RPC:** `{}`\n",
        on_off(snapshot.liquid_glass),
        on_off(snapshot.liquid_karaoke),
        on_off(snapshot.discord_rpc),
    ));
    if let Some(crash) = &snapshot.pending_crash {
        let crash = scrub_text_capped(crash, 300);
        if !crash.is_empty() {
            md.push_str(&format!("\n### Last crash summary\n```\n{crash}\n```\n"));
        }
    }
    if let Some(err) = &snapshot.last_error {
        let err = scrub_text_capped(err, 300);
        if !err.is_empty() {
            md.push_str(&format!("\n### Last error summary\n```\n{err}\n```\n"));
        }
    }
    md
}

/// Builds a pre-filled `https://github.com/bagrat261/spotifast-liquid/issues/new` URL
/// with RFC 3986 percent-encoding and a strict total length cap of [`MAX_GITHUB_ISSUE_URL_LEN`].
pub fn build_github_issue_url(snapshot: &DiagnosticsSnapshot) -> String {
    let version = scrub_text_capped(&snapshot.version, 40);
    let title = format!("[Bug] ({version}): ");
    let encoded_title = encode_query(&title);
    let prefix = format!("{GITHUB_ISSUES_NEW_URL}?title={encoded_title}&body=");

    let mut body = String::from(
        "### What happened?\n\n\n### Steps to reproduce\n1. \n2. \n\n",
    );
    body.push_str(&build_diagnostics_markdown(snapshot));

    let url = format!("{prefix}{}", encode_query(&body));
    if url.len() <= MAX_GITHUB_ISSUE_URL_LEN {
        return url;
    }

    // Drop verbose optional summaries first if the URL would exceed the Windows ShellExecute limit.
    let mut trimmed_snap = snapshot.clone();
    trimmed_snap.last_error = trimmed_snap.last_error.map(|s| scrub_text_capped(&s, 140));
    trimmed_snap.pending_crash = trimmed_snap.pending_crash.map(|s| scrub_text_capped(&s, 140));
    let mut short_body = String::from("### What happened?\n\n\n");
    short_body.push_str(&build_diagnostics_markdown(&trimmed_snap));
    let url = format!("{prefix}{}", encode_query(&short_body));
    if url.len() <= MAX_GITHUB_ISSUE_URL_LEN {
        return url;
    }

    capped_issue_url(prefix, &short_body)
}

/// Search byte offsets, rounding down only when slicing a multibyte character.
fn capped_issue_url(prefix: String, short_body: &str) -> String {
    let mut lo = 0usize;
    let mut hi = short_body.len();
    let mut best = prefix.clone();
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let cut = truncate_utf8(short_body, mid);
        let candidate = format!("{prefix}{}", encode_query(cut));
        if candidate.len() <= MAX_GITHUB_ISSUE_URL_LEN {
            best = candidate;
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }
    best
}

fn encode_query(input: &str) -> String {
    utf8_percent_encode(input, RFC3986_QUERY_VALUE).to_string()
}

fn on_off(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    fn sample_tags() -> TelemetryTags {
        TelemetryTags {
            sni_mode: "auto".into(),
            soloist_only: true,
            liquid_glass: true,
            discord_rpc: true,
        }
    }

    #[test]
    fn dsn_parse_accepts_standard_and_regional_https_dsns() {
        let eu = SentryDsn::parse(
            "https://abcdef0123456789abcdef0123456789@o4512681770287104.ingest.de.sentry.io/4512681774284880",
        )
        .unwrap();
        assert_eq!(
            eu.envelope_url(),
            "https://o4512681770287104.ingest.de.sentry.io/api/4512681774284880/envelope/"
        );
        assert_eq!(
            eu.auth_header_for_version("0.19.0-liquid.1"),
            "Sentry sentry_version=7, sentry_key=abcdef0123456789abcdef0123456789, sentry_client=spotifast-liquid/0.19.0-liquid.1"
        );

        let ported = SentryDsn::parse("https://deadbeef@sentry.example.com:8443/42/").unwrap();
        assert_eq!(ported.port(), Some(8443));
        assert_eq!(ported.project_id(), "42");
        assert_eq!(
            ported.envelope_url(),
            "https://sentry.example.com:8443/api/42/envelope/"
        );
    }

    #[test]
    fn dsn_parse_rejects_http_and_malformed_urls() {
        assert!(SentryDsn::parse("").is_err());
        assert!(SentryDsn::parse("http://127.0.0.1:9000/1").is_err());
        assert!(SentryDsn::parse("http://key@o123.ingest.sentry.io/456").is_err());
        assert!(SentryDsn::parse("https://o123.ingest.sentry.io/456").is_err());
        assert!(SentryDsn::parse("https://key@o123.ingest.sentry.io/abc").is_err());
        assert!(SentryDsn::parse("https://key@o123.ingest.sentry.io/").is_err());
        assert!(SentryDsn::parse("https://key@o123.ingest.sentry.io:0/456").is_err());
        assert!(SentryDsn::parse("https://key@o123.ingest.sentry.io/456?x=1").is_err());
        assert!(SentryDsn::parse("ftp://key@host/123").is_err());
        // Test helper allows loopback HTTP only.
        assert!(SentryDsn::parse_for_test("http://testkey@127.0.0.1:12345/99").is_ok());
        assert!(SentryDsn::parse_for_test("http://testkey@example.com/99").is_err());
    }

    #[test]
    fn envelope_format_is_three_valid_json_lines() {
        let dsn = SentryDsn::parse(
            "https://pub1234@o4512681770287104.ingest.de.sentry.io/4512681774284880",
        )
        .unwrap();
        let id = generate_event_id();
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));

        let body = build_envelope(
            &dsn,
            &id,
            "11111111-2222-4333-8444-555555555555",
            "0.19.0-liquid.1",
            TelemetryLevel::Error,
            "Soloist failed for Bearer secret_tok_999",
            Some(("SoloistError", "Connection reset by alice@example.com", Some("at C:\\Users\\alice\\src\\main.rs:10"))),
            &sample_tags(),
            json!({ "access_token": "tok_xyz", "category": "soloist" }),
        );
        let lines: Vec<&str> = body.split('\n').collect();
        assert_eq!(lines.len(), 3, "envelope must have exactly 3 newline-separated lines");

        let hdr: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(hdr["event_id"], id);
        assert_eq!(hdr["dsn"], dsn.raw());
        assert!(hdr["sent_at"].as_str().unwrap().contains('T'));
        assert_eq!(hdr["sdk"]["name"], SDK_NAME);
        assert_eq!(hdr["sdk"]["version"], "0.19.0-liquid.1");

        let item_hdr: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(item_hdr["type"], "event");
        assert_eq!(item_hdr["content_type"], "application/json");

        let ev: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(ev["event_id"], id);
        assert_eq!(ev["platform"], "native");
        assert_eq!(ev["level"], "error");
        assert_eq!(ev["release"], "spotifast-liquid@0.19.0-liquid.1");
        assert_eq!(ev["environment"], "beta");
        assert_eq!(ev["user"]["id"], "11111111-2222-4333-8444-555555555555");
        assert_eq!(ev["tags"]["sni_mode"], "auto");
        assert_eq!(ev["tags"]["soloist_only"], "true");
        assert_eq!(ev["tags"]["liquid_glass"], "true");
        assert_eq!(ev["tags"]["discord_rpc"], "true");
        assert!(!lines[2].contains("secret_tok_999"));
        assert!(!lines[2].contains("alice@example.com"));
        assert!(!lines[2].contains("tok_xyz"));
        assert!(!lines[2].contains("\\alice\\"));
        assert_eq!(ev["extra"]["access_token"], "[redacted]");
        assert_eq!(ev["extra"]["category"], "soloist");
    }

    #[test]
    fn scrubber_handles_debug_paths_and_quoted_headers() {
        for raw in [
            r"C:\\Users\\Jane Doe\\AppData",
            r"C:\Users\Jane Doe\Music",
            r"/Users/Jane Doe/Documents",
            r#"error: {"authorization": "Basic private_value"}"#,
            r#"{\"authorization\": \"Basic private_value\"}"#,
            r#"{"Cookie": "part=\"private_value\""}"#,
            r#"{\"Set-Cookie\": \"private_value\"}"#,
        ] {
            let safe = scrub_text(raw);
            for private in ["Jane", "Doe", "private_value"] {
                assert!(!safe.contains(private), "{safe}");
            }
        }
    }

    #[test]
    fn dsn_drops_legacy_secret() {
        let dsn = SentryDsn::parse("https://public:private@example.org/42").unwrap();
        assert_eq!(dsn.raw(), "https://public@example.org/42");
    }

    #[test]
    fn scrubber_keeps_unicode_text_and_redacts_proxy_credentials() {
        assert_eq!(scrub_text("123456789Привет 🎵"), "123456789Привет 🎵");
        assert_eq!(
            scrub_text("Сеть: SoCkS5H://test-user:secret@localhost:1080"),
            "Сеть: SoCkS5H://[redacted-creds]@localhost:1080",
        );
    }

    #[test]
    fn scrubber_redacts_all_sensitive_patterns_and_keeps_version_strings() {
        let raw = concat!(
            "release=spotifast-liquid@0.19.0-liquid.1\n",
            "Authorization: Basic dXNlcjpwYXNz\n",
            "Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.abc.def\n",
            "Cookie: sp_dc=AQB_super_secret_cookie; foo=bar\n",
            "Set-Cookie: sessionid=xyz123; HttpOnly\n",
            "https://api.spotify.com/v1/me?access_token=AT_123&refresh_token=RT_456&client_id=CID_789&client_secret=CS_000&code=OAUTH_CODE_999\n",
            "sp_dc=MY_SP_DC password=my_pw passwd=my_pw2 secret=my_sec token=my_tok\n",
            "track=spotify:track:4iV5W9uYEdYUVa79Axb7Rh user=spotify:user:alice123 playlist=spotify:playlist:37i9dQZF1DXcBWIGoYBM5M album=spotify:album:1DFixLWuPkv3KT3TnV35m3\n",
            "link=https://open.spotify.com/track/4iV5W9uYEdYUVa79Axb7Rh?si=abcdef\n",
            "win1=C:\\Users\\JohnDoe\\AppData\\Roaming\\spotifast\\state\n",
            "win2=C:/Users/JaneDoe/Documents/file.txt\n",
            "lin=/home/shama/.config/spotifast\n",
            "mac=/Users/bobsmith/Library/Logs\n",
            "mail=alice.smith+test@example.org\n",
            "proxy1=http://proxyuser:proxypass@127.0.0.1:8080/path\n",
            "proxy2=socks5://socks_u:socks_p@10.0.0.5:1080\n",
            "exit code: 1",
        );
        let scrubbed = scrub_text(raw);

        // Must preserve non-secret metadata & prose.
        assert!(scrubbed.contains("spotifast-liquid@0.19.0-liquid.1"), "version mangled: {scrubbed}");
        assert!(scrubbed.contains("exit code: 1"), "exit code mangled: {scrubbed}");

        // Must NOT contain any secret or PII.
        for forbidden in [
            "dXNlcjpwYXNz",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "AQB_super_secret_cookie",
            "xyz123",
            "AT_123",
            "RT_456",
            "CID_789",
            "CS_000",
            "OAUTH_CODE_999",
            "MY_SP_DC",
            "my_pw",
            "my_pw2",
            "my_sec",
            "my_tok",
            "4iV5W9uYEdYUVa79Axb7Rh",
            "alice123",
            "37i9dQZF1DXcBWIGoYBM5M",
            "1DFixLWuPkv3KT3TnV35m3",
            "open.spotify.com",
            "JohnDoe",
            "JaneDoe",
            "shama",
            "bobsmith",
            "alice.smith+test@example.org",
            "proxyuser",
            "proxypass",
            "socks_u",
            "socks_p",
        ] {
            assert!(!scrubbed.contains(forbidden), "leaked `{forbidden}` in:\n{scrubbed}");
        }

        assert!(scrubbed.contains("C:\\Users\\[user]"));
        assert!(scrubbed.contains("C:/Users/[user]"));
        assert!(scrubbed.contains("/home/[user]"));
        assert!(scrubbed.contains("/Users/[user]"));
        assert!(scrubbed.contains("[redacted-email]"));
        assert!(scrubbed.contains("[redacted-spotify-uri]"));
        assert!(scrubbed.contains("[redacted-creds]@127.0.0.1:8080"));
        assert!(scrubbed.contains("[redacted-creds]@10.0.0.5:1080"));
    }

    #[test]
    fn scrub_json_recurses_and_redacts_keys_and_values() {
        let mut val = json!({
            "nested": {
                "access_token": "secret1",
                "refresh_token": "secret2",
                "client_id": "cid123",
                "sp_dc": "cookie_val",
                "note": "user alice@test.com at C:\\Users\\alice\\file.rs",
            },
            "list": ["spotify:track:abc123", "ok"]
        });
        scrub_json(&mut val);
        assert_eq!(val["nested"]["access_token"], "[redacted]");
        assert_eq!(val["nested"]["refresh_token"], "[redacted]");
        assert_eq!(val["nested"]["client_id"], "[redacted]");
        assert_eq!(val["nested"]["sp_dc"], "[redacted]");
        assert!(!val["nested"]["note"].as_str().unwrap().contains("alice"));
        assert_eq!(val["list"][0], "[redacted-spotify-uri]");
        assert_eq!(val["list"][1], "ok");
    }

    #[test]
    fn github_issue_url_is_encoded_scrubbed_and_length_capped() {
        let snapshot = DiagnosticsSnapshot {
            version: "0.19.0-liquid.1".into(),
            os: "windows".into(),
            arch: "x86_64".into(),
            gpu_adapter: Some("NVIDIA RTX 4090".into()),
            dedicated_vram_mib: Some(24.5),
            shared_gpu_mib: Some(4.2),
            sni_mode: "auto".into(),
            sni_status: "Failed: socks5://bob:pw@127.0.0.1:40000".into(),
            soloist_only: true,
            liquid_glass: true,
            liquid_karaoke: true,
            discord_rpc: true,
            last_error: Some("Bearer supersecret_token alice@example.com ".repeat(80)),
            pending_crash: Some("panic at C:\\Users\\shama\\main.rs:12 ".repeat(80)),
        };

        let md = build_diagnostics_markdown(&snapshot);
        assert!(md.contains("0.19.0-liquid.1"));
        assert!(md.contains("RTX 4090"));
        assert!(!md.contains("supersecret_token"));
        assert!(!md.contains("alice@example.com"));
        assert!(!md.contains("bob:pw"));
        assert!(!md.contains("shama"));

        let url = build_github_issue_url(&snapshot);
        assert!(url.starts_with("https://github.com/bagrat261/spotifast-liquid/issues/new?title="));
        assert!(url.len() <= MAX_GITHUB_ISSUE_URL_LEN, "url len {} > {}", url.len(), MAX_GITHUB_ISSUE_URL_LEN);
        assert!(!url.contains(' '));
        assert!(!url.contains("supersecret_token"));
        assert!(!url.contains("shama"));
        assert!(!url.contains("bob%3Apw"));
    }

    #[test]
    fn issue_url_truncation_advances_inside_multibyte_characters() {
        for ch in ["я", "字", "🎧"] {
            let input = ch.repeat(400);
            let url = capped_issue_url(String::new(), &input);
            let expected = MAX_GITHUB_ISSUE_URL_LEN / encode_query(ch).len();
            assert_eq!(url, encode_query(&ch.repeat(expected)));
        }
    }

    #[test]
    fn rate_limiter_caps_at_ten_events() {
        let limiter = TelemetryLimiter::new();
        for i in 0..MAX_SESSION_EVENTS {
            assert!(limiter.try_acquire(), "event {i} should be allowed");
        }
        assert!(!limiter.try_acquire());
        assert_eq!(limiter.count(), MAX_SESSION_EVENTS);
    }

    #[test]
    fn environment_detects_beta_prerelease() {
        assert_eq!(environment_for_version("0.19.0-liquid.1"), "beta");
        assert_eq!(environment_for_version("0.19.0"), "release");
    }

    async fn spawn_mock_sentry() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_clone = Arc::clone(&requests);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let reqs = Arc::clone(&reqs_clone);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let mut total = 0usize;
                    let mut content_length = None;
                    let mut header_end = None;
                    loop {
                        let Ok(n) = socket.read(&mut buf[total..]).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        total += n;
                        if header_end.is_none()
                            && let Some(pos) = find_subslice(&buf[..total], b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let hdr_str = String::from_utf8_lossy(&buf[..pos]);
                            for line in hdr_str.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.trim().eq_ignore_ascii_case("content-length")
                                {
                                    content_length = v.trim().parse::<usize>().ok();
                                }
                            }
                        }
                        if let Some(h_end) = header_end {
                            let expected = content_length.unwrap_or(0);
                            if total >= h_end + expected {
                                break;
                            }
                        }
                    }
                    let req = String::from_utf8_lossy(&buf[..total]).into_owned();
                    reqs.lock().await.push(req);
                    let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (format!("http://mockpub@127.0.0.1:{}/987654", addr.port()), requests)
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    #[tokio::test]
    async fn pending_crash_uploads_scrubbed_envelope_when_enabled_and_deletes_file() {
        let (dsn_str, received) = spawn_mock_sentry().await;
        let dsn = SentryDsn::parse_for_test(&dsn_str).unwrap();
        let client = crate::http::plain_client();

        let dir = std::env::temp_dir().join(format!("spotifast-telemetry-en-{}", generate_event_id()));
        let _ = std::fs::remove_dir_all(&dir);
        let crash_path = dir.join("pending_crash.json");
        let crash = PendingCrash {
            version: "0.19.0-liquid.1".into(),
            os: "windows".into(),
            arch: "x86_64".into(),
            timestamp_unix: 1_700_000_000.0,
            message: "boom Bearer secret_jwt_token user alice@example.com".into(),
            location: Some("C:\\Users\\alice\\src\\main.rs:42".into()),
            backtrace: "0: spotify:track:4iV5W9uYEdYUVa79Axb7Rh".into(),
        };
        write_pending_crash(&crash_path, &crash).unwrap();
        assert!(crash_path.exists());

        // On-disk file itself must already be scrubbed.
        let disk_json = std::fs::read_to_string(&crash_path).unwrap();
        assert!(!disk_json.contains("secret_jwt_token"));
        assert!(!disk_json.contains("alice@example.com"));
        assert!(!disk_json.contains("\\alice\\"));
        assert!(!disk_json.contains("4iV5W9uYEdYUVa79Axb7Rh"));

        let summary = process_pending_crash(
            &crash_path,
            true,
            "11111111-2222-4333-8444-555555555555",
            &sample_tags(),
            Some(&dsn),
            Some(&client),
        )
        .await;
        assert!(summary.is_some());
        assert!(!crash_path.exists(), "pending_crash.json must be deleted after 2xx upload");

        let reqs = received.lock().await;
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        let lower = req.to_ascii_lowercase();
        assert!(req.starts_with("POST /api/987654/envelope/ HTTP/1.1"), "{req}");
        assert!(lower.contains("content-type: application/x-sentry-envelope"), "{req}");
        assert!(lower.contains("x-sentry-auth: sentry sentry_version=7, sentry_key=mockpub, sentry_client=spotifast-liquid/"), "{req}");
        assert!(!req.contains("secret_jwt_token"));
        assert!(!req.contains("alice@example.com"));
        assert!(!req.contains("4iV5W9uYEdYUVa79Axb7Rh"));

        let body = req.split("\r\n\r\n").nth(1).unwrap();
        let lines: Vec<&str> = body.split('\n').collect();
        assert_eq!(lines.len(), 3);
        let ev: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(ev["level"], "fatal");
        assert_eq!(ev["exception"]["values"][0]["type"], "Panic");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pending_crash_is_deleted_with_zero_requests_when_disabled() {
        let (dsn_str, received) = spawn_mock_sentry().await;
        let dsn = SentryDsn::parse_for_test(&dsn_str).unwrap();
        let client = crate::http::plain_client();

        let dir = std::env::temp_dir().join(format!("spotifast-telemetry-off-{}", generate_event_id()));
        let _ = std::fs::remove_dir_all(&dir);
        let crash_path = dir.join("pending_crash.json");
        let crash = PendingCrash {
            version: "0.19.0-liquid.1".into(),
            os: "windows".into(),
            arch: "x86_64".into(),
            timestamp_unix: 1_700_000_000.0,
            message: "test crash".into(),
            location: None,
            backtrace: String::new(),
        };
        write_pending_crash(&crash_path, &crash).unwrap();
        assert!(crash_path.exists());
        let local = process_pending_crash(&crash_path, true, "local", &sample_tags(), None, Some(&client)).await;
        assert!(local.is_none());
        assert!(!crash_path.exists());
        write_pending_crash(&crash_path, &crash).unwrap();

        let summary = process_pending_crash(
            &crash_path,
            false,
            "11111111-2222-4333-8444-555555555555",
            &sample_tags(),
            Some(&dsn),
            Some(&client),
        )
        .await;
        assert!(summary.is_none());
        assert!(!crash_path.exists(), "pending_crash.json must be deleted when disabled");
        assert_eq!(received.lock().await.len(), 0, "zero HTTP requests allowed when disabled");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn soloist_failure_envelope_keeps_structured_fields_and_scrubs_pii() {
        let dsn = SentryDsn::parse(
            "https://pub1234@o4512681770287104.ingest.de.sentry.io/4512681774284880",
        )
        .unwrap();
        let mut extra = BTreeMap::new();
        extra.insert("error_kind".into(), json!("soloist_failure"));
        extra.insert("retry_index".into(), json!(1));
        extra.insert("was_active_device".into(), json!(true));
        extra.insert("was_playing".into(), json!(false));
        extra.insert("bound_secs".into(), json!(120));
        extra.insert("status_secs".into(), json!(125));
        extra.insert("onboarding_complete".into(), json!(true));
        crate::soloist::FailureDiagnostics {
            failure_kind: "stopped".into(),
            soloist_version: Some("1.4.0.7".into()),
            exit_code: Some(0xc0000005_u32 as i32),
            exit_code_hex: Some("0xc0000005".into()),
            signal: None,
            ran_secs: Some(42),
            api_up: Some(true),
            logged_in: Some(true),
            played: Some(false),
            audio_routed: Some(true),
            early: Some(true),
            trigger: Some("child_exit"),
        }
        .insert_extra(&mut extra);
        // Simulate accidental PII injection to prove the envelope scrubber still blocks it.
        extra.insert("access_token".into(), json!("secret_oauth_token"));
        extra.insert(
            "note".into(),
            json!("C:\\Users\\alice\\AppData spotify:track:4iV5W9uYEdYUVa79Axb7Rh alice@example.com"),
        );

        let ev_body = build_event_envelope(
            &dsn,
            &TelemetryEvent {
                enabled: true,
                install_id: "11111111-2222-4333-8444-555555555555".into(),
                level: TelemetryLevel::Error,
                category: "soloist".into(),
                message: "Stopped".into(),
                tags: sample_tags(),
                extra,
            },
        );
        let lines: Vec<&str> = ev_body.split('\n').collect();
        assert_eq!(lines.len(), 3);
        let ev: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(ev["message"], "Stopped");
        assert_eq!(ev["extra"]["category"], "soloist");
        assert_eq!(ev["extra"]["error_kind"], "soloist_failure");
        assert_eq!(ev["extra"]["failure_kind"], "stopped");
        assert_eq!(ev["extra"]["soloist_version"], "1.4.0.7");
        assert_eq!(ev["extra"]["exit_code"], -1073741819);
        assert_eq!(ev["extra"]["exit_code_hex"], "0xc0000005");
        assert_eq!(ev["extra"]["ran_secs"], 42);
        assert_eq!(ev["extra"]["api_up"], true);
        assert_eq!(ev["extra"]["logged_in"], true);
        assert_eq!(ev["extra"]["played"], false);
        assert_eq!(ev["extra"]["audio_routed"], true);
        assert_eq!(ev["extra"]["early"], true);
        assert_eq!(ev["extra"]["trigger"], "child_exit");
        assert_eq!(ev["extra"]["retry_index"], 1);
        assert_eq!(ev["extra"]["was_active_device"], true);
        assert_eq!(ev["extra"]["bound_secs"], 120);
        assert_eq!(ev["extra"]["access_token"], "[redacted]");
        assert!(!lines[2].contains("secret_oauth_token"));
        assert!(!lines[2].contains("alice@example.com"));
        assert!(!lines[2].contains("4iV5W9uYEdYUVa79Axb7Rh"));
        assert!(!lines[2].contains("\\alice\\"));
    }
}
