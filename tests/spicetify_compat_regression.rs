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

use spotifast::extensions::cosmos::{CosmosMethod, MockCosmosTransport};
use spotifast::extensions::security::{ExtensionPermission, NetworkPolicy, ResourceLimits};
use spotifast::extensions::{
    ArtistSnapshot, ExtensionCommand, ExtensionConfig, ExtensionHostEvent, ExtensionManager,
    ExtensionStatus, PlayerSnapshot, TrackSnapshot, VirtualFormWidget,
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

    fn copy_lgpl_fixture(&self, file_name: &str) {
        let src = lgpl_fixtures_dir().join(file_name);
        let dst = self.extensions_dir().join(file_name);
        std::fs::copy(&src, &dst)
            .unwrap_or_else(|e| panic!("copy lgpl fixture {} -> {}: {e}", src.display(), dst.display()));
    }

    fn config(&self) -> ExtensionConfig {
        self.config_with_mock(None)
    }

    fn config_with_mock(&self, mock: Option<std::sync::Arc<MockCosmosTransport>>) -> ExtensionConfig {
        ExtensionConfig {
            extensions_dir: self.extensions_dir(),
            registry_config_path: self.0.join("extensions.json"),
            storage_path: self.0.join("extensions_storage.json"),
            locale: "en".to_string(),
            limits: ResourceLimits::default(),
            network_policy: NetworkPolicy::DenyByDefault,
            safe_mode_override: false,
            cosmos_transport: mock
                .map(|m| m as std::sync::Arc<dyn spotifast::extensions::cosmos::CosmosTransport>),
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

fn lgpl_fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("spicetify_extensions_lgpl")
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

#[test]
fn fixtures_are_unmodified_upstream_sha256_all_29() {
    let mit_expected: &[(&str, &str)] = &[
        ("skipOrPlayLikedSongs.js", "8da01b8c59cdca580248368592d8d50c68d0c1da9ce1d8126123a6fbbf1f2c56"),
        ("seekSong.js", "fca3ad20a64a4a55d103c4b92a24f57d8c6b51a6debd8c69047346d33e9e2e67"),
        ("seekSongMyKeybinds.js", "bbe77e3b8dcd2eb6d95456f8a948187eff8546ed5563aa4cbec37a34a86f93b2"),
        ("playEnhancedSongs.js", "e6e15278b82f2ae46da66459b4a4ccda4aad6aa73538b13ab35f6efcaa7cb2f8"),
        ("sortByPlayCount.js", "e64d5fe0181f48a7f9457701c8a545269afb544a2fb385cec6c9bf279fbf9376"),
        ("sortByRating.js", "c8c99d40e8416a9b0eb16bd84fba64c0e34791876cbcad886db664c456391133"),
        ("spotifyBackup.js", "75562d4df29943bba87b965ecea5332f2883574637ef93f201ff3849ec538b24"),
        ("spotifyGenres.js", "eea8c5ac1b91f23f12453cb4c2bd65cc4fe86323512d7b151131054ed3869e21"),
        ("wikify.js", "25c3a3600d99cfcd79cf008573f20bc2a26b57305093d093107576a9bf781f75"),
        ("songstats.js", "b0e70ebf9479de1ed3c17c8addcc5b1f5ff6bda3b4dbea23fe8cd8eb2958f342"),
        ("featureshuffle.js", "c986c8cbe386ee047c3ec06c09b8bc41fdbd1fe0408b30f92030a69865fe5cb0"),
        ("formatColors.js", "3f1adb9b7751e7962e9c5b0011f1d2f788aaeb94c0d038f42cbb27e5e7fae863"),
        ("oldSidebar.js", "6dfbd54c7bc1ef08e59bfeacd92f46ee176390d9f496ab11e66bfd86d04f27d7"),
        ("phraseToPlaylist.js", "d20c71462f60f6e1e2d7c4eb122762b78b98915e18b0b5cf2f8c15aa893a015c"),
        ("writeify.js", "428f3aca28d168c2e7d9f79647c0646a98f15e5178dc142138f2265f2a595e22"),
        ("playNext.js", "feb22d110f8b018ae4484a3670945a16dd633512c877eff9824ac2a1556463a1"),
        ("volumePercentage.js", "6d7d77ee108b7fda99933f9f0843a45f632471d124f8aa52750d7272f6ff9011"),
        ("savePlaylists.js", "9eedf1bf5f0fb375ee8d2b019347b6620c490228994a641e7a97935a3e38dba4"),
        ("keyboardShortcutMy.js", "46dfc24c51b287c60f910863e788768f105c4a282cbe08c417e6d9f9c0dfaa39"),
        ("autoSkip.js", "fbcec374bbef4eaf66d9a197c6bd83df16795fc379e3318580913b9f9d384bf6"),
        ("queueTime.js", "35dd2c202241fc0d2750ebcdea19560936d4f204ece2d20da02833eb93ab73e5"),
        ("CoverAmbience.js", "20a0066e9f4bc2a653264e3504af45b5b85e51e35373f022effb29efa4d490d3"),
        ("getCanvas.js", "a5dcfb945bd0976e611a2a576b899d4fb0529945159db334adde9a3a4bf51d80"),
    ];
    for (file, expected) in mit_expected {
        assert_eq!(sha256_hex(&fixtures_dir().join(file)), *expected, "MIT fixture {file} hash mismatch");
    }

    let lgpl_expected: &[(&str, &str)] = &[
        ("autoSkipExplicit.js", "86793667d2ad8ab4461e553102f27edfca3ed51927aee9838a7f2e96b36dfe38"),
        ("autoSkipVideo.js", "bde4553b6303b17dd6ef17f22649bba977d14096fe8060204a0329a46afe3cb9"),
        ("trashbin.js", "8f3fe503226ba82b281c07d50a39b08a8f53ff8f5d0dd5e9476edd62c927e14c"),
        ("keyboardShortcut.js", "218da325d55f0f5f299083027d73f01e9152f137c1e85dfc23bd3846e4f2c87f"),
        ("loopyLoop.js", "4b5704b53b0f258ebfba4b553f18ebb0b0d4e822bd2d0b8fa77ea7af042bad9a"),
        ("shuffle+.js", "99d9a57f0c6878153e8aeaed30c879570e92e3096bdf8e389680db27fcc5f255"),
    ];
    assert!(lgpl_fixtures_dir().join("LICENSE").is_file(), "verbatim LGPL-2.1 LICENSE must accompany LGPL fixtures");
    for (file, expected) in lgpl_expected {
        assert_eq!(sha256_hex(&lgpl_fixtures_dir().join(file)), *expected, "LGPL fixture {file} hash mismatch");
    }
    assert_eq!(mit_expected.len() + lgpl_expected.len(), 29);
}

#[test]
fn live_unmodified_auto_skip_explicit_and_video_work_end_to_end() {
    let ws = TempWorkspace::new("live-autoskip");
    ws.copy_lgpl_fixture("autoSkipExplicit.js");
    ws.copy_lgpl_fixture("autoSkipVideo.js");

    let manager = ExtensionManager::start(ws.config(), None);
    // autoSkipExplicit.js registers 1 toggle menu item; autoSkipVideo.js is always active.
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager.snapshot().menu_items.len() == 1
    }));

    // Enable both toggles via Spicetify.Menu.Item
    for item in manager.snapshot().menu_items.clone() {
        manager.send(ExtensionCommand::TriggerMenu {
            ext_id: item.ext_id,
            id: item.id,
        });
    }
    manager.flush(Duration::from_secs(2));
    let _ = manager.drain_events();

    // 1. Clean audio track -> NOT skipped
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:clean11111111111111111",
        "Clean Track",
        180_000,
        false,
        false,
    )));
    manager.flush(Duration::from_secs(2));
    assert!(!manager.drain_events().contains(&ExtensionHostEvent::Next));

    // 2. Explicit track -> autoSkipExplicit triggers Next
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:expli11111111111111111",
        "Explicit Track",
        180_000,
        false,
        true,
    )));
    manager.flush(Duration::from_secs(2));
    assert!(
        manager.drain_events().contains(&ExtensionHostEvent::Next),
        "autoSkipExplicit.js must skip explicit track when enabled"
    );

    // 3. Video track -> autoSkipVideo triggers Next
    let mut vid = sample_player(
        "spotify:track:video11111111111111111",
        "Music Video",
        180_000,
        false,
        false,
    );
    vid.track.as_mut().unwrap().is_video = true;
    manager.send(ExtensionCommand::SyncPlayerState(vid));
    manager.flush(Duration::from_secs(2));
    assert!(
        manager.drain_events().contains(&ExtensionHostEvent::Next),
        "autoSkipVideo.js must skip video track when enabled"
    );
}

#[test]
fn live_unmodified_trashbin_bans_skips_and_respects_semantic_skip_back() {
    let ws = TempWorkspace::new("live-trashbin");
    ws.copy_lgpl_fixture("trashbin.js");

    let manager = ExtensionManager::start(ws.config(), None);
    let banned_uri = "spotify:track:trash00000000000000001";
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:oktrack000000000000001",
        "Normal Track",
        180_000,
        false,
        false,
    )));
    assert!(wait_until(&manager, Duration::from_secs(3), || {
        let s = manager.snapshot();
        !s.context_items.is_empty() && !s.menu_items.is_empty()
    }));

    // 1. Right-click target song -> Trashbin's "Throw to Trashbin" context menu item
    let snap = manager.snapshot();
    let ctx_item = snap.context_items[0].clone();
    manager.send(ExtensionCommand::TriggerContextMenu {
        ext_id: ctx_item.ext_id,
        id: ctx_item.id,
        uris: vec![banned_uri.into()],
        context_uri: None,
    });
    manager.flush(Duration::from_secs(2));
    let _ = manager.drain_events();

    // 2. Switching to the trashed track -> Trashbin automatically skips it!
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        banned_uri,
        "Trashed Song",
        200_000,
        false,
        false,
    )));
    manager.flush(Duration::from_secs(2));
    assert!(
        manager.drain_events().contains(&ExtensionHostEvent::Next),
        "trashbin.js should auto-skip a banned track"
    );

    // 3. Click native Previous (semantic skip-back anchor) before playing trashed track ->
    // trashbin.js sets userHitBack = true and does NOT auto-skip!
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:oktrack000000000000002",
        "Normal Track 2",
        180_000,
        false,
        false,
    )));
    manager.flush(Duration::from_secs(2));
    let _ = manager.drain_events();
    manager.send(ExtensionCommand::SemanticDomClick("control-button-skip-back".into()));
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        banned_uri,
        "Trashed Song",
        200_000,
        false,
        false,
    )));
    manager.flush(Duration::from_secs(2));
    assert!(
        !manager.drain_events().contains(&ExtensionHostEvent::Next),
        "trashbin.js must allow stepping back into a trashed track via semantic skip-back click"
    );

    // 4. Open Trashbin Settings modal via account menu -> renders native .setting-row controls!
    let menu = manager.snapshot().menu_items[0].clone();
    manager.send(ExtensionCommand::TriggerMenu {
        ext_id: menu.ext_id,
        id: menu.id,
    });
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager.snapshot().active_modal.is_some()
    }));
    let modal = manager.snapshot().active_modal.clone().unwrap();
    assert!(
        modal.widgets.iter().any(|w| matches!(w, VirtualFormWidget::Checkbox { .. })),
        "trashbin settings modal should project .setting-row switches: {:?}",
        modal.widgets
    );
}

#[test]
fn live_unmodified_writeify_and_format_colors_work_end_to_end() {
    let ws = TempWorkspace::new("live-writeify-colors");
    ws.copy_fixture("writeify.js");
    ws.copy_fixture("formatColors.js");

    let manager = ExtensionManager::start(ws.config(), None);
    let mut p = sample_player(
        "spotify:track:note000000000000000001",
        "Noteworthy Song",
        200_000,
        false,
        false,
    );
    p.theme_colors.insert("--spice-accent".into(), "#1ed760".into());
    manager.send(ExtensionCommand::SyncPlayerState(p));

    assert!(wait_until(&manager, Duration::from_secs(2), || {
        let s = manager.snapshot();
        !s.context_items.is_empty() && !s.topbar_buttons.is_empty()
    }));

    // 1. Trigger formatColors.js Topbar button -> copies formatted CSS & opens modal
    let tb = manager
        .snapshot()
        .topbar_buttons
        .iter()
        .find(|b| b.ext_id == "formatColors.js")
        .unwrap()
        .clone();
    manager.send(ExtensionCommand::TriggerTopbar {
        ext_id: tb.ext_id,
        id: tb.id,
    });
    manager.flush(Duration::from_secs(2));
    let evs = manager.drain_events();
    assert!(
        evs.iter().any(|e| matches!(e, ExtensionHostEvent::CopyToClipboard(s) if s.contains("accent") && s.contains("1ed760"))),
        "formatColors.js should copy active palette colors to clipboard, got {evs:?}"
    );
    assert_eq!(
        manager.snapshot().active_modal.as_ref().map(|m| m.title.as_str()),
        Some("Formatted Colors")
    );
    manager.send(ExtensionCommand::CloseModal);

    // 2. Trigger writeify.js "Add Note" context menu -> edit textarea -> click Save -> persists!
    let w_ctx = manager
        .snapshot()
        .context_items
        .iter()
        .find(|c| c.ext_id == "writeify.js")
        .unwrap()
        .clone();
    manager.send(ExtensionCommand::TriggerContextMenu {
        ext_id: w_ctx.ext_id.clone(),
        id: w_ctx.id,
        uris: vec!["spotify:track:note000000000000000001".into()],
        context_uri: None,
    });
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager
            .snapshot()
            .active_modal
            .as_ref()
            .is_some_and(|m| m.title == "Song Notes")
    }));
    let modal = manager.snapshot().active_modal.clone().unwrap();
    let textarea_id = modal
        .widgets
        .iter()
        .find_map(|w| match w {
            VirtualFormWidget::TextInput { node_id, multiline: true, .. } => Some(*node_id),
            _ => None,
        })
        .expect("writeify should project multiline textarea");
    let save_id = modal
        .widgets
        .iter()
        .find_map(|w| match w {
            VirtualFormWidget::Button { node_id, label, .. } if label == "Save" => Some(*node_id),
            _ => None,
        })
        .expect("writeify should project Save button");

    manager.send(ExtensionCommand::TriggerModalWidget {
        ext_id: "writeify.js".into(),
        node_id: textarea_id,
        kind: "value".into(),
        payload_json: r#"{"value":"Great bassline at 1:20"}"#.into(),
    });
    manager.send(ExtensionCommand::TriggerModalWidget {
        ext_id: "writeify.js".into(),
        node_id: save_id,
        kind: "click".into(),
        payload_json: "{}".into(),
    });
    manager.flush(Duration::from_secs(2));
    assert!(
        manager.snapshot().active_modal.is_none(),
        "writeify Save should hide modal after persisting note"
    );

    // Re-open note for same track -> verify persisted text is loaded back into textarea
    manager.send(ExtensionCommand::TriggerContextMenu {
        ext_id: w_ctx.ext_id,
        id: w_ctx.id,
        uris: vec!["spotify:track:note000000000000000001".into()],
        context_uri: None,
    });
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager
            .snapshot()
            .active_modal
            .as_ref()
            .is_some_and(|m| m.title == "Song Notes")
    }));
    let reopened = manager.snapshot().active_modal.clone().unwrap();
    assert!(
        reopened.widgets.iter().any(|w| matches!(
            w,
            VirtualFormWidget::TextInput { value, .. } if value == "Great bassline at 1:20"
        )),
        "writeify should reload persisted note, got {:?}",
        reopened.widgets
    );
}

#[test]
fn live_unmodified_queue_time_and_keybind_extensions_work() {
    let ws = TempWorkspace::new("live-qt-keys");
    ws.copy_fixture("queueTime.js");
    ws.copy_fixture("seekSongMyKeybinds.js");
    ws.copy_lgpl_fixture("keyboardShortcut.js");
    ws.copy_fixture("keyboardShortcutMy.js");

    let manager = ExtensionManager::start(ws.config(), None);
    let mut p = sample_player(
        "spotify:track:qt11111111111111111111",
        "Current Track",
        240_000,
        false,
        false,
    );
    p.position_ms = 60_000;
    p.next_tracks.push(TrackSnapshot {
        kind: "track".into(),
        uri: "spotify:track:qt22222222222222222222".into(),
        uid: "qt2".into(),
        name: "Next Song".into(),
        duration_ms: 180_000,
        ..Default::default()
    });
    manager.send(ExtensionCommand::SyncPlayerState(p));

    // queueTime.js updates --queue-remaining on its 1s interval -> projects into queue_header_badge
    assert!(
        wait_until(&manager, Duration::from_secs(3), || {
            manager
                .snapshot()
                .queue_header_badge
                .as_deref()
                .is_some_and(|b| b.contains("Remaining"))
        }),
        "queueTime.js should project remaining queue time into queue_header_badge, got {:?}",
        manager.snapshot().queue_header_badge
    );

    let snap = manager.snapshot();
    assert!(
        snap.shortcuts.len() >= 10,
        "keyboardShortcut + seekSongMyKeybinds should register native Mousetrap shortcuts, got {:?}",
        snap.shortcuts.keys().collect::<Vec<_>>()
    );
}

#[test]
fn live_unmodified_remaining_extensions_classify_honestly_without_crashing() {
    let ws = TempWorkspace::new("live-classify-remaining");
    for mit in [
        "playEnhancedSongs.js",
        "sortByPlayCount.js",
        "sortByRating.js",
        "spotifyBackup.js",
        "spotifyGenres.js",
        "oldSidebar.js",
        "phraseToPlaylist.js",
        "savePlaylists.js",
        "autoSkip.js",
        "CoverAmbience.js",
        "getCanvas.js",
    ] {
        ws.copy_fixture(mit);
    }
    for lgpl in ["loopyLoop.js", "shuffle+.js"] {
        ws.copy_lgpl_fixture(lgpl);
    }

    let manager = ExtensionManager::start(ws.config(), None);
    manager.send(ExtensionCommand::SyncPlayerState(sample_player(
        "spotify:track:cls0000000000000000001",
        "Classification Track",
        200_000,
        false,
        false,
    )));
    std::thread::sleep(Duration::from_millis(300));
    assert!(manager.flush(Duration::from_secs(3)));

    let snap = manager.snapshot();
    assert_eq!(snap.extensions.len(), 13);
    for ext in &snap.extensions {
        // None may be Quarantined or crash the host; they must either run with diagnostics or auto-suspend cleanly.
        assert!(
            !matches!(ext.status, ExtensionStatus::Quarantined(_)),
            "extension {} unexpectedly quarantined: {:?}",
            ext.id,
            ext.status
        );
    }
    // React-dependent extensions (e.g. autoSkip.js / phraseToPlaylist.js) record missing_apis or missing_dom_selectors
    let react_ext = snap.extensions.iter().find(|e| e.id == "autoSkip.js").unwrap();
    assert!(
        !react_ext.missing_apis.is_empty() || !react_ext.missing_dom_selectors.is_empty(),
        "autoSkip.js should record missing React/DOM diagnostics: apis={:?} dom={:?}",
        react_ext.missing_apis,
        react_ext.missing_dom_selectors
    );
}

#[test]
fn mock_backed_wikify_respects_host_permission_and_displays_extract() {
    let ws = TempWorkspace::new("mock-wikify");
    ws.copy_fixture("wikify.js");

    let mock = MockCosmosTransport::new(false);
    mock.add_json(
        CosmosMethod::Get,
        "/v1/tracks/wiki111111111111111111",
        r#"{"id":"wiki111111111111111111","name":"Bohemian Rhapsody","artists":[{"name":"Queen"}]}"#,
    );
    mock.add_json(
        CosmosMethod::Get,
        "https://en.wikipedia.org/w/api.php",
        r#"{"query":{"pages":{"42":{"extract":"Bohemian Rhapsody is a song by the British rock band Queen."}}}}"#,
    );

    let manager = ExtensionManager::start(ws.config_with_mock(Some(mock)), None);
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager.snapshot().context_items.len() == 1
    }));
    let ctx = manager.snapshot().context_items[0].clone();

    // 1. Before granting en.wikipedia.org -> permission denied -> wikify shows Requests Failed modal
    manager.send(ExtensionCommand::TriggerContextMenu {
        ext_id: ctx.ext_id.clone(),
        id: ctx.id,
        uris: vec!["spotify:track:wiki111111111111111111".into()],
        context_uri: None,
    });
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager
            .snapshot()
            .active_modal
            .as_ref()
            .is_some_and(|m| m.title == "Requests Failed")
    }));
    let desc = manager.snapshot().extensions[0].clone();
    assert!(
        desc.requested_permissions
            .contains(&ExtensionPermission::ExternalHttps("en.wikipedia.org".into()).as_key()),
        "wikify should surface requested en.wikipedia.org permission: {:?}",
        desc.requested_permissions
    );

    // 2. Grant external host permission -> wikify fetches mocked Wikipedia extract & displays it!
    manager.send(ExtensionCommand::SetPermission {
        ext_id: "wikify.js".into(),
        permission: ExtensionPermission::ExternalHttps("en.wikipedia.org".into()).as_key(),
        granted: true,
    });
    manager.send(ExtensionCommand::CloseModal);
    manager.send(ExtensionCommand::TriggerContextMenu {
        ext_id: ctx.ext_id,
        id: ctx.id,
        uris: vec!["spotify:track:wiki111111111111111111".into()],
        context_uri: None,
    });
    assert!(wait_until(&manager, Duration::from_secs(2), || {
        manager
            .snapshot()
            .active_modal
            .as_ref()
            .is_some_and(|m| m.title == "WikiFy for Track" && m.body_text.contains("Queen"))
    }));
}

#[test]
fn mock_backed_songstats_dev_mode_vs_controlled_fixture_table() {
    // Part A: Strict Spotify Development Mode policy (allow_dev_mode_fixtures = false) ->
    // /v1/audio-features honestly rejected with compat:spotify-dev-mode-restricted!
    let ws_strict = TempWorkspace::new("mock-songstats-strict");
    ws_strict.copy_fixture("songstats.js");
    let strict_mock = MockCosmosTransport::new(false);
    let mgr_strict = ExtensionManager::start(ws_strict.config_with_mock(Some(strict_mock)), None);
    assert!(wait_until(&mgr_strict, Duration::from_secs(2), || {
        mgr_strict.snapshot().context_items.len() == 1
    }));
    let ctx = mgr_strict.snapshot().context_items[0].clone();
    mgr_strict.send(ExtensionCommand::TriggerContextMenu {
        ext_id: ctx.ext_id,
        id: ctx.id,
        uris: vec!["spotify:track:stat111111111111111111".into()],
        context_uri: None,
    });
    assert!(wait_until(&mgr_strict, Duration::from_secs(2), || {
        mgr_strict.snapshot().extensions[0]
            .diagnostics
            .iter()
            .any(|d| d.contains("compat:spotify-dev-mode-restricted"))
    }));

    // Part B: Controlled test fixture (allow_dev_mode_fixtures = true) ->
    // unmodified songstats.js renders a full multi-row native VirtualFormWidget::Table!
    let ws_fix = TempWorkspace::new("mock-songstats-fixture");
    ws_fix.copy_fixture("songstats.js");
    let fix_mock = MockCosmosTransport::new(true);
    fix_mock.add_json(
        CosmosMethod::Get,
        "/v1/audio-features/stat111111111111111111",
        r#"{"danceability":0.74,"energy":0.82,"key":2,"loudness":-5.4,"speechiness":0.06,"acousticness":0.12,"instrumentalness":0.01,"liveness":0.18,"valence":0.67,"tempo":122.5}"#,
    );
    fix_mock.add_json(
        CosmosMethod::Get,
        "/v1/tracks/stat111111111111111111",
        r#"{"id":"stat111111111111111111","popularity":88,"album":{"id":"alb999","release_date":"2022-01-14"},"artists":[{"id":"art999"}]}"#,
    );
    fix_mock.add_json(
        CosmosMethod::Get,
        "/v1/albums/alb999",
        r#"{"id":"alb999","label":"Ninja Tune","genres":["electronic","downtempo"]}"#,
    );
    fix_mock.add_json(
        CosmosMethod::Get,
        "/v1/artists/art999",
        r#"{"id":"art999","genres":["electronic"]}"#,
    );

    let mgr_fix = ExtensionManager::start(ws_fix.config_with_mock(Some(fix_mock)), None);
    assert!(wait_until(&mgr_fix, Duration::from_secs(2), || {
        mgr_fix.snapshot().context_items.len() == 1
    }));
    let ctx2 = mgr_fix.snapshot().context_items[0].clone();
    mgr_fix.send(ExtensionCommand::TriggerContextMenu {
        ext_id: ctx2.ext_id,
        id: ctx2.id,
        uris: vec!["spotify:track:stat111111111111111111".into()],
        context_uri: None,
    });
    assert!(wait_until(&mgr_fix, Duration::from_secs(2), || {
        mgr_fix
            .snapshot()
            .active_modal
            .as_ref()
            .is_some_and(|m| m.title == "Song Stats")
    }));
    let modal = mgr_fix.snapshot().active_modal.clone().unwrap();
    let table_rows = modal.widgets.iter().find_map(|w| match w {
        VirtualFormWidget::Table { rows, .. } => Some(rows.clone()),
        _ => None,
    });
    let rows = table_rows.expect("songstats.js should project .stats-table into native Table widget");
    assert!(rows.len() >= 10, "expected >= 10 stat rows, got {}", rows.len());
    assert!(
        rows.iter().any(|r| r.iter().any(|c| c.contains("Ninja Tune"))),
        "table should display mocked record label Ninja Tune: {rows:?}"
    );
}

#[test]
fn mock_backed_featureshuffle_and_playnext_album_lookup() {
    let ws = TempWorkspace::new("mock-fs-playnext");
    ws.copy_fixture("featureshuffle.js");
    ws.copy_fixture("playNext.js");

    let mock = MockCosmosTransport::new(true);
    mock.add_json(
        CosmosMethod::Get,
        "/v1/albums/alb123456789012345678/tracks",
        r#"{"items":[{"uri":"spotify:track:t_alb_1","name":"Track 1","duration_ms":180000},{"uri":"spotify:track:t_alb_2","name":"Track 2","duration_ms":190000}]}"#,
    );
    mock.add_json(
        CosmosMethod::Get,
        "/v1/albums/alb123456789012345678",
        r#"{"tracks":{"items":[{"uri":"spotify:track:t_alb_1"},{"uri":"spotify:track:t_alb_2"}]}}"#,
    );
    mock.add_json(
        CosmosMethod::Get,
        "/v1/playlists/pl12345678901234567890/tracks",
        r#"{"items":[{"track":{"uri":"spotify:track:t_pl_1","name":"P1"}},{"track":{"uri":"spotify:track:t_pl_2","name":"P2"}}]}"#,
    );
    mock.add_json(
        CosmosMethod::Get,
        "/v1/audio-features",
        r#"{"audio_features":[{"id":"t_pl_1","danceability":0.8,"energy":0.8,"tempo":120,"valence":0.7}]}"#,
    );

    let mgr = ExtensionManager::start(ws.config_with_mock(Some(mock)), None);
    let mut p = sample_player(
        "spotify:track:cur0000000000000000001",
        "Playing Now",
        200_000,
        false,
        false,
    );
    p.next_tracks.push(TrackSnapshot {
        kind: "track".into(),
        uri: "spotify:track:existingq0000000000001".into(),
        uid: "existingq-uid".into(),
        name: "Existing Queued".into(),
        duration_ms: 180_000,
        ..Default::default()
    });
    mgr.send(ExtensionCommand::SyncPlayerState(p));
    assert!(wait_until(&mgr, Duration::from_secs(2), || {
        mgr.snapshot().context_items.len() == 2
    }));

    let pn = mgr
        .snapshot()
        .context_items
        .iter()
        .find(|c| c.ext_id == "playNext.js")
        .unwrap()
        .clone();
    mgr.send(ExtensionCommand::TriggerContextMenu {
        ext_id: pn.ext_id,
        id: pn.id,
        uris: vec!["spotify:album:alb123456789012345678".into()],
        context_uri: None,
    });
    assert!(wait_until(&mgr, Duration::from_secs(2), || {
        let evs = mgr.drain_events();
        evs.iter().any(|e| matches!(e, ExtensionHostEvent::PlayNext(u) if u.len() == 2))
    }));
}

/// Optional empirical compatibility probe for external Phase 0.3 reference bundles
/// (AGPL-3.0 / unlicensed upstream projects stored strictly outside Spotifast's git
/// tree in `../spicetify-reference/`). Never embeds or copies external code into the
/// repository; records actual QuickJS + Semantic VDOM execution outcomes without
/// crashing or leaking host memory.
#[test]
fn optional_external_phase_0_3_liquid_lyrics_and_liquify_probe() {
    let ref_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("spicetify-reference");
    let targets = [
        ("nmw-liquid-lyrics.js", ref_root.join("nmw-liquid-lyrics/liquid-lyrics.js")),
        (
            "abir-liquid-lyrics.js",
            ref_root.join("abir-liquid-lyrics/Extension/Build/liquid-lyrics.js"),
        ),
        ("nmw-liquify-theme.js", ref_root.join("nmw-liquify/theme.js")),
        ("spotify-lyrics.js", ref_root.join("spotify-lyrics/lyrics.js")),
    ];
    let present: Vec<_> = targets.into_iter().filter(|(_, p)| p.is_file()).collect();
    if present.is_empty() {
        return;
    }

    for (name, path) in present {
        let ws = TempWorkspace::new(&format!("probe-{}", name.trim_end_matches(".js")));
        std::fs::copy(&path, ws.extensions_dir().join(name)).unwrap();

        let mgr = ExtensionManager::start(ws.config(), None);
        mgr.send(ExtensionCommand::SyncPlayerState(sample_player(
            "spotify:track:probe00000000000000001",
            "Probe Song",
            210_000,
            false,
            false,
        )));
        mgr.flush(Duration::from_secs(3));
        // Let initial timers/microtasks run briefly to observe real DOM/API probes.
        std::thread::sleep(Duration::from_millis(250));
        mgr.flush(Duration::from_secs(2));

        let snap = mgr.snapshot();
        let ext = snap
            .extensions
            .iter()
            .find(|e| e.id == name)
            .expect("probe extension registered");
        println!(
            "PHASE_0_3_PROBE {name}: bytes={} status={:?} mem={}B timers={} backed_off={} menus={} playbar={} topbar={} missing_apis={:?} missing_dom={:?} diags={:?} logs_tail={:?}",
            path.metadata().map(|m| m.len()).unwrap_or(0),
            ext.status,
            ext.memory_bytes,
            ext.active_timers,
            ext.backed_off_timers,
            ext.menu_count,
            ext.playbar_count,
            ext.topbar_count,
            ext.missing_apis,
            ext.missing_dom_selectors,
            ext.diagnostics,
            ext.console_tail.iter().rev().take(6).collect::<Vec<_>>(),
        );
        // Sandbox must stay safe and bounded regardless of extension incompatibility.
        assert!(ext.memory_bytes <= 8 * 1024 * 1024);
    }
}
