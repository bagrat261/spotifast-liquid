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

## Phase 0.2 — Mediated Web API Proxy & Native Settings Ecosystem *(Recommended Next)*

- [ ] **Capability-Scoped `CosmosAsync` / `GraphQL` Proxy**: Route approved Spotify metadata, audio-features, library, and playlist endpoints through Spotifast's existing Rust `ApiClient` on Tokio without ever exposing OAuth bearer tokens to JS.
- [ ] **Per-Extension Permission Manifest & Consent UI**: Allow users to explicitly grant/revoke network domains (e.g., `*.wikipedia.org`, `api.lrclib.net`) and playback/playlist write scopes in `Dialog::Extensions`, while preserving SSRF IP/DNS blocking in Rust.
- [ ] **Declarative Settings & Richer Modal Bridge**: Add native `Spicetify.SettingsSection` (`spcr-settings`-compatible) support and structured table/key-value rendering in `PopupModal` (unlocking `songstats`, `wikify`, and extension settings screens cleanly in `egui`).
- [ ] **Fine-Grained Queue & Library Integration**: Connect `Platform.PlayerAPI.insertIntoQueue` directly to Spotifast's local `Action::PlayNext` (insert-at-head) and live queue/liked-songs synchronization.
- [ ] **Hot-Reload File Watcher**: Debounced reload of `<dirs.config>/extensions/*.js` on save for rapid extension authoring.

---

## Phase 0.3 — Optional On-Demand WebView Helper for React Custom Apps *(Gated by Benchmarks)*

- [ ] **Separate Opt-In Helper Binary (`spotifast-webview-host`)**: Spawn an isolated system WebView (`WebView2` / `WKWebView` / `WebKitGTK`) child process *only* when a user opens a React Custom App (e.g. `spicetify-marketplace`, `lyrics-plus`), communicating over local authenticated JSON-RPC without credentials.
- [ ] **Strict Benchmark Acceptance Gates**:
  - 0 MiB main-process RAM delta and < 5 ms startup delta when no Custom App is open.
  - 100% of helper process RSS reclaimed immediately upon closing the Custom App window.

---

## Upstream Sync & Compliance Policy (All Phases)

- **Upstream Rebase Hygiene**: Keep `main` tracking `crmne/spotifast`; keep extension code behind `#[cfg(feature = "extensions")]` in `src/extensions/` and `src/ui/extensions.rs`; never modify `src/settings.rs` or break upstream CI policy checks.
- **No Public Release Before Legal Review**: Do not distribute public binaries or publish an official extension store before completing a Spotify Developer Terms and third-party licensing review.
- **Zero Bypass Policy**: Never support ad-blockers, Premium/DRM bypasses, stream downloaders, or credential extraction.
