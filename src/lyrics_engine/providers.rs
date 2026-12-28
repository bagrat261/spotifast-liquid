//! Unified automatic lyrics provider architecture (Phase 0.4).
//!
//! Clean-room MIT multi-provider resolver supporting:
//! - User local edits / imported files (`UserEdits`, never overwrites provider originals)
//! - Local sidecar `.ttml`/`.elrc`/`.lrc`/`.txt`, local lyrics library folder, and embedded audio tags (`LocalFiles`)
//! - User-authenticated Spotify playback session lyrics (`SpotifySession`, supporting authentic `SYLLABLE_SYNCED`,
//!   `LINE_SYNCED`, and `UNSYNCED` without ever exposing Spotify OAuth tokens to third-party providers or JS)
//! - Permitted open public LRCLIB API (`https://lrclib.net/api`) with descriptive `User-Agent`, polite rate-limit
//!   handling, metadata + duration matching, instrumental detection, and native Enhanced LRC `<mm:ss.xx>` parsing
//! - Optional user-configured HTTPS-only LRCLIB-compatible custom endpoint (`CustomLrclib`, disabled by default)
//!
//! Strict invariants:
//! - NEVER fabricates word-level timestamps from line-level sources.
//! - NEVER exposes Spotify credentials or OAuth tokens to external lyrics providers.
//! - Negative-result caching ONLY stores clean misses (never transient network errors).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::cache::{BoundedLyricsCache, CacheLookup, UserLyricsStore};
use super::parsers::{LyricsFormatHint, parse_auto, parse_lrc_or_elrc, parse_plain};
use super::{
    DuetSide, LyricLine, LyricSyllable, LyricWord, LyricsSource, SyncedLyrics, TimingPrecision,
    VocalRole, load_local_sidecar_lyrics,
};

/// Default LRCLIB public REST endpoint.
pub const DEFAULT_LRCLIB_API: &str = "https://lrclib.net/api";
/// Descriptive client User-Agent requested by LRCLIB API guidelines.
pub const LYRICS_USER_AGENT: &str =
    concat!("Spotifast/", env!("CARGO_PKG_VERSION"), " (https://spotifast.rocks)");
/// Per-request HTTP timeout for third-party lyrics lookups.
const PROVIDER_HTTP_TIMEOUT: Duration = Duration::from_secs(6);
/// Hard upper bound on a single third-party HTTP response body (512 KiB).
const MAX_PROVIDER_BODY_BYTES: usize = 512 * 1024;
/// Maximum Retry-After we will politely wait during a single track lookup.
const MAX_POLITE_RETRY_WAIT: Duration = Duration::from_secs(3);

/// Supported lyrics providers in Spotifast's unified resolver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricsProviderKind {
    UserEdits,
    LocalFiles,
    SpotifySession,
    Lrclib,
    CustomLrclib,
}

impl LyricsProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::UserEdits => "User Edits & Imports",
            Self::LocalFiles => "Local Files & Tags",
            Self::SpotifySession => "Spotify Session",
            Self::Lrclib => "LRCLIB (lrclib.net)",
            Self::CustomLrclib => "Custom LRCLIB Server",
        }
    }

    pub fn attribution(self) -> &'static str {
        match self {
            Self::UserEdits => "Local User Edit / Import",
            Self::LocalFiles => "Local Audio File / Sidecar",
            Self::SpotifySession => "Spotify (Authorized Session)",
            Self::Lrclib => "LRCLIB Community Database (lrclib.net)",
            Self::CustomLrclib => "User-Configured LRCLIB Endpoint",
        }
    }

    pub fn to_lyrics_source(self) -> LyricsSource {
        match self {
            Self::UserEdits => LyricsSource::UserImport,
            Self::LocalFiles => LyricsSource::LocalSidecarFile,
            Self::SpotifySession => LyricsSource::SpotifySession,
            Self::Lrclib => LyricsSource::Lrclib,
            Self::CustomLrclib => LyricsSource::CustomLrclib,
        }
    }

    pub fn default_priority() -> Vec<Self> {
        vec![
            Self::UserEdits,
            Self::LocalFiles,
            Self::SpotifySession,
            Self::Lrclib,
        ]
    }

    pub fn all_known() -> &'static [Self] {
        &[
            Self::UserEdits,
            Self::LocalFiles,
            Self::SpotifySession,
            Self::Lrclib,
            Self::CustomLrclib,
        ]
    }
}

/// Configurable policy for automatic multi-provider lyrics retrieval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsProviderConfig {
    /// Automatically retrieve lyrics as soon as a new track starts playing (online sessions only).
    pub auto_fetch_on_track_start: bool,
    /// Ordered priority list of providers to try.
    pub provider_order: Vec<LyricsProviderKind>,
    /// Subset of providers currently enabled.
    pub enabled_providers: Vec<LyricsProviderKind>,
    /// When `true`, if an earlier provider returns only Plain or Line-synced lyrics, continue
    /// checking subsequent enabled providers in case one offers authentic Word/Syllable timing.
    pub prefer_authentic_word_sync: bool,
    /// Preferred duration match tolerance in seconds (`2..=60`).
    pub duration_tolerance_secs: u32,
    /// Optional user folder containing local `.ttml` / `.elrc` / `.lrc` / `.txt` files.
    pub local_lyrics_dir: Option<PathBuf>,
    /// Optional HTTPS-only LRCLIB-compatible custom endpoint (disabled unless CustomLrclib is enabled).
    pub custom_lrclib_url: Option<String>,
}

impl Default for LyricsProviderConfig {
    fn default() -> Self {
        Self {
            auto_fetch_on_track_start: true,
            provider_order: LyricsProviderKind::default_priority(),
            enabled_providers: LyricsProviderKind::default_priority(),
            prefer_authentic_word_sync: true,
            duration_tolerance_secs: 12,
            local_lyrics_dir: None,
            custom_lrclib_url: None,
        }
    }
}

impl LyricsProviderConfig {
    pub fn sanitize(&mut self) {
        self.duration_tolerance_secs = self.duration_tolerance_secs.clamp(2, 60);
        if self.provider_order.is_empty() {
            self.provider_order = LyricsProviderKind::default_priority();
        }
        // Deduplicate while preserving order
        let mut seen = Vec::new();
        for p in self.provider_order.drain(..) {
            if !seen.contains(&p) {
                seen.push(p);
            }
        }
        for &known in LyricsProviderKind::all_known() {
            if !seen.contains(&known) {
                seen.push(known);
            }
        }
        self.provider_order = seen;
        if let Some(url) = &self.custom_lrclib_url {
            let trimmed = url.trim();
            if trimmed.is_empty() {
                self.custom_lrclib_url = None;
            }
        }
    }

    pub fn is_enabled(&self, provider: LyricsProviderKind) -> bool {
        self.enabled_providers.contains(&provider)
    }

    pub fn set_enabled(&mut self, provider: LyricsProviderKind, enabled: bool) {
        if enabled {
            if !self.enabled_providers.contains(&provider) {
                self.enabled_providers.push(provider);
            }
        } else {
            self.enabled_providers.retain(|&p| p != provider);
        }
    }

    pub fn move_up(&mut self, provider: LyricsProviderKind) {
        if let Some(pos) = self.provider_order.iter().position(|&p| p == provider)
            && pos > 0
        {
            self.provider_order.swap(pos, pos - 1);
        }
    }

    pub fn move_down(&mut self, provider: LyricsProviderKind) {
        if let Some(pos) = self.provider_order.iter().position(|&p| p == provider)
            && pos + 1 < self.provider_order.len()
        {
            self.provider_order.swap(pos, pos + 1);
        }
    }
}

/// Outcome of a single provider attempt recorded for transparent diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttemptStatus {
    Hit(TimingPrecision),
    Instrumental,
    Miss,
    Skipped(String),
    Error(String),
}

/// Diagnostic record for one provider queried during a track lookup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderAttempt {
    pub provider: LyricsProviderKind,
    pub status: AttemptStatus,
    pub latency_ms: u32,
    pub match_score: Option<i32>,
    pub duration_delta_ms: Option<i32>,
    pub note: Option<String>,
}

/// Complete attribution and diagnostic report for a track's lyrics lookup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsLookupReport {
    pub track_uri: String,
    pub selected_provider: Option<LyricsProviderKind>,
    pub selected_precision: Option<TimingPrecision>,
    pub attribution: Option<String>,
    pub instrumental: bool,
    pub from_cache: bool,
    pub negative_cache_hit: bool,
    pub attempts: Vec<ProviderAttempt>,
}

impl LyricsLookupReport {
    pub fn summary_badge(&self) -> String {
        if self.instrumental {
            let src = self
                .selected_provider
                .map(|p| p.label())
                .unwrap_or("Detected");
            return format!("Instrumental · {src}");
        }
        let Some(provider) = self.selected_provider else {
            return if self.negative_cache_hit {
                "No lyrics (cached)".into()
            } else {
                "No lyrics found".into()
            };
        };
        let prec = match self.selected_precision.unwrap_or(TimingPrecision::Plain) {
            TimingPrecision::Syllable => "Syllable-synced",
            TimingPrecision::Word => "Word-synced",
            TimingPrecision::Line => "Line-synced",
            TimingPrecision::Plain => "Plain text",
        };
        let cache_tag = if self.from_cache { " (cached)" } else { "" };
        format!("{prec} · {}{cache_tag}", provider.label())
    }
}

/// Input parameters for a unified multi-provider lyrics lookup.
#[derive(Clone, Debug)]
pub struct LyricsLookupInput {
    pub uri: String,
    pub query: crate::lyrics::Query,
    pub local_file: Option<PathBuf>,
    pub config: LyricsProviderConfig,
    /// Bypass positive/negative cache (used on explicit Retry or after reverting user edits).
    pub bypass_cache: bool,
}

/// Final resolved output from the unified provider pipeline.
#[derive(Clone, Debug)]
pub struct LyricsLookupOutcome {
    pub lyrics: Option<SyncedLyrics>,
    /// Preserved original provider lyrics when `UserEdits` overrode them (enables non-destructive revert).
    pub provider_original: Option<SyncedLyrics>,
    pub offset_ms: i32,
    pub report: LyricsLookupReport,
    /// Non-empty only when all providers failed due to transient errors and no fallback succeeded.
    pub fatal_error: Option<String>,
}

/// Builds a token-free HTTP client dedicated to third-party lyrics providers.
/// Never carries Spotify OAuth headers, cookies, or session credentials.
pub fn build_lyrics_http_client() -> Result<reqwest::Client, String> {
    build_lyrics_http_client_with_proxy(&crate::settings::ProxyConfig::System)
}

/// Builds a token-free HTTP client for third-party lyrics providers following Spotifast's
/// configured proxy policy (`Off`, `System`, `HTTP`, `SOCKS5`, failing closed on `Invalid`).
/// Never carries Spotify OAuth headers, cookies, or session credentials.
pub fn build_lyrics_http_client_with_proxy(
    proxy: &crate::settings::ProxyConfig,
) -> Result<reqwest::Client, String> {
    crate::http::apply_proxy(crate::http::plain_builder(), proxy)?
        .user_agent(LYRICS_USER_AGENT)
        .timeout(PROVIDER_HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .map_err(|e| format!("failed to build lyrics HTTP client: {}", e.without_url()))
}

/// Parses Spotify's authenticated `color-lyrics` JSON response into rich `SyncedLyrics`.
///
/// Supports authentic `SYLLABLE_SYNCED` (when Spotify supplies per-line `syllables` arrays),
/// `LINE_SYNCED`, and `UNSYNCED` responses. Never fabricates word/syllable timestamps.
pub fn parse_spotify_rich_lyrics(json: &serde_json::Value) -> Option<SyncedLyrics> {
    let lyrics = json.get("lyrics")?;
    let sync_type = lyrics
        .get("syncType")
        .and_then(|v| v.as_str())
        .unwrap_or("UNSYNCED");
    let raw_lines = lyrics.get("lines")?.as_array()?;
    let mut lines: Vec<LyricLine> = Vec::with_capacity(raw_lines.len());
    let mut has_authentic_syllables = false;

    for item in raw_lines {
        let text = item
            .get("words")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if text.is_empty() || text == "\u{266a}" {
            continue;
        }
        let start_ms = parse_json_ms(item.get("startTimeMs")).filter(|_| sync_type != "UNSYNCED");
        let end_ms = parse_json_ms(item.get("endTimeMs"))
            .filter(|&e| start_ms.is_none_or(|s| e > s));

        // Authentic Spotify syllable/word spans (present only on SYLLABLE_SYNCED tracks)
        let mut words: Vec<LyricWord> = Vec::new();
        if let Some(syl_arr) = item.get("syllables").and_then(|v| v.as_array())
            && !syl_arr.is_empty()
        {
            for syl in syl_arr {
                let s_start = match parse_json_ms(syl.get("startTimeMs")) {
                    Some(ms) => ms,
                    None => continue,
                };
                let s_end = parse_json_ms(syl.get("endTimeMs"));
                let num_chars = syl
                    .get("numChars")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                if let Some(syl_text) = syl.get("text").and_then(|v| v.as_str())
                    && !syl_text.is_empty()
                {
                    let trimmed = syl_text.trim_end();
                    let trailing_space = syl_text.ends_with(' ');
                    words.push(LyricWord {
                        text: trimmed.to_string(),
                        start_ms: s_start,
                        end_ms: s_end,
                        trailing_space,
                        syllables: vec![LyricSyllable {
                            text: trimmed.to_string(),
                            start_ms: s_start,
                            end_ms: s_end,
                        }],
                    });
                    has_authentic_syllables = true;
                } else if let Some(n) = num_chars {
                    // Character-slice syllable format used by newer color-lyrics payloads
                    let offset: usize = words
                        .iter()
                        .map(|w| w.text.chars().count() + usize::from(w.trailing_space))
                        .sum();
                    let slice: String = text.chars().skip(offset).take(n).collect();
                    if !slice.is_empty() {
                        let trailing_space = slice.ends_with(' ');
                        let trimmed = slice.trim_end().to_string();
                        if !trimmed.is_empty() {
                            words.push(LyricWord {
                                text: trimmed.clone(),
                                start_ms: s_start,
                                end_ms: s_end,
                                trailing_space,
                                syllables: vec![LyricSyllable {
                                    text: trimmed,
                                    start_ms: s_start,
                                    end_ms: s_end,
                                }],
                            });
                            has_authentic_syllables = true;
                        }
                    }
                }
            }
        }

        lines.push(LyricLine {
            start_ms,
            end_ms,
            text: text.to_string(),
            words,
            role: VocalRole::Lead,
            duet: DuetSide::Left,
            romanized: None,
            translation: None,
            furigana: Vec::new(),
            is_rtl: crate::bidi::is_rtl(text),
        });
    }

    if lines.is_empty() {
        return None;
    }

    // Fill missing line end_ms from subsequent line's start_ms
    for i in 0..lines.len().saturating_sub(1) {
        if lines[i].end_ms.is_none()
            && let (Some(cur), Some(next)) = (lines[i].start_ms, lines[i + 1].start_ms)
            && next > cur
        {
            lines[i].end_ms = Some(next);
        }
    }

    let precision = if has_authentic_syllables {
        TimingPrecision::Syllable
    } else if sync_type != "UNSYNCED" && lines.iter().all(|l| l.start_ms.is_some()) {
        TimingPrecision::Line
    } else {
        TimingPrecision::Plain
    };

    let mut doc = SyncedLyrics {
        lines,
        interludes: Vec::new(),
        precision,
        instrumental: false,
        source: LyricsSource::SpotifySession,
        offset_ms: 0,
        language: None,
    };
    doc.recompute_interludes();
    doc.annotate_language();
    Some(doc)
}

fn parse_json_ms(val: Option<&serde_json::Value>) -> Option<u32> {
    let v = val?;
    v.as_str()
        .and_then(|s| s.parse::<u32>().ok())
        .or_else(|| v.as_u64().and_then(|n| u32::try_from(n).ok()))
}

/// LRCLIB API JSON record structure.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LrclibRecord {
    #[serde(default)]
    pub track_name: String,
    #[serde(default)]
    pub artist_name: String,
    #[serde(default)]
    pub album_name: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub instrumental: bool,
    #[serde(default)]
    pub synced_lyrics: Option<String>,
    #[serde(default)]
    pub plain_lyrics: Option<String>,
}

impl LrclibRecord {
    /// Converts an LRCLIB record into rich `SyncedLyrics` preserving authentic Enhanced LRC
    /// `<mm:ss.xx>` word timestamps when present, and NEVER fabricating word timing otherwise.
    pub fn to_synced_lyrics(&self, source: LyricsSource) -> Option<SyncedLyrics> {
        if self.instrumental {
            return Some(SyncedLyrics {
                lines: Vec::new(),
                interludes: Vec::new(),
                precision: TimingPrecision::Plain,
                instrumental: true,
                source,
                offset_ms: 0,
                language: None,
            });
        }
        if let Some(synced) = self.synced_lyrics.as_deref()
            && !synced.trim().is_empty()
            && let Some(mut parsed) = parse_lrc_or_elrc(synced, source)
        {
            if is_instrumental_lyrics(&parsed) {
                parsed.instrumental = true;
            }
            parsed.annotate_language();
            return Some(parsed);
        }
        if let Some(plain) = self.plain_lyrics.as_deref()
            && !plain.trim().is_empty()
        {
            let mut parsed = parse_plain(plain, source);
            if !parsed.lines.is_empty() {
                if is_instrumental_lyrics(&parsed) {
                    parsed.instrumental = true;
                }
                parsed.annotate_language();
                return Some(parsed);
            }
        }
        None
    }
}

/// Detects tracks whose lyrics explicitly indicate an instrumental recording.
pub fn is_instrumental_lyrics(lyrics: &SyncedLyrics) -> bool {
    if lyrics.instrumental {
        return true;
    }
    if lyrics.lines.len() <= 2 {
        let joined = lyrics
            .lines
            .iter()
            .map(|l| l.text.trim().to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(" ");
        if matches!(
            joined.as_str(),
            "instrumental"
                | "[instrumental]"
                | "(instrumental)"
                | "♪ instrumental ♪"
                | "♪"
                | "music"
        ) {
            return true;
        }
    }
    false
}

/// Normalizes track titles for metadata comparison (strips remaster/feat/edition suffixes).
pub fn normalize_title(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for sep in [" - ", " (", " ["] {
        if let Some((head, tail)) = s.split_once(sep) {
            let low = tail.to_ascii_lowercase();
            if low.contains("remaster")
                || low.contains("feat.")
                || low.contains("ft.")
                || low.contains("radio edit")
                || low.contains("deluxe")
                || low.contains("bonus")
                || low.contains("version")
            {
                s = head.trim().to_string();
            }
        }
    }
    normalize_alnum(&s)
}

/// Normalizes artist names for metadata comparison.
pub fn normalize_artist(raw: &str) -> String {
    let primary = raw
        .split([',', '&', ';'])
        .next()
        .unwrap_or(raw)
        .trim();
    normalize_alnum(primary)
}

fn normalize_alnum(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Scores an LRCLIB candidate record against `query` using metadata, duration tolerance,
/// and authentic timing granularity. Returns `None` if candidate exceeds max duration drift
/// or fails basic title/artist matching.
pub fn score_candidate_match(
    record: &LrclibRecord,
    query: &crate::lyrics::Query,
    tolerance_secs: u32,
) -> Option<(i32, Option<i32>)> {
    let q_title = normalize_title(&query.title);
    let q_artist = normalize_artist(&query.artist);
    let r_title = normalize_title(&record.track_name);
    let r_artist = normalize_artist(&record.artist_name);
    if q_title.is_empty() || r_title.is_empty() {
        return None;
    }

    let mut score = 0i32;
    if r_title == q_title {
        score += 120;
    } else if r_title.contains(&q_title) || q_title.contains(&r_title) {
        score += 65;
    } else {
        return None;
    }

    if !q_artist.is_empty() && !r_artist.is_empty() {
        if r_artist == q_artist {
            score += 100;
        } else if r_artist.contains(&q_artist) || q_artist.contains(&r_artist) {
            score += 55;
        } else {
            return None;
        }
    }

    let q_album = normalize_alnum(&query.album);
    if !q_album.is_empty()
        && let Some(r_alb) = record.album_name.as_deref()
        && normalize_alnum(r_alb) == q_album
    {
        score += 25;
    }

    let mut duration_delta_ms = None;
    if query.duration_ms > 0
        && let Some(rec_secs) = record.duration
        && rec_secs.is_finite()
        && rec_secs > 0.0
    {
        let rec_ms = (rec_secs * 1000.0).round() as i64;
        let delta_ms = (rec_ms - i64::from(query.duration_ms)).abs();
        let max_drift_ms = i64::from(tolerance_secs.max(2)) * 1000;
        let hard_cap_ms = (max_drift_ms * 2).max(30_000);
        if delta_ms > hard_cap_ms {
            return None;
        }
        duration_delta_ms = Some((rec_ms - i64::from(query.duration_ms)) as i32);
        if delta_ms <= 2_000 {
            score += 80;
        } else if delta_ms <= max_drift_ms {
            score += 50 - ((delta_ms / 1000) as i32 * 2);
        } else {
            score -= ((delta_ms - max_drift_ms) / 1000) as i32 * 3;
        }
    }

    // Prefer authentic word/syllable sync > line sync > instrumental > plain text
    if let Some(synced) = record.synced_lyrics.as_deref()
        && !synced.trim().is_empty()
    {
        if synced.contains('<') && synced.contains('>') {
            score += 60;
        } else {
            score += 35;
        }
    } else if record.instrumental {
        score += 20;
    } else if record
        .plain_lyrics
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty())
    {
        score += 10;
    } else {
        return None;
    }

    Some((score, duration_delta_ms))
}

/// Validates a custom user-configured LRCLIB-compatible base URL (HTTPS-only; blocks
/// private/loopback/link-local both syntactically and via DNS resolution unless running
/// inside `#[cfg(test)]` local mock server).
pub fn validate_custom_lrclib_url(raw: &str, allow_local_test: bool) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Custom LRCLIB URL is empty".into());
    }
    if allow_local_test && trimmed.starts_with("http://127.0.0.1:") {
        return Ok(trimmed.to_string());
    }
    if !trimmed.starts_with("https://") {
        return Err("Custom LRCLIB endpoint must use https://".into());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| format!("Invalid custom LRCLIB URL: {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Custom LRCLIB URL must not embed credentials".into());
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    if port != 443 {
        return Err(format!("Custom LRCLIB endpoint must use standard HTTPS port 443 (got {port})"));
    }
    let host = parsed
        .host_str()
        .unwrap_or("")
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.contains("spotify.com")
    {
        return Err(format!("Blocked custom lyrics host: {host}"));
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if !is_public_ip_addr(ip) {
            return Err(format!("Custom lyrics host resolves to non-public IP: {ip}"));
        }
    } else if !allow_local_test
        && let Ok(addrs) = std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), port))
    {
        for addr in addrs {
            if !is_public_ip_addr(addr.ip()) {
                return Err(format!(
                    "Custom lyrics host '{host}' resolved to non-public IP: {}",
                    addr.ip()
                ));
            }
        }
    }
    Ok(trimmed.to_string())
}

fn is_public_ip_addr(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64))
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip_addr(std::net::IpAddr::V4(v4));
            }
            let segs = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00
                || (segs[0] & 0xffc0) == 0xfe80)
        }
    }
}

/// Searches an optional local lyrics folder for `Artist - Title.{ttml,elrc,lrc,txt}` or
/// `{title}.{ttml,elrc,lrc,txt}` files without traversing outside `dir`.
pub fn search_local_lyrics_dir(dir: &Path, query: &crate::lyrics::Query) -> Option<SyncedLyrics> {
    if !dir.is_dir() {
        return None;
    }
    let clean_artist = sanitize_filename_part(&query.artist);
    let clean_title = sanitize_filename_part(&query.title);
    if clean_title.is_empty() {
        return None;
    }
    let stems = if clean_artist.is_empty() {
        vec![clean_title.clone()]
    } else {
        vec![
            format!("{clean_artist} - {clean_title}"),
            format!("{clean_artist}-{clean_title}"),
            clean_title.clone(),
        ]
    };
    let exts = [
        ("ttml", LyricsFormatHint::Ttml),
        ("xml", LyricsFormatHint::Ttml),
        ("elrc", LyricsFormatHint::Lrc),
        ("lrc", LyricsFormatHint::Lrc),
        ("txt", LyricsFormatHint::Plain),
    ];
    for stem in &stems {
        for (ext, hint) in exts {
            let candidate = dir.join(format!("{stem}.{ext}"));
            if candidate.is_file()
                && let Ok(meta) = std::fs::metadata(&candidate)
                && meta.len() > 0
                && meta.len() <= MAX_PROVIDER_BODY_BYTES as u64
                && let Ok(text) = std::fs::read_to_string(&candidate)
                && let Some(mut parsed) = parse_auto(&text, hint, LyricsSource::LocalSidecarFile)
            {
                parsed.annotate_language();
                return Some(parsed);
            }
        }
    }
    None
}

fn sanitize_filename_part(s: &str) -> String {
    s.trim()
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect::<String>()
        .trim()
        .to_string()
}

/// Fetches lyrics from an LRCLIB-compatible API endpoint with exact lookup + duration-scored
/// search fallback and polite `Retry-After` handling.
pub async fn fetch_lrclib_rich(
    http: &reqwest::Client,
    api_base: &str,
    query: &crate::lyrics::Query,
    tolerance_secs: u32,
    source: LyricsSource,
) -> Result<Option<(SyncedLyrics, i32, Option<i32>)>, String> {
    let title = query.title.trim();
    let artist = query.artist.trim();
    if title.is_empty() || artist.is_empty() {
        return Ok(None);
    }

    let base = api_base.trim_end_matches('/');
    let duration_secs = (query.duration_ms / 1000).to_string();
    let mut exact_params = vec![("artist_name", artist), ("track_name", title)];
    if !query.album.trim().is_empty() {
        exact_params.push(("album_name", query.album.trim()));
    }
    if query.duration_ms > 0 {
        exact_params.push(("duration", duration_secs.as_str()));
    }

    // 1. Exact `/get` lookup
    let exact_url = format!("{base}/get");
    let mut exact_err: Option<String> = None;
    match lrclib_get_json::<LrclibRecord>(http, &exact_url, &exact_params).await {
        Ok(Some(rec)) => {
            if let Some(lyrics) = rec.to_synced_lyrics(source) {
                let delta = rec.duration.map(|d| (d * 1000.0).round() as i32 - query.duration_ms as i32);
                // If exact lookup gave authentic word/syllable sync or instrumental, return immediately.
                if lyrics.precision >= TimingPrecision::Word || lyrics.instrumental {
                    return Ok(Some((lyrics, 300, delta)));
                }
                // Otherwise keep exact match as strong baseline, still allowing search only if plain
                if lyrics.precision == TimingPrecision::Line {
                    return Ok(Some((lyrics, 260, delta)));
                }
                // Plain exact match: check search for a synced candidate before settling
                if let Ok(Some(candidates)) = lrclib_get_json::<Vec<LrclibRecord>>(
                    http,
                    &format!("{base}/search"),
                    &[("artist_name", artist), ("track_name", title)],
                )
                .await
                {
                    if let Some((best, sc, d)) =
                        pick_best_lrclib_candidate(candidates, query, tolerance_secs, source)
                        && best.precision > lyrics.precision
                    {
                        return Ok(Some((best, sc, d)));
                    }
                }
                return Ok(Some((lyrics, 200, delta)));
            }
        }
        Ok(None) => {}
        Err(e) => {
            exact_err = Some(e);
        }
    }

    // 2. Duration-scored `/search` fallback
    let search_url = format!("{base}/search");
    match lrclib_get_json::<Vec<LrclibRecord>>(
        http,
        &search_url,
        &[("artist_name", artist), ("track_name", title)],
    )
    .await
    {
        Ok(Some(candidates)) => {
            Ok(pick_best_lrclib_candidate(candidates, query, tolerance_secs, source))
        }
        Ok(None) => {
            if let Some(err) = exact_err {
                Err(err)
            } else {
                Ok(None)
            }
        }
        Err(err) => Err(err),
    }
}

fn pick_best_lrclib_candidate(
    candidates: Vec<LrclibRecord>,
    query: &crate::lyrics::Query,
    tolerance_secs: u32,
    source: LyricsSource,
) -> Option<(SyncedLyrics, i32, Option<i32>)> {
    let mut best: Option<(SyncedLyrics, i32, Option<i32>)> = None;
    for rec in candidates {
        let Some((score, delta)) = score_candidate_match(&rec, query, tolerance_secs) else {
            continue;
        };
        let Some(lyrics) = rec.to_synced_lyrics(source) else {
            continue;
        };
        let better = match &best {
            None => true,
            Some((prev_lyrics, prev_score, _)) => {
                lyrics.precision > prev_lyrics.precision
                    || (lyrics.precision == prev_lyrics.precision && score > *prev_score)
            }
        };
        if better {
            best = Some((lyrics, score, delta));
        }
    }
    best
}

async fn lrclib_get_json<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    url: &str,
    params: &[(&str, &str)],
) -> Result<Option<T>, String> {
    for attempt in 0..2 {
        let resp = http
            .get(url)
            .query(params)
            .header(reqwest::header::USER_AGENT, LYRICS_USER_AGENT)
            .send()
            .await
            .map_err(|e| format!("HTTP error: {e}"))?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if (status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
            && attempt == 0
        {
            // Respect server Retry-After strictly; never shorten a requested wait.
            // If Retry-After is absent, use a polite 800 ms backoff; if it exceeds our
            // interactive budget (or is an unparsed HTTP-date), stop without retrying early.
            let wait = match resp.headers().get(reqwest::header::RETRY_AFTER) {
                None => Some(Duration::from_millis(800)),
                Some(val) => val
                    .to_str()
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .map(Duration::from_secs)
                    .filter(|&d| d <= MAX_POLITE_RETRY_WAIT),
            };
            if let Some(d) = wait {
                tokio::time::sleep(d).await;
                continue;
            }
            return Err(format!("LRCLIB rate-limited ({status}); honoring Retry-After without early retry"));
        }
        if !status.is_success() {
            return Err(format!("LRCLIB HTTP {status}"));
        }
        if let Some(len) = resp.content_length()
            && len as usize > MAX_PROVIDER_BODY_BYTES
        {
            return Err("LRCLIB response exceeded 512 KiB safety cap".into());
        }
        let bytes = resp.bytes().await.map_err(|e| format!("read error: {e}"))?;
        if bytes.len() > MAX_PROVIDER_BODY_BYTES {
            return Err("LRCLIB response body exceeded 512 KiB safety cap".into());
        }
        let parsed =
            serde_json::from_slice::<T>(&bytes).map_err(|e| format!("JSON decode error: {e}"))?;
        return Ok(Some(parsed));
    }
    Err("LRCLIB rate-limited after retry".into())
}

/// Unified multi-provider orchestrator executing priority order, precision upgrade,
/// instrumental detection, negative caching, and non-destructive user-edit layering.
pub async fn resolve_lyrics_unified<F, Fut>(
    input: LyricsLookupInput,
    http: Option<&reqwest::Client>,
    overrides_dir: PathBuf,
    rich_cache_dir: PathBuf,
    lrclib_base_override: Option<String>,
    allow_local_test_custom_url: bool,
    spotify_fetcher: F,
) -> LyricsLookupOutcome
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<Option<serde_json::Value>, String>>,
{
    let mut cfg = input.config.clone();
    cfg.sanitize();
    let mut report = LyricsLookupReport {
        track_uri: input.uri.clone(),
        ..Default::default()
    };

    // Always load per-track offset & user-edited/imported lyrics (isolated from provider cache).
    let uri_ov = input.uri.clone();
    let ov_dir = overrides_dir.clone();
    let user_override = tokio::task::spawn_blocking(move || {
        UserLyricsStore::new(ov_dir).load(&uri_ov)
    })
    .await
    .ok()
    .flatten();
    let offset_ms = user_override.as_ref().map_or(0, |ov| ov.offset_ms);
    let user_imported = user_override.and_then(|ov| ov.imported);

    // Check bounded positive/negative cache for provider baseline (even if user edits exist,
    // we can still return cached provider original for revert!).
    let cache_key = format!(
        "{}|{}|{}|{}",
        input.uri,
        normalize_artist(&input.query.artist),
        normalize_title(&input.query.title),
        input.query.duration_ms / 1000
    );
    let cached_lookup = if input.bypass_cache {
        CacheLookup::Miss
    } else {
        let key_c = cache_key.clone();
        let dir_c = rich_cache_dir.clone();
        tokio::task::spawn_blocking(move || BoundedLyricsCache::new(dir_c).lookup(&key_c))
            .await
            .unwrap_or(CacheLookup::Miss)
    };

    // Fast path: if UserEdits is enabled & highest priority (or present) and we have a user edit
    if cfg.is_enabled(LyricsProviderKind::UserEdits)
        && cfg.provider_order.first() == Some(&LyricsProviderKind::UserEdits)
        && let Some(mut edited) = user_imported.clone()
    {
        edited.annotate_language();
        let prec = edited.precision;
        report.selected_provider = Some(LyricsProviderKind::UserEdits);
        report.selected_precision = Some(prec);
        report.attribution = Some(LyricsProviderKind::UserEdits.attribution().into());
        report.instrumental = edited.instrumental;
        report.attempts.push(ProviderAttempt {
            provider: LyricsProviderKind::UserEdits,
            status: if edited.instrumental {
                AttemptStatus::Instrumental
            } else {
                AttemptStatus::Hit(prec)
            },
            latency_ms: 0,
            match_score: Some(1000),
            duration_delta_ms: Some(0),
            note: Some("Loaded from local user edits store".into()),
        });
        let provider_original = match cached_lookup {
            CacheLookup::Hit(orig) => Some(orig),
            _ => None,
        };
        return LyricsLookupOutcome {
            lyrics: Some(edited),
            provider_original,
            offset_ms,
            report,
            fatal_error: None,
        };
    }

    // Fast path: cache hit (positive or negative) when no higher-priority UserEdits returned
    match cached_lookup {
        CacheLookup::Hit(mut cached_lyrics) => {
            cached_lyrics.annotate_language();
            let prov = source_to_provider(cached_lyrics.source);
            report.selected_provider = Some(prov);
            report.selected_precision = Some(cached_lyrics.precision);
            report.attribution = Some(prov.attribution().into());
            report.instrumental = cached_lyrics.instrumental;
            report.from_cache = true;
            report.attempts.push(ProviderAttempt {
                provider: prov,
                status: if cached_lyrics.instrumental {
                    AttemptStatus::Instrumental
                } else {
                    AttemptStatus::Hit(cached_lyrics.precision)
                },
                latency_ms: 0,
                match_score: None,
                duration_delta_ms: None,
                note: Some("Served from bounded LRU cache".into()),
            });
            return LyricsLookupOutcome {
                provider_original: Some(cached_lyrics.clone()),
                lyrics: Some(cached_lyrics),
                offset_ms,
                report,
                fatal_error: None,
            };
        }
        CacheLookup::NegativeHit => {
            report.from_cache = true;
            report.negative_cache_hit = true;
            return LyricsLookupOutcome {
                lyrics: None,
                provider_original: None,
                offset_ms,
                report,
                fatal_error: None,
            };
        }
        CacheLookup::Miss => {}
    }

    // Execute enabled providers in configured priority order.
    let mut best: Option<(LyricsProviderKind, SyncedLyrics)> = None;
    let mut had_transient_error = false;
    let mut last_error: Option<String> = None;
    let mut spotify_fetcher = Some(spotify_fetcher);

    for provider in cfg.provider_order.clone() {
        if !cfg.is_enabled(provider) {
            report.attempts.push(ProviderAttempt {
                provider,
                status: AttemptStatus::Skipped("disabled".into()),
                latency_ms: 0,
                match_score: None,
                duration_delta_ms: None,
                note: None,
            });
            continue;
        }
        // If we already found authentic Word/Syllable timing (or prefer_authentic_word_sync is off
        // and we have any match), stop querying lower-priority providers immediately.
        if let Some((_, ref cur)) = best {
            let sufficient = cur.instrumental
                || cur.precision >= TimingPrecision::Word
                || !cfg.prefer_authentic_word_sync;
            if sufficient {
                report.attempts.push(ProviderAttempt {
                    provider,
                    status: AttemptStatus::Skipped("satisfied by higher-priority provider".into()),
                    latency_ms: 0,
                    match_score: None,
                    duration_delta_ms: None,
                    note: None,
                });
                continue;
            }
        }

        let t0 = Instant::now();
        match provider {
            LyricsProviderKind::UserEdits => {
                if let Some(mut edited) = user_imported.clone() {
                    edited.annotate_language();
                    let prec = edited.precision;
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: if edited.instrumental {
                            AttemptStatus::Instrumental
                        } else {
                            AttemptStatus::Hit(prec)
                        },
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: Some(1000),
                        duration_delta_ms: Some(0),
                        note: Some("User local edit".into()),
                    });
                    if should_replace_best(&best, &edited) {
                        best = Some((provider, edited));
                    }
                } else {
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: AttemptStatus::Miss,
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    });
                }
            }
            LyricsProviderKind::LocalFiles => {
                let local_file = input.local_file.clone();
                let local_dir = cfg.local_lyrics_dir.clone();
                let query_c = input.query.clone();
                let found = tokio::task::spawn_blocking(move || {
                    if let Some(ref f) = local_file {
                        if let Some(sidecar) = load_local_sidecar_lyrics(f) {
                            return Some(sidecar);
                        }
                        if let Some(embedded) = crate::local_tags::lyrics(f) {
                            return Some(SyncedLyrics::from_basic(
                                &embedded,
                                LyricsSource::LocalAudioTag,
                            ));
                        }
                    }
                    if let Some(ref dir) = local_dir {
                        return search_local_lyrics_dir(dir, &query_c);
                    }
                    None
                })
                .await
                .ok()
                .flatten();

                if let Some(mut local_lyrics) = found {
                    local_lyrics.annotate_language();
                    let prec = local_lyrics.precision;
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: if local_lyrics.instrumental {
                            AttemptStatus::Instrumental
                        } else {
                            AttemptStatus::Hit(prec)
                        },
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: Some(900),
                        duration_delta_ms: Some(0),
                        note: Some("Local sidecar / embedded tag".into()),
                    });
                    if should_replace_best(&best, &local_lyrics) {
                        best = Some((provider, local_lyrics));
                    }
                } else {
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: AttemptStatus::Miss,
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    });
                }
            }
            LyricsProviderKind::SpotifySession => {
                let Some(fetcher) = spotify_fetcher.take() else {
                    continue;
                };
                match fetcher(input.uri.clone()).await {
                    Ok(Some(json)) => {
                        if let Some(rich) = parse_spotify_rich_lyrics(&json) {
                            let prec = rich.precision;
                            report.attempts.push(ProviderAttempt {
                                provider,
                                status: AttemptStatus::Hit(prec),
                                latency_ms: t0.elapsed().as_millis() as u32,
                                match_score: Some(950),
                                duration_delta_ms: Some(0),
                                note: Some("Spotify authenticated session".into()),
                            });
                            if should_replace_best(&best, &rich) {
                                best = Some((provider, rich));
                            }
                        } else {
                            report.attempts.push(ProviderAttempt {
                                provider,
                                status: AttemptStatus::Miss,
                                latency_ms: t0.elapsed().as_millis() as u32,
                                match_score: None,
                                duration_delta_ms: None,
                                note: None,
                            });
                        }
                    }
                    Ok(None) => {
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: AttemptStatus::Miss,
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                    }
                    Err(e) => {
                        // Missing session (not signed into local playback) is a soft skip, not a fatal outage.
                        if e == "no-session" {
                            report.attempts.push(ProviderAttempt {
                                provider,
                                status: AttemptStatus::Skipped("playback session offline".into()),
                                latency_ms: t0.elapsed().as_millis() as u32,
                                match_score: None,
                                duration_delta_ms: None,
                                note: None,
                            });
                        } else {
                            had_transient_error = true;
                            last_error = Some(e.clone());
                            report.attempts.push(ProviderAttempt {
                                provider,
                                status: AttemptStatus::Error(e),
                                latency_ms: t0.elapsed().as_millis() as u32,
                                match_score: None,
                                duration_delta_ms: None,
                                note: None,
                            });
                        }
                    }
                }
            }
            LyricsProviderKind::Lrclib => {
                let Some(client) = http else {
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: AttemptStatus::Skipped("HTTP client unavailable".into()),
                        latency_ms: 0,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    });
                    continue;
                };
                let api = lrclib_base_override
                    .as_deref()
                    .unwrap_or(DEFAULT_LRCLIB_API);
                match fetch_lrclib_rich(
                    client,
                    api,
                    &input.query,
                    cfg.duration_tolerance_secs,
                    LyricsSource::Lrclib,
                )
                .await
                {
                    Ok(Some((lyrics, score, delta))) => {
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: if lyrics.instrumental {
                                AttemptStatus::Instrumental
                            } else {
                                AttemptStatus::Hit(lyrics.precision)
                            },
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: Some(score),
                            duration_delta_ms: delta,
                            note: Some(format!("LRCLIB match score {score}")),
                        });
                        if should_replace_best(&best, &lyrics) {
                            best = Some((provider, lyrics));
                        }
                    }
                    Ok(None) => {
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: AttemptStatus::Miss,
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                    }
                    Err(err) => {
                        had_transient_error = true;
                        last_error = Some(err.clone());
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: AttemptStatus::Error(err),
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                    }
                }
            }
            LyricsProviderKind::CustomLrclib => {
                let Some(raw_url) = cfg.custom_lrclib_url.as_deref() else {
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: AttemptStatus::Skipped("no custom URL configured".into()),
                        latency_ms: 0,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    });
                    continue;
                };
                let validated = match validate_custom_lrclib_url(raw_url, allow_local_test_custom_url) {
                    Ok(u) => u,
                    Err(e) => {
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: AttemptStatus::Error(e),
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                        continue;
                    }
                };
                let Some(client) = http else {
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: AttemptStatus::Skipped("HTTP client unavailable".into()),
                        latency_ms: 0,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    });
                    continue;
                };
                match fetch_lrclib_rich(
                    client,
                    &validated,
                    &input.query,
                    cfg.duration_tolerance_secs,
                    LyricsSource::CustomLrclib,
                )
                .await
                {
                    Ok(Some((lyrics, score, delta))) => {
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: if lyrics.instrumental {
                                AttemptStatus::Instrumental
                            } else {
                                AttemptStatus::Hit(lyrics.precision)
                            },
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: Some(score),
                            duration_delta_ms: delta,
                            note: Some(format!("Custom LRCLIB score {score}")),
                        });
                        if should_replace_best(&best, &lyrics) {
                            best = Some((provider, lyrics));
                        }
                    }
                    Ok(None) => {
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: AttemptStatus::Miss,
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                    }
                    Err(err) => {
                        had_transient_error = true;
                        last_error = Some(err.clone());
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: AttemptStatus::Error(err),
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                    }
                }
            }
        }
    }

    if let Some((provider, lyrics)) = best {
        report.selected_provider = Some(provider);
        report.selected_precision = Some(lyrics.precision);
        report.attribution = Some(provider.attribution().into());
        report.instrumental = lyrics.instrumental;

        // Cache provider-sourced results (never overwrite provider cache with UserEdits!)
        if provider != LyricsProviderKind::UserEdits {
            let key_c = cache_key.clone();
            let dir_c = rich_cache_dir.clone();
            let lyrics_c = lyrics.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let mut cache = BoundedLyricsCache::new(dir_c);
                cache.put(&key_c, lyrics_c);
            })
            .await;
        }

        let provider_original = if provider == LyricsProviderKind::UserEdits {
            None
        } else {
            Some(lyrics.clone())
        };
        LyricsLookupOutcome {
            lyrics: Some(lyrics),
            provider_original,
            offset_ms,
            report,
            fatal_error: None,
        }
    } else {
        // Cache negative result ONLY when there were zero transient network/service errors!
        if !had_transient_error {
            let tried: Vec<String> = report
                .attempts
                .iter()
                .filter(|a| matches!(a.status, AttemptStatus::Miss))
                .map(|a| a.provider.label().to_string())
                .collect();
            if !tried.is_empty() {
                let key_c = cache_key.clone();
                let dir_c = rich_cache_dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let mut cache = BoundedLyricsCache::new(dir_c);
                    cache.put_negative(&key_c, tried);
                })
                .await;
            }
        }
        LyricsLookupOutcome {
            lyrics: None,
            provider_original: None,
            offset_ms,
            report,
            fatal_error: if had_transient_error { last_error } else { None },
        }
    }
}

fn should_replace_best(
    current: &Option<(LyricsProviderKind, SyncedLyrics)>,
    candidate: &SyncedLyrics,
) -> bool {
    let Some((_, existing)) = current else {
        return true;
    };
    if existing.instrumental {
        return false;
    }
    candidate.precision > existing.precision
}

fn source_to_provider(source: LyricsSource) -> LyricsProviderKind {
    match source {
        LyricsSource::UserImport => LyricsProviderKind::UserEdits,
        LyricsSource::LocalAudioTag | LyricsSource::LocalSidecarFile => {
            LyricsProviderKind::LocalFiles
        }
        LyricsSource::SpotifySession => LyricsProviderKind::SpotifySession,
        LyricsSource::Lrclib => LyricsProviderKind::Lrclib,
        LyricsSource::CustomLrclib => LyricsProviderKind::CustomLrclib,
        LyricsSource::Unknown | LyricsSource::SyntheticDemo => LyricsProviderKind::LocalFiles,
    }
}
