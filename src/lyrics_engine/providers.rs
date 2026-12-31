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

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::cache::{BoundedLyricsCache, CACHE_SCHEMA_VERSION, CacheLookup, UserLyricsStore};
use super::parsers::{
    LyricsFormatHint, parse_auto, parse_lrc_or_elrc, parse_netease_lrc, parse_plain, parse_yrc,
};
use super::{
    DuetSide, LyricLine, LyricSyllable, LyricWord, LyricsSource, SyncedLyrics, TimingPrecision,
    VocalRole, load_local_sidecar_lyrics,
};

/// Default LRCLIB public REST endpoint.
pub const DEFAULT_LRCLIB_API: &str = "https://lrclib.net/api";
/// Default NetEase Cloud Music token-free public API origin.
pub const DEFAULT_NETEASE_API: &str = "https://music.163.com";
/// Strict upper bound on duration mismatch between playing track and candidate lyrics (5 seconds).
pub const STRICT_MAX_DURATION_TOLERANCE_SECS: u32 = 5;
/// Descriptive client User-Agent requested by LRCLIB API guidelines.
pub const LYRICS_USER_AGENT: &str =
    concat!("Spotifast/", env!("CARGO_PKG_VERSION"), " (https://spotifast.rocks)");
/// Per-request HTTP timeout for third-party lyrics lookups.
const PROVIDER_HTTP_TIMEOUT: Duration = Duration::from_secs(6);
/// Per-request HTTP timeout for NetEase Cloud Music lookups.
const NETEASE_HTTP_TIMEOUT: Duration = Duration::from_secs(5);
/// Minimum polite interval between outbound NetEase requests on non-loopback hosts.
const NETEASE_MIN_INTERVAL: Duration = Duration::from_millis(350);
/// Hard cap on NetEase search requests per track lookup.
const MAX_NETEASE_SEARCH_REQUESTS: usize = 2;
/// Hard cap on NetEase lyric detail fetches per track lookup.
const MAX_NETEASE_LYRIC_FETCHES: usize = 2;
/// Hard upper bound on a single third-party HTTP response body (512 KiB).
#[path = "unison.rs"]
mod unison;

const MAX_PROVIDER_BODY_BYTES: usize = 512 * 1024;
/// Maximum number of validated HTTPS redirects followed per provider request.
const MAX_PROVIDER_REDIRECTS: usize = 3;
/// Maximum Retry-After we will politely wait during a single track lookup.
const MAX_POLITE_RETRY_WAIT: Duration = Duration::from_secs(3);
/// Upper bound on recorded per-origin LRCLIB cooldown duration (5 minutes).
const MAX_RECORDED_COOLDOWN_SECS: u64 = 300;
/// Default cooldown when a server sends an unparseable HTTP-date Retry-After.
const DEFAULT_HTTP_DATE_COOLDOWN: Duration = Duration::from_secs(60);
/// Bound on the per-endpoint cooldown map so memory stays constant.
const MAX_COOLDOWN_ENTRIES: usize = 32;
/// Timeout for non-blocking async DNS validation on custom endpoints and redirects.
const DNS_CHECK_TIMEOUT: Duration = Duration::from_secs(3);
/// Current provider config migration version (v2 adds NetEase; v3 adds Unison).
const CURRENT_PROVIDER_CONFIG_VERSION: u32 = 3;

/// Supported lyrics providers in Spotifast's unified resolver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricsProviderKind {
    UserEdits,
    LocalFiles,
    SpotifySession,
    Lrclib,
    Netease,
    Unison,
    CustomLrclib,
}

impl LyricsProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::UserEdits => "User Edits & Imports",
            Self::LocalFiles => "Local Files & Tags",
            Self::SpotifySession => "Spotify Session",
            Self::Lrclib => "LRCLIB (lrclib.net)",
            Self::Netease => "NetEase Cloud Music",
            Self::Unison => "Unison",
            Self::CustomLrclib => "Custom LRCLIB Server",
        }
    }

    pub fn attribution(self) -> &'static str {
        match self {
            Self::UserEdits => "Local User Edit / Import",
            Self::LocalFiles => "Local Audio File / Sidecar",
            Self::SpotifySession => "Spotify (Authorized Session)",
            Self::Lrclib => "LRCLIB Community Database (lrclib.net)",
            Self::Netease => "NetEase Cloud Music (Public Lyrics API)",
            Self::Unison => "Unison Community Lyrics",
            Self::CustomLrclib => "User-Configured LRCLIB Endpoint",
        }
    }

    pub fn to_lyrics_source(self) -> LyricsSource {
        match self {
            Self::UserEdits => LyricsSource::UserImport,
            Self::LocalFiles => LyricsSource::LocalSidecarFile,
            Self::SpotifySession => LyricsSource::SpotifySession,
            Self::Lrclib => LyricsSource::Lrclib,
            Self::Netease => LyricsSource::Netease,
            Self::Unison => LyricsSource::Unison,
            Self::CustomLrclib => LyricsSource::CustomLrclib,
        }
    }

    pub fn default_priority() -> Vec<Self> {
        vec![
            Self::UserEdits,
            Self::LocalFiles,
            Self::SpotifySession,
            Self::Lrclib,
            Self::Netease,
            Self::Unison,
        ]
    }

    pub fn all_known() -> &'static [Self] {
        &[
            Self::UserEdits,
            Self::LocalFiles,
            Self::SpotifySession,
            Self::Lrclib,
            Self::Netease,
            Self::Unison,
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
    /// Strict duration match tolerance in seconds (`1..=5`, default `5`).
    pub duration_tolerance_secs: u32,
    /// Optional user folder containing local `.ttml` / `.elrc` / `.lrc` / `.txt` files.
    pub local_lyrics_dir: Option<PathBuf>,
    /// Optional HTTPS-only LRCLIB-compatible custom endpoint (disabled unless CustomLrclib is enabled).
    pub custom_lrclib_url: Option<String>,
    /// Internal schema version for one-time non-destructive defaults migration.
    #[serde(default)]
    pub config_version: u32,
}

impl Default for LyricsProviderConfig {
    fn default() -> Self {
        Self {
            auto_fetch_on_track_start: true,
            provider_order: LyricsProviderKind::all_known().to_vec(),
            enabled_providers: LyricsProviderKind::default_priority(),
            prefer_authentic_word_sync: true,
            duration_tolerance_secs: STRICT_MAX_DURATION_TOLERANCE_SECS,
            local_lyrics_dir: None,
            custom_lrclib_url: None,
            config_version: CURRENT_PROVIDER_CONFIG_VERSION,
        }
    }
}

impl LyricsProviderConfig {
    pub fn sanitize(&mut self) {
        self.duration_tolerance_secs = self
            .duration_tolerance_secs
            .clamp(1, STRICT_MAX_DURATION_TOLERANCE_SECS);
        if self.provider_order.is_empty() {
            self.provider_order = LyricsProviderKind::default_priority();
        }
        // One-time migrations without overriding a user's subsequent explicit toggle.
        if self.config_version < 2 {
            if !self.enabled_providers.contains(&LyricsProviderKind::Netease)
                && self.enabled_providers.contains(&LyricsProviderKind::Lrclib)
            {
                self.enabled_providers.push(LyricsProviderKind::Netease);
            }
            if !self.provider_order.contains(&LyricsProviderKind::Netease) {
                if let Some(pos) = self
                    .provider_order
                    .iter()
                    .position(|&p| p == LyricsProviderKind::CustomLrclib)
                {
                    self.provider_order.insert(pos, LyricsProviderKind::Netease);
                } else {
                    self.provider_order.push(LyricsProviderKind::Netease);
                }
            }
        }
        if self.config_version < 3 {
            if !self.enabled_providers.contains(&LyricsProviderKind::Unison)
                && self.enabled_providers.contains(&LyricsProviderKind::Lrclib)
            {
                self.enabled_providers.push(LyricsProviderKind::Unison);
            }
            if !self.provider_order.contains(&LyricsProviderKind::Unison) {
                if let Some(pos) = self
                    .provider_order
                    .iter()
                    .position(|&p| p == LyricsProviderKind::CustomLrclib)
                {
                    self.provider_order.insert(pos, LyricsProviderKind::Unison);
                } else {
                    self.provider_order.push(LyricsProviderKind::Unison);
                }
            }
        }
        if self.config_version < CURRENT_PROVIDER_CONFIG_VERSION {
            self.config_version = CURRENT_PROVIDER_CONFIG_VERSION;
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
    /// `true` while a fast provisional match is displayed and remaining providers are
    /// still checking for higher-precision timing in the background.
    #[serde(default)]
    pub searching_for_better: bool,
    pub attempts: Vec<ProviderAttempt>,
}

impl LyricsLookupReport {
    pub fn summary_badge(&self) -> String {
        self.localized_summary_badge(crate::i18n::Locale::English)
    }

    pub(crate) fn localized_summary_badge(&self, locale: crate::i18n::Locale) -> String {
        use crate::i18n::gettext;

        if self.instrumental {
            let src = self
                .selected_provider
                .map(|p| p.label())
                .unwrap_or(locale.liquid("Detected", "Определено автоматически"));
            return format!("{} · {src}", gettext(locale, "Instrumental"));
        }
        let Some(provider) = self.selected_provider else {
            return if self.negative_cache_hit {
                locale
                    .liquid("No lyrics (cached)", "Нет текста (из кэша)")
                    .into()
            } else {
                locale.liquid("No lyrics found", "Текст не найден").into()
            };
        };
        let prec = match self.selected_precision.unwrap_or(TimingPrecision::Plain) {
            TimingPrecision::Syllable => "Syllable-synced",
            TimingPrecision::Word => "Word-synced",
            TimingPrecision::Line => "Line-synced",
            TimingPrecision::Plain => "Plain text",
        };
        let prec = gettext(locale, prec);
        let cache_tag = if self.from_cache {
            locale.liquid(" (cached)", " (из кэша)")
        } else {
            ""
        };
        let pending_tag = if self.searching_for_better {
            locale.liquid(" · checking…", " · поиск…")
        } else {
            ""
        };
        format!("{prec} · {}{cache_tag}{pending_tag}", provider.label())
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
    /// Distinct valid lyrics candidates collected across queried providers (enables 1-click source switching).
    pub alternatives: Vec<(LyricsProviderKind, SyncedLyrics)>,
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
/// Automatic redirects are disabled on the client so every redirect hop is explicitly
/// validated (HTTPS-only, public host/IP, non-blocking async DNS) before following.
/// Never carries Spotify OAuth headers, cookies, or session credentials.
pub fn build_lyrics_http_client_with_proxy(
    proxy: &crate::settings::ProxyConfig,
) -> Result<reqwest::Client, String> {
    crate::http::apply_proxy(crate::http::plain_builder(), proxy)?
        .user_agent(LYRICS_USER_AGENT)
        .timeout(PROVIDER_HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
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
                        }
                    }
                }
            }
        }

        let mut line = LyricLine {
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
        };
        if line.has_separate_timing_marks() {
            has_authentic_syllables = true;
        } else {
            line.words.clear();
        }
        lines.push(line);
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
        unison_credit: None,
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
    pub has_word_sync: Option<bool>,
    #[serde(default)]
    pub synced_lyrics: Option<String>,
    #[serde(default)]
    pub plain_lyrics: Option<String>,
    #[serde(default)]
    pub lyricsfile: Option<String>,
}

impl LrclibRecord {
    fn duration_ms(&self) -> Option<u32> {
        self.duration
            .filter(|d| d.is_finite() && *d > 0.0 && (*d * 1000.0) <= f64::from(u32::MAX))
            .map(|d| (d * 1000.0).round() as u32)
    }

    fn parsed_lyricsfile(&self, source: LyricsSource) -> Option<SyncedLyrics> {
        let raw = self.lyricsfile.as_deref()?;
        if raw.trim().is_empty() {
            return None;
        }
        let record_duration = self.duration_ms();
        let record = crate::lyrics::Query {
            title: self.track_name.clone(),
            artist: self.artist_name.clone(),
            album: String::new(),
            duration_ms: record_duration.unwrap_or_default(),
        };
        super::lyricsfile::parse_matching_lyricsfile(
            raw,
            source,
            record_duration,
            |title, artist, duration| {
                score_track_candidate(
                    title,
                    artist,
                    None,
                    duration.or(record_duration).map(i64::from),
                    &record,
                    2,
                    &[],
                )
                .is_some()
            },
        )
    }

    /// Converts an LRCLIB record into rich `SyncedLyrics`, preferring a valid Lyricsfile
    /// YAML document when it provides strictly higher timing precision (or when legacy
    /// fields are absent), preserving authentic Enhanced LRC `<mm:ss.xx>` word timestamps,
    /// and cleanly falling back to `syncedLyrics` / `plainLyrics` on empty or invalid YAML.
    /// NEVER fabricates word timing or trusts `hasWordSync: true` without real parsed words.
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
                unison_credit: None,
            });
        }

        let lrc_doc = self
            .synced_lyrics
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| parse_lrc_or_elrc(s, source));
        let plain = self.plain_lyrics.as_deref().filter(|text| !text.trim().is_empty());
        let preferred_lyricsfile = self.parsed_lyricsfile(source).filter(|lyricsfile| {
            if lyricsfile.instrumental {
                lrc_doc.is_none() && plain.is_none()
            } else if let Some(lrc) = &lrc_doc {
                lyricsfile.precision > lrc.precision
            } else {
                lyricsfile.precision > TimingPrecision::Plain || plain.is_none()
            }
        });

        if let Some(mut parsed) = preferred_lyricsfile.or(lrc_doc) {
            if is_instrumental_lyrics(&parsed) {
                parsed.instrumental = true;
            }
            parsed.annotate_language();
            return Some(parsed);
        }

        if let Some(plain) = plain {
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

/// Arrangement/timing version qualifier that distinguishes recordings of the same song.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VersionKind {
    Remix,
    Slowed,
    SpedUp,
    Nightcore,
    Live,
    Acoustic,
    Extended,
    RadioEdit,
    Instrumental,
    Demo,
    Karaoke,
}

/// Structured decomposition of a track title into its base title, version qualifiers,
/// specific remix identifiers, and any featured artists embedded in the title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackVersionProfile {
    pub base_title: String,
    pub kinds: BTreeSet<VersionKind>,
    pub remix_tokens: BTreeSet<String>,
    pub featured_artists: Vec<String>,
}

/// Extracts base title, version qualifiers (`Remix`, `Slowed`, `SpedUp`, `Nightcore`,
/// `Live`, `Acoustic`, `Extended`, `RadioEdit`, `Instrumental`, `Demo`, `Karaoke`),
/// specific remix identity tokens (e.g. `"It's Different Remix"` -> `{"its", "different"}`),
/// and featured artists from a track title.
pub fn extract_version_profile(raw_title: &str) -> TrackVersionProfile {
    let cleaned_input: String = raw_title
        .chars()
        .filter(|c| !matches!(c, '\u{200b}' | '\u{2060}'..='\u{2064}' | '\u{feff}'))
        .collect();
    let trimmed = cleaned_input.trim();
    if trimmed.is_empty() {
        return TrackVersionProfile::default();
    }

    let mut kinds = BTreeSet::new();
    let mut remix_tokens = BTreeSet::new();
    let mut featured_artists = Vec::new();

    // 1. Extract and classify bracketed/parenthetical segments `(...)`, `[...]`, `（...）`, `【...】`.
    let mut without_brackets = String::with_capacity(trimmed.len());
    let mut rest = trimmed;
    while let Some((open_idx, open_ch, close_ch)) = find_first_bracket(rest) {
        let after_open = &rest[open_idx + open_ch.len_utf8()..];
        let Some(close_rel) = after_open.find(close_ch) else {
            break;
        };
        let inner = after_open[..close_rel].trim();
        let mut seg_kinds = BTreeSet::new();
        let mut seg_remix = BTreeSet::new();
        let mut seg_feat = Vec::new();
        let is_noise_or_version =
            classify_segment(inner, &mut seg_kinds, &mut seg_remix, &mut seg_feat);
        if is_noise_or_version {
            without_brackets.push_str(rest[..open_idx].trim_end());
            without_brackets.push(' ');
            kinds.extend(seg_kinds);
            remix_tokens.extend(seg_remix);
            featured_artists.extend(seg_feat);
        } else {
            without_brackets
                .push_str(&rest[..open_idx + open_ch.len_utf8() + close_rel + close_ch.len_utf8()]);
        }
        rest = &after_open[close_rel + close_ch.len_utf8()..];
    }
    without_brackets.push_str(rest);

    // 2. Iteratively peel trailing dash-separated version/noise segments (` - `, ` — `, ` – `).
    let mut working = without_brackets.trim().to_string();
    loop {
        let Some((dash_idx, dash_len)) = rfind_title_dash(&working) else {
            break;
        };
        let head = working[..dash_idx].trim();
        let tail = working[dash_idx + dash_len..].trim();
        if head.is_empty() || tail.is_empty() {
            break;
        }
        let mut seg_kinds = BTreeSet::new();
        let mut seg_remix = BTreeSet::new();
        let mut seg_feat = Vec::new();
        if classify_segment(tail, &mut seg_kinds, &mut seg_remix, &mut seg_feat) {
            kinds.extend(seg_kinds);
            remix_tokens.extend(seg_remix);
            featured_artists.extend(seg_feat);
            working = head.to_string();
        } else {
            break;
        }
    }

    // 3. Strip trailing unbracketed `feat. X` / `ft. X` / `featuring X`.
    if let Some((head, feat_tail)) = split_inline_feat(&working) {
        for a in split_artist_names(feat_tail) {
            if !a.is_empty() && !featured_artists.contains(&a) {
                featured_artists.push(a);
            }
        }
        working = head.trim().to_string();
    }

    // 4. Detect explicit trailing unbracketed version suffixes (e.g. "song slowed",
    //    "song sped up", "song nightcore", "song radio edit") when preceded by a base title.
    let mut norm_words: Vec<String> = normalize_alnum(&working)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if norm_words.len() >= 2 {
        peel_trailing_version_words(&mut norm_words, &mut kinds);
    }

    let mut base_title = norm_words.join(" ");
    if base_title.is_empty() {
        // Song literally named e.g. "Acoustic" or "(Remix)" — keep original normalized title.
        base_title = normalize_alnum(trimmed);
        kinds.clear();
        remix_tokens.clear();
    }

    TrackVersionProfile {
        base_title,
        kinds,
        remix_tokens,
        featured_artists,
    }
}

fn find_first_bracket(s: &str) -> Option<(usize, char, char)> {
    let mut best: Option<(usize, char, char)> = None;
    for (open, close) in [('(', ')'), ('[', ']'), ('（', '）'), ('【', '】')] {
        if let Some(idx) = s.find(open)
            && best.is_none_or(|(b, _, _)| idx < b)
        {
            best = Some((idx, open, close));
        }
    }
    best
}

// Treat only a dedicated version label as authoritative. A song can be
// called "The Instrumental" or mention the word in its main title.
fn explicitly_instrumental(title: &str) -> bool {
    let title = title.trim();
    let label = title
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once('('))
        .or_else(|| title.strip_suffix(']').and_then(|s| s.rsplit_once('[')))
        .or_else(|| rfind_title_dash(title).map(|(i, len)| (&title[..i], &title[i + len..])));
    label.is_some_and(|(base, version)| {
        !base.trim().is_empty()
            && matches!(
                normalize_alnum(version).as_str(),
                "instrumental"
                    | "instrumental version"
                    | "instrumental mix"
                    | "inst"
                    | "инструментал"
                    | "инструментальная версия"
            )
    })
}

fn rfind_title_dash(s: &str) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    for sep in [" - ", " — ", " – ", " ― ", " -", "- "] {
        // Prefer spaced dashes; only accept asymmetric spaced dashes for em/en-dash or trailing version tags.
        if (sep == " -" || sep == "- ") && !s.contains(" - ") {
            continue;
        }
        if let Some(idx) = s.rfind(sep)
            && best.is_none_or(|(b, _)| idx > b)
        {
            best = Some((idx, sep.len()));
        }
    }
    for sep in ["—", "–"] {
        if let Some(idx) = s.rfind(sep)
            && best.is_none_or(|(b, _)| idx > b)
        {
            best = Some((idx, sep.len()));
        }
    }
    best
}

fn split_inline_feat(s: &str) -> Option<(&str, &str)> {
    let lower = s.to_ascii_lowercase();
    for marker in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(idx) = lower.find(marker)
            && idx > 0
            && s.is_char_boundary(idx)
            && s.is_char_boundary(idx + marker.len())
        {
            return Some((&s[..idx], &s[idx + marker.len()..]));
        }
    }
    None
}

fn has_word_seq(words: &[String], seq: &[&str]) -> bool {
    if seq.is_empty() || words.len() < seq.len() {
        return false;
    }
    words
        .windows(seq.len())
        .any(|w| w.iter().zip(seq).all(|(a, b)| a == b))
}

fn classify_segment(
    segment: &str,
    kinds: &mut BTreeSet<VersionKind>,
    remix_tokens: &mut BTreeSet<String>,
    featured_artists: &mut Vec<String>,
) -> bool {
    let seg_norm = normalize_alnum(segment);
    let words: Vec<String> = seg_norm.split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return false;
    }

    // Featured artist segment: `(feat. X)`, `(ft. X)`, `(featuring X)`, `(with X)`
    if matches!(
        words[0].as_str(),
        "feat" | "ft" | "featuring" | "with"
    ) {
        let rest_raw = segment
            .trim()
            .split_once(|c: char| c.is_whitespace() || c == '.')
            .map(|(_, tail)| tail.trim().trim_start_matches('.').trim())
            .unwrap_or("");
        for a in split_artist_names(rest_raw) {
            if !a.is_empty() && !featured_artists.contains(&a) {
                featured_artists.push(a);
            }
        }
        return true;
    }

    let mut matched_version = false;

    // Remix / Rework / Bootleg / Club/VIP/Dub mix
    let is_remix = has_word_seq(&words, &["remix"])
        || has_word_seq(&words, &["rmx"])
        || has_word_seq(&words, &["rework"])
        || has_word_seq(&words, &["bootleg"])
        || has_word_seq(&words, &["mashup"])
        || has_word_seq(&words, &["flip"])
        || has_word_seq(&words, &["vip", "mix"])
        || has_word_seq(&words, &["club", "mix"])
        || has_word_seq(&words, &["dub", "mix"]);
    if is_remix {
        kinds.insert(VersionKind::Remix);
        matched_version = true;
    }

    if has_word_seq(&words, &["slowed"])
        || has_word_seq(&words, &["slow", "down"])
        || has_word_seq(&words, &["chopped", "and", "screwed"])
        || has_word_seq(&words, &["chopped", "screwed"])
        || has_word_seq(&words, &["super", "slowed"])
    {
        kinds.insert(VersionKind::Slowed);
        matched_version = true;
    }

    if has_word_seq(&words, &["sped", "up"])
        || has_word_seq(&words, &["speed", "up"])
        || has_word_seq(&words, &["spedup"])
        || has_word_seq(&words, &["speedup"])
        || has_word_seq(&words, &["fast", "version"])
        || has_word_seq(&words, &["accelerated"])
    {
        kinds.insert(VersionKind::SpedUp);
        matched_version = true;
    }

    if has_word_seq(&words, &["nightcore"]) {
        kinds.insert(VersionKind::Nightcore);
        matched_version = true;
    }

    if has_word_seq(&words, &["live"])
        || has_word_seq(&words, &["unplugged"])
        || has_word_seq(&words, &["concert"])
        || has_word_seq(&words, &["tiny", "desk"])
    {
        kinds.insert(VersionKind::Live);
        matched_version = true;
    }

    if has_word_seq(&words, &["acoustic"])
        || has_word_seq(&words, &["stripped"])
        || has_word_seq(&words, &["piano", "version"])
        || has_word_seq(&words, &["guitar", "version"])
    {
        kinds.insert(VersionKind::Acoustic);
        matched_version = true;
    }

    if has_word_seq(&words, &["extended"])
        || has_word_seq(&words, &["full", "length"])
        || has_word_seq(&words, &["12", "inch"])
    {
        kinds.insert(VersionKind::Extended);
        matched_version = true;
    }

    if has_word_seq(&words, &["radio", "edit"])
        || has_word_seq(&words, &["radio", "mix"])
        || has_word_seq(&words, &["radio", "version"])
        || has_word_seq(&words, &["short", "edit"])
    {
        kinds.insert(VersionKind::RadioEdit);
        matched_version = true;
    }

    if has_word_seq(&words, &["instrumental"]) || words.iter().any(|w| w == "inst") {
        kinds.insert(VersionKind::Instrumental);
        matched_version = true;
    }

    if has_word_seq(&words, &["demo"]) || has_word_seq(&words, &["rough", "mix"]) {
        kinds.insert(VersionKind::Demo);
        matched_version = true;
    }

    if has_word_seq(&words, &["karaoke"])
        || has_word_seq(&words, &["off", "vocal"])
        || has_word_seq(&words, &["minus", "one"])
    {
        kinds.insert(VersionKind::Karaoke);
        matched_version = true;
    }

    if is_remix {
        const GENERIC_REMIX_WORDS: &[&str] = &[
            "remix",
            "rmx",
            "rework",
            "bootleg",
            "mashup",
            "flip",
            "mix",
            "edit",
            "version",
            "ver",
            "official",
            "audio",
            "video",
            "music",
            "vip",
            "club",
            "dub",
            "radio",
            "extended",
            "slowed",
            "reverb",
            "sped",
            "speed",
            "up",
            "down",
            "nightcore",
            "live",
            "acoustic",
            "stripped",
            "instrumental",
            "inst",
            "demo",
            "karaoke",
            "original",
            "clean",
            "explicit",
            "remaster",
            "remastered",
            "deluxe",
            "bonus",
            "track",
            "the",
            "by",
            "a",
            "an",
            "feat",
            "ft",
            "featuring",
            "with",
            "and",
            "x",
            "full",
            "short",
            "length",
        ];
        for w in &words {
            let is_year = w.len() == 4 && w.chars().all(|c| c.is_ascii_digit());
            if !is_year && !GENERIC_REMIX_WORDS.contains(&w.as_str()) {
                remix_tokens.insert(w.clone());
            }
        }
    }

    if matched_version {
        return true;
    }

    // Edition / mastering noise (stripped from base title without changing version identity)
    const EDITION_NOISE: &[&[&str]] = &[
        &["remaster"],
        &["remastered"],
        &["deluxe"],
        &["bonus"],
        &["expanded"],
        &["anniversary"],
        &["explicit"],
        &["clean"],
        &["mono"],
        &["stereo"],
        &["album", "version"],
        &["single", "version"],
        &["original", "mix"],
        &["original", "version"],
        &["rerecorded"],
        &["re", "recorded"],
        &["official", "audio"],
        &["official", "video"],
    ];
    EDITION_NOISE.iter().any(|seq| has_word_seq(&words, seq))
}

fn peel_trailing_version_words(words: &mut Vec<String>, kinds: &mut BTreeSet<VersionKind>) {
    loop {
        let len = words.len();
        if len < 2 {
            break;
        }
        if len >= 4
            && words[len - 3] == "slowed"
            && words[len - 2] == "and"
            && words[len - 1] == "reverb"
        {
            words.truncate(len - 3);
            kinds.insert(VersionKind::Slowed);
            continue;
        }
        if len >= 3 && words[len - 2] == "slowed" && words[len - 1] == "reverb" {
            words.truncate(len - 2);
            kinds.insert(VersionKind::Slowed);
            continue;
        }
        if len >= 3 && words[len - 2] == "slowed" && words[len - 1] == "down" {
            words.truncate(len - 2);
            kinds.insert(VersionKind::Slowed);
            continue;
        }
        if len >= 3
            && (words[len - 2] == "sped" || words[len - 2] == "speed")
            && words[len - 1] == "up"
        {
            words.truncate(len - 2);
            kinds.insert(VersionKind::SpedUp);
            continue;
        }
        if len >= 3 && words[len - 2] == "radio" && words[len - 1] == "edit" {
            words.truncate(len - 2);
            kinds.insert(VersionKind::RadioEdit);
            continue;
        }
        if len >= 3
            && words[len - 2] == "extended"
            && (words[len - 1] == "mix" || words[len - 1] == "version")
        {
            words.truncate(len - 2);
            kinds.insert(VersionKind::Extended);
            continue;
        }
        match words[len - 1].as_str() {
            "slowed" => {
                words.pop();
                kinds.insert(VersionKind::Slowed);
            }
            "spedup" | "speedup" => {
                words.pop();
                kinds.insert(VersionKind::SpedUp);
            }
            "nightcore" => {
                words.pop();
                kinds.insert(VersionKind::Nightcore);
            }
            "remix" | "rmx" => {
                words.pop();
                kinds.insert(VersionKind::Remix);
            }
            "acoustic" => {
                words.pop();
                kinds.insert(VersionKind::Acoustic);
            }
            "instrumental" => {
                words.pop();
                kinds.insert(VersionKind::Instrumental);
            }
            _ => break,
        }
    }
}

/// Normalizes track titles to their base title for comparison.
pub fn normalize_title(raw: &str) -> String {
    extract_version_profile(raw).base_title
}

/// Returns the primary (first) artist string before collaboration separators, preserving
/// original casing for API query parameters (e.g. LRCLIB step-2 `/get` without `album_name`).
pub fn primary_artist(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '\u{200b}' | '\u{2060}'..='\u{2064}' | '\u{feff}'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let head = split_inline_feat(trimmed).map(|(h, _)| h).unwrap_or(trimmed);
    let mut best = head;
    for sep in [",", ";", " & ", " / ", "/", "、", " × ", " x "] {
        if let Some((before, _)) = best.split_once(sep)
            && !before.trim().is_empty()
        {
            best = before.trim();
        }
    }
    best.trim().to_string()
}

/// Normalizes the primary artist name for metadata comparison.
pub fn normalize_artist(raw: &str) -> String {
    normalize_alnum(&primary_artist(raw))
}

fn split_artist_names(raw: &str) -> Vec<String> {
    let mut parts = vec![raw.to_string()];
    for sep in [
        ",",
        ";",
        " & ",
        " / ",
        "/",
        "、",
        " × ",
        " x ",
        " feat. ",
        " feat ",
        " ft. ",
        " ft ",
        " featuring ",
        " with ",
    ] {
        let mut next = Vec::new();
        for p in parts {
            // Case-insensitive split for word separators
            let low = p.to_ascii_lowercase();
            let mut from = 0;
            while let Some(rel) = low[from..].find(sep) {
                let idx = from + rel;
                if p.is_char_boundary(idx) && p.is_char_boundary(idx + sep.len()) {
                    next.push(p[from..idx].to_string());
                    from = idx + sep.len();
                } else {
                    break;
                }
            }
            next.push(p[from..].to_string());
        }
        parts = next;
    }
    let mut out = Vec::new();
    for p in parts {
        let norm = normalize_alnum(&p);
        if !norm.is_empty() && !out.contains(&norm) {
            out.push(norm);
        }
    }
    out
}

fn fold_diacritic(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ž' | 'ź' | 'ż' => 'z',
        'š' | 'ś' | 'ŝ' | 'ş' => 's',
        'ё' => 'е',
        'й' => 'и',
        other => other,
    }
}

fn normalize_alnum(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for ch in s.chars() {
        // Collapse intra-word apostrophes (`It's` -> `its`) so punctuation variants match.
        if matches!(ch, '\'' | '’' | '`') {
            continue;
        }
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(fold_diacritic(lc));
            }
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

fn artist_tokens(artists: &[String]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for a in artists {
        for tok in a.split_whitespace() {
            if !tok.is_empty() {
                set.insert(tok.to_string());
            }
        }
    }
    set
}

fn whole_word_contains(haystack: &str, needle: &str) -> bool {
    if needle.chars().count() < 4 {
        return false;
    }
    let h_words: Vec<&str> = haystack.split_whitespace().collect();
    let n_words: Vec<&str> = needle.split_whitespace().collect();
    if n_words.is_empty() || h_words.len() < n_words.len() {
        return false;
    }
    h_words
        .windows(n_words.len())
        .any(|w| w == n_words.as_slice())
}

fn versions_compatible(
    q_prof: &TrackVersionProfile,
    c_prof: &TrackVersionProfile,
    q_artist_tokens: &BTreeSet<String>,
    c_artist_tokens: &BTreeSet<String>,
) -> bool {
    // Version qualifiers (Remix, Slowed, SpedUp, Nightcore, Live, Acoustic, Extended,
    // RadioEdit, Instrumental, Demo, Karaoke) must match strictly and symmetrically.
    if q_prof.kinds != c_prof.kinds {
        return false;
    }
    if q_prof.kinds.contains(&VersionKind::Remix) {
        let q_rem = &q_prof.remix_tokens;
        let c_rem = &c_prof.remix_tokens;
        match (q_rem.is_empty(), c_rem.is_empty()) {
            (true, true) => {}
            (false, false) => {
                if q_rem != c_rem {
                    // Allow subset only when the extra tokens appear in the other side's artist credits.
                    let q_in_c = q_rem
                        .iter()
                        .all(|t| c_rem.contains(t) || c_artist_tokens.contains(t));
                    let c_in_q = c_rem
                        .iter()
                        .all(|t| q_rem.contains(t) || q_artist_tokens.contains(t));
                    if !(q_in_c && c_in_q) {
                        return false;
                    }
                }
            }
            (false, true) => {
                // Query names a specific remixer, candidate only says generic "Remix":
                // accept ONLY if the remixer tokens appear in candidate's artist list.
                if !q_rem.iter().all(|t| c_artist_tokens.contains(t)) {
                    return false;
                }
            }
            (true, false) => {
                // Candidate names a specific remixer, query only says generic "Remix":
                // accept ONLY if the remixer tokens appear in query's artist list.
                if !c_rem.iter().all(|t| q_artist_tokens.contains(t)) {
                    return false;
                }
            }
        }
    }
    true
}

/// Shared strict matcher used by LRCLIB (`/get` step 1, `/get` step 2, `/search`)
/// and NetEase Cloud Music search candidates.
///
/// Enforces:
/// - Exact/high-overlap base title matching
/// - Strict version & specific remix identity checking
/// - Primary/multi-artist verification
/// - Strict `<= 5s` duration tolerance (clamped by `STRICT_MAX_DURATION_TOLERANCE_SECS`)
fn score_track_candidate(
    cand_title: &str,
    cand_artist: &str,
    cand_album: Option<&str>,
    cand_duration_ms: Option<i64>,
    query: &crate::lyrics::Query,
    tolerance_secs: u32,
    extra_version_hints: &[String],
) -> Option<(i32, Option<i32>)> {
    let q_prof = extract_version_profile(&query.title);
    let mut c_prof = extract_version_profile(cand_title);

    // Fold version-bearing alias strings (common on NetEase, e.g. `alias: ["It's Different Remix"]`)
    // into candidate's version profile without corrupting `base_title` with marketing text.
    for hint in extra_version_hints {
        let mut hint_kinds = BTreeSet::new();
        let mut hint_remix = BTreeSet::new();
        let mut hint_feat = Vec::new();
        if classify_segment(hint, &mut hint_kinds, &mut hint_remix, &mut hint_feat)
            && !hint_kinds.is_empty()
        {
            c_prof.kinds.extend(hint_kinds);
            c_prof.remix_tokens.extend(hint_remix);
            c_prof.featured_artists.extend(hint_feat);
        }
    }

    if q_prof.base_title.is_empty() || c_prof.base_title.is_empty() {
        return None;
    }

    // 1. Base title matching (strict; avoids false substring matches like "week" in "fashion week")
    let mut score = 0i32;
    if c_prof.base_title == q_prof.base_title {
        score += 120;
    } else {
        let q_words: BTreeSet<&str> = q_prof.base_title.split_whitespace().collect();
        let c_words: BTreeSet<&str> = c_prof.base_title.split_whitespace().collect();
        if !q_words.is_empty() && q_words == c_words {
            score += 105;
        } else {
            let shared = q_words.intersection(&c_words).count();
            let min_len = q_words.len().min(c_words.len());
            let max_len = q_words.len().max(c_words.len());
            if min_len >= 2 && shared == min_len && shared * 4 >= max_len * 3 {
                score += 65;
            } else {
                return None;
            }
        }
    }

    // 2. Artist matching (supports multi-artist credits & featured artists while verifying primary)
    let mut q_artists = split_artist_names(&query.artist);
    for fa in &q_prof.featured_artists {
        if !q_artists.contains(fa) {
            q_artists.push(fa.clone());
        }
    }
    let mut c_artists = split_artist_names(cand_artist);
    for fa in &c_prof.featured_artists {
        if !c_artists.contains(fa) {
            c_artists.push(fa.clone());
        }
    }

    let q_art_toks = artist_tokens(&q_artists);
    let c_art_toks = artist_tokens(&c_artists);

    // 3. Strict version & specific remix compatibility check
    if !versions_compatible(&q_prof, &c_prof, &q_art_toks, &c_art_toks) {
        return None;
    }
    if !q_prof.kinds.is_empty() {
        score += 35;
    }

    if !q_artists.is_empty() && !c_artists.is_empty() {
        let q_primary = &q_artists[0];
        let c_primary = &c_artists[0];
        if c_primary == q_primary {
            score += 100;
        } else if c_artists.iter().any(|a| a == q_primary)
            || q_artists.iter().any(|a| a == c_primary)
        {
            score += 90;
        } else if whole_word_contains(c_primary, q_primary)
            || whole_word_contains(q_primary, c_primary)
        {
            score += 55;
        } else {
            return None;
        }
    } else if !q_artists.is_empty() {
        return None;
    }

    // 4. Optional album bonus
    let q_album = normalize_alnum(&query.album);
    if !q_album.is_empty()
        && let Some(c_alb) = cand_album
        && normalize_alnum(c_alb) == q_album
    {
        score += 25;
    }

    // 5. Strict duration check (clamped strictly to <= 5s)
    let mut duration_delta_ms = None;
    if query.duration_ms > 0 {
        let max_drift_ms =
            i64::from(tolerance_secs.clamp(1, STRICT_MAX_DURATION_TOLERANCE_SECS)) * 1000;
        match cand_duration_ms.filter(|&ms| ms > 0) {
            Some(rec_ms) => {
                let delta_ms = (rec_ms - i64::from(query.duration_ms)).abs();
                if delta_ms > max_drift_ms {
                    return None;
                }
                duration_delta_ms = Some((rec_ms - i64::from(query.duration_ms)) as i32);
                score += 80 - ((delta_ms / 100) as i32).min(50);
            }
            None => {
                // Non-original versions (remix/slowed/sped up/extended/radio edit/live)
                // require a verifiable duration so wrong arrangements never slip through.
                if !q_prof.kinds.is_empty() {
                    return None;
                }
                score -= 25;
            }
        }
    }

    Some((score, duration_delta_ms))
}

/// Scores an LRCLIB candidate record against `query` using strict base-title, artist,
/// version/remix, `<= 5s` duration tolerance, and authentic timing granularity checks.
/// Returns `None` if the candidate fails any metadata, version, or duration check.
pub fn score_candidate_match(
    record: &LrclibRecord,
    query: &crate::lyrics::Query,
    tolerance_secs: u32,
) -> Option<(i32, Option<i32>)> {
    let rec_ms = record
        .duration
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|d| (d * 1000.0).round() as i64);

    let (mut score, duration_delta_ms) = score_track_candidate(
        &record.track_name,
        &record.artist_name,
        record.album_name.as_deref(),
        rec_ms,
        query,
        tolerance_secs,
        &[],
    )?;

    // Prefer authentic word/syllable sync > line sync > instrumental > plain text
    // (never trust `hasWordSync: true` blindly without parsed Lyricsfile word timings).
    let mut best_bonus: Option<i32> = None;
    if let Some(synced) = record.synced_lyrics.as_deref()
        && !synced.trim().is_empty()
    {
        best_bonus = Some(if synced.contains('<') && synced.contains('>') {
            60
        } else {
            35
        });
    }
    if best_bonus.is_none_or(|b| b < 60)
        && let Some(lf) = record.parsed_lyricsfile(LyricsSource::Lrclib)
    {
        let lf_bonus = if lf.instrumental {
            20
        } else {
            match lf.precision {
                TimingPrecision::Syllable | TimingPrecision::Word => 60,
                TimingPrecision::Line => 35,
                TimingPrecision::Plain => 10,
            }
        };
        best_bonus = Some(best_bonus.map_or(lf_bonus, |b| b.max(lf_bonus)));
    }
    if record.instrumental {
        best_bonus = Some(best_bonus.map_or(20, |b| b.max(20)));
    }
    if record
        .plain_lyrics
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty())
    {
        best_bonus = Some(best_bonus.map_or(10, |b| b.max(10)));
    }
    score += best_bonus?;

    Some((score, duration_delta_ms))
}

/// Validates a custom user-configured LRCLIB-compatible base URL syntactically without
/// performing any blocking DNS lookup (safe to call from any thread).
///
/// Enforces HTTPS on standard port 443, forbids embedded credentials, blocks local/private/
/// link-local/Spotify hosts and non-public IP literals. Async network execution MUST also
/// run `validate_custom_lrclib_url_async` to verify resolved IPs without blocking.
pub fn validate_custom_lrclib_url(raw: &str, allow_local_test: bool) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Custom LRCLIB URL is empty".into());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| "Invalid custom LRCLIB URL".to_string())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Custom LRCLIB URL must not embed credentials".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("Custom LRCLIB URL must not include a query string or fragment".into());
    }
    if allow_local_test
        && parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port().is_some()
    {
        return Ok(trimmed.to_string());
    }
    validate_external_https_url_syntax(&parsed, "Custom LRCLIB")?;
    Ok(trimmed.to_string())
}

/// Asynchronously validates a custom user-configured LRCLIB-compatible base URL, performing
/// both syntactic checks and non-blocking DNS resolution (`tokio::net::lookup_host`) to
/// reject hostnames resolving to loopback, private, link-local, or other non-public IPs.
pub async fn validate_custom_lrclib_url_async(
    raw: &str,
    allow_local_test: bool,
) -> Result<String, String> {
    let validated = validate_custom_lrclib_url(raw, allow_local_test)?;
    if allow_local_test && validated.starts_with("http://127.0.0.1:") {
        return Ok(validated);
    }
    let parsed = reqwest::Url::parse(&validated)
        .map_err(|_| "Invalid custom LRCLIB URL".to_string())?;
    let (host, port) = validate_external_https_url_syntax(&parsed, "Custom LRCLIB")?;
    if host.parse::<std::net::IpAddr>().is_err() {
        verify_host_public_dns_async(&host, port, "Custom lyrics").await?;
    }
    Ok(validated)
}

fn validate_external_https_url_syntax(
    parsed: &reqwest::Url,
    label: &str,
) -> Result<(String, u16), String> {
    if parsed.scheme() != "https" {
        return Err(format!("{label} endpoint must use https://"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!("{label} URL must not embed credentials"));
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    if port != 443 {
        return Err(format!(
            "{label} endpoint must use standard HTTPS port 443 (got {port})"
        ));
    }
    let raw_host = parsed
        .host_str()
        .unwrap_or("")
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    let host = raw_host.trim_end_matches('.');
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "spotify.com"
        || host.ends_with(".spotify.com")
    {
        return Err(format!("Blocked {label} host: {host}"));
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>()
        && !is_public_ip_addr(ip)
    {
        return Err(format!("{label} host resolves to non-public IP: {ip}"));
    }
    Ok((host.to_string(), port))
}

async fn verify_host_public_dns_async(
    host: &str,
    port: u16,
    label: &str,
) -> Result<(), String> {
    verify_host_public_dns_with(host, port, label, |h, p| async move {
        tokio::net::lookup_host((h.as_str(), p))
            .await
            .map(|iter| iter.collect::<Vec<_>>())
    })
    .await
}

async fn verify_host_public_dns_with<F, Fut>(
    host: &str,
    port: u16,
    label: &str,
    resolver: F,
) -> Result<(), String>
where
    F: FnOnce(String, u16) -> Fut,
    Fut: std::future::Future<Output = std::io::Result<Vec<std::net::SocketAddr>>>,
{
    match tokio::time::timeout(DNS_CHECK_TIMEOUT, resolver(host.to_string(), port)).await {
        Ok(Ok(addrs)) => {
            for addr in addrs {
                if !is_public_ip_addr(addr.ip()) {
                    return Err(format!(
                        "{label} host '{host}' resolved to non-public IP: {}",
                        addr.ip()
                    ));
                }
            }
            Ok(())
        }
        Ok(Err(_)) => {
            // Local DNS may be unavailable behind a remote-DNS proxy (e.g. SOCKS5);
            // syntactic checks already rejected local/private literals and reserved suffixes,
            // and direct connections fail safely if the host cannot be resolved.
            Ok(())
        }
        Err(_) => Err(format!("{label} host '{host}' DNS validation timed out")),
    }
}

async fn validate_redirect_target_url_async(url: &reqwest::Url) -> Result<(), String> {
    validate_redirect_target_url_with_resolver(url, |h, p| async move {
        tokio::net::lookup_host((h.as_str(), p))
            .await
            .map(|iter| iter.collect::<Vec<_>>())
    })
    .await
}

async fn validate_redirect_target_url_with_resolver<F, Fut>(
    url: &reqwest::Url,
    resolver: F,
) -> Result<(), String>
where
    F: FnOnce(String, u16) -> Fut,
    Fut: std::future::Future<Output = std::io::Result<Vec<std::net::SocketAddr>>>,
{
    let (host, port) = validate_external_https_url_syntax(url, "Redirect target")?;
    if host.parse::<std::net::IpAddr>().is_err() {
        verify_host_public_dns_with(&host, port, "Redirect target", resolver).await?;
    }
    Ok(())
}

fn is_public_ip_addr(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(a == 0
                || v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || (a == 100 && (b & 0b1100_0000) == 64)
                || (a == 192 && b == 0 && c == 0)
                || (a == 192 && b == 0 && c == 2)
                || (a == 198 && (b == 18 || b == 19))
                || (a == 198 && b == 51 && c == 100)
                || (a == 203 && b == 0 && c == 113)
                || a >= 240)
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip_addr(std::net::IpAddr::V4(v4));
            }
            let segs = v6.segments();
            // RFC 6052 well-known NAT64 prefix 64:ff9b::/96 embeds IPv4 in low 32 bits.
            if segs[0] == 0x0064
                && segs[1] == 0xff9b
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0
            {
                let v4 = std::net::Ipv4Addr::new(
                    (segs[6] >> 8) as u8,
                    (segs[6] & 0xff) as u8,
                    (segs[7] >> 8) as u8,
                    (segs[7] & 0xff) as u8,
                );
                return is_public_ip_addr(std::net::IpAddr::V4(v4));
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00
                || (segs[0] & 0xffc0) == 0xfe80
                || (segs[0] & 0xffc0) == 0xfec0
                || (segs[0] == 0x2001 && segs[1] == 0x0db8))
        }
    }
}

/// Sends a GET request with bounded, SSRF-safe redirect following (HTTPS-only, public host/IP,
/// non-blocking async DNS validation on every redirect hop). Never echoes URLs or query strings
/// in error messages so secrets in custom endpoints cannot leak.
async fn send_safe_lyrics_get(
    http: &reqwest::Client,
    url: &str,
    params: &[(&str, &str)],
    timeout: Option<Duration>,
    netease_referer: bool,
    provider_name: &str,
) -> Result<reqwest::Response, String> {
    let mut current_url = reqwest::Url::parse_with_params(url, params)
        .map_err(|_| format!("{provider_name} request URL invalid"))?;

    for hop in 0..=MAX_PROVIDER_REDIRECTS {
        let mut req = http
            .get(current_url.clone())
            .header(reqwest::header::USER_AGENT, LYRICS_USER_AGENT)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(t) = timeout {
            req = req.timeout(t);
        }
        if netease_referer {
            let send_referer = current_url.host_str().is_some_and(|h| {
                let h = h.trim_end_matches('.').to_ascii_lowercase();
                h == "music.163.com"
                    || h.ends_with(".music.163.com")
                    || (hop == 0 && (h == "127.0.0.1" || h == "localhost"))
            });
            if send_referer {
                req = req.header(reqwest::header::REFERER, "https://music.163.com/");
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("{provider_name} HTTP error: {}", e.without_url()))?;

        if !is_http_redirect(resp.status()) {
            return Ok(resp);
        }
        if hop >= MAX_PROVIDER_REDIRECTS {
            return Err(format!(
                "{provider_name} exceeded maximum redirects ({MAX_PROVIDER_REDIRECTS})"
            ));
        }
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("{provider_name} redirect missing valid Location header"))?;
        let next_url = current_url
            .join(location)
            .map_err(|_| format!("{provider_name} redirect returned invalid Location URL"))?;
        validate_redirect_target_url_async(&next_url)
            .await
            .map_err(|reason| format!("{provider_name} blocked unsafe redirect: {reason}"))?;
        current_url = next_url;
    }

    Err(format!(
        "{provider_name} exceeded maximum redirects ({MAX_PROVIDER_REDIRECTS})"
    ))
}

/// Streams a response body incrementally up to `max_bytes`, enforcing the safety cap even
/// for `Transfer-Encoding: chunked` or compressed responses with no `Content-Length` header.
async fn read_response_body_capped(
    mut resp: reqwest::Response,
    max_bytes: usize,
    provider_name: &str,
) -> Result<Vec<u8>, String> {
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(format!(
            "{provider_name} response exceeded {} KiB safety cap",
            max_bytes / 1024
        ));
    }
    let initial_cap = resp
        .content_length()
        .and_then(|n| usize::try_from(n).ok())
        .map(|n| n.min(max_bytes).min(64 * 1024))
        .unwrap_or(0);
    let mut body = Vec::with_capacity(initial_cap);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("{provider_name} read error: {}", e.without_url()))?
    {
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "{provider_name} response body exceeded {} KiB safety cap",
                max_bytes / 1024
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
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

/// Fetches lyrics from an LRCLIB-compatible API endpoint using:
/// 1. Exact `/get` with `album_name` (when present)
/// 2. Exact `/get` WITHOUT `album_name` using the primary artist
/// 3. Strictly-validated `/search` fallback (plus base-title search if punctuation differs)
///
/// Every candidate from `/get` and `/search` is strictly verified for base title, artist,
/// version/remix identity, and `<= 5s` duration tolerance before being accepted.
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

    let primary = primary_artist(artist);
    let primary_str = if primary.is_empty() { artist } else { primary.as_str() };
    let album = query.album.trim();
    let base = api_base.trim_end_matches('/');
    if endpoint_cooldown_active(base) {
        return Err("LRCLIB rate-limited; honoring Retry-After cooldown".into());
    }
    let duration_secs = ((f64::from(query.duration_ms)) / 1000.0).round() as u32;
    let duration_str = duration_secs.to_string();
    let exact_url = format!("{base}/get");

    let mut exact_err: Option<String> = None;
    let mut best_plain: Option<(SyncedLyrics, i32, Option<i32>)> = None;

    // 1. Exact `/get` WITH `album_name` (when album metadata is available)
    if !album.is_empty() {
        let mut params = vec![
            ("artist_name", artist),
            ("track_name", title),
            ("album_name", album),
        ];
        if query.duration_ms > 0 {
            params.push(("duration", duration_str.as_str()));
        }
        match lrclib_get_json::<LrclibRecord>(http, base, &exact_url, &params).await {
            Ok(Some(rec)) => {
                if let Some((score, delta)) = score_candidate_match(&rec, query, tolerance_secs)
                    && let Some(lyrics) = rec.to_synced_lyrics(source)
                {
                    if lyrics.precision >= TimingPrecision::Line || lyrics.instrumental {
                        return Ok(Some((lyrics, score + 40, delta)));
                    }
                    best_plain = Some((lyrics, score, delta));
                }
            }
            Ok(None) => {}
            Err(LrclibHttpError::RateLimited(msg)) | Err(LrclibHttpError::Transport(msg)) => {
                // Honor Retry-After strictly and fail fast on transport/timeout errors:
                // do NOT fall through to step-2 `/get` or `/search` on the same unreachable host.
                return Err(msg);
            }
            Err(LrclibHttpError::Other(msg)) => {
                exact_err = Some(msg);
            }
        }
    }

    // 2. Exact `/get` WITHOUT `album_name`, using primary artist
    {
        let mut params = vec![("artist_name", primary_str), ("track_name", title)];
        if query.duration_ms > 0 {
            params.push(("duration", duration_str.as_str()));
        }
        match lrclib_get_json::<LrclibRecord>(http, base, &exact_url, &params).await {
            Ok(Some(rec)) => {
                if let Some((score, delta)) = score_candidate_match(&rec, query, tolerance_secs)
                    && let Some(lyrics) = rec.to_synced_lyrics(source)
                {
                    if lyrics.precision >= TimingPrecision::Line || lyrics.instrumental {
                        return Ok(Some((lyrics, score + 30, delta)));
                    }
                    if best_plain.as_ref().is_none_or(|(_, s, _)| score > *s) {
                        best_plain = Some((lyrics, score, delta));
                    }
                }
            }
            Ok(None) => {}
            Err(LrclibHttpError::RateLimited(msg)) | Err(LrclibHttpError::Transport(msg)) => {
                // Honor Retry-After strictly and fail fast on transport/timeout errors:
                // do NOT fall through to `/search`.
                if let Some(plain) = best_plain {
                    return Ok(Some(plain));
                }
                return Err(msg);
            }
            Err(LrclibHttpError::Other(msg)) => {
                if exact_err.is_none() {
                    exact_err = Some(msg);
                }
            }
        }
    }

    // 3. Strictly-validated `/search` fallback
    let search_url = format!("{base}/search");
    let first_search = lrclib_get_json::<Vec<LrclibRecord>>(
        http,
        base,
        &search_url,
        &[("artist_name", primary_str), ("track_name", title)],
    )
    .await;

    let mut search_best: Option<(SyncedLyrics, i32, Option<i32>)> = None;
    let mut search_err: Option<String> = None;
    match first_search {
        Ok(Some(candidates)) => {
            search_best = pick_best_lrclib_candidate(candidates, query, tolerance_secs, source);
            // If exact title punctuation (e.g. `—` vs `(...)` in remix titles) yielded no
            // validated match, issue one bounded fallback search with the base title so
            // all versions are returned and filtered strictly by version/remix + ±5s duration.
            if search_best.is_none() {
                let base_title = extract_version_profile(title).base_title;
                if !base_title.is_empty() && !base_title.eq_ignore_ascii_case(title) {
                    match lrclib_get_json::<Vec<LrclibRecord>>(
                        http,
                        base,
                        &search_url,
                        &[
                            ("artist_name", primary_str),
                            ("track_name", base_title.as_str()),
                        ],
                    )
                    .await
                    {
                        Ok(Some(more)) => {
                            search_best =
                                pick_best_lrclib_candidate(more, query, tolerance_secs, source);
                        }
                        Ok(None) => {}
                        Err(err) => {
                            search_err = Some(err.into_message());
                        }
                    }
                }
            }
        }
        Ok(None) => {}
        Err(err) => {
            if let Some(plain) = best_plain {
                return Ok(Some(plain));
            }
            return Err(err.into_message());
        }
    }

    match (search_best, best_plain) {
        (Some(found), Some(plain)) => {
            if found.0.precision > plain.0.precision
                || (found.0.precision == plain.0.precision && found.1 >= plain.1)
            {
                Ok(Some(found))
            } else {
                Ok(Some(plain))
            }
        }
        (Some(found), None) => Ok(Some(found)),
        (None, Some(plain)) => Ok(Some(plain)),
        (None, None) => {
            if let Some(err) = search_err.or(exact_err) {
                Err(err)
            } else {
                Ok(None)
            }
        }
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

// ---------------------------------------------------------------------------
// NetEase Cloud Music Token-Free Public Lyrics Provider (YRC + LRC)
// ---------------------------------------------------------------------------

/// Treats explicit JSON `null` values the same as omitted fields so nullable NetEase
/// fields (`"songs": null`, `"alias": null`, `"lyric": null`, etc.) never fail decode.
fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn sanitize_provider_message(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(64)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[derive(Clone, Debug, Default, Deserialize)]
struct NeteaseSearchResponse {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    code: i32,
    #[serde(default, alias = "message")]
    msg: Option<String>,
    #[serde(default)]
    result: Option<NeteaseSearchResult>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct NeteaseSearchResult {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    songs: Vec<NeteaseSong>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct NeteaseSong {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    id: u64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    name: String,
    #[serde(default, alias = "ar", deserialize_with = "deserialize_null_default")]
    artists: Vec<NeteaseArtist>,
    #[serde(default, alias = "al")]
    album: Option<NeteaseAlbum>,
    #[serde(default, alias = "dt", deserialize_with = "deserialize_null_default")]
    duration: u64,
    #[serde(default, alias = "alia", deserialize_with = "deserialize_null_default")]
    alias: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct NeteaseArtist {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct NeteaseAlbum {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct NeteaseLyricResponse {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    code: i32,
    #[serde(default, alias = "message")]
    msg: Option<String>,
    #[serde(
        default,
        rename = "pureMusic",
        deserialize_with = "deserialize_null_default"
    )]
    pure_music: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    nolyric: bool,
    #[serde(default)]
    yrc: Option<NeteaseLyricField>,
    #[serde(default)]
    lrc: Option<NeteaseLyricField>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct NeteaseLyricField {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    lyric: String,
}

fn netease_rate_gate() -> &'static tokio::sync::Mutex<Option<Instant>> {
    static GATE: OnceLock<tokio::sync::Mutex<Option<Instant>>> = OnceLock::new();
    GATE.get_or_init(|| tokio::sync::Mutex::new(None))
}

async fn netease_polite_wait(api_base: &str) {
    // Skip pacing against local loopback mock servers in automated tests.
    if api_base.starts_with("http://127.0.0.1:") || api_base.starts_with("http://localhost:") {
        return;
    }
    let mut guard = netease_rate_gate().lock().await;
    if let Some(last) = *guard {
        let elapsed = last.elapsed();
        if elapsed < NETEASE_MIN_INTERVAL {
            tokio::time::sleep(NETEASE_MIN_INTERVAL - elapsed).await;
        }
    }
    *guard = Some(Instant::now());
}

async fn netease_get_json<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    api_base: &str,
    url: &str,
    params: &[(&str, &str)],
) -> Result<Option<T>, String> {
    netease_polite_wait(api_base).await;
    let resp = send_safe_lyrics_get(
        http,
        url,
        params,
        Some(NETEASE_HTTP_TIMEOUT),
        true,
        "NetEase",
    )
    .await?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status == reqwest::StatusCode::FORBIDDEN
    {
        return Err(format!("NetEase rate-limited or blocked ({status})"));
    }
    if !status.is_success() {
        return Err(format!("NetEase HTTP {status}"));
    }
    let bytes = read_response_body_capped(resp, MAX_PROVIDER_BODY_BYTES, "NetEase").await?;
    let parsed = serde_json::from_slice::<T>(&bytes)
        .map_err(|e| format!("NetEase JSON decode error: {e}"))?;
    Ok(Some(parsed))
}

/// Fetches synchronized lyrics from NetEase Cloud Music's token-free public API:
/// - Searches with bounded request budget (`<= 2` search calls)
/// - Strictly validates every candidate on base title, artists, version/remix, and `<= 5s` duration
/// - Fetches lyrics for at most top `2` validated candidates
/// - Prefers authentic word/syllable-synced YRC (`yrc.lyric`) over line-synced LRC (`lrc.lyric`)
/// - Filters JSON and technical metadata credit lines
/// - Uses the caller's token-free non-Spotify proxy-aware `reqwest::Client`
pub async fn fetch_netease_rich(
    http: &reqwest::Client,
    api_base: &str,
    query: &crate::lyrics::Query,
    tolerance_secs: u32,
) -> Result<Option<(SyncedLyrics, i32, Option<i32>)>, String> {
    let title = query.title.trim();
    let artist = query.artist.trim();
    if title.is_empty() || artist.is_empty() {
        return Ok(None);
    }

    let base = api_base.trim_end_matches('/');
    let search_url = format!("{base}/api/search/get/web");
    let lyric_url = format!("{base}/api/song/lyric");
    let primary = primary_artist(artist);
    let primary_str = if primary.is_empty() { artist } else { primary.as_str() };

    let mut search_queries = vec![format!("{primary_str} {title}")];
    let base_title = extract_version_profile(title).base_title;
    if !base_title.is_empty() && !base_title.eq_ignore_ascii_case(title) {
        let alt = format!("{primary_str} {base_title}");
        if !search_queries.contains(&alt) {
            search_queries.push(alt);
        }
    }

    let mut scored_songs: Vec<(u64, i32, Option<i32>)> = Vec::new();
    let mut seen_ids: BTreeSet<u64> = BTreeSet::new();
    let mut last_err: Option<String> = None;

    for search_q in search_queries.into_iter().take(MAX_NETEASE_SEARCH_REQUESTS) {
        let resp = match netease_get_json::<NeteaseSearchResponse>(
            http,
            base,
            &search_url,
            &[
                ("s", search_q.as_str()),
                ("type", "1"),
                ("limit", "8"),
                ("offset", "0"),
            ],
        )
        .await
        {
            Ok(Some(r)) => r,
            Ok(None) => continue,
            Err(e) => {
                last_err = Some(e);
                break;
            }
        };
        if resp.code != 200 {
            last_err = Some(match sanitize_provider_message(resp.msg.as_deref()) {
                Some(reason) => format!("NetEase search code {} ({reason})", resp.code),
                None => format!("NetEase search code {}", resp.code),
            });
            break;
        }
        let songs = resp.result.map(|r| r.songs).unwrap_or_default();
        for song in songs {
            if song.id == 0 || !seen_ids.insert(song.id) {
                continue;
            }
            let joined_artists = song
                .artists
                .iter()
                .map(|a| a.name.trim())
                .filter(|n| !n.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let cand_dur = (song.duration > 0).then_some(song.duration as i64);
            let cand_album = song.album.as_ref().map(|a| a.name.as_str());
            if let Some((score, delta)) = score_track_candidate(
                &song.name,
                &joined_artists,
                cand_album,
                cand_dur,
                query,
                tolerance_secs,
                &song.alias,
            ) {
                scored_songs.push((song.id, score, delta));
            }
        }
        if !scored_songs.is_empty() {
            break;
        }
    }

    if scored_songs.is_empty() {
        return match last_err {
            Some(err) => Err(err),
            None => Ok(None),
        };
    }

    scored_songs.sort_by(|a, b| b.1.cmp(&a.1));

    let mut best: Option<(SyncedLyrics, i32, Option<i32>)> = None;
    for (song_id, score, delta) in scored_songs.into_iter().take(MAX_NETEASE_LYRIC_FETCHES) {
        let id_str = song_id.to_string();
        let resp = match netease_get_json::<NeteaseLyricResponse>(
            http,
            base,
            &lyric_url,
            &[
                ("id", id_str.as_str()),
                // Pass `-1` so NetEase returns the latest YRC/LRC unconditionally
                // instead of skipping version-1 lyrics as "already cached by client".
                ("lv", "-1"),
                ("yv", "-1"),
                ("tv", "-1"),
                ("rv", "-1"),
            ],
        )
        .await
        {
            Ok(Some(r)) => r,
            Ok(None) => continue,
            Err(e) => {
                if best.is_none() {
                    last_err = Some(e);
                }
                break;
            }
        };
        if resp.code != 200 {
            if best.is_none() {
                last_err = Some(match sanitize_provider_message(resp.msg.as_deref()) {
                    Some(reason) => format!("NetEase lyric code {} ({reason})", resp.code),
                    None => format!("NetEase lyric code {}", resp.code),
                });
            }
            continue;
        }

        let candidate_lyrics = parse_netease_lyric_response(&resp, query);
        let Some(mut lyrics) = candidate_lyrics else {
            continue;
        };
        lyrics.annotate_language();

        let precision_bonus = match lyrics.precision {
            TimingPrecision::Syllable | TimingPrecision::Word => 60,
            TimingPrecision::Line => 35,
            TimingPrecision::Plain => 10,
        };
        let total_score = score + precision_bonus;

        let is_better = match &best {
            None => true,
            Some((prev, prev_score, _)) => {
                lyrics.precision > prev.precision
                    || (lyrics.precision == prev.precision && total_score > *prev_score)
            }
        };
        if is_better {
            best = Some((lyrics, total_score, delta));
        }
        // Stop immediately once we obtain authentic word/syllable timing or confirmed instrumental.
        if best
            .as_ref()
            .is_some_and(|(l, _, _)| l.precision >= TimingPrecision::Word || l.instrumental)
        {
            break;
        }
    }

    match best {
        Some(found) => Ok(Some(found)),
        None => match last_err {
            Some(err) => Err(err),
            None => Ok(None),
        },
    }
}

fn parse_netease_lyric_response(
    resp: &NeteaseLyricResponse,
    query: &crate::lyrics::Query,
) -> Option<SyncedLyrics> {
    if resp.pure_music {
        return Some(SyncedLyrics {
            lines: Vec::new(),
            interludes: Vec::new(),
            precision: TimingPrecision::Line,
            instrumental: true,
            source: LyricsSource::Netease,
            offset_ms: 0,
            language: None,
            unison_credit: None,
        });
    }
    // Priority 1: Authentic YRC word/syllable-synced karaoke
    let yrc_parsed = resp
        .yrc
        .as_ref()
        .map(|f| f.lyric.as_str())
        .filter(|s| !s.trim().is_empty())
        .and_then(|yrc| parse_yrc(yrc, LyricsSource::Netease));
    if let Some(ref parsed) = yrc_parsed
        && (parsed.precision >= TimingPrecision::Word || parsed.instrumental)
    {
        return Some(parsed.clone());
    }
    // Priority 2: Standard LRC fallback (filtered of technical lines)
    let lrc_parsed = resp
        .lrc
        .as_ref()
        .map(|f| f.lyric.as_str())
        .filter(|s| !s.trim().is_empty())
        .and_then(|lrc| parse_netease_lrc(lrc, &query.title, &query.artist));
    match (yrc_parsed, lrc_parsed) {
        (Some(y), Some(l)) => {
            if l.precision > y.precision || (l.precision == y.precision && l.lines.len() > y.lines.len()) {
                Some(l)
            } else {
                Some(y)
            }
        }
        (Some(y), None) => Some(y),
        (None, Some(l)) => Some(l),
        // `nolyric: true` without `pureMusic: true` means NetEase simply has no lyrics (clean Miss).
        (None, None) => {
            let _ = resp.nolyric;
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetryAfterPolicy {
    Absent,
    Wait(Duration),
    TooLong(Duration),
}

enum LrclibHttpError {
    RateLimited(String),
    Transport(String),
    Other(String),
}

impl LrclibHttpError {
    fn into_message(self) -> String {
        match self {
            Self::RateLimited(msg) | Self::Transport(msg) | Self::Other(msg) => msg,
        }
    }
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> RetryAfterPolicy {
    let Some(val) = headers.get(reqwest::header::RETRY_AFTER) else {
        return RetryAfterPolicy::Absent;
    };
    let parsed_secs = val
        .to_str()
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());
    match parsed_secs {
        Some(secs) => {
            let dur = Duration::from_secs(secs);
            if dur <= MAX_POLITE_RETRY_WAIT {
                RetryAfterPolicy::Wait(dur)
            } else {
                RetryAfterPolicy::TooLong(Duration::from_secs(secs.min(MAX_RECORDED_COOLDOWN_SECS)))
            }
        }
        None => {
            // Never shorten an HTTP-date or unparsed Retry-After value.
            RetryAfterPolicy::TooLong(DEFAULT_HTTP_DATE_COOLDOWN)
        }
    }
}

fn endpoint_cooldown_store() -> &'static Mutex<HashMap<[u8; 32], Instant>> {
    static STORE: OnceLock<Mutex<HashMap<[u8; 32], Instant>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn endpoint_cooldown_key(api_base: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(api_base.trim().trim_end_matches('/').as_bytes());
    hasher.finalize().into()
}

fn endpoint_cooldown_active(api_base: &str) -> bool {
    let key = endpoint_cooldown_key(api_base);
    let now = Instant::now();
    let mut guard = endpoint_cooldown_store()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    guard.retain(|_, until| *until > now);
    guard.get(&key).is_some_and(|until| *until > now)
}

fn record_endpoint_cooldown(api_base: &str, duration: Duration) {
    if duration.is_zero() {
        return;
    }
    let key = endpoint_cooldown_key(api_base);
    let now = Instant::now();
    let until = now + duration;
    let mut guard = endpoint_cooldown_store()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    guard.retain(|_, existing| *existing > now);
    if guard.len() >= MAX_COOLDOWN_ENTRIES && !guard.contains_key(&key) {
        if let Some(oldest_key) = guard
            .iter()
            .min_by_key(|(_, exp)| *exp)
            .map(|(k, _)| *k)
        {
            guard.remove(&oldest_key);
        }
    }
    guard
        .entry(key)
        .and_modify(|existing| {
            if until > *existing {
                *existing = until;
            }
        })
        .or_insert(until);
}

async fn lrclib_get_json<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    api_base: &str,
    url: &str,
    params: &[(&str, &str)],
) -> Result<Option<T>, LrclibHttpError> {
    if endpoint_cooldown_active(api_base) {
        return Err(LrclibHttpError::RateLimited(
            "LRCLIB rate-limited; honoring Retry-After cooldown".into(),
        ));
    }
    for attempt in 0..2 {
        let resp = send_safe_lyrics_get(http, url, params, None, false, "LRCLIB")
            .await
            .map_err(LrclibHttpError::Transport)?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            let policy = parse_retry_after(resp.headers());
            if attempt == 0 {
                match policy {
                    RetryAfterPolicy::Absent => {
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        continue;
                    }
                    RetryAfterPolicy::Wait(d) => {
                        tokio::time::sleep(d).await;
                        continue;
                    }
                    RetryAfterPolicy::TooLong(cooldown) => {
                        record_endpoint_cooldown(api_base, cooldown);
                        return Err(LrclibHttpError::RateLimited(format!(
                            "LRCLIB rate-limited ({status}); honoring Retry-After without early retry"
                        )));
                    }
                }
            } else {
                match policy {
                    RetryAfterPolicy::TooLong(cooldown) => {
                        record_endpoint_cooldown(api_base, cooldown);
                        return Err(LrclibHttpError::RateLimited(format!(
                            "LRCLIB rate-limited ({status}); honoring Retry-After after retry"
                        )));
                    }
                    RetryAfterPolicy::Wait(d) if status == reqwest::StatusCode::TOO_MANY_REQUESTS => {
                        record_endpoint_cooldown(api_base, d.max(Duration::from_secs(1)));
                        return Err(LrclibHttpError::RateLimited(format!(
                            "LRCLIB rate-limited ({status}) after retry"
                        )));
                    }
                    RetryAfterPolicy::Absent if status == reqwest::StatusCode::TOO_MANY_REQUESTS => {
                        record_endpoint_cooldown(api_base, Duration::from_secs(5));
                        return Err(LrclibHttpError::RateLimited(format!(
                            "LRCLIB rate-limited ({status}) after retry"
                        )));
                    }
                    _ => {
                        return Err(LrclibHttpError::Other(format!("LRCLIB HTTP {status}")));
                    }
                }
            }
        }
        if !status.is_success() {
            return Err(LrclibHttpError::Other(format!("LRCLIB HTTP {status}")));
        }
        let bytes = read_response_body_capped(resp, MAX_PROVIDER_BODY_BYTES, "LRCLIB")
            .await
            .map_err(LrclibHttpError::Other)?;
        let parsed = serde_json::from_slice::<T>(&bytes)
            .map_err(|e| LrclibHttpError::Other(format!("JSON decode error: {e}")))?;
        return Ok(Some(parsed));
    }
    Err(LrclibHttpError::RateLimited(
        "LRCLIB rate-limited after retry".into(),
    ))
}

/// Computes a deterministic automatic-lyrics cache key reflecting track metadata and every
/// lookup-affecting provider setting:
/// - Enabled provider priority order (`provider_order` filtered by `enabled_providers`)
/// - `prefer_authentic_word_sync`
/// - Clamped `duration_tolerance_secs`
/// - `custom_lrclib_url` (when `CustomLrclib` is enabled)
/// - `local_lyrics_dir` / `local_file` (when `LocalFiles` is enabled)
///
/// All settings (including `custom_lrclib_url` and local paths) are hashed with SHA-256 so
/// URL credentials, path tokens, query secrets, and filesystem paths never appear in the
/// cache key, cache filenames, or diagnostics.
pub fn lyrics_cache_key(
    uri: &str,
    query: &crate::lyrics::Query,
    local_file: Option<&Path>,
    cfg: &LyricsProviderConfig,
) -> String {
    let fp = settings_cache_fingerprint(cfg, local_file);
    let duration_secs = ((f64::from(query.duration_ms)) / 1000.0).round() as u32;
    format!(
        "v{CACHE_SCHEMA_VERSION}|{}|{}|{}|{}|{}|cfg:{fp}",
        uri,
        normalize_alnum(&query.artist),
        normalize_alnum(&query.title),
        normalize_alnum(&query.album),
        duration_secs,
    )
}

pub fn settings_cache_fingerprint(cfg: &LyricsProviderConfig, local_file: Option<&Path>) -> String {
    let mut sanitized = cfg.clone();
    sanitized.sanitize();

    let mut hasher = Sha256::new();
    // Recheck entries decided before the current provider decoders and matching rules.
    hasher.update(b"spotifast-lyrics-cfg-v6\0");

    // Ordered enabled non-UserEdits providers (exact priority order matters!).
    hasher.update(b"order:");
    for provider in &sanitized.provider_order {
        if *provider == LyricsProviderKind::UserEdits || !sanitized.is_enabled(*provider) {
            continue;
        }
        let tag: &[u8] = match provider {
            LyricsProviderKind::UserEdits => continue,
            LyricsProviderKind::LocalFiles => b"f",
            LyricsProviderKind::SpotifySession => b"s",
            LyricsProviderKind::Lrclib => b"l",
            LyricsProviderKind::Netease => b"n",
            LyricsProviderKind::Unison => b"unison",
            LyricsProviderKind::CustomLrclib => b"c",
        };
        hasher.update(tag);
        hasher.update(b",");
    }
    hasher.update(b"\0");

    hasher.update(if sanitized.prefer_authentic_word_sync {
        b"word_sync:1\0"
    } else {
        b"word_sync:0\0"
    });
    hasher.update(format!("tol:{}\0", sanitized.duration_tolerance_secs).as_bytes());

    if sanitized.is_enabled(LyricsProviderKind::CustomLrclib) {
        hasher.update(b"custom_url:");
        if let Some(url) = sanitized.custom_lrclib_url.as_deref() {
            hasher.update(url.trim().trim_end_matches('/').as_bytes());
        } else {
            hasher.update(b"<none>");
        }
        hasher.update(b"\0");
    } else {
        hasher.update(b"custom_url:<disabled>\0");
    }

    if sanitized.is_enabled(LyricsProviderKind::LocalFiles) {
        hasher.update(b"local_dir:");
        if let Some(dir) = sanitized.local_lyrics_dir.as_deref() {
            hasher.update(dir.to_string_lossy().as_bytes());
        } else {
            hasher.update(b"<none>");
        }
        hasher.update(b"\0local_file:");
        if let Some(file) = local_file {
            hasher.update(file.to_string_lossy().as_bytes());
        } else {
            hasher.update(b"<none>");
        }
        hasher.update(b"\0");
    } else {
        hasher.update(b"local_dir:<disabled>\0");
    }

    let digest = hasher.finalize();
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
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
    resolve_lyrics_unified_streaming(
        input,
        http,
        overrides_dir,
        rich_cache_dir,
        lrclib_base_override,
        allow_local_test_custom_url,
        spotify_fetcher,
        |_| {},
    )
    .await
}

/// Streaming variant of [`resolve_lyrics_unified`] that invokes `on_progress` as soon as
/// the first suitable lyrics match arrives while remaining providers continue checking
/// for higher-precision timing in the background.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_lyrics_unified_streaming<F, Fut, OnProgress>(
    input: LyricsLookupInput,
    http: Option<&reqwest::Client>,
    overrides_dir: PathBuf,
    rich_cache_dir: PathBuf,
    lrclib_base_override: Option<String>,
    allow_local_test_custom_url: bool,
    spotify_fetcher: F,
    on_progress: OnProgress,
) -> LyricsLookupOutcome
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<Option<serde_json::Value>, String>>,
    OnProgress: FnMut(LyricsLookupOutcome),
{
    let (netease_endpoint, unison_endpoint) = if lrclib_base_override.is_some() {
        // Offline test harness using only a local LRCLIB mock: do not reach live NetEase or Unison.
        (Some(String::new()), Some(String::new()))
    } else {
        (None, None)
    };
    resolve_lyrics_unified_streaming_with_all_endpoints(
        input,
        http,
        overrides_dir,
        rich_cache_dir,
        lrclib_base_override,
        netease_endpoint,
        unison_endpoint,
        allow_local_test_custom_url,
        spotify_fetcher,
        on_progress,
    )
    .await
}

/// Full multi-provider orchestrator accepting optional endpoint overrides for both LRCLIB
/// and NetEase Cloud Music (used in deterministic local mock tests).
#[allow(clippy::too_many_arguments)]
pub async fn resolve_lyrics_unified_with_endpoints<F, Fut>(
    input: LyricsLookupInput,
    http: Option<&reqwest::Client>,
    overrides_dir: PathBuf,
    rich_cache_dir: PathBuf,
    lrclib_base_override: Option<String>,
    netease_base_override: Option<String>,
    allow_local_test_custom_url: bool,
    spotify_fetcher: F,
) -> LyricsLookupOutcome
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<Option<serde_json::Value>, String>>,
{
    resolve_lyrics_unified_streaming_with_endpoints(
        input,
        http,
        overrides_dir,
        rich_cache_dir,
        lrclib_base_override,
        netease_base_override,
        allow_local_test_custom_url,
        spotify_fetcher,
        |_| {},
    )
    .await
}

struct RemoteProviderTaskResult {
    provider: LyricsProviderKind,
    attempt: ProviderAttempt,
    found: Option<(SyncedLyrics, i32, Option<i32>)>,
    transient_error: Option<String>,
}

fn is_third_party_http_provider(provider: LyricsProviderKind) -> bool {
    matches!(
        provider,
        LyricsProviderKind::Lrclib
            | LyricsProviderKind::Netease
            | LyricsProviderKind::Unison
            | LyricsProviderKind::CustomLrclib
    )
}

fn is_remote_provider(provider: LyricsProviderKind) -> bool {
    provider == LyricsProviderKind::SpotifySession || is_third_party_http_provider(provider)
}

fn preferred_lyrics_cache_key(base_key: &str, provider: LyricsProviderKind) -> String {
    let tag = match provider {
        LyricsProviderKind::UserEdits => "u",
        LyricsProviderKind::LocalFiles => "f",
        LyricsProviderKind::SpotifySession => "s",
        LyricsProviderKind::Lrclib => "l",
        LyricsProviderKind::Netease => "n",
        LyricsProviderKind::Unison => "unison",
        LyricsProviderKind::CustomLrclib => "c",
    };
    format!("{base_key}|pref:{tag}")
}

fn strict_source_to_provider(source: LyricsSource) -> Option<LyricsProviderKind> {
    match source {
        LyricsSource::UserImport => Some(LyricsProviderKind::UserEdits),
        LyricsSource::LocalAudioTag | LyricsSource::LocalSidecarFile => {
            Some(LyricsProviderKind::LocalFiles)
        }
        LyricsSource::SpotifySession => Some(LyricsProviderKind::SpotifySession),
        LyricsSource::Lrclib => Some(LyricsProviderKind::Lrclib),
        LyricsSource::Netease => Some(LyricsProviderKind::Netease),
        LyricsSource::Unison => Some(LyricsProviderKind::Unison),
        LyricsSource::CustomLrclib => Some(LyricsProviderKind::CustomLrclib),
        LyricsSource::Unknown | LyricsSource::SyntheticDemo => None,
    }
}

fn cached_source_matches_provider(source: LyricsSource, provider: LyricsProviderKind) -> bool {
    strict_source_to_provider(source) == Some(provider)
}

fn provider_is_sufficient(
    best: &Option<(LyricsProviderKind, SyncedLyrics, Option<i32>, i32)>,
    next_provider: LyricsProviderKind,
    prefer_authentic_word_sync: bool,
    preferred_provider: Option<LyricsProviderKind>,
    cached_fallback_seeded: bool,
) -> bool {
    let Some((cur_provider, cur, cur_delta, _)) = best else {
        return false;
    };
    if let Some(pref) = preferred_provider {
        // Keep saved edits available alongside the selected online source.
        if next_provider == pref || next_provider == LyricsProviderKind::UserEdits {
            return false;
        }
        if *cur_provider == pref || cached_fallback_seeded {
            return true;
        }
    }
    let lrclib_has_drift = *cur_provider == LyricsProviderKind::Lrclib
        && next_provider == LyricsProviderKind::Netease
        && cur.precision == TimingPrecision::Line
        && cur_delta.is_some_and(|d| d.unsigned_abs() > 1000);
    if cur.instrumental {
        return true;
    }
    let cur_start_only_word =
        cur.precision == TimingPrecision::Word && !word_timing_coverage(cur).1;
    let next_can_bound_words = matches!(
        next_provider,
        LyricsProviderKind::Unison
            | LyricsProviderKind::Netease
            | LyricsProviderKind::CustomLrclib
            | LyricsProviderKind::LocalFiles
            | LyricsProviderKind::SpotifySession
            | LyricsProviderKind::UserEdits
    );
    if prefer_authentic_word_sync && cur_start_only_word && next_can_bound_words {
        return false;
    }
    cur.precision >= TimingPrecision::Word
        || (!prefer_authentic_word_sync && !lrclib_has_drift)
}

fn sort_by_provider_order<T>(
    items: &mut [T],
    order: &[LyricsProviderKind],
    provider_of: impl Fn(&T) -> LyricsProviderKind,
) {
    items.sort_by_key(|item| {
        let p = provider_of(item);
        order.iter().position(|&o| o == p).unwrap_or(usize::MAX)
    });
}

fn build_provisional_outcome(
    best: &(LyricsProviderKind, SyncedLyrics, Option<i32>, i32),
    alternatives: &[(LyricsProviderKind, SyncedLyrics)],
    offset_ms: i32,
    base_report: &LyricsLookupReport,
    provider_order: &[LyricsProviderKind],
    preferred_provider: Option<LyricsProviderKind>,
    best_from_cache: bool,
) -> LyricsLookupOutcome {
    let (provider, lyrics, _, _) = best;
    let mut alts = alternatives.to_vec();
    sort_by_provider_order(&mut alts, provider_order, |(p, _)| *p);
    let mut report = base_report.clone();
    sort_by_provider_order(&mut report.attempts, provider_order, |a| a.provider);
    report.selected_provider = Some(*provider);
    report.selected_precision = Some(lyrics.precision);
    report.attribution = Some(provider.attribution().into());
    report.instrumental = lyrics.instrumental;
    report.from_cache = best_from_cache;
    report.searching_for_better = Some(*provider) != preferred_provider;
    let provider_original = if *provider == LyricsProviderKind::UserEdits {
        None
    } else {
        Some(lyrics.clone())
    };
    LyricsLookupOutcome {
        lyrics: Some(lyrics.clone()),
        provider_original,
        alternatives: alts,
        offset_ms,
        report,
        fatal_error: None,
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_third_party_http_provider(
    provider: LyricsProviderKind,
    client: reqwest::Client,
    query: crate::lyrics::Query,
    tolerance_secs: u32,
    lrclib_base_override: Option<String>,
    netease_base_override: Option<String>,
    unison_base_override: Option<String>,
    custom_lrclib_url: Option<String>,
    allow_local_test_custom_url: bool,
) -> RemoteProviderTaskResult {
    let t0 = Instant::now();
    match provider {
        LyricsProviderKind::Lrclib => {
            let api = lrclib_base_override
                .as_deref()
                .unwrap_or(DEFAULT_LRCLIB_API);
            match fetch_lrclib_rich(&client, api, &query, tolerance_secs, LyricsSource::Lrclib)
                .await
            {
                Ok(Some((lyrics, score, delta))) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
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
                    },
                    found: Some((lyrics, score, delta)),
                    transient_error: None,
                },
                Ok(None) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
                        provider,
                        status: AttemptStatus::Miss,
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    },
                    found: None,
                    transient_error: None,
                },
                Err(err) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
                        provider,
                        status: AttemptStatus::Error(err.clone()),
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    },
                    found: None,
                    transient_error: Some(err),
                },
            }
        }
        LyricsProviderKind::Netease | LyricsProviderKind::Unison => {
            let (name, result) = if provider == LyricsProviderKind::Unison {
                let api = unison_base_override
                    .as_deref()
                    .unwrap_or(unison::ENDPOINT);
                (
                    "Unison",
                    unison::fetch(&client, api, &query, tolerance_secs).await,
                )
            } else {
                let api = netease_base_override
                    .as_deref()
                    .unwrap_or(DEFAULT_NETEASE_API);
                (
                    "NetEase",
                    fetch_netease_rich(&client, api, &query, tolerance_secs).await,
                )
            };
            match result {
                Ok(Some((lyrics, score, delta))) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
                        provider,
                        status: if lyrics.instrumental {
                            AttemptStatus::Instrumental
                        } else {
                            AttemptStatus::Hit(lyrics.precision)
                        },
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: Some(score),
                        duration_delta_ms: delta,
                        note: Some(format!("{name} match score {score}")),
                    },
                    found: Some((lyrics, score, delta)),
                    transient_error: None,
                },
                Ok(None) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
                        provider,
                        status: AttemptStatus::Miss,
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    },
                    found: None,
                    transient_error: None,
                },
                Err(err) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
                        provider,
                        status: AttemptStatus::Error(err.clone()),
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    },
                    found: None,
                    transient_error: Some(err),
                },
            }
        }
        LyricsProviderKind::CustomLrclib => {
            let Some(raw_url) = custom_lrclib_url.as_deref() else {
                return RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
                        provider,
                        status: AttemptStatus::Skipped("no custom URL configured".into()),
                        latency_ms: 0,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    },
                    found: None,
                    transient_error: None,
                };
            };
            let validated =
                match validate_custom_lrclib_url_async(raw_url, allow_local_test_custom_url).await {
                    Ok(u) => u,
                    Err(e) => {
                        let transient = e.contains("timed out").then(|| e.clone());
                        return RemoteProviderTaskResult {
                            provider,
                            attempt: ProviderAttempt {
                                provider,
                                status: AttemptStatus::Error(e),
                                latency_ms: t0.elapsed().as_millis() as u32,
                                match_score: None,
                                duration_delta_ms: None,
                                note: None,
                            },
                            found: None,
                            transient_error: transient,
                        };
                    }
                };
            match fetch_lrclib_rich(
                &client,
                &validated,
                &query,
                tolerance_secs,
                LyricsSource::CustomLrclib,
            )
            .await
            {
                Ok(Some((lyrics, score, delta))) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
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
                    },
                    found: Some((lyrics, score, delta)),
                    transient_error: None,
                },
                Ok(None) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
                        provider,
                        status: AttemptStatus::Miss,
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    },
                    found: None,
                    transient_error: None,
                },
                Err(err) => RemoteProviderTaskResult {
                    provider,
                    attempt: ProviderAttempt {
                        provider,
                        status: AttemptStatus::Error(err.clone()),
                        latency_ms: t0.elapsed().as_millis() as u32,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    },
                    found: None,
                    transient_error: Some(err),
                },
            }
        }
        _ => RemoteProviderTaskResult {
            provider,
            attempt: ProviderAttempt {
                provider,
                status: AttemptStatus::Skipped("non-HTTP provider".into()),
                latency_ms: 0,
                match_score: None,
                duration_delta_ms: None,
                note: None,
            },
            found: None,
            transient_error: None,
        },
    }
}

/// Full streaming multi-provider orchestrator accepting optional endpoint overrides for both
/// LRCLIB and NetEase Cloud Music.
///
/// Behavior:
/// - Serves instant cache / `UserEdits` fast paths without network calls.
/// - Emits `on_progress` as soon as the first suitable lyrics match arrives while higher-precision
///   providers continue checking in the background.
/// - Fans out consecutive enabled third-party HTTP providers concurrently when
///   `prefer_authentic_word_sync` is active so slow or timing-out providers never delay the
///   first visible lyrics.
/// - Drops spawned provider tasks automatically if the caller aborts this future (e.g. track change).
#[allow(clippy::too_many_arguments)]
pub async fn resolve_lyrics_unified_streaming_with_endpoints<F, Fut, OnProgress>(
    input: LyricsLookupInput,
    http: Option<&reqwest::Client>,
    overrides_dir: PathBuf,
    rich_cache_dir: PathBuf,
    lrclib_base_override: Option<String>,
    netease_base_override: Option<String>,
    allow_local_test_custom_url: bool,
    spotify_fetcher: F,
    on_progress: OnProgress,
) -> LyricsLookupOutcome
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<Option<serde_json::Value>, String>>,
    OnProgress: FnMut(LyricsLookupOutcome),
{
    let unison_base_override = if lrclib_base_override.is_some() || netease_base_override.is_some()
    {
        // Offline test harness overriding LRCLIB or NetEase: avoid accidental live Unison calls.
        Some(String::new())
    } else {
        None
    };
    resolve_lyrics_unified_streaming_with_all_endpoints(
        input,
        http,
        overrides_dir,
        rich_cache_dir,
        lrclib_base_override,
        netease_base_override,
        unison_base_override,
        allow_local_test_custom_url,
        spotify_fetcher,
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn resolve_lyrics_unified_streaming_with_all_endpoints<F, Fut, OnProgress>(
    input: LyricsLookupInput,
    http: Option<&reqwest::Client>,
    overrides_dir: PathBuf,
    rich_cache_dir: PathBuf,
    lrclib_base_override: Option<String>,
    netease_base_override: Option<String>,
    unison_base_override: Option<String>,
    allow_local_test_custom_url: bool,
    spotify_fetcher: F,
    mut on_progress: OnProgress,
) -> LyricsLookupOutcome
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<Option<serde_json::Value>, String>>,
    OnProgress: FnMut(LyricsLookupOutcome),
{
    let mut cfg = input.config.clone();
    cfg.sanitize();
    let instrumental_version = explicitly_instrumental(&input.query.title);
    if instrumental_version {
        cfg.enabled_providers.retain(|&p| !is_remote_provider(p));
    }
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
    let preferred_provider = user_override.as_ref().and_then(|ov| ov.preferred_provider);
    let user_imported = user_override.and_then(|ov| ov.imported);
    let active_preferred = preferred_provider.filter(|&p| {
        cfg.is_enabled(p)
            && (p != LyricsProviderKind::UserEdits || user_imported.is_some())
            && (p != LyricsProviderKind::CustomLrclib || cfg.custom_lrclib_url.is_some())
    });

    // Check bounded positive/negative cache (v5 schema) for provider baseline
    // and (when a specific provider is preferred) its dedicated preferred cache entry.
    let cache_key = lyrics_cache_key(&input.uri, &input.query, input.local_file.as_deref(), &cfg);
    let pref_cache_key = active_preferred
        .filter(|&p| p != LyricsProviderKind::UserEdits)
        .map(|p| preferred_lyrics_cache_key(&cache_key, p));
    let (cached_lookup, pref_cached_lookup) = if input.bypass_cache || instrumental_version {
        (CacheLookup::Miss, CacheLookup::Miss)
    } else {
        let key_c = cache_key.clone();
        let pref_key_c = pref_cache_key.clone();
        let dir_c = rich_cache_dir.clone();
        tokio::task::spawn_blocking(move || {
            let mut cache = BoundedLyricsCache::new(dir_c);
            let base = cache.lookup(&key_c);
            let pref = match pref_key_c {
                Some(pk) => cache.lookup(&pk),
                None => CacheLookup::Miss,
            };
            (base, pref)
        })
        .await
        .unwrap_or((CacheLookup::Miss, CacheLookup::Miss))
    };

    let first_enabled_provider = cfg
        .provider_order
        .iter()
        .copied()
        .find(|&p| cfg.is_enabled(p));
    let user_edit_active = cfg.is_enabled(LyricsProviderKind::UserEdits) && user_imported.is_some();

    // Fast path: if UserEdits is explicitly preferred, or is the highest-priority enabled
    // provider with no other explicit preference and we have a user edit.
    if (active_preferred == Some(LyricsProviderKind::UserEdits)
        || (active_preferred.is_none()
            && first_enabled_provider == Some(LyricsProviderKind::UserEdits)))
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
        let mut alternatives = vec![(LyricsProviderKind::UserEdits, edited.clone())];
        if let Some(orig) = provider_original.as_ref()
            && let Some(orig_prov) = strict_source_to_provider(orig.source)
            && orig_prov != LyricsProviderKind::UserEdits
            && cfg.is_enabled(orig_prov)
        {
            let mut annotated = orig.clone();
            annotated.annotate_language();
            alternatives.push((orig_prov, annotated));
        }
        sort_by_provider_order(&mut alternatives, &cfg.provider_order, |(p, _)| *p);
        return LyricsLookupOutcome {
            lyrics: Some(edited),
            provider_original,
            alternatives,
            offset_ms,
            report,
            fatal_error: None,
        };
    }

    let mut cached_fallback: Option<(LyricsProviderKind, SyncedLyrics)> = None;
    if let Some(pref) = active_preferred {
        // Preferred provider cache fast path: only accept a cached entry whose true source
        // genuinely matches `pref` (never pretend another provider's cache matches `pref`).
        let matched_cached = match pref_cached_lookup {
            CacheLookup::Hit(lyrics) if cached_source_matches_provider(lyrics.source, pref) => {
                Some(lyrics)
            }
            _ => match &cached_lookup {
                CacheLookup::Hit(lyrics) if cached_source_matches_provider(lyrics.source, pref) => {
                    Some(lyrics.clone())
                }
                _ => None,
            },
        };
        if let Some(mut cached_lyrics) = matched_cached {
            cached_lyrics.annotate_language();
            report.selected_provider = Some(pref);
            report.selected_precision = Some(cached_lyrics.precision);
            report.attribution = Some(pref.attribution().into());
            report.instrumental = cached_lyrics.instrumental;
            report.from_cache = true;
            report.attempts.push(ProviderAttempt {
                provider: pref,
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
            let mut alternatives = vec![(pref, cached_lyrics.clone())];
            if user_edit_active
                && let Some(mut edited) = user_imported.clone()
            {
                edited.annotate_language();
                alternatives.push((LyricsProviderKind::UserEdits, edited));
            }
            if let CacheLookup::Hit(mut base_lyrics) = cached_lookup
                && let Some(base_prov) = strict_source_to_provider(base_lyrics.source)
                && base_prov != pref
                && cfg.is_enabled(base_prov)
            {
                base_lyrics.annotate_language();
                alternatives.push((base_prov, base_lyrics));
            }
            sort_by_provider_order(&mut alternatives, &cfg.provider_order, |(p, _)| *p);
            return LyricsLookupOutcome {
                provider_original: Some(cached_lyrics.clone()),
                lyrics: Some(cached_lyrics),
                alternatives,
                offset_ms,
                report,
                fatal_error: None,
            };
        }
        if matches!(cached_lookup, CacheLookup::NegativeHit) && !user_edit_active {
            report.from_cache = true;
            report.negative_cache_hit = true;
            return LyricsLookupOutcome {
                lyrics: None,
                provider_original: None,
                alternatives: Vec::new(),
                offset_ms,
                report,
                fatal_error: None,
            };
        }
        if let CacheLookup::Hit(mut base_lyrics) = cached_lookup
            && let Some(base_prov) = strict_source_to_provider(base_lyrics.source)
            && base_prov != pref
            && cfg.is_enabled(base_prov)
        {
            base_lyrics.annotate_language();
            cached_fallback = Some((base_prov, base_lyrics));
        }
    } else {
        // Fast path: cache hit (positive or negative) when UserEdits cannot outrank or upgrade it
        let user_edit_pos = cfg
            .provider_order
            .iter()
            .position(|&p| p == LyricsProviderKind::UserEdits);
        let cache_can_short_circuit = match (&cached_lookup, user_edit_active, &user_imported) {
            (_, false, _) => true,
            (CacheLookup::Hit(cached_lyrics), true, Some(edited)) => {
                let cached_prov = source_to_provider(cached_lyrics.source);
                let cached_pos = cfg.provider_order.iter().position(|&p| p == cached_prov);
                let cached_outranks_user =
                    matches!((cached_pos, user_edit_pos), (Some(cp), Some(up)) if cp < up);
                cached_outranks_user
                    && (!cfg.prefer_authentic_word_sync
                        || cached_lyrics.instrumental
                        || cached_lyrics.precision >= TimingPrecision::Word
                        || cached_lyrics.precision >= edited.precision)
            }
            _ => false,
        };

        if cache_can_short_circuit {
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
                        alternatives: Vec::new(),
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
                        alternatives: Vec::new(),
                        offset_ms,
                        report,
                        fatal_error: None,
                    };
                }
                CacheLookup::Miss => {}
            }
        }
    }

    // Execute enabled providers in configured priority order, fanning out consecutive
    // third-party HTTP providers concurrently when authentic word-sync upgrades are desired
    // or a remote preferred provider is requested so fallback lyrics are never delayed.
    let order = cfg.provider_order.clone();
    let mut best: Option<(LyricsProviderKind, SyncedLyrics, Option<i32>, i32)> = None;
    let mut best_from_cache = false;
    let mut alternatives: Vec<(LyricsProviderKind, SyncedLyrics)> = Vec::new();
    let cached_fallback_provider = cached_fallback.as_ref().map(|(p, _)| *p);
    let cached_fallback_seeded = cached_fallback.is_some();
    if let Some((base_prov, base_lyrics)) = cached_fallback {
        alternatives.push((base_prov, base_lyrics.clone()));
        best = Some((base_prov, base_lyrics, None, 0));
        best_from_cache = true;
    }
    let mut had_transient_error = false;
    let mut had_unavailable_remote = false;
    let mut last_error: Option<String> = None;
    let mut spotify_fetcher = Some(spotify_fetcher);
    let mut last_emitted: Option<(LyricsProviderKind, TimingPrecision)> = None;

    let mut idx = 0usize;
    while idx < order.len() {
        let provider = order[idx];
        if !cfg.is_enabled(provider) {
            report.attempts.push(ProviderAttempt {
                provider,
                status: AttemptStatus::Skipped("disabled".into()),
                latency_ms: 0,
                match_score: None,
                duration_delta_ms: None,
                note: None,
            });
            idx += 1;
            continue;
        }
        if provider_is_sufficient(
            &best,
            provider,
            cfg.prefer_authentic_word_sync,
            active_preferred,
            cached_fallback_seeded,
        ) {
            if Some(provider) == cached_fallback_provider
                && let Some((_, cached_doc)) =
                    alternatives.iter().find(|(p, _)| *p == provider)
            {
                report.attempts.push(ProviderAttempt {
                    provider,
                    status: if cached_doc.instrumental {
                        AttemptStatus::Instrumental
                    } else {
                        AttemptStatus::Hit(cached_doc.precision)
                    },
                    latency_ms: 0,
                    match_score: None,
                    duration_delta_ms: None,
                    note: Some("Served from bounded LRU cache".into()),
                });
            } else {
                report.attempts.push(ProviderAttempt {
                    provider,
                    status: AttemptStatus::Skipped("satisfied by higher-priority provider".into()),
                    latency_ms: 0,
                    match_score: None,
                    duration_delta_ms: None,
                    note: None,
                });
            }
            idx += 1;
            continue;
        }

        // If we already have a cached/local fallback ready before hitting a remote provider,
        // emit it immediately so the listener sees available lyrics with zero delay.
        if is_remote_provider(provider)
            && let Some(ref cur_best) = best
            && last_emitted.is_none()
        {
            let sig = (cur_best.0, cur_best.1.precision);
            last_emitted = Some(sig);
            let provisional = build_provisional_outcome(
                cur_best,
                &alternatives,
                offset_ms,
                &report,
                &order,
                active_preferred,
                best_from_cache,
            );
            on_progress(provisional);
        }

        // Concurrent fan-out for consecutive enabled third-party HTTP providers when
        // looking for authentic word-level sync or a preferred HTTP provider so slow/failing
        // providers never delay the first valid lyrics match.
        let should_fan_out_http = cfg.prefer_authentic_word_sync
            || active_preferred.is_some_and(is_third_party_http_provider);
        if should_fan_out_http
            && is_third_party_http_provider(provider)
            && let Some(client) = http
        {
            let mut batch_end = idx;
            let mut runnable: Vec<LyricsProviderKind> = Vec::new();
            while batch_end < order.len() {
                let p = order[batch_end];
                if !cfg.is_enabled(p) {
                    batch_end += 1;
                    continue;
                }
                if !is_third_party_http_provider(p) {
                    break;
                }
                if provider_is_sufficient(
                    &best,
                    p,
                    cfg.prefer_authentic_word_sync,
                    active_preferred,
                    cached_fallback_seeded,
                ) {
                    break;
                }
                let can_run = match p {
                    LyricsProviderKind::Netease => {
                        !matches!(netease_base_override.as_deref(), Some(""))
                    }
                    LyricsProviderKind::Unison => {
                        !matches!(unison_base_override.as_deref(), Some(""))
                    }
                    LyricsProviderKind::CustomLrclib => cfg.custom_lrclib_url.is_some(),
                    _ => true,
                };
                if can_run {
                    runnable.push(p);
                }
                batch_end += 1;
            }

            if runnable.len() >= 2 {
                // Record skipped/disabled entries inside the spanned slice right away.
                for &p in &order[idx..batch_end] {
                    if !cfg.is_enabled(p) {
                        report.attempts.push(ProviderAttempt {
                            provider: p,
                            status: AttemptStatus::Skipped("disabled".into()),
                            latency_ms: 0,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                    } else if (p == LyricsProviderKind::Netease
                        && matches!(netease_base_override.as_deref(), Some("")))
                        || (p == LyricsProviderKind::Unison
                            && matches!(unison_base_override.as_deref(), Some("")))
                    {
                        report.attempts.push(ProviderAttempt {
                            provider: p,
                            status: AttemptStatus::Skipped("mock endpoint disabled".into()),
                            latency_ms: 0,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                    } else if p == LyricsProviderKind::CustomLrclib
                        && cfg.custom_lrclib_url.is_none()
                    {
                        report.attempts.push(ProviderAttempt {
                            provider: p,
                            status: AttemptStatus::Skipped("no custom URL configured".into()),
                            latency_ms: 0,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                    }
                }

                let mut join_set = tokio::task::JoinSet::new();
                for p in runnable {
                    let client_c = client.clone();
                    let query_c = input.query.clone();
                    let tol = cfg.duration_tolerance_secs;
                    let lrc_override = lrclib_base_override.clone();
                    let ne_override = netease_base_override.clone();
                    let uni_override = unison_base_override.clone();
                    let custom_url = cfg.custom_lrclib_url.clone();
                    join_set.spawn(async move {
                        run_third_party_http_provider(
                            p,
                            client_c,
                            query_c,
                            tol,
                            lrc_override,
                            ne_override,
                            uni_override,
                            custom_url,
                            allow_local_test_custom_url,
                        )
                        .await
                    });
                }

                while let Some(joined) = join_set.join_next().await {
                    let Ok(task_res) = joined else {
                        continue;
                    };
                    report.attempts.push(task_res.attempt);
                    if let Some(err) = task_res.transient_error {
                        had_transient_error = true;
                        last_error = Some(err);
                    }
                    if let Some((lyrics, score, delta)) = task_res.found {
                        if !alternatives.iter().any(|(p, _)| *p == task_res.provider) {
                            alternatives.push((task_res.provider, lyrics.clone()));
                        }
                        if should_replace_best(
                            &best,
                            task_res.provider,
                            &lyrics,
                            delta,
                            &order,
                            active_preferred,
                        ) {
                            best = Some((task_res.provider, lyrics, delta, score));
                            best_from_cache = false;
                        }
                    }

                    // Emit provisional result immediately when a better match is available
                    // and other providers are still running or queued after this batch.
                    if let Some(ref cur_best) = best {
                        let sig = (cur_best.0, cur_best.1.precision);
                        let more_pending = !join_set.is_empty()
                            || order[batch_end..].iter().any(|&rem| {
                                cfg.is_enabled(rem)
                                    && !provider_is_sufficient(
                                        &best,
                                        rem,
                                        cfg.prefer_authentic_word_sync,
                                        active_preferred,
                                        cached_fallback_seeded,
                                    )
                            });
                        if more_pending && last_emitted != Some(sig) {
                            last_emitted = Some(sig);
                            let provisional = build_provisional_outcome(
                                cur_best,
                                &alternatives,
                                offset_ms,
                                &report,
                                &order,
                                active_preferred,
                                best_from_cache,
                            );
                            on_progress(provisional);
                        }
                    }
                }

                idx = batch_end;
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
                    if !alternatives.iter().any(|(p, _)| *p == provider) {
                        alternatives.push((provider, edited.clone()));
                    }
                    if should_replace_best(
                        &best,
                        provider,
                        &edited,
                        Some(0),
                        &order,
                        active_preferred,
                    ) {
                        best = Some((provider, edited, Some(0), 1000));
                        best_from_cache = false;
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
                    if !alternatives.iter().any(|(p, _)| *p == provider) {
                        alternatives.push((provider, local_lyrics.clone()));
                    }
                    if should_replace_best(
                        &best,
                        provider,
                        &local_lyrics,
                        Some(0),
                        &order,
                        active_preferred,
                    ) {
                        best = Some((provider, local_lyrics, Some(0), 900));
                        best_from_cache = false;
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
                    idx += 1;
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
                            if !alternatives.iter().any(|(p, _)| *p == provider) {
                                alternatives.push((provider, rich.clone()));
                            }
                            if should_replace_best(
                                &best,
                                provider,
                                &rich,
                                Some(0),
                                &order,
                                active_preferred,
                            ) {
                                best = Some((provider, rich, Some(0), 950));
                                best_from_cache = false;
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
            LyricsProviderKind::Lrclib
            | LyricsProviderKind::Netease
            | LyricsProviderKind::Unison
            | LyricsProviderKind::CustomLrclib => {
                if (provider == LyricsProviderKind::Netease
                    && matches!(netease_base_override.as_deref(), Some("")))
                    || (provider == LyricsProviderKind::Unison
                        && matches!(unison_base_override.as_deref(), Some("")))
                {
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: AttemptStatus::Skipped("mock endpoint disabled".into()),
                        latency_ms: 0,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    });
                    idx += 1;
                    continue;
                }
                if provider == LyricsProviderKind::CustomLrclib && cfg.custom_lrclib_url.is_none() {
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: AttemptStatus::Skipped("no custom URL configured".into()),
                        latency_ms: 0,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    });
                    idx += 1;
                    continue;
                }
                if provider == LyricsProviderKind::CustomLrclib
                    && let Some(raw_url) = cfg.custom_lrclib_url.as_deref()
                    && http.is_none()
                {
                    // Validate URL even if HTTP client is missing so SSRF errors stay diagnostic.
                    if let Err(e) =
                        validate_custom_lrclib_url_async(raw_url, allow_local_test_custom_url).await
                    {
                        if e.contains("timed out") {
                            had_transient_error = true;
                            last_error = Some(e.clone());
                        }
                        report.attempts.push(ProviderAttempt {
                            provider,
                            status: AttemptStatus::Error(e),
                            latency_ms: t0.elapsed().as_millis() as u32,
                            match_score: None,
                            duration_delta_ms: None,
                            note: None,
                        });
                        idx += 1;
                        continue;
                    }
                }
                let Some(client) = http else {
                    had_unavailable_remote = true;
                    report.attempts.push(ProviderAttempt {
                        provider,
                        status: AttemptStatus::Skipped("HTTP client unavailable".into()),
                        latency_ms: 0,
                        match_score: None,
                        duration_delta_ms: None,
                        note: None,
                    });
                    idx += 1;
                    continue;
                };
                let task_res = run_third_party_http_provider(
                    provider,
                    client.clone(),
                    input.query.clone(),
                    cfg.duration_tolerance_secs,
                    lrclib_base_override.clone(),
                    netease_base_override.clone(),
                    unison_base_override.clone(),
                    cfg.custom_lrclib_url.clone(),
                    allow_local_test_custom_url,
                )
                .await;
                report.attempts.push(task_res.attempt);
                if let Some(err) = task_res.transient_error {
                    had_transient_error = true;
                    last_error = Some(err);
                }
                if let Some((lyrics, score, delta)) = task_res.found {
                    if !alternatives.iter().any(|(p, _)| *p == provider) {
                        alternatives.push((provider, lyrics.clone()));
                    }
                    if should_replace_best(
                        &best,
                        provider,
                        &lyrics,
                        delta,
                        &order,
                        active_preferred,
                    ) {
                        best = Some((provider, lyrics, delta, score));
                        best_from_cache = false;
                    }
                }
            }
        }

        // Emit provisional result immediately when a valid match arrived and at least one
        // subsequent enabled provider will still be queried for higher precision / better timing.
        if let Some(ref cur_best) = best {
            let sig = (cur_best.0, cur_best.1.precision);
            let more_pending = order[idx + 1..].iter().any(|&rem| {
                cfg.is_enabled(rem)
                    && !provider_is_sufficient(
                        &best,
                        rem,
                        cfg.prefer_authentic_word_sync,
                        active_preferred,
                        cached_fallback_seeded,
                    )
                    && (!best_from_cache || is_remote_provider(rem))
            });
            if more_pending && last_emitted != Some(sig) {
                last_emitted = Some(sig);
                let provisional = build_provisional_outcome(
                    cur_best,
                    &alternatives,
                    offset_ms,
                    &report,
                    &order,
                    active_preferred,
                    best_from_cache,
                );
                on_progress(provisional);
            }
        }

        idx += 1;
    }

    sort_by_provider_order(&mut alternatives, &order, |(p, _)| *p);
    sort_by_provider_order(&mut report.attempts, &order, |a| a.provider);
    report.searching_for_better = false;

    if let Some((provider, lyrics, _, _)) = best {
        report.selected_provider = Some(provider);
        report.selected_precision = Some(lyrics.precision);
        report.attribution = Some(provider.attribution().into());
        report.instrumental = lyrics.instrumental;
        report.from_cache = best_from_cache;

        log_lookup_diagnostics(&report);

        // Cache provider-sourced results (never overwrite provider cache with UserEdits,
        // and never store a non-matching fallback provider under `pref_cache_key`).
        if provider != LyricsProviderKind::UserEdits && !best_from_cache {
            let key_c = if Some(provider) == active_preferred {
                pref_cache_key.clone().unwrap_or_else(|| cache_key.clone())
            } else {
                cache_key.clone()
            };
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
            alternatives,
            offset_ms,
            report,
            fatal_error: None,
        }
    } else if instrumental_version {
        report.instrumental = true;
        LyricsLookupOutcome {
            lyrics: Some(SyncedLyrics {
                instrumental: true,
                ..Default::default()
            }),
            provider_original: None,
            alternatives,
            offset_ms,
            report,
            fatal_error: None,
        }
    } else {
        log_lookup_diagnostics(&report);

        // Cache negative result ONLY when there were zero transient network/service errors
        // and no enabled remote provider was skipped due to a temporarily unavailable HTTP client.
        if !had_transient_error && !had_unavailable_remote {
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
        let had_definitive_remote_miss = report
            .attempts
            .iter()
            .any(|a| is_remote_provider(a.provider) && matches!(a.status, AttemptStatus::Miss));
        LyricsLookupOutcome {
            lyrics: None,
            provider_original: None,
            alternatives: Vec::new(),
            offset_ms,
            report,
            // Only escalate to a retriable fatal error when no remote provider confirmed a
            // clean miss. A single flaky provider (e.g. NetEase timeout) must not trap songs
            // without lyrics in multi-minute retry loops after Spotify/LRCLIB returned 404.
            fatal_error: if had_transient_error && !had_definitive_remote_miss {
                last_error
            } else {
                None
            },
        }
    }
}

fn log_lookup_diagnostics(report: &LyricsLookupReport) {
    if !log::log_enabled!(log::Level::Debug) {
        return;
    }
    let summary = report
        .attempts
        .iter()
        .map(|a| {
            let st = match &a.status {
                AttemptStatus::Hit(p) => format!("Hit({p:?})"),
                AttemptStatus::Instrumental => "Instrumental".to_string(),
                AttemptStatus::Miss => "Miss".to_string(),
                AttemptStatus::Skipped(r) => format!("Skipped({r})"),
                AttemptStatus::Error(e) => format!("Error({e})"),
            };
            match a.duration_delta_ms {
                Some(d) => format!("{:?}={st} {}ms Δ{d:+}ms", a.provider, a.latency_ms),
                None => format!("{:?}={st} {}ms", a.provider, a.latency_ms),
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    log::debug!(
        "lyrics lookup {}: selected={:?}({:?}) [{}]",
        report.track_uri,
        report.selected_provider,
        report.selected_precision,
        summary
    );
}

/// A Word label can mean just one marked line or start times without ends.
/// Compare coverage only between close matches of the same precision.
fn word_timing_coverage(lyrics: &SyncedLyrics) -> (bool, bool) {
    let mut lines = 0;
    let mut timed = 0;
    let mut words = 0;
    let mut bounded = 0;
    for line in &lyrics.lines {
        if line.text.trim().is_empty() {
            continue;
        }
        lines += 1;
        if !line.has_separate_timing_marks() {
            continue;
        }
        timed += 1;
        for word in &line.words {
            words += 1;
            if word.end_ms.is_some_and(|end| end > word.start_ms) {
                bounded += 1;
            }
        }
    }
    (
        lines > 0 && timed * 2 >= lines,
        words > 0 && bounded * 2 >= words,
    )
}

fn should_replace_best(
    current: &Option<(LyricsProviderKind, SyncedLyrics, Option<i32>, i32)>,
    cand_provider: LyricsProviderKind,
    candidate: &SyncedLyrics,
    cand_delta: Option<i32>,
    provider_order: &[LyricsProviderKind],
    preferred_provider: Option<LyricsProviderKind>,
) -> bool {
    let Some((cur_provider, existing, cur_delta, _)) = current else {
        return true;
    };
    if let Some(pref) = preferred_provider {
        if *cur_provider == pref {
            return false;
        }
        if cand_provider == pref {
            return true;
        }
    }
    let rank = |p: LyricsProviderKind| {
        provider_order
            .iter()
            .position(|&k| k == p)
            .unwrap_or(usize::MAX)
    };
    let cand_higher_priority = rank(cand_provider) < rank(*cur_provider);
    if existing.instrumental {
        if !candidate.instrumental {
            return candidate.precision > existing.precision
                || (candidate.precision == existing.precision && cand_higher_priority);
        }
        return cand_higher_priority;
    }
    if candidate.instrumental {
        return false;
    }
    if candidate.precision > existing.precision {
        let cand_drifted_badly = cand_delta.is_some_and(|d| d.unsigned_abs() > 3000);
        let cur_exact = cur_delta.is_some_and(|d| d.unsigned_abs() <= 1000);
        return !(cand_drifted_badly && cur_exact);
    }
    if candidate.precision == existing.precision {
        let third_party_word = candidate.precision >= TimingPrecision::Word
            && is_third_party_http_provider(cand_provider)
            && is_third_party_http_provider(*cur_provider);
        if let (Some(c_d), Some(e_d)) = (cand_delta, *cur_delta) {
            let c_abs = c_d.unsigned_abs();
            let e_abs = e_d.unsigned_abs();
            if third_party_word {
                if c_abs > 1500 && e_abs <= 800 {
                    return false;
                }
                if e_abs > 1500 && c_abs <= 800 {
                    return true;
                }
            } else {
                // A lower-priority provider can displace a higher-priority one only with a decisive (>800ms) duration match advantage.
                if c_abs.saturating_add(800) < e_abs {
                    return true;
                }
                if e_abs.saturating_add(800) < c_abs {
                    return false;
                }
            }
        }
        // Always prefer bounded start+end word timing and fuller line coverage across
        // third-party HTTP providers, even when one source omits duration (delta = None, e.g. Unison).
        if third_party_word {
            let candidate_coverage = word_timing_coverage(candidate);
            let current_coverage = word_timing_coverage(existing);
            if candidate_coverage != current_coverage {
                return candidate_coverage > current_coverage;
            }
        }
        if let (Some(c_d), Some(e_d)) = (cand_delta, *cur_delta) {
            let c_abs = c_d.unsigned_abs();
            let e_abs = e_d.unsigned_abs();
            if c_abs.saturating_add(800) < e_abs {
                return true;
            }
            if e_abs.saturating_add(800) < c_abs {
                return false;
            }
        }
        return cand_higher_priority;
    }
    false
}

fn is_http_redirect(status: reqwest::StatusCode) -> bool {
    matches!(
        status,
        reqwest::StatusCode::MOVED_PERMANENTLY
            | reqwest::StatusCode::FOUND
            | reqwest::StatusCode::SEE_OTHER
            | reqwest::StatusCode::TEMPORARY_REDIRECT
            | reqwest::StatusCode::PERMANENT_REDIRECT
    )
}

fn source_to_provider(source: LyricsSource) -> LyricsProviderKind {
    match source {
        LyricsSource::UserImport => LyricsProviderKind::UserEdits,
        LyricsSource::LocalAudioTag | LyricsSource::LocalSidecarFile => {
            LyricsProviderKind::LocalFiles
        }
        LyricsSource::SpotifySession => LyricsProviderKind::SpotifySession,
        LyricsSource::Lrclib => LyricsProviderKind::Lrclib,
        LyricsSource::Netease => LyricsProviderKind::Netease,
        LyricsSource::Unison => LyricsProviderKind::Unison,
        LyricsSource::CustomLrclib => LyricsProviderKind::CustomLrclib,
        LyricsSource::Unknown | LyricsSource::SyntheticDemo => LyricsProviderKind::LocalFiles,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    #[test]
    fn public_ip_classifier_rejects_local_private_cgnat_nat64_and_accepts_public() {
        for blocked in [
            IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
            IpAddr::V4(Ipv4Addr::new(0, 1, 2, 3)),
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(127, 42, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(240, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V6("fc00::1".parse().unwrap()),
            IpAddr::V6("fd12:3456::1".parse().unwrap()),
            IpAddr::V6("fe80::1".parse().unwrap()),
            IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
            IpAddr::V6("::ffff:10.0.0.1".parse().unwrap()),
            IpAddr::V6("64:ff9b::127.0.0.1".parse().unwrap()),
            IpAddr::V6("64:ff9b::192.168.1.1".parse().unwrap()),
        ] {
            assert!(!is_public_ip_addr(blocked), "expected {blocked} to be blocked");
        }

        for allowed in [
            IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            IpAddr::V6("2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()),
            IpAddr::V6("64:ff9b::1.1.1.1".parse().unwrap()),
        ] {
            assert!(is_public_ip_addr(allowed), "expected {allowed} to be public");
        }
    }

    #[test]
    fn retry_after_parser_never_shortens_long_or_http_date_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        assert_eq!(parse_retry_after(&headers), RetryAfterPolicy::Absent);

        headers.insert(reqwest::header::RETRY_AFTER, "0".parse().unwrap());
        assert_eq!(
            parse_retry_after(&headers),
            RetryAfterPolicy::Wait(Duration::from_secs(0))
        );

        headers.insert(reqwest::header::RETRY_AFTER, " 3 ".parse().unwrap());
        assert_eq!(
            parse_retry_after(&headers),
            RetryAfterPolicy::Wait(Duration::from_secs(3))
        );

        headers.insert(reqwest::header::RETRY_AFTER, "60".parse().unwrap());
        assert_eq!(
            parse_retry_after(&headers),
            RetryAfterPolicy::TooLong(Duration::from_secs(60))
        );

        headers.insert(
            reqwest::header::RETRY_AFTER,
            "Wed, 21 Oct 2026 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(
            parse_retry_after(&headers),
            RetryAfterPolicy::TooLong(DEFAULT_HTTP_DATE_COOLDOWN)
        );
    }

    #[tokio::test]
    async fn async_dns_validator_rejects_private_resolution_and_does_not_block_runtime() {
        let url = reqwest::Url::parse("https://rebind.example/api/get").unwrap();

        // Rejects hostname that resolves to loopback
        let err = validate_redirect_target_url_with_resolver(&url, |_h, p| async move {
            Ok(vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
                p,
            )])
        })
        .await
        .unwrap_err();
        assert!(err.contains("non-public IP"), "got {err}");

        // Rejects mixed public + private DNS answer
        let err_mixed = validate_redirect_target_url_with_resolver(&url, |_h, p| async move {
            Ok(vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), p),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 10)), p),
            ])
        })
        .await
        .unwrap_err();
        assert!(err_mixed.contains("non-public IP"), "got {err_mixed}");

        // Accepts hostname that resolves solely to public IPs
        assert!(
            validate_redirect_target_url_with_resolver(&url, |_h, p| async move {
                Ok(vec![SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
                    p,
                )])
            })
            .await
            .is_ok()
        );

        // Concurrent tasks continue progressing while async DNS awaits (non-blocking)
        let progressed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let p2 = progressed.clone();
        let ticker = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            p2.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let res = verify_host_public_dns_with("slow.example", 443, "Custom lyrics", |_h, p| async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            Ok(vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
                p,
            )])
        })
        .await;
        ticker.await.unwrap();
        assert!(res.is_ok());
        assert!(
            progressed.load(std::sync::atomic::Ordering::SeqCst),
            "Tokio runtime must keep executing concurrent tasks during CustomLrclib DNS check"
        );
    }

    #[test]
    fn sync_validate_custom_lrclib_url_never_blocks_on_dns_and_strips_secrets() {
        let start = Instant::now();
        // Unresolvable RFC 2606 .invalid domain must return immediately without OS DNS wait
        let ok = validate_custom_lrclib_url("https://lyrics.example.invalid/api", false);
        assert!(ok.is_ok(), "unexpected error: {ok:?}");
        assert!(
            start.elapsed() < Duration::from_millis(200),
            "sync validation must never block on DNS (took {:?})",
            start.elapsed()
        );

        // Trailing dot and subdomain localhost bypasses blocked
        assert!(validate_custom_lrclib_url("https://localhost./api", false).is_err());
        assert!(validate_custom_lrclib_url("https://sub.localhost/api", false).is_err());
        assert!(validate_custom_lrclib_url("https://printer.local./api", false).is_err());
        assert!(validate_custom_lrclib_url("https://api.spotify.com./v1", false).is_err());

        // Secret query/credentials never echoed in error message
        let err_cred = validate_custom_lrclib_url(
            "https://alice:TOP_SECRET_CRED_99@lyrics.example/api",
            false,
        )
        .unwrap_err();
        assert!(!err_cred.contains("TOP_SECRET_CRED_99"));
        assert!(!err_cred.contains("alice"));

        let err_query = validate_custom_lrclib_url(
            "https://lyrics.example/api?token=TOP_SECRET_QUERY_88",
            false,
        )
        .unwrap_err();
        assert!(!err_query.contains("TOP_SECRET_QUERY_88"));
    }

    #[test]
    fn karaoke_prefers_complete_word_intervals_in_either_arrival_order() {
        let sample = |source, ends: bool| SyncedLyrics {
            source,
            precision: TimingPrecision::Word,
            lines: vec![LyricLine {
                text: "one two".into(),
                words: [("one", 100), ("two", 500)]
                    .into_iter()
                    .map(|(text, start_ms)| LyricWord {
                        text: text.into(),
                        start_ms,
                        end_ms: ends.then_some(start_ms + 250),
                        trailing_space: true,
                        syllables: Vec::new(),
                    })
                    .collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let a = LyricsProviderKind::Lrclib;
        let b = LyricsProviderKind::Netease;
        let starts = sample(LyricsSource::Lrclib, false);
        let bounded = sample(LyricsSource::Netease, true);
        let order = [a, b];
        let mut sparse = bounded.clone();
        for text in ["line two", "line three"] {
            sparse.lines.push(LyricLine {
                text: text.into(),
                ..Default::default()
            });
        }
        let first = Some((a, starts.clone(), Some(0), 0));
        assert!(!should_replace_best(
            &first,
            b,
            &sparse,
            Some(100),
            &order,
            None
        ));
        let second = Some((b, bounded.clone(), Some(100), 0));
        assert!(should_replace_best(
            &first,
            b,
            &bounded,
            Some(100),
            &order,
            None
        ));
        assert!(!should_replace_best(
            &second,
            a,
            &starts,
            Some(0),
            &order,
            None
        ));
        assert!(!should_replace_best(
            &first,
            b,
            &bounded,
            Some(100),
            &order,
            Some(a)
        ));
        assert!(!should_replace_best(
            &first,
            b,
            &bounded,
            Some(2_000),
            &order,
            None
        ));
    }

    #[test]
    fn should_replace_best_prefers_closer_duration_at_equal_line_precision() {
        let lrclib_line = SyncedLyrics {
            precision: TimingPrecision::Line,
            source: LyricsSource::Lrclib,
            ..Default::default()
        };
        let netease_line = SyncedLyrics {
            precision: TimingPrecision::Line,
            source: LyricsSource::Netease,
            ..Default::default()
        };
        let netease_word = SyncedLyrics {
            precision: TimingPrecision::Word,
            source: LyricsSource::Netease,
            ..Default::default()
        };

        let order = [LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];

        // Pandora - Trust Me: NetEase 206.2s (Δ+236ms) beats LRCLIB 204.0s (Δ-2000ms) at equal Line precision.
        let cur = Some((
            LyricsProviderKind::Lrclib,
            lrclib_line.clone(),
            Some(-2000),
            200,
        ));
        assert!(should_replace_best(
            &cur,
            LyricsProviderKind::Netease,
            &netease_line,
            Some(236),
            &order,
            None
        ));

        // Symmetric arrival order: if NetEase (Δ+236ms) arrived first in JoinSet,
        // heavily drifted LRCLIB (Δ-2000ms) arriving second must NOT displace it.
        let cur_ne_better = Some((
            LyricsProviderKind::Netease,
            netease_line.clone(),
            Some(236),
            200,
        ));
        assert!(!should_replace_best(
            &cur_ne_better,
            LyricsProviderKind::Lrclib,
            &lrclib_line,
            Some(-2000),
            &order,
            None
        ));

        // Deterministic priority in JoinSet: if lower-priority NetEase (Δ+200ms) arrived first,
        // higher-priority LRCLIB (Δ+100ms or Δ+500ms) arriving second deterministically wins.
        let cur_ne_first = Some((
            LyricsProviderKind::Netease,
            netease_line.clone(),
            Some(200),
            200,
        ));
        assert!(should_replace_best(
            &cur_ne_first,
            LyricsProviderKind::Lrclib,
            &lrclib_line,
            Some(100),
            &order,
            None
        ));
        assert!(should_replace_best(
            &cur_ne_first,
            LyricsProviderKind::Lrclib,
            &lrclib_line,
            Some(500),
            &order,
            None
        ));

        // Instrumental from lower-priority NetEase arriving first must be replaced by
        // plain lyrics from higher-priority LRCLIB.
        let ne_inst = SyncedLyrics {
            precision: TimingPrecision::Plain,
            source: LyricsSource::Netease,
            instrumental: true,
            ..Default::default()
        };
        let lrc_plain = SyncedLyrics {
            precision: TimingPrecision::Plain,
            source: LyricsSource::Lrclib,
            instrumental: false,
            ..Default::default()
        };
        let cur_inst = Some((LyricsProviderKind::Netease, ne_inst, Some(0), 100));
        assert!(should_replace_best(
            &cur_inst,
            LyricsProviderKind::Lrclib,
            &lrc_plain,
            Some(0),
            &order,
            None
        ));

        // Small duration difference does not displace higher-priority LRCLIB.
        let cur_close = Some((
            LyricsProviderKind::Lrclib,
            lrclib_line.clone(),
            Some(0),
            200,
        ));
        assert!(!should_replace_best(
            &cur_close,
            LyricsProviderKind::Netease,
            &netease_line,
            Some(150),
            &order,
            None
        ));

        // Exact Line match (<=1000ms) is not replaced by a heavily drifted (>3000ms) Word match.
        let cur_exact = Some((
            LyricsProviderKind::Lrclib,
            lrclib_line.clone(),
            Some(500),
            200,
        ));
        assert!(!should_replace_best(
            &cur_exact,
            LyricsProviderKind::Netease,
            &netease_word,
            Some(3500),
            &order,
            None
        ));

        // Moderate drift (<=3000ms) still upgrades to higher Word precision.
        assert!(should_replace_best(
            &cur_exact,
            LyricsProviderKind::Netease,
            &netease_word,
            Some(1200),
            &order,
            None
        ));

        // Explicit preferred provider overrides precision/priority and cannot be displaced.
        assert!(!should_replace_best(
            &cur_exact,
            LyricsProviderKind::Netease,
            &netease_word,
            Some(0),
            &order,
            Some(LyricsProviderKind::Lrclib)
        ));
        let cur_word_ne = Some((
            LyricsProviderKind::Netease,
            netease_word,
            Some(0),
            250,
        ));
        assert!(should_replace_best(
            &cur_word_ne,
            LyricsProviderKind::Lrclib,
            &lrclib_line,
            Some(2000),
            &order,
            Some(LyricsProviderKind::Lrclib)
        ));
    }

    #[test]
    fn instrumental_version_needs_a_dedicated_label() {
        for title in [
            "Restless - Instrumental",
            "Track (Instrumental Version)",
            "Title [Inst.]",
            "Song – Инструментал",
        ] {
            assert!(explicitly_instrumental(title), "{title}");
        }
        for title in [
            "Instrumental",
            "The Instrumental",
            "Song - Instrumental Dreams",
            "Song (Karaoke)",
            "Restless",
        ] {
            assert!(!explicitly_instrumental(title), "{title}");
        }
    }

    #[tokio::test]
    async fn instrumental_version_ignores_cached_vocals_and_remote_search() {
        let dir = std::env::temp_dir().join(format!("spotifast-inst-{}", std::process::id()));
        let cache = dir.join("cache");
        let mut input = LyricsLookupInput {
            uri: "spotify:track:instrumental_fixture".into(),
            query: crate::lyrics::Query {
                artist: "untitled".into(),
                title: "Restless - Instrumental".into(),
                album: "Restless".into(),
                duration_ms: 173_707,
            },
            local_file: None,
            config: LyricsProviderConfig::default(),
            bypass_cache: false,
        };
        let key = lyrics_cache_key(&input.uri, &input.query, None, &input.config);
        let mut store = BoundedLyricsCache::new(cache.clone());
        store.put(
            &key,
            SyncedLyrics {
                source: LyricsSource::Lrclib,
                precision: TimingPrecision::Word,
                lines: vec![LyricLine {
                    text: "unexpected vocals".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        for bypass in [false, true] {
            input.bypass_cache = bypass;
            let result = resolve_lyrics_unified_streaming_with_endpoints(
                input.clone(),
                None,
                dir.join("overrides"),
                cache.clone(),
                None,
                None,
                false,
                |_| async { panic!("unexpected Spotify lookup") },
                |_| panic!("unexpected provisional vocals"),
            )
            .await;
            assert!(result.report.instrumental);
            let lyrics = result.lyrics.unwrap();
            assert!(lyrics.instrumental && lyrics.lines.is_empty());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn definitive_remote_miss_does_not_loop_as_fatal_error_when_other_provider_fails() {
        let dir = std::env::temp_dir().join(format!(
            "spotifast-lyrics-partial-miss-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let overrides = dir.join("overrides");
        let cache = dir.join("cache");
        let client = build_lyrics_http_client().unwrap();
        let mut cfg = LyricsProviderConfig::default();
        cfg.enabled_providers = vec![
            LyricsProviderKind::SpotifySession,
            LyricsProviderKind::Lrclib,
        ];
        cfg.provider_order = vec![
            LyricsProviderKind::SpotifySession,
            LyricsProviderKind::Lrclib,
        ];
        let input = LyricsLookupInput {
            uri: "spotify:track:no_lyrics_partial_miss".into(),
            query: crate::lyrics::Query {
                artist: "Artist".into(),
                title: "Instrumental Track".into(),
                album: "Album".into(),
                duration_ms: 180_000,
            },
            local_file: None,
            config: cfg,
            bypass_cache: true,
        };
        // SpotifySession returns a clean Miss while LRCLIB hits an unreachable port (transient error).
        let outcome = resolve_lyrics_unified_streaming_with_endpoints(
            input,
            Some(&client),
            overrides,
            cache,
            Some("http://127.0.0.1:1".into()),
            Some(String::new()),
            true,
            |_uri| async { Ok(None) },
            |_| {},
        )
        .await;
        let _ = std::fs::remove_dir_all(&dir);

        assert!(outcome.lyrics.is_none());
        assert!(
            outcome.fatal_error.is_none(),
            "a clean Miss from SpotifySession must not become a retriable fatal_error when LRCLIB fails: {:?}",
            outcome.fatal_error
        );
        assert!(
            outcome
                .report
                .attempts
                .iter()
                .any(|a| a.provider == LyricsProviderKind::SpotifySession
                    && matches!(a.status, AttemptStatus::Miss))
        );
        assert!(
            outcome
                .report
                .attempts
                .iter()
                .any(|a| a.provider == LyricsProviderKind::Lrclib
                    && matches!(a.status, AttemptStatus::Error(_)))
        );
    }

    #[test]
    fn unison_bounded_ttml_with_unknown_delta_beats_lrclib_start_only() {
        let sample = |source, ends: bool| SyncedLyrics {
            source,
            precision: TimingPrecision::Word,
            lines: vec![LyricLine {
                text: "sicko mode".into(),
                words: [("sicko", 100), ("mode", 500)]
                    .into_iter()
                    .map(|(text, start_ms)| LyricWord {
                        text: text.into(),
                        start_ms,
                        end_ms: ends.then_some(start_ms + 300),
                        trailing_space: true,
                        syllables: Vec::new(),
                    })
                    .collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let lrc = LyricsProviderKind::Lrclib;
        let uni = LyricsProviderKind::Unison;
        let ne = LyricsProviderKind::Netease;
        let order = [lrc, ne, uni];
        let starts = sample(LyricsSource::Lrclib, false);
        let bounded = sample(LyricsSource::Unison, true);

        let cur_lrc = Some((lrc, starts.clone(), Some(0), 100));
        assert!(should_replace_best(&cur_lrc, uni, &bounded, None, &order, None));

        let cur_uni = Some((uni, bounded, None, 100));
        assert!(!should_replace_best(&cur_uni, lrc, &starts, Some(0), &order, None));

        // Start-only LRCLIB must NOT short-circuit Unison or NetEase when prefer_authentic_word_sync is on.
        assert!(!provider_is_sufficient(&cur_lrc, uni, true, None, false));
        assert!(!provider_is_sufficient(&cur_lrc, ne, true, None, false));
        // Bounded Unison IS sufficient for subsequent HTTP providers.
        assert!(provider_is_sufficient(&cur_uni, lrc, true, None, false));
        // When prefer_authentic_word_sync is disabled, start-only Word is accepted.
        assert!(provider_is_sufficient(&cur_lrc, uni, false, None, false));
    }

    #[test]
    fn provider_config_v2_to_v3_migrates_unison_once_and_respects_opt_out() {
        assert!(LyricsProviderKind::default_priority().contains(&LyricsProviderKind::Unison));
        assert_eq!(CURRENT_PROVIDER_CONFIG_VERSION, 3);

        // v2 config with LRCLIB enabled (and NetEase intentionally disabled) gains Unison
        // WITHOUT re-enabling NetEase.
        let mut v2 = LyricsProviderConfig {
            config_version: 2,
            enabled_providers: vec![LyricsProviderKind::Lrclib],
            provider_order: vec![
                LyricsProviderKind::Lrclib,
                LyricsProviderKind::Netease,
                LyricsProviderKind::CustomLrclib,
            ],
            ..Default::default()
        };
        v2.sanitize();
        assert_eq!(v2.config_version, 3);
        assert!(v2.is_enabled(LyricsProviderKind::Unison));
        assert!(!v2.is_enabled(LyricsProviderKind::Netease));
        let uni_pos = v2
            .provider_order
            .iter()
            .position(|&p| p == LyricsProviderKind::Unison)
            .unwrap();
        let custom_pos = v2
            .provider_order
            .iter()
            .position(|&p| p == LyricsProviderKind::CustomLrclib)
            .unwrap();
        assert!(uni_pos < custom_pos);

        // Once migrated to v3, explicitly disabling Unison is preserved.
        v2.set_enabled(LyricsProviderKind::Unison, false);
        v2.sanitize();
        assert!(!v2.is_enabled(LyricsProviderKind::Unison));

        // Cache fingerprint changes when Unison is toggled.
        let mut with_unison = v2.clone();
        with_unison.set_enabled(LyricsProviderKind::Unison, true);
        assert_ne!(
            settings_cache_fingerprint(&v2, None),
            settings_cache_fingerprint(&with_unison, None)
        );
    }

    #[tokio::test]
    async fn offline_lrclib_override_skips_unison_without_network() {
        let dir = std::env::temp_dir().join(format!(
            "spotifast-lyrics-skip-unison-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let client = build_lyrics_http_client().unwrap();
        let cfg = LyricsProviderConfig {
            enabled_providers: vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Unison],
            provider_order: vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Unison],
            ..Default::default()
        };
        let input = LyricsLookupInput {
            uri: "spotify:track:offline_skip_unison".into(),
            query: crate::lyrics::Query {
                artist: "Artist".into(),
                title: "Song".into(),
                album: "Album".into(),
                duration_ms: 180_000,
            },
            local_file: None,
            config: cfg,
            bypass_cache: true,
        };
        let outcome = resolve_lyrics_unified_streaming(
            input,
            Some(&client),
            dir.join("overrides"),
            dir.join("cache"),
            Some("http://127.0.0.1:1".into()),
            true,
            |_uri| async { Ok(None) },
            |_| {},
        )
        .await;
        let _ = std::fs::remove_dir_all(&dir);
        let unison_attempt = outcome
            .report
            .attempts
            .iter()
            .find(|a| a.provider == LyricsProviderKind::Unison)
            .expect("Unison attempt should be recorded");
        assert!(
            matches!(&unison_attempt.status, AttemptStatus::Skipped(reason) if reason == "mock endpoint disabled"),
            "unexpected Unison attempt: {unison_attempt:?}"
        );
    }
}
