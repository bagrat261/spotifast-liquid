# Phase 0.4 Audit & Real Playback Verification

- **Date**: 2026-12-14
- **Branch**: `exp/phase-0.4-real-world-usability` (branched from `phase-0.3-final` @ `978e199`)
- **Host Hardware Inspected**:
  - GPU: **NVIDIA GeForce RTX 5070**
  - Secondary display (`\\.\DISPLAY1`, non-primary): **`1920×1080 @ 144 Hz`** (`pos=(-1920, 176)`)
  - Primary display (`\\.\DISPLAY2`, primary): **`2560×1440 @ 240 Hz`** (`pos=(0, 0)`)

---

## 1. Phase 0.3 Audit & Root-Cause Investigation

### 1.1 Memory Discrepancy Investigation (`178.34 MiB` vs `118.38 MiB` vs `131.50 MiB`)

In Phase 0.3, `Advanced Lyrics 60 FPS` reported `178.34 MiB` Working Set while `Advanced Lyrics 240 FPS` reported `118.38 MiB` and `10 extensions + Advanced Lyrics 60 FPS` reported `131.50 MiB`.

We reproduced all four workloads under **strictly identical conditions** (`--demo-size 1280x800`, fresh temporary `--demo-data`, same demo track & TTML lyrics, same `\\.\DISPLAY1` monitor, 2 consecutive full passes):

| Pass & Workload (`1280×800`, `\\.\DISPLAY1`, fresh cache) | Working Set Median (Min–Max) | Private Bytes Median | Explanation |
|---|---:|---:|---|
| **Pass 1 — AdvLyrics 60 FPS (0 ext)** | **179.35 MiB** (`179.12–180.13`) | 170.32 MiB | **Cold NVIDIA OpenGL GLSL JIT shader compilation** on first launch of binary (`nvoglv64.dll` compiler heap ≈ `+60.8 MiB`) |
| **Pass 1 — AdvLyrics 240 FPS (0 ext)** | **118.50 MiB** (`118.31–119.36`) | 118.45 MiB | NVIDIA disk `GLCache` hit — zero GLSL compiler heap |
| **Pass 1 — AdvLyrics 60 FPS (10 MIT ext)** | **131.35 MiB** (`131.28–132.34`) | 132.62 MiB | Warm GPU cache + `10` isolated QuickJS runtimes (`+12.85 MiB`) |
| **Pass 1 — Standard Idle (0 ext)** | **119.15 MiB** (`119.15–120.17`) | 121.70 MiB | Baseline native `egui` without custom GLSL shader |
| **Pass 2 — AdvLyrics 60 FPS (0 ext)** | **118.51 MiB** (`118.26–119.41`) | 113.84 MiB | **Identical to 240 FPS within `0.05 MiB`!** |
| **Pass 2 — AdvLyrics 240 FPS (0 ext)** | **118.46 MiB** (`118.34–119.52`) | 115.82 MiB | Identical warm steady state |
| **Pass 2 — AdvLyrics 60 FPS (10 MIT ext)** | **130.30 MiB** (`130.16–131.39`) | 129.66 MiB | Monotonic **`+11.79 MiB`** overhead (`~1.18 MiB`/ext) |
| **Pass 2 — Standard Idle (0 ext)** | **119.54 MiB** (`119.52–120.55`) | 120.50 MiB | Consistent baseline |

**Root Cause Confirmed**: The `~60 MiB` spike on the first Advanced Lyrics scenario was **not** a Spotifast memory leak or a difference between 60 FPS and 240 FPS. It was NVIDIA's in-process OpenGL driver (`nvoglv64.dll`) loading its GLSL compiler once per freshly built executable to populate `GLCache`. Every subsequent launch runs deterministically at **`118.5 MiB`** (0 extensions) and **`130.3–131.4 MiB`** (10 extensions). Phase 0.4 benchmarks will run one unmeasured warmup launch per binary and report cold-shader vs warm-cache figures transparently.

### 1.2 High-Refresh-Rate (`120 / 144 / 240 FPS`) Windows Timer-Granularity Bug Found & Fixed

Inspection of both displays revealed `\\.\DISPLAY1` is **`144 Hz`** and `\\.\DISPLAY2` is **`240 Hz`**, yet Phase 0.3's `--lyrics-fps 240` measured `18.35 ms` (`~54.5 FPS`, p95 `31.18 ms`).

- **Root Cause**: Calling `theme::visualiser_frame(ctx, Some(240))` schedules `ctx.request_repaint_after(4.16 ms)`. On Windows, `winit::ControlFlow::WaitUntil` snaps non-zero sub-`15.625 ms` waits to the default `64 Hz` (`15.625 ms`) OS timer tick — capping 120/144/240 FPS requests at ~`55–60 FPS` and producing ~`31 ms` p95 spikes whenever a frame straddles two ticks.
- **Fix (Phase 0.4 Milestone 1)**: In `src/ui/advanced_lyrics.rs::schedule_animation_frame`, when active high-refresh animation is requested (`fps >= 120` and not in Low-Power / reduced motion / background), delegate to upstream's `theme::visualiser_frame(ctx, Some(0))` (`ctx.request_repaint()`), allowing hardware OpenGL `SwapBuffers` VSync to pace animations smoothly at true `144 Hz` / `240 Hz` without busy-spinning or violating `AGENTS.md`'s VSync policy.

---

## 2. Real Spotify Authentication & Playback Subsystem Verification

Spotifast's real Spotify stack (`src/auth.rs`, `src/credentials.rs`, `src/api/`, `src/backend.rs`, `src/player.rs`, `src/sink.rs`, `src/eq.rs`, `src/vis.rs`, `src/zeroconf.rs`, `src/sonos.rs`, `src/cast.rs`, `src/soloist/`, `src/ui/winamp/`, `src/milkdrop.rs`) was audited against all 15 Phase 0.4 playback requirements. **Zero host credentials or existing Spotify/Spicetify files were accessed.**

| Capability | Implementation & Automated Verification Status | Live Interactive Verification Required |
|---|---|---|
| **Login & session restoration** | `src/auth.rs`, `src/credentials.rs`, `src/api/gateway.rs` — PKCE OAuth on loopback `127.0.0.1:8989`, Client ID validation, Windows Credential Manager + DPAPI portable backup (`adopt_profile`/`keep_profile`), sign-out cancellation (`gateway::tests::*`, `credentials::tests::*` pass). | User supplies personal Spotify Developer Client ID (`http://127.0.0.1:8989/login`), approves in browser, restarts app to verify session restore. |
| **Track playback (`librespot` & optional `Soloist`)** | `src/player.rs`, `src/sink.rs`, `src/soloist/` — `librespot 0.8` streaming up to 320 kbps, gapless playback, reconnect recovery, local files via `symphonia` (`player::tests::*`, `sink::tests::*`, `soloist::tests::*` pass). | Sign in with Spotify Premium account and play a catalog track & local file. |
| **Seeking** | `src/player.rs`, `src/sink.rs`, `src/vis.rs`, `src/lyrics_engine/mod.rs` — confirmed seeks discard queued audio, clear EQ/limiter history, and snap `PlaybackClock` immediately (`vis::tests::a_confirmed_seek_discards_the_processing_history`, `lyrics_engine::tests::playback_clock_*` pass). | Drag player-bar scrubber and click lyric lines in live playback to verify audio & karaoke jump cleanly. |
| **Queue management** | `src/app.rs` (`docs/_reference/queue.md` contract) — optimistic queue, Play Next, album resolution, reorder/remove, rate-limit `Retry-After` retry (`app::tests::*` queue suite passes). | Add tracks/albums to queue, use Play Next, verify order across track finishes. |
| **Playlists** | `src/api/client.rs`, `src/session_reads.rs`, `src/playlist_cover.rs` — create/rename/edit, duplicate confirmation, cover JPEG upload, session rootlist & folder order, single-copy duplicate removal (`api::*`, `demo::tests::*` pass). | Open owned & followed playlists, create/edit a test playlist, add/remove tracks. |
| **Search** | `src/backend.rs`, `src/ui/search.rs` — split personal/shared search, cancellation of stale queries, pagination (`api::models::tests::*`, `demo::tests::*` pass). | Search tracks/artists/albums/playlists live. |
| **Library** | `src/liked.rs`, `src/account_cache.rs`, `src/ui/sidebar.rs` — account-scoped cache, 15 min refresh, optimistic Like/Unlike, sorting & folders (`sidebar::ordering_tests::*`, `account_cache::tests::*` pass). | Save/unsave tracks and albums; verify sidebar sorting & persistence across restart. |
| **Spotify Connect / Cast / Sonos** | `src/zeroconf.rs`, `src/sonos.rs`, `src/cast.rs`, `src/device_history.rs` — mDNS discovery, Cast TLS device-auth verification, Sonos Connect routing, device transfer (`zeroconf::tests::*`, `cast::tests::*`, `sonos::tests::*` pass). | Open device picker on local LAN, transfer playback to/from phone or speaker. |
| **Volume controls** | `src/sink.rs`, `src/ui/player_bar.rs`, `src/app.rs` — local & remote volume, mute/unmute, post-EQ pre-volume visualizer tap (`vis::tests::full_scale_follows_the_volume_still_to_come` passes). | Adjust volume slider & mute on local and Connect devices. |
| **Playback position accuracy** | `PlaybackClock` (`src/lyrics_engine/mod.rs`) interpolates `position_ms` via `Instant::now()` with `<= 1 ms` resolution, pauses immediately on pause, and corrects drift cleanly on sync. | Verify synced karaoke alignment over a full 3–5 minute live track. |
| **Album artwork** | `src/images.rs`, `src/ui/liquid_shader.rs` — HiDPI cover selection (`64/300/640 px`), WebP/JPEG/PNG decode, bounded disk cache, dynamic palette extraction (`images::tests::*` pass). | Verify covers load across Home, Albums, Fullscreen Karaoke, and dynamic Liquid Glass color transitions. |
| **Track transitions** | `src/backend.rs` (`lyrics_abort`), `src/app.rs` — gapless transitions preserve EQ/limiter tail, cancel stale lyrics fetches via `AbortHandle`, and smoothly crossfade `AlbumColorAnimator`. | Let tracks finish naturally and skip Next/Previous rapidly; verify zero stale lyrics or audio glitches. |
| **Existing mini players & Winamp skins** | `src/winamp.rs`, `src/skin/`, `src/ui/winamp/` — classic `.wsz` Winamp skins + `.wmz` WMP skins, hot-reload watcher, pixel text shaping (`winamp::tests::*`, `skin::*` pass). | Toggle Mini Player from top bar / shortcut and load a `.wsz` skin. |
| **MilkDrop visualization** | `src/milkdrop.rs`, `src/ui/advanced_lyrics.rs` — feature-gated behind `#[cfg(feature = "milkdrop")]` (`projectm-sys`). Full MilkDrop backdrop integration preserved inside both Classic and Advanced Lyrics fullscreen modes. **Build note**: local portable `x86_64-pc-windows-gnu` toolchain lacks `vcpkg`/CMake `projectM` C++ headers, so portable Windows builds from this workstation omit `--features milkdrop` while upstream MSVC/vcpkg builds include it cleanly. | Build on MSVC + vcpkg with `--features milkdrop,extensions` (or test upstream CI artifact) to verify live projectM presets. |

---

## 3. User-Controlled Live Login Procedure (Zero Automated Credential Access)

To verify live Spotify playback manually with the Phase 0.4 portable release:
1. Register a personal Spotify app at `https://developer.spotify.com/dashboard` with Redirect URI `http://127.0.0.1:8989/login` and **Web API** enabled (Spotify Premium required for playback).
2. Launch `spotifast.exe` (without `--demo`).
3. Paste your Client ID on the sign-in screen and click **Sign in with Spotify** -> approve in your browser.
4. Open the device picker (or **Settings -> Playback**) to complete the one-time **local playback** (`librespot` on port `8898`) or **Spotify Soloist** approval.
5. Play any track — automatic lyrics retrieval (Local/User Edits -> Spotify Session -> LRCLIB) will start immediately, and you can toggle **Liquid Karaoke**, **Lyrics Editor**, **Theme Manager**, and **Marketplace** from the UI.
