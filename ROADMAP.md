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

## Phase 0.3 — Advanced Lyrics, Liquid Glass & Extension Compatibility *(Completed)*

- [x] **DNS-Pinning Security Hardening & AGPL/MIT License Audit**: Closed the Phase 0.2 DNS-rebinding/TOCTOU window via hop-scoped `SocketAddr` pinning (`reqwest::ClientBuilder::resolve_to_addrs` + `.no_proxy()` + full `rustls` TLS verification) and hardened IPv6 SSRF validation (NAT64, 6to4, IPv4-compatible, site-local, documentation, discard); audited `NMWplays/Liquid-Lyrics`, `NMWplays/Liquify`, `abirwalker/liquid-lyrics`, `Spikerko/spicy-lyrics`, `superhe11/SpotifyLyrics`, `spicetify/cli` (`lyrics-plus`), and `spicetify/marketplace` (`docs/PHASE_0_3_LICENSE_AUDIT.md`, `docs/LIQUID_LYRICS_AND_THEMES_ANALYSIS.md`, `docs/SECURITY_REVIEW.md`).
- [x] **Universal Clean-Room Native Lyrics Engine (`src/lyrics_engine/`)**: Provider-independent MIT engine supporting Plain, Line-synced, Word-synced, and Syllable-synced timing; TTML (duets, background vocals, transliteration), Enhanced LRC, LRC, and plain-text parsing without ever fabricating word timestamps; pure-Rust Korean Revised Romanization, Japanese Hepburn + furigana, Chinese Pinyin, Cyrillic transliteration, RTL (`crate::bidi`); bounded LRU memory (`64` / `4 MiB`) + disk (`256` / `16 MiB`) caches; user `.ttml`/`.elrc`/`.lrc` import & timing offsets; `PlaybackClock`; and immediate `AbortHandle` track-change cancellation.
- [x] **Native Advanced Karaoke Renderer & GPU Fluid Album-Art Shader (`src/ui/advanced_lyrics.rs`, `src/ui/liquid_shader.rs`)**: Apple Music-inspired optional karaoke mode preserving classic lyrics and MilkDrop: progressive word/syllable highlight, critically-damped spring scroll, dynamic album-art OpenGL fragment shader (`egui_glow`, zero CPU blur, zero new crates), Fullscreen/Cinema/expandable Sidebar views, click-to-seek, floating controls, furigana/romanization, `30/60/120/144/240 FPS` caps, Low-Power mode, and verified `0.000%` CPU pause when minimized/occluded/paused.
- [x] **Experimental Native Liquid Glass Theme & Generic Spicetify Theme Importer (`src/ui/liquid_glass.rs`, `src/theme_import.rs`)**: Clean-room Dark/Light Liquid Glass panels with Fresnel specular rims, animated GPU frosted backdrop, floating playback capsule, live native settings UI (`Dialog::LiquidGlass`), and generic `color.ini` / `--spice-*` / `--liquify-*` CSS-variable importer with honest diagnostics for unsupported DOM CSS rules.
- [x] **Optional WebView Feasibility Evaluation (`docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md`)**: Evaluated isolated on-demand WebView vs native Phase 0.3 implementation; kept disabled by design (zero persistent browser process, `1` OS process across every benchmark).
- [x] **Automated Tests, Local Demos & Comparative Benchmarks**: Verified with `tests/phase_0_3_lyrics_and_themes.rs`, headless UI/minimized tests, 6 GPU screenshots + 3 full-resolution `1600×1000` H.264 recordings (outside git), and 11-scenario benchmarks (`docs/PHASE_0_3_BENCHMARKS.md`): `130.73 MiB` idle RAM & `0.083%` CPU with 10 extensions, `118–178 MiB` animated karaoke, `131.50 MiB` & `+0.09 MiB` 45 s soak drift with 10 extensions + 60 FPS karaoke, and `0.000%` CPU minimized.

---

## Phase 0.4 — Real-World Usability Update *(Completed)*

- [x] **Phase 0.3 Audit, High-Refresh VSync Fix & Real Playback Audit**: Root-caused the Phase 0.3 `178` vs `118 MiB` discrepancy (cold NVIDIA GLSL JIT heap vs warmed `GLCache`), fixed Windows high-refresh (`120/144/240 FPS`) timer quantization via `theme::visualiser_frame(ctx, Some(0))` (achieving real `~223–240 FPS` on 144 Hz & 240 Hz monitors!), and audited all 15 real Spotify playback/auth/Connect/Winamp/MilkDrop subsystems (`docs/PHASE_0_4_AUDIT_AND_PLAYBACK_VERIFICATION.md`).
- [x] **Unified Automatic Multi-Provider Lyrics Infrastructure (`src/lyrics_engine/providers.rs`)**: Track-start automatic lookup, priority configuration (`UserEdits`, `LocalFiles`, `SpotifySession`, `Lrclib`, optional HTTPS `CustomLrclib`), duration matching, instrumental detection, bounded `24 h` negative-result caching (never caching transient errors), `AbortHandle` cancellation, attribution/diagnostics, zero word-timestamp fabrication, and a token-free `rustls`-ring HTTP client.
- [x] **Native Lyrics Synchronization Editor (`src/lyrics_engine/editor.rs`, `src/ui/lyrics_editor.rs`)**: Line & inline word timestamp editing, live preview, Spacebar & button Tap-to-Sync (Line & Word), global & per-track offsets, 64-step Undo/Redo, non-destructive local storage + provider revert, and TTML / Enhanced LRC / LRC / Plain export.
- [x] **Visual Polish & Liquid Glass OLED**: 3-band feathered progressive karaoke word sweep, dual-layer ambient glow, true-black `#000000` OLED aurora shader, curved-glass specular sheen, tactile hover pills, and HiDPI 1440p/4K typography scaling.
- [x] **Native Theme Manager (`src/ui/theme_manager.rs`)**: Original Spotifast, Liquid Glass Dark / OLED / Light, 4 clean-room custom schemes + user-saved schemes with live RGB pickers, live preview + Revert Preview, Reset Defaults, Spicetify `color.ini`/CSS import, and `.ini`/`.json` export.
- [x] **Secure Initial Native Marketplace (`src/extensions/marketplace.rs`, `src/ui/marketplace.rs`)**: Curated clean-room MIT starters + verified upstream extensions + native themes + Spicetify `manifest.json` import, 5-tier compatibility badges, explicit SHA-256 & permission approval gate before writing/executing JS, Zip-Slip & Zip-Bomb defense, DNS-pinned SSRF downloads, version pinning, atomic rollback, uninstall, and Safe Mode integration.
- [x] **Dual-Monitor Benchmarks, 30-Minute Memory Soak & Portable Windows x64 Release**: Verified all engineering targets across `1080p@144Hz` & `1440p@240Hz` monitors + a 30-minute (`1800.2 s`, `180` samples) soak test (`171.20 MiB` WS end, `0.007%` median CPU, `1` OS process, `0` crashes) and shipped verified standalone portable package `spotifast-portable-v0.4-win64/` (`42.54 MiB`, built-in Windows DLLs only, `spotifast-portable.txt` isolation).

---

## Phase 0.4.1 — Stabilization and Real-World Validation *(Completed)*

- [x] **Checkpoint & Live Multilingual Lyrics Validation**: Tagged `phase-0.4-final` (`56df17c`), branched `exp/phase-0.4.1-stabilization-validation`, and validated live automatic LRCLIB retrieval (`https://lrclib.net/api`) across 12 real EN/JA/KO/RU songs (`12/12` hits, honest `Line` precision without fabricating word timestamps, pure-Rust furigana/romaji/Hangul/Cyrillic transliteration).
- [x] **Exact FPS Limiter (`src/ui/frame_pacer.rs`)**: Replaced uncontrolled high-refresh `ctx.request_repaint()` with a phase-locked `FramePacer` + scoped RAII Windows `timeBeginPeriod(1)` guard; independently verified **`30.2 / 60.4 / 119.9 / 143.9 / 240.8 FPS`** on `DISPLAY1 (144 Hz)` and **`30.2 / 60.6 / 120.1 / 144.1 / 240.4 FPS`** on `DISPLAY2 (240 Hz)` (`120 FPS` no longer runs away to `238 FPS`), and fixed unfocused secondary-monitor karaoke animation.
- [x] **Per-Process GPU & VRAM Telemetry (`src/gpu_telemetry.rs`)**: Added zero-crate native in-process DXGI `IDXGIAdapter3::QueryVideoMemoryInfo` reporting Dedicated VRAM (`17.14–20.64 MiB` @ 1080p, `37.26 MiB` @ 1440p) and Shared GPU memory (`13.66–19.16 MiB`) plus per-PID `nvidia-smi pmon` SM%/Mem% (`0.0%` idle/60 FPS, `2.0%` @ 144 FPS, `5.0%` @ 240 FPS).
- [x] **Private Bytes Growth Root-Cause Fix (`src/images.rs`, `src/extensions/`)**: Eliminated infinite offline artwork retry storms (`ArtLoader`, `LyricsBackdrop`, `SoftenedCovers` bounded exponential backoff), added QuickJS periodic GC (`512 KiB` threshold), snapshot deduplication, progress-tick filtering, and detached VDOM pruning (`-0.06 MiB` Private Bytes drift verified post-fix; full 2-hour unattended soak cancelled early at user's request to save testing time, harness ready in `tools/benchmark_phase_0_4_1.py --soak-2h`).
- [x] **Marketplace Provenance, LRCLIB Compliance & Visual Polish**: Added persisted Marketplace provenance & on-disk SHA-256 tamper auditing, explicit URL+SHA-256 confirmation gate for unpinned remote packages, safe rollback-backup cleanup on uninstall, strict non-shortened `Retry-After` & DNS-validated custom LRCLIB SSRF protection, glass attribution pills in karaoke, calibrated capsule specular inset, Light panel silhouette hairline, and high-contrast Marketplace pills/buttons.
- [x] **Updated Portable Windows x64 Release (`spotifast-portable-v0.4.1-win64/`)**: Built & verified standalone `42.57 MiB` portable package (100% built-in Windows system DLLs, verified `spotifast-data\` isolation, `120.2 FPS` / `17.14 MiB` VRAM smoke test) with user-controlled Spotify auth checklist and read-only official Spotify + Spicetify `2.46.7` detection.

---

## Phase 0.5 — Live Authenticated `CosmosAsync` Mediator & Optional WebView Helper *(Future / Gated)*

- [ ] **Authenticated Live Rust `SpotifyMediatorFn` Wiring**: Wire Spotifast's existing Rust `ApiClient` into `LiveCosmosTransport` for authenticated allowlisted read/write catalog/playlist calls (still never exposing OAuth tokens to JS and honoring Spotify Dev Mode restrictions).
- [ ] **Unattended Multi-Hour Soak & Live Spotify Head-to-Head Capture**: Optional unattended 2-hour soak run + read-only side-by-side capture whenever user launches official Spotify + Spicetify.
- [ ] **Optional Separate Opt-In Helper Binary (`spotifast-webview-host`)**: Only if needed for React Custom Apps (`spicetify-marketplace`, `lyrics-plus`), spawn an isolated system WebView (`WebView2` / `WKWebView` / `WebKitGTK`) child process *only* on explicit user opt-in, communicating over local authenticated JSON-RPC without credentials and reclaiming 100% of helper RSS on close.
- [ ] **Strict Benchmark Acceptance Gates**:
  - 0 MiB main-process RAM delta and < 5 ms startup delta when no Custom App is open.
  - 100% of helper process RSS reclaimed immediately upon closing the Custom App window.

---

## Upstream Sync & Compliance Policy (All Phases)

- **Upstream Rebase Hygiene**: Keep `main` tracking `crmne/spotifast`; keep extension code behind `#[cfg(feature = "extensions")]` in `src/extensions/` and `src/ui/extensions.rs`; never modify `src/settings.rs` or break upstream CI policy checks.
- **No Public Release Before Legal Review**: Do not distribute public binaries or publish an official extension store before completing a Spotify Developer Terms and third-party licensing review.
- **Zero Bypass Policy**: Never support ad-blockers, Premium/DRM bypasses, stream downloaders, or credential extraction.
