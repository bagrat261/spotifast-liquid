# Agent Handoff — Spotifast Experimental Fork (Phases 0.1 – 0.4.1)

> **Purpose**: Complete, self-contained handoff document for any AI coding agent (Antigravity, Claude Code, Codex, Cursor, Gemini CLI, etc.) continuing development of this private experimental fork of [crmne/spotifast](https://github.com/crmne/spotifast). Read this file first, then inspect `AGENTS.md`, `GEMINI.md`, and `docs/CURRENT_STATE.md`.

---

## 1. Status (TL;DR)

This repository is a private experimental fork of **Spotifast** (`v0.18.0`, MIT License, upstream `main` preserved untouched at commit `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17`). Across **Phases 0.1, 0.2, 0.3, 0.4, and 0.4.1**, we built a native Rust + `egui` + OpenGL music client that preserves 100% of upstream Spotifast (native UI, `librespot`/Soloist playback, Winamp/WMP mini-player skins, MilkDrop, EQ, visualizers, Spotify Connect, classic lyrics) while adding:

1. **Sandboxed Spicetify Extension Compatibility** (`rquickjs` QuickJS-NG, zero Chromium/Electron/WebView): **15 / 29** unmodified upstream Spicetify extensions functionally active (`10` fully functional + `5` partially functional), capability-scoped `CosmosAsync` + mediated `GraphQL`, Semantic Virtual DOM bridge, adaptive timer backoff, hot reload, Safe Mode, and a secure native **Extension & Theme Marketplace**.
2. **Clean-Room Native Synchronized Lyrics Engine & Karaoke Renderer**: unified multi-provider automatic lyrics (User Edits -> Local Files -> Spotify Session -> live-verified LRCLIB -> optional HTTPS custom LRCLIB), TTML / Enhanced LRC / LRC / Plain parsers (never fabricating word timestamps), pure-Rust Japanese furigana/romaji, Korean Revised Romanization, Chinese Pinyin, Cyrillic transliteration, RTL (`crate::bidi`), native **Lyrics Sync Editor** (Tap-to-Sync, Undo/Redo, export), and Apple Music-inspired karaoke visuals with GPU fluid album-art shader.
3. **Clean-Room Native Liquid Glass Theme & Theme Manager**: Dark, True-Black OLED (`#000000`), and Light variants over Spotifast's existing `egui_glow` OpenGL pipeline (zero continuous CPU blur), plus Spicetify `color.ini` / `--spice-*` / `--liquify-*` CSS-variable importer and `.ini`/`.json` exporter.
4. **Phase 0.4.1 Stabilization**: exact phase-locked `30 / 60 / 120 / 144 / 240 FPS` pacer (`src/ui/frame_pacer.rs`), native per-process DXGI Dedicated/Shared VRAM telemetry (`src/gpu_telemetry.rs`), root-cause fix for long-session Private Bytes growth (`src/images.rs` bounded exponential retry backoff + QuickJS GC/dedup/VDOM pruning), Marketplace provenance & on-disk SHA-256 tamper auditing, strict LRCLIB `Retry-After`/SSRF compliance, and visual polish.

**Current active branch**: `exp/phase-0.4.1-stabilization-validation` (tagged `phase-0.4.1-final`).  
**Untouched upstream branch**: `main` (`f2c2d40a`, remote `upstream` -> `https://github.com/crmne/spotifast.git`).  
**GitHub private mirror**: `origin` -> `https://github.com/bagrat261/spotifast-spicetify.git` (standalone private repo because GitHub prohibits private forks of public repositories; full commit & tag history preserved).

---

## 2. Branch & Tag Map

| Ref | Commit | Meaning |
|---|---|---|
| `main` | `f2c2d40a` | Untouched upstream `crmne/spotifast` `v0.18.0` baseline (keep linear & clean for upstream rebases/merges) |
| `phase-0.1-final` (tag) | `f862ace` | Phase 0.1 complete: baseline benchmarks, 36-ext analysis, initial QuickJS runtime, native `egui` extension UI, WebView evaluation |
| `phase-0.2-final` (tag) | `c7cabe8` | Phase 0.2 complete: `CosmosAsync`/SSRF, Semantic VDOM, adaptive timer backoff, 29-ext unmodified corpus, 9-vector adversarial security suite |
| `phase-0.3-final` (tag) | `978e199` | Phase 0.3 complete: DNS-pinning TOCTOU fix, AGPL/MIT audit, universal lyrics engine, GPU fluid shader, native Liquid Glass & Karaoke |
| `phase-0.4-final` (tag) | `56df17c` | Phase 0.4 complete: unified multi-provider lyrics, Lyrics Sync Editor, Liquid Glass OLED, Theme Manager, secure Native Marketplace, 30-min soak |
| `exp/phase-0.4.1-stabilization-validation` (`phase-0.4.1-final`) | HEAD | Phase 0.4.1 complete: exact FPS pacer, DXGI VRAM telemetry, Private Bytes leak fix, live 12-track EN/JA/KO/RU LRCLIB validation, Marketplace provenance/tamper audit, visual polish |

---

## 3. Architecture & File Map (What We Added / Modified)

### 3.1 Spicetify Extension Runtime & Marketplace (`#[cfg(feature = "extensions")]`)
- `src/extensions/mod.rs` — Public extension host API, `ExtensionUiSnapshot`, config & diagnostics types.
- `src/extensions/host.rs` — Dedicated background worker thread (`spotifast-ext-host`), per-extension isolated `rquickjs::Runtime` + `Context` (8 MiB heap, 512 KiB stack, 50 ms sync interrupt watchdog, 25 ms / 4,096 microtask cap, periodic `run_gc()` every 128 dispatches, raw JSON snapshot dedup, `onprogress` listener filtering), adaptive timer backoff (`<= 30 s`) & auto-suspension, debounced `notify` v9 hot-reload watcher, boot crash sentinel, Safe Mode.
- `src/extensions/bootstrap.js` — Sealed `Spicetify.*` JS shim (`Player`, `Queue`, `URI`, `LocalStorage`, `CosmosAsync`, `GraphQL`, `Platform`, `SettingsSection`, `Menu`, `ContextMenu`, `Topbar`, `Playbar`, `PopupModal`, `Mousetrap`, `Keyboard`, `SVGIcons`, `colorExtractor`, Semantic Virtual DOM + `MutationObserver` + `pruneDetachedVirtualSubtree`, frozen `__spotifast_dispatch__` & credential denial traps).
- `src/extensions/security.rs` — Capability permissions (`ExternalHttps`, etc.), SSRF IPv4/IPv6/NAT64/6to4/metadata validator, `sanitize_extension_id`, metadata parser, symlink-escape-safe file discovery.
- `src/extensions/cosmos.rs` — Capability-scoped `CosmosAsync` + mediated `GraphQL` (`GET/POST/PUT/DELETE` allowlist, honest `403` for Dev-Mode restricted endpoints, token-bucket rate limits, `1 MiB` streaming cap, `10 s` timeout, hop-scoped `build_pinned_hop_client` with `.resolve_to_addrs` + `.no_proxy()` + full `rustls` TLS verification closing DNS-rebinding TOCTOU).
- `src/extensions/storage.rs` — Rust-partitioned per-extension `LocalStorage` (`namespaces[ext_id][key]`, `2 MiB`/ext & `8 MiB` global quota).
- `src/extensions/marketplace.rs` — Built-in catalog (MIT starters, verified upstream scripts, native equivalents, native themes), Spicetify `manifest.json` (single & array) parser, in-memory approval staging, SHA-256 verification, Zip-Slip/symlink/Zip-Bomb defense (`4 MiB` / `64` entries), persisted provenance (`source_origin`, `digest_pinned`, `approved_at_unix`, `previous_sha256`), `verify_installed_integrity` / `audit_installed_packages`, version pinning, atomic rollback with SHA-256 verification, backup cleanup on uninstall.
- `src/ui/extensions.rs` & `src/ui/marketplace.rs` — Native `egui` rendering for Topbar/Playbar/Menu/ContextMenu/PopupModal/VDOM widgets, Extensions Manager (`Dialog::Extensions`), and Marketplace (`Dialog::Marketplace` with high-contrast pill toggles, bordered action buttons, integrity badges, and explicit URL+SHA-256 gate for unpinned remote HTTPS scripts).

### 3.2 Universal Lyrics Engine, Sync Editor & Karaoke
- `src/lyrics_engine/mod.rs` — Provider-independent MIT lyrics data model (`TimingPrecision::{Unsynced, Line, Word, Syllable}`, duets, background vocals, interludes, `PlaybackClock`).
- `src/lyrics_engine/parsers.rs` — TTML, Enhanced LRC (`<mm:ss.xx>`), LRC, and Plain text parsers; **never fabricates word-level timestamps from line-level data**.
- `src/lyrics_engine/romanize.rs` — Pure-Rust Korean Revised Romanization (Hangul Jamo), Japanese Hepburn romaji + `FuriganaSpan` readings, Chinese Pinyin, Cyrillic transliteration, RTL (`crate::bidi`).
- `src/lyrics_engine/cache.rs` — Bounded LRU RAM (`64` / `4 MiB`) + disk (`256` / `16 MiB`) cache with `24 h` negative-result cache (transient errors never negatively cached) and non-destructive local user overrides.
- `src/lyrics_engine/providers.rs` — Unified multi-provider orchestrator (`UserEdits`, `LocalFiles`, `SpotifySession`, `Lrclib`, optional HTTPS `CustomLrclib`), duration scoring, instrumental detection, `AbortHandle` track-change cancellation, token-free `build_lyrics_http_client()` (`rustls` ring), strict non-shortened `Retry-After` handling, DNS/port-443 SSRF validation for custom LRCLIB URLs.
- `src/lyrics_engine/editor.rs` & `src/ui/lyrics_editor.rs` — Native Lyrics Synchronization Editor (`Dialog::LyricsEditor`): line/word timestamp editing, live preview, Spacebar & button Tap-to-Sync, offsets, 64-step Undo/Redo, non-destructive save/revert, TTML/ELRC/LRC/Plain import & export.
- `src/ui/advanced_lyrics.rs` — Optional Apple Music-inspired karaoke renderer (Fullscreen, Cinema, expandable Sidebar), feathered word sweep, spring scroll, furigana/romanization, click-to-seek, translucent precision/provider attribution pills, cover specular catchlight, MilkDrop compatibility, zero-work pause when minimized/occluded.

### 3.3 Liquid Glass, Theme Manager & Performance Stabilization
- `src/ui/liquid_shader.rs` — Clean-room MIT OpenGL GLSL fluid album-art shader (`egui_glow::CallbackFn`, 4 chromatic lobes, OLED true-black mode, dual-layer caustic, calibrated curved-glass specular rim, Light silhouette hairline, headless fallback).
- `src/ui/liquid_glass.rs`, `src/theme_import.rs`, `src/ui/theme_manager.rs` — Native Liquid Glass Dark/OLED/Light theme, `Dialog::LiquidGlass`, `Dialog::ThemeManager` (4 curated schemes, live RGB color pickers, live preview + revert, Spicetify `color.ini` / `--spice-*` / `--liquify-*` import with honest unsupported-CSS diagnostics, `.ini`/`.json` export).
- `src/experimental_prefs.rs` — Persists experimental UI/lyrics/theme settings in `experimental_ui.json` so upstream `src/settings.rs` remains **100% untouched**.
- `src/ui/frame_pacer.rs` — Phase-locked `30 / 60 / 120 / 144 / 240 FPS` pacer with scoped RAII `winmm.dll!timeBeginPeriod(1)` guard (active only while pacing `> 60 FPS` below `240 FPS`).
- `src/gpu_telemetry.rs` — Zero-crate dynamic `dxgi.dll` loader querying `IDXGIAdapter3::QueryVideoMemoryInfo` for strict per-process Dedicated VRAM and Shared GPU memory.
- `src/images.rs` — Bounded exponential retry backoff on `ArtLoader` (`60s -> 300s -> stop`), `LyricsBackdrop`, and `SoftenedCovers` (`3s -> 60s -> 300s -> stop`) eliminating offline HTTPS/CryptoAPI Private Bytes leaks.

### 3.4 Tests & Benchmark Scripts
- `tests/spicetify_compat_regression.rs` (17 tests, 29 unmodified upstream fixtures verified by SHA-256 — 23 MIT in `tests/fixtures/spicetify_extensions/`, 6 segregated LGPL-2.1 test-only fixtures in `tests/fixtures/spicetify_extensions_lgpl/`).
- `tests/spicetify_security_adversarial.rs` (9 tests covering all 9 adversarial attack vectors).
- `tests/phase_0_3_lyrics_and_themes.rs` (8 tests).
- `tests/phase_0_4_usability_and_security.rs` (5 tests).
- `tests/phase_0_4_1_validation.rs` (9 offline tests + 1 `#[ignore]` live LRCLIB multilingual test).
- `tools/benchmark_spotifast.py`, `tools/benchmark_phase_0_3.py`, `tools/benchmark_phase_0_4.py`, `tools/benchmark_phase_0_4_1.py`.

---

## 4. Non-Negotiable Constraints & User Preferences (READ CAREFULLY)

### Product & Technical Rules
1. **No Electron / No permanent WebView**: Keep native Rust + `egui` + `egui_glow` (`1` OS process).
2. **Preserve all upstream Spotifast features**: Never break classic UI, Winamp/WMP skins, MilkDrop, EQ, visualizers, `librespot`/Soloist, or Spotify Connect.
3. **Never modify `src/settings.rs`**: Checked by `.github/scripts/check-new-settings.py --base main`. Store fork prefs in `src/experimental_prefs.rs` (`experimental_ui.json`).
4. **Never enable `rquickjs`'s `rust-alloc` feature**: Doing so disables `Runtime::set_memory_limit` heap accounting.
5. **Strict Clean-Room MIT Licensing**: Never copy AGPL-3.0 (`Liquid-Lyrics`, `Liquify`, `spicy-lyrics`) or LGPL-2.1 (`spicetify/cli`) code into `src/`. Keep LGPL fixtures strictly test-only in `tests/fixtures/spicetify_extensions_lgpl/`.
6. **Zero Credential Exposure & Zero Bypass**: Never touch `%APPDATA%\Spotify`, `%LOCALAPPDATA%\Spotify`, `%APPDATA%\spicetify`, or `%LOCALAPPDATA%\spicetify`. Never expose Spotify OAuth tokens to JS extensions or third-party lyrics providers. Never implement ad-blockers, DRM bypasses, or stream downloaders.
7. **Zero Fabrication**: Never fabricate live Spotify playback results, word-level timestamps from line-level lyrics, or system-wide GPU metrics in place of per-PID telemetry.
8. **Upstream CI Hygiene**: Always keep these 3 scripts passing before committing:
   - `python .github/scripts/check-dependency-sources.py`
   - `python .github/scripts/check-new-settings.py --base main`
   - `python .github/scripts/check-review-evidence.py` (never commit `.png` screenshots, `.mp4` videos, or HTML review captures — store captures outside git!).

### User Workflow Preferences (Learned During Sessions)
- **Language**: Communicate with the user and write final reports in **Russian**.
- **Keep testing lean and proportional**: The user explicitly warned against spending excessive time on long benchmark/soak loops relative to engineering work (*"Ты пиздец много времени тратишь на тесты. Ты работаешь меньше, чем тестируешь. Сократи весь объём тестирования."*). Run fast, targeted unit/integration tests and short verification checks; **do NOT launch multi-hour unattended soaks or lengthy multi-pass benchmark suites unless explicitly requested**.
- **Secondary-monitor routing**: The user's Windows workstation has two monitors (`\\.\DISPLAY1` `1920×1080 @ 144 Hz` non-primary, `\\.\DISPLAY2` `2560×1440 @ 240 Hz` primary, `NVIDIA GeForce RTX 5070`). Route any GUI test windows strictly to the secondary monitor (`SW_SHOWNOACTIVATE`) so the primary monitor is never disturbed.
- **Disk space**: Never delete `target/` or caches without explicit user approval (note: the user approved deleting `target/` after Phase 0.4.1, reclaiming `20.14 GiB`, so the next `cargo build` will compile dependencies fresh).
- **Highest product priorities**: Liquid Lyrics / Apple Music-style karaoke UX, Liquify / Liquid Glass aesthetics, real daily-driver Spotify usability, low RAM/CPU/GPU footprint.

---

## 5. Open Threads & Recommended Next Steps (Phase 0.5 Candidates)

1. **User-Controlled Live Spotify Verification (Phase 0.4.1 Item 2 — User-Gated)**:
   - Portable standalone build already verified outside the repo on the user's machine at `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4.1-win64\spotifast.exe` (`42.57 MiB`, built-in Windows DLLs only, `spotifast-data\` isolation).
   - Remaining manual checks requiring the user's own Spotify Developer Client ID (`http://127.0.0.1:8989/login`, Premium account): OAuth login + restart restoration, `librespot`/Soloist playback, seeking, queue, playlists, search, library, Spotify Connect transfer, and live Spotify session `SYLLABLE_SYNCED` lyrics.
2. **Optional Read-Only Official Spotify + Spicetify Comparison (Item 7 — User-Gated)**:
   - Host has official Spotify + Spicetify `2.46.7` installed (`spotify_running: false` during probe). Whenever the user opens official Spotify, run:
     ```powershell
     python tools/benchmark_phase_0_4_1.py --compare-spotify --output docs/benchmarks/phase_0_4_1_spotify_comparison.json
     ```
3. **Phase 0.5 — Authenticated Live Rust `SpotifyMediatorFn` for `CosmosAsync`**:
   - Currently `LiveCosmosTransport` handles external HTTPS (with user permission) and local `sp://player/v2/main/queue`, while Spotify Web API catalog/playlist endpoints need Spotifast's existing Rust `ApiClient` wired into `SpotifyMediatorFn` so authenticated extensions (e.g., `playNext` album/playlist lookup, `wikify` track metadata) work live **without** ever exposing OAuth tokens to JS and while still honoring Spotify Dev Mode restrictions.
4. **Japanese Kanji Furigana / Romaji Coverage Expansion**:
   - Live LRCLIB testing (`phase_0_4_1_real_lyrics_validation.json`) showed pure-Rust furigana covered `33–52` lines/song on YOASOBI & Kenshi Yonezu, while uncommon compounds (e.g., `無敵` in *アイドル*) stayed as kanji. Expanding the clean-room offline kanji dictionary or optional morphological tokenizer would noticeably improve JA karaoke polish.
5. **Optional Gated Out-of-Process WebView Helper (`spotifast-webview-host`)**:
   - Only if the user later prioritizes React-based Spicetify Custom Apps (`lyrics-plus`, `spicetify-marketplace`). Design and acceptance gates are already documented in `docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md`.

---

## 6. Build & Verification Commands

### Standard Cargo Commands
```powershell
# Fast targeted tests (48/48 integration tests — takes only ~2 seconds once compiled!)
cargo test --no-default-features --features extensions,demo --test phase_0_4_1_validation --test phase_0_4_usability_and_security --test phase_0_3_lyrics_and_themes --test spicetify_compat_regression --test spicetify_security_adversarial

# Feature-matrix checks
cargo check --no-default-features
cargo check --no-default-features --features extensions

# Release build (Windows GNU portable build without milkdrop/MSVC WRL)
cargo build --release --no-default-features --features extensions,demo

# Upstream CI policy scripts
python .github/scripts/check-dependency-sources.py
python .github/scripts/check-new-settings.py --base main
python .github/scripts/check-review-evidence.py
```

### Windows Workstation Toolchain Note (Local Machine Only)
On the user's Windows workstation, the portable `x86_64-pc-windows-gnu` + `llvm-mingw` environment is activated via:
```powershell
. "C:\Users\shama\.gemini\antigravity\scratch\.toolchain\env.ps1"
Remove-Item Env:http_proxy,Env:https_proxy,Env:HTTP_PROXY,Env:HTTPS_PROXY -ErrorAction SilentlyContinue
```
*(In `--lib` unit tests inside a sandboxed Windows shell, the single upstream Explorer COM test `thumbbar::win::tests::the_vtable_offsets_match_the_object_explorer_hands_over` fails with `E_NOTIMPL`; all other `1,980` library tests pass.)*

---

## 7. Key Documentation Index

- [`docs/CURRENT_STATE.md`](docs/CURRENT_STATE.md) — Chronological ledger of every completed milestone (Phases 0.1–0.4.1).
- [`docs/PHASE_0_4_1_BENCHMARKS_AND_SOAK.md`](docs/PHASE_0_4_1_BENCHMARKS_AND_SOAK.md) — Verified `30–240 FPS` dual-monitor measurements, DXGI VRAM, `nvidia-smi pmon`, and Private Bytes leak root-cause analysis.
- [`docs/PHASE_0_4_1_REAL_WORLD_VALIDATION.md`](docs/PHASE_0_4_1_REAL_WORLD_VALIDATION.md) — Live 12-track EN/JA/KO/RU LRCLIB validation, user-controlled Spotify auth checklist, visual polish, and read-only official Spotify audit.
- [`docs/PHASE_0_4_1_COMPLIANCE_AND_MARKETPLACE_AUDIT.md`](docs/PHASE_0_4_1_COMPLIANCE_AND_MARKETPLACE_AUDIT.md) — Marketplace provenance/tamper auditing, unpinned digest confirmation gate, LRCLIB `Retry-After`/SSRF, and MIT licensing audit.
- [`docs/COMPATIBILITY_MATRIX.md`](docs/COMPATIBILITY_MATRIX.md) — 29 unmodified Spicetify extensions (15/29 active), Marketplace 5-tier badges, and unsupported-CSS disclosure.
- [`docs/SECURITY_REVIEW.md`](docs/SECURITY_REVIEW.md) — 9 adversarial sandbox vectors, DNS pinning, Marketplace & lyrics defenses, and in-process sandbox limitations.
- [`docs/USER_TESTING_GUIDE.md`](docs/USER_TESTING_GUIDE.md) — Launching portable release, real Spotify login, Safe Mode, and diagnostics.
- [`docs/LIQUID_LYRICS_AND_THEMES_ANALYSIS.md`](docs/LIQUID_LYRICS_AND_THEMES_ANALYSIS.md) · [`docs/PHASE_0_3_LICENSE_AUDIT.md`](docs/PHASE_0_3_LICENSE_AUDIT.md) · [`docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md`](docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md) · [`ROADMAP.md`](ROADMAP.md) · [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

---

*Updated: 2026-12-28T13:50:00+03:00 by Antigravity (Phase 0.4.1 handoff).*
