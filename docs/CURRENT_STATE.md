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
- [ ] **Milestone 3 — Embedded QuickJS Runtime (`rquickjs`), Sandbox & Spicetify APIs**
- [ ] **Milestone 4 — Native `egui` UI & `app.rs` Integration**
- [ ] **Milestone 5 — Optional WebView Investigation & Architecture Recommendation**
- [ ] **Milestone 6 — Unmodified Extension Testing, 0/1/5/10 Scaling Benchmarks & Final Docs**
