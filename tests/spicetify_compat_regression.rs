#![cfg(feature = "extensions")]
//! End-to-end automated regression tests against real, unmodified MIT-licensed
//! Spicetify extensions (`tests/fixtures/spicetify_extensions/`).
//!
//! Every fixture's SHA-256 digest is verified byte-for-byte against upstream so
//! no JavaScript source edits can silently slip in.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use spotifast::extensions::security::{NetworkPolicy, ResourceLimits};
use spotifast::extensions::{
    ArtistSnapshot, ExtensionCommand, ExtensionConfig, ExtensionHostEvent, ExtensionManager,
    ExtensionStatus, PlayerSnapshot, TrackSnapshot,
};

struct TempWorkspace(PathBuf);

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "spotifast-compat-test-{}-{}-{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("extensions")).expect("create temp extensions dir");
        Self(dir)
    }

    fn extensions_dir(&self) -> PathBuf {
        self.0.join("extensions")
    }

    fn copy_fixture(&self, file_name: &str) {
        let src = fixtures_dir().join(file_name);
        let dst = self.extensions_dir().join(file_name);
        std::fs::copy(&src, &dst)
            .unwrap_or_else(|e| panic!("copy fixture {} -> {}: {e}", src.display(), dst.display()));
    }

    fn config(&self) -> ExtensionConfig {
        ExtensionConfig {
            extensions_dir: self.extensions_dir(),
            registry_config_path: self.0.join("extensions.json"),
            storage_path: self.0.join("extensions_storage.json"),
            locale: "en".to_string(),
            limits: ResourceLimits::default(),
            network_policy: NetworkPolicy::DenyByDefault,
            safe_mode_override: false,
            cosmos_transport: None,
        }
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("spicetify_extensions")
}

fn sha256_hex(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let digest = Sha256::digest(&bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn sample_player(uri: &str, name: &str, duration_ms: u32, liked: bool, explicit: bool) -> PlayerSnapshot {
    PlayerSnapshot {
        track: Some(TrackSnapshot {
            kind: "track".into(),
            uri: uri.into(),
            uid: format!("uid-{uri}"),
            name: name.into(),
            duration_ms,
            album_name: "Test Album".into(),
            album_uri: "spotify:album:1111111111111111111111".into(),
            artists: vec![ArtistSnapshot {
                name: "Test Artist".into(),
                uri: "spotify:artist:2222222222222222222222".into(),
            }],
            image_url: String::new(),
            is_explicit: explicit,
            is_local: false,
            is_liked: liked,
            is_video: false,
        }),
        context_uri: "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M".into(),
        is_paused: false,
        position_ms: 45_000,
        volume: 0.5,
        muted: false,
        shuffle: false,
        repeat: 0,
        next_tracks: Vec::new(),
        ..Default::default()
    }
}

fn wait_until<F>(manager: &ExtensionManager, max_wait: Duration, mut pred: F) -> bool
where
    F: FnMut() -> bool,
{
    let start = std::time::Instant::now();
    while start.elapsed() < max_wait {
        manager.flush(Duration::from_secs(2));
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    manager.flush(Duration::from_secs(2));
    pred()
}

#[test]
fn fixtures_are_unmodified_upstream_mit_sha256() {
    let expected = [
        (
            "skipOrPlayLikedSongs.js",
            "8da01b8c59cdca580248368592d8d50c68d0c1da9ce1d8126123a6fbbf1f2c56",
        ),
        (
            "seekSong.js",
            "fca3ad20a64a4a55d103c4b92a24f57d8c6b51a6debd8c69047346d33e9e2e67",
        ),
        (
            "wikify.js",
            "25c3a3600d99cfcd79cf008573f20bc2a26b57305093d093107576a9bf781f75",
        ),
        (
            "songstats.js",
            "b0e70ebf9479de1ed3c17c8addcc5b1f5ff6bda3b4dbea23fe8cd8eb2958f342",
        ),
        (
            "featureshuffle.js",
            "c986c8cbe386ee047c3ec06c09b8bc41fdbd1fe0408b30f92030a69865fe5cb0",
        ),
        (
            "playNext.js",
            "feb22d110f8b018ae4484a3670945a16dd633512c877eff9824ac2a1556463a1",
        ),
        (
            "queueTime.js",
            "35dd2c202241fc0d2750ebcdea19560936d4f204ece2d20da02833eb93ab73e5",
        ),
        (
            "volumePercentage.js",
            "6d7d77ee108b7fda99933f9f0843a45f632471d124f8aa52750d7272f6ff9011",
        ),
    ];

    for (name, digest) in expected {
        let actual = sha256_hex(&fixtures_dir().join(name));
        assert_eq!(
            actual, digest,
            "Fixture {name} SHA-256 mismatch — unmodified upstream source required!"
        );
    }
}

#[test]
fn unmodified_skip_or_play_liked_songs_works_end_to_end() {
    let ws = TempWorkspace::new("skip-liked");
    ws.copy_fixture("skipOrPlayLikedSongs.js");

    let manager = ExtensionManager::start(ws.config(), None);
    // Provide initial liked track so `Spicetify.Player.data` is ready and default "Play Liked Only" doesn't skip it.
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:1111111111111111111111",
        "Liked Opener",
        200_000,
        true,
        false,
    )));

    assert!(
        wait_until(&manager, Duration::from_secs(2), || {
            !manager.snapshot().menu_submenus.is_empty()
        }),
        "skipOrPlayLikedSongs.js should register its Menu.SubMenu"
    );

    let snap = manager.snapshot();
    let ext = &snap.extensions[0];
    assert_eq!(ext.status, ExtensionStatus::Running);
    assert!(ext.memory_bytes > 0 && ext.memory_bytes < 2 * 1024 * 1024);

    let submenu = &snap.menu_submenus[0];
    assert_eq!(submenu.name, "Play/Skip Liked Songs");
    assert_eq!(submenu.items.len(), 3);
    assert_eq!(submenu.items[0].name, "Play Liked Only");
    assert!(submenu.items[0].is_enabled, "Default mode should be Play Liked Only");
    assert_eq!(submenu.items[1].name, "Skip Liked");
    assert_eq!(submenu.items[2].name, "Disable");

    // First-run notification should have fired.
    let init_events = manager.drain_events();
    assert!(
        init_events.iter().any(|ev| matches!(
            ev,
            ExtensionHostEvent::ShowNotification { message, .. }
                if message.contains("Only Liked Songs")
        )),
        "expected first-run notification, got {init_events:?}"
    );

    // Track changes to a NON-liked song -> "Play Liked Only" must call Spicetify.Player.next().
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:2222222222222222222222",
        "Unliked Track",
        180_000,
        false,
        false,
    )));
    manager.flush(Duration::from_secs(2));
    let events = manager.drain_events();
    assert!(
        events.contains(&ExtensionHostEvent::Next),
        "Play Liked Only should skip unliked track, got {events:?}"
    );

    // Switch menu mode to "Skip Liked" -> when a liked track plays, it must skip!
    let skip_liked_item = submenu.items[1].clone();
    manager.send(ExtensionCommand::TriggerMenu {
        ext_id: skip_liked_item.ext_id,
        id: skip_liked_item.id,
    });
    manager.flush(Duration::from_secs(2));
    let _ = manager.drain_events();

    let updated = manager.snapshot();
    assert!(updated.menu_submenus[0].items[1].is_enabled);
    assert!(!updated.menu_submenus[0].items[0].is_enabled);

    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:3333333333333333333333",
        "Another Liked Track",
        210_000,
        true,
        false,
    )));
    manager.flush(Duration::from_secs(2));
    let events2 = manager.drain_events();
    assert!(
        events2.contains(&ExtensionHostEvent::Next),
        "Skip Liked mode should skip liked track, got {events2:?}"
    );

    // LocalStorage persistence should have saved SkipLikedSongs = "true".
    let storage_raw = std::fs::read_to_string(ws.0.join("extensions_storage.json"))
        .expect("storage file written");
    assert!(
        storage_raw.contains("SkipLikedSongs") && storage_raw.contains("true"),
        "storage should persist SkipLikedSongs: {storage_raw}"
    );
}

#[test]
fn unmodified_seek_song_mousetrap_shortcuts_work_end_to_end() {
    let ws = TempWorkspace::new("seek-song");
    ws.copy_fixture("seekSong.js");

    let manager = ExtensionManager::start(ws.config(), None);
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:4444444444444444444444",
        "Seek Test Song",
        200_000,
        false,
        false,
    )));
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager.snapshot().shortcuts.contains_key("5")
    }));

    let snap = manager.snapshot();
    assert_eq!(snap.extensions[0].status, ExtensionStatus::Running);
    for key in ["0", "1", "5", "9", ",", ".", "left", "right", "up", "down", "-", "+", "="] {
        assert!(
            snap.shortcuts.contains_key(key),
            "seekSong.js should register Mousetrap shortcut '{key}'"
        );
    }

    // "5" -> seek to 50% of 200,000 ms = 100,000 ms.
    manager.send(ExtensionCommand::TriggerShortcut("5".into()));
    manager.flush(Duration::from_secs(2));
    let evs = manager.drain_events();
    assert!(
        evs.contains(&ExtensionHostEvent::Seek(100_000)),
        "expected Seek(100_000), got {evs:?}"
    );

    // "right" -> skipForward(10_000) from the ~100_000 ms position set by "5" (+ elapsed wall ms while playing).
    manager.send(ExtensionCommand::TriggerShortcut("right".into()));
    manager.flush(Duration::from_secs(2));
    let evs = manager.drain_events();
    assert!(
        evs.iter()
            .any(|e| matches!(e, ExtensionHostEvent::Seek(ms) if (109_900..=111_500).contains(ms))),
        "expected Seek near 110_000 ms, got {evs:?}"
    );

    // "up" -> increaseVolume from 0.5 -> SetVolume(~0.55).
    manager.send(ExtensionCommand::TriggerShortcut("up".into()));
    manager.flush(Duration::from_secs(2));
    let evs = manager.drain_events();
    assert!(
        evs.iter()
            .any(|e| matches!(e, ExtensionHostEvent::SetVolume(v) if *v > 0.51)),
        "expected volume increase, got {evs:?}"
    );

    // "+" -> Spicetify.Player.next().
    manager.send(ExtensionCommand::TriggerShortcut("+".into()));
    manager.flush(Duration::from_secs(2));
    let evs = manager.drain_events();
    assert!(
        evs.contains(&ExtensionHostEvent::Next),
        "expected Next on '+', got {evs:?}"
    );
}

#[test]
fn unmodified_context_menu_extensions_filter_uris_and_degrade_safely() {
    let ws = TempWorkspace::new("ctx-extensions");
    ws.copy_fixture("wikify.js");
    ws.copy_fixture("songstats.js");
    ws.copy_fixture("featureshuffle.js");
    ws.copy_fixture("playNext.js");

    let manager = ExtensionManager::start(ws.config(), None);
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:5555555555555555555555",
        "Context Target",
        180_000,
        false,
        false,
    )));

    assert!(
        wait_until(&manager, Duration::from_secs(2), || {
            manager.snapshot().context_items.len() == 4
        }),
        "all 4 context menu extensions should register 1 item each, got {:?}",
        manager.snapshot().context_items
    );

    let snap = manager.snapshot();
    for ext in &snap.extensions {
        assert_eq!(ext.status, ExtensionStatus::Running, "ext {} failed", ext.id);
    }

    // Evaluate exact JS shouldAdd for a TRACK URI: wikify, songstats, playNext should match; featureshuffle should NOT.
    let track_uris = vec!["spotify:track:4cOdK2wGLETKBW3PvgPWqT".to_string()];
    manager.send(ExtensionCommand::EvaluateContextMenu {
        uris: track_uris.clone(),
        context_uri: None,
    });
    manager.flush(Duration::from_secs(2));
    let snap_track = manager.snapshot();
    let visible_on_track: Vec<&str> = snap_track
        .context_items
        .iter()
        .filter(|it| {
            snap_track.is_context_item_visible(&it.ext_id, it.id, &it.uri_types, &track_uris, None)
        })
        .map(|it| it.ext_id.as_str())
        .collect();
    assert!(visible_on_track.contains(&"wikify.js"), "{visible_on_track:?}");
    assert!(visible_on_track.contains(&"songstats.js"), "{visible_on_track:?}");
    assert!(visible_on_track.contains(&"playNext.js"), "{visible_on_track:?}");
    assert!(
        !visible_on_track.contains(&"featureshuffle.js"),
        "featureshuffle should reject track URIs: {visible_on_track:?}"
    );

    // Evaluate exact JS shouldAdd for a PLAYLIST URI: featureshuffle & playNext should match; wikify & songstats should NOT.
    let playlist_uris = vec!["spotify:playlist:37i9dQZF1DXcBWIGoYBM5M".to_string()];
    manager.send(ExtensionCommand::EvaluateContextMenu {
        uris: playlist_uris.clone(),
        context_uri: None,
    });
    manager.flush(Duration::from_secs(2));
    let snap_pl = manager.snapshot();
    let visible_on_playlist: Vec<&str> = snap_pl
        .context_items
        .iter()
        .filter(|it| {
            snap_pl.is_context_item_visible(&it.ext_id, it.id, &it.uri_types, &playlist_uris, None)
        })
        .map(|it| it.ext_id.as_str())
        .collect();
    assert!(visible_on_playlist.contains(&"featureshuffle.js"), "{visible_on_playlist:?}");
    assert!(visible_on_playlist.contains(&"playNext.js"), "{visible_on_playlist:?}");
    assert!(!visible_on_playlist.contains(&"wikify.js"), "{visible_on_playlist:?}");
    assert!(!visible_on_playlist.contains(&"songstats.js"), "{visible_on_playlist:?}");

    // Triggering wikify on a track -> CosmosAsync is denied in Phase 0.1 -> wikify catches and shows PopupModal "Requests Failed".
    let wikify_item = snap_track
        .context_items
        .iter()
        .find(|i| i.ext_id == "wikify.js")
        .unwrap()
        .clone();
    manager.send(ExtensionCommand::TriggerContextMenu {
        ext_id: wikify_item.ext_id,
        id: wikify_item.id,
        uris: track_uris.clone(),
        context_uri: None,
    });
    assert!(
        wait_until(&manager, Duration::from_secs(2), || {
            manager.snapshot().active_modal.is_some()
        }),
        "wikify should gracefully display its fallback PopupModal when CosmosAsync is unmediated"
    );
    let modal = manager.snapshot().active_modal.clone().unwrap();
    assert_eq!(modal.ext_id, "wikify.js");
    assert_eq!(modal.title, "Requests Failed");

    // Triggering playNext on a TRACK -> actually works end-to-end via Platform.PlayerAPI.getQueue + Spicetify.addToQueue!
    let playnext_item = snap_track
        .context_items
        .iter()
        .find(|i| i.ext_id == "playNext.js")
        .unwrap()
        .clone();
    let _ = manager.drain_events();
    manager.send(ExtensionCommand::TriggerContextMenu {
        ext_id: playnext_item.ext_id,
        id: playnext_item.id,
        uris: track_uris.clone(),
        context_uri: None,
    });
    manager.flush(Duration::from_secs(2));
    let events = manager.drain_events();
    assert!(
        events.contains(&ExtensionHostEvent::PlayNext(track_uris.clone()))
            || events.contains(&ExtensionHostEvent::AddToQueue(track_uris)),
        "playNext.js should insert the selected track at front of queue (PlayNext), got {events:?}"
    );
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            ExtensionHostEvent::ShowNotification { message, is_error: false, .. }
                if message.contains("Added to Play Next")
        )),
        "playNext.js should emit success notification, got {events:?}"
    );
}

#[test]
fn unmodified_dom_extensions_project_into_semantic_vdom_anchors() {
    let ws = TempWorkspace::new("dom-extensions");
    ws.copy_fixture("queueTime.js");
    ws.copy_fixture("volumePercentage.js");

    let manager = ExtensionManager::start(ws.config(), None);
    let mut p = sample_player(
        "spotify:track:6666666666666666666666",
        "DOM Telemetry Track",
        240_000,
        false,
        false,
    );
    p.volume = 0.75;
    p.next_tracks.push(TrackSnapshot {
        kind: "track".into(),
        uri: "spotify:track:7777777777777777777777".into(),
        uid: "uid-q1".into(),
        name: "Queued Song".into(),
        duration_ms: 180_000,
        ..Default::default()
    });
    manager.send(ExtensionCommand::SyncPlayerState(p.clone()));

    assert!(
        wait_until(&manager, Duration::from_secs(2), || {
            let s = manager.snapshot();
            s.playbar_status_text
                .as_deref()
                .is_some_and(|t| t.contains("75%"))
        }),
        "volumePercentage.js should project 75% into semantic playbar anchor, got {:?}",
        manager.snapshot().playbar_status_text
    );

    // Changing volume updates the projected playbar status without DOM polling!
    p.volume = 0.4;
    manager.send(ExtensionCommand::SyncPlayerState(p));
    assert!(
        wait_until(&manager, Duration::from_secs(2), || {
            manager
                .snapshot()
                .playbar_status_text
                .as_deref()
                .is_some_and(|t| t.contains("40%"))
        }),
        "volumePercentage.js should reactively update to 40%, got {:?}",
        manager.snapshot().playbar_status_text
    );

    let snap = manager.snapshot();
    for ext in &snap.extensions {
        assert_eq!(ext.status, ExtensionStatus::Running, "ext {} crashed", ext.id);
    }
    let qt = snap.extensions.iter().find(|e| e.id == "queueTime.js").unwrap();
    assert!(
        qt.diagnostics.iter().any(|d| d.contains("dom_css_ignored")),
        "queueTime should record dom_css_ignored diagnostic: {:?}",
        qt.diagnostics
    );
}

#[test]
fn security_traps_block_credential_scraping_and_measure_heap_across_all_8_fixtures() {
    let ws = TempWorkspace::new("all-8-heap");
    for name in [
        "skipOrPlayLikedSongs.js",
        "seekSong.js",
        "wikify.js",
        "songstats.js",
        "featureshuffle.js",
        "playNext.js",
        "queueTime.js",
        "volumePercentage.js",
    ] {
        ws.copy_fixture(name);
    }

    let manager = ExtensionManager::start(ws.config(), None);
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:7777777777777777777777",
        "All-8 Benchmark Track",
        195_000,
        true,
        false,
    )));

    // Also load an inline probe mirroring playNext.js:33's exact token-scraping expression.
    manager.send(ExtensionCommand::LoadInline {
        ext_id: "token-probe".into(),
        source: r#"
            const leaked = Spicetify.Platform.AuthorizationAPI._tokenProvider._token.accessToken;
            if (leaked !== undefined) {
                throw new Error("SECURITY FAILURE: token leaked!");
            }
        "#
        .into(),
    });

    assert!(wait_until(&manager, Duration::from_secs(3), || {
        manager.snapshot().extensions.len() == 9
    }));

    let snap = manager.snapshot();
    let probe = snap
        .extensions
        .iter()
        .find(|e| e.id == "token-probe")
        .unwrap();
    assert_eq!(probe.status, ExtensionStatus::Running);
    assert!(
        probe
            .diagnostics
            .iter()
            .any(|d| d.contains("security:credential-access-denied")),
        "credential access trap must log security:credential-access-denied: {:?}",
        probe.diagnostics
    );

    let mut total_kib = 0.0_f64;
    for ext in &snap.extensions {
        if ext.id == "token-probe" {
            continue;
        }
        assert_eq!(ext.status, ExtensionStatus::Running, "ext {} not running", ext.id);
        let kib = ext.memory_bytes as f64 / 1024.0;
        total_kib += kib;
        assert!(
            ext.memory_bytes < 2 * 1024 * 1024,
            "extension {} exceeded 2 MiB heap ({:.1} KiB)",
            ext.id,
            kib
        );
    }
    eprintln!(
        "Measured QuickJS heap across 8 real unmodified MIT Spicetify extensions: {:.1} KiB total ({:.1} KiB avg)",
        total_kib,
        total_kib / 8.0
    );
    for ext in &snap.extensions {
        if ext.id != "token-probe" {
            eprintln!(
                "  - {:24} {:6.1} KiB | menus={} ctx={} keys={} timers={} missing_dom={}",
                ext.id,
                ext.memory_bytes as f64 / 1024.0,
                ext.menu_count,
                ext.context_menu_count,
                ext.shortcut_count,
                ext.active_timers,
                ext.missing_dom_selectors.len()
            );
        }
    }
}

#[test]
fn optional_external_official_cli_extensions_smoke_test() {
    let external_cli = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.join("spicetify-reference").join("cli").join("Extensions"));
    let Some(cli_dir) = external_cli.filter(|p| p.is_dir()) else {
        // External LGPL reference corpus is not present; skip cleanly.
        return;
    };

    let ws = TempWorkspace::new("official-cli");
    for name in [
        "autoSkipExplicit.js",
        "autoSkipVideo.js",
        "loopyLoop.js",
        "trashbin.js",
    ] {
        let src = cli_dir.join(name);
        if src.is_file() {
            std::fs::copy(&src, ws.extensions_dir().join(name)).expect("copy external cli ext");
        }
    }

    let manager = ExtensionManager::start(ws.config(), None);
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:8888888888888888888888",
        "Explicit Track",
        210_000,
        false,
        true,
    )));
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager.snapshot().extensions.len() >= 4
    }));

    let snap = manager.snapshot();
    for ext in &snap.extensions {
        assert_eq!(
            ext.status,
            ExtensionStatus::Running,
            "official cli extension {} faulted: {:?}",
            ext.id,
            ext.status
        );
        eprintln!(
            "  [official cli] {:20} {:6.1} KiB | menus={} ctx={} playbar={} missing_dom={}",
            ext.id,
            ext.memory_bytes as f64 / 1024.0,
            ext.menu_count,
            ext.context_menu_count,
            ext.playbar_count,
            ext.missing_dom_selectors.len()
        );
    }
}
