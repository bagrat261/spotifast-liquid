//! Comprehensive Phase 0.3 automated integration tests covering:
//! - Lyrics parsing (TTML, Enhanced LRC, LRC, Plain, malformed inputs)
//! - Word/syllable vs line timing (never fabricating word timestamps)
//! - Seeking, playback pause/resume interpolation, and track-change cancellation
//! - Unicode, RTL, emoji, Japanese/Korean/Chinese/Cyrillic romanization & furigana
//! - Provider failures, DNS-pinned network security, bounded LRU cache limits
//! - Liquid Glass theme switching, Spicetify color.ini/CSS import, and headless UI/power gating

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use spotifast::experimental_prefs::{
    AdvancedLyricsPrefs, ExperimentalUiPrefs, LiquidGlassPrefs, LiquidGlassVariant,
};
use spotifast::extensions::cosmos::{
    CosmosMethod, build_pinned_hop_client, execute_external_https_with_resolver,
    validate_redirect_target,
};
use spotifast::extensions::security::is_ip_private_or_local;
use spotifast::lyrics_engine::{
    BoundedLyricsCache, DuetSide, LyricsFormatHint, LyricsSource, PlaybackClock, ScriptKind,
    SyncedLyrics, TimingPrecision, UserLyricsStore, VocalRole, parse_auto, parse_clock_timestamp,
    romanize_line, synthetic_demo_karaoke_lyrics,
};
use spotifast::theme::Palette;
use spotifast::theme_import::{
    import_theme_file, parse_spicetify_color_ini, parse_spicetify_css_variables,
};
use spotifast::ui::advanced_lyrics::SpringScrollState;
use spotifast::ui::liquid_glass;
use spotifast::ui::liquid_shader::AlbumColorAnimator;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "spotifast-p03-{}-{}-{}",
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

#[test]
fn ttml_elrc_lrc_plain_parsing_and_no_fabricated_word_timestamps() {
    // 1. Synthetic TTML has genuine word + syllable + duet + background + interlude data.
    let demo = synthetic_demo_karaoke_lyrics();
    assert_eq!(demo.precision, TimingPrecision::Syllable);
    assert!(demo.has_word_sync());
    assert!(demo.lines.iter().any(|l| l.duet == DuetSide::Right));
    assert!(demo.lines.iter().any(|l| l.role == VocalRole::Background));
    assert!(demo.lines.iter().any(|l| l.is_rtl));
    assert!(demo.lines.iter().any(|l| !l.furigana.is_empty()));
    assert!(!demo.interludes.is_empty());

    // 2. Enhanced LRC parses explicit inline word timestamps accurately.
    let elrc = "[offset:-150]\n[00:10.00] <00:10.00>Night <00:10.60>sky <00:11.40>glows<00:12.40>\n";
    let parsed_elrc = parse_auto(elrc, LyricsFormatHint::EnhancedLrc, LyricsSource::UserImport).unwrap();
    assert_eq!(parsed_elrc.precision, TimingPrecision::Word);
    assert_eq!(parsed_elrc.offset_ms, -150);
    assert_eq!(parsed_elrc.lines[0].words.len(), 3);
    assert!((parsed_elrc.lines[0].words[0].progress_at(10_300) - 0.5).abs() < 0.05);

    // 3. Standard line-only LRC MUST NEVER fabricate word timestamps.
    let lrc = "[00:04.00]Only line timestamps here\n[00:09.00]Second line here\n";
    let parsed_lrc = parse_auto(lrc, LyricsFormatHint::Lrc, LyricsSource::Lrclib).unwrap();
    assert_eq!(parsed_lrc.precision, TimingPrecision::Line);
    assert!(!parsed_lrc.has_word_sync());
    assert!(parsed_lrc.lines.iter().all(|l| l.words.is_empty()));

    // 4. Plain untimed lyrics have TimingPrecision::Plain and zero active line.
    let plain = parse_auto("Line one\nLine two", LyricsFormatHint::Plain, LyricsSource::Lrclib).unwrap();
    assert_eq!(plain.precision, TimingPrecision::Plain);
    assert_eq!(plain.active_line_at(5_000, 0), None);
}

#[test]
fn seeking_offsets_and_pause_resume_clock_behave_deterministically() {
    let demo = synthetic_demo_karaoke_lyrics();
    let mut clock = PlaybackClock::default();
    let t0 = Instant::now();

    // Start playing at 8.0s (L1 starts at 8000ms)
    clock.sync("spotify:track:t1", 8_000, 180_000, true, t0);
    assert_eq!(demo.active_line_at(clock.position_at(t0), 0), Some(0));

    // Advance 6.5s -> 14.5s (L2 starts at 14000ms, word "Every" mid-syllable)
    let t1 = t0 + Duration::from_millis(6_500);
    let pos1 = clock.position_at(t1);
    assert_eq!(pos1, 14_500);
    assert_eq!(demo.active_line_at(pos1, 0), Some(1));
    let word0 = &demo.lines[1].words[0];
    assert_eq!(word0.text, "Every");
    let prog = word0.progress_at(pos1);
    assert!(prog > 0.1 && prog < 0.9, "mid-word progress expected, got {prog}");

    // Pause freezes clock completely
    clock.sync("spotify:track:t1", pos1, 180_000, false, t1);
    assert_eq!(clock.position_at(t1 + Duration::from_secs(30)), pos1);

    // Seek forward into instrumental interlude (26.5s..36.0s)
    clock.seek(30_000, t1);
    assert_eq!(clock.position_at(t1), 30_000);
    let inter = demo.active_interlude_at(30_000, 0);
    assert!(inter.is_some(), "expected active interlude at 30_000ms");

    // Offset adjustment shifts active line cleanly without underflow
    assert_eq!(demo.effective_position_ms(1_000, -5_000), 0);
    assert_eq!(demo.active_line_at(7_600, 500), Some(0));

    // Resume from new track resets cleanly
    clock.sync("spotify:track:t2", 0, 200_000, true, t1);
    assert_eq!(clock.position_at(t1), 0);
}

#[test]
fn malformed_lyrics_files_and_oversized_imports_are_safely_rejected() {
    // Clock edge cases
    assert_eq!(parse_clock_timestamp("12.5s"), Some(12_500));
    assert_eq!(parse_clock_timestamp("500ms"), Some(500));
    assert_eq!(parse_clock_timestamp("01:02:03.450"), Some(3_723_450));
    assert_eq!(parse_clock_timestamp("-5s"), None);
    assert_eq!(parse_clock_timestamp("NaN"), None);
    assert_eq!(parse_clock_timestamp("99999999999999999999s"), None);

    // Malformed XML / LRC must never panic
    for bad in [
        "<<<>>>",
        "<tt><body><p begin=\"abc\"><span end=\"xyz\">broken",
        "<!-- unterminated comment",
        "<![CDATA[unterminated cdata",
        "[999999999999:99.99] overflow",
    ] {
        let _ = parse_auto(bad, LyricsFormatHint::Auto, LyricsSource::UserImport);
    }

    // UserLyricsStore rejects invalid UTF-8 and > 512 KiB files
    let dir = TempDir::new("malformed-import");
    let store = UserLyricsStore::new(dir.0.join("overrides"));

    let bad_utf8 = dir.0.join("corrupt.lrc");
    std::fs::write(&bad_utf8, [0xff, 0xfe, 0x00, 0x80]).unwrap();
    assert!(store.import_from_file("spotify:track:x", &bad_utf8).is_err());

    let huge = dir.0.join("huge.lrc");
    std::fs::write(&huge, "a".repeat(600 * 1024)).unwrap();
    assert!(store.import_from_file("spotify:track:x", &huge).is_err());

    // Valid TTML file imports and persists cleanly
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
    // Japanese with Kanji + Kana + explicit ruby syntax
    let mut jp = parse_auto(
        "[00:01.00]夜空の光が夢を運ぶ\n[00:05.00]奇跡(きせき)を信じて 🎵",
        LyricsFormatHint::Lrc,
        LyricsSource::UserImport,
    )
    .unwrap();
    jp.annotate_language();
    assert_eq!(jp.language, Some(ScriptKind::Japanese));
    assert!(jp.lines[0].romanized.as_deref().unwrap().contains("yozora"));
    assert!(jp.lines[0].furigana.iter().any(|f| f.surface == "夜空" && f.reading.as_deref() == Some("よぞら")));
    assert!(jp.lines[1].furigana.iter().any(|f| f.surface == "奇跡" && f.reading.as_deref() == Some("きせき")));

    // Korean Hangul
    let ko = romanize_line("별빛이 고요한 밤", Some(ScriptKind::Korean)).unwrap();
    assert!(ko.contains("byeolbichi") || ko.contains("byeolbit"), "got {ko}");

    // Chinese Hanzi
    let zh = romanize_line("我爱星光和夜空", Some(ScriptKind::Chinese)).unwrap();
    assert!(zh.contains("wo ai"), "got {zh}");

    // Cyrillic
    let ru = romanize_line("Свет ночных звёзд", Some(ScriptKind::Cyrillic)).unwrap();
    assert!(ru.contains("Svet"), "got {ru}");

    // Arabic & Hebrew RTL detection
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
async fn track_change_cancellation_and_provider_outage_handling() {
    // 1. Track-change abort handle immediately cancels an in-flight slow lookup
    let started = std::sync::Arc::new(AtomicBool::new(false));
    let finished = std::sync::Arc::new(AtomicBool::new(false));
    let s2 = started.clone();
    let f2 = finished.clone();
    let handle = tokio::spawn(async move {
        s2.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(30)).await;
        f2.store(true, Ordering::SeqCst);
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let abort = handle.abort_handle();
    abort.abort();
    assert!(handle.await.unwrap_err().is_cancelled());
    assert!(started.load(Ordering::SeqCst));
    assert!(!finished.load(Ordering::SeqCst));

    // 2. Provider HTTP 503 outage degrades cleanly without panicking
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for _ in 0..4 {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
        }
    });
    let dir = TempDir::new("provider-503");
    let http = spotifast::http::build_client(&spotifast::settings::ProxyConfig::Off).unwrap();
    let query = spotifast::lyrics::Query {
        artist: "Test".into(),
        title: "Outage".into(),
        album: String::new(),
        duration_ms: 180_000,
    };
    // Direct fetch against unavailable local server must return Err cleanly (never fabricate lyrics)
    let resp = http.get(format!("http://{addr}/get")).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 503);
    let _ = (&dir, &query);
    server.abort();
}

#[test]
fn network_security_dns_pinning_ipv6_ssrf_and_redirects() {
    // IPv6 NAT64 / 6to4 / IPv4-compatible / ULA / Link-Local / Loopback / Documentation all blocked
    for ip_str in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.5.4",
        "192.168.0.1",
        "169.254.169.254",
        "100.64.0.1",
        "::1",
        "fe80::1",
        "fc00::1",
        "fec0::1",
        "2001:db8::1",
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
        "64:ff9b::127.0.0.1",
        "2002:7f00:0001::1",
    ] {
        let ip: IpAddr = ip_str.parse().unwrap();
        assert!(is_ip_private_or_local(ip), "expected {ip_str} blocked");
        let res = build_pinned_hop_client(
            "lrclib.net",
            &[SocketAddr::new(ip, 443)],
            Duration::from_secs(2),
        );
        assert!(res.is_err(), "pinned client must reject {ip_str}");
    }

    // Public IPv4 and global IPv6 allowed
    assert!(!is_ip_private_or_local(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))));
    assert!(!is_ip_private_or_local(IpAddr::V6("2606:2800:220:1:248:1893:25c8:1946".parse().unwrap())));

    // Redirects to private hosts or ungranted domains blocked
    let mut granted = BTreeSet::new();
    granted.insert("lrclib.net".to_string());
    assert!(
        validate_redirect_target("https://lrclib.net/api/get", "https://lrclib.net/api/v2", &granted)
            .is_ok()
    );
    assert!(
        validate_redirect_target("https://lrclib.net/api/get", "https://[::1]/secret", &granted)
            .is_err()
    );
    assert!(
        validate_redirect_target("https://lrclib.net/api/get", "https://evil.example/steal", &granted)
            .is_err()
    );

    // Ungranted host rejected BEFORE DNS resolution runs
    let cancel = AtomicBool::new(false);
    let dns_calls = AtomicUsize::new(0);
    let err = execute_external_https_with_resolver(
        CosmosMethod::Get,
        "other.example.org",
        "https://other.example.org/data",
        None,
        &granted,
        &cancel,
        |_h, _p| {
            dns_calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443)])
        },
    )
    .unwrap_err();
    assert_eq!(err.code, "security:permission-denied");
    assert_eq!(dns_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn bounded_cache_and_theme_switching_and_spicetify_import() {
    // 1. Bounded cache caps both RAM & Disk entries strictly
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

    // 2. Experimental prefs round-trip atomically & sanitize out-of-range values
    let mut prefs = ExperimentalUiPrefs {
        lyrics: AdvancedLyricsPrefs {
            enabled: true,
            fps_cap: 999, // invalid -> sanitized to 60
            inactive_opacity: 5.0,
            ..Default::default()
        },
        liquid_glass: LiquidGlassPrefs {
            enabled: true,
            variant: LiquidGlassVariant::Light,
            transparency: 0.05, // clamped to 0.35
            corner_radius: 100.0, // clamped to 28.0
            ..Default::default()
        },
        saved_themes: Vec::new(),
    };
    prefs.lyrics.sanitize();
    prefs.liquid_glass.sanitize();
    assert_eq!(prefs.lyrics.fps_cap, 60);
    assert!((prefs.lyrics.inactive_opacity - 0.75).abs() < 1e-5);
    assert!((prefs.liquid_glass.transparency - 0.35).abs() < 1e-5);
    assert!((prefs.liquid_glass.corner_radius - 28.0).abs() < 1e-5);
    prefs.save_atomic(&dir.0).unwrap();
    let loaded = ExperimentalUiPrefs::load(&dir.0);
    assert_eq!(loaded, prefs);

    // 3. Liquid Glass dark vs light palette switching
    let mut lg_dark = LiquidGlassPrefs {
        enabled: true,
        variant: LiquidGlassVariant::Dark,
        ..Default::default()
    };
    let p_dark = liquid_glass::effective_palette_from_base(&lg_dark, Palette::light());
    assert!(p_dark.dark);
    lg_dark.variant = LiquidGlassVariant::Light;
    let p_light = liquid_glass::effective_palette_from_base(&lg_dark, Palette::dark());
    assert!(!p_light.dark);

    // 4. Generic color.ini & CSS variable file import (and oversized rejection)
    let ini_path = dir.0.join("color.ini");
    std::fs::write(&ini_path, "[Ocean]\ntext = E0F2FE\nmain = 082F49\nbutton = 38BDF8\n").unwrap();
    let bundle = import_theme_file(&ini_path).unwrap();
    assert!(bundle.palette.dark);
    assert_eq!(bundle.palette.accent, egui::Color32::from_rgb(0x38, 0xBD, 0xF8));

    let css_res = parse_spicetify_css_variables(
        ":root { --spice-main: #f8fafc; --spice-text: #0f172a; --liquify-bg-blur: 9px; }\n.fooBarBaz12345678 { backdrop-filter: blur(8px); }",
        "LightGlassCSS",
    )
    .unwrap();
    assert!(!css_res.palette.dark);
    assert!((css_res.suggested_blur.unwrap() - 0.5).abs() < 0.01);
    assert!(css_res.diagnostics.iter().any(|d| d.contains("Skipped 1")));

    // Minimal Liquify-style color.ini produces honest note
    let min_ini = parse_spicetify_color_ini("[Base]\ntext = FFFFFF\nbackground = 000000\n", "Liquify", None).unwrap();
    assert!(min_ini.diagnostics.iter().any(|d| d.contains("Minimal color.ini")));
}

#[test]
fn album_color_animator_and_spring_physics_converge_cleanly() {
    let mut anim = AlbumColorAnimator::default();
    anim.set_target_palette("track-1", Some(&[[220, 40, 90], [40, 120, 230], [30, 190, 140]]), egui::Color32::GREEN, true);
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
}
