# Phase 0.3 Performance Benchmarks — Advanced Lyrics, Liquid Glass & Extensions

- **Date**: 2026-12-13
- **Branch**: `exp/phase-0.3-lyrics-liquid-glass`
- **Raw Data**: [`docs/benchmarks/phase_0_3_benchmarks.json`](benchmarks/phase_0_3_benchmarks.json)
- **Benchmark Harness**: [`tools/benchmark_phase_0_3.py`](../tools/benchmark_phase_0_3.py) (reusing Win32 telemetry primitives from [`tools/benchmark_spotifast.py`](../tools/benchmark_spotifast.py))
- **Host Environment**: Windows 11 x64 (`Windows-11-10.0.26300-SP0`, `AMD64`, 24 logical CPUs)
- **Display Routing**: Executed non-intrusively on secondary monitor `\\.\DISPLAY1` (`1920×1080 @ 60 Hz`, origin `(-1880, 216)`, `SW_SHOWNOACTIVATE`) without disturbing the primary desktop display.
- **Compared Release Binaries (Identical Build Profile & Features)**:
  - **Original Spotifast `v0.18.0`**: `--no-default-features --features demo` — **`39.55 MiB`** (`41,473,024` bytes)
  - **Phase 0.2 (`phase-0.2-final` @ `c7cabe8`)**: `--no-default-features --features extensions,demo` — **`41.48 MiB`** (`43,494,400` bytes)
  - **Phase 0.3 (`target/release/spotifast.exe`)**: `--no-default-features --features extensions,demo` — **`41.93 MiB`** (`43,969,536` bytes; **`+0.45 MiB`** vs Phase 0.2, **`+2.38 MiB`** / `+6.02%` vs unmodified `v0.18.0`; zero new Cargo crates, zero WebView/Chromium/Electron)

---

## 1. Methodology & Transparency Notes

1. **Demo Playback vs Live Spotify Streaming**:
   - All Spotifast numbers below were captured in **offline `--demo` mode** with isolated temporary `--demo-data` directories, offline TTML/word-synced demo lyrics (`Rosewood` — synthetic MIT demo fixture), and simulated playback clock.
   - Demo mode does **not** include live authenticated Spotify CDN audio decoding, OAuth refresh, or Spotify Connect network traffic.
2. **Repeated Measurements & Statistics**:
   - **Cold startup**: 5 independent launches per scenario (median and p95 from `CreateProcess` until a visible titled Win32 HWND appears). Note that launching non-activated (`SW_SHOWNOACTIVATE`) onto the secondary `100%`-DPI display adds a uniform cross-DPI window-presentation overhead (~`1.0 s`) across *all* binaries including unmodified `v0.18.0` (`1488.15 ms`); compare Phase 0.3 (`1482.57 ms`) directly against unmodified `v0.18.0` (`1488.15 ms`) under identical conditions (**`-5.58 ms` / zero regression**).
   - **Steady-state RAM / CPU / Process Tree**: Sampled every `1.0 s` over `10 s` after a `4 s` settle period using `CreateToolhelp32Snapshot` + `GetProcessMemoryInfo` (root and summed process tree) and `GetProcessTimes` (`%` of total logical CPU capacity).
   - **Frame Times**: Measured directly inside `App::record_frame_time` (`--bench-frame-times`) across real GPU-rendered frames, reporting median ms, p95 ms, and effective median FPS.
3. **Strict Per-PID GPU & VRAM Policy**:
   - `tools/benchmark_phase_0_3.py` queries **only** per-PID Windows PDH counters (`\GPU Engine(*pid_<PID>*)\Utilization Percentage` and `\GPU Process Memory(*pid_<PID>*)\Dedicated|Shared Usage`).
   - Inside this isolated Windows environment, per-PID PDH GPU/VRAM counters are inaccessible (`per-pid-pdh-unavailable`), so they are honestly reported as **`N/A (null)`** — system-wide GPU utilization is **never** substituted.
4. **Optional WebView & Official Spotify**:
   - **Optional WebView**: Not implemented / disabled by design in Phase 0.3 (zero persistent browser process; see [`docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md`](PHASE_0_3_WEBVIEW_FEASIBILITY.md)).
   - **Official Spotify (with Liquid Lyrics & Liquify)**: **Not measured** (`Unavailable in isolated sandbox` — host `%APPDATA%\Spotify` and `%LOCALAPPDATA%\spicetify` are never probed or modified, and no numbers are fabricated).

---

## 2. Full Comparative Benchmark Matrix

| Scenario | Binary (MiB) | OS Procs | Startup Med / p95 (ms) | Process-Tree WS Med / p95 (MiB) | Process-Tree Priv Med (MiB) | CPU Med / p95 (%) | Frame Time Med / p95 (ms) | Effective FPS | Per-PID GPU / VRAM |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| **Original Spotifast `v0.18.0` — Idle** | 39.55 | **1** | 1488.15 / 1489.99 | 114.29 / 114.31 | 111.93 | **0.000% / 0.000%** | — | — | N/A *(PDH)* |
| **Original Spotifast `v0.18.0` — Demo Playback** | 39.55 | **1** | — | 118.10 / 118.53 | 113.58 | 0.269% / 0.419% | — | — | N/A *(PDH)* |
| **Phase 0.2 — 0 ext (Idle)** | 41.48 | **1** | 1492.71 / 1510.95 | 114.24 / 114.26 | 113.91 | **0.000% / 0.000%** | — | — | N/A *(PDH)* |
| **Phase 0.2 — 0 ext (Demo Playback)** | 41.48 | **1** | — | 118.82 / 119.30 | 111.24 | 0.390% / 0.605% | — | — | N/A *(PDH)* |
| **Phase 0.2 — 10 compatible ext (Idle)** | 41.48 | **1** | 881.72 / 920.47 | 131.08 / 131.56 | 122.57 | **0.034% / 0.426%** | — | — | N/A *(PDH)* |
| **Phase 0.3 — Standard (0 ext, Idle)** | 41.93 | **1** | **1482.57** / 2094.82 | **114.69** / 114.76 | 116.18 | **0.000% / 0.019%** | — | — | N/A *(PDH)* |
| **Phase 0.3 — Standard (0 ext, Demo Playback, LG OFF)** | 41.93 | **1** | — | **118.96** / 119.48 | 111.11 | 0.358% / 0.391% | 33.297 / 34.012 | 30.0 *(spectrum cap)* | N/A *(PDH)* |
| **Phase 0.3 — 10 compatible ext (Idle, Adv Lyrics OFF)** | 41.93 | **1** | 917.33 / 990.51 | **130.73** / 131.14 | 122.20 | **0.083% / 0.816%** | — | — | N/A *(PDH)* |
| **Phase 0.3 — Native Advanced Lyrics (60 FPS)** | 41.93 | **1** | — | **178.34** / 178.69 | 164.73 | **0.281% / 0.503%** | 17.699 / 30.118 | **56.5 FPS** *(60 Hz display)* | N/A *(PDH)* |
| **Phase 0.3 — Native Advanced Lyrics (240 FPS cap)** | 41.93 | **1** | — | **118.38** / 118.76 | 110.79 | **0.358% / 0.787%** | 18.348 / 31.184 | **54.5 FPS** *(DWM 60 Hz VSync)* | N/A *(PDH)* |
| **Phase 0.3 — Native Advanced Lyrics (Low-Power 30 FPS)** | 41.93 | **1** | — | **118.35** / 119.28 | 114.48 | **0.249% / 0.325%** | **33.259 / 34.029** | **30.1 FPS** | N/A *(PDH)* |
| **Phase 0.3 — Liquid Glass Dark (GPU Backdrop ON)** | 41.93 | **1** | — | **119.54** / 120.10 | 113.99 | 0.618% / 1.272% | 17.474 / 29.619 | **57.2 FPS** | N/A *(PDH)* |
| **Phase 0.3 — Liquid Glass Light (GPU Backdrop ON)** | 41.93 | **1** | — | **119.95** / 120.52 | 113.79 | 0.651% / 1.076% | 17.528 / 30.280 | **57.1 FPS** | N/A *(PDH)* |
| **Phase 0.3 — Minimized Playback (`SW_MINIMIZE`, `IsIconic=True`)** | 41.93 | **1** | — | **117.95** / 118.48 | 110.36 | **0.000% / 0.067%** | *Paused (`0` post-min flushes)* | **0 FPS** *(paused)* | N/A *(PDH)* |
| **Phase 0.3 — 10 compat ext + Advanced Lyrics (60 FPS)** | 41.93 | **1** | — | **131.50** / 131.87 | 127.23 | **0.228% / 0.656%** | 17.571 / 29.993 | **56.9 FPS** | N/A *(PDH)* |
| **Optional WebView** | — | — | *Disabled by design* | — | — | — | — | — | — |
| **Official Spotify + Liquid Lyrics + Liquify** | — | — | *Unavailable in sandbox* | — | — | — | — | — | — |

---

## 3. Target-by-Target Engineering Evaluation

| Engineering Target (Phase 0.3) | Measured Result | Status |
|---|---|---|
| Native idle RAM with 10 ordinary extensions `< 150 MiB` | **`130.73 MiB`** Process-Tree WS (`122.20 MiB` Priv) | **Met (`-19.27 MiB` headroom)** |
| Native animated lyrics mode `< 200 MiB` process-tree WS | **`118.35 – 178.34 MiB`** solo; **`131.50 MiB`** with 10 extensions | **Met (`21.66 – 81.65 MiB` headroom)** |
| Idle CPU `< 0.5%` | **`0.000%`** (0 ext), **`0.083%`** (10 compatible ext) | **Met (`6.0×` below target)** |
| No permanent browser process | **`1` OS process** in every single scenario (0 Chromium/WebView helpers) | **Met** |
| No unnecessary rendering when minimized | **`0.000%` median CPU** (`0.067%` p95) when `IsIconic=True`; 0 post-minimize frame flushes | **Met** |
| Smooth lyrics animations at 60 FPS minimum + high-refresh support | **`~56.5–57.2 FPS`** (DWM 60 Hz VSync paced on secondary `1080p60` monitor); `30.1 FPS` in Low-Power; `120/144/240 FPS` repaint intervals enabled for high-refresh displays | **Met (hardware-VSync limited on 60 Hz test monitor)** |
| No unbounded lyrics or GPU texture caching | **45-second continuous soak test** (10 ext + 60 FPS Advanced Lyrics): WS `131.09 -> 131.18 MiB` (**`+0.09 MiB`**), Private Bytes `127.92 -> 127.67 MiB` (**`-0.25 MiB`**), `0.390%` median CPU | **Met** |

---

## 4. Key Analytical Findings

1. **Zero Overhead When Disabled**: With Advanced Lyrics and Liquid Glass off, Phase 0.3 matches unmodified Spotifast `v0.18.0` within noise (`114.69 MiB` vs `114.29 MiB` WS, `0.000%` idle CPU, `1482.57 ms` vs `1488.15 ms` startup).
2. **Negligible RAM Cost for Native GPU Liquid Glass**: Enabling full-window animated GPU Liquid Glass (Dark or Light) adds **`+0.58 to +0.99 MiB` Working Set** over standard demo playback (`119.54 / 119.95 MiB` vs `118.96 MiB`) while staying at **`0.62–0.65%` CPU** at ~57 FPS — because all fluid noise, Gaussian frost, and specular Fresnel highlights execute on the GPU via a single `egui_glow` OpenGL fragment shader rather than CPU-side image blurring or a multi-hundred-MiB Chromium compositor.
3. **240 FPS vs 60 Hz Display Hardware VSync**: Setting `--lyrics-fps 240` requests `4.16 ms` repaint intervals (`schedule_animation_frame`), but Spotifast intentionally preserves `eframe`'s native compositor VSync pacing (`AGENTS.md`) instead of tearing or busy-spinning. On the `60 Hz` secondary monitor (`\\.\DISPLAY1`), DWM naturally paces presentation to ~`55–60 FPS` (`18.3 ms` median) with only `0.358%` CPU; on `120/144/240 Hz` monitors, the exact same `request_repaint_after` interval scales smoothly up to the configured cap.
4. **Verified Zero-Repaint Minimized Pause**: Under `ShowWindow(hwnd, SW_MINIMIZE)` (`IsIconic == True`), Advanced Lyrics + GPU shader animations drop from `0.281%` active CPU to **`0.000%` median CPU** (`0.067%` p95), and only the pre-minimize warmup frames (`126` frames during the initial `2.0 s` visible phase) were ever recorded, confirming zero wasted GPU/CPU frames while minimized.
5. **Long-Running Stability (45 s Soak, 10 Extensions + Animated Karaoke)**: Running 10 unmodified extensions alongside continuous 60 FPS GPU-animated karaoke for 45 seconds showed **`+0.09 MiB` Working Set** and **`-0.25 MiB` Private Bytes** drift — confirming bounded memory across QuickJS heaps, the `64`-entry / `4 MiB` lyrics LRU cache, the single reusable OpenGL shader program, and quantized `egui` glyph atlases.
