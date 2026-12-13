# Current Project State — Spotifast Phase 0.1 (Native Spicetify Compatibility)

- **Branch**: `exp/phase-0.1-spicetify-compat`
- **Upstream Base**: `crmne/spotifast` `main` @ `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17` (`v0.18.0`, MIT)
- **Last Updated**: 2026-12-13

## Completed Milestones

- [x] **Milestone 1 — Baseline Establishment & Benchmarks**
  - Cloned unmodified upstream Spotifast, preserved `main` at upstream HEAD, created branch `exp/phase-0.1-spicetify-compat`.
  - Built and verified unmodified Spotifast v0.18.0 (`39.55 MiB` stripped release demo binary).
  - Ran full baseline library tests (`1,942 passed`, `4 ignored`, `1 failed` due to sandboxed Explorer COM `E_NOTIMPL`).
  - Measured baseline startup (`566.34 ms` median), idle RAM (`113.43 MiB` WS / `111.90 MiB` Priv, `0.0%` CPU), active demo playback RAM (`117.85 MiB` WS / `115.08 MiB` Priv, `0.266%` CPU), and GPU telemetry (`docs/BASELINE_BENCHMARKS.md`, `docs/benchmarks/baseline.json`).
  - Added `GEMINI.md` and Phase 0.1 fork addendum in `AGENTS.md`.
- [x] **Milestone 2 — Spicetify Extension Dependency Analysis & Compatibility Matrix**
  - Audited **36 real Spicetify extensions** (10 official `spicetify/cli` + 26 community extensions across 10 repositories, excluding all ad-block/DRM-bypass scripts) using automated static extraction (`tools/analyze_spicetify_extensions.py`) + manual source code inspection.
  - Published `docs/COMPATIBILITY_MATRIX.md` and `docs/benchmarks/extension_analysis.json`: 18/36 (50.0%) fall into Tier A (Native Direct) or Tier B (Partial/Degraded Native) with zero Chromium/Electron engine; ranked API priority (`Player`, `Platform`, `showNotification`, `CosmosAsync`, `URI`, `LocalStorage`, `Locale`, `PopupModal`, `ContextMenu`, `Menu`, `SVGIcons`, `Queue`, `Topbar`, `Playbar`, `Mousetrap`, `Keyboard`, `Events`).
  - Documented real-world security rationale: e.g. `daksh2k/playNext.js:33` attempts direct OAuth token extraction (`AuthorizationAPI._tokenProvider._token.accessToken`), confirming necessity of hard credential traps.
- [x] **Milestone 3 — Embedded QuickJS Runtime (`rquickjs`), Sandbox & Spicetify APIs**
  - Evaluated QuickJS-NG (`rquickjs v0.15.0`), `boa_engine`, `deno_core`/V8, and Wasm-QuickJS in `docs/JS_ENGINE_EVALUATION.md`; added optional `rquickjs = "0.15"` behind Cargo feature `extensions` (default allocator without `rust-alloc`).
  - Implemented modular `src/extensions/` (`mod.rs`, `host.rs`, `security.rs`, `storage.rs`, `bootstrap.js`) with per-extension isolated `rquickjs::Runtime` + `Context` on dedicated worker thread `spotifast-ext-host`.
  - Enforced hard limits (8 MiB heap, 512 KiB stack, 50 ms sync interrupt watchdog, 64 timers/ext >= 10 ms interval, 2 MiB/ext & 8 MiB global LocalStorage quota, zero OS/FS/shell/process globals, credential denial trap, deny-by-default SSRF network guard).
  - Implemented `Spicetify.Player` (both `.data.item` & `.data.track` + events + transport/volume/seek/formatTime), `Queue`, `URI`, `LocalStorage`/`localStorage`, `ContextMenu`/`ContextMenuV2`, `Menu`, `Topbar.Button`, `Playbar.{Button, Widget}`, `PopupModal` (with virtual DOM form serialization), `showNotification`, `Events`, `Locale`, `Keyboard`/`Mousetrap`, `SVGIcons`, `Config`, `Tippy`, and safe `Platform` subset.
  - Verified all 5 unit & security sandbox tests pass (`0.11 s`, 0 warnings in `src/extensions/`).
- [x] **Milestone 4 — Native `egui` UI & `app.rs` Integration**
  - Implemented `src/ui/extensions.rs` providing purely generic native `egui` rendering for `Spicetify.Topbar.Button`, `Spicetify.Playbar.{Button, Widget}`, `Spicetify.Menu.{Item, SubMenu}`, `Spicetify.ContextMenu.{Item, SubMenu}` (two-stage URI-type pre-probe + async exact `shouldAdd` evaluation), `Spicetify.PopupModal` (text + generic virtual-DOM form controls: headings, paragraphs, buttons, checkboxes, text inputs, sliders, selects), `Spicetify.Mousetrap`/`Keyboard` shortcuts, and an interactive native **Extensions Manager** dialog (`Dialog::Extensions`) displaying enable/disable toggles, QuickJS heap KiB, timer/hook counts, missing DOM selectors, and diagnostics.
  - Added minimal `#[cfg(feature = "extensions")]` hooks across `src/model.rs`, `src/entrypoint.rs` (`--extensions-dir`, `SPOTIFAST_EXTENSIONS_DIR`, `--disable-extensions`), `src/app.rs` (`start_extensions`, throttled `sync_extensions` with zero idle wakeups, `ExtensionHostEvent` dispatch into existing `App` actions/toasts), and `src/ui/{mod,topbar,player_bar,widgets,dialogs,keys}.rs` while keeping `src/settings.rs` untouched and preserving zero-extension layout geometry identically.
  - Verified all Cargo feature builds (`extensions,demo`, `extensions`, `demo`) pass with 0 warnings in new code and all 7/7 extension + UI extension unit tests pass (`0.11 s`).
- [x] **Milestone 5 — Optional WebView Investigation & Architecture Recommendation**
  - Confirmed zero WebView/browser crates added to `Cargo.toml` in Phase 0.1.
  - Published `docs/WEBVIEW_EVALUATION.md` comparing (A) Pure Native `egui` + QuickJS-NG, (B) Hybrid `egui` + On-Demand Ephemeral Out-of-Process System WebView Helper (`spotifast-webview-host`) for Tier C React Custom Apps, and (C) Full Web-Based Main UI (rejected), citing real host measurements (`1,151.28 MiB` Edge WebView2 `158.0.4370.61` disk footprint vs `39.55 MiB` native Spotifast binary and ~300–500 KiB QuickJS heap/runtime).
  - Published `docs/ARCHITECTURE_RECOMMENDATION.md` defining prioritized Phase 0.2 (mediated token-free `CosmosAsync` proxy, declarative settings/modal bridge, hot-reload watcher, fine-grained queue actions) and gated Phase 0.3 (optional out-of-process WebView helper) milestones.
- [x] **Milestone 6 — Unmodified Extension Testing, 0/1/5/10 Scaling Benchmarks & Final Docs**
  - Staged 8 unmodified MIT-licensed Spicetify extensions byte-for-byte in `tests/fixtures/spicetify_extensions/` (`skipOrPlayLikedSongs.js`, `seekSong.js`, `wikify.js`, `songstats.js`, `featureshuffle.js`, `playNext.js`, `queueTime.js`, `volumePercentage.js`) and documented all upstream commits, SHA-256 digests, and MIT notices in `THIRD_PARTY_NOTICES.md`.
  - Implemented `tests/spicetify_compat_regression.rs` (7/7 passed in `0.07 s`), validating byte-for-byte SHA-256 integrity, end-to-end behavior of all 8 MIT extensions, real-world credential-scraping interception (`[security:credential-access-denied]`), per-extension QuickJS heap (`505.6 KiB` average), and an external smoke test across 4 official `spicetify/cli` extensions.
  - Built release binary (`41.17 MiB`, `+1.62 MiB` / `+4.09%` vs unmodified `39.55 MiB` baseline) and verified non-demo `--features extensions` release check.
  - Ran 0 / 1 / 5 / 10 enabled extension scaling benchmarks (`docs/benchmarks/scaling_results.json`, `docs/TESTING_AND_BENCHMARKS.md`): 0 extensions maintains `0.000%` idle CPU and baseline RAM (`113.13 MiB` WS); 10 extensions adds `+14.49 MiB` WS (`+10.21 MiB` Private) and keeps startup at `488.25 ms`.
  - Completed `docs/EXTENSION_RUNTIME_ARCHITECTURE.md`, `ROADMAP.md`, `README.md`, `AGENTS.md`, `GEMINI.md`, and updated `docs/JS_ENGINE_EVALUATION.md` with exact measured binary and QuickJS heap numbers.

## Phase 0.1 Status: Complete (`phase-0.1-final` @ `f862ace`)
All 6 Phase 0.1 milestones are implemented, verified, tagged (`phase-0.1-final`), and preserved with upstream `main` untouched at `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17`.

## Phase 0.2 Milestones (Advanced Native Spicetify Compatibility)

- [x] **Phase 0.2 Milestone 1 — Phase 0.1 Verification & Isolation Hardening**
  - Preserved `f862ace` as tag `phase-0.1-final` and backed up the Phase 0.1 release binary (`spotifast-phase-0.1-demo.exe`) for direct benchmarking.
  - Audited Phase 0.1 (`docs/PHASE_0_1_VERIFICATION.md`) and fixed 4 findings: strict per-extension `LocalStorage` namespace isolation (`namespaces[ext_id][key]`), true zero-wakeup `cmd_rx.recv()` idle blocking, bounded microtask (`4,096`/turn + `25 ms` deadline) & per-turn host event (`128`) caps, and `Object.freeze` hardening on `__spotifast_dispatch__` and `AuthorizationAPI`.
- [x] **Phase 0.2 Milestone 2 — Secure `CosmosAsync` & Mediated `GraphQL` Service**
  - Implemented `src/extensions/cosmos.rs` with strict Spotify Web API allowlist (GET/POST/PUT/DELETE where permitted), honest `403 compat:spotify-dev-mode-restricted` handling for deprecated/dev-mode endpoints (`/v1/audio-features`, `/v1/audio-analysis`, `/v1/recommendations`) without fabricating responses, read-only `sp://player/v2/main/queue` snapshot support, hard blocking of internal `spclient.wg.spotify.com`/`wg://`/`accounts.spotify.com`, per-extension & global token-bucket rate limits + concurrency caps, 1 MiB streaming response cap, 10 s timeout & cancellation on unload, and manual HTTP redirect validation with pre-hop DNS & IPv4/IPv6/IPv4-mapped-IPv6 SSRF protection.
  - Added per-extension permission manifests (`ExtensionPermission`, `parse_extension_metadata` in `src/extensions/security.rs`), asynchronous Promise-based `Spicetify.CosmosAsync` and mediated `Spicetify.GraphQL.{Definitions, Request}` in `src/extensions/bootstrap.js`, and explicit test-only `MockCosmosTransport` fixtures.
  - Verified 12/12 unit tests (`--lib extensions`) and 7/7 compatibility regression tests (`--test spicetify_compat_regression`) passing with 0 warnings in extension code.
- [x] **Phase 0.2 Milestone 3 — Extended Compatibility APIs & Semantic Virtual DOM Bridge**
  - Extended `Spicetify.Platform` (`PlayerAPI.{insertIntoQueue,clearQueue,removeFromQueue}`, `PlaybackAPI._events` `"volume"`, `LibraryAPI.{contains,getEvents}`, `PlaylistAPI` mediated via `CosmosAsync`, `History.{replace,goBack,goForward}` + `"appchange"`), `Spicetify.Queue` (`prevTracks`, `queueRevision`, multi-artist `artist_uri:1+`), `Spicetify.SettingsSection` (`spcr-settings` compatible declarative settings rendered in `Dialog::Extensions`), dynamic context-menu label refresh after `shouldAdd`, and diagnostic missing-API `Proxy` (`missing_apis`).
  - Built lightweight Semantic Virtual DOM Bridge (`src/extensions/bootstrap.js`, `src/ui/{extensions,player_bar,queue}.rs`, zero WebView/Chromium): stack-based HTML fragment parser, full CSS selector engine (`matches`/`closest`/`querySelectorAll`), bounded `MutationObserver`, active `PopupModal` DOM mounting + `<textarea>`/`<table>`/`.setting-row` native `egui` projection, semantic transport/volume/queue anchors (`Action::Previous` -> `[data-testid="control-button-skip-back"]`, `.main-nowPlayingBar-volumeBar` -> native playbar status, `#queue-panel`/`--queue-remaining` -> native queue header badge), and `document.styleSheets` `Palette` reflection.
  - Published `docs/VIRTUAL_DOM_EVALUATION.md`; verified 13/13 unit tests (`--lib extensions`) and 7/7 compatibility tests (`--test spicetify_compat_regression`) including live unmodified `volumePercentage.js` (`75%` -> `40%`) and `playNext.js` front-of-queue `PlayNext`.
- [ ] **Phase 0.2 Milestone 4 — Adaptive Timer Scheduler, Hot Reload, Safe Mode & Manager UI**
- [ ] **Phase 0.2 Milestone 5 — 29-Extension Unmodified Corpus & Adversarial Security Suite**
- [ ] **Phase 0.2 Milestone 6 — 0/1/5/10/20 Scaling & Soak Benchmarks, User Testing Guide & Final Docs**
