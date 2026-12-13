# Roadmap — Spotifast Native Spicetify Compatibility

This document tracks the phased plan for introducing reusable, native Spicetify extension compatibility to Spotifast without sacrificing native performance, security, or upstream `crmne/spotifast` mergeability.

---

## Phase 0.1 — Native Spicetify Compatibility Prototype *(Completed)*

- [x] **Baseline & Reproducible Benchmarks**: Clone upstream `crmne/spotifast` (`v0.18.0` @ `f2c2d40a`), preserve `main` untouched, build unmodified release binary, run full unit test suite, and benchmark startup, idle RAM/CPU/GPU, and active demo playback (`docs/BASELINE_BENCHMARKS.md`).
- [x] **36-Extension Dependency Audit**: Analyze 36 real Spicetify extensions (10 official + 26 community) and publish compatibility tiers and API priority matrix (`docs/COMPATIBILITY_MATRIX.md`).
- [x] **Sandboxed QuickJS-NG Runtime**: Evaluate embedded JS engines (`docs/JS_ENGINE_EVALUATION.md`), implement per-extension isolated `rquickjs 0.15` host (`src/extensions/`) with hard heap/stack/CPU/timer/storage/credential/SSRF boundaries, and expose core `Spicetify.*` APIs.
- [x] **Native `egui` UI Integration**: Implement generic `src/ui/extensions.rs` surfaces (Topbar, Playbar, Account Menu, Right-Click Context Menus, `PopupModal` + virtual-DOM forms, `Mousetrap` shortcuts, Extensions Manager dialog) with zero layout change when 0 extensions are enabled.
- [x] **Optional WebView Evaluation**: Evaluate Pure Native vs On-Demand Ephemeral Out-of-Process System WebView vs Full Web UI (`docs/WEBVIEW_EVALUATION.md`, `docs/ARCHITECTURE_RECOMMENDATION.md`) without adding any permanent browser process.
- [x] **Unmodified Extension Verification & Scaling Benchmarks**: Verify 8 unmodified MIT-licensed Spicetify extensions (+ 4 external official CLI smoke tests) with automated SHA-256 regression tests (`tests/spicetify_compat_regression.rs`) and measure real 0 / 1 / 5 / 10 extension overhead (`docs/TESTING_AND_BENCHMARKS.md`).

---

## Phase 0.2 — Advanced Native Spicetify Compatibility *(Completed)*

- [x] **Phase 0.1 Verification & Isolation Hardening**: Audited Phase 0.1 (`docs/PHASE_0_1_VERIFICATION.md`), partitioned `LocalStorage` strictly per extension (`namespaces[ext_id][key]`), replaced `250 ms` idle polling with zero-wakeup `cmd_rx.recv()`, added microtask/Promise storm & event flood caps (`4,096`/turn + `25 ms` deadline + `128` events/turn), and froze dispatch & credential surfaces.
- [x] **Capability-Scoped `CosmosAsync` & Mediated `GraphQL` (`src/extensions/cosmos.rs`)**: Asynchronous `GET`/`POST`/`PUT`/`DELETE` over allowlisted Spotify Web API paths & explicit external HTTPS permissions, token-bucket rate limits & concurrency caps, `1 MiB` streaming body limit, `10 s` timeout/cancellation, DNS + manual redirect SSRF blocking, zero OAuth token exposure, and honest `403 compat:spotify-dev-mode-restricted` responses.
- [x] **Extended APIs & Semantic Virtual DOM Bridge (`docs/VIRTUAL_DOM_EVALUATION.md`)**: `Platform.{PlayerAPI,PlaybackAPI,LibraryAPI,PlaylistAPI,History}`, `SettingsSection` (`spcr-settings`), `PopupModal` (`<textarea>`, `<table>`/`.stats-table` -> `egui::Grid`, `.setting-row`), bounded `MutationObserver`, semantic transport/volume/queue anchors, `document.styleSheets` `Palette` reflection, and missing-API diagnostic proxy — zero WebView/Electron.
- [x] **Adaptive Timer Scheduling, Hot Reload, Safe Mode & Manager UI**: Eliminated idle timer `egui` repaints, added bounded exponential backoff (`<= 30 s`) & optional auto-suspension (`SuspendedIncompatible`), per-extension CPU/Heap telemetry, debounced `notify` hot reload, `--extensions-safe-mode` + boot crash sentinel, and local `.js` installer (`Install .js…`) with explicit User Approval UI.
- [x] **29-Extension Unmodified Corpus & 9-Vector Adversarial Security Suite**: Verified 29 unmodified extensions (23 MIT + 6 segregated LGPL-2.1 test fixtures; **10 Fully Functional + 5 Partially Functional = 15/29**) and all 9 adversarial security vectors (`docs/COMPATIBILITY_MATRIX.md`, `docs/SECURITY_REVIEW.md`).
- [x] **0/1/5/10/20 Scaling & Soak Benchmarks + Release Build**: Verified `0.065%` median idle CPU at 10 compatible extensions (`0.000%` over 45 s soak) and `0.051%` median / `0.384%` p95 on the Phase 0.1 10-mixed set (`docs/PHASE_0_2_BENCHMARKS.md`, `docs/USER_TESTING_GUIDE.md`).

---

## Phase 0.3 — Optional On-Demand WebView Helper & Live Spotify API Mediator *(Future / Gated)*

- [ ] **Authenticated Live Rust `SpotifyMediatorFn` Wiring**: Wire Spotifast's existing Rust `ApiClient` into `LiveCosmosTransport` for authenticated allowlisted read/write catalog/playlist calls (still never exposing OAuth tokens to JS and honoring Spotify Dev Mode restrictions) plus `reqwest::ClientBuilder::resolve(...)` IP pinning to close the DNS rebinding TOCTOU window.
- [ ] **Optional Separate Opt-In Helper Binary (`spotifast-webview-host`)**: Spawn an isolated system WebView (`WebView2` / `WKWebView` / `WebKitGTK`) child process *only* when a user opens a React Custom App (e.g. `spicetify-marketplace`, `lyrics-plus`), communicating over local authenticated JSON-RPC without credentials.
- [ ] **Strict Benchmark Acceptance Gates**:
  - 0 MiB main-process RAM delta and < 5 ms startup delta when no Custom App is open.
  - 100% of helper process RSS reclaimed immediately upon closing the Custom App window.

---

## Upstream Sync & Compliance Policy (All Phases)

- **Upstream Rebase Hygiene**: Keep `main` tracking `crmne/spotifast`; keep extension code behind `#[cfg(feature = "extensions")]` in `src/extensions/` and `src/ui/extensions.rs`; never modify `src/settings.rs` or break upstream CI policy checks.
- **No Public Release Before Legal Review**: Do not distribute public binaries or publish an official extension store before completing a Spotify Developer Terms and third-party licensing review.
- **Zero Bypass Policy**: Never support ad-blockers, Premium/DRM bypasses, stream downloaders, or credential extraction.
