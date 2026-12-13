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
- [ ] **Milestone 6 — Unmodified Extension Testing, 0/1/5/10 Scaling Benchmarks & Final Docs**
