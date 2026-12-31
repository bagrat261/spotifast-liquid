//! Universal provider-independent synchronized lyrics engine (Phase 0.3).
//!
//! Clean-room MIT implementation built alongside Spotifast's existing `src/lyrics.rs`
//! to preserve 100% upstream compatibility while adding:
//! - Plain, line-synced, word-synced, and syllable-synced lyrics models
//! - TTML, Enhanced LRC, standard LRC, and plain-text parsing
//! - Background vocals (`ttm:role="x-bg"`), duet alignment (`v1`/`v2`), and instrumental interludes
//! - Per-track playback offset, accurate seek/interpolation clock, and track-change cancellation
//! - Japanese/Korean/Chinese/Cyrillic romanization + Japanese furigana spans
//! - Bounded LRU memory + disk caching and persistent user-imported lyrics files
//!
//! Invariant: NEVER fabricates word-level timestamps from line-level sources.

pub mod cache;
pub mod editor;
mod jp_kanji;
pub mod lyricsfile;
pub mod parsers;
pub mod providers;
pub mod romanize;

use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

pub use cache::{
    AUTOMATIC_CACHE_DIR_NAME, BoundedLyricsCache, CACHE_SCHEMA_VERSION, CacheLookup,
    TrackLyricsOverride, UserLyricsStore,
};
pub use editor::{
    LyricsEditorSession, LyricsExportFormat, export_lyrics, format_lrc_clock, format_ttml_clock,
};
pub use lyricsfile::{MAX_LYRICSFILE_BYTES, parse_lyricsfile, parse_lyricsfile_with_duration};
pub use parsers::{
    LyricsFormatHint, is_technical_metadata_line, parse_auto, parse_clock_timestamp,
    parse_lrc_or_elrc, parse_netease_lrc, parse_plain, parse_ttml, parse_yrc,
};
pub use providers::{
    AttemptStatus, DEFAULT_NETEASE_API, LyricsLookupInput, LyricsLookupOutcome,
    LyricsLookupReport, LyricsProviderConfig, LyricsProviderKind, ProviderAttempt,
    STRICT_MAX_DURATION_TOLERANCE_SECS, TrackVersionProfile, VersionKind,
    build_lyrics_http_client, build_lyrics_http_client_with_proxy, extract_version_profile,
    fetch_lrclib_rich, fetch_netease_rich, lyrics_cache_key, parse_spotify_rich_lyrics,
    resolve_lyrics_unified, resolve_lyrics_unified_streaming,
    resolve_lyrics_unified_streaming_with_endpoints, resolve_lyrics_unified_with_endpoints,
    score_candidate_match, settings_cache_fingerprint, validate_custom_lrclib_url,
    validate_custom_lrclib_url_async,
};
pub use romanize::{FuriganaSpan, ScriptKind, detect_script, furigana_spans, needs_romanization, romanize_line};

/// Highest true timing granularity present in a `SyncedLyrics` document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TimingPrecision {
    #[default]
    Plain,
    Line,
    Word,
    Syllable,
}

/// Vocal track classification for a lyric line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VocalRole {
    #[default]
    Lead,
    Background,
}

/// Horizontal alignment side for duet vocals (`v1` -> Left, `v2` -> Right).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DuetSide {
    #[default]
    Left,
    Right,
}

/// Provenance of a loaded lyrics document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsSource {
    #[default]
    Unknown,
    SpotifySession,
    Lrclib,
    Netease,
    Unison,
    CustomLrclib,
    LocalAudioTag,
    LocalSidecarFile,
    UserImport,
    SyntheticDemo,
}

/// One syllable span inside a multi-syllable word (only populated when the source
/// explicitly provides sub-word timestamps).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricSyllable {
    pub text: String,
    pub start_ms: u32,
    pub end_ms: Option<u32>,
}

/// One timed word (and optional sub-word syllables) inside a synchronized line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricWord {
    pub text: String,
    pub start_ms: u32,
    pub end_ms: Option<u32>,
    #[serde(default)]
    pub trailing_space: bool,
    #[serde(default)]
    pub syllables: Vec<LyricSyllable>,
}

/// Visual finish duration for a final word with neither an explicit `end_ms` nor a known `line_end`.
/// Adds no stored timestamp.
pub(crate) const WORD_FINISH_MS: u32 = 900;

/// Limit inferred sweeps across pauses. Explicit vocal durations can be longer.
const MAX_INFERRED_FILL_MS: u32 = 1_500;

impl LyricWord {
    /// Returns the highlighted fraction of the word at the supplied position.
    pub fn progress_at(&self, position_ms: u32) -> f32 {
        self.progress_until(position_ms, self.finish_at(None, None))
    }

    pub(crate) fn finish_at(&self, next_word: Option<u32>, line_end: Option<u32>) -> u32 {
        let last_syllable = self.syllables.last();
        let start = last_syllable.map_or(self.start_ms, |syllable| syllable.start_ms);
        let supplied_end = last_syllable
            .and_then(|syllable| syllable.end_ms)
            .filter(|&end| end > start)
            .or_else(|| self.end_ms.filter(|&end| end > start));
        if let Some(end) = supplied_end {
            return end;
        }
        // Start-only cues can include silence before the next word. A coincident
        // cue finishes on its mark instead of sweeping over the following word.
        next_word.into_iter().chain(line_end).min().map_or_else(
            || start.saturating_add(WORD_FINISH_MS),
            |end| end.clamp(start, start.saturating_add(MAX_INFERRED_FILL_MS)),
        )
    }

    fn progress_until(&self, position_ms: u32, word_end: u32) -> f32 {
        if position_ms < self.start_ms {
            return 0.0;
        }

        if self.syllables.is_empty() {
            return timed_fraction(position_ms, self.start_ms, word_end);
        }

        let total_chars = self
            .syllables
            .iter()
            .map(|syllable| syllable.text.chars().count().max(1))
            .sum::<usize>() as f32;
        let mut covered = 0.0;
        for (index, syllable) in self.syllables.iter().enumerate() {
            if position_ms < syllable.start_ms {
                break;
            }
            let next_syllable = self.syllables.get(index + 1).map(|next| next.start_ms);
            let end = syllable.end_ms.or(next_syllable).unwrap_or(word_end);
            let weight = syllable.text.chars().count().max(1) as f32;
            covered += weight * timed_fraction(position_ms, syllable.start_ms, end);
        }
        (covered / total_chars).clamp(0.0, 1.0)
    }
}

fn timed_fraction(position_ms: u32, start: u32, end: u32) -> f32 {
    if end <= start {
        return 1.0;
    }
    (position_ms.saturating_sub(start) as f32 / (end - start) as f32).min(1.0)
}

pub(crate) fn timed_words_at(
    words: &[LyricWord],
    position_ms: u32,
    line_end: Option<u32>,
) -> impl Iterator<Item = (&LyricWord, f32)> {
    words.iter().enumerate().map(move |(index, word)| {
        let next = words.get(index + 1).map(|next| next.start_ms);
        (
            word,
            word.progress_until(position_ms, word.finish_at(next, line_end)),
        )
    })
}

/// Explicit instrumental interlude range between vocal lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstrumentalInterlude {
    pub start_ms: u32,
    pub end_ms: u32,
}

impl InstrumentalInterlude {
    pub fn progress_at(&self, position_ms: u32) -> Option<f32> {
        if position_ms < self.start_ms || position_ms >= self.end_ms {
            return None;
        }
        let span = self.end_ms.saturating_sub(self.start_ms).max(1) as f32;
        Some(((position_ms - self.start_ms) as f32 / span).clamp(0.0, 1.0))
    }
}

/// One lyric line with optional timing, word/syllable timing, vocal role, duet side,
/// romanization, furigana, translation, and RTL flag.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_ms: Option<u32>,
    pub end_ms: Option<u32>,
    pub text: String,
    #[serde(default)]
    pub words: Vec<LyricWord>,
    #[serde(default)]
    pub role: VocalRole,
    #[serde(default)]
    pub duet: DuetSide,
    #[serde(default)]
    pub romanized: Option<String>,
    #[serde(default)]
    pub furigana: Vec<FuriganaSpan>,
    #[serde(default)]
    pub translation: Option<String>,
    #[serde(default)]
    pub is_rtl: bool,
}

impl LyricLine {
    /// A Lyricsfile line boundary can be the onset of its last word, or
    /// include the silence before the next phrase. Estimate only missing ends
    /// from nearby onsets, without extending the sweep into the next line.
    fn pace_start_only_ending(&mut self, next_start: Option<u32>) {
        let Some((last, previous)) = self.words.split_last() else {
            return;
        };
        let Some(previous) = previous.last() else {
            return;
        };
        let start = last.start_ms;
        let previous_start = previous.start_ms;
        let mut intervals = [0; 5];
        let mut count = 0;
        for pair in self.words.windows(2).rev().take(5) {
            let gap = pair[1].start_ms.saturating_sub(pair[0].start_ms);
            if (70..=1_000).contains(&gap) {
                intervals[count] = gap;
                count += 1;
            }
        }
        let pace = if count == 0 {
            300
        } else {
            intervals[..count].sort_unstable();
            (intervals[(count - 1) / 2] + intervals[count / 2]) / 2
        };
        let minimum = (pace / 2).clamp(100, 250);
        let maximum = (pace * 2).clamp(300, MAX_INFERRED_FILL_MS);
        let tail = self.end_ms.map(|end| end.saturating_sub(start));
        let duration = match tail {
            Some(ms) if ms >= minimum => ms.min(maximum),
            _ => pace.max(minimum),
        };
        let mut end = start.saturating_add(duration);
        if let Some(boundary) = next_start {
            if boundary < start {
                return;
            }
            end = end.min(boundary);
        }
        // Several trailing tokens can share the next line's exact onset.
        // Spread that group inside the last available interval, preserving
        // the earlier anchor and leaving room for the preceding word.
        if previous_start == start {
            if let Some(anchor) = self.words.iter().rposition(|word| word.start_ms < start) {
                let slots = (self.words.len() - anchor) as u32;
                let room = end - self.words[anchor].start_ms;
                let step = (room / slots).min(pace);
                for (i, word) in self.words[anchor + 1..].iter_mut().rev().enumerate() {
                    word.start_ms = end - step * (i as u32 + 1);
                }
            }
        } else if end - start < minimum {
            let spare = start.saturating_sub(previous_start) / 2;
            if let Some(last) = self.words.last_mut() {
                last.start_ms -= spare.min(minimum - (end - start));
            }
        }
        if let Some(last) = self.words.last_mut() {
            // Make subsequent passes on this display copy use the same interval.
            last.end_ms = Some(end);
        }
        self.end_ms = Some(end);
    }

    pub fn has_word_timing(&self) -> bool {
        !self.words.is_empty()
    }

    /// One timed span around a whole line is still only line timing.
    pub(super) fn has_separate_timing_marks(&self) -> bool {
        self.words.first().is_some_and(|first| {
            self.words.iter().any(|word| {
                word.start_ms != first.start_ms
                    || word
                        .syllables
                        .iter()
                        .any(|syllable| syllable.start_ms != first.start_ms)
            })
        })
    }

    pub(crate) fn vocal_end_ms(&self) -> Option<u32> {
        if self.has_word_timing() {
            self.words
                .iter()
                .enumerate()
                .map(|(index, word)| {
                    let next = self.words.get(index + 1).map(|next| next.start_ms);
                    word.finish_at(next, self.end_ms)
                })
                .max()
        } else {
            self.end_ms
                .or_else(|| self.start_ms.map(|start| start.saturating_add(4_000)))
        }
    }

    pub fn is_active_at(&self, position_ms: u32) -> bool {
        let Some(start) = self.start_ms else {
            return false;
        };
        if position_ms < start || self.end_ms.is_some_and(|end| position_ms >= end) {
            return false;
        }
        self.vocal_end_ms().is_none_or(|end| position_ms < end)
    }
}

/// Credit for community timing supplied by Unison, retained with cached lyrics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnisonCredit {
    pub(crate) video_id: String,
    pub(crate) curator_id: String,
    pub(crate) curator_name: String,
}

impl UnisonCredit {
    pub(crate) fn links(&self) -> Option<(String, String)> {
        if self.video_id.len() != 11
            || !self
                .video_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || self.curator_id.len() != 64
            || !self.curator_id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        Some((
            format!("https://unison.betterlyrics.org/song/{}", self.video_id),
            format!("https://unison.betterlyrics.org/curator/{}", self.curator_id),
        ))
    }
}

/// Full universal synchronized lyrics document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedLyrics {
    pub lines: Vec<LyricLine>,
    pub precision: TimingPrecision,
    pub instrumental: bool,
    #[serde(default)]
    pub interludes: Vec<InstrumentalInterlude>,
    #[serde(default)]
    pub source: LyricsSource,
    /// Intrinsic offset from file metadata (`[offset:...]`), in milliseconds.
    #[serde(default)]
    pub offset_ms: i32,
    #[serde(default)]
    pub language: Option<ScriptKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unison_credit: Option<UnisonCredit>,
}

impl SyncedLyrics {
    /// Converts Spotifast's existing `crate::lyrics::Lyrics` (Spotify `color-lyrics`
    /// or LRCLIB) into a universal `SyncedLyrics` without fabricating word timing.
    /// If any line contains inline Enhanced LRC `<mm:ss.xx>` stamps, upgrades those
    /// real timestamps automatically.
    pub fn from_basic(basic: &crate::lyrics::Lyrics, source: LyricsSource) -> Self {
        if basic.instrumental {
            return Self {
                lines: Vec::new(),
                precision: TimingPrecision::Line,
                instrumental: true,
                interludes: Vec::new(),
                source,
                offset_ms: 0,
                language: None,
                unison_credit: None,
            };
        }
        if !basic.synced {
            let mut out = Self {
                lines: basic
                    .lines
                    .iter()
                    .map(|l| LyricLine {
                        start_ms: None,
                        end_ms: None,
                        is_rtl: crate::bidi::is_rtl(&l.text),
                        text: l.text.clone(),
                        ..Default::default()
                    })
                    .collect(),
                precision: TimingPrecision::Plain,
                instrumental: false,
                interludes: Vec::new(),
                source,
                offset_ms: 0,
                language: None,
                unison_credit: None,
            };
            out.annotate_language();
            return out;
        }

        // Reconstruct LRC text if inline `<mm:ss.xx>` stamps appear in any line so ELRC is preserved.
        let has_inline_elrc = basic.lines.iter().any(|l| l.text.contains('<') && l.text.contains('>'));
        if has_inline_elrc {
            let mut buf = String::new();
            for l in &basic.lines {
                if let Some(ms) = l.at_ms {
                    let mins = ms / 60_000;
                    let secs = (ms % 60_000) / 1_000;
                    let rem = ms % 1_000;
                    buf.push_str(&format!("[{mins:02}:{secs:02}.{rem:03}]{}\n", l.text));
                }
            }
            if let Some(mut parsed) = parse_lrc_or_elrc(&buf, source) {
                parsed.annotate_language();
                return parsed;
            }
        }

        let mut has_word_timings = false;
        let mut lines: Vec<LyricLine> = basic
            .lines
            .iter()
            .map(|l| {
                let words: Vec<LyricWord> = if !l.words.is_empty() {
                    let mut out = Vec::with_capacity(l.words.len());
                    for (idx, w) in l.words.iter().enumerate() {
                        let end = l.word_end(idx);
                        if w.start <= end && end <= l.text.len() {
                            let raw_slice = &l.text[w.start..end];
                            let trimmed = raw_slice.trim_end();
                            let trailing_space = trimmed.len() < raw_slice.len();
                            if !trimmed.is_empty() {
                                let end_ms = l
                                    .words
                                    .get(idx + 1)
                                    .map(|next| next.at_ms.max(w.at_ms));
                                out.push(LyricWord {
                                    text: trimmed.to_string(),
                                    start_ms: w.at_ms,
                                    end_ms,
                                    trailing_space,
                                    syllables: Vec::new(),
                                });
                            }
                        }
                    }
                    if out.len() > 1 {
                        has_word_timings = true;
                        out
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                LyricLine {
                    start_ms: l.at_ms,
                    end_ms: None,
                    words,
                    is_rtl: crate::bidi::is_rtl(&l.text),
                    text: l.text.clone(),
                    ..Default::default()
                }
            })
            .collect();

        // Fill line end times & detect instrumental breaks cleanly.
        let len = lines.len();
        for i in 0..len {
            let next_start = lines.get(i + 1).and_then(|l| l.start_ms);
            if let Some(start) = lines[i].start_ms {
                let line_end = next_start
                    .map(|n| n.max(start + 250))
                    .unwrap_or(start + 4_000);
                lines[i].end_ms = Some(line_end);
            }
        }

        let mut interludes = Vec::new();
        if let Some(first) = lines.first().and_then(|l| l.start_ms)
            && first >= 6_000
        {
            interludes.push(InstrumentalInterlude {
                start_ms: 0,
                end_ms: first,
            });
        }
        let mut kept = Vec::with_capacity(lines.len());
        for line in lines {
            let t = line.text.trim();
            if t.is_empty() || t == "\u{266a}" || t == "\u{266b}" {
                if let (Some(s), Some(e)) = (line.start_ms, line.end_ms)
                    && e > s
                {
                    interludes.push(InstrumentalInterlude {
                        start_ms: s,
                        end_ms: e,
                    });
                }
                continue;
            }
            kept.push(line);
        }
        for pair in kept.windows(2) {
            if let (Some(pe), Some(ns)) = (pair[0].end_ms, pair[1].start_ms)
                && ns.saturating_sub(pe) >= parsers::AUTO_INTERLUDE_GAP_MS
            {
                interludes.push(InstrumentalInterlude {
                    start_ms: pe,
                    end_ms: ns,
                });
            }
        }
        interludes.sort_by_key(|x| x.start_ms);

        let mut out = Self {
            lines: kept,
            precision: if has_word_timings {
                TimingPrecision::Word
            } else {
                TimingPrecision::Line
            },
            instrumental: false,
            interludes,
            source,
            offset_ms: 0,
            language: None,
            unison_credit: None,
        };
        out.annotate_language();
        out
    }

    /// Adapt only the display copy of start-only Lyricsfile cues. Preserve the
    /// original line onset, explicit word and syllable intervals and manual edits.
    pub(crate) fn prepare_karaoke_line(&mut self, index: usize) {
        if !matches!(
            self.source,
            LyricsSource::Lrclib | LyricsSource::CustomLrclib
        ) || self.precision != TimingPrecision::Word
        {
            return;
        }
        let Some(line) = self.lines.get(index) else {
            return;
        };
        if line
            .words
            .iter()
            .any(|word| word.end_ms.is_some() || !word.syllables.is_empty())
        {
            return;
        }
        self.recover_compressed_repeat(index);
        let next_start = self.lines.get(index + 1).and_then(|next| next.start_ms);
        self.lines[index].pace_start_only_ending(next_start);

        // Two or three consecutive flashes can run by in a single frame each.
        // Borrow only spare time from the preceding word. Both outer marks stay
        // fixed, and a single short word (often intentional) is left alone.
        let words = &mut self.lines[index].words;
        let mut first = 1;
        while first + 2 < words.len() {
            let mut after = first;
            while after + 1 < words.len()
                && matches!(
                    words[after + 1].start_ms.checked_sub(words[after].start_ms),
                    Some(1..=60)
                )
            {
                after += 1;
            }
            let count = after - first;
            if matches!(count, 2 | 3) {
                let anchor = words[after].start_ms;
                let room = anchor.saturating_sub(words[first - 1].start_ms);
                let step = (room / (count as u32 + 1)).min(80);
                if step >= 70 {
                    for (i, word) in words[first..after].iter_mut().rev().enumerate() {
                        word.start_ms = anchor - step * (i as u32 + 1);
                    }
                }
            }
            first = after + 1;
        }
    }

    /// On the playback copy only, borrow the rhythm of an identical repeated
    /// phrase when start-only cues are clustered at the very start of a line.
    fn recover_compressed_repeat(&mut self, index: usize) {
        let Some([line, next]) = self
            .lines
            .get(index..)
            .and_then(|rest| rest.first_chunk::<2>())
        else {
            return;
        };
        let (Some(start), Some(end), Some(boundary)) = (line.start_ms, line.end_ms, next.start_ms)
        else {
            return;
        };
        let window = boundary.saturating_sub(start);
        if !(1_500..=8_000).contains(&window)
            || line.words.len() < 5
            || line.words[0].start_ms != start
            || end <= start
            || end - start > window * 45 / 100
            || line.words.iter().any(|w| w.start_ms > end)
            || next.text.trim().is_empty()
        {
            return;
        }

        // Require a second matching line and a similar cadence. Avoid copying
        // from a different verse, a pause, or another collapsed rendition.
        let donor = self
            .lines
            .windows(2)
            .filter_map(|pair| {
                let other = &pair[0];
                if other.text != line.text
                    || pair[1].text != next.text
                    || other.role != line.role
                    || other.duet != line.duet
                    || other.words.len() != line.words.len()
                {
                    return None;
                }
                let origin = other.start_ms?;
                let span = pair[1].start_ms?.checked_sub(origin)?;
                let finish = other.end_ms?.checked_sub(origin)?;
                let last = other.words.last()?.start_ms.checked_sub(origin)?;
                if span.abs_diff(window) > window / 10
                    || last < span * 60 / 100
                    || last >= finish
                    || finish > span
                    || other.words[0].start_ms != origin
                    || other
                        .words
                        .windows(2)
                        .any(|p| p[0].start_ms >= p[1].start_ms)
                    || !other
                        .words
                        .iter()
                        .zip(&line.words)
                        .all(|(a, b)| a.text == b.text)
                {
                    return None;
                }
                Some((other, origin, span, finish))
            })
            .min_by_key(|(_, _, span, _)| span.abs_diff(window));
        let Some((other, origin, span, finish)) = donor else {
            return;
        };
        let scale = |delta: u32| start + (delta * window + span / 2) / span;
        let mut recovered = line.clone();
        for (word, reference) in recovered.words.iter_mut().zip(&other.words) {
            word.start_ms = scale(reference.start_ms - origin);
        }
        recovered.end_ms = Some(scale(finish));
        self.lines[index] = recovered;
    }

    /// Recomputes instrumental interlude ranges from current line timestamps.
    pub fn recompute_interludes(&mut self) {
        let mut interludes = Vec::new();
        if let Some(first) = self.lines.first().and_then(|l| l.start_ms)
            && first >= 6_000
        {
            interludes.push(InstrumentalInterlude {
                start_ms: 0,
                end_ms: first,
            });
        }
        let mut running_end: Option<u32> = None;
        for line in &self.lines {
            if let (Some(prev_end), Some(start)) = (running_end, line.start_ms)
                && start.saturating_sub(prev_end) >= parsers::AUTO_INTERLUDE_GAP_MS
            {
                interludes.push(InstrumentalInterlude {
                    start_ms: prev_end,
                    end_ms: start,
                });
            }
            if let Some(end) = line.end_ms.or(line.start_ms) {
                running_end = Some(running_end.map_or(end, |cur| cur.max(end)));
            }
        }
        interludes.sort_by_key(|x| x.start_ms);
        self.interludes = interludes;
    }

    /// Populates dominant script detection, romanization (when not already supplied by TTML),
    /// and Japanese furigana spans for all lines.
    pub fn annotate_language(&mut self) {
        let mut jp_hits = 0usize;
        let mut ko_hits = 0usize;
        let mut zh_hits = 0usize;
        let mut cyr_hits = 0usize;
        let mut rtl_hits = 0usize;

        for line in &self.lines {
            match detect_script(&line.text) {
                ScriptKind::Japanese => jp_hits += 1,
                ScriptKind::Korean => ko_hits += 1,
                ScriptKind::Chinese => zh_hits += 1,
                ScriptKind::Cyrillic => cyr_hits += 1,
                ScriptKind::Rtl => rtl_hits += 1,
                ScriptKind::Latin => {}
            }
        }

        let dominant = if jp_hits > 0 {
            Some(ScriptKind::Japanese)
        } else if ko_hits > 0 {
            Some(ScriptKind::Korean)
        } else if zh_hits > 0 {
            Some(ScriptKind::Chinese)
        } else if cyr_hits > 0 {
            Some(ScriptKind::Cyrillic)
        } else if rtl_hits > 0 {
            Some(ScriptKind::Rtl)
        } else {
            Some(ScriptKind::Latin)
        };
        self.language = dominant;

        for line in &mut self.lines {
            line.is_rtl = crate::bidi::is_rtl(&line.text);
            if line.romanized.is_none() && needs_romanization(&line.text) {
                line.romanized = romanize_line(&line.text, dominant);
            }
            if dominant == Some(ScriptKind::Japanese) && line.furigana.is_empty() {
                let spans = furigana_spans(&line.text);
                if spans.iter().any(|s| s.reading.is_some()) {
                    line.furigana = spans;
                }
            }
        }
    }

    /// Applies combined file + user offset (clamped safely to `>= 0`).
    pub fn effective_position_ms(&self, raw_position_ms: u32, user_offset_ms: i32) -> u32 {
        let total_offset = i64::from(self.offset_ms) + i64::from(user_offset_ms);
        (i64::from(raw_position_ms) + total_offset).clamp(0, i64::from(u32::MAX)) as u32
    }

    /// Converts a lyric timestamp back into a raw audio seek position so clicking a
    /// lyric line while a sync offset is active lands accurately without double-shifting.
    pub fn raw_seek_position_ms(&self, lyric_time_ms: u32, user_offset_ms: i32) -> u32 {
        let total_offset = i64::from(self.offset_ms) + i64::from(user_offset_ms);
        (i64::from(lyric_time_ms) - total_offset).clamp(0, i64::from(u32::MAX)) as u32
    }

    /// Returns the primary active lead line index at `position_ms` (or `None` before
    /// the first line or for plain untimed lyrics).
    pub fn active_line_at(&self, raw_position_ms: u32, user_offset_ms: i32) -> Option<usize> {
        if self.precision == TimingPrecision::Plain || self.lines.is_empty() {
            return None;
        }
        let pos = self.effective_position_ms(raw_position_ms, user_offset_ms);
        let mut best: Option<usize> = None;
        for (idx, line) in self.lines.iter().enumerate() {
            let Some(start) = line.start_ms else { continue };
            if start <= pos {
                // Prefer lead lines as the primary scroll anchor; fall back to background if needed.
                if line.role == VocalRole::Lead || best.is_none() {
                    best = Some(idx);
                }
            } else {
                break;
            }
        }
        best
    }

    /// Returns all currently active lines (e.g. overlapping lead + background vocals or duet lines).
    pub fn active_lines_at(&self, raw_position_ms: u32, user_offset_ms: i32) -> Vec<usize> {
        if self.precision == TimingPrecision::Plain {
            return Vec::new();
        }
        let pos = self.effective_position_ms(raw_position_ms, user_offset_ms);
        let mut active: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.is_active_at(pos).then_some(i))
            .collect();
        if active.is_empty()
            && self
                .lines
                .iter()
                .rev()
                .find_map(|line| line.start_ms)
                .is_some_and(|last_start| last_start > pos)
            && self
                .active_interlude_at(raw_position_ms, user_offset_ms)
                .is_none()
            && let Some(primary) = self.active_line_at(raw_position_ms, user_offset_ms)
        {
            // Keep the scroll anchor lit across short gaps between lines, then
            // let the final line dim as soon as the vocal timing has ended.
            active.push(primary);
        }
        active
    }

    /// Returns active instrumental interlude progress in `[0.0, 1.0]` if currently inside one.
    pub fn active_interlude_at(
        &self,
        raw_position_ms: u32,
        user_offset_ms: i32,
    ) -> Option<(InstrumentalInterlude, f32)> {
        let pos = self.effective_position_ms(raw_position_ms, user_offset_ms);
        for interlude in &self.interludes {
            if let Some(p) = interlude.progress_at(pos) {
                return Some((*interlude, p));
            }
        }
        None
    }

    /// Whether any line carries genuine word or syllable timestamps.
    pub fn has_word_sync(&self) -> bool {
        matches!(
            self.precision,
            TimingPrecision::Word | TimingPrecision::Syllable
        )
    }

    /// Down-converts to Spotifast's classic `crate::lyrics::Lyrics` so existing
    /// classic side-panel/fullscreen modes continue to display user-imported or
    /// sidecar TTML/ELRC files seamlessly.
    pub fn to_basic(&self) -> crate::lyrics::Lyrics {
        let synced = self.precision != TimingPrecision::Plain
            && !self.lines.is_empty()
            && self.lines.iter().all(|l| l.start_ms.is_some());
        crate::lyrics::Lyrics {
            lines: self
                .lines
                .iter()
                .map(|l| {
                    let words = if synced && l.words.len() > 1 {
                        let mut out = Vec::with_capacity(l.words.len());
                        let mut search_from = 0usize;
                        for w in &l.words {
                            if let Some(rel) = l.text[search_from..].find(&w.text) {
                                let start = search_from + rel;
                                out.push(crate::lyrics::Word {
                                    at_ms: w.start_ms,
                                    start,
                                });
                                search_from = start + w.text.len();
                            }
                        }
                        if out.len() == l.words.len() {
                            out
                        } else {
                            Vec::new()
                        }
                    } else {
                        Vec::new()
                    };
                    crate::lyrics::Line {
                        at_ms: synced.then_some(l.start_ms).flatten(),
                        text: l.text.clone(),
                        words,
                    }
                })
                .collect(),
            synced,
            instrumental: self.instrumental,
        }
    }
}

/// Checks for sidecar `.ttml`, `.elrc`, or `.lrc` files beside a local audio file.
pub fn load_local_sidecar_lyrics(audio_path: &Path) -> Option<SyncedLyrics> {
    for ext in ["ttml", "elrc", "lrc"] {
        let cand = audio_path.with_extension(ext);
        if cand.is_file()
            && let Ok(meta) = std::fs::metadata(&cand)
            && meta.len() > 0
            && meta.len() <= cache::MAX_IMPORT_BYTES as u64
            && let Ok(text) = std::fs::read_to_string(&cand)
        {
            let hint = LyricsFormatHint::from_extension(ext);
            if let Some(mut parsed) = parse_auto(&text, hint, LyricsSource::LocalSidecarFile) {
                parsed.annotate_language();
                return Some(parsed);
            }
        }
    }
    None
}

/// High-precision interpolated playback clock for smooth 60–240 FPS word-by-word karaoke.
/// Anchors to `App::now_playing()` updates, freezes instantaneously when paused, and
/// snaps instantaneously on seek or track change.
#[derive(Clone, Debug)]
pub struct PlaybackClock {
    track_uri: String,
    anchor_pos_ms: u32,
    anchor_instant: Instant,
    duration_ms: u32,
    playing: bool,
}

impl Default for PlaybackClock {
    fn default() -> Self {
        Self {
            track_uri: String::new(),
            anchor_pos_ms: 0,
            anchor_instant: Instant::now(),
            duration_ms: 0,
            playing: false,
        }
    }
}

impl PlaybackClock {
    /// Synchronizes the clock with the latest player state snapshot.
    /// Avoids micro-jitter when the reported position agrees with local interpolation,
    /// stays monotonic against minor backward remote-poll jitter (`<= 600 ms`), and
    /// snaps immediately on real seeks (`> 600 ms` backward or `> 25 ms` forward),
    /// track changes, or play/pause transitions.
    pub fn sync(&mut self, uri: &str, reported_pos_ms: u32, duration_ms: u32, playing: bool, now: Instant) {
        let track_changed = self.track_uri != uri;
        let state_changed = self.playing != playing;
        let predicted = self.position_at(now);
        let drift = (i64::from(reported_pos_ms) - i64::from(predicted)).abs();
        let backward = predicted.saturating_sub(reported_pos_ms);
        let minor_backward_jitter = playing
            && !track_changed
            && !state_changed
            && reported_pos_ms < predicted
            && backward <= 600;

        if track_changed || state_changed || !playing || (!minor_backward_jitter && drift > 25) {
            self.sync_frame(uri, reported_pos_ms, duration_ms, playing, now);
        } else {
            self.duration_ms = duration_ms;
        }
    }

    /// The player has already interpolated this frame and eased remote jitter.
    /// Applying the raw poll filter again would discard its backward corrections.
    pub(crate) fn sync_frame(
        &mut self,
        uri: &str,
        position_ms: u32,
        duration_ms: u32,
        playing: bool,
        now: Instant,
    ) {
        if self.track_uri != uri {
            uri.clone_into(&mut self.track_uri);
        }
        self.anchor_pos_ms = position_ms;
        self.anchor_instant = now;
        self.duration_ms = duration_ms;
        self.playing = playing;
    }

    pub fn seek(&mut self, position_ms: u32, now: Instant) {
        self.anchor_pos_ms = position_ms.min(self.duration_ms.max(position_ms));
        self.anchor_instant = now;
    }

    pub fn position_at(&self, now: Instant) -> u32 {
        if !self.playing {
            return self.anchor_pos_ms;
        }
        let elapsed = now
            .saturating_duration_since(self.anchor_instant)
            .as_millis()
            .min(u128::from(u32::MAX)) as u32;
        let pos = self.anchor_pos_ms.saturating_add(elapsed);
        if self.duration_ms > 0 {
            pos.min(self.duration_ms)
        } else {
            pos
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }
}

/// Synthetic original demo lyrics with real word-level, syllable-level, duet,
/// background vocal, instrumental interlude, Japanese/Furigana, and RTL lines
/// (100% original public-domain / synthetic content for demos & automated tests).
pub fn synthetic_demo_karaoke_lyrics() -> SyncedLyrics {
    let ttml = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal">
  <body>
    <div begin="00:00.000" end="03:00.000">
      <p begin="00:08.000" end="00:13.500" ttm:agent="v1" itunes:key="L1">
        <span begin="00:08.000" end="00:08.900">Silver</span>
        <span begin="00:08.950" end="00:09.850">lanterns</span>
        <span begin="00:09.900" end="00:10.800">drift</span>
        <span begin="00:10.850" end="00:11.800">across</span>
        <span begin="00:11.850" end="00:12.400">the</span>
        <span begin="00:12.450" end="00:13.450">harbor</span>
      </p>
      <p begin="00:14.000" end="00:20.000" ttm:agent="v1" itunes:key="L2">
        <span begin="00:14.000" end="00:14.800">Ev</span><span begin="00:14.800" end="00:15.500">ery</span>
        <span begin="00:15.550" end="00:16.500">ripple</span>
        <span begin="00:16.550" end="00:17.500">glows</span>
        <span begin="00:17.550" end="00:18.300">in</span>
        <span begin="00:18.350" end="00:19.900">glass</span>
        <span ttm:role="x-bg" begin="00:18.400" end="00:20.000">(glows in liquid glass)</span>
      </p>
      <p begin="00:20.500" end="00:26.500" ttm:agent="v2" itunes:key="L3">
        <span begin="00:20.500" end="00:21.500">We</span>
        <span begin="00:21.550" end="00:22.700">follow</span>
        <span begin="00:22.750" end="00:23.900">quiet</span>
        <span begin="00:23.950" end="00:25.100">starlight</span>
        <span begin="00:25.150" end="00:26.400">home</span>
      </p>
      <p begin="00:36.000" end="00:43.000" ttm:agent="v1" itunes:key="L4">
        <span begin="00:36.000" end="00:37.400">夜空</span>
        <span begin="00:37.450" end="00:38.200">の</span>
        <span begin="00:38.250" end="00:39.800">光</span>
        <span begin="00:39.850" end="00:40.700">が</span>
        <span begin="00:40.750" end="00:42.900">夢を運ぶ</span>
      </p>
      <p begin="00:44.000" end="00:50.500" ttm:agent="v1" itunes:key="L5">
        <span begin="00:44.000" end="00:45.200">Streetlights</span>
        <span begin="00:45.250" end="00:46.600">blinking</span>
        <span begin="00:46.650" end="00:47.500">down</span>
        <span begin="00:47.550" end="00:48.200">the</span>
        <span begin="00:48.250" end="00:49.300">river</span>
        <span begin="00:49.350" end="00:50.450">road</span>
      </p>
      <p begin="00:51.000" end="00:57.500" ttm:agent="v2" itunes:key="L6">
        <span begin="00:51.000" end="00:52.400">Every</span>
        <span begin="00:52.450" end="00:53.800">window</span>
        <span begin="00:53.850" end="00:55.100">holding</span>
        <span begin="00:55.150" end="00:56.300">someone's</span>
        <span begin="00:56.350" end="00:57.450">evening</span>
      </p>
      <p begin="00:58.000" end="01:04.500" ttm:agent="v1" itunes:key="L7">
        <span begin="00:58.000" end="00:59.000">Keep</span>
        <span begin="00:59.050" end="00:59.800">the</span>
        <span begin="00:59.850" end="01:01.000">radio</span>
        <span begin="01:01.050" end="01:02.100">low</span>
        <span begin="01:02.150" end="01:03.200">while</span>
        <span begin="01:03.250" end="01:04.450">breathing</span>
      </p>
      <p begin="01:05.000" end="01:12.000" ttm:agent="v1" itunes:key="L8">
        <span begin="01:05.000" end="01:06.500">별빛이</span>
        <span begin="01:06.550" end="01:08.300">고요한</span>
        <span begin="01:08.350" end="01:10.100">밤을</span>
        <span begin="01:10.150" end="01:11.950">비추네</span>
      </p>
      <p begin="01:12.500" end="01:19.000" ttm:agent="v1" itunes:key="L9">
        <span begin="01:12.500" end="01:14.200">نور</span>
        <span begin="01:14.250" end="01:16.400">القمر</span>
        <span begin="01:16.450" end="01:18.900">يهدي الطريق</span>
      </p>
      <p begin="01:20.000" end="01:28.000" ttm:agent="v1" itunes:key="L10">
        <span begin="01:20.000" end="01:21.500">Nowhere</span>
        <span begin="01:21.550" end="01:22.800">else</span>
        <span begin="01:22.850" end="01:24.100">we</span>
        <span begin="01:24.150" end="01:25.600">would</span>
        <span begin="01:25.650" end="01:27.900">rather be</span>
      </p>
    </div>
  </body>
</tt>"#;
    let mut parsed =
        parse_ttml(ttml, LyricsSource::SyntheticDemo).expect("synthetic demo TTML is valid");
    parsed.annotate_language();
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ttml_span_wrapping_a_whole_line_is_not_word_timing() {
        let raw = r#"<tt><body><div>
            <p begin="2s" end="5s"><span begin="2s" end="5s">Paper lanterns glow</span></p>
            <p begin="6s" end="8s"><span begin="6s">Silver</span> <span begin="6s">ripples</span></p>
            </div></body></tt>"#;
        let lyrics = parse_ttml(raw, LyricsSource::Unison).unwrap();
        assert_eq!(lyrics.precision, TimingPrecision::Line);
        assert_eq!(lyrics.lines[0].text, "Paper lanterns glow");
        assert!(lyrics.lines.iter().all(|line| line.words.is_empty()));
    }

    #[test]
    fn ttml_parses_words_syllables_duets_bg_vocals_and_transliteration() {
        let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
        <tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal">
          <head>
            <metadata>
              <translations/>
              <transliteration xml:lang="ja-Latn">
                <text for="L2">Yozora no hikari</text>
              </transliteration>
            </metadata>
          </head>
          <body>
            <div>
              <p begin="00:08.000" end="00:12.000" ttm:agent="v1" itunes:key="L1">
                <span begin="00:08.000" end="00:09.000">Hel</span><span begin="00:09.000" end="00:10.000">lo</span>
                <span begin="00:10.200" end="00:11.800">world</span>
                <span ttm:role="x-bg" begin="00:10.500" end="00:12.000">(echo)</span>
              </p>
              <p begin="00:22.000" end="00:26.000" ttm:agent="v2" itunes:key="L2">
                <span begin="00:22.000" end="00:24.000">夜空</span>
                <span begin="00:24.000" end="00:26.000">の光</span>
              </p>
            </div>
          </body>
        </tt>"#;

        let mut parsed = parse_auto(doc, LyricsFormatHint::Auto, LyricsSource::UserImport).unwrap();
        parsed.annotate_language();
        assert_eq!(parsed.precision, TimingPrecision::Syllable);
        assert_eq!(parsed.lines.len(), 3); // L1 lead, L1 bg, L2 duet

        let l1 = &parsed.lines[0];
        assert_eq!(l1.text, "Hello world");
        assert_eq!(l1.duet, DuetSide::Left);
        assert_eq!(l1.role, VocalRole::Lead);
        assert_eq!(l1.words.len(), 2);
        assert_eq!(l1.words[0].text, "Hello");
        assert_eq!(l1.words[0].syllables.len(), 2);
        assert!((l1.words[0].progress_at(9_000) - 0.6).abs() < 0.05); // "Hel" (3/5 chars) done at 9000ms

        let bg = &parsed.lines[1];
        assert_eq!(bg.role, VocalRole::Background);
        assert_eq!(bg.text, "(echo)");

        let l2 = &parsed.lines[2];
        assert_eq!(l2.duet, DuetSide::Right);
        assert_eq!(l2.romanized.as_deref(), Some("Yozora no hikari"));
        // Intro (0..8s) + middle gap (12s..22s) detected as interludes
        assert!(parsed.interludes.len() >= 2);
    }

    #[test]
    fn line_only_lrc_never_fabricates_word_timestamps() {
        let lrc = "[offset:250]\n[00:05.00]First line here\n[00:10.50]Second line here\n";
        let parsed = parse_auto(lrc, LyricsFormatHint::Auto, LyricsSource::Lrclib).unwrap();
        assert_eq!(parsed.precision, TimingPrecision::Line);
        assert!(!parsed.has_word_sync());
        assert_eq!(parsed.offset_ms, 250);
        for line in &parsed.lines {
            assert!(
                line.words.is_empty(),
                "line-only LRC MUST NOT fabricate word timestamps"
            );
        }
        // Offset shifts 4800 + 250 = 5050 -> line 0 active
        assert_eq!(parsed.active_line_at(4_800, 0), Some(0));
        assert_eq!(parsed.active_line_at(4_800, -500), None);
    }

    #[test]
    fn enhanced_lrc_parses_inline_words_duets_and_syllables() {
        let elrc = "[00:02.00] v1: <00:02.00>Shi<00:02.40>ning <00:03.00>star<00:03.80>\n[00:04.50] v2: <00:04.50>Far <00:05.00>away<00:06.00>\n";
        let parsed = parse_auto(elrc, LyricsFormatHint::Auto, LyricsSource::UserImport).unwrap();
        assert_eq!(parsed.precision, TimingPrecision::Syllable);
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].text, "Shining star");
        assert_eq!(parsed.lines[0].duet, DuetSide::Left);
        assert_eq!(parsed.lines[0].words.len(), 2);
        assert_eq!(parsed.lines[0].words[0].syllables.len(), 2);
        assert_eq!(parsed.lines[1].duet, DuetSide::Right);
        assert_eq!(parsed.lines[1].words.len(), 2);
    }

    #[test]
    fn malformed_inputs_never_panic_and_degrade_safely() {
        for bad in [
            "",
            "   \n\t ",
            "<tt><body><p begin=\"not-a-time\"><span begin=\"999999999999999s\">unclosed",
            "[[[99:99:99.abc]]] <<<broken>>>",
            "<tt><p begin=\"-5s\">negative &unknown; &#x110000; &#999999999;</p>",
        ] {
            let _ = parse_auto(bad, LyricsFormatHint::Auto, LyricsSource::UserImport);
        }
    }

    #[test]
    fn cjk_romanization_furigana_and_rtl_work() {
        // Japanese romaji & furigana
        let mut jp = parse_plain("夜空の光と夢\n明日(あした)へ", LyricsSource::UserImport);
        jp.annotate_language();
        assert_eq!(jp.language, Some(ScriptKind::Japanese));
        assert!(jp.lines[0].romanized.as_deref().unwrap().contains("yozora"));
        assert!(jp.lines[0].furigana.iter().any(|s| s.surface == "夜空" && s.reading.as_deref() == Some("よぞら")));
        assert!(jp.lines[1].furigana.iter().any(|s| s.surface == "明日" && s.reading.as_deref() == Some("あした")));

        // Korean Revised Romanization
        let ko = romanize_line("사랑해요 별빛", Some(ScriptKind::Korean)).unwrap();
        assert!(ko.contains("saranghaeyo"), "got {ko}");

        // Chinese Pinyin
        let zh = romanize_line("我爱夜空的星光", Some(ScriptKind::Chinese)).unwrap();
        assert!(zh.contains("wo ai"), "got {zh}");

        // RTL detection
        let rtl = parse_plain("نور القمر يهدي الطريق", LyricsSource::UserImport);
        assert!(rtl.lines[0].is_rtl);
    }

    #[test]
    fn karaoke_final_word_follows_local_pace_when_the_line_boundary_is_unreliable() {
        let make = |beat: u32, tail: u32, gap: u32| SyncedLyrics {
            source: LyricsSource::Lrclib,
            precision: TimingPrecision::Word,
            lines: vec![
                LyricLine {
                    start_ms: Some(0),
                    end_ms: Some(3 * beat + tail),
                    words: (0..4)
                        .map(|i| LyricWord {
                            text: "cue".into(),
                            start_ms: i * beat,
                            end_ms: None,
                            trailing_space: true,
                            syllables: Vec::new(),
                        })
                        .collect(),
                    ..Default::default()
                },
                LyricLine {
                    start_ms: Some(3 * beat + gap),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let duration = |mut song: SyncedLyrics| {
            song.prepare_karaoke_line(0);
            let line = &song.lines[0];
            let word = line.words.last().unwrap();
            let end = word.finish_at(None, line.end_ms);
            assert!(end <= song.lines[1].start_ms.unwrap());
            assert!(word.start_ms > line.words[2].start_ms);
            end - word.start_ms
        };
        for beat in [160, 320, 500] {
            let short = duration(make(beat, 0, 1_800));
            let long = duration(make(beat, 4_000, 4_000));
            assert!((beat..=beat * 2).contains(&short));
            assert!((beat..=beat * 2).contains(&long));
            assert_eq!(duration(make(beat, beat, 2_000)), beat);
        }
        assert!(duration(make(320, 0, 0)) >= 100);
        let mut tied = make(240, 0, 0);
        tied.lines[0].words[2].start_ms = 720;
        tied.prepare_karaoke_line(0);
        let marks: Vec<_> = tied.lines[0].words.iter().map(|w| w.start_ms).collect();
        assert_eq!(marks, [0, 240, 400, 560]);
        assert_eq!(tied.lines[0].end_ms, Some(720));
        let mut held = make(240, 2_000, 2_500);
        held.lines[0].words[3].end_ms = Some(2_720);
        assert_eq!(duration(held), 2_000);
    }

    #[test]
    fn karaoke_spreads_flash_clusters_within_neighbouring_anchors() {
        let mut lyrics = SyncedLyrics {
            source: LyricsSource::Lrclib,
            precision: TimingPrecision::Word,
            lines: vec![LyricLine {
                start_ms: Some(0),
                end_ms: Some(1_594),
                words: [0, 315, 649, 1_102, 1_125, 1_149, 1_220]
                    .into_iter()
                    .map(|start_ms| LyricWord {
                        text: "cue".into(),
                        start_ms,
                        end_ms: None,
                        trailing_space: true,
                        syllables: Vec::new(),
                    })
                    .collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut explicit = lyrics.clone();
        explicit.lines[0].words[3].end_ms = Some(1_120);
        let original = explicit.clone();
        explicit.prepare_karaoke_line(0);
        assert_eq!(explicit, original);
        lyrics.prepare_karaoke_line(0);
        let marks: Vec<_> = lyrics.lines[0].words.iter().map(|w| w.start_ms).collect();
        assert_eq!(marks, [0, 315, 649, 989, 1_069, 1_149, 1_220]);
        let stable = lyrics.clone();
        lyrics.prepare_karaoke_line(0);
        assert_eq!(lyrics, stable);
    }

    #[test]
    fn karaoke_repeated_phrase_uses_only_a_matching_uncompressed_pass() {
        let line = |start, end, offsets: &[u32]| LyricLine {
            start_ms: Some(start),
            end_ms: Some(start + end),
            text: "one two three four five six seven eight".into(),
            words: offsets
                .iter()
                .enumerate()
                .map(|(i, offset)| LyricWord {
                    start_ms: start + offset,
                    end_ms: None,
                    text: i.to_string(),
                    trailing_space: true,
                    syllables: Vec::new(),
                })
                .collect(),
            ..Default::default()
        };
        let next = |start| LyricLine {
            start_ms: Some(start),
            text: "next phrase".into(),
            ..Default::default()
        };
        let mut lyrics = SyncedLyrics {
            source: LyricsSource::Lrclib,
            precision: TimingPrecision::Word,
            lines: vec![
                line(440, 659, &[0, 108, 141, 163, 175, 208, 250, 292]),
                next(3_920),
                line(
                    58_710,
                    2_818,
                    &[0, 218, 588, 1_511, 1_678, 1_914, 2_115, 2_417],
                ),
                next(62_290),
            ],
            ..Default::default()
        };
        let original = lyrics.clone();
        lyrics.prepare_karaoke_line(0);
        let repaired = &lyrics.lines[0];
        assert_eq!(repaired.words[0].start_ms, 440);
        assert_eq!(repaired.words[7].start_ms, 2_789);
        assert!(repaired.end_ms.unwrap() < 3_920);
        assert_eq!(lyrics.lines[1..], original.lines[1..]);
        for variant in 0..6 {
            let mut sample = original.clone();
            match variant {
                0 => sample.source = LyricsSource::UserImport,
                1 => sample.lines[0].words[2].end_ms = Some(590),
                2 => sample.lines[3].text = "other phrase".into(),
                3 => sample.lines[3].start_ms = Some(65_000),
                4 => sample.lines[2].words[1].text = "different".into(),
                _ => sample.lines[0].end_ms = Some(3_600),
            }
            let before = sample.clone();
            sample.prepare_karaoke_line(0);
            // A separate pacing pass may shorten a trailing silence, but only
            // a verified repeat may replace the internal word marks.
            assert!(
                sample.lines[0]
                    .words
                    .iter()
                    .zip(&before.lines[0].words)
                    .all(|(a, b)| a.start_ms == b.start_ms)
            );
            assert_eq!(sample.lines[1..], before.lines[1..]);
            if variant <= 1 {
                assert_eq!(sample, before);
            }
        }
    }

    #[test]
    fn karaoke_implicit_end_respects_pauses_and_coincident_words() {
        let word = LyricWord {
            start_ms: 1_000,
            end_ms: None,
            text: "cue".into(),
            trailing_space: true,
            syllables: Vec::new(),
        };
        assert_eq!(word.finish_at(Some(6_000), Some(7_000)), 2_500);
        assert_eq!(word.finish_at(Some(1_000), Some(7_000)), 1_000);
        assert_eq!(word.finish_at(Some(1_750), Some(1_600)), 1_600);
        let held = LyricWord {
            end_ms: Some(5_000),
            ..word
        };
        assert_eq!(held.finish_at(Some(6_000), Some(7_000)), 5_000);
    }

    #[test]
    fn absent_word_end_uses_next_authored_time_without_guessing() {
        let word = |start_ms| LyricWord {
            start_ms,
            text: "word".into(),
            end_ms: None,
            trailing_space: false,
            syllables: Vec::new(),
        };
        let words = [word(1_000), word(1_800)];
        let fractions = |at| {
            timed_words_at(&words, at, None)
                .map(|(_, fraction)| fraction)
                .collect::<Vec<_>>()
        };
        assert_eq!(fractions(1_400), [0.5, 0.0]);
        assert_eq!(fractions(1_790), [0.9875, 0.0]);
        assert_eq!(fractions(1_800), [1.0, 0.0]);
        assert_eq!(fractions(1_800 + WORD_FINISH_MS / 2), [1.0, 0.5]);
        assert_eq!(fractions(1_800 + WORD_FINISH_MS), [1.0, 1.0]);
        assert_eq!(words[1].end_ms, None);
        let bounded = timed_words_at(&words, 1_850, Some(1_900)).last().unwrap();
        assert_eq!(bounded.1, 0.5);
    }

    #[test]
    fn final_line_dims_at_vocal_end_even_with_a_long_outro() {
        let word = |start_ms, end_ms| LyricWord {
            start_ms,
            end_ms,
            text: "note".into(),
            trailing_space: true,
            syllables: Vec::new(),
        };
        let line = LyricLine {
            start_ms: Some(5_000),
            end_ms: Some(30_000),
            words: vec![word(5_000, Some(5_200)), word(6_100, Some(6_900))],
            ..Default::default()
        };
        let lyrics = SyncedLyrics {
            precision: TimingPrecision::Word,
            lines: vec![line],
            ..Default::default()
        };
        let sweep = |at| {
            timed_words_at(&lyrics.lines[0].words, at, lyrics.lines[0].end_ms)
                .map(|(_, progress)| progress)
                .collect::<Vec<_>>()
        };
        assert_eq!(sweep(5_700), [1.0, 0.0]);
        assert_eq!(sweep(6_500), [1.0, 0.5]);
        assert_eq!(lyrics.active_lines_at(6_650, 200), [0]);
        assert!(lyrics.active_lines_at(6_700, 200).is_empty());
        assert_eq!(lyrics.active_line_at(15_000, 0), Some(0));
        assert!(lyrics.active_lines_at(15_000, 0).is_empty());
    }

    #[test]
    fn karaoke_timing_finishes_at_a_coincident_line_boundary() {
        let word = LyricWord {
            start_ms: 2_000,
            end_ms: None,
            text: "last".into(),
            trailing_space: false,
            syllables: Vec::new(),
        };
        let words = [word];
        let at = |ms| timed_words_at(&words, ms, Some(2_000)).next().unwrap().1;
        assert_eq!(at(1_999), 0.0);
        assert_eq!(at(2_000), 1.0);
    }

    #[test]
    fn last_word_without_end_fills_until_line_end_up_to_cap() {
        let word = |start_ms, text: &str| LyricWord {
            start_ms,
            end_ms: None,
            text: text.into(),
            trailing_space: true,
            syllables: Vec::new(),
        };
        // Normal line: last word starts at 10_000ms and next line starts at 11_200ms (1.2s sung note).
        let words = vec![word(9_000, "hold"), word(10_000, "on")];
        let at = |ms| {
            timed_words_at(&words, ms, Some(11_200))
                .map(|(_, p)| p)
                .collect::<Vec<_>>()
        };
        // Must still be smoothly filling halfway through the 1.2s word instead of snapping at 360ms.
        assert!((at(10_600)[1] - 0.5).abs() < 0.01, "got {:?}", at(10_600));
        assert_eq!(at(11_200)[1], 1.0);

        // Long instrumental break (line_end 12s later) caps smoothly at MAX_INFERRED_FILL_MS (1.5s).
        let at_break = |ms| {
            timed_words_at(&words, ms, Some(22_000))
                .map(|(_, p)| p)
                .collect::<Vec<_>>()
        };
        assert!((at_break(10_750)[1] - 0.5).abs() < 0.01);
        assert_eq!(at_break(11_500)[1], 1.0);
    }

    #[test]
    fn line_only_lyrics_dim_after_the_last_line_end() {
        let lyrics = SyncedLyrics {
            precision: TimingPrecision::Line,
            lines: vec![LyricLine {
                start_ms: Some(2_000),
                end_ms: Some(4_000),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(!lyrics.has_word_sync());
        assert_eq!(lyrics.active_lines_at(3_999, 0), [0]);
        assert!(lyrics.active_lines_at(4_000, 0).is_empty());
    }

    #[test]
    fn playback_clock_handles_pause_resume_seek_and_track_change() {
        let mut clock = PlaybackClock::default();
        let t0 = Instant::now();
        clock.sync("spotify:track:a", 10_000, 200_000, true, t0);
        assert_eq!(clock.position_at(t0), 10_000);
        assert_eq!(
            clock.position_at(t0 + std::time::Duration::from_millis(500)),
            10_500
        );
        // Pause freezes at current timestamp
        let t1 = t0 + std::time::Duration::from_millis(500);
        clock.sync("spotify:track:a", 10_500, 200_000, false, t1);
        assert_eq!(
            clock.position_at(t1 + std::time::Duration::from_secs(5)),
            10_500
        );
        // Seek snaps immediately
        clock.seek(45_000, t1);
        assert_eq!(clock.position_at(t1), 45_000);
        // Track change snaps cleanly
        clock.sync("spotify:track:b", 0, 180_000, true, t1);
        assert_eq!(clock.position_at(t1), 0);
    }

    #[test]
    fn playback_clock_sync_is_monotonic_against_poll_jitter_and_snaps_on_seek() {
        let mut clock = PlaybackClock::default();
        let t0 = Instant::now();
        clock.sync("spotify:track:a", 20_000, 200_000, true, t0);

        // Advance 500ms locally -> predicted is 20_500ms.
        let t1 = t0 + std::time::Duration::from_millis(500);
        assert_eq!(clock.position_at(t1), 20_500);

        // Remote poll lags 200ms behind -> must stay monotonic (20_500ms).
        clock.sync("spotify:track:a", 20_300, 200_000, true, t1);
        assert_eq!(clock.position_at(t1), 20_500);

        // Remote poll lags 500ms behind (still <= 600ms) -> must stay monotonic.
        let t2 = t1 + std::time::Duration::from_millis(100);
        clock.sync("spotify:track:a", 20_100, 200_000, true, t2);
        assert_eq!(clock.position_at(t2), 20_600);

        // Real backward seek (> 600ms behind predicted) snaps immediately.
        let t3 = t2 + std::time::Duration::from_millis(100);
        clock.sync("spotify:track:a", 19_000, 200_000, true, t3);
        assert_eq!(clock.position_at(t3), 19_000);
    }

    #[test]
    fn bounded_cache_enforces_memory_and_disk_eviction_limits() {
        let dir = std::env::temp_dir().join(format!("spotifast-lyrics-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cache = BoundedLyricsCache::with_limits(dir.clone(), 3, 64 * 1024, 3, 64 * 1024);

        for i in 0..6 {
            let lyrics = parse_plain(&format!("Line {i}"), LyricsSource::Lrclib);
            cache.put(&format!("track-{i}"), lyrics);
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        assert!(cache.mem_len() <= 3, "mem_len={}", cache.mem_len());
        let disk_count = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("json"))
            .count();
        assert!(disk_count <= 3, "disk_count={disk_count}");
        assert!(cache.get("track-5").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
