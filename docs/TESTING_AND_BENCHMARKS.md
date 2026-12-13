# Testing & Scaling Benchmarks — Spotifast Phase 0.1

All figures below were measured directly on this Windows host (`Windows x86_64`, 16 logical CPUs, NVIDIA GeForce RTX 5070) against release binaries built with `cargo build --offline --release --no-default-features --features extensions,demo` vs the unmodified Spotifast `v0.18.0` (`f2c2d40a`) baseline demo binary. Every run used isolated temporary `--demo-data` and `--extensions-dir` directories so host Spotify/Spicetify files were never touched. Raw JSON telemetry is committed in [`docs/benchmarks/scaling_results.json`](benchmarks/scaling_results.json) and [`docs/benchmarks/baseline.json`](benchmarks/baseline.json).

---

## 1. Binary Footprint Comparison

| Build | Size (Bytes) | Size (MiB) | Delta vs Unmodified |
| --- | ---: | ---: | ---: |
| **Unmodified Spotifast v0.18.0 (`demo`)** | `41,473,024` | `39.55 MiB` | — |
| **Phase 0.1 Fork (`extensions,demo`)** | `43,168,256` | `41.17 MiB` | **`+1,695,232` bytes (`+1.62 MiB` / `+4.09%`)** |

For context, the host's installed Microsoft Edge WebView2 Runtime (`158.0.4370.61`) occupies **`1,151.28 MiB`** (`1,207,204,862` bytes) on disk.

---

## 2. Scaling Benchmarks: Unmodified Baseline vs 0, 1, 5, and 10 Enabled Extensions

Each configuration ran 5 startup trials (`EnumWindows` visible window latency), 8–10 seconds of steady-state **Idle** (`--demo-show playing-next`, paused), and 8–10 seconds of steady-state **Active Demo Playback** (`--demo-show player-bar-spectrum`, playing + spectrum visualizer).

| Configuration | Startup Median (ms) | Idle WS (MiB) | Idle Private (MiB) | Idle CPU (%) | Playback WS (MiB) | Playback Private (MiB) | Playback CPU (%) | System GPU Median (Idle / Play) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Unmodified Baseline (`v0.18.0`)** | `566.34` | `113.43` | `111.90` | `0.000%` | `117.85` | `115.08` | `0.266%` | `20.0%` / `19.0%` |
| **0 Enabled Extensions (`ext_0`)** | `432.19` | `113.13` | `113.65` | `0.000%` | `117.35` | `113.38` | `0.340%` | `10.5%` / `15.5%` |
| **1 Enabled Extension (`ext_1`)** | `515.29` | `119.99` | `112.18` | `0.033%` | `120.67` | `115.23` | `0.427%` | `11.5%` / `8.0%` |
| **5 Enabled Extensions (`ext_5`)** | `424.27` | `123.50` | `122.95` | `0.130%` | `125.01` | `120.22` | `1.073%` | `3.0%` / `18.0%` |
| **10 Enabled Extensions (`ext_10`)** | `488.25` | `127.92` | `122.11` | `1.074%` | `127.52` | `124.42` | `1.465%` | `9.5%` / `17.5%` |

### Exact Extension Sets Used in Each Benchmark Run
- **`ext_0` (0)**: Empty isolated `--extensions-dir`.
- **`ext_1` (1)**: `skipOrPlayLikedSongs.js` (MIT).
- **`ext_5` (5)**: `skipOrPlayLikedSongs.js`, `seekSong.js`, `wikify.js`, `songstats.js`, `featureshuffle.js` (all MIT).
- **`ext_10` (10)**: All 8 bundled MIT fixtures (`skipOrPlayLikedSongs.js`, `seekSong.js`, `wikify.js`, `songstats.js`, `featureshuffle.js`, `playNext.js`, `queueTime.js`, `volumePercentage.js`) plus 2 additional unmodified MIT extensions (`getCanvas.js`, `oldSidebar.js`).

### Honest Engineering Takeaways from the Scaling Numbers
1. **Zero overhead when unused (`ext_0`)**: With 0 extensions enabled, idle CPU is **`0.000%`**, Working Set (`113.13 MiB` vs `113.43 MiB`) and Playback RAM (`117.35 MiB` vs `117.85 MiB`) are within measurement noise of unmodified Spotifast, and startup remains under `0.44 s`.
2. **Sub-megabyte JS heap, ~1.0–1.4 MiB OS RAM per extension**: Across 10 concurrent isolated QuickJS-NG runtimes (`ext_10`), total Working Set grew by only **`+14.49 MiB`** (`+10.21 MiB` Private Bytes) over unmodified Spotifast — roughly **~1.0–1.4 MiB** OS memory per extension (of which **`505.6 KiB`** average is QuickJS C heap).
3. **Why `ext_10` idle CPU rose to `1.074%`**: In `ext_0`, `spotifast-ext-host` blocks on `mpsc::recv()` (`0.000%` CPU). In `ext_10`, four Tier C DOM-dependent scripts (`volumePercentage.js` polling every `200 ms`, `queueTime.js` every `1000 ms`, `getCanvas.js`, and `oldSidebar.js`) continuously schedule `setTimeout`/`setInterval` loops polling `document.querySelector(...)` for Spotify Chromium DOM elements that do not exist in `egui`. **Phase 0.2 recommendation**: add automatic exponential backoff or auto-suspend for extensions whose timer callbacks repeatedly query missing DOM selectors without registering native UI hooks.
4. **GPU telemetry note**: Windows per-PID PDH GPU counters return `0xC0000BC8` inside the sandboxed host environment, so `tools/benchmark_spotifast.py` records system-wide GPU utilization via `nvidia-smi` (RTX 5070). System GPU fluctuations (`3%–20%`) reflect desktop/host GPU activity rather than Spotifast extensions (which perform zero GPU work).

---

## 3. Measured Per-Extension QuickJS Heap (`Runtime::memory_usage()`)

Measured directly inside [`tests/spicetify_compat_regression.rs`](../tests/spicetify_compat_regression.rs) via QuickJS-NG's `Runtime::memory_usage().malloc_size`:

| Extension (Unmodified Source) | License | QuickJS Heap (KiB) | Registered Native Hooks | Missing DOM Selectors | Status |
| --- | --- | ---: | --- | ---: | --- |
| `skipOrPlayLikedSongs.js` | MIT (fixture) | `509.2 KiB` | `1` Account SubMenu (3 toggle items), `songchange` listener, `LocalStorage` | `0` | Running |
| `seekSong.js` | MIT (fixture) | `504.4 KiB` | `19` Mousetrap shortcuts (`0`–`9`, `,`, `.`, arrows, `-`, `+`, `=`) | `0` | Running |
| `playNext.js` | MIT (fixture) | `507.8 KiB` | `1` ContextMenu item (`Play Next`) | `0` | Running |
| `wikify.js` | MIT (fixture) | `506.4 KiB` | `1` ContextMenu item (`View Wiki`), `PopupModal` | `0` | Running |
| `songstats.js` | MIT (fixture) | `510.1 KiB` | `1` ContextMenu item (`View Song Stats`), `Locale` | `0` | Running |
| `featureshuffle.js` | MIT (fixture) | `507.4 KiB` | `1` ContextMenu item (`Create Feature Based Playlist`) | `0` | Running |
| `queueTime.js` | MIT (fixture) | `500.6 KiB` | `1` interval timer (`1000 ms`) | `0` (`<style>` ignored) | Running |
| `volumePercentage.js` | MIT (fixture) | `499.2 KiB` | `1` retry timer (`200 ms`) | `1` (`.main-nowPlayingBar-volumeBar`) | Running |
| **8 MIT Fixtures Average** | — | **`505.6 KiB`** (`4,045.2 KiB` total) | — | — | 8 / 8 Running |
| `autoSkipExplicit.js` *(external smoke)* | LGPL-2.1 (`spicetify/cli`) | `494.9 KiB` | `1` Account Menu toggle | `0` | Running |
| `autoSkipVideo.js` *(external smoke)* | LGPL-2.1 (`spicetify/cli`) | `492.5 KiB` | `songchange` listener | `0` | Running |
| `loopyLoop.js` *(external smoke)* | LGPL-2.1 (`spicetify/cli`) | `572.0 KiB` | Progress/loop logic | `2` | Running |
| `trashbin.js` *(external smoke)* | LGPL-2.1 (`spicetify/cli`) | `543.4 KiB` | Trashbin state/menus | `3` | Running |

---

## 4. Unmodified Extension Compatibility Report (Working vs Failing Functions)

Every `.js` file in [`tests/fixtures/spicetify_extensions/`](../tests/fixtures/spicetify_extensions/) is verified byte-for-byte against its upstream SHA-256 hash in `fixtures_are_unmodified_upstream_mit_sha256` ([`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md)).

| Extension | Overall Result | What Works (Verified End-to-End) | What Fails / Degrades & Exact Reason |
| --- | --- | --- | --- |
| **`skipOrPlayLikedSongs.js`** | **Full Native Working** | Registers `Play/Skip Liked Songs` submenu (`Play Liked Only`, `Skip Liked`, `Disable`) in native Account Menu; persists mode in `Spicetify.LocalStorage`; shows native Spotifast toast notification; automatically emits `Next` on `songchange` according to track `collection.in_collection` (liked) metadata. | None observed. |
| **`seekSong.js`** | **Full Native Working** | Registers all 19 YouTube-style `Spicetify.Mousetrap` shortcuts (`0`–`9`, `,`, `.`, `left`, `right`, `up`, `down`, `-`, `+`, `=`); verified `5` seeks to 50% duration (`100_000 ms`), `right` seeks +10s (`110_000 ms`), `up` increases volume, `+` triggers `Next`. | `window.addEventListener("keydown", ...)` preventing browser page scroll is a harmless no-op in `egui`. |
| **`playNext.js`** | **Partial Native Working (Tracks Work; Security Trap Validated)** | Registers `Play Next` context menu item; `shouldAdd` accepts `track`, `album`, `playlist`, `local` URIs; clicking `Play Next` on a **track** calls `Platform.PlayerAPI.getQueue()` + `Spicetify.addToQueue()` and emits `"Added to Play Next"` toast natively. | Clicking `Play Next` on an **album** or **playlist** calls `Spicetify.GraphQL.Request` (unmediated in Phase 0.1). Its dead-code `getToken()` helper (`Platform.AuthorizationAPI._tokenProvider._token.accessToken`) is **blocked and logged** with `[security:credential-access-denied]`. |
| **`wikify.js`** | **Partial Native Working** | Loads cleanly; reads `Spicetify.Locale.getLocale()`; registers `View Wiki` context menu item; `shouldAdd` accepts `track` & `artist` URIs and rejects `playlist` URIs; clicking opens native `PopupModal` fallback cleanly without crashing. | Fetching Spotify track/artist names & Wikipedia extracts calls `Spicetify.CosmosAsync.get(...)`, which is denied in Phase 0.1 (`compat:cosmos-unmediated`) until Phase 0.2's mediated API proxy is added. `<style>` injection (`beige` modal CSS) is ignored by `egui`. |
| **`songstats.js`** | **Partial Native Working** | Loads cleanly; resolves localized menu title via `Spicetify.Locale._locale`; registers `View Song Stats` context menu item; `shouldAdd` accepts `track` URIs and rejects `album`/`playlist` URIs. | Fetching audio features/album/artist data calls `Spicetify.CosmosAsync.get(...)` (unmediated in Phase 0.1). |
| **`featureshuffle.js`** | **Partial Native Working** | Loads cleanly; registers `Create Feature Based Playlist` context menu item; `shouldAdd` accepts `playlist` (`PLAYLIST_V2`) URIs and rejects `track` URIs. | Creating playlists and querying `/v1/audio-features` & `/v1/search` requires mediated `CosmosAsync` GET/POST (Phase 0.2). |
| **`queueTime.js`** | **Degraded (Tier C DOM/CSS)** | Loads cleanly without error; computes remaining queue duration every `1000 ms` from `Spicetify.Queue.nextTracks` + `Spicetify.Player.getDuration()` / `getProgress()`. | Displays time by injecting `<style>#queue-panel > div::after { content: var(--queue-remaining); }</style>` — CSS pseudo-elements are not applied to `egui`; recorded transparently as `dom_css_ignored`. |
| **`volumePercentage.js`** | **Degraded (Tier C DOM)** | Loads cleanly without crashing the host; records `.main-nowPlayingBar-volumeBar` in `ExtensionDescriptor.missing_dom_selectors` for user visibility in `Dialog::Extensions`. | Queries Spotify Desktop's `.main-nowPlayingBar-volumeBar` DOM node to append a `<span>` — no Chromium DOM exists in `egui`. |

---

## 5. Automated Test & Policy Verification Summary

- **Unmodified Spicetify Compatibility Regression Suite** (`cargo test --offline --no-default-features --features extensions,demo --test spicetify_compat_regression`): **7 / 7 passed (`0.07 s`)** — enforces SHA-256 fixture integrity, end-to-end execution of all 8 MIT fixtures, credential-scraping trap (`[security:credential-access-denied]`), heap bounds, and external official `spicetify/cli` smoke tests.
- **Extension Host & Native UI Unit Tests** (`cargo test --offline --no-default-features --features extensions,demo --lib extensions`): **7 / 7 passed (`0.11 s`)** — sandbox infinite-loop timeout (50 ms), OOM heap cap (8 MiB), stack cap (512 KiB), LocalStorage quota & atomic persistence, SSRF network policy, virtual-DOM `PopupModal` form round-trip, `Mousetrap` key combo parsing, and icon mapping.
- **Full Spotifast Library Suite** (`cargo test --offline --no-default-features --features extensions,demo --lib`): **Zero regressions** relative to the unmodified `v0.18.0` baseline (all 1,942 upstream passing tests + 7 new extension tests = **1,949 passed**, 4 ignored; only the same pre-existing sandboxed Windows Explorer COM `E_NOTIMPL 0x80004001` failure in `thumbbar::win::tests::the_vtable_offsets_match_the_object_explorer_hands_over`).
- **Upstream CI Policy Scripts**:
  - `.github/scripts/check-dependency-sources.py` — PASS (`rquickjs` sourced from `crates.io`).
  - `.github/scripts/check-new-settings.py --base main` — PASS (`src/settings.rs` untouched).
  - `.github/scripts/check-review-evidence.py` — PASS (zero binary captures/screenshots committed).
