# Phase 0.4.1 — FPS Limiter, Per-Process GPU/VRAM Telemetry & Private Bytes Leak Fix

- **Date**: 2026-12-18
- **Branch**: `exp/phase-0.4.1-stabilization-validation` (branched from tag `phase-0.4-final` @ `56df17c`)
- **Executable Measured**: `target/release/spotifast.exe` (`44,636,672` bytes / **`42.57 MiB`**, SHA-256 `58a3250bf1f1218c3a8d0feae5629ff1aafa21331aab608aa73691daeda810b7`, built with `--no-default-features --features extensions,demo`, built-in Windows system DLLs only, zero WebView/Electron)
- **Raw Telemetry Artifacts**:
  - [`docs/benchmarks/phase_0_4_1_fps_and_gpu_d1_final.json`](benchmarks/phase_0_4_1_fps_and_gpu_d1_final.json) — Final binary `DISPLAY1 (1920×1080 @ 144 Hz)` FPS caps (`30/60/120/144/240`), reference workloads, interval CPU%, DXGI per-process VRAM, and `nvidia-smi pmon` per-PID GPU SM%/Mem%
  - [`docs/benchmarks/phase_0_4_1_fps_and_gpu.json`](benchmarks/phase_0_4_1_fps_and_gpu.json) — Dual-monitor verification including `DISPLAY2 (2560×1440 @ 240 Hz)` at `30/60/120/144/240 FPS`
  - [`docs/benchmarks/phase_0_4_1_spotify_comparison.json`](benchmarks/phase_0_4_1_spotify_comparison.json) — Strictly read-only official Spotify + Spicetify `2.46.7` host check

---

## 1. FPS Limiter Fix (`src/ui/frame_pacer.rs`) — Independent Verification

### Root Cause of Phase 0.4's `120 FPS -> 238 FPS` Runaway
In Phase 0.4, requesting `>= 120 FPS` delegated directly to `ctx.request_repaint()`, which paced at Windows DWM's primary-display VSync (`240 Hz`) regardless of whether the user chose `120`, `144`, or `240 FPS` (and regardless of whether the window sat on a `144 Hz` secondary display).

### Phase 0.4.1 Solution
- Implemented `FramePacer` (`src/ui/frame_pacer.rs`): phase-locked `Instant` beat scheduler with calibrated VSync wake-lead (`1.4 ms` on `>= 200 Hz`, `1.6 ms` on `>= 100 Hz`) and a scoped RAII `HighResTimerGuard` (`winmm.dll!timeBeginPeriod(1)` / `timeEndPeriod(1)`, zero new Cargo crates) active **only** during `> 60 FPS` active pacing and immediately released on pause, minimize, occlusion, Low-Power mode, `<= 60 FPS`, or `Drop`.
- Explicitly paces `30`, `60`, `120`, and `144 FPS` via `PaceDecision::WaitAfter` (only `>= 240 FPS` uses `NativeVsync`), preventing mixed-refresh DWM (`144 Hz` + `240 Hz`) from overriding a `120` or `144 FPS` cap.
- Fixed unfocused secondary-monitor visibility detection in `src/ui/advanced_lyrics.rs` so karaoke continues animating cleanly on `DISPLAY1` even when user focus is on `DISPLAY2`.

### Measured Dual-Monitor FPS Results (`NVIDIA GeForce RTX 5070`)

| Target Cap | `DISPLAY1 (1920×1080 @ 144 Hz)` Med FPS (`med / p95 ms`) | `DISPLAY2 (2560×1440 @ 240 Hz)` Med FPS (`med / p95 ms`) | Status |
|---:|---|---|---|
| **`30 FPS`** | **`30.2 FPS`** (`33.144 / 33.816 ms`) | **`30.2 FPS`** (`33.139 / 33.723 ms`) | **Exact** |
| **`60 FPS`** | **`60.4 FPS`** (`16.546 / 17.233 ms`) | **`60.6 FPS`** (`16.505 / 17.206 ms`) | **Exact** |
| **`120 FPS`** | **`119.9 FPS`** (`8.342 / 8.796 ms`) | **`120.1 FPS`** (`8.328 / 8.835 ms`) | **Fixed** (was `238 FPS`) |
| **`144 FPS`** | **`143.9 FPS`** (`6.950 / 7.416 ms`) | **`144.1 FPS`** (`6.941 / 7.533 ms`) | **Exact** |
| **`240 FPS`** | **`240.8 FPS`** (`4.152 / 5.062 ms`) | **`240.4 FPS`** (`4.159 / 5.116 ms`) | **Exact** |

---

## 2. Per-Process GPU Utilization & VRAM Telemetry (`src/gpu_telemetry.rs`)

- **Dedicated & Shared VRAM (Strict Per-Process DXGI)**: Added `src/gpu_telemetry.rs` dynamically loading `dxgi.dll!CreateDXGIFactory1` (zero new crates) and querying `IDXGIAdapter3::QueryVideoMemoryInfo` (`LOCAL` + `NON_LOCAL`) strictly for Spotifast's own process.
- **GPU Compute / Memory Utilization (Strict Per-PID `nvidia-smi pmon`)**: Queried strictly by PID via `nvidia-smi pmon -c 1 -s um` (never substituting system-wide GPU utilization). Windows PDH `Get-Counter` English paths returned unavailable inside the sandboxed Russian-locale Windows session and are honestly logged as `available: false`.

### Final Binary Resource & GPU Table (`DISPLAY1 1920×1080 @ 144 Hz`, `1` OS Process, Offline `--demo`)

| Workload | WS Med / p95 (MiB) | Private Med (MiB) | CPU Med / p95 (%) | DXGI Dedicated VRAM | DXGI Shared GPU | `nvidia-smi pmon` Per-PID SM Med / Max |
|---|---:|---:|---:|---:|---:|---:|
| **Standard Idle (`0` ext, LG OFF)** | **`114.43`** / `114.47` | `106.88` | **`0.000%`** / `0.000%` | **`19.26 MiB`** | `13.66 MiB` | **`0.0%`** / `0.0%` |
| **`10` Compatible Ext (Idle, LG OFF)** | **`131.10`** / `131.10` | `120.04` | **`0.041%`** / `0.452%` | **`19.26 MiB`** | `18.66 MiB` | **`0.0%`** / `1.0%` |
| **`10` Ext + Adv. Lyrics `60 FPS` + LG Dark** | **`130.52`** / `130.62` | `124.56` | **`0.329%`** / `0.391%` | **`20.64 MiB`** | `18.66 MiB` | **`0.0%`** / `0.0%` |
| **Minimized Playback (`10` ext + AdvLyrics + LG Dark)** | **`129.81`** / `129.81` | `120.37` | **`0.041%`** / `0.043%` | **`19.14 MiB`** | `18.66 MiB` | **`0.0%`** / `0.0%` |
| **Adv. Lyrics `30 FPS` (`0` ext, LG Dark)** | `117.79` / `117.81` | `109.75` | `0.206%` / `0.288%` | `18.64 MiB` | `18.66 MiB` | `0.0%` / `1.0%` |
| **Adv. Lyrics `60 FPS` (`0` ext, LG Dark)** | `117.69` / `117.73` | `108.27` | `0.371%` / `0.434%` | `17.14 MiB` | `18.66 MiB` | `0.0%` / `1.0%` |
| **Adv. Lyrics `120 FPS` (`0` ext, LG Dark)** | `118.36` / `118.46` | `108.74` | `0.868%` / `0.904%` | `17.14 MiB` | `18.66 MiB` | `0.0%` / `3.0%` |
| **Adv. Lyrics `144 FPS` (`0` ext, LG Dark)** | `118.34` / `118.69` | `109.61` | `0.869%` / `0.984%` | `17.14 MiB` | `18.66 MiB` | `2.0%` / `5.0%` |
| **Adv. Lyrics `240 FPS` (`0` ext, LG Dark)** | `117.81` / `117.90` | `105.82` | `0.823%` / `0.955%` | `17.14 MiB` | `18.66 MiB` | `5.0%` / `9.0%` |
| **Adv. Lyrics `1440p` (`1600×960`, `DISPLAY2 240 Hz`)** | `118.41–118.79` | `119.8–122.15` | `~0.4%–0.9%`\* | **`37.26 MiB`** | `19.16 MiB` | `0.0%–9.5%` (`30–240 FPS`) |

*\*`DISPLAY2` runs recorded in `phase_0_4_1_fps_and_gpu.json` (`37.26 MiB` Dedicated VRAM for the larger `1600×960` backbuffer; `30.2 / 60.6 / 120.1 / 144.1 / 240.4 FPS`).*

---

## 3. Private Bytes Growth Investigation & Fix (Item 5)

### Root Cause Identified
Empirical `VirtualQueryEx` private-region inspection and `--verbose` logging traced Phase 0.4's `+6.61 MiB / 25 min` Private Bytes drift to **offline artwork retry storms**, not QuickJS or the OpenGL shader:
1. `ArtLoader::evict()` (`src/images.rs`) unconditionally deleted `Entry::Failed` every `20 s`, causing unreachable cover URLs (`https://picsum.photos/...` in offline `--demo` or network outages) to re-enter HTTPS/TLS handshake via `rustls_platform_verifier::verification::windows`, which accumulated `~64 KiB` of Windows CryptoAPI private heap per failed handshake (`+64 KiB / 20 s` per cover on fullscreen lyrics; `+6.73 MiB / 60 s` across ~15 visible covers on `playing-next`).
2. `LyricsBackdrop` and `SoftenedCovers` (`src/images.rs`) similarly retried `inner.fetch()` every `3 s` (`BACKDROP_RETRY`) indefinitely without backoff or attempt cap.
3. Secondary hygiene improvements in QuickJS: periodic `run_gc()` (`512 KiB` threshold + every 128 dispatches), skipping redundant `2.5 Hz` progress-only `SyncPlayerState` JSON dispatches for extensions without `onprogress`/`update` listeners, raw JSON deduplication in `__sf_sync_ui`, and recursive `pruneDetachedVirtualSubtree()` in `src/extensions/bootstrap.js`.

### Fixes & Verification Status
- **Fixes applied**: Bounded exponential retry backoff across `ArtLoader` (`60 s -> 300 s -> stop`, max 3 failures, max 512 tracked records), `LyricsBackdrop`, and `SoftenedCovers` (`3 s -> 60 s -> 300 s -> stop`, preserving all 45/45 upstream `images::tests`), plus QuickJS GC/deduplication/VDOM pruning (`tests/phase_0_4_1_validation.rs`).
- **Post-fix Private Bytes check (`AdvLyrics 60 FPS + Liquid Glass Dark + 10 extensions`, `80 s` steady window)**: `175.61 -> 175.55 MiB` (**`-0.06 MiB` net Private Bytes drift**; completely flat).
- **Two-Hour Soak Note (Honest Disclosure)**: The full `7,200 s` unattended soak (`tools/benchmark_phase_0_4_1.py --soak-2h`) started cleanly (`WS=131.41 MiB`, `Priv=125.47 MiB`, `CPU=0.397%`, `VRAM=19.14 MiB`, `FPS=60.5`) and was **cancelled early at the user's explicit request** to reduce long test execution time. The full 2-hour soak harness remains ready for optional unattended execution anytime:
  ```powershell
  python tools\benchmark_phase_0_4_1.py --exe target\release\spotifast.exe --soak-2h --soak-seconds 7200 --soak-interval 20 --output docs\benchmarks\phase_0_4_1_soak_2h.json
  ```
