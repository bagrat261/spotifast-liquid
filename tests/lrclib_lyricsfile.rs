//! Synthetic-only regression tests for LRCLIB `lyricsfile` YAML parsing,
//! security budgets, word-sync integrity, strict matching, fallback, HTTP limits,
//! and cache key versioning. No real lyrics or external network calls are made.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use spotifast::lyrics::Query;
use spotifast::lyrics_engine::providers::LrclibRecord;
use spotifast::lyrics_engine::{
    AUTOMATIC_CACHE_DIR_NAME, BoundedLyricsCache, CACHE_SCHEMA_VERSION, LyricsLookupInput,
    LyricsProviderConfig, LyricsProviderKind, LyricsSource, MAX_LYRICSFILE_BYTES, ScriptKind,
    TimingPrecision, build_lyrics_http_client, fetch_lrclib_rich, lyrics_cache_key,
    parse_lyricsfile, parse_lyricsfile_with_duration, resolve_lyrics_unified_with_endpoints,
    score_candidate_match,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "spotifast_lrclib_lf_{label}_{}_{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn synthetic_query() -> Query {
    Query {
        title: "Harbor Lanterns".into(),
        artist: "Synthetic Ensemble".into(),
        album: "Test Album".into(),
        duration_ms: 180_000,
    }
}

fn sample_word_lyricsfile() -> &'static str {
    r#"version: '1.0'
metadata:
  title: 'Harbor Lanterns'
  artist: 'Synthetic Ensemble'
  duration_ms: 180000
  instrumental: false
lines:
  - text: 'Silver lanterns drift'
    start_ms: 1000
    end_ms: 2800
    words:
      - text: 'Silver '
        start_ms: 1000
        end_ms: 1500
      - text: 'lanterns '
        start_ms: 1500
        end_ms: 2200
      - text: 'drift'
        start_ms: 2200
        end_ms: 2800
  - text: 'Quiet harbor night'
    start_ms: 3500
    words:
      - text: 'Quiet '
        start_ms: 3500
      - text: 'harbor '
        start_ms: 4000
        end_ms: 4600
      - text: 'night'
        start_ms: 4600
        end_ms: 5100
"#
}

#[test]
fn parses_exact_word_timings_and_preserves_optional_end_ms() {
    let parsed = parse_lyricsfile(sample_word_lyricsfile(), LyricsSource::Lrclib)
        .expect("valid synthetic lyricsfile should parse");

    assert_eq!(parsed.precision, TimingPrecision::Word);
    assert_eq!(parsed.source, LyricsSource::Lrclib);
    assert!(!parsed.instrumental);
    assert_eq!(parsed.lines.len(), 2);

    let l0 = &parsed.lines[0];
    assert_eq!(l0.text, "Silver lanterns drift");
    assert_eq!(l0.start_ms, Some(1000));
    assert_eq!(l0.end_ms, Some(2800));
    assert_eq!(l0.words.len(), 3);
    assert_eq!(l0.words[0].text, "Silver");
    assert_eq!(l0.words[0].start_ms, 1000);
    assert_eq!(l0.words[0].end_ms, Some(1500));
    assert!(l0.words[0].trailing_space);
    assert_eq!(l0.words[1].text, "lanterns");
    assert_eq!(l0.words[1].start_ms, 1500);
    assert_eq!(l0.words[1].end_ms, Some(2200));
    assert!(l0.words[1].trailing_space);
    assert_eq!(l0.words[2].text, "drift");
    assert_eq!(l0.words[2].start_ms, 2200);
    assert_eq!(l0.words[2].end_ms, Some(2800));
    assert!(!l0.words[2].trailing_space);

    // Second line omits line end_ms (inferred from word end / duration) and omits first word end_ms
    // (must stay None rather than fabricating a word end timestamp).
    let l1 = &parsed.lines[1];
    assert_eq!(l1.start_ms, Some(3500));
    assert_eq!(l1.words[0].text, "Quiet");
    assert_eq!(l1.words[0].start_ms, 3500);
    assert_eq!(l1.words[0].end_ms, None);
    assert!(l1.words[0].trailing_space);
    assert_eq!(l1.words[1].end_ms, Some(4600));
    assert_eq!(l1.words[2].end_ms, Some(5100));
    assert!(!l1.words[2].trailing_space);
}

#[test]
fn handles_unicode_cjk_rtl_and_spacing_variants() {
    let yaml = r#"version: '1.0'
metadata:
  title: 'Unicode Mix'
  artist: 'Test Artist'
lines:
  - text: 'Привет мир ✨'
    start_ms: 1000
    end_ms: 2500
    words:
      - text: 'Привет'
        start_ms: 1000
        end_ms: 1500
      - text: ' мир'
        start_ms: 1500
        end_ms: 2000
      - text: ' '
        start_ms: 2000
      - text: '✨'
        start_ms: 2000
        end_ms: 2500
  - text: '夜空の光'
    start_ms: 3000
    end_ms: 4800
    words:
      - text: '夜空'
        start_ms: 3000
        end_ms: 3600
      - text: 'の'
        start_ms: 3600
        end_ms: 4000
      - text: '光'
        start_ms: 4000
        end_ms: 4800
  - text: 'نور القمر'
    start_ms: 5000
    end_ms: 6800
    words:
      - text: 'نور'
        start_ms: 5000
        end_ms: 5800
      - text: 'القمر'
        start_ms: 5800
        end_ms: 6800
"#;
    let parsed = parse_lyricsfile(yaml, LyricsSource::Lrclib).expect("unicode lyricsfile parses");
    assert_eq!(parsed.precision, TimingPrecision::Word);

    // Leading space on next word + pure whitespace token attach trailing_space cleanly.
    let ru = &parsed.lines[0];
    assert_eq!(ru.words.len(), 3);
    assert_eq!(ru.words[0].text, "Привет");
    assert!(ru.words[0].trailing_space);
    assert_eq!(ru.words[1].text, "мир");
    assert!(ru.words[1].trailing_space);
    assert_eq!(ru.words[2].text, "✨");
    assert!(!ru.words[2].trailing_space);

    // Japanese tokens remain flush without fabricated spaces.
    let jp = &parsed.lines[1];
    assert_eq!(jp.words.len(), 3);
    assert_eq!(jp.words[0].text, "夜空");
    assert!(!jp.words[0].trailing_space);
    assert_eq!(jp.words[1].text, "の");
    assert!(!jp.words[1].trailing_space);
    assert_eq!(jp.words[2].text, "光");
    assert!(!jp.words[2].trailing_space);
    assert_eq!(parsed.language, Some(ScriptKind::Japanese));

    // Arabic line sets RTL flag and uses line.text whitespace tie-breaker.
    let ar = &parsed.lines[2];
    assert!(ar.is_rtl);
    assert_eq!(ar.words.len(), 2);
    assert!(ar.words[0].trailing_space);
    assert!(!ar.words[1].trailing_space);
}

#[test]
fn rejects_range_violations_and_clamps_small_overshoots() {
    // Small end_ms overshoot is clamped to duration_ms.
    let overshoot = r#"version: '1.0'
metadata:
  title: 'Clamp Test'
  artist: 'Artist'
  duration_ms: 10000
lines:
  - text: 'Last line'
    start_ms: 8000
    end_ms: 12000
    words:
      - text: 'Last '
        start_ms: 8000
        end_ms: 9500
      - text: 'line'
        start_ms: 9500
        end_ms: 12000
"#;
    let parsed = parse_lyricsfile(overshoot, LyricsSource::Lrclib).expect("small overshoot clamps");
    assert_eq!(parsed.lines[0].end_ms, Some(10_000));
    assert_eq!(parsed.lines[0].words[1].end_ms, Some(10_000));

    // Words that collapse to the exact same timestamp after clamping must NOT claim word sync.
    let collapsed = r#"version: '1.0'
metadata:
  title: 'Collapse Test'
  artist: 'Artist'
  duration_ms: 10000
lines:
  - text: 'Past end'
    start_ms: 10500
    end_ms: 12000
    words:
      - text: 'Past '
        start_ms: 10500
        end_ms: 11000
      - text: 'end'
        start_ms: 11000
        end_ms: 12000
"#;
    let parsed_c =
        parse_lyricsfile(collapsed, LyricsSource::Lrclib).expect("within 5s overshoot clamps");
    assert_eq!(parsed_c.precision, TimingPrecision::Line);
    assert!(parsed_c.lines[0].words.is_empty());

    // Negative timestamp, end < start, wild overshoot (>5s past duration), and >24h are rejected.
    let cases = [
        r#"version: '1.0'
metadata: { title: 'T', artist: 'A' }
lines: [{ text: 'Neg', start_ms: -10 }]"#,
        r#"version: '1.0'
metadata: { title: 'T', artist: 'A' }
lines: [{ text: 'Inv', start_ms: 2000, end_ms: 1000 }]"#,
        r#"version: '1.0'
metadata: { title: 'T', artist: 'A' }
lines: [{ text: 'InvW', start_ms: 1000, end_ms: 2000, words: [{ text: 'a ', start_ms: 1500, end_ms: 1400 }, { text: 'b', start_ms: 1600 }] }]"#,
        r#"version: '1.0'
metadata: { title: 'T', artist: 'A', duration_ms: 10000 }
lines: [{ text: 'Far', start_ms: 20000 }]"#,
        r#"version: '1.0'
metadata: { title: 'T', artist: 'A' }
lines: [{ text: 'Huge', start_ms: 90000000 }]"#,
    ];
    for (idx, bad) in cases.iter().enumerate() {
        assert!(
            parse_lyricsfile(bad, LyricsSource::Lrclib).is_none(),
            "range violation case {idx} should be rejected"
        );
    }

    // Record duration bound also catches out-of-range lyricsfile timestamps.
    let rec_bound = r#"version: '1.0'
metadata:
  title: 'T'
  artist: 'A'
lines:
  - text: 'Too late'
    start_ms: 20000
"#;
    assert!(
        parse_lyricsfile_with_duration(rec_bound, LyricsSource::Lrclib, Some(10_000)).is_none()
    );
}

#[test]
fn prevents_false_word_sync_for_degenerate_or_mismatched_words() {
    // 1. Single word spanning an entire line.
    let single = r#"version: '1.0'
metadata: { title: 'T', artist: 'A' }
lines:
  - text: 'Hello world'
    start_ms: 1000
    end_ms: 2000
    words:
      - text: 'Hello world'
        start_ms: 1000
        end_ms: 2000
"#;
    let p = parse_lyricsfile(single, LyricsSource::Lrclib).unwrap();
    assert_eq!(p.precision, TimingPrecision::Line);
    assert!(p.lines[0].words.is_empty());

    // 2. Multiple words with identical timestamps (no progression).
    let flat = r#"version: '1.0'
metadata: { title: 'T', artist: 'A' }
lines:
  - text: 'Hello world'
    start_ms: 1000
    end_ms: 2000
    words:
      - text: 'Hello '
        start_ms: 1000
        end_ms: 1000
      - text: 'world'
        start_ms: 1000
        end_ms: 1000
"#;
    let p = parse_lyricsfile(flat, LyricsSource::Lrclib).unwrap();
    assert_eq!(p.precision, TimingPrecision::Line);
    assert!(p.lines[0].words.is_empty());

    // 3. Mismatched words text vs line.text.
    let mismatch = r#"version: '1.0'
metadata: { title: 'T', artist: 'A' }
lines:
  - text: 'Hello world'
    start_ms: 1000
    end_ms: 2000
    words:
      - text: 'Wrong '
        start_ms: 1000
        end_ms: 1400
      - text: 'text'
        start_ms: 1400
        end_ms: 2000
"#;
    let p = parse_lyricsfile(mismatch, LyricsSource::Lrclib).unwrap();
    assert_eq!(p.precision, TimingPrecision::Line);
    assert!(p.lines[0].words.is_empty());

    // 4. `hasWordSync: true` in JSON must NOT promote line-only lyricsfile or invalid YAML.
    let rec: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "hasWordSync": true,
        "syncedLyrics": "[00:01.00] Hello world",
        "lyricsfile": flat,
    }))
    .unwrap();
    let lyrics = rec.to_synced_lyrics(LyricsSource::Lrclib).unwrap();
    assert_eq!(lyrics.precision, TimingPrecision::Line);
    assert!(lyrics.lines[0].words.is_empty());
}

#[test]
fn enforces_yaml_security_budgets_and_spec_restrictions() {
    let dup_key =
        "version: '1.0'\nmetadata:\n  title: 'A'\n  title: 'B'\n  artist: 'C'\nplain: hi\n";
    let alias_bomb = "version: '1.0'\nmetadata: &m\n  title: 'A'\n  artist: 'B'\nplain: *m\n";
    let merge_key =
        "version: '1.0'\nmetadata:\n  title: 'A'\n  artist: 'B'\n  <<: { extra: 1 }\nplain: hi\n";
    let binary_tag =
        "version: '1.0'\nmetadata:\n  title: !!binary YWJj\n  artist: 'B'\nplain: hi\n";
    let str_tag = "version: '1.0'\nmetadata:\n  title: !!str A\n  artist: 'B'\nplain: hi\n";
    let custom_tag = "version: '1.0'\nmetadata:\n  title: !evil A\n  artist: 'B'\nplain: hi\n";
    let tagged_field = "version: '1.0'\nmetadata:\n  !evil title: 'A'\n  artist: 'B'\nplain: hi\n";
    let tag_directive = "%TAG ! tag:example.com,2000:\n---\nversion: '1.0'\nmetadata: { title: 'A', artist: 'B' }\nplain: hi\n";
    let multi_doc =
        "version: '1.0'\nmetadata: { title: 'A', artist: 'B' }\nplain: hi\n---\nversion: '1.0'\n";
    let wrong_ver = "version: '2.0'\nmetadata: { title: 'A', artist: 'B' }\nplain: hi\n";
    let float_ver = "version: 1.0\nmetadata: { title: 'A', artist: 'B' }\nplain: hi\n";
    let missing_artist = "version: '1.0'\nmetadata: { title: 'A' }\nplain: hi\n";
    let legacy_bool = "version: '1.0'\nmetadata: { title: 'A', artist: 'B', instrumental: yes }\n";
    let deep_nest = "version: '1.0'\nmetadata:\n  title: 'A'\n  artist: 'B'\n  extra: [[[[[[[[1]]]]]]]]\nplain: hi\n";
    let oversized = format!(
        "version: '1.0'\nmetadata: {{ title: 'A', artist: 'B' }}\nplain: '{}'\n",
        "x".repeat(MAX_LYRICSFILE_BYTES + 16)
    );
    let conflicting_inst = "version: '1.0'\nmetadata: { title: 'A', artist: 'B', instrumental: true }\nplain: 'Not empty'\n";

    for (name, payload) in [
        ("duplicate key", dup_key),
        ("anchor/alias", alias_bomb),
        ("merge key", merge_key),
        ("binary tag", binary_tag),
        ("explicit str tag", str_tag),
        ("custom tag", custom_tag),
        ("tagged field name", tagged_field),
        ("tag directive", tag_directive),
        ("multi-doc", multi_doc),
        ("wrong version", wrong_ver),
        ("float version", float_ver),
        ("missing artist", missing_artist),
        ("legacy yaml 1.1 bool", legacy_bool),
        ("deep nesting", deep_nest),
        ("oversized", oversized.as_str()),
        ("conflicting instrumental", conflicting_inst),
    ] {
        assert!(
            parse_lyricsfile(payload, LyricsSource::Lrclib).is_none(),
            "security/spec case '{name}' must be rejected"
        );
    }

    // Exclamation marks and literal tag-like text inside quoted or block scalars stay valid.
    let valid_bangs = r#"version: '1.0'
metadata:
  title: 'Hey!! Stop!'
  artist: 'Band!'
lines:
  - text: 'Whoa! !!not-a-tag'
    start_ms: 1000
    end_ms: 2000
plain: |
  !!not-a-tag
  !still plain lyrics
"#;
    let parsed = parse_lyricsfile(valid_bangs, LyricsSource::Lrclib)
        .expect("bangs inside quotes and block scalars must remain valid");
    assert_eq!(parsed.lines[0].text, "Whoa! !!not-a-tag");
}

#[test]
fn fallback_and_precedence_rules_between_lyricsfile_lrc_and_plain() {
    let line_only_lf = r#"version: '1.0'
metadata: { title: 'Harbor Lanterns', artist: 'Synthetic Ensemble' }
lines:
  - text: 'Line from yaml'
    start_ms: 1000
"#;
    let plain_only_lf = r#"version: '1.0'
metadata: { title: 'Harbor Lanterns', artist: 'Synthetic Ensemble' }
plain: |
  Plain from yaml
"#;

    // 1. Word lyricsfile beats line-synced syncedLyrics.
    let r_word: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "hasWordSync": true,
        "syncedLyrics": "[00:01.00]Legacy line",
        "lyricsfile": sample_word_lyricsfile(),
    }))
    .unwrap();
    let d = r_word.to_synced_lyrics(LyricsSource::Lrclib).unwrap();
    assert_eq!(d.precision, TimingPrecision::Word);
    assert_eq!(d.lines[0].text, "Silver lanterns drift");

    // 2. Line-only lyricsfile does NOT override line-synced syncedLyrics.
    let r_line: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "syncedLyrics": "[00:01.00]Legacy LRC line",
        "lyricsfile": line_only_lf,
    }))
    .unwrap();
    let d = r_line.to_synced_lyrics(LyricsSource::Lrclib).unwrap();
    assert_eq!(d.precision, TimingPrecision::Line);
    assert_eq!(d.lines[0].text, "Legacy LRC line");

    // 3. ELRC word-synced syncedLyrics beats line-only lyricsfile.
    let r_elrc: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "syncedLyrics": "[00:01.00]<00:01.00>Fast <00:01.50>ELRC",
        "lyricsfile": line_only_lf,
    }))
    .unwrap();
    let d = r_elrc.to_synced_lyrics(LyricsSource::Lrclib).unwrap();
    assert_eq!(d.precision, TimingPrecision::Word);
    assert_eq!(d.lines[0].text, "Fast ELRC");

    // 4. Line-only lyricsfile beats plainLyrics.
    let r_upgrade_plain: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "plainLyrics": "Legacy plain",
        "lyricsfile": line_only_lf,
    }))
    .unwrap();
    let d = r_upgrade_plain
        .to_synced_lyrics(LyricsSource::Lrclib)
        .unwrap();
    assert_eq!(d.precision, TimingPrecision::Line);
    assert_eq!(d.lines[0].text, "Line from yaml");

    // 5. Plain-only lyricsfile falls back to plainLyrics when both are plain.
    let r_plain_eq: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "plainLyrics": "Legacy plain",
        "lyricsfile": plain_only_lf,
    }))
    .unwrap();
    let d = r_plain_eq.to_synced_lyrics(LyricsSource::Lrclib).unwrap();
    assert_eq!(d.precision, TimingPrecision::Plain);
    assert_eq!(d.lines[0].text, "Legacy plain");

    // 6. Invalid YAML cleanly falls back to syncedLyrics.
    let r_bad: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "syncedLyrics": "[00:01.00]Fallback LRC line",
        "lyricsfile": "version: [\n  not: valid: yaml",
    }))
    .unwrap();
    let d = r_bad.to_synced_lyrics(LyricsSource::Lrclib).unwrap();
    assert_eq!(d.precision, TimingPrecision::Line);
    assert_eq!(d.lines[0].text, "Fallback LRC line");

    // 7. Valid lyricsfile-only record (no syncedLyrics/plainLyrics) works.
    let r_only: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "lyricsfile": sample_word_lyricsfile(),
    }))
    .unwrap();
    assert!(score_candidate_match(&r_only, &synthetic_query(), 5).is_some());
    assert_eq!(
        r_only
            .to_synced_lyrics(LyricsSource::Lrclib)
            .unwrap()
            .precision,
        TimingPrecision::Word
    );
}

#[test]
fn instrumental_lyricsfile_does_not_replace_valid_synced_lyrics() {
    let record: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "lyricsfile": "version: '1.0'\nmetadata: {title: Harbor Lanterns, artist: Synthetic Ensemble, instrumental: true}",
        "syncedLyrics": "[00:01.00]Matching line",
        "plainLyrics": "Plain fallback",
    }))
    .unwrap();
    let lyrics = record.to_synced_lyrics(LyricsSource::Lrclib).unwrap();
    assert_eq!(lyrics.precision, TimingPrecision::Line);
    assert_eq!(lyrics.lines[0].text, "Matching line");
}

#[test]
fn a_line_only_lyricsfile_does_not_keep_the_last_line_lit_through_the_outro() {
    let yaml = "version: '1.0'\nmetadata: {title: Harbor Lanterns, artist: Synthetic Ensemble, duration_ms: 30000}\nlines:\n  - {text: Matching line, start_ms: 1000}\n";
    let lyrics = parse_lyricsfile(yaml, LyricsSource::Lrclib).unwrap();
    assert_eq!(lyrics.lines[0].end_ms, Some(5000));
    assert_eq!(lyrics.active_lines_at(4999, 0), [0]);
    assert!(lyrics.active_lines_at(5000, 0).is_empty());
}

#[test]
fn mismatched_lyricsfile_metadata_keeps_matching_legacy_lines() {
    let query = synthetic_query();
    for wrong_file in [
        sample_word_lyricsfile().replace("Harbor Lanterns'", "Harbor Lanterns (Live)'"),
        sample_word_lyricsfile().replace("Synthetic Ensemble", "Another Artist"),
        sample_word_lyricsfile().replace("180000", "192000"),
        sample_word_lyricsfile()
            .replace(
                "start_ms: 1000\n        end_ms: 1500",
                "start_ms: 900\n        end_ms: 1500",
            )
            .replace(
                "start_ms: 3500\n      - text:",
                "start_ms: 3400\n      - text:",
            ),
    ] {
        let record: LrclibRecord = serde_json::from_value(serde_json::json!({
            "trackName": query.title,
            "artistName": query.artist,
            "duration": 180,
            "lyricsfile": wrong_file,
            "syncedLyrics": "[00:01.00]Matching line",
        }))
        .unwrap();
        let lyrics = record.to_synced_lyrics(LyricsSource::Lrclib).unwrap();
        assert_eq!(lyrics.precision, TimingPrecision::Line);
        assert_eq!(lyrics.lines[0].text, "Matching line");
    }
}

#[test]
fn strict_matching_and_scoring_respect_metadata_and_duration() {
    let q = synthetic_query();

    let wrong_version: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns (Nightcore)",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "hasWordSync": true,
        "lyricsfile": sample_word_lyricsfile(),
    }))
    .unwrap();
    assert!(score_candidate_match(&wrong_version, &q, 5).is_none());

    let wrong_duration: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 195,
        "hasWordSync": true,
        "lyricsfile": sample_word_lyricsfile(),
    }))
    .unwrap();
    assert!(score_candidate_match(&wrong_duration, &q, 5).is_none());

    let line_rec: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "syncedLyrics": "[00:01.00]Line only",
    }))
    .unwrap();
    let word_rec: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "hasWordSync": true,
        "syncedLyrics": "[00:01.00]Line only",
        "lyricsfile": sample_word_lyricsfile(),
    }))
    .unwrap();
    let fake_word_rec: LrclibRecord = serde_json::from_value(serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "duration": 180,
        "hasWordSync": true,
        "syncedLyrics": "[00:01.00]Line only",
        "lyricsfile": "broken: [yaml",
    }))
    .unwrap();

    let (line_score, _) = score_candidate_match(&line_rec, &q, 5).unwrap();
    let (word_score, _) = score_candidate_match(&word_rec, &q, 5).unwrap();
    let (fake_score, _) = score_candidate_match(&fake_word_rec, &q, 5).unwrap();
    assert!(word_score > line_score);
    assert_eq!(fake_score, line_score);
}

fn spawn_mock_server(body_get: String, body_search: String) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let first = req.lines().next().unwrap_or("");
            let (status, body) = if first.contains("/api/search") {
                ("200 OK", body_search.as_str())
            } else if first.contains("/api/get") {
                if body_get.is_empty() {
                    (
                        "404 Not Found",
                        r#"{"statusCode":404,"name":"TrackNotFound"}"#,
                    )
                } else {
                    ("200 OK", body_get.as_str())
                }
            } else {
                ("404 Not Found", "{}")
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}/api"), hits)
}

#[tokio::test]
async fn fetch_lrclib_rich_uses_word_lyricsfile_within_single_request_and_picks_best_search() {
    let get_json = serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "albumName": "Test Album",
        "duration": 180,
        "hasWordSync": true,
        "syncedLyrics": "[00:01.00]Legacy line",
        "lyricsfile": sample_word_lyricsfile(),
    })
    .to_string();
    let (api_base, hits) = spawn_mock_server(get_json, "[]".into());
    let http = build_lyrics_http_client().unwrap();
    let (lyrics, _, _) = fetch_lrclib_rich(
        &http,
        &api_base,
        &synthetic_query(),
        5,
        LyricsSource::Lrclib,
    )
    .await
    .unwrap()
    .expect("should resolve word-synced lyrics");
    assert_eq!(lyrics.precision, TimingPrecision::Word);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "must not issue extra HTTP requests"
    );

    // Search fallback chooses word-synced lyricsfile record over line-only record.
    let search_json = serde_json::json!([
        {
            "trackName": "Harbor Lanterns",
            "artistName": "Synthetic Ensemble",
            "duration": 180,
            "syncedLyrics": "[00:01.00]Line only"
        },
        {
            "trackName": "Harbor Lanterns",
            "artistName": "Synthetic Ensemble",
            "duration": 180,
            "hasWordSync": true,
            "syncedLyrics": "[00:01.00]Line fallback",
            "lyricsfile": sample_word_lyricsfile()
        }
    ])
    .to_string();
    let (search_api, search_hits) = spawn_mock_server(String::new(), search_json);
    let (found, _, _) = fetch_lrclib_rich(
        &http,
        &search_api,
        &synthetic_query(),
        5,
        LyricsSource::Lrclib,
    )
    .await
    .unwrap()
    .expect("should pick best search match");
    assert_eq!(found.precision, TimingPrecision::Word);
    assert_eq!(found.lines[0].words[0].text, "Silver");
    assert_eq!(search_hits.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn cache_key_version_bump_invalidates_old_key_without_deleting_existing_cache() {
    let dir = TempDir::new("cache_bump");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);
    std::fs::create_dir_all(&cache_dir).unwrap();

    // Compute what the previous v3 fingerprint key would have been.
    let mut cfg = LyricsProviderConfig::default();
    cfg.provider_order = vec![LyricsProviderKind::Lrclib];
    cfg.enabled_providers = vec![LyricsProviderKind::Lrclib];
    let q = synthetic_query();
    let mut old_hasher = Sha256::new();
    old_hasher.update(b"spotifast-lyrics-cfg-v3\0");
    old_hasher
        .update(b"order:l,\0word_sync:1\0tol:5\0custom_url:<disabled>\0local_dir:<disabled>\0");
    let old_fp: String = old_hasher
        .finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    let old_key = format!(
        "v{CACHE_SCHEMA_VERSION}|spotify:track:lf_cache_test|syntheticensemble|harborlanterns|testalbum|180|cfg:{old_fp}"
    );
    let new_key = lyrics_cache_key("spotify:track:lf_cache_test", &q, None, &cfg);
    assert_ne!(
        new_key, old_key,
        "cache key must change for lyricsfile parser"
    );

    // Seed old cache entry and verify resolver leaves it intact while fetching new word sync.
    {
        let mut cache = BoundedLyricsCache::new(cache_dir.clone());
        cache.put_negative(&old_key, vec!["lrclib".into()]);
    }
    let old_file_digest = Sha256::digest(old_key.as_bytes());
    let old_file_name: String = old_file_digest
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    let old_cache_path = cache_dir.join(format!("{old_file_name}.json"));
    assert!(old_cache_path.is_file());

    let get_json = serde_json::json!({
        "trackName": "Harbor Lanterns",
        "artistName": "Synthetic Ensemble",
        "albumName": "Test Album",
        "duration": 180,
        "hasWordSync": true,
        "syncedLyrics": "[00:01.00]Legacy line",
        "lyricsfile": sample_word_lyricsfile(),
    })
    .to_string();
    let (api_base, hits) = spawn_mock_server(get_json, "[]".into());
    let http = build_lyrics_http_client().unwrap();

    let out = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:lf_cache_test".into(),
            query: q,
            local_file: None,
            config: cfg,
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir,
        cache_dir,
        Some(api_base),
        Some(String::new()),
        true,
        |_| async { Ok(None) },
    )
    .await;

    assert!(!out.report.from_cache);
    assert_eq!(
        out.report.selected_provider,
        Some(LyricsProviderKind::Lrclib)
    );
    assert_eq!(
        out.lyrics.as_ref().map(|l| l.precision),
        Some(TimingPrecision::Word)
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(
        old_cache_path.is_file(),
        "must not delete unrelated/old cache files on key bump"
    );
}
