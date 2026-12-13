# GEMINI.md — Shared Project Context (Spotifast Phase 0.1 Spicetify Compatibility Fork)

This file mirrors and complements `AGENTS.md` for AI coding agents working on the experimental native Spicetify compatibility fork of Spotifast.

## Repository & Upstream Provenance

- **Upstream repository**: `https://github.com/crmne/spotifast`
- **Upstream baseline commit**: `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17` (`v0.18.0`, 2026-12-12, MIT License)
- **Experimental branch**: `exp/phase-0.1-spicetify-compat` (keep `main` at unmodified upstream commit for clean rebases/merges)
- **License**: MIT (preserve all upstream copyright notices and third-party extension notices in `THIRD_PARTY_NOTICES.md`)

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
4. **Honesty & Verification**:
   - Never fabricate benchmarks or compatibility results. Run real binaries with `--demo --demo-data <isolated_dir>` and record raw JSON telemetry in `docs/benchmarks/`.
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

## Phase 0.1 Completion Snapshot

- **Milestones 1–6**: Complete on `exp/phase-0.1-spicetify-compat` (`main` untouched at `f2c2d40a`).
- **Key modules**: `src/extensions/{mod,host,security,storage}.rs`, `src/extensions/bootstrap.js`, `src/ui/extensions.rs`.
- **Regression suite**: `tests/spicetify_compat_regression.rs` (8 unmodified MIT Spicetify fixtures in `tests/fixtures/spicetify_extensions/` + external official `spicetify/cli` smoke test).
- **Measured footprint**: `+1.62 MiB` release binary delta (`41.17 MiB` vs `39.55 MiB`), `505.6 KiB` avg QuickJS heap per extension, `0.000%` idle CPU at 0 extensions, `+14.49 MiB` WS (`+10.21 MiB` Private) at 10 extensions (`docs/TESTING_AND_BENCHMARKS.md`).
