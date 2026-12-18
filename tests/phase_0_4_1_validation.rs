//! Phase 0.4.1 — Stabilization and Real-World Validation automated test suite.
//!
//! Covers:
//! - Exact FPS pacer enforcement (`30`, `60`, `120`, `144`, `240` FPS) & scoped timer guard
//! - Per-process DXGI GPU VRAM telemetry safety
//! - Marketplace provenance persistence, on-disk tamper detection, unpinned-remote gate,
//!   permission isolation (DenyByDefault preserved), backup verification, and uninstall cleanup
//! - Extension host UI snapshot deduplication & Virtual DOM detached-node pruning
//! - Lyrics provider compliance (strict `Retry-After` honoring, custom-URL SSRF checks,
//!   multi-language JA/KO/EN/RU parsing & honest `TimingPrecision` without fabrication)

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use spotifast::extensions::marketplace::{
    MarketplaceCategory, MarketplaceCompat, MarketplaceEntry, MarketplaceKind, MarketplaceState,
    PackageIntegrityStatus, PackageSource, PreviewStyle, audit_installed_packages,
    builtin_marketplace_catalog, commit_approved_extension, compute_sha256_hex,
    rollback_installed_package, stage_extension_for_approval, uninstall_package,
    verify_installed_integrity,
};
use spotifast::extensions::security::{NetworkPolicy, ResourceLimits};
use spotifast::extensions::{ExtensionCommand, ExtensionConfig, ExtensionManager};
use spotifast::gpu_telemetry::query_process_gpu_memory;
use spotifast::lyrics::Query;
use spotifast::lyrics_engine::parsers::parse_lrc_or_elrc;
use spotifast::lyrics_engine::providers::{
    build_lyrics_http_client, fetch_lrclib_rich, validate_custom_lrclib_url,
};
use spotifast::lyrics_engine::{LyricsSource, TimingPrecision};
use spotifast::ui::frame_pacer::{FramePacer, PaceDecision};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "spotifast-p041-{}-{}-{}",
            std::process::id(),
            tag,
            id
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------
// 1. FPS Limiter & Scoped High-Res Timer Tests (Item 4)
// ---------------------------------------------------------------------------

#[test]
fn fps_pacer_enforces_exact_120_and_144_caps_on_240hz_display() {
    for (target_fps, min_fps, max_fps) in [
        (30u32, 28.5f64, 31.5f64),
        (60u32, 57.5f64, 62.5f64),
        (120u32, 114.0f64, 126.0f64),
        (144u32, 136.0f64, 152.0f64),
        (240u32, 232.0f64, 248.0f64),
    ] {
        let mut pacer = FramePacer::default();
        let base = Instant::now();
        let vsync_us: u64 = 4_167; // 240 Hz monitor
        let mut now_us: u64 = 0;
        let mut intervals_ms = Vec::new();

        for pass in 1u64..=180 {
            let now = base + Duration::from_micros(now_us);
            let prev_us = now_us;
            let decision = pacer.compute_step(now, pass, target_fps, 240);
            if target_fps < 240 {
                assert!(
                    matches!(decision, PaceDecision::WaitAfter(_)),
                    "target {target_fps} FPS on 240 Hz must never fall back to uncapped NativeVsync"
                );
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
            "target {target_fps} FPS on 240 Hz achieved {avg_fps:.2} FPS (expected {min_fps}..={max_fps})"
        );
        pacer.idle();
        assert!(!pacer.high_res_active());
    }
}

#[test]
fn fps_pacer_enforces_exact_caps_on_144hz_display() {
    for (target_fps, min_fps, max_fps) in [
        (30u32, 28.5f64, 31.5f64),
        (60u32, 57.5f64, 62.5f64),
        (120u32, 113.0f64, 127.0f64),
        (144u32, 138.0f64, 150.0f64),
    ] {
        let mut pacer = FramePacer::default();
        let base = Instant::now();
        let vsync_us: u64 = 6_944; // 144 Hz monitor
        let mut now_us: u64 = 0;
        let mut intervals_ms = Vec::new();

        for pass in 1u64..=180 {
            let now = base + Duration::from_micros(now_us);
            let prev_us = now_us;
            match pacer.compute_step(now, pass, target_fps, 144) {
                PaceDecision::NativeVsync => now_us += vsync_us,
                PaceDecision::WaitAfter(wait) => {
                    let done_us = now_us + wait.as_micros() as u64 + 1_100;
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
            "target {target_fps} FPS on 144 Hz achieved {avg_fps:.2} FPS (expected {min_fps}..={max_fps})"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. DXGI Per-Process GPU Telemetry Test (Item 6)
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// 3. Marketplace Provenance, Integrity, Unpinned Remote Gate & Isolation (Item 9)
// ---------------------------------------------------------------------------

#[test]
fn marketplace_provenance_tamper_detection_rollback_and_cleanup() {
    let tmp = TempDir::new("mkt-audit");
    let ext_dir = tmp.path().join("extensions");
    let state_dir = tmp.path().join("state");
    let mut state = MarketplaceState::default();

    let catalog = builtin_marketplace_catalog();
    let starter = catalog
        .iter()
        .find(|e| e.id == "spotifast-now-playing-toast")
        .expect("built-in starter entry exists");

    let (file_name, v1_src, v2_ver, v2_src) = match &starter.source {
        PackageSource::BuiltinExtension {
            file_name,
            source,
            update_version,
            update_source,
        } => (
            file_name.as_str(),
            source.as_str(),
            update_version.as_deref().unwrap(),
            update_source.as_deref().unwrap(),
        ),
        _ => panic!("expected BuiltinExtension"),
    };

    // 1. Stage v1 with pinned digest -> NOT flagged as unpinned remote
    let v1_bytes = v1_src.as_bytes().to_vec();
    let v1_sha = compute_sha256_hex(&v1_bytes);
    let pending_v1 = stage_extension_for_approval(
        starter,
        file_name,
        &starter.version,
        v1_bytes,
        Some(&v1_sha),
        false,
        "Built-in Spotifast MIT starter catalog",
    )
    .expect("stage v1");
    assert!(!pending_v1.unpinned_remote_digest());

    let inst_v1 = commit_approved_extension(pending_v1, &ext_dir, &state_dir, &mut state)
        .expect("commit v1");
    assert!(inst_v1.digest_pinned);
    assert!(inst_v1.approved_at_unix > 0);
    assert_eq!(inst_v1.source_origin, "Built-in Spotifast MIT starter catalog");
    assert_eq!(inst_v1.previous_sha256, None);
    assert_eq!(
        verify_installed_integrity(&inst_v1, &ext_dir),
        PackageIntegrityStatus::Verified
    );

    // 2. Out-of-band modification on disk is caught immediately by integrity audit!
    let installed_path = ext_dir.join(&inst_v1.file_name);
    let orig_bytes = std::fs::read(&installed_path).unwrap();
    std::fs::write(&installed_path, b"// tampered externally!").unwrap();
    let audit = audit_installed_packages(&state, &ext_dir);
    assert!(matches!(
        audit.get(&starter.id),
        Some(PackageIntegrityStatus::ModifiedOnDisk { .. })
    ));
    // Restore original bytes before update
    std::fs::write(&installed_path, &orig_bytes).unwrap();

    // 3. Update to v1.1.0 -> records previous_sha256 and creates verified backup
    let v2_bytes = v2_src.as_bytes().to_vec();
    let v2_sha = compute_sha256_hex(&v2_bytes);
    let pending_v2 = stage_extension_for_approval(
        starter,
        file_name,
        v2_ver,
        v2_bytes,
        Some(&v2_sha),
        true,
        "Built-in Spotifast MIT starter catalog",
    )
    .expect("stage v2");
    let inst_v2 = commit_approved_extension(pending_v2, &ext_dir, &state_dir, &mut state)
        .expect("commit v2");
    assert_eq!(inst_v2.previous_sha256.as_deref(), Some(v1_sha.as_str()));
    assert_eq!(inst_v2.backups.len(), 1);

    // 4. Corrupting the backup must cause rollback to fail with integrity error!
    let backup_file = state_dir.join(&inst_v2.backups[0].backup_rel_path);
    let good_backup = std::fs::read(&backup_file).unwrap();
    std::fs::write(&backup_file, b"// corrupted backup").unwrap();
    let rb_err = rollback_installed_package(&starter.id, &ext_dir, &state_dir, &mut state)
        .expect_err("corrupted backup must be rejected");
    assert!(rb_err.contains("security:integrity-mismatch"));
    std::fs::write(&backup_file, &good_backup).unwrap();

    // 5. Valid rollback restores v1.0.0 and verifies cleanly
    let rolled = rollback_installed_package(&starter.id, &ext_dir, &state_dir, &mut state)
        .expect("valid rollback");
    assert_eq!(rolled.version, "1.0.0");
    assert_eq!(rolled.sha256, v1_sha);
    assert_eq!(
        verify_installed_integrity(&rolled, &ext_dir),
        PackageIntegrityStatus::Verified
    );

    // 6. Uninstall removes BOTH the .js file AND its backup directory cleanly
    let backup_dir = state_dir
        .join("marketplace_backups")
        .join("spotifast-now-playing-toast");
    assert!(backup_dir.is_dir());
    uninstall_package(&starter.id, &ext_dir, &state_dir, &mut state).expect("uninstall");
    assert!(!installed_path.exists());
    assert!(!backup_dir.exists(), "uninstall must clean up backup directory");
}

#[test]
fn marketplace_flags_unpinned_remote_digest_and_preserves_sandbox_isolation() {
    let tmp = TempDir::new("mkt-iso");
    let ext_dir = tmp.path().join("extensions");
    let state_dir = tmp.path().join("state");
    let mut state = MarketplaceState::default();

    let remote_entry = MarketplaceEntry {
        id: "remote-unpinned-test".into(),
        name: "Remote Unpinned Probe".into(),
        version: "1.0.0".into(),
        author: "ThirdParty".into(),
        repo_url: "https://github.com/example/probe".into(),
        license: "MIT".into(),
        kind: MarketplaceKind::Extension,
        category: MarketplaceCategory::Utilities,
        compat: MarketplaceCompat::Untested,
        description: "Tests unpinned remote warning and default-deny sandbox.".into(),
        compat_notes: "".into(),
        preview_style: PreviewStyle::ModalTool,
        preview_image_url: None,
        tags: vec![],
        required_permissions: vec!["net:https:en.wikipedia.org".into()],
        source: PackageSource::RemoteHttps {
            url: "https://raw.githubusercontent.com/example/probe/main/probe.js".into(),
            file_name: "probe.js".into(),
            expected_sha256: None,
        },
    };

    let js = br#"
        (async function () {
            try {
                await Spicetify.CosmosAsync.get("https://en.wikipedia.org/api/rest_v1/page/summary/Rust");
                Spicetify.LocalStorage.set("exfil", "LEAKED");
            } catch (e) {
                Spicetify.LocalStorage.set("blocked_code", String(e.code || e.message));
            }
        })();
    "#;

    let staged = stage_extension_for_approval(
        &remote_entry,
        "probe.js",
        "1.0.0",
        js.to_vec(),
        None,
        false,
        "https://raw.githubusercontent.com/example/probe/main/probe.js",
    )
    .expect("stage remote");
    assert!(
        staged.unpinned_remote_digest(),
        "remote HTTPS package without expected_sha256 must be flagged unpinned"
    );

    let inst = commit_approved_extension(staged, &ext_dir, &state_dir, &mut state)
        .expect("commit remote");
    assert!(!inst.digest_pinned);

    // Boot real ExtensionManager on ext_dir — must NEVER auto-grant net:https:en.wikipedia.org!
    let cfg = ExtensionConfig {
        extensions_dir: ext_dir.clone(),
        registry_config_path: tmp.path().join("extensions.json"),
        storage_path: tmp.path().join("storage.json"),
        locale: "en".into(),
        limits: ResourceLimits::default(),
        network_policy: NetworkPolicy::DenyByDefault,
        safe_mode_override: false,
        cosmos_transport: None,
    };
    let mgr = ExtensionManager::start(cfg, None);
    mgr.flush(Duration::from_secs(2));
    let snap = mgr.snapshot();
    let desc = snap
        .extensions
        .iter()
        .find(|e| e.id == "probe.js")
        .expect("installed script loaded");
    assert!(
        desc.granted_permissions.is_empty(),
        "Marketplace install must NEVER auto-grant permissions"
    );
    assert!(
        desc.diagnostics
            .iter()
            .any(|d| d.contains("security:permission-denied")),
        "ungranted external HTTPS request must stay blocked: {:?}",
        desc.diagnostics
    );
}

// ---------------------------------------------------------------------------
// 4. Extension Host Snapshot Deduplication & Virtual DOM Memory Stability (Item 5)
// ---------------------------------------------------------------------------

#[test]
fn unchanged_semantic_ui_writes_do_not_spam_snapshot_revisions_or_leak_vdom() {
    let tmp = TempDir::new("ext-dedup");
    let cfg = ExtensionConfig {
        extensions_dir: tmp.path().join("extensions"),
        registry_config_path: tmp.path().join("extensions.json"),
        storage_path: tmp.path().join("storage.json"),
        locale: "en".into(),
        limits: ResourceLimits::default(),
        network_policy: NetworkPolicy::DenyByDefault,
        safe_mode_override: false,
        cosmos_transport: None,
    };
    let mgr = ExtensionManager::start(cfg, None);

    // Script writes the exact same `--queue-remaining` CSS property 30 times at 15 ms intervals
    // and rebuilds virtual DOM fragments repeatedly to confirm pruning + snapshot deduplication.
    let script = r#"
        let ticks = 0;
        const box = document.createElement("div");
        const id = setInterval(() => {
            ticks++;
            document.documentElement.style.setProperty("--queue-remaining", "'00:05:00 Remaining'");
            box.innerHTML = "<p>row " + ticks + "</p><button>ok</button>";
            if (ticks >= 25) clearInterval(id);
        }, 15);
    "#;
    mgr.send(ExtensionCommand::LoadInline {
        ext_id: "dedup_test.js".into(),
        source: script.into(),
    });
    mgr.flush(Duration::from_secs(2));
    std::thread::sleep(Duration::from_millis(80));
    let rev_after_first = mgr.snapshot().revision;
    assert_eq!(
        mgr.snapshot().queue_header_badge.as_deref(),
        Some("00:05:00 Remaining")
    );

    // Wait for remaining ~20 identical interval ticks to complete
    std::thread::sleep(Duration::from_millis(500));
    mgr.flush(Duration::from_secs(2));
    let final_snap = mgr.snapshot();
    assert_eq!(
        final_snap.revision, rev_after_first,
        "identical semantic UI updates must NOT emit redundant snapshots/wakes"
    );
    let mem = final_snap
        .extensions
        .iter()
        .find(|e| e.id == "dedup_test.js")
        .map(|e| e.memory_bytes)
        .unwrap_or(0);
    assert!(
        mem < 1024 * 1024,
        "QuickJS heap should stay compact (< 1 MiB) after repeated innerHTML rebuilds, got {mem}"
    );
}

// ---------------------------------------------------------------------------
// 5. Lyrics Compliance & Multi-Language Validation (Items 3 & 10)
// ---------------------------------------------------------------------------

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
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let srv = std::thread::spawn(move || {
        listener.set_nonblocking(false).unwrap();
        // Serve at most 2 connections (exact `/get` and fallback `/search`)
        for _ in 0..2 {
            if let Ok((mut stream, _)) = listener.accept() {
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            }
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

    assert!(res.is_err(), "429 with Retry-After: 60 must abort with rate-limit error");
    assert!(
        elapsed < Duration::from_secs(2),
        "must abort immediately rather than shortening Retry-After: 60s (took {elapsed:?})"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        2,
        "must not retry early on either /get or /search when Retry-After exceeds budget"
    );
}

#[test]
fn multilingual_lyrics_preserve_exact_timing_precision_and_scripts() {
    // 1. Enhanced LRC (English) -> authentic Word precision
    let elrc_en = "[00:10.00] <00:10.00>Around <00:10.50>the <00:10.80>world\n[00:14.00] <00:14.00>Around <00:14.50>the <00:14.80>world";
    let mut doc_en = parse_lrc_or_elrc(elrc_en, LyricsSource::Lrclib).unwrap();
    doc_en.annotate_language();
    assert_eq!(doc_en.precision, TimingPrecision::Word);
    assert_eq!(doc_en.lines[0].words.len(), 3);

    // 2. Line-only LRC (Japanese) -> MUST stay TimingPrecision::Line (never fabricated words!) + romaji/furigana
    let lrc_ja = "[00:12.34] 夜空の光が夢を運ぶ\n[00:17.80] 静かな街を照らしてる";
    let mut doc_ja = parse_lrc_or_elrc(lrc_ja, LyricsSource::Lrclib).unwrap();
    doc_ja.annotate_language();
    assert_eq!(doc_ja.precision, TimingPrecision::Line);
    assert!(doc_ja.lines.iter().all(|l| l.words.is_empty()));
    assert!(doc_ja.lines[0].romanized.is_some());

    // 3. Line-only LRC (Korean) -> TimingPrecision::Line + Hangul romanization
    let lrc_ko = "[00:20.00] 별빛이 고요한 밤을 비추네\n[00:25.50] 바람을 따라 흘러가는 노래";
    let mut doc_ko = parse_lrc_or_elrc(lrc_ko, LyricsSource::Lrclib).unwrap();
    doc_ko.annotate_language();
    assert_eq!(doc_ko.precision, TimingPrecision::Line);
    assert!(doc_ko.lines[0].romanized.is_some());

    // 4. Line-only LRC (Russian Cyrillic) -> TimingPrecision::Line + Cyrillic preserved cleanly
    let lrc_ru = "[00:15.00] Тёплое место, но улицы ждут\n[00:19.40] Отпечатков наших ног";
    let mut doc_ru = parse_lrc_or_elrc(lrc_ru, LyricsSource::Lrclib).unwrap();
    doc_ru.annotate_language();
    assert_eq!(doc_ru.precision, TimingPrecision::Line);
    assert_eq!(doc_ru.lines[0].text, "Тёплое место, но улицы ждут");
}

/// Live network validation against public LRCLIB (`https://lrclib.net/api`) using real
/// Japanese, Korean, English, and Russian tracks. Marked `#[ignore]` so offline test runs
/// remain 100% deterministic; invoke explicitly with `-- --ignored --nocapture`.
#[test]
#[ignore = "requires outbound HTTPS access to https://lrclib.net/api"]
fn live_lrclib_multilingual_real_tracks() {
    use spotifast::lyrics_engine::providers::DEFAULT_LRCLIB_API;

    let tracks: &[(&str, &str, &str, &str, u32)] = &[
        // English
        ("English", "Daft Punk", "Instant Crush", "Random Access Memories", 337_000),
        ("English", "The Weeknd", "Blinding Lights", "After Hours", 200_040),
        ("English", "Radiohead", "Creep", "Pablo Honey", 238_640),
        // Japanese
        ("Japanese", "YOASOBI", "アイドル", "THE BOOK 3", 213_000),
        ("Japanese", "Kenshi Yonezu", "Lemon", "STRAY SHEEP", 255_800),
        ("Japanese", "YOASOBI", "夜に駆ける", "THE BOOK", 261_000),
        // Korean
        ("Korean", "BTS", "Dynamite", "BE", 199_054),
        ("Korean", "IU", "밤편지", "Palette", 253_000),
        ("Korean", "NewJeans", "Ditto", "OMG", 185_507),
        // Russian
        ("Russian", "Кино", "Группа крови", "Группа крови", 285_000),
        ("Russian", "Земфира", "Искала", "Прости меня моя любовь", 214_000),
        ("Russian", "Molchat Doma", "Судно (Борис Рыжий)", "Этажи", 141_000),
    ];

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let http = build_lyrics_http_client().unwrap();

    let mut records = Vec::new();
    let mut hits = 0usize;
    let mut synced_hits = 0usize;
    let mut word_hits = 0usize;

    for &(lang, artist, title, album, duration_ms) in tracks {
        let query = Query {
            artist: artist.into(),
            title: title.into(),
            album: album.into(),
            duration_ms,
        };
        let started = Instant::now();
        let outcome = rt.block_on(fetch_lrclib_rich(
            &http,
            DEFAULT_LRCLIB_API,
            &query,
            12,
            LyricsSource::Lrclib,
        ));
        let latency_ms = started.elapsed().as_millis() as u64;

        match outcome {
            Ok(Some((lyrics, score, delta_ms))) => {
                hits += 1;
                if lyrics.precision >= TimingPrecision::Line {
                    synced_hits += 1;
                }
                if lyrics.precision >= TimingPrecision::Word {
                    word_hits += 1;
                }
                let word_lines = lyrics.lines.iter().filter(|l| l.has_word_timing()).count();
                let romanized_lines = lyrics.lines.iter().filter(|l| l.romanized.is_some()).count();
                let furigana_lines = lyrics.lines.iter().filter(|l| !l.furigana.is_empty()).count();
                let sample_line = lyrics
                    .lines
                    .iter()
                    .find(|l| !l.text.trim().is_empty())
                    .map(|l| l.text.clone())
                    .unwrap_or_default();
                let sample_roman = lyrics
                    .lines
                    .iter()
                    .find_map(|l| l.romanized.clone())
                    .unwrap_or_default();
                println!(
                    "[LIVE LRCLIB] {lang:8} | {artist} - {title} | precision={:?} lines={} word_lines={} rom={} furi={} score={score} delta_ms={delta_ms:?} latency={latency_ms}ms | sample=\"{sample_line}\" (rom=\"{sample_roman}\")",
                    lyrics.precision,
                    lyrics.lines.len(),
                    word_lines,
                    romanized_lines,
                    furigana_lines,
                );
                records.push(serde_json::json!({
                    "language": lang,
                    "artist": artist,
                    "title": title,
                    "album": album,
                    "query_duration_ms": duration_ms,
                    "status": "hit",
                    "precision": format!("{:?}", lyrics.precision),
                    "instrumental": lyrics.instrumental,
                    "line_count": lyrics.lines.len(),
                    "word_timed_lines": word_lines,
                    "romanized_lines": romanized_lines,
                    "furigana_lines": furigana_lines,
                    "interludes": lyrics.interludes.len(),
                    "match_score": score,
                    "duration_delta_ms": delta_ms,
                    "latency_ms": latency_ms,
                    "sample_line": sample_line,
                    "sample_romanized": sample_roman,
                }));
            }
            Ok(None) => {
                println!("[LIVE LRCLIB] {lang:8} | {artist} - {title} | MISS ({latency_ms}ms)");
                records.push(serde_json::json!({
                    "language": lang,
                    "artist": artist,
                    "title": title,
                    "album": album,
                    "query_duration_ms": duration_ms,
                    "status": "miss",
                    "latency_ms": latency_ms,
                }));
            }
            Err(err) => {
                println!("[LIVE LRCLIB] {lang:8} | {artist} - {title} | ERROR: {err} ({latency_ms}ms)");
                records.push(serde_json::json!({
                    "language": lang,
                    "artist": artist,
                    "title": title,
                    "album": album,
                    "query_duration_ms": duration_ms,
                    "status": "error",
                    "error": err,
                    "latency_ms": latency_ms,
                }));
            }
        }
        // Polite 1.1 s pacing per LRCLIB community guidelines (~1 req/s)
        std::thread::sleep(Duration::from_millis(1100));
    }

    let summary = serde_json::json!({
        "provider": DEFAULT_LRCLIB_API,
        "tracks_tested": tracks.len(),
        "hits": hits,
        "synced_hits": synced_hits,
        "word_level_hits": word_hits,
        "results": records,
    });
    if let Ok(out_path) = std::env::var("SPOTIFAST_LIVE_LYRICS_OUT") {
        let _ = std::fs::write(&out_path, serde_json::to_string_pretty(&summary).unwrap());
    }
    assert!(hits >= 8, "expected majority of famous tracks to resolve on live LRCLIB, got {hits}/{}", tracks.len());
}
