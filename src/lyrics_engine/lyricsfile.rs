//! Safe, strict parser for LRCLIB's YAML-based Lyricsfile 1.0 draft format.
//!
//! Specification:
//! - <https://lrclib.net/docs> (`lyricsfile` field on v1 records)
//! - <https://github.com/tranxuanthang/lyricsfile> (Draft 1.0)
//!
//! Security & correctness invariants:
//! - Uses `serde-saphyr` with `deserialize` only (no serializer, comments, or filesystem includes).
//! - Rejects payloads > 512 KiB, multi-document streams, duplicate keys, merge keys,
//!   explicit YAML tags, anchors, aliases, and excessive nesting/event/scalar budgets.
//! - Preserves Unicode text and inter-word spacing accurately (including CJK without spaces).
//! - Preserves exact `start_ms` and explicit `end_ms` (leaving omitted word `end_ms` as `None`).
//! - Never fabricates word timing or promotes degenerate/mismatched `words` to `TimingPrecision::Word`.

use serde::Deserialize;

use super::parsers::parse_plain;
use super::{
    DuetSide, LyricLine, LyricWord, LyricsSource, SyncedLyrics, TimingPrecision, VocalRole,
};

/// Maximum raw Lyricsfile YAML payload accepted (matches `MAX_PROVIDER_BODY_BYTES`).
pub const MAX_LYRICSFILE_BYTES: usize = 512 * 1024;
/// Maximum cumulative YAML scalar payload bytes accepted during parsing.
const MAX_SCALAR_BYTES: usize = 256 * 1024;
/// Maximum YAML parser events allowed (handles thousands of timed words, stops event bombs).
const MAX_YAML_EVENTS: usize = 60_000;
/// Maximum YAML nodes allowed (mappings + sequences + scalars).
const MAX_YAML_NODES: usize = 30_000;
/// Maximum container nesting depth allowed (Lyricsfile uses at most 5 levels).
const MAX_YAML_DEPTH: usize = 8;
/// Upper bound on any single timestamp inside a Lyricsfile (24 hours in ms).
const MAX_TIMESTAMP_MS: u64 = 24 * 60 * 60 * 1_000;
/// Tolerated `start_ms` overshoot past known track duration before rejecting as corrupt.
const MAX_START_OVERSHOOT_MS: u64 = 5_000;
/// Exact draft version accepted per Lyricsfile 1.0 specification section 8.
const SUPPORTED_VERSION: &str = "1.0";

#[derive(Debug, Deserialize)]
struct RawLyricsfile {
    #[serde(deserialize_with = "deserialize_strict_version")]
    version: String,
    metadata: RawMetadata,
    #[serde(default)]
    lines: Option<Vec<RawLine>>,
    #[serde(default)]
    plain: Option<String>,
}

/// Requires `version` to be a YAML string (rejecting unquoted floats like `1.0` or ints).
fn deserialize_strict_version<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct StringOnly;
    impl<'de> serde::de::Visitor<'de> for StringOnly {
        type Value = String;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a version string")
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(v.to_string())
        }
        fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
            Ok(v)
        }
    }
    deserializer.deserialize_any(StringOnly)
}

#[derive(Debug, Deserialize)]
struct RawMetadata {
    title: String,
    artist: String,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    instrumental: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawLine {
    text: String,
    start_ms: u64,
    #[serde(default)]
    end_ms: Option<u64>,
    #[serde(default)]
    words: Option<Vec<RawWord>>,
}

#[derive(Debug, Deserialize)]
struct RawWord {
    text: String,
    start_ms: u64,
    #[serde(default)]
    end_ms: Option<u64>,
}

fn strict_yaml_options() -> serde_saphyr::Options {
    serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_reader_input_bytes: Some(MAX_LYRICSFILE_BYTES),
            simple_key_max_lookahead: 128,
            flow_nesting_limit: MAX_YAML_DEPTH,
            max_events: MAX_YAML_EVENTS,
            max_aliases: 0,
            max_anchors: 0,
            max_recorded_anchor_events: 0,
            max_recorded_anchor_bytes: 0,
            max_property_expansion_depth: 0,
            max_total_property_interpolation_work: 0,
            max_depth: MAX_YAML_DEPTH,
            max_inclusion_depth: 0,
            max_documents: 1,
            max_nodes: MAX_YAML_NODES,
            max_total_scalar_bytes: MAX_SCALAR_BYTES,
            max_merge_keys: 0,
        },
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
        merge_keys: serde_saphyr::MergeKeyPolicy::Error,
        reject_unsupported_tags: true,
        reject_tagged_field_names: true,
        skip_null_documents: false,
        strict_booleans: true,
        legacy_octal_numbers: false,
        with_snippet: false,
        coerce_quoted_scalars: false,
    }
}

/// Parses a Lyricsfile 1.0 YAML document using only the document's own `metadata.duration_ms`
/// (when present) as the timestamp bound.
pub fn parse_lyricsfile(raw: &str, source: LyricsSource) -> Option<SyncedLyrics> {
    parse_lyricsfile_with_duration(raw, source, None)
}

/// Parses a Lyricsfile 1.0 YAML document, optionally bounding timestamps against the
/// enclosing track record's duration in milliseconds.
///
/// Returns `None` on empty input, oversized payloads, invalid/unsafe YAML, unsupported
/// versions, missing required metadata, invalid timestamp ranges, or conflicting
/// instrumental flags so callers cleanly fall back to `syncedLyrics` / `plainLyrics`.
pub fn parse_lyricsfile_with_duration(
    raw: &str,
    source: LyricsSource,
    record_duration_ms: Option<u32>,
) -> Option<SyncedLyrics> {
    parse_matching_lyricsfile(raw, source, record_duration_ms, |_, _, _| true)
}

pub(super) fn parse_matching_lyricsfile(
    raw: &str,
    source: LyricsSource,
    record_duration_ms: Option<u32>,
    matches_record: impl FnOnce(&str, &str, Option<u32>) -> bool,
) -> Option<SyncedLyrics> {
    if raw.len() > MAX_LYRICSFILE_BYTES {
        return None;
    }
    let body = raw.trim_start_matches('\u{feff}');
    if body.trim().is_empty() {
        return None;
    }
    // `serde-saphyr 3.2.0` accepts standard `!!binary` / `!!str` tags on values (and
    // decodes `!!binary` to UTF-8 strings) even with `reject_unsupported_tags: true`.
    // Reject explicit YAML tag directives/prefixes here so Lyricsfile stays strictly
    // plain mappings/sequences/scalars per spec section 1.
    if has_forbidden_yaml_tag(body) {
        return None;
    }

    let doc: RawLyricsfile =
        serde_saphyr::from_str_with_options(body, strict_yaml_options()).ok()?;

    if doc.version != SUPPORTED_VERSION {
        return None;
    }
    if doc.metadata.title.trim().is_empty() || doc.metadata.artist.trim().is_empty() {
        return None;
    }

    let meta_duration_ms = match doc.metadata.duration_ms {
        Some(d) => {
            if d > MAX_TIMESTAMP_MS || d > u64::from(u32::MAX) {
                return None;
            }
            (d > 0).then_some(d)
        }
        None => None,
    };
    if !matches_record(
        &doc.metadata.title,
        &doc.metadata.artist,
        meta_duration_ms.map(|duration| duration as u32),
    ) {
        return None;
    }
    let rec_duration_ms = record_duration_ms
        .filter(|&d| d > 0)
        .map(u64::from)
        .filter(|&d| d <= MAX_TIMESTAMP_MS);

    let bound_ms = match (meta_duration_ms, rec_duration_ms) {
        (Some(m), Some(r)) => Some(m.min(r)),
        (Some(m), None) => Some(m),
        (None, Some(r)) => Some(r),
        (None, None) => None,
    };

    if doc.metadata.instrumental == Some(true) {
        let has_lines = doc
            .lines
            .as_ref()
            .is_some_and(|ls| ls.iter().any(|l| !l.text.trim().is_empty()));
        let has_plain = doc.plain.as_deref().is_some_and(|p| !p.trim().is_empty());
        if has_lines || has_plain {
            return None;
        }
        return Some(SyncedLyrics {
            lines: Vec::new(),
            precision: TimingPrecision::Plain,
            instrumental: true,
            interludes: Vec::new(),
            source,
            offset_ms: 0,
            language: None,
            ..Default::default()
        });
    }

    if let Some(raw_lines) = doc.lines
        && !raw_lines.is_empty()
    {
        let mut parsed_lines = parse_lines(raw_lines, bound_ms)?;
        if !parsed_lines.is_empty() {
            let has_word_sync = parsed_lines.iter().any(|l| l.words.len() >= 2);
            let mut out = SyncedLyrics {
                lines: std::mem::take(&mut parsed_lines),
                precision: if has_word_sync {
                    TimingPrecision::Word
                } else {
                    TimingPrecision::Line
                },
                instrumental: false,
                interludes: Vec::new(),
                source,
                offset_ms: 0,
                language: None,
                ..Default::default()
            };
            out.recompute_interludes();
            out.annotate_language();
            return Some(out);
        }
    }

    if let Some(plain) = doc.plain.as_deref()
        && !plain.trim().is_empty()
    {
        let mut out = parse_plain(plain, source);
        if !out.lines.is_empty() {
            out.annotate_language();
            return Some(out);
        }
    }

    None
}

fn validate_and_clamp_range(
    start_ms: u64,
    end_ms: Option<u64>,
    bound_ms: Option<u64>,
) -> Option<(u32, Option<u32>)> {
    if start_ms > MAX_TIMESTAMP_MS || start_ms > u64::from(u32::MAX) {
        return None;
    }
    if let Some(e) = end_ms
        && (e < start_ms || e > MAX_TIMESTAMP_MS || e > u64::from(u32::MAX))
    {
        return None;
    }
    let (clamped_start, clamped_end) = match bound_ms {
        Some(limit) => {
            if start_ms > limit.saturating_add(MAX_START_OVERSHOOT_MS) {
                return None;
            }
            let s = start_ms.min(limit);
            let e = end_ms.map(|end| end.min(limit).max(s));
            (s, e)
        }
        None => (start_ms, end_ms),
    };
    Some((
        u32::try_from(clamped_start).ok()?,
        clamped_end.and_then(|e| u32::try_from(e).ok()),
    ))
}

fn parse_lines(raw_lines: Vec<RawLine>, bound_ms: Option<u64>) -> Option<Vec<LyricLine>> {
    struct Entry {
        start_ms: u32,
        end_ms: Option<u32>,
        text: String,
        words: Vec<LyricWord>,
    }

    let mut entries: Vec<Entry> = Vec::with_capacity(raw_lines.len());
    for raw_line in raw_lines {
        let (start_ms, end_ms) =
            validate_and_clamp_range(raw_line.start_ms, raw_line.end_ms, bound_ms)?;
        let text = raw_line
            .text
            .trim_matches(|c| c == '\r' || c == '\n')
            .to_string();
        let words = if text.trim().is_empty() {
            Vec::new()
        } else if let Some(raw_words) = raw_line.words {
            let mut words = parse_line_words(&text, raw_words, bound_ms)?;
            if words.iter().any(|word| {
                word.start_ms < start_ms
                    || end_ms.is_some_and(|end| word.end_ms.unwrap_or(word.start_ms) > end)
            }) {
                words.clear();
            }
            words
        } else {
            Vec::new()
        };
        entries.push(Entry {
            start_ms,
            end_ms,
            text,
            words,
        });
    }

    // Preserve author ordering when equal start times exist (overlapping vocals allowed).
    entries.sort_by_key(|e| e.start_ms);

    // Fill missing line `end_ms` strictly from the next chronological line boundary
    // so `active_lines_at` does not keep past lines permanently active. Never overwrite
    // an explicit `end_ms` from the Lyricsfile.
    let len = entries.len();
    for i in 0..len {
        if entries[i].end_ms.is_none() {
            let next_start = entries[i + 1..]
                .iter()
                .map(|e| e.start_ms)
                .find(|&ns| ns > entries[i].start_ms);
            let inferred = next_start
                .or_else(|| {
                    bound_ms
                        .and_then(|b| u32::try_from(b).ok())
                        .filter(|&b| b > entries[i].start_ms)
                })
                .or_else(|| {
                    entries[i]
                        .words
                        .last()
                        .and_then(|w| w.end_ms)
                        .filter(|&we| we > entries[i].start_ms)
                })
                .or_else(|| Some(entries[i].start_ms.saturating_add(4_000)));
            entries[i].end_ms = inferred;
        }
    }

    let lines = entries
        .into_iter()
        .filter(|e| !e.text.trim().is_empty())
        .map(|e| {
            let is_rtl = crate::bidi::is_rtl(&e.text);
            LyricLine {
                start_ms: Some(e.start_ms),
                end_ms: e.end_ms,
                text: e.text,
                words: e.words,
                role: VocalRole::Lead,
                duet: DuetSide::Left,
                romanized: None,
                furigana: Vec::new(),
                translation: None,
                is_rtl,
            }
        })
        .collect();

    Some(lines)
}

fn parse_line_words(
    line_text: &str,
    raw_words: Vec<RawWord>,
    bound_ms: Option<u64>,
) -> Option<Vec<LyricWord>> {
    if raw_words.is_empty() {
        return Some(Vec::new());
    }

    // Validate all word timestamps first so malformed ranges trigger a clean fallback.
    let mut validated: Vec<(String, u32, Option<u32>)> = Vec::with_capacity(raw_words.len());
    for rw in raw_words {
        let (start_ms, end_ms) = validate_and_clamp_range(rw.start_ms, rw.end_ms, bound_ms)?;
        validated.push((rw.text, start_ms, end_ms));
    }

    // Require word tokens to match `line.text` modulo whitespace so stale or corrupt
    // `words` arrays can never display wrong text as synchronized karaoke.
    let words_non_ws = validated
        .iter()
        .flat_map(|(t, _, _)| t.chars())
        .filter(|c| !c.is_whitespace());
    let line_non_ws = line_text.chars().filter(|c| !c.is_whitespace());
    if !words_non_ws.eq(line_non_ws) {
        return Some(Vec::new());
    }

    let mut words: Vec<LyricWord> = Vec::with_capacity(validated.len());
    let mut line_cursor = 0usize;

    for (raw_text, start_ms, end_ms) in validated {
        let leading_ws = raw_text.starts_with(char::is_whitespace);
        let trailing_ws = raw_text.ends_with(char::is_whitespace);
        let trimmed = raw_text.trim();

        if (leading_ws || trimmed.is_empty())
            && let Some(prev) = words.last_mut()
        {
            prev.trailing_space = true;
        }
        if trimmed.is_empty() {
            continue;
        }

        // Tie-breaker for Lyricsfiles that omitted whitespace on word tokens even though
        // `line.text` contains whitespace between them (never adds spaces to CJK).
        if let Some(rel) = line_text[line_cursor..].find(trimmed) {
            if rel > 0
                && line_text[line_cursor..line_cursor + rel]
                    .chars()
                    .any(char::is_whitespace)
                && let Some(prev) = words.last_mut()
            {
                prev.trailing_space = true;
            }
            line_cursor += rel + trimmed.len();
        }

        words.push(LyricWord {
            text: trimmed.to_string(),
            start_ms,
            end_ms,
            trailing_space: trailing_ws,
            syllables: Vec::new(),
        });
    }

    // Reordering tokens would change the displayed text. Keep the line
    // timing when the supplied word timestamps go backwards.
    if words
        .windows(2)
        .any(|pair| pair[0].start_ms > pair[1].start_ms)
    {
        return Some(Vec::new());
    }

    if let Some(last) = words.last_mut() {
        last.trailing_space = false;
    }

    // Guard against fake word sync: require at least two words with distinct timing.
    if words.len() < 2 {
        return Some(Vec::new());
    }
    let first = &words[0];
    let has_progression = words[1..]
        .iter()
        .any(|w| w.start_ms != first.start_ms || w.end_ms != first.end_ms);
    if !has_progression {
        return Some(Vec::new());
    }

    Some(words)
}

/// Returns `true` when `yaml` contains a `%TAG`/`%YAML` directive or an explicit YAML
/// tag (`!tag`, `!!binary`, `!!str`, etc.) outside quoted scalars and block scalars.
/// Lyrics text containing `!` (inside quotes, block scalars, or mid-scalar like `"Hey!"`)
/// is unaffected.
fn has_forbidden_yaml_tag(yaml: &str) -> bool {
    let mut block_scalar_indent: Option<usize> = None;
    let mut saw_content = false;

    for raw_line in yaml.lines() {
        let line = raw_line.trim_end_matches('\r');
        let indent = line
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
        let rest = &line[indent..];

        if rest.is_empty() {
            continue;
        }
        if let Some(parent_indent) = block_scalar_indent {
            if indent > parent_indent {
                continue;
            }
            block_scalar_indent = None;
        }
        if rest.starts_with('#') {
            continue;
        }
        if !saw_content && rest.starts_with('%') {
            return true;
        }
        saw_content = true;

        let bytes = rest.as_bytes();
        let mut i = 0;
        let mut expect_node = true;
        let mut in_single = false;
        let mut in_double = false;

        while i < bytes.len() {
            let b = bytes[i];
            if in_single {
                if b == b'\'' {
                    if bytes.get(i + 1) == Some(&b'\'') {
                        i += 2;
                        continue;
                    }
                    in_single = false;
                }
                i += 1;
                continue;
            }
            if in_double {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == b'"' {
                    in_double = false;
                }
                i += 1;
                continue;
            }

            if b == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
                break;
            }

            if expect_node {
                if b == b' ' || b == b'\t' {
                    i += 1;
                    continue;
                }
                if b == b'!' {
                    return true;
                }
                if b == b'-' && matches!(bytes.get(i + 1), None | Some(b' ') | Some(b'\t')) {
                    i += 1;
                    continue;
                }
                if matches!(b, b'|' | b'>') && is_block_scalar_header(&bytes[i + 1..]) {
                    block_scalar_indent = Some(indent);
                    break;
                }
                if b == b'[' || b == b'{' || b == b',' {
                    i += 1;
                    continue;
                }
                if b == b'\'' {
                    in_single = true;
                    expect_node = false;
                    i += 1;
                    continue;
                }
                if b == b'"' {
                    in_double = true;
                    expect_node = false;
                    i += 1;
                    continue;
                }
                expect_node = false;
                i += 1;
                continue;
            }

            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b':' if matches!(bytes.get(i + 1), None | Some(b' ') | Some(b'\t')) => {
                    expect_node = true;
                }
                b'[' | b'{' | b',' => {
                    expect_node = true;
                }
                _ => {}
            }
            i += 1;
        }
    }
    false
}

fn is_block_scalar_header(after: &[u8]) -> bool {
    let mut i = 0;
    while i < after.len() && matches!(after[i], b'-' | b'+' | b'0'..=b'9') {
        i += 1;
    }
    while i < after.len() && matches!(after[i], b' ' | b'\t') {
        i += 1;
    }
    i == after.len() || after[i] == b'#'
}
