# Phase 0.2 Performance Benchmarks — Spotifast Native Spicetify Compatibility

- **Date**: 2026-12-13
- **Branch**: `exp/phase-0.1-spicetify-compat`
- **Raw Data**: [`docs/benchmarks/phase_0_2_benchmarks.json`](benchmarks/phase_0_2_benchmarks.json)
- **Benchmark Harness**: [`tools/benchmark_spotifast.py`](../tools/benchmark_spotifast.py)
- **Host Environment**: Windows 10/11 x64 (`AMD64`, 16 logical CPUs)
- **Build Features (Identical Across Compared Binaries)**:
  - Original Spotifast `v0.18.0`: `--no-default-features --features demo` (`39.55 MiB`, `41,473,024` bytes)
  - Phase 0.1 (`f862ace`): `--no-default-features --features extensions,demo` (`41.17 MiB`, `43,168,256` bytes)
  - Phase 0.2 (`target/release/spotifast.exe`): `--no-default-features --features extensions,demo` (`41.48 MiB`, `43,494,400` bytes; `+1.93 MiB` / `+4.87%` vs original)

---

## 1. Methodology & Transparency Notes

1. **Workload Distinction (Demo vs Live Spotify)**:
   - All measurements below were captured in **Spotifast offline `--demo` mode** using isolated temporary `--demo-data` directories:
     - **Idle (paused)**: `--demo --demo-show playing-next` (window visible, playback paused).
     - **Playback (demo spectrum)**: `--demo --demo-show player-bar-spectrum` (simulated demo playback with native real-time spectrum visualizer active).
   - Demo mode does **not** include live Spotify CDN audio decoding, OAuth token refresh, or Spotify Connect network traffic.
2. **Repeated Trials & Statistics**:
   - Cold startup time was measured over **5 independent launches** per scenario (time from `CreateProcess` until a visible titled Win32 window appears), reporting **median** and **p95**.
   - Steady-state memory (Working Set, Private Bytes, and **Total Process-Tree** Working Set & Private Bytes via `CreateToolhelp32Snapshot`) and CPU (% of total system logical CPU capacity via `GetProcessTimes`) were sampled every `1.0 s` over `8–12 s` after a `4–6 s` settle period, reporting **median** and **p95**.
3. **Strict Per-PID GPU Reporting**:
   - `tools/benchmark_spotifast.py` queries **only** Windows per-PID `\GPU Engine(*pid_<PID>*)\Utilization Percentage` PDH counters. Inside this Windows sandbox environment, per-PID PDH GPU counters are unavailable (`per-pid-pdh-unavailable`), so per-process GPU utilization is reported honestly as `N/A (null)` rather than substituting system-wide `nvidia-smi` metrics.
4. **Official Spotify (with/without Spicetify)**:
   - Host `%APPDATA%\Spotify` and `%LOCALAPPDATA%\spicetify` directories are inaccessible inside the isolated sandbox without violating sandbox boundaries or touching the user's host Spotify installation. Accordingly, Official Spotify numbers are **not fabricated** and marked `Unavailable in sandbox`.

---

## 2. Full Side-by-Side Comparison Matrix

| Configuration | Binary (MiB) | Startup Median / p95 (ms) | Idle WS Median / p95 (MiB) | Idle Tree Priv Median (MiB) | Idle CPU Median / p95 (%) | Demo Playback WS Median (MiB) | Demo Playback CPU Median / p95 (%) | Per-PID GPU |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| **Original Spotifast `v0.18.0`** | 39.55 | 438.36 / 759.99 | 113.67 / 113.70 | 117.87 | **0.000% / 0.000%** | 117.48 | 0.308% / 0.433% | N/A *(PDH unavailable)* |
| **Phase 0.1 (`f862ace`) — 0 ext** | 41.17 | 441.89 / 730.88 | 114.20 / 114.25 | 114.44 | **0.000% / 0.000%** | 118.31 | 0.328% / 0.433% | N/A *(PDH unavailable)* |
| **Phase 0.1 (`f862ace`) — 10 mixed ext** | 41.17 | 436.09 / 442.16 | 127.55 / 128.46 | 125.00 | **0.435% / 0.972%** | 127.43 | 0.633% / 0.911% | N/A *(PDH unavailable)* |
| **Phase 0.2 — 0 extensions** | 41.48 | 444.79 / 687.17 | 114.52 / 114.54 | 115.70 | **0.000% / 0.000%** | 118.44 | 0.325% / 0.426% | N/A *(PDH unavailable)* |
| **Phase 0.2 — 1 extension** | 41.48 | 468.06 / 508.14 | 121.23 / 121.79 | 117.10 | **0.000% / 0.751%** | 121.53 | 0.395% / 0.852% | N/A *(PDH unavailable)* |
| **Phase 0.2 — 5 compatible ext** | 41.48 | 455.53 / 470.46 | 125.08 / 125.96 | 120.69 | **0.000% / 0.628%** | 125.67 | 0.390% / 0.758% | N/A *(PDH unavailable)* |
| **Phase 0.2 — 10 compatible ext** | 41.48 | 450.40 / 485.62 | 130.63 / 131.10 | 124.65 | **0.065% / 0.667%** | 130.74 | 0.390% / 0.716% | N/A *(PDH unavailable)* |
| **Phase 0.2 — 10 mixed ext *(Phase 0.1 set)*** | 41.48 | 461.33 / 477.79 | 130.53 / 130.89 | 125.96 | **0.051% / 0.384%** | 130.38 | 0.515% / 1.366% | N/A *(PDH unavailable)* |
| **Phase 0.2 — 20 extensions** | 41.48 | 525.31 / 666.20 | 139.79 / 140.60 | 136.10 | **0.065% / 0.586%** | 135.04 | 0.130% / 0.739% | N/A *(PDH unavailable)* |
| **Official Spotify (with/without Spicetify)** | — | *Unavailable in sandbox* | — | — | — | — | — | — |

> **Process-Tree Count**: Every Spotifast scenario above ran as **exactly 1 OS process** (`process_tree_max_count = 1`), with zero Chromium helper processes, zero renderer subprocesses, and zero WebView sidecars.

---

## 3. Key Findings & Target Verification

1. **Idle CPU Target (`< 0.5%` with 10 compatible extensions) — EXCEEDED BY 7.7×**:
   - **10 compatible unmodified extensions** (`skipOrPlayLikedSongs`, `seekSong`, `playNext`, `volumePercentage`, `queueTime`, `writeify`, `formatColors`, `autoSkipExplicit`, `autoSkipVideo`, `trashbin`) measured **`0.065%` median idle CPU** (`0.000%` median over the 45 s soak test).
2. **Elimination of Phase 0.1 DOM-Polling CPU Overhead (8.5× Reduction)**:
   - On the **exact same 10-extension mixed set** (including `loopyLoop.js` missing-DOM polling), Phase 0.1 measured **`0.435%` median / `0.972%` p95** idle CPU.
   - Phase 0.2 dropped this to **`0.051%` median / `0.384%` p95** idle CPU by:
     - Removing unconditional `any_dirty = true` `egui` repaint wakeups on idle timer fires (`src/extensions/host.rs`),
     - Replacing the `250 ms` `recv_timeout` idle wakeup with true blocking `cmd_rx.recv()` when no timers are active,
     - Adding adaptive exponential backoff (`<= 30 s`) and optional auto-suspension (`ExtensionStatus::SuspendedIncompatible`) for redundant missing-DOM/missing-API pollers, and
     - Making `volumePercentage.js` event-driven (`0` timers) via the Semantic Virtual DOM bridge.
3. **Per-Extension Overhead (0 -> 20 Extensions)**:
   - **Memory**: `114.52 MiB` (0 ext) -> `130.63 MiB` (10 compat, **`+1.61 MiB`/ext** WS / **`+0.90 MiB`/ext** Private) -> `139.79 MiB` (20 ext, **`+1.26 MiB`/ext** WS / **`+1.02 MiB`/ext** Private).
   - **QuickJS Managed Heap**: ~`718.5 KiB` average per isolated runtime (measured directly via `Runtime::memory_usage()` across 8 MIT extensions in `spicetify_compat_regression.rs`).
   - **Startup**: `+5.6 ms` at 10 compatible extensions (`444.79 ms -> 450.40 ms`), `+80.5 ms` at 20 extensions (`525.31 ms`, ~`4.0 ms`/extension).
4. **Long-Running Memory Stability (45-Second Soak Test, 10 Compatible Extensions)**:
   - Private Bytes: `126.25 MiB` (start) -> `126.93 MiB` (end, **`+0.68 MiB` delta** over 45 seconds).
   - Idle CPU across 45 samples: **`0.000%` median**.
   - Zero runaway timer growth, zero memory leaks, and zero background repaints.
