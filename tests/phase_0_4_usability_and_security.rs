//! Comprehensive Phase 0.4 automated integration & security tests covering:
//! 1. Unified automatic multi-provider lyrics engine (priority, duration matching,
//!    authentic word/syllable upgrade without fabrication, instrumental detection,
//!    local folder lookup, negative-result cache vs transient outage, zero Spotify
//!    OAuth token leakage to third-party servers, non-destructive user edits).
//! 2. Native lyrics synchronization editor (line/word editing, tap-to-sync,
//!    undo/redo, revert to provider original, TTML/ELRC/LRC/Plain export roundtrip).
//! 3. Native Theme Manager (Original, Liquid Glass Dark/OLED/Light, curated schemes,
//!    Spicetify color.ini & Spotifast JSON export/import roundtrip).
//! 4. Native Marketplace security & lifecycle (Spicetify manifest.json single/array,
//!    SHA-256 verification, path-traversal & zip-slip blocking, zip-bomb size cap,
//!    SSRF URL guards, explicit approval gate, version pinning, atomic rollback,
//!    Safe Mode gating, and live QuickJS execution of an approved installed package).

use std::io::Write;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use spotifast::experimental_prefs::{LiquidGlassPrefs, LiquidGlassVariant};
use spotifast::lyrics::Query;
use spotifast::lyrics_engine::{
    BoundedLyricsCache, CacheLookup, DuetSide, LyricsEditorSession, LyricsExportFormat,
    LyricsFormatHint, LyricsLookupInput, LyricsProviderConfig, LyricsProviderKind, LyricsSource,
    TimingPrecision, TrackLyricsOverride, UserLyricsStore, VocalRole, build_lyrics_http_client,
    export_lyrics, parse_auto, parse_spotify_rich_lyrics, resolve_lyrics_unified,
};
use spotifast::theme::Palette;
use spotifast::theme_import::{
    builtin_custom_schemes, export_spicetify_color_ini, export_spotifast_theme_json,
    import_spotifast_theme_json, parse_spicetify_color_ini,
};
use spotifast::ui::liquid_glass;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "spotifast-p04-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn unified_lyrics_providers_priority_upgrade_negative_cache_and_zero_token_leak() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = TempDir::new("lyrics-providers");
    let overrides_dir = dir.0.join("overrides");
    let cache_dir = dir.0.join("rich_cache");
    let local_lyrics_dir = dir.0.join("local_lyrics");
    std::fs::create_dir_all(&local_lyrics_dir).unwrap();

    // Spin up a controlled local HTTP mock LRCLIB server capturing every raw request.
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
            cap_clone.lock().unwrap().push(req_text.clone());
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
                "instrumental" => (
                    "HTTP/1.1 200 OK",
                    serde_json::json!({
                        "trackName": "Overture",
                        "artistName": "Echoes",
                        "duration": 180.0,
                        "instrumental": true,
                        "syncedLyrics": null,
                        "plainLyrics": null
                    })
                    .to_string(),
                ),
                "wrong_duration" => {
                    if req_text.contains("/api/get?") {
                        ("HTTP/1.1 404 Not Found", "{}".to_string())
                    } else {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!([
                                {
                                    "trackName": "Drift Track",
                                    "artistName": "Echoes",
                                    "duration": 420.0,
                                    "instrumental": false,
                                    "syncedLyrics": "[00:01.00] Wrong remix duration"
                                }
                            ])
                            .to_string(),
                        )
                    }
                }
                "not_found" => ("HTTP/1.1 404 Not Found", "{}".to_string()),
                "outage_503" => ("HTTP/1.1 503 Service Unavailable", "{}".to_string()),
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

    // 1. Spotify returns LINE_SYNCED while LRCLIB returns authentic Enhanced LRC (Word sync).
    // With prefer_authentic_word_sync = true, resolver upgrades to authentic Word sync!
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

    // Security invariant: third-party lyrics request must NEVER carry Authorization or Cookie headers!
    {
        let reqs = captured_requests.lock().unwrap();
        assert!(!reqs.is_empty());
        for raw in reqs.iter() {
            let lower = raw.to_ascii_lowercase();
            assert!(
                !lower.contains("authorization:"),
                "Authorization header leaked to lyrics provider!"
            );
            assert!(
                !lower.contains("cookie:"),
                "Cookie header leaked to lyrics provider!"
            );
            assert!(
                lower.contains("user-agent: spotifast/"),
                "Expected descriptive Spotifast User-Agent header, got:\n{raw}"
            );
        }
    }

    // 2. When Spotify has LINE_SYNCED and LRCLIB returns 404, fall back to Spotify LINE_SYNCED
    // WITHOUT fabricating word timestamps!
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
            config: cfg.clone(),
            bypass_cache: false,
        },
        Some(&http),
        overrides_dir.clone(),
        cache_dir.clone(),
        Some(api_base.clone()),
        true,
        move |_| {
            let v = spotify_only_json.clone();
            async move { Ok(Some(v)) }
        },
    )
    .await;
    let doc2 = out2.lyrics.expect("expected line-synced fallback");
    assert_eq!(doc2.precision, TimingPrecision::Line);
    assert!(!doc2.has_word_sync());
    assert!(doc2.lines[0].words.is_empty(), "must never fabricate word timestamps");

    // 3. Spotify SYLLABLE_SYNCED payload parses authentic syllables cleanly.
    let spotify_syl = parse_spotify_rich_lyrics(&serde_json::json!({
        "lyrics": {
            "syncType": "SYLLABLE_SYNCED",
            "lines": [{
                "startTimeMs": "1000",
                "endTimeMs": "3000",
                "words": "Hello world",
                "syllables": [
                    { "startTimeMs": "1000", "endTimeMs": "1800", "numChars": 6 },
                    { "startTimeMs": "1800", "endTimeMs": "3000", "numChars": 5 }
                ]
            }]
        }
    }))
    .unwrap();
    assert_eq!(spotify_syl.precision, TimingPrecision::Syllable);
    assert_eq!(spotify_syl.lines[0].words.len(), 2);
    assert_eq!(spotify_syl.lines[0].words[0].text, "Hello");
    assert_eq!(spotify_syl.lines[0].words[1].text, "world");

    // 4. Instrumental track detection
    *mode.lock().unwrap() = "instrumental";
    let out_inst = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: "spotify:track:inst3".into(),
            query: Query {
                artist: "Echoes".into(),
                title: "Overture".into(),
                album: String::new(),
                duration_ms: 180_000,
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
        |_| async { Ok(None) },
    )
    .await;
    let inst_doc = out_inst.lyrics.expect("expected instrumental result");
    assert!(inst_doc.instrumental);
    assert!(inst_doc.lines.is_empty());

    // 5. Duration drift rejection
    *mode.lock().unwrap() = "wrong_duration";
    let out_drift = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: "spotify:track:drift4".into(),
            query: Query {
                artist: "Echoes".into(),
                title: "Drift Track".into(),
                album: String::new(),
                duration_ms: 180_000,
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
        |_| async { Ok(None) },
    )
    .await;
    assert!(out_drift.lyrics.is_none(), "wildly mismatched duration must be rejected");

    // 6. Negative-result caching (clean 404 cached; transient 503 NEVER negatively cached!)
    *mode.lock().unwrap() = "not_found";
    let miss_uri = "spotify:track:negcache5";
    let _ = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: miss_uri.into(),
            query: Query {
                artist: "Nobody".into(),
                title: "Missing Song".into(),
                album: String::new(),
                duration_ms: 150_000,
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
        |_| async { Ok(None) },
    )
    .await;
    let hits_after_first_miss = hit_counter.load(Ordering::SeqCst);
    let out_cached_miss = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: miss_uri.into(),
            query: Query {
                artist: "Nobody".into(),
                title: "Missing Song".into(),
                album: String::new(),
                duration_ms: 150_000,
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
        |_| async { Ok(None) },
    )
    .await;
    assert!(out_cached_miss.lyrics.is_none());
    assert!(out_cached_miss.report.from_cache);
    assert_eq!(
        hit_counter.load(Ordering::SeqCst),
        hits_after_first_miss,
        "negative cache hit must avoid redundant HTTP requests"
    );

    // Transient 503 must NOT write a negative cache entry
    *mode.lock().unwrap() = "outage_503";
    let outage_uri = "spotify:track:outage6";
    let _ = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: outage_uri.into(),
            query: Query {
                artist: "Echoes".into(),
                title: "Outage Song".into(),
                album: String::new(),
                duration_ms: 150_000,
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
        |_| async { Err("temporary spotify timeout".into()) },
    )
    .await;
    let mut cache_check = BoundedLyricsCache::new(cache_dir.clone());
    assert!(
        matches!(cache_check.lookup(outage_uri), CacheLookup::Miss),
        "transient outage must NEVER poison negative cache"
    );

    // 7. Local lyrics folder resolution + non-destructive user edit layering
    let local_ttml = local_lyrics_dir.join("Echoes - Local Song.ttml");
    std::fs::write(
        &local_ttml,
        r#"<tt><body><div><p begin="00:01.000" end="00:04.000"><span begin="00:01.000" end="00:02.500">Local</span> <span begin="00:02.500" end="00:04.000">song</span></p></div></body></tt>"#,
    )
    .unwrap();
    cfg.local_lyrics_dir = Some(local_lyrics_dir.clone());
    let out_local = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: "spotify:track:local7".into(),
            query: Query {
                artist: "Echoes".into(),
                title: "Local Song".into(),
                album: String::new(),
                duration_ms: 120_000,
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
        |_| async { Ok(None) },
    )
    .await;
    let local_doc = out_local.lyrics.expect("expected local folder lyrics");
    assert_eq!(local_doc.precision, TimingPrecision::Word);
    assert_eq!(out_local.report.selected_provider, Some(LyricsProviderKind::LocalFiles));

    // Save a user edit for starlight1 and confirm provider_original is preserved non-destructively!
    let mut edited = doc1.clone();
    edited.lines[0].text = "User edited starlight line".into();
    edited.source = LyricsSource::UserImport;
    UserLyricsStore::new(overrides_dir.clone())
        .save(
            "spotify:track:starlight1",
            &TrackLyricsOverride {
                offset_ms: 0,
                imported: Some(edited),
            },
        )
        .unwrap();
    let out_user = resolve_lyrics_unified(
        LyricsLookupInput {
            uri: "spotify:track:starlight1".into(),
            query: Query {
                artist: "Echoes".into(),
                title: "Starlight".into(),
                album: "Horizon".into(),
                duration_ms: 200_000,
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
        |_| async { Ok(None) },
    )
    .await;
    assert_eq!(
        out_user.lyrics.as_ref().unwrap().lines[0].text,
        "User edited starlight line"
    );
    assert_eq!(
        out_user.provider_original.as_ref().unwrap().lines[0].text,
        "Night sky glows"
    );

    server.abort();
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
        Some(original.clone()),
    );

    // Line timing edit + undo/redo
    session.edit_line_timing(0, Some(4_500), Some(8_500));
    assert_eq!(session.working.lines[0].start_ms, Some(4_500));
    assert!(session.can_undo());
    assert!(session.undo());
    assert_eq!(session.working.lines[0].start_ms, Some(5_000));
    assert!(session.can_redo());
    assert!(session.redo());
    assert_eq!(session.working.lines[0].start_ms, Some(4_500));

    // Line tap-to-sync stamps and auto-advances
    session.selected_line = 0;
    session.tap_sync_word_mode = false;
    session.tap_stamp_at(3_200);
    assert_eq!(session.working.lines[0].start_ms, Some(3_200));
    assert_eq!(session.selected_line, 1);
    session.tap_stamp_at(7_800);
    assert_eq!(session.working.lines[1].start_ms, Some(7_800));
    assert_eq!(session.working.lines[0].end_ms, Some(7_800));

    // Word editing & word tap-to-sync
    session.selected_line = 0;
    session.prepare_line_for_word_editing(0);
    assert_eq!(session.working.lines[0].words.len(), 3);
    session.tap_sync_word_mode = true;
    session.selected_word = Some(0);
    session.tap_stamp_at(3_200);
    session.tap_stamp_at(3_900);
    session.tap_stamp_at(4_700);
    assert_eq!(session.working.precision, TimingPrecision::Word);
    assert_eq!(session.working.lines[0].words[0].start_ms, 3_200);
    assert_eq!(session.working.lines[0].words[1].start_ms, 3_900);
    assert_eq!(session.working.lines[0].words[2].start_ms, 4_700);

    // Vocal role & duet side toggles + global shift
    session.toggle_vocal_role(1);
    session.toggle_duet_side(1);
    assert_eq!(session.working.lines[1].role, VocalRole::Background);
    assert_eq!(session.working.lines[1].duet, DuetSide::Right);
    session.shift_all_timestamps(250);
    assert_eq!(session.working.lines[0].start_ms, Some(3_450));

    // Multi-format export roundtrips (TTML, Enhanced LRC, LRC, Plain)
    let ttml = export_lyrics(&session.working, LyricsExportFormat::Ttml, "Test Track", "Test Artist");
    let parsed_ttml = parse_auto(&ttml, LyricsFormatHint::Ttml, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_ttml.precision, TimingPrecision::Word);
    assert_eq!(parsed_ttml.lines[0].words.len(), 3);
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
    assert_eq!(parsed_elrc.lines[0].words.len(), 3);

    let lrc = export_lyrics(&session.working, LyricsExportFormat::Lrc, "Test Track", "Test Artist");
    let parsed_lrc = parse_auto(&lrc, LyricsFormatHint::Lrc, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_lrc.precision, TimingPrecision::Line);
    assert!(parsed_lrc.lines[0].words.is_empty());

    let plain = export_lyrics(&session.working, LyricsExportFormat::Plain, "Test Track", "Test Artist");
    let parsed_plain =
        parse_auto(&plain, LyricsFormatHint::Plain, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_plain.precision, TimingPrecision::Plain);
    assert_eq!(parsed_plain.lines.len(), 2);

    // Non-destructive revert restores untouched provider original
    assert!(session.revert_to_provider_original());
    assert_eq!(session.working.lines[0].start_ms, Some(5_000));
    assert_eq!(session.working.precision, TimingPrecision::Line);
}

#[test]
fn theme_manager_presets_oled_schemes_and_ini_json_roundtrip() {
    // 1. Liquid Glass OLED produces true-black canvas distinct from Dark & Light
    let mut lg = LiquidGlassPrefs {
        enabled: true,
        variant: LiquidGlassVariant::Oled,
        transparency: 0.78,
        corner_radius: 18.0,
        blur_strength: 0.70,
        ..Default::default()
    };
    let oled_palette = liquid_glass::effective_palette_from_base(&lg, Palette::dark());
    assert!(oled_palette.dark);
    assert_eq!(
        (oled_palette.window.r(), oled_palette.window.g(), oled_palette.window.b()),
        (0, 0, 0),
        "OLED Liquid Glass window must have true-black RGB (0, 0, 0)"
    );
    assert!(oled_palette.window.a() < 255, "Liquid Glass window should preserve glass alpha");

    lg.variant = LiquidGlassVariant::Light;
    let light_palette = liquid_glass::effective_palette_from_base(&lg, Palette::dark());
    assert!(!light_palette.dark);

    // 2. Built-in clean-room custom schemes exist and cover dark/oled/light
    let schemes = builtin_custom_schemes();
    assert!(schemes.len() >= 4);
    assert!(schemes.iter().any(|s| s.name == "Midnight Emerald"));
    assert!(schemes.iter().any(|s| s.variant == LiquidGlassVariant::Oled));
    assert!(schemes.iter().any(|s| s.variant == LiquidGlassVariant::Light));

    // 3. Spicetify color.ini export -> import roundtrip
    let emerald = &schemes[0];
    let ini = export_spicetify_color_ini(&emerald.name, &emerald.palette, &lg);
    let reimported = parse_spicetify_color_ini(&ini, "Exported", None).unwrap();
    assert_eq!(reimported.palette.accent, emerald.palette.accent);
    assert_eq!(reimported.palette.window, emerald.palette.window);

    // 4. Spotifast JSON export -> import roundtrip
    lg.variant = LiquidGlassVariant::Oled;
    let json = export_spotifast_theme_json("My OLED Custom", &oled_palette, &lg).unwrap();
    let parsed = import_spotifast_theme_json(&json).unwrap();
    assert_eq!(parsed.name, "My OLED Custom");
    assert_eq!(parsed.variant, LiquidGlassVariant::Oled);
    assert_eq!(parsed.palette.window, oled_palette.window);
    assert!((parsed.corner_radius - 18.0).abs() < 0.01);
}

#[cfg(feature = "extensions")]
#[test]
fn marketplace_security_manifest_integrity_zip_slip_pinning_and_rollback() {
    use spotifast::extensions::marketplace::{
        MAX_ZIP_ENTRIES, MAX_ZIP_UNCOMPRESSED_BYTES, MarketplaceCompat, PackageSource,
        builtin_marketplace_catalog, commit_approved_extension, compute_sha256_hex,
        parse_spicetify_manifest, rollback_installed_package, safe_extract_zip_entries,
        sanitize_relpath, set_package_pinned, stage_extension_for_approval, uninstall_package,
        validate_marketplace_https_url, verify_sha256, MarketplaceState,
    };

    // 1. Catalog transparently distinguishes all key compatibility classes
    let catalog = builtin_marketplace_catalog();
    assert!(catalog.iter().any(|e| e.compat == MarketplaceCompat::FullySupported));
    assert!(catalog.iter().any(|e| e.compat == MarketplaceCompat::PartiallySupported));
    assert!(catalog.iter().any(|e| e.compat == MarketplaceCompat::NativeEquivalent));
    assert!(catalog.iter().any(|e| e.compat == MarketplaceCompat::Unsupported));

    // 2. Spicetify manifest.json parsing (both single object & array) marks imports Untested
    let single_manifest = r#"{
        "name": "Demo Script",
        "description": "Custom community extension",
        "main": "dist/demo.js",
        "branch": "main",
        "authors": [{ "name": "Alice", "url": "https://github.com/alice" }],
        "tags": ["utility"]
    }"#;
    let parsed_single = parse_spicetify_manifest(
        single_manifest,
        Some("alice"),
        Some("demo-ext"),
        Some("main"),
    )
    .unwrap();
    assert_eq!(parsed_single.len(), 1);
    assert_eq!(parsed_single[0].compat, MarketplaceCompat::Untested);
    assert_eq!(parsed_single[0].author, "Alice");

    let array_manifest = r#"[
        { "name": "Ext A", "main": "a.js" },
        { "name": "Theme B", "schemes": "color.ini" }
    ]"#;
    let parsed_array =
        parse_spicetify_manifest(array_manifest, Some("org"), Some("repo"), Some("main")).unwrap();
    assert_eq!(parsed_array.len(), 2);

    // 3. Path traversal rejection in manifest.json and sanitize_relpath
    for bad in [
        "../evil.js",
        "sub/../../escape.js",
        "/etc/passwd",
        "\\Windows\\System32\\cmd.exe",
        "C:\\evil.js",
        "dir/file\0.js",
    ] {
        assert!(
            sanitize_relpath(bad).is_err(),
            "sanitize_relpath must reject '{bad}'"
        );
    }
    let bad_manifest = r#"{ "name": "Evil", "main": "../../outside.js" }"#;
    assert!(
        parse_spicetify_manifest(bad_manifest, Some("org"), Some("repo"), Some("main")).is_err()
    );

    // 4. Zip-Slip and Zip-Bomb protection in safe_extract_zip_entries
    let zip_slip_bytes = {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("../escape.js", opts).unwrap();
            zw.write_all(b"console.log('pwned');").unwrap();
            zw.finish().unwrap();
        }
        cursor.into_inner()
    };
    let err = safe_extract_zip_entries(&zip_slip_bytes, MAX_ZIP_UNCOMPRESSED_BYTES, MAX_ZIP_ENTRIES)
        .unwrap_err();
    assert!(err.contains("security:path-traversal"), "got: {err}");

    let zip_bomb_bytes = {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("bomb.js", opts).unwrap();
            // 5 MiB of ASCII spaces compresses to ~5 KiB, exceeding 4 MiB cap
            zw.write_all(&vec![b' '; 5 * 1024 * 1024]).unwrap();
            zw.finish().unwrap();
        }
        cursor.into_inner()
    };
    let bomb_err =
        safe_extract_zip_entries(&zip_bomb_bytes, MAX_ZIP_UNCOMPRESSED_BYTES, MAX_ZIP_ENTRIES)
            .unwrap_err();
    assert!(bomb_err.contains("security:zip-bomb"), "got: {bomb_err}");

    // 5. HTTPS-only & SSRF download URL guards
    assert!(validate_marketplace_https_url("https://raw.githubusercontent.com/a/b/main/x.js").is_ok());
    for bad_url in [
        "http://raw.githubusercontent.com/a/b/main/x.js",
        "file:///C:/Windows/win.ini",
        "https://127.0.0.1/x.js",
        "https://localhost/x.js",
        "https://[::1]/x.js",
        "https://169.254.169.254/latest/meta-data",
        "https://user:pass@raw.githubusercontent.com/a/b/main/x.js",
        "https://raw.githubusercontent.com:8443/a/b/main/x.js",
    ] {
        assert!(
            validate_marketplace_https_url(bad_url).is_err(),
            "URL must be blocked: {bad_url}"
        );
    }

    // 6. SHA-256 verification catches tampering immediately
    let payload = b"console.log('clean');";
    let good_hash = compute_sha256_hex(payload);
    assert_eq!(verify_sha256(payload, &good_hash).unwrap(), good_hash);
    let mismatch = verify_sha256(b"console.log('tampered');", &good_hash).unwrap_err();
    assert!(mismatch.contains("security:integrity-mismatch"));

    // 7. Full Explicit Approval -> Install -> Pin Blocks Update -> Unpin -> Update -> Rollback -> Uninstall
    let dir = TempDir::new("marketplace-lifecycle");
    let ext_dir = dir.0.join("extensions");
    let state_dir = dir.0.join("state");
    let mut state = MarketplaceState::default();

    let starter = catalog
        .iter()
        .find(|e| e.id == "spotifast-now-playing-toast")
        .unwrap()
        .clone();
    let (file_name, v1_src, v2_ver, v2_src) = match &starter.source {
        PackageSource::BuiltinExtension {
            file_name,
            source,
            update_version,
            update_source,
        } => (
            file_name.clone(),
            source.clone(),
            update_version.clone().unwrap(),
            update_source.clone().unwrap(),
        ),
        _ => panic!("expected builtin starter extension"),
    };

    // Stage v1.0.0 for approval: extensions_dir must NOT be created or written yet!
    let v1_bytes = v1_src.as_bytes().to_vec();
    let v1_hash = compute_sha256_hex(&v1_bytes);
    let staged_v1 = stage_extension_for_approval(
        &starter,
        &file_name,
        &starter.version,
        v1_bytes.clone(),
        Some(&v1_hash),
        false,
        "test-catalog",
    )
    .unwrap();
    assert!(!ext_dir.exists(), "staging must NEVER write JS to disk before approval");
    assert!(staged_v1.detected_apis.iter().any(|a| a == "Spicetify.Player"));

    // Explicit user approval commits v1.0.0 to disk
    let installed_v1 =
        commit_approved_extension(staged_v1, &ext_dir, &state_dir, &mut state).unwrap();
    assert_eq!(installed_v1.version, "1.0.0");
    assert_eq!(std::fs::read(ext_dir.join(&file_name)).unwrap(), v1_bytes);

    // Pin version: unauthorized/accidental update MUST be blocked!
    set_package_pinned(&starter.id, true, &state_dir, &mut state).unwrap();
    let v2_bytes = v2_src.as_bytes().to_vec();
    let v2_hash = compute_sha256_hex(&v2_bytes);
    let staged_v2_blocked = stage_extension_for_approval(
        &starter,
        &file_name,
        &v2_ver,
        v2_bytes.clone(),
        Some(&v2_hash),
        true,
        "test-catalog",
    )
    .unwrap();
    let pin_err =
        commit_approved_extension(staged_v2_blocked, &ext_dir, &state_dir, &mut state).unwrap_err();
    assert!(pin_err.contains("version-pinned"), "got: {pin_err}");

    // Unpin -> approve update to v1.1.0 -> creates verified v1.0.0 backup
    set_package_pinned(&starter.id, false, &state_dir, &mut state).unwrap();
    let staged_v2 = stage_extension_for_approval(
        &starter,
        &file_name,
        &v2_ver,
        v2_bytes.clone(),
        Some(&v2_hash),
        true,
        "test-catalog",
    )
    .unwrap();
    let installed_v2 =
        commit_approved_extension(staged_v2, &ext_dir, &state_dir, &mut state).unwrap();
    assert_eq!(installed_v2.version, "1.1.0");
    assert_eq!(installed_v2.backups.len(), 1);
    assert_eq!(std::fs::read(ext_dir.join(&file_name)).unwrap(), v2_bytes);

    // Rollback restores exact SHA-256-verified v1.0.0 bytes!
    let rolled =
        rollback_installed_package(&starter.id, &ext_dir, &state_dir, &mut state).unwrap();
    assert_eq!(rolled.version, "1.0.0");
    assert_eq!(rolled.sha256, v1_hash);
    assert_eq!(std::fs::read(ext_dir.join(&file_name)).unwrap(), v1_bytes);

    // Reload persisted state from disk and verify uninstall removes file + record
    let mut reloaded = MarketplaceState::load(&state_dir);
    assert!(reloaded.installed.contains_key(&starter.id));
    uninstall_package(&starter.id, &ext_dir, &state_dir, &mut reloaded).unwrap();
    assert!(!ext_dir.join(&file_name).exists());
    assert!(!reloaded.installed.contains_key(&starter.id));
}

#[cfg(feature = "extensions")]
#[test]
fn marketplace_approved_extension_executes_in_quickjs_and_respects_safe_mode() {
    use spotifast::extensions::marketplace::{
        MarketplaceState, PackageSource, builtin_marketplace_catalog, commit_approved_extension,
        compute_sha256_hex, stage_extension_for_approval,
    };
    use spotifast::extensions::{
        ArtistSnapshot, ExtensionCommand, ExtensionConfig, ExtensionHostEvent, ExtensionManager,
        PlayerSnapshot, TrackSnapshot,
    };

    let dir = TempDir::new("marketplace-quickjs");
    let ext_dir = dir.0.join("extensions");
    let state_dir = dir.0.join("state");
    let mut state = MarketplaceState::default();

    let starter = builtin_marketplace_catalog()
        .into_iter()
        .find(|e| e.id == "spotifast-now-playing-toast")
        .unwrap();
    let (file_name, src) = match &starter.source {
        PackageSource::BuiltinExtension {
            file_name, source, ..
        } => (file_name.clone(), source.clone()),
        _ => panic!("expected builtin starter"),
    };
    let bytes = src.as_bytes().to_vec();
    let hash = compute_sha256_hex(&bytes);
    let staged = stage_extension_for_approval(
        &starter,
        &file_name,
        &starter.version,
        bytes,
        Some(&hash),
        false,
        "catalog",
    )
    .unwrap();
    commit_approved_extension(staged, &ext_dir, &state_dir, &mut state).unwrap();

    // 1. Safe Mode prevents execution even though extension is installed on disk!
    let mut safe_cfg = ExtensionConfig {
        extensions_dir: ext_dir.clone(),
        registry_config_path: dir.0.join("extensions_safe.json"),
        storage_path: dir.0.join("storage_safe.json"),
        locale: "en".into(),
        limits: Default::default(),
        network_policy: Default::default(),
        safe_mode_override: true,
        cosmos_transport: None,
    };
    let safe_mgr = ExtensionManager::start(safe_cfg.clone(), None);
    assert!(safe_mgr.flush(Duration::from_secs(3)));
    let safe_snap = safe_mgr.snapshot();
    assert!(safe_snap.safe_mode);
    assert!(safe_snap.menu_items.is_empty(), "Safe Mode must not execute installed JS");
    drop(safe_mgr);

    // 2. Normal mode runs the approved Marketplace extension cleanly inside QuickJS!
    safe_cfg.safe_mode_override = false;
    safe_cfg.registry_config_path = dir.0.join("extensions_live.json");
    safe_cfg.storage_path = dir.0.join("storage_live.json");
    let mgr = ExtensionManager::start(safe_cfg, None);
    assert!(mgr.flush(Duration::from_secs(3)));
    let snap = mgr.snapshot();
    assert!(
        snap.menu_items.iter().any(|m| m.name.contains("Now Playing Toast")),
        "expected Menu.Item registered by installed Marketplace extension"
    );

    // Emit track change and verify ShowNotification fires from QuickJS!
    mgr.send(ExtensionCommand::SyncPlayerState(PlayerSnapshot {
        track: Some(TrackSnapshot {
            kind: "track".into(),
            uri: "spotify:track:mkt1".into(),
            name: "Rosewood".into(),
            artists: vec![ArtistSnapshot {
                name: "Bonobo".into(),
                uri: "spotify:artist:bonobo".into(),
            }],
            duration_ms: 210_000,
            ..Default::default()
        }),
        ..Default::default()
    }));
    assert!(mgr.flush(Duration::from_secs(3)));
    let events = mgr.drain_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            ExtensionHostEvent::ShowNotification { message, .. }
            if message.contains("Rosewood") && message.contains("Bonobo")
        )),
        "expected songchange notification from installed Marketplace extension, got: {events:?}"
    );
}
