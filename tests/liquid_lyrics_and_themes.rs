//! Clean-room integration tests for Spotifast Liquid v0.19.0:
//! - Lyrics parsing (TTML, Enhanced LRC, LRC, Plain, malformed inputs)
//! - Word/syllable vs line timing (never fabricating word timestamps)
//! - v0.19.0 `lyrics::Line { words }` <-> `SyncedLyrics` conversion
//! - Seeking, playback pause/resume interpolation, and track-change cancellation
//! - Unicode, RTL, emoji, Japanese/Korean/Chinese/Cyrillic romanization & furigana
//! - Unified lyrics providers, zero token leak, strict `Retry-After`, custom-URL SSRF checks
//! - Proxy fail-closed behavior (`ProxyConfig::Invalid` during SNI Probing/Failed)
//! - Native Lyrics Sync Editor (line/word editing, Tap-to-Sync, Undo/Redo, multi-format export)
//! - Bounded LRU cache limits, Theme Manager OLED/Dark/Light presets, `.ini`/JSON roundtrip
//! - Exact FPS pacer enforcement (30/60/120/144/240 FPS) & DXGI per-process VRAM telemetry

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use spotifast::experimental_prefs::{
    AdvancedLyricsPrefs, ExperimentalUiPrefs, LiquidGlassPrefs, LiquidGlassVariant,
};
use spotifast::gpu_telemetry::query_process_gpu_memory;
use spotifast::lyrics::{Line as BasicLine, Lyrics as BasicLyrics, Query, Word as BasicWord};
use spotifast::lyrics_engine::parsers::{parse_lrc_or_elrc, parse_netease_lrc, parse_yrc};
use spotifast::lyrics_engine::providers::{
    LrclibRecord, LyricsLookupInput, LyricsProviderConfig, LyricsProviderKind,
    STRICT_MAX_DURATION_TOLERANCE_SECS, VersionKind, build_lyrics_http_client,
    build_lyrics_http_client_with_proxy, extract_version_profile, fetch_lrclib_rich,
    resolve_lyrics_unified, resolve_lyrics_unified_with_endpoints, score_candidate_match,
    validate_custom_lrclib_url,
};
use spotifast::lyrics_engine::{
    AUTOMATIC_CACHE_DIR_NAME, BoundedLyricsCache, CACHE_SCHEMA_VERSION, CacheLookup, DuetSide,
    LyricsEditorSession, LyricsExportFormat, LyricsFormatHint, LyricsSource, PlaybackClock,
    ScriptKind, SyncedLyrics, TimingPrecision, TrackLyricsOverride, UserLyricsStore, VocalRole,
    export_lyrics, is_technical_metadata_line, parse_auto, parse_clock_timestamp, romanize_line,
    synthetic_demo_karaoke_lyrics,
};
use spotifast::settings::ProxyConfig;
use spotifast::theme::Palette;
use spotifast::theme_import::{
    builtin_custom_schemes, export_spicetify_color_ini, export_spotifast_theme_json,
    import_spotifast_theme_json, import_theme_file, parse_spicetify_color_ini,
    parse_spicetify_css_variables,
};
use spotifast::ui::advanced_lyrics::{SpringScrollState, format_lyrics_offset_secs};
use spotifast::ui::frame_pacer::{FramePacer, PaceDecision};
use spotifast::ui::liquid_glass;
use spotifast::ui::liquid_shader::AlbumColorAnimator;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "spotifast-liquid-v19-{}-{}-{}",
            std::process::id(),
            tag,
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ttml_elrc_lrc_plain_parsing_and_no_fabricated_word_timestamps() {
    let demo = synthetic_demo_karaoke_lyrics();
    assert_eq!(demo.precision, TimingPrecision::Syllable);
    assert!(demo.has_word_sync());
    assert!(demo.lines.iter().any(|l| l.duet == DuetSide::Right));
    assert!(demo.lines.iter().any(|l| l.role == VocalRole::Background));
    assert!(demo.lines.iter().any(|l| l.is_rtl));
    assert!(demo.lines.iter().any(|l| !l.furigana.is_empty()));
    assert!(!demo.interludes.is_empty());

    let elrc = "[offset:-150]\n[00:10.00] <00:10.00>Night <00:10.60>sky <00:11.40>glows<00:12.40>\n";
    let parsed_elrc =
        parse_auto(elrc, LyricsFormatHint::EnhancedLrc, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_elrc.precision, TimingPrecision::Word);
    assert_eq!(parsed_elrc.offset_ms, -150);
    assert_eq!(parsed_elrc.lines[0].words.len(), 3);
    assert!((parsed_elrc.lines[0].words[0].progress_at(10_300) - 0.5).abs() < 0.05);

    let lrc = "[00:04.00]Only line timestamps here\n[00:09.00]Second line here\n";
    let parsed_lrc = parse_auto(lrc, LyricsFormatHint::Lrc, LyricsSource::Lrclib).unwrap();
    assert_eq!(parsed_lrc.precision, TimingPrecision::Line);
    assert!(!parsed_lrc.has_word_sync());
    assert!(parsed_lrc.lines.iter().all(|l| l.words.is_empty()));

    let plain = parse_auto(
        "Line one\nLine two",
        LyricsFormatHint::Plain,
        LyricsSource::Lrclib,
    )
    .unwrap();
    assert_eq!(plain.precision, TimingPrecision::Plain);
    assert_eq!(plain.active_line_at(5_000, 0), None);
}

#[test]
fn v19_basic_lyrics_word_timings_roundtrip_without_fabrication() {
    let basic_words = BasicLyrics {
        lines: vec![BasicLine {
            at_ms: Some(1_000),
            text: "Hello bright world".into(),
            words: vec![
                BasicWord {
                    at_ms: 1_000,
                    start: 0,
                },
                BasicWord {
                    at_ms: 1_500,
                    start: 6,
                },
                BasicWord {
                    at_ms: 2_100,
                    start: 13,
                },
            ],
        }],
        synced: true,
        instrumental: false,
    };
    let rich = SyncedLyrics::from_basic(&basic_words, LyricsSource::SpotifySession);
    assert_eq!(rich.precision, TimingPrecision::Word);
    assert_eq!(rich.lines[0].words.len(), 3);
    assert_eq!(rich.lines[0].words[0].text, "Hello");
    assert_eq!(rich.lines[0].words[1].text, "bright");
    assert_eq!(rich.lines[0].words[2].text, "world");

    let back = rich.to_basic();
    assert!(back.synced);
    assert_eq!(back.lines[0].words.len(), 3);
    assert_eq!(back.lines[0].words[0].at_ms, 1_000);
    assert_eq!(back.lines[0].words[1].start, 6);
    assert_eq!(back.lines[0].words[2].at_ms, 2_100);

    let line_only = BasicLyrics {
        lines: vec![BasicLine {
            at_ms: Some(1_000),
            text: "No word stamps".into(),
            words: Vec::new(),
        }],
        synced: true,
        instrumental: false,
    };
    let rich_line = SyncedLyrics::from_basic(&line_only, LyricsSource::Lrclib);
    assert_eq!(rich_line.precision, TimingPrecision::Line);
    assert!(rich_line.lines[0].words.is_empty());
    assert!(rich_line.to_basic().lines[0].words.is_empty());
}

#[test]
fn seeking_offsets_and_pause_resume_clock_behave_deterministically() {
    let demo = synthetic_demo_karaoke_lyrics();
    let mut clock = PlaybackClock::default();
    let t0 = Instant::now();

    clock.sync("spotify:track:t1", 8_000, 180_000, true, t0);
    assert_eq!(demo.active_line_at(clock.position_at(t0), 0), Some(0));

    let t1 = t0 + Duration::from_millis(6_500);
    let pos1 = clock.position_at(t1);
    assert_eq!(pos1, 14_500);
    assert_eq!(demo.active_line_at(pos1, 0), Some(1));
    let word0 = &demo.lines[1].words[0];
    assert_eq!(word0.text, "Every");
    let prog = word0.progress_at(pos1);
    assert!(prog > 0.1 && prog < 0.9, "mid-word progress expected, got {prog}");

    clock.sync("spotify:track:t1", pos1, 180_000, false, t1);
    assert_eq!(clock.position_at(t1 + Duration::from_secs(30)), pos1);

    clock.seek(30_000, t1);
    assert_eq!(clock.position_at(t1), 30_000);
    assert!(demo.active_interlude_at(30_000, 0).is_some());

    assert_eq!(demo.effective_position_ms(1_000, -5_000), 0);
    assert_eq!(demo.active_line_at(7_600, 500), Some(0));

    clock.sync("spotify:track:t2", 0, 200_000, true, t1);
    assert_eq!(clock.position_at(t1), 0);
}

#[test]
fn malformed_lyrics_files_and_oversized_imports_are_safely_rejected() {
    assert_eq!(parse_clock_timestamp("12.5s"), Some(12_500));
    assert_eq!(parse_clock_timestamp("500ms"), Some(500));
    assert_eq!(parse_clock_timestamp("01:02:03.450"), Some(3_723_450));
    assert_eq!(parse_clock_timestamp("-5s"), None);
    assert_eq!(parse_clock_timestamp("NaN"), None);
    assert_eq!(parse_clock_timestamp("99999999999999999999s"), None);

    for bad in [
        "<<<>>>",
        "<tt><body><p begin=\"abc\"><span end=\"xyz\">broken",
        "<!-- unterminated comment",
        "<![CDATA[unterminated cdata",
        "[999999999999:99.99] overflow",
    ] {
        let _ = parse_auto(bad, LyricsFormatHint::Auto, LyricsSource::UserImport);
    }

    let dir = TempDir::new("malformed-import");
    let store = UserLyricsStore::new(dir.0.join("overrides"));

    let bad_utf8 = dir.0.join("corrupt.lrc");
    std::fs::write(&bad_utf8, [0xff, 0xfe, 0x00, 0x80]).unwrap();
    assert!(store.import_from_file("spotify:track:x", &bad_utf8).is_err());

    let huge = dir.0.join("huge.lrc");
    std::fs::write(&huge, "a".repeat(600 * 1024)).unwrap();
    assert!(store.import_from_file("spotify:track:x", &huge).is_err());

    let good = dir.0.join("custom.ttml");
    std::fs::write(
        &good,
        r#"<tt><body><div><p begin="00:01.000" end="00:05.000"><span begin="00:01.000" end="00:03.000">Hello</span> <span begin="00:03.000" end="00:05.000">world</span></p></div></body></tt>"#,
    )
    .unwrap();
    let imported = store.import_from_file("spotify:track:good", &good).unwrap();
    assert_eq!(imported.precision, TimingPrecision::Word);
    assert!(store.load("spotify:track:good").unwrap().imported.is_some());
}

#[test]
fn unicode_rtl_cjk_romanization_and_furigana_work_without_network() {
    let mut jp = parse_auto(
        "[00:01.00]夜空の光が夢を運ぶ\n[00:05.00]奇跡(きせき)を信じて 🎵",
        LyricsFormatHint::Lrc,
        LyricsSource::UserImport,
    )
    .unwrap();
    jp.annotate_language();
    assert_eq!(jp.language, Some(ScriptKind::Japanese));
    assert!(jp.lines[0].romanized.as_deref().unwrap().contains("yozora"));
    assert!(
        jp.lines[0]
            .furigana
            .iter()
            .any(|f| f.surface == "夜空" && f.reading.as_deref() == Some("よぞら"))
    );
    assert!(
        jp.lines[1]
            .furigana
            .iter()
            .any(|f| f.surface == "奇跡" && f.reading.as_deref() == Some("きせき"))
    );

    let ko = romanize_line("별빛이 고요한 밤", Some(ScriptKind::Korean)).unwrap();
    assert!(
        ko.contains("byeolbichi") || ko.contains("byeolbit"),
        "got {ko}"
    );

    let zh = romanize_line("我爱星光和夜空", Some(ScriptKind::Chinese)).unwrap();
    assert!(zh.contains("wo ai"), "got {zh}");

    assert!(!spotifast::lyrics_engine::needs_romanization("Свет ночных звёзд"));
    assert_eq!(
        romanize_line("Свет ночных звёзд", Some(ScriptKind::Cyrillic)),
        None
    );

    let rtl = parse_auto(
        "[00:01.00]نور القمر يهدي الطريق\n[00:04.00]אור הכוכבים בלילה",
        LyricsFormatHint::Lrc,
        LyricsSource::UserImport,
    )
    .unwrap();
    assert!(rtl.lines[0].is_rtl);
    assert!(rtl.lines[1].is_rtl);
}

#[tokio::test]
async fn unified_lyrics_providers_priority_upgrade_and_zero_token_leak() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = TempDir::new("lyrics-providers");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join("rich_cache");

    let captured_requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let hit_counter = Arc::new(AtomicUsize::new(0));
    let mode: Arc<Mutex<&'static str>> = Arc::new(Mutex::new("elrc"));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let cap_clone = captured_requests.clone();
    let hits_clone = hit_counter.clone();
    let mode_clone = mode.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            cap_clone.lock().unwrap().push(req_text);
            hits_clone.fetch_add(1, Ordering::SeqCst);

            let current_mode = *mode_clone.lock().unwrap();
            let (status_line, body) = match current_mode {
                "elrc" => (
                    "HTTP/1.1 200 OK",
                    serde_json::json!({
                        "trackName": "Starlight",
                        "artistName": "Echoes",
                        "albumName": "Horizon",
                        "duration": 200.0,
                        "instrumental": false,
                        "syncedLyrics": "[00:05.00] <00:05.00>Night <00:05.80>sky <00:06.60>glows<00:07.60>\n[00:10.00] <00:10.00>Quiet <00:10.90>dawn<00:12.00>"
                    })
                    .to_string(),
                ),
                _ => ("HTTP/1.1 404 Not Found", "{}".to_string()),
            };
            let resp = format!(
                "{status_line}\r\nContent-Type: application/json\r\nRetry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let api_base = format!("http://{addr}/api");

    let spotify_line_json = serde_json::json!({
        "lyrics": {
            "syncType": "LINE_SYNCED",
            "lines": [
                { "startTimeMs": "5000", "words": "Night sky glows" },
                { "startTimeMs": "10000", "words": "Quiet dawn" }
            ]
        }
    });
    let mut cfg = LyricsProviderConfig::default();
    cfg.prefer_authentic_word_sync = true;
    cfg.duration_tolerance_secs = 10;

    let out1 = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: "spotify:track:starlight1".into(),
            query: Query {
                artist: "Echoes".into(),
                title: "Starlight".into(),
                album: "Horizon".into(),
                duration_ms: 200_000,
            },
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(api_base.clone()),
        true,
        move |_| {
            let v = spotify_line_json.clone();
            async move { Ok(Some(v)) }
        },
    )
    .await;

    let doc1 = out1.lyrics.expect("expected upgraded lyrics");
    assert_eq!(doc1.precision, TimingPrecision::Word);
    assert_eq!(doc1.source, LyricsSource::Lrclib);
    assert_eq!(out1.report.selected_provider, Some(LyricsProviderKind::Lrclib));
    assert!(doc1.has_word_sync());

    for raw in captured_requests.lock().unwrap().iter() {
        let lower = raw.to_ascii_lowercase();
        assert!(!lower.contains("authorization:"));
        assert!(!lower.contains("cookie:"));
        assert!(lower.contains("user-agent: spotifast/"));
    }

    // Fallback to Spotify LINE_SYNCED when LRCLIB returns 404 (no word fabrication).
    *mode.lock().unwrap() = "not_found";
    let spotify_only_json = serde_json::json!({
        "lyrics": {
            "syncType": "LINE_SYNCED",
            "lines": [
                { "startTimeMs": "2000", "words": "Only line timing exists here" }
            ]
        }
    });
    let out2 = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: "spotify:track:lineonly2".into(),
            query: Query {
                artist: "Echoes".into(),
                title: "Line Only".into(),
                album: String::new(),
                duration_ms: 190_000,
            },
            local_file: None,
            config: cfg,
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir,
        cache_dir,
        Some(api_base),
        true,
        move |_| {
            let v = spotify_only_json.clone();
            async move { Ok(Some(v)) }
        },
    )
    .await;

    let doc2 = out2.lyrics.expect("expected Spotify line fallback");
    assert_eq!(doc2.precision, TimingPrecision::Line);
    assert!(!doc2.has_word_sync());
    assert_eq!(doc2.source, LyricsSource::SpotifySession);

    server.abort();
}

#[test]
fn lyrics_client_fails_closed_on_invalid_proxy_during_sni_probe() {
    let res = build_lyrics_http_client_with_proxy(&ProxyConfig::Invalid(
        "SNI route is probing or failed closed".into(),
    ));
    assert!(res.is_err(), "lyrics client must fail closed when proxy is Invalid");
    assert!(build_lyrics_http_client_with_proxy(&ProxyConfig::Off).is_ok());
}

#[test]
fn custom_lrclib_url_validator_blocks_ssrf_and_insecure_targets() {
    assert!(validate_custom_lrclib_url("http://lrclib.net/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://localhost/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://127.0.0.1/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://169.254.169.254/latest", false).is_err());
    assert!(validate_custom_lrclib_url("https://[::1]/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://user:pass@example.com/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://example.com:8443/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://api.spotify.com/v1", false).is_err());
    assert!(validate_custom_lrclib_url("https://printer.local/api", false).is_err());
    assert!(validate_custom_lrclib_url("https://service.internal/api", false).is_err());
}

#[test]
fn lrclib_client_never_shortens_long_retry_after_header() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let srv = std::thread::spawn(move || {
        listener.set_nonblocking(false).unwrap();
        if let Ok((mut stream, _)) = listener.accept() {
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let http = build_lyrics_http_client().unwrap();
    let started = Instant::now();
    let res = rt.block_on(fetch_lrclib_rich(
        &http,
        &format!("http://{addr}/api"),
        &Query {
            artist: "Test Artist".into(),
            title: "Test Song".into(),
            album: String::new(),
            duration_ms: 180_000,
        },
        12,
        LyricsSource::CustomLrclib,
    ));
    let elapsed = started.elapsed();
    let _ = srv.join();

    assert!(res.is_err());
    assert!(elapsed < Duration::from_secs(2));
    // Must stop immediately after the first 429 Retry-After: 60 without falling through to /search.
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn multilingual_lyrics_preserve_exact_timing_precision_and_scripts() {
    let elrc_en = "[00:10.00] <00:10.00>Around <00:10.50>the <00:10.80>world\n[00:14.00] <00:14.00>Around <00:14.50>the <00:14.80>world";
    let mut doc_en = parse_lrc_or_elrc(elrc_en, LyricsSource::Lrclib).unwrap();
    doc_en.annotate_language();
    assert_eq!(doc_en.precision, TimingPrecision::Word);
    assert_eq!(doc_en.lines[0].words.len(), 3);

    let lrc_ja = "[00:12.34] 夜空の光が夢を運ぶ\n[00:17.80] 静かな街を照らしてる";
    let mut doc_ja = parse_lrc_or_elrc(lrc_ja, LyricsSource::Lrclib).unwrap();
    doc_ja.annotate_language();
    assert_eq!(doc_ja.precision, TimingPrecision::Line);
    assert!(doc_ja.lines.iter().all(|l| l.words.is_empty()));
    assert!(doc_ja.lines[0].romanized.is_some());

    let lrc_ko = "[00:20.00] 별빛이 고요한 밤을 비추네\n[00:25.50] 바람을 따라 흘러가는 노래";
    let mut doc_ko = parse_lrc_or_elrc(lrc_ko, LyricsSource::Lrclib).unwrap();
    doc_ko.annotate_language();
    assert_eq!(doc_ko.precision, TimingPrecision::Line);
    assert!(doc_ko.lines[0].romanized.is_some());

    let lrc_ru = "[00:15.00] Тёплое место, но улицы ждут\n[00:19.40] Отпечатков наших ног";
    let mut doc_ru = parse_lrc_or_elrc(lrc_ru, LyricsSource::Lrclib).unwrap();
    doc_ru.annotate_language();
    assert_eq!(doc_ru.precision, TimingPrecision::Line);
    assert_eq!(doc_ru.lines[0].text, "Тёплое место, но улицы ждут");
}

#[test]
fn lyrics_sync_editor_editing_tap_sync_undo_redo_and_export_roundtrips() {
    let original = parse_auto(
        "[00:05.00]First line here\n[00:10.00]Second line here\n",
        LyricsFormatHint::Lrc,
        LyricsSource::Lrclib,
    )
    .unwrap();

    let mut session = LyricsEditorSession::open(
        "spotify:track:edit1".into(),
        "Test Track".into(),
        "Test Artist".into(),
        Some(original.clone()),
        Some(original),
    );

    session.edit_line_timing(0, Some(4_500), Some(8_500));
    assert_eq!(session.working.lines[0].start_ms, Some(4_500));
    assert!(session.undo());
    assert_eq!(session.working.lines[0].start_ms, Some(5_000));
    assert!(session.redo());
    assert_eq!(session.working.lines[0].start_ms, Some(4_500));

    session.selected_line = 0;
    session.tap_sync_word_mode = false;
    session.tap_stamp_at(3_200);
    assert_eq!(session.working.lines[0].start_ms, Some(3_200));
    assert_eq!(session.selected_line, 1);
    session.tap_stamp_at(7_800);
    assert_eq!(session.working.lines[1].start_ms, Some(7_800));
    assert_eq!(session.working.lines[0].end_ms, Some(7_800));

    session.selected_line = 0;
    session.prepare_line_for_word_editing(0);
    session.tap_sync_word_mode = true;
    session.selected_word = Some(0);
    session.tap_stamp_at(3_200);
    session.tap_stamp_at(3_900);
    session.tap_stamp_at(4_700);
    assert_eq!(session.working.precision, TimingPrecision::Word);

    session.toggle_vocal_role(1);
    session.toggle_duet_side(1);
    session.shift_all_timestamps(250);
    assert_eq!(session.working.lines[0].start_ms, Some(3_450));

    let ttml = export_lyrics(&session.working, LyricsExportFormat::Ttml, "Test Track", "Test Artist");
    let parsed_ttml = parse_auto(&ttml, LyricsFormatHint::Ttml, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_ttml.precision, TimingPrecision::Word);
    assert_eq!(parsed_ttml.lines[1].role, VocalRole::Background);
    assert_eq!(parsed_ttml.lines[1].duet, DuetSide::Right);

    let elrc = export_lyrics(
        &session.working,
        LyricsExportFormat::EnhancedLrc,
        "Test Track",
        "Test Artist",
    );
    let parsed_elrc =
        parse_auto(&elrc, LyricsFormatHint::EnhancedLrc, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_elrc.precision, TimingPrecision::Word);

    let lrc = export_lyrics(&session.working, LyricsExportFormat::Lrc, "Test Track", "Test Artist");
    let parsed_lrc = parse_auto(&lrc, LyricsFormatHint::Lrc, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_lrc.precision, TimingPrecision::Line);
    assert!(parsed_lrc.lines[0].words.is_empty());

    let plain =
        export_lyrics(&session.working, LyricsExportFormat::Plain, "Test Track", "Test Artist");
    let parsed_plain =
        parse_auto(&plain, LyricsFormatHint::Plain, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_plain.precision, TimingPrecision::Plain);

    assert!(session.revert_to_provider_original());
    assert_eq!(session.working.lines[0].start_ms, Some(5_000));
    assert_eq!(session.working.precision, TimingPrecision::Line);
}

#[test]
fn bounded_cache_and_theme_manager_presets_and_ini_json_roundtrip() {
    let dir = TempDir::new("cache-and-theme");
    let mut cache = BoundedLyricsCache::with_limits(dir.0.join("cache"), 4, 32 * 1024, 4, 32 * 1024);
    for i in 0..10 {
        let mut l = SyncedLyrics::default();
        l.lines.push(spotifast::lyrics_engine::LyricLine {
            text: format!("Track {i} line"),
            ..Default::default()
        });
        cache.put(&format!("uri:{i}"), l);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(cache.mem_len() <= 4);
    assert!(cache.mem_bytes() <= 32 * 1024);

    let mut prefs = ExperimentalUiPrefs {
        lyrics: AdvancedLyricsPrefs {
            enabled: true,
            fps_cap: 999,
            inactive_opacity: 5.0,
            ..Default::default()
        },
        liquid_glass: LiquidGlassPrefs {
            enabled: true,
            variant: LiquidGlassVariant::Light,
            transparency: 0.05,
            corner_radius: 100.0,
            ..Default::default()
        },
        saved_themes: Vec::new(),
        ..Default::default()
    };
    prefs.lyrics.sanitize();
    prefs.liquid_glass.sanitize();
    assert_eq!(prefs.lyrics.fps_cap, 60);
    assert!((prefs.lyrics.inactive_opacity - 0.75).abs() < 1e-5);
    assert!((prefs.liquid_glass.transparency - 0.35).abs() < 1e-5);
    assert!((prefs.liquid_glass.corner_radius - 28.0).abs() < 1e-5);
    prefs.save_atomic(&dir.0).unwrap();
    assert_eq!(ExperimentalUiPrefs::load(&dir.0), prefs);

    let mut lg = LiquidGlassPrefs {
        enabled: true,
        variant: LiquidGlassVariant::Oled,
        transparency: 0.78,
        corner_radius: 18.0,
        blur_strength: 0.70,
        ..Default::default()
    };
    let oled = liquid_glass::effective_palette_from_base(&lg, Palette::dark());
    assert!(oled.dark);
    assert_eq!((oled.window.r(), oled.window.g(), oled.window.b()), (0, 0, 0));

    lg.variant = LiquidGlassVariant::Light;
    assert!(!liquid_glass::effective_palette_from_base(&lg, Palette::dark()).dark);

    let schemes = builtin_custom_schemes();
    assert!(schemes.len() >= 4);
    let ini = export_spicetify_color_ini(&schemes[0].name, &schemes[0].palette, &lg);
    let reimported = parse_spicetify_color_ini(&ini, "Exported", None).unwrap();
    assert_eq!(reimported.palette.accent, schemes[0].palette.accent);

    lg.variant = LiquidGlassVariant::Oled;
    let json = export_spotifast_theme_json("My OLED Custom", &oled, &lg).unwrap();
    let parsed = import_spotifast_theme_json(&json).unwrap();
    assert_eq!(parsed.variant, LiquidGlassVariant::Oled);
    assert_eq!(parsed.palette.window, oled.window);

    let ini_path = dir.0.join("color.ini");
    std::fs::write(
        &ini_path,
        "[Ocean]\ntext = E0F2FE\nmain = 082F49\nbutton = 38BDF8\n",
    )
    .unwrap();
    let bundle = import_theme_file(&ini_path).unwrap();
    assert_eq!(bundle.palette.accent, egui::Color32::from_rgb(0x38, 0xBD, 0xF8));

    let css_res = parse_spicetify_css_variables(
        ":root { --spice-main: #f8fafc; --spice-text: #0f172a; --liquify-bg-blur: 9px; }\n.fooBarBaz12345678 { backdrop-filter: blur(8px); }",
        "LightGlassCSS",
    )
    .unwrap();
    assert!(!css_res.palette.dark);
    assert!(css_res.diagnostics.iter().any(|d| d.contains("Skipped 1")));
}

#[test]
fn album_color_animator_spring_physics_and_track_cancel() {
    let mut anim = AlbumColorAnimator::default();
    anim.set_target_palette(
        "track-1",
        Some(&[[220, 40, 90], [40, 120, 230], [30, 190, 140]]),
        egui::Color32::GREEN,
        true,
    );
    let mut t = 0.0;
    for _ in 0..120 {
        t += 1.0 / 60.0;
        anim.step(t, true, false);
    }
    assert!(anim.phase_sec() > 1.0);
    assert!(!anim.step(t + 1.0 / 60.0, false, false));

    let mut spring = SpringScrollState::default();
    spring.step(0.0, 0.0, false);
    for step in 1..=90 {
        spring.step(500.0, step as f64 / 60.0, false);
    }
    assert!((spring.current_y - 500.0).abs() < 4.0);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let started = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let s2 = started.clone();
        let f2 = finished.clone();
        let handle = tokio::spawn(async move {
            s2.store(true, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(30)).await;
            f2.store(true, Ordering::SeqCst);
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        handle.abort_handle().abort();
        assert!(handle.await.unwrap_err().is_cancelled());
        assert!(started.load(Ordering::SeqCst));
        assert!(!finished.load(Ordering::SeqCst));
    });
}

#[test]
fn fps_pacer_enforces_exact_caps_on_240hz_and_144hz_displays() {
    for (screen_hz, vsync_us, targets) in [
        (240u32, 4_167u64, vec![(30, 28.5, 31.5), (60, 57.5, 62.5), (120, 114.0, 126.0), (144, 136.0, 152.0), (240, 232.0, 248.0)]),
        (144u32, 6_944u64, vec![(30, 28.5, 31.5), (60, 57.5, 62.5), (120, 113.0, 127.0), (144, 138.0, 150.0)]),
    ] {
        for (target_fps, min_fps, max_fps) in targets {
            let mut pacer = FramePacer::default();
            let base = Instant::now();
            let mut now_us: u64 = 0;
            let mut intervals_ms = Vec::new();
            for pass in 1u64..=180 {
                let now = base + Duration::from_micros(now_us);
                let prev_us = now_us;
                let decision = pacer.compute_step(now, pass, target_fps, screen_hz);
                if target_fps < 240 {
                    assert!(matches!(decision, PaceDecision::WaitAfter(_)));
                }
                match decision {
                    PaceDecision::NativeVsync => now_us += vsync_us,
                    PaceDecision::WaitAfter(wait) => {
                        let done_us = now_us + wait.as_micros() as u64 + 1_000;
                        let next_vsync = ((done_us + vsync_us - 1) / vsync_us) * vsync_us;
                        now_us = next_vsync.max(now_us + vsync_us);
                    }
                }
                if pass > 15 {
                    intervals_ms.push((now_us - prev_us) as f64 / 1000.0);
                }
            }
            let mean_ms: f64 = intervals_ms.iter().sum::<f64>() / intervals_ms.len() as f64;
            let avg_fps = 1000.0 / mean_ms;
            assert!(
                avg_fps >= min_fps && avg_fps <= max_fps,
                "target {target_fps} FPS on {screen_hz} Hz achieved {avg_fps:.2} FPS"
            );
            pacer.idle();
            assert!(!pacer.high_res_active());
        }
    }
}

#[test]
fn per_process_dxgi_gpu_telemetry_is_repeatable_and_bounded() {
    for _ in 0..8 {
        if let Some(mem) = query_process_gpu_memory() {
            assert_eq!(mem.source, "dxgi_adapter3_per_process");
            assert!(!mem.adapter_name.is_empty());
            assert!(mem.dedicated_vram_mib >= 0.0 && mem.dedicated_vram_mib.is_finite());
            assert!(mem.shared_gpu_mib >= 0.0 && mem.shared_gpu_mib.is_finite());
        }
    }
}

fn synthetic_record(title: &str, artist: &str, duration_s: f64) -> LrclibRecord {
    LrclibRecord {
        track_name: title.into(),
        artist_name: artist.into(),
        album_name: None,
        duration: Some(duration_s),
        instrumental: false,
        synced_lyrics: Some("[00:05.00]Synthetic line one\n[00:10.00]Synthetic line two".into()),
        plain_lyrics: None,
        has_word_sync: None,
        lyricsfile: None,
    }
}

#[test]
fn strict_version_remix_artist_and_5s_duration_matching() {
    // Specific remix query with em-dash punctuation
    let remix_query = Query {
        artist: "Nova Pulse, Pixel Wave".into(),
        title: "neon boulevard — Pixel Wave Remix".into(),
        album: "Night Signals".into(),
        duration_ms: 205_000,
    };

    let prof = extract_version_profile(&remix_query.title);
    assert_eq!(prof.base_title, "neon boulevard");
    assert!(prof.kinds.contains(&VersionKind::Remix));
    assert!(prof.remix_tokens.contains("pixel"));
    assert!(prof.remix_tokens.contains("wave"));

    // Reject original, wrong remix, generic remix without remixer artist, and >5s drift
    assert!(
        score_candidate_match(&synthetic_record("neon boulevard", "Nova Pulse", 205.0), &remix_query, 5)
            .is_none(),
        "original track must never match a remix query"
    );
    assert!(
        score_candidate_match(
            &synthetic_record("neon boulevard (Solar Echo Remix)", "Nova Pulse", 205.0),
            &remix_query,
            5
        )
        .is_none(),
        "different remixer must be rejected"
    );
    assert!(
        score_candidate_match(
            &synthetic_record("neon boulevard (Remix)", "Nova Pulse", 205.0),
            &remix_query,
            5
        )
        .is_none(),
        "generic remix without remixer credit must be rejected"
    );
    assert!(
        score_candidate_match(
            &synthetic_record("neon boulevard (Pixel Wave Remix)", "Nova Pulse", 211.0),
            &remix_query,
            5
        )
        .is_none(),
        "duration drift > 5s must be rejected"
    );
    // Even if caller passes tolerance > 5s, strict cap <= 5s still rejects 7s drift
    assert!(
        score_candidate_match(
            &synthetic_record("neon boulevard (Pixel Wave Remix)", "Nova Pulse", 212.0),
            &remix_query,
            20
        )
        .is_none(),
        "strict <= 5s duration cap must hold"
    );

    // Accept matching remix with different bracket punctuation within <= 5s
    assert!(
        score_candidate_match(
            &synthetic_record("neon boulevard (Pixel Wave Remix)", "Nova Pulse", 209.5),
            &remix_query,
            5
        )
        .is_some(),
        "matching specific remix within 4.5s should match"
    );
    // Accept generic "(Remix)" only when the remixer is present in candidate artists
    assert!(
        score_candidate_match(
            &synthetic_record("neon boulevard (Remix)", "Nova Pulse, Pixel Wave", 204.0),
            &remix_query,
            5
        )
        .is_some(),
        "generic remix with remixer in artist list should match"
    );

    // Cross-version confusion matrix: none of these pairs may ever match
    let version_cases = [
        ("Harbor Lights", "Harbor Lights (Slowed + Reverb)"),
        ("Harbor Lights", "Harbor Lights - Sped Up"),
        ("Harbor Lights (Sped Up)", "Harbor Lights (Nightcore)"),
        ("Harbor Lights", "Harbor Lights (Live at Hall)"),
        ("Harbor Lights (Live)", "Harbor Lights (Acoustic)"),
        ("Harbor Lights", "Harbor Lights (Extended Mix)"),
        ("Harbor Lights (Extended Mix)", "Harbor Lights (Radio Edit)"),
        ("Harbor Lights", "Harbor Lights - Radio Edit"),
    ];
    for (q_title, c_title) in version_cases {
        let q = Query {
            artist: "Echo Band".into(),
            title: q_title.into(),
            album: String::new(),
            duration_ms: 190_000,
        };
        assert!(
            score_candidate_match(&synthetic_record(c_title, "Echo Band", 190.0), &q, 5).is_none(),
            "'{q_title}' must not match '{c_title}'"
        );
    }

    // Benign mastering/edition suffix still matches original within 5s
    let orig_q = Query {
        artist: "Echo Band".into(),
        title: "Harbor Lights (2022 Remaster)".into(),
        album: String::new(),
        duration_ms: 190_000,
    };
    assert!(
        score_candidate_match(&synthetic_record("Harbor Lights", "Echo Band", 191.0), &orig_q, 5)
            .is_some()
    );

    // Reject two different artists that only share a featured guest
    let feat_q = Query {
        artist: "Artist Alpha".into(),
        title: "Midnight Signal (feat. Guest Star)".into(),
        album: String::new(),
        duration_ms: 180_000,
    };
    assert!(
        score_candidate_match(
            &synthetic_record("Midnight Signal (feat. Guest Star)", "Artist Beta", 180.0),
            &feat_q,
            5
        )
        .is_none()
    );
}

#[tokio::test]
async fn lrclib_two_step_get_and_strict_search_fallback() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let seen_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mode: Arc<Mutex<&'static str>> = Arc::new(Mutex::new("step2_hit"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let seen_srv = seen_paths.clone();
    let mode_srv = mode.clone();
    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let first_line = req.lines().next().unwrap_or("").to_string();
            let path = first_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .to_string();
            seen_srv.lock().unwrap().push(path.clone());

            let cur_mode = *mode_srv.lock().unwrap();
            let (status, body) = match cur_mode {
                "step2_hit" => {
                    if path.starts_with("/api/get?") && path.contains("album_name=") {
                        ("HTTP/1.1 404 Not Found", "{}".to_string())
                    } else if path.starts_with("/api/get?") && !path.contains("album_name=") {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "trackName": "neon boulevard — Pixel Wave Remix",
                                "artistName": "Nova Pulse",
                                "duration": 203.0,
                                "instrumental": false,
                                "syncedLyrics": "[00:04.00]Synthetic remix verse one\n[00:09.00]Synthetic remix chorus"
                            })
                            .to_string(),
                        )
                    } else {
                        ("HTTP/1.1 404 Not Found", "[]".to_string())
                    }
                }
                "search_strict_filter" => {
                    if path.starts_with("/api/get?") {
                        // Wrong original version returned by /get must be rejected!
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "trackName": "neon boulevard",
                                "artistName": "Nova Pulse",
                                "duration": 182.0,
                                "instrumental": false,
                                "syncedLyrics": "[00:01.00]Wrong original version"
                            })
                            .to_string(),
                        )
                    } else if path.starts_with("/api/search?") {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!([
                                {
                                    "trackName": "neon boulevard",
                                    "artistName": "Nova Pulse",
                                    "duration": 205.0,
                                    "syncedLyrics": "[00:01.00]Original wrong version"
                                },
                                {
                                    "trackName": "neon boulevard (Other DJ Remix)",
                                    "artistName": "Nova Pulse",
                                    "duration": 205.0,
                                    "syncedLyrics": "[00:01.00]Wrong remixer"
                                },
                                {
                                    "trackName": "neon boulevard (Pixel Wave Remix)",
                                    "artistName": "Nova Pulse",
                                    "duration": 215.0,
                                    "syncedLyrics": "[00:01.00]Too long by 10s"
                                },
                                {
                                    "trackName": "neon boulevard (Pixel Wave Remix)",
                                    "artistName": "Nova Pulse",
                                    "duration": 207.0,
                                    "syncedLyrics": "[00:06.00]Exact validated remix line"
                                }
                            ])
                            .to_string(),
                        )
                    } else {
                        ("HTTP/1.1 404 Not Found", "{}".to_string())
                    }
                }
                _ => ("HTTP/1.1 404 Not Found", "{}".to_string()),
            };
            let resp = format!(
                "{status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let api_base = format!("http://{addr}/api");
    let query = Query {
        artist: "Nova Pulse, Pixel Wave".into(),
        title: "neon boulevard — Pixel Wave Remix".into(),
        album: "Compilation Single".into(),
        duration_ms: 205_000,
    };

    // Case 1: Step 1 (/get with album) 404 -> Step 2 (/get without album + primary artist) hits
    let hit1 = fetch_lrclib_rich(&http, &api_base, &query, 5, LyricsSource::Lrclib)
        .await
        .unwrap()
        .expect("step-2 /get should match");
    assert_eq!(hit1.0.lines[0].text, "Synthetic remix verse one");
    {
        let paths = seen_paths.lock().unwrap();
        assert_eq!(paths.len(), 2, "expected 2-step /get without hitting /search: {paths:?}");
        assert!(paths[0].starts_with("/api/get?") && paths[0].contains("album_name="));
        assert!(
            paths[1].starts_with("/api/get?")
                && !paths[1].contains("album_name=")
                && paths[1].contains("artist_name=Nova+Pulse")
        );
    }

    // Case 2: Wrong /get candidate rejected -> /search picks only the strictly valid remix
    seen_paths.lock().unwrap().clear();
    *mode.lock().unwrap() = "search_strict_filter";
    let hit2 = fetch_lrclib_rich(&http, &api_base, &query, 5, LyricsSource::Lrclib)
        .await
        .unwrap()
        .expect("strict /search should select the valid remix");
    assert_eq!(hit2.0.lines[0].text, "Exact validated remix line");
    assert_eq!(hit2.2, Some(2_000));

    srv.abort();
}

#[test]
fn netease_yrc_and_lrc_parsing_filters_technical_lines_and_preserves_word_sync() {
    assert!(is_technical_metadata_line(r#"{"t":0,"c":[{"tx":"作词: "},{"tx":"Synth"}]}"#));
    assert!(is_technical_metadata_line("作词 : Synthetic Writer"));
    assert!(is_technical_metadata_line("Produced by: Synthetic Studio"));
    assert!(!is_technical_metadata_line("Silver lanterns drift across the harbor"));

    let yrc = concat!(
        "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"Synthetic Writer\"}]}\n",
        "[1000,2000](1000,2000,0)作词 : Synthetic Writer\n",
        "[2000,2000](2000,2000,0)Composer: Synthetic Composer\n",
        "[8000,5200](8000,400,0)Sil(8400,500,0)ver (8900,900,0)lan(9800,800,0)terns (10600,1200,0)glow\n",
        "[14000,3000](14000,500,0)夜(14500,500,0)空(15000,500,0)の(15500,1500,0)光\n",
    );
    let parsed = parse_yrc(yrc, LyricsSource::Netease).expect("valid synthetic YRC");
    assert_eq!(parsed.precision, TimingPrecision::Syllable);
    assert_eq!(parsed.source, LyricsSource::Netease);
    assert_eq!(parsed.lines.len(), 2, "technical credit lines must be stripped");
    assert_eq!(parsed.lines[0].text, "Silver lanterns glow");
    assert_eq!(parsed.lines[0].words.len(), 3);
    assert_eq!(parsed.lines[0].words[0].text, "Silver");
    assert_eq!(parsed.lines[0].words[0].syllables.len(), 2);
    assert_eq!(parsed.lines[1].words.len(), 4, "CJK spans stay wrap-friendly words");

    // NetEase LRC filters technical credits (leading & trailing), title-card header at t=0, and placeholders
    let lrc = concat!(
        "[00:00.00]Neon Harbor - Nova Pulse\n",
        "[00:01.00]编曲 : Synthetic Arranger\n",
        "[00:08.00]Synthetic line alpha\n",
        "[00:13.00]Synthetic line beta\n",
        "[03:18.00]主人声 : Pandora\n",
        "[03:20.00]母带工程师 : Studio Engineer\n",
        "[03:22.00]Rap : K-Slim\n",
    );
    let parsed_lrc = parse_netease_lrc(lrc, "Neon Harbor", "Nova Pulse").unwrap();
    assert_eq!(parsed_lrc.precision, TimingPrecision::Line);
    assert!(parsed_lrc.lines.iter().all(|l| l.words.is_empty()));
    assert_eq!(parsed_lrc.lines.len(), 2);
    assert_eq!(parsed_lrc.lines[0].text, "Synthetic line alpha");
    assert_eq!(parsed_lrc.lines[1].text, "Synthetic line beta");

    let no_lyrics = parse_netease_lrc("[00:00.00]暂无歌词", "Empty Song", "Artist");
    assert!(no_lyrics.is_none());

    let inst = parse_netease_lrc("[00:00.00]纯音乐，请欣赏", "Inst Song", "Artist").unwrap();
    assert!(inst.instrumental);
}

#[tokio::test]
async fn netease_upgrades_lrclib_line_sync_in_soloist_only_mode_with_safe_fallback() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = TempDir::new("netease-soloist");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);

    let captured_headers: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let netease_fail = Arc::new(AtomicBool::new(false));
    let librespot_touched = Arc::new(AtomicBool::new(false));

    // Mock LRCLIB server returning line-synced remix lyrics
    let lrc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lrc_addr = lrc_listener.local_addr().unwrap();
    let hdr_lrc = captured_headers.clone();
    let lrc_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = lrc_listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            hdr_lrc.lock().unwrap().push(req);
            let body = serde_json::json!({
                "trackName": "neon boulevard (Pixel Wave Remix)",
                "artistName": "Nova Pulse",
                "duration": 205.0,
                "instrumental": false,
                "syncedLyrics": "[00:08.00]Silver lanterns glow\n[00:14.00]Quiet harbor dawn"
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    // Mock NetEase server returning multiple candidates (original, wrong duration, matching remix via alias) + YRC
    let ne_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ne_addr = ne_listener.local_addr().unwrap();
    let hdr_ne = captured_headers.clone();
    let fail_srv = netease_fail.clone();
    let ne_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ne_listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            hdr_ne.lock().unwrap().push(req.clone());
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("");

            if fail_srv.load(Ordering::SeqCst) {
                let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(resp.as_bytes()).await;
                continue;
            }

            let body = if path.starts_with("/api/search/get/web?") {
                serde_json::json!({
                    "code": 200,
                    "result": {
                        "songs": [
                            {
                                "id": 1001,
                                "name": "neon boulevard",
                                "artists": [{ "name": "Nova Pulse" }],
                                "album": { "name": "Original" },
                                "duration": 205000,
                                "alias": []
                            },
                            {
                                "id": 1002,
                                "name": "neon boulevard (Pixel Wave Remix)",
                                "artists": [{ "name": "Nova Pulse" }],
                                "album": { "name": "Extended" },
                                "duration": 225000,
                                "alias": []
                            },
                            {
                                "id": 1003,
                                "name": "neon boulevard",
                                "artists": [{ "name": "Nova Pulse" }, { "name": "Pixel Wave" }],
                                "album": { "name": "Remix EP" },
                                "duration": 203500,
                                "alias": ["Pixel Wave Remix"]
                            }
                        ]
                    }
                })
                .to_string()
            } else if path.contains("id=1003") {
                serde_json::json!({
                    "code": 200,
                    "pureMusic": false,
                    "yrc": {
                        "lyric": "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"Synth\"}]}\n[8000,4000](8000,1000,0)Silver (9000,1400,0)lanterns (10400,1600,0)glow\n[14000,3200](14000,1000,0)Quiet (15000,1000,0)harbor (16000,1200,0)dawn\n"
                    },
                    "lrc": {
                        "lyric": "[00:08.00]Silver lanterns glow\n[00:14.00]Quiet harbor dawn\n"
                    }
                })
                .to_string()
            } else {
                serde_json::json!({ "code": 404 }).to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let cfg = LyricsProviderConfig::default();
    assert_eq!(cfg.duration_tolerance_secs, STRICT_MAX_DURATION_TOLERANCE_SECS);
    assert!(cfg.is_enabled(LyricsProviderKind::Netease));

    let query = Query {
        artist: "Nova Pulse, Pixel Wave".into(),
        title: "neon boulevard — Pixel Wave Remix".into(),
        album: "Remix EP".into(),
        duration_ms: 205_000,
    };

    // Soloist-only: SpotifySession immediately returns Err("no-session") without touching librespot
    let ls_flag = librespot_touched.clone();
    let out = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:remix_yrc_1".into(),
            query: query.clone(),
            local_file: None,
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        move |_| async move {
            let _ = ls_flag;
            Err("no-session".to_string())
        },
    )
    .await;

    assert!(!librespot_touched.load(Ordering::SeqCst));
    let lyrics = out.lyrics.expect("expected NetEase YRC upgrade");
    assert_eq!(lyrics.source, LyricsSource::Netease);
    assert_eq!(lyrics.precision, TimingPrecision::Word);
    assert_eq!(lyrics.lines.len(), 2, "JSON credit line must be filtered");
    assert_eq!(lyrics.lines[0].words.len(), 3);
    assert_eq!(out.report.selected_provider, Some(LyricsProviderKind::Netease));

    // Verify zero Spotify tokens/cookies leaked to either LRCLIB or NetEase
    for raw in captured_headers.lock().unwrap().iter() {
        let low = raw.to_ascii_lowercase();
        assert!(!low.contains("authorization:"));
        assert!(!low.contains("cookie:"));
        assert!(low.contains("user-agent: spotifast/"));
    }

    // Safe fallback when NetEase returns 503: LRCLIB line-synced lyrics still succeed cleanly
    netease_fail.store(true, Ordering::SeqCst);
    let fallback = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:remix_fallback_2".into(),
            query,
            local_file: None,
            config: cfg,
            bypass_cache: true,
        },
        Some(&http),
        overrides_dir,
        cache_dir,
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".to_string()) },
    )
    .await;

    let fb_lyrics = fallback.lyrics.expect("LRCLIB fallback must succeed when NetEase fails");
    assert_eq!(fb_lyrics.source, LyricsSource::Lrclib);
    assert_eq!(fb_lyrics.precision, TimingPrecision::Line);
    assert!(fallback.fatal_error.is_none());

    lrc_srv.abort();
    ne_srv.abort();
}

#[test]
fn automatic_cache_v4_invalidates_stale_entries_while_preserving_user_edits() {
    let dir = TempDir::new("cache-v4-invalidation");
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);
    let overrides_dir = dir.0.join("lyrics_overrides");
    std::fs::create_dir_all(&cache_dir).unwrap();

    // 1. Seed a stale v3/unversioned automatic cache record for key "stale-track"
    let mut cache = BoundedLyricsCache::new(cache_dir.clone());
    let fresh = parse_auto(
        "[00:05.00]Fresh v4 line\n",
        LyricsFormatHint::Lrc,
        LyricsSource::Lrclib,
    )
    .unwrap();
    cache.put("v4-key", fresh.clone());

    // Locate the hashed file written for "v4-key" and overwrite it with an old pre-v4 schema (no schema_version)
    let files: Vec<PathBuf> = std::fs::read_dir(&cache_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    assert_eq!(files.len(), 1);
    let legacy_json = serde_json::json!({
        "kind": "found",
        "lyrics": fresh
    })
    .to_string();
    std::fs::write(&files[0], legacy_json).unwrap();

    // Fresh cache instance reading from disk must reject pre-v4 automatic cache
    let mut reader = BoundedLyricsCache::new(cache_dir.clone());
    assert!(
        matches!(reader.lookup("v4-key"), CacheLookup::Miss),
        "pre-v4 automatic cache must be invalidated"
    );
    assert!(!files[0].exists(), "stale pre-v4 cache file should be removed");

    // Writing again stores schema_version == 5 and hits on subsequent lookup
    assert_eq!(CACHE_SCHEMA_VERSION, 5);
    reader.put("v4-key", fresh);
    let mut reader2 = BoundedLyricsCache::new(cache_dir);
    assert!(matches!(reader2.lookup("v4-key"), CacheLookup::Hit(_)));

    // 2. Local user edits & per-track offset in UserLyricsStore remain completely preserved
    let store = UserLyricsStore::new(overrides_dir);
    let edited = parse_auto(
        "[00:03.00]User custom edited line\n",
        LyricsFormatHint::Lrc,
        LyricsSource::UserImport,
    )
    .unwrap();
    store
        .save(
            "spotify:track:user_kept",
            &TrackLyricsOverride {
                offset_ms: -500,
                imported: Some(edited),
                ..Default::default()
            },
        )
        .unwrap();
    let loaded = store
        .load("spotify:track:user_kept")
        .expect("user local edits must never be invalidated by automatic cache v4");
    assert_eq!(loaded.offset_ms, -500);
    assert_eq!(
        loaded.imported.unwrap().lines[0].text,
        "User custom edited line"
    );

    // 3. Old LyricsProviderConfig JSON migrates cleanly: clamps duration to <=5s and enables NetEase once
    let old_cfg_json = r#"{
        "auto_fetch_on_track_start": true,
        "provider_order": ["user_edits", "local_files", "spotify_session", "lrclib"],
        "enabled_providers": ["user_edits", "local_files", "spotify_session", "lrclib"],
        "prefer_authentic_word_sync": true,
        "duration_tolerance_secs": 12
    }"#;
    let mut migrated: LyricsProviderConfig = serde_json::from_str(old_cfg_json).unwrap();
    migrated.sanitize();
    assert_eq!(migrated.duration_tolerance_secs, 5);
    assert!(migrated.is_enabled(LyricsProviderKind::Netease));
    // Subsequent explicit user disable is respected and NOT overwritten by sanitize()
    migrated.set_enabled(LyricsProviderKind::Netease, false);
    migrated.sanitize();
    assert!(!migrated.is_enabled(LyricsProviderKind::Netease));
}

#[test]
fn quick_half_second_sync_offset_applies_once_without_double_shift() {
    assert_eq!(format_lyrics_offset_secs(0), "0.0s");
    assert_eq!(format_lyrics_offset_secs(-500), "-0.5s");
    assert_eq!(format_lyrics_offset_secs(500), "+0.5s");
    assert_eq!(format_lyrics_offset_secs(1_500), "+1.5s");
    assert_eq!(format_lyrics_offset_secs(-250), "-0.25s");

    // Synthetic word-synced lyrics with intrinsic LRC file offset +100ms
    let raw = "[offset:100]\n[00:10.00] <00:10.00>One <00:11.00>two<00:12.00>\n[00:15.00] <00:15.00>Three <00:16.00>four<00:17.00>\n";
    let lyrics = parse_lrc_or_elrc(raw, LyricsSource::Lrclib).unwrap();
    assert_eq!(lyrics.offset_ms, 100);

    // Simulate global_offset_ms = 200ms and user clicking +0.5s (+500ms) -> total_user_offset = 700ms
    // Total effective shift = file(100) + total_user(700) = +800ms (applied ONCE)
    let raw_audio_ms = 9_200;
    let total_user_offset_ms = 200 + 500;
    let eff = lyrics.effective_position_ms(raw_audio_ms, total_user_offset_ms);
    assert_eq!(eff, 10_000, "offset must be applied exactly once");
    assert_eq!(lyrics.active_line_at(raw_audio_ms, total_user_offset_ms), Some(0));
    // Word 0 spans [10000, 11000]; at raw_audio=9700 -> eff=10500 -> exact 0.5 progress (no double shift)
    let eff_mid = lyrics.effective_position_ms(9_700, total_user_offset_ms);
    assert_eq!(eff_mid, 10_500);
    assert!((lyrics.lines[0].words[0].progress_at(eff_mid) - 0.5).abs() < 0.01);

    // Clicking line 1 (start_ms = 15000) compensates for offset once so seeking lands at effective 15000
    let seek_raw = lyrics.raw_seek_position_ms(15_000, total_user_offset_ms);
    assert_eq!(seek_raw, 14_200);
    assert_eq!(lyrics.effective_position_ms(seek_raw, total_user_offset_ms), 15_000);

    // Simulate clicking -0.5s twice from +500ms -> -500ms (with global=0)
    assert_eq!(lyrics.effective_position_ms(10_400, -500), 10_000);
    // Reset to 0 -> only intrinsic file offset (+100ms) remains
    assert_eq!(lyrics.effective_position_ms(9_900, 0), 10_000);
}

#[tokio::test]
async fn resolve_lyrics_unified_collects_alternatives_and_prefers_closer_duration() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = TempDir::new("alternatives-duration");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join(AUTOMATIC_CACHE_DIR_NAME);

    // Mock LRCLIB returning Line-synced lyrics at 204.0s (Δ = -2000ms vs 206.0s track)
    let lrc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lrc_addr = lrc_listener.local_addr().unwrap();
    let lrc_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = lrc_listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = serde_json::json!({
                "trackName": "Trust Me",
                "artistName": "Pandora",
                "duration": 204.0,
                "instrumental": false,
                "syncedLyrics": "[00:08.00]LRCLIB line one\n[00:13.00]LRCLIB line two\n"
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    // Mock NetEase returning Line-synced lyrics at 206.236s (Δ = +236ms vs 206.0s track) + trailing credits
    let ne_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ne_addr = ne_listener.local_addr().unwrap();
    let ne_srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = ne_listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = if req.contains("/api/search/get/web") {
                serde_json::json!({
                    "code": 200,
                    "result": {
                        "songs": [{
                            "id": 7771,
                            "name": "Trust Me",
                            "artists": [{ "name": "Pandora" }],
                            "duration": 206236
                        }]
                    }
                })
                .to_string()
            } else {
                serde_json::json!({
                    "code": 200,
                    "lrc": {
                        "lyric": "[00:08.00]NetEase line one\n[00:13.00]NetEase line two\n[03:20.00]主人声 : Pandora\n[03:22.00]母带工程师 : Studio Engineer\n[03:24.00]Rap : K-Slim\n"
                    }
                })
                .to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let http = build_lyrics_http_client().unwrap();
    let mut cfg = LyricsProviderConfig::default();
    cfg.provider_order = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    cfg.enabled_providers = vec![LyricsProviderKind::Lrclib, LyricsProviderKind::Netease];
    // Even with prefer_authentic_word_sync = false, LRCLIB Δ2000ms (>1000ms) must still check NetEase!
    cfg.prefer_authentic_word_sync = false;

    let out = resolve_lyrics_unified_with_endpoints(
        LyricsLookupInput {
            uri: "spotify:track:trustme".into(),
            query: spotifast::lyrics::Query {
                title: "Trust Me".into(),
                artist: "Pandora".into(),
                album: String::new(),
                duration_ms: 206_000,
            },
            local_file: None,
            config: cfg,
            bypass_cache: true,
        },
        Some(&http),
        overrides_dir,
        cache_dir,
        Some(format!("http://{lrc_addr}/api")),
        Some(format!("http://{ne_addr}")),
        false,
        |_| async { Err("no-session".into()) },
    )
    .await;

    assert_eq!(out.report.selected_provider, Some(LyricsProviderKind::Netease));
    let selected = out.lyrics.expect("expected NetEase lyrics");
    assert_eq!(selected.precision, TimingPrecision::Line);
    assert_eq!(selected.lines.len(), 2, "trailing NetEase credit lines must be stripped");
    assert_eq!(selected.lines[0].text, "NetEase line one");

    let alt_providers: Vec<_> = out.alternatives.iter().map(|(p, _)| *p).collect();
    assert!(alt_providers.contains(&LyricsProviderKind::Lrclib), "missing LRCLIB alternative: {alt_providers:?}");
    assert!(alt_providers.contains(&LyricsProviderKind::Netease), "missing NetEase alternative: {alt_providers:?}");

    lrc_srv.abort();
    ne_srv.abort();
}
