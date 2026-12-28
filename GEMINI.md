# GEMINI.md — Shared Project Context (Spotifast Phase 0.1–0.4.1 Experimental Fork)

> **New Agent? Start Here**: Read [`HANDOFF.md`](HANDOFF.md) first for the complete architecture map, open threads, build commands, and user workflow preferences, then review `AGENTS.md` and `docs/CURRENT_STATE.md`.

This file mirrors and complements `AGENTS.md` for AI coding agents working on the experimental native Spicetify compatibility, automatic synchronized lyrics, Liquid Glass, Theme Manager, and Marketplace fork of Spotifast.

## Repository & Upstream Provenance

- **Upstream repository**: `https://github.com/crmne/spotifast`
- **Upstream baseline commit**: `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17` (`v0.18.0`, 2026-12-12, MIT License)
- **Preserved tags & branches**: `main` (untouched upstream), `phase-0.1-final` (`f862ace`), `phase-0.2-final` (`c7cabe8`), `phase-0.3-final` (`978e199`), `phase-0.4-final` (`56df17c`), `exp/phase-0.4.1-stabilization-validation` (Phase 0.4.1 active branch)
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

## Phase 0.4.1 Completion Snapshot

- **Branches & Tags**: `main` (`f2c2d40a`, untouched), `phase-0.1-final` (`f862ace`), `phase-0.2-final` (`c7cabe8`), `phase-0.3-final` (`978e199`), `phase-0.4-final` (`56df17c`), `exp/phase-0.4.1-stabilization-validation` (zero new Cargo crates; zero WebView/Chromium/Electron).
- **Phase 0.4.1 Additions**: `src/ui/frame_pacer.rs` (exact phase-locked 30/60/120/144/240 FPS pacer + scoped `timeBeginPeriod(1)`), `src/gpu_telemetry.rs` (per-process DXGI `IDXGIAdapter3` Dedicated/Shared VRAM), bounded artwork retry backoff in `src/images.rs` (`ArtLoader`, `LyricsBackdrop`, `SoftenedCovers`), QuickJS periodic GC / snapshot deduplication / detached VDOM pruning, Marketplace provenance & on-disk SHA-256 tamper audit + unpinned remote confirmation gate, strict LRCLIB `Retry-After` & custom-URL SSRF checks, and visual polish across Advanced Lyrics, Liquid Glass Light, and Marketplace.
- **Automated Test Suites (all passing)**:
  - `--test phase_0_4_1_validation`: **9/9 offline passing** + **1/1 live LRCLIB multilingual test** (`12/12` EN/JA/KO/RU real tracks)
  - `--test phase_0_4_usability_and_security`: **5/5 passing** · `--test phase_0_3_lyrics_and_themes`: **8/8 passing** · `--test spicetify_compat_regression`: **17/17 passing** · `--test spicetify_security_adversarial`: **9/9 passing** (**48/48** total)
  - `--lib` (skipping only pre-existing sandbox Explorer COM `the_vtable_offsets_match_the_object_explorer_hands_over`): **1,980 passed; 0 failed; 4 ignored** (+ `45/45` `images::tests` re-verified after `LyricsBackdrop`/`SoftenedCovers` backoff)
  - Upstream CI scripts: `check-dependency-sources.py`, `check-new-settings.py --base main`, `check-review-evidence.py` — **all passing**
- **Measured Phase 0.4.1 Release Footprint (`42.57 MiB` standalone binary, `1` OS process, dual-monitor `DISPLAY1 1080p@144Hz` + `DISPLAY2 1440p@240Hz`)**:
  - Exact FPS Caps (`DISPLAY1` / `DISPLAY2`): **`30.2 / 30.2`**, **`60.4 / 60.6`**, **`119.9 / 120.1`** (fixed!), **`143.9 / 144.1`**, **`240.8 / 240.4 FPS`**
  - Standard Idle (`0` ext, LG OFF): **`114.43 MiB` WS**, **`0.000%` CPU**, **`19.26 MiB` DXGI VRAM**, **`0.0%` GPU SM**
  - `10` compatible extensions (Idle): **`131.10 MiB` WS**, **`0.041%` CPU**, **`19.26 MiB` DXGI VRAM**, **`0.0%` GPU SM**
  - `10` compatible extensions + 60 FPS Karaoke + LG Dark: **`130.52 MiB` WS**, **`0.329%` CPU**, **`20.64 MiB` DXGI VRAM**, **`0.0%` GPU SM**, `60.5 FPS`
  - Minimized Playback (`10` ext + AdvLyrics + LG Dark): **`129.81 MiB` WS**, **`0.041%` CPU**, **`19.14 MiB` DXGI VRAM**, **`0.0%` GPU SM**
  - Private Bytes Leak Fix: **`-0.06 MiB`** over 80 s steady post-fix check (2-hour soak cancelled early per user request; harness ready in `tools/benchmark_phase_0_4_1.py --soak-2h`).
- **Standalone Portable Package**: `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4.1-win64\` (built-in Windows system DLLs only, `spotifast-portable.txt` verified isolating state in `spotifast-data\`).
- **Local Visual Verification Screenshots (outside git)**: `C:\Users\shama\.gemini\antigravity\scratch\phase-0.4.1-demos\` (4 fresh GPU captures).

## Phase 0.4.2 Completion Snapshot (`exp/phase-0.4.2-sni-soloist` / `phase-0.4.2-beta.1`)

- **App-Scoped Proxy Bridge (`src/proxy_bridge.rs`)**: Ephemeral loopback HTTP `CONNECT` bridge for SOCKS5 (remote DNS + RFC 1929 auth) and auth HTTP proxies with strict Spotify/CDN allowlist (`80/443/4070`) and fail-closed routing.
- **Experimental Opt-In SNI Mode without WARP (`src/sni.rs`)**: Clean-room `curl --resolve`-style IP pinning strictly for 7 exact Spotify hostnames on port 443 with full `rustls` TLS verification, token-free geo-block probing (`HEAD accounts.spotify.com/en/login -> 200 OK`, rejecting `why-not-available` redirects; `GET apresolve.spotify.com/?type=accesspoint` JSON validation), strict fail-closed during `Probing`/`Failed` (including lyrics, MilkDrop, updates, and playback), CLI flags (`--sni-ip`, `--sni-list`, `--sni-host`, `--sni-check`), and session-only UI without touching `src/settings.rs`, `settings.json`, or OS DNS/WARP.
- **Strict Soloist-Only / `--no-librespot` Mode**: Blocks all `librespot` connection/retry/authorization paths from startup (before `restore_session()`) whenever `soloist_enabled = true` or `--no-librespot` is set, verified live on Windows without WARP (`warp-cli disconnect`).
