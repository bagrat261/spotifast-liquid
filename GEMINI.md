# GEMINI.md — Shared Project Context (Spotifast Phase 0.1–0.3 Experimental Fork)

This file mirrors and complements `AGENTS.md` for AI coding agents working on the experimental native Spicetify compatibility, advanced synchronized lyrics, and Liquid Glass fork of Spotifast.

## Repository & Upstream Provenance

- **Upstream repository**: `https://github.com/crmne/spotifast`
- **Upstream baseline commit**: `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17` (`v0.18.0`, 2026-12-12, MIT License)
- **Preserved tags & branches**: `main` (untouched upstream), `phase-0.1-final` (`f862ace`), `phase-0.2-final` (`c7cabe8`), `exp/phase-0.3-lyrics-liquid-glass` (Phase 0.3 active branch)
- **License**: MIT (100% clean-room Rust + GLSL; zero AGPL-3.0 or unlicensed code/assets copied; preserve upstream copyright notices and third-party extension notices in `THIRD_PARTY_NOTICES.md`)

## Non-Negotiable Architecture & Security Rules

1. **Preserve Native Spotifast**: Keep `egui` UI, `librespot` / Soloist playback engines, Winamp & WMP skins, mini players, MilkDrop, visualizers, lyrics, equalizer, and Spotify Connect intact. Never replace the native UI with Electron or add a permanent browser process.
2. **Upstream Architecture Compliance**:
   - `src/ui/` views only borrow state (including `&ExtensionUiSnapshot`) and emit `Action` variants; state mutation happens in `src/app.rs` after drawing.
   - No blocking disk I/O or JS execution on the `egui` UI thread (`fastframe_file` guard enforces non-blocking UI).
   - Keep compatibility code modular under `src/extensions/` behind the `extensions` Cargo feature so upstream diffs in `src/app.rs` and `src/ui/` remain minimal.
   - New crates in `Cargo.toml` must come from `crates.io` (or `github.com/crmne/`) with an explanatory comment above them (`.github/scripts/check-dependency-sources.py`).
   - Never commit `.png` screenshots, recordings, or HTML comparison pages (`.github/scripts/check-review-evidence.py`).
3. **Extension Sandbox & Privacy Guarantees**:
   - Each enabled extension runs in an isolated `rquickjs::Runtime` + `Context` on the dedicated background worker thread `spotifast-ext-host`.
   - Hard caps enforced per extension: memory limit (`set_memory_limit`, default 8 MiB — **never enable `rquickjs`'s `rust-alloc` feature**), stack limit (512 KiB), synchronous execution deadline (50 ms via `set_interrupt_handler`), timer cap (64/ext, >= 10 ms interval), and LocalStorage quota (2 MiB/ext, 8 MiB global).
   - Zero ambient OS/FS/shell/process access, zero credential/OAuth token exposure (`[security:credential-access-denied]`), deny-by-default network/SSRF policy.
   - Never touch or modify the host user's `%APPDATA%\Spotify`, `%LOCALAPPDATA%\Spotify`, `%APPDATA%\spicetify`, or `%LOCALAPPDATA%\spicetify`.
4. **Honesty, Verification & Workstation Ergonomics**:
   - Never fabricate benchmarks, GPU/VRAM counters, or word-level timestamps from line-level lyrics. Run real binaries with `--demo --demo-data <isolated_dir>` and record raw JSON telemetry in `docs/benchmarks/`.
   - **Secondary Monitor Routing**: When running GUI tests, demo captures, or benchmarks on multi-monitor workstations, automatically route test windows onto the secondary (non-primary) monitor (`SW_SHOWNOACTIVATE` + `STARTF_USEPOSITION` / `SetWindowPos`) so the user's primary display and input focus are never disturbed.
   - Update `docs/CURRENT_STATE.md` after every milestone and commit each milestone separately.

## Local Windows GNU Toolchain Notes

When building on Windows with the portable `x86_64-pc-windows-gnu` + `llvm-mingw` toolchain (without vcpkg/CMake for `milkdrop` or MSVC Windows SDK WRL headers for `soloist-native-audio`):

```powershell
. "C:\Users\shama\.gemini\antigravity\scratch\.toolchain\env.ps1"
Remove-Item Env:http_proxy,Env:https_proxy,Env:HTTP_PROXY,Env:HTTPS_PROXY -ErrorAction SilentlyContinue
cargo test --offline --no-default-features --features extensions,demo --test spicetify_compat_regression
cargo test --offline --no-default-features --features extensions,demo --lib
cargo build --offline --release --no-default-features --features extensions,demo
```

## Phase 0.3 Completion Snapshot

- **Branches & Tags**: `main` (`f2c2d40a`, untouched), `phase-0.1-final` (`f862ace`), `phase-0.2-final` (`c7cabe8`), `exp/phase-0.3-lyrics-liquid-glass` (Milestones 3.1–3.6 complete; zero new Cargo crates beyond Phase 0.1's `rquickjs`; zero WebView/Chromium/Electron).
- **Phase 0.3 Modules**: `src/lyrics_engine/{mod,parsers,romanize,cache}.rs`, `src/experimental_prefs.rs`, `src/theme_import.rs`, `src/ui/{liquid_shader,advanced_lyrics,liquid_glass}.rs`, plus DNS-pinning & extended IPv6 SSRF hardening in `src/extensions/{cosmos,security}.rs`.
- **Automated Test Suites (all passing)**:
  - `--test phase_0_3_lyrics_and_themes`: **8/8 passing** (`0.08 s`)
  - `--test spicetify_compat_regression`: **17/17 passing** (29 unmodified extensions + 4 external Phase 0.3 bundle probes)
  - `--test spicetify_security_adversarial`: **9/9 passing**
  - `--lib` (with known pre-existing sandbox Explorer COM `thumbbar::win::tests::the_vtable_offsets_match_the_object_explorer_hands_over` skipped): **1,970 passed; 0 failed; 4 ignored**
  - Upstream CI scripts: `check-dependency-sources.py`, `check-new-settings.py --base main`, `check-review-evidence.py` — **all passing**
- **Measured Phase 0.3 Release Footprint (`target/release/spotifast.exe`, `41.93 MiB`, `+0.45 MiB` vs Phase 0.2, `1` OS process across every scenario)**:
  - Standard Idle (`0` ext): `114.69 MiB` WS, `0.000%` CPU
  - `10` compatible extensions (Idle): **`130.73 MiB` WS (`< 150 MiB` target), `0.083%` CPU (`< 0.5%` target)**
  - Native Advanced Lyrics (60 FPS / 240 FPS cap / Low-Power 30 FPS): `178.34 / 118.38 / 118.35 MiB` WS (`< 200 MiB`), `0.281% / 0.358% / 0.249%` CPU (`~56.5 FPS` on 60 Hz display / `30.1 FPS` Low-Power)
  - Liquid Glass Dark / Light: `119.54 / 119.95 MiB` WS (`+0.58–0.99 MiB` vs Liquid Glass OFF), `0.618% / 0.651%` CPU (`~57.2 FPS`)
  - Minimized Playback (`IsIconic=True`): **`0.000%` median CPU (`0.067%` p95)**, `0` post-minimize frame flushes
  - `10` compatible extensions + 60 FPS Advanced Lyrics + 45 s soak: **`131.50 MiB` WS**, `0.228%` CPU; 45 s soak drift **`+0.09 MiB` WS / `-0.25 MiB` Priv** (`docs/PHASE_0_3_BENCHMARKS.md`)
- **Local Demo Media (outside git)**: `C:\Users\shama\.gemini\antigravity\scratch\phase-0.3-demos\` (6 GPU screenshots + 3 `1600×1000` H.264 `.mp4` recordings).
- **User Testing**: `docs/USER_TESTING_GUIDE.md` covers Advanced Karaoke, Cinema, Liquid Glass Dark/Light, `color.ini`/CSS & `.ttml`/`.lrc` import, Safe Mode, and diagnostic logs.
