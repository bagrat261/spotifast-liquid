# Phase 0.3 Reference Analysis — Liquid Lyrics, Liquify, Spicy Lyrics, SpotifyLyrics & Lyrics Plus

- **Date**: 2026-12-13
- **Branch**: `exp/phase-0.3-lyrics-liquid-glass`
- **Empirical QuickJS Probe**: [`tests/spicetify_compat_regression.rs`](../tests/spicetify_compat_regression.rs) (`optional_external_phase_0_3_liquid_lyrics_and_liquify_probe`)

---

## 1. Compatibility Classification Summary

| Project | Commit | License | Classification | Summary |
|---|---|---|---|---|
| **NMWplays/Liquid-Lyrics** | `f21a6572` | AGPL-3.0 | **Unsupported unmodified** -> **Native Equivalent built** | Loads in QuickJS (`2.67 MiB`), stalls on `Spicetify.React` and requires Chromium DOM, SVG `feDisplacementMap`, WebGL2 Worker (`@kawarp/core`), `Lenis`, `158 KiB` CSS, and blocked `spclient` color-lyrics. Replaced cleanly by Spotifast's MIT native Advanced Lyrics Engine + GPU Renderer. |
| **abirwalker/liquid-lyrics** | `6dd75568` | AGPL-3.0-only | **Unsupported unmodified** -> **Native Equivalent built** | Loads in QuickJS (`4.74 MiB`), stalls on `Spicetify.React` (`[scheduler:backoff]` engaged automatically) and depends on `@applemusic-like-lyrics/core` (`DomLyricPlayer`, `MeshGradientRenderer` WebGL2, `IndexedDB`, `ResizeObserver`). Replaced cleanly by Spotifast's native TTML/word-sync engine + spring-physics GPU renderer. |
| **NMWplays/Liquify** | `92aaf92f` | AGPL-3.0 | **Unsupported unmodified** (`theme.js` / `user.css`) -> **Generic `color.ini`/CSS-var Importer + Native Liquid Glass Equivalent** | `color.ini` is only 42 bytes (`text = FFFFFF`, `background = 000000`); `theme.js` (`755 KiB`, loads in `3.47 MiB` QuickJS) stalls on `Spicetify.React` and targets 50+ obfuscated Spotify Webpack CSS classes, SVG `feDisplacementMap`, and WebGL2 Workers. Spotifast imports `color.ini` + supported CSS variables generically and renders Liquid Glass natively via `egui_glow` GPU shaders. |
| **Spikerko/spicy-lyrics** | `710ce3fd` | AGPL-3.0 | **Unsupported unmodified** -> **Shared Native Lyrics Infrastructure** | Full React 19 + ReactDOM + `@nanostores/react` + `@tanstack/react-query` + `@kawarp/core` WebGL2 + `idb` + proprietary edge API app. Shares the exact same underlying feature requirements (TTML, word/syllable sync, duets, romanization, animated album-art shader, cinema/fullscreen mode) now served by Spotifast's universal native engine. |
| **spicetify/cli — Lyrics Plus** | `1246195f` | LGPL-2.1 | **Unsupported unmodified** (React Custom App) -> **Shared Native Lyrics Infrastructure** | React Custom App (`CustomApps/lyrics-plus/*`) + playbar button; calls `spclient` / `lrclib.net` / Netease / Genius. Spotifast already natively integrates authorized Spotify session lyrics + `lrclib.net` and now adds karaoke, romanization, furigana, offset, and local import. |
| **superhe11/SpotifyLyrics** | `e021d011` | None (All Rights Reserved) | **Unsupported / Blocked** | Loads in QuickJS (`839 KiB`), reports 14 missing Spotify DOM selectors + `[dom_css_ignored]`, and requires an external Express + WebSocket + headless **Puppeteer** Genius scraper on `http://localhost:3217/lyrics` (blocked by HTTPS-only & SSRF policy). |

---

## 2. Empirical Results Running Unmodified Bundles in QuickJS + Semantic VDOM

Executing `cargo test --offline --no-default-features --features extensions,demo --test spicetify_compat_regression optional_external_phase_0_3_liquid_lyrics_and_liquify_probe -- --nocapture` against the unmodified upstream bundles (read directly from the external git-ignored research folder) produced:

| Bundle | Size | QuickJS Status | Heap Used | Active / Backed-Off Timers | Observed Missing APIs / DOM / Diagnostics |
|---|---:|---|---:|---:|---|
| `nmw-liquid-lyrics.js` | `526,160 B` | `Running` *(stalled)* | `2.55 MiB` | `2` / `0` | `missing_apis=["Spicetify.React"]`, `menus=0`, `playbar=0`, `topbar=0` |
| `abir-liquid-lyrics.js` | `614,952 B` | `Running` *(backed off)* | `4.52 MiB` | `1` / `1` | `missing_apis=["Spicetify.React"]`, `[scheduler:backoff]` triggered cleanly |
| `nmw-liquify-theme.js` | `755,441 B` | `Running` *(stalled)* | `3.31 MiB` | `2` / `0` | `missing_apis=["Spicetify.React"]`, `menus=0`, `playbar=0`, `topbar=0` |
| `spotify-lyrics.js` | `18,526 B` | `Running` *(no-op)* | `819.5 KiB` | `1` / `0` | `14` missing Spotify DOM selectors (`#main`, `.Root`, `[data-testid="now-playing-widget"]`, etc.) + `[dom_css_ignored]` |

All 4 bundles were cleanly contained within Spotifast's `8 MiB` QuickJS heap limit with zero crashes, zero leaks, and zero host UI disruption.

---

## 3. Deep Technical Breakdown: Liquid Lyrics (NMWplays & abirwalker)

### 3.1 Spicetify API Dependencies
- `Spicetify.Platform.PlayerAPI` (`_state`, `getState()`, `_events`, `seekTo`, `pause`, `resume`, `skipToNext`, `skipToPrevious`)
- `Spicetify.Platform.PlaybackAPI` (`_events`, `getMuteHelper()`)
- `Spicetify.Platform.LibraryAPI` (`containsSync(uri)`, `contains`, `add`, `remove`)
- `Spicetify.Platform.History` (`location`, `listen`, `push`)
- `Spicetify.CosmosAsync` (`get`), `Spicetify.colorExtractor(uri)`, `Spicetify.showNotification`, `Spicetify.Menu.Item`, `Spicetify.Playbar.Button` / `Spicetify.Topbar.Button`.
- **Reusable APIs added to Spotifast in Phase 0.3** (`src/extensions/bootstrap.js`): `PlayerAPI._state`, `PlayerAPI._events`, `PlaybackAPI.getMuteHelper()`, `LibraryAPI.containsSync(uri)`, and `Spicetify.colorExtractor(uri)`.

### 3.2 DOM, CSS, Animation & Browser APIs That Prevent Pure-Native Unmodified Execution
1. **DOM Selectors**: `#main-view`, `.Root__right-sidebar`, `#Desktop_PanelContainer_Id`, `.bl1InWV_jfGCXZVygaOG` (hashed Webpack class), `.main-nowPlayingView-nowPlayingWidget`, `[data-testid="lyrics-npv-section"]`, `[data-testid="lyrics-button"]`, `[data-testid="fullscreen-mode-button"]`, `.main-nowPlayingBar-extraControls`, `#lyrics-cinema:not(:empty)`.
2. **CSS & Theme Variables**: `158.6 KiB` custom stylesheet (`styles.css`), CSS `backdrop-filter: blur(...)`, `url(#svg-filter)`, CSS custom properties (`--ll-*`, `--spice-*`), CSS keyframes and transforms.
3. **Browser Graphics / Workers**:
   - WebGL2 (`@kawarp/core`) running inside an `OffscreenCanvas` + `Blob` **Web Worker**.
   - Inline SVG `<filter>` with `feImage`, `feDisplacementMap` (per-channel R/G/B chromatic refraction offsets), and `feGaussianBlur`.
   - `Lenis` / `@applemusic-like-lyrics/core` requiring live browser layout geometry (`getBoundingClientRect`, `ResizeObserver`, `IntersectionObserver`, `requestAnimationFrame`).
4. **Storage & Dictionaries**: `localStorage` + `IndexedDB` (lyrics cache, custom sync store, instrumental marks), plus runtime HTTP fetches for `kuromoji` Japanese morphological dictionaries (multi-megabyte `.dat.gz` files).
5. **Lyrics Sources & Restrictions**: Both variants attempt `https://spclient.wg.spotify.com/color-lyrics/v2/track/<id>` via `CosmosAsync` (blocked by Spotifast's strict allowlist; Spotifast instead uses its own native authorized `librespot` playback session + `lrclib.net` + user-imported TTML/ELRC/LRC files).

---

## 4. Deep Technical Breakdown: Liquify Theme (`NMWplays/Liquify`)

- **`color.ini`** (`42` bytes): Contains only `[Base]\ntext = FFFFFF\nbackground = 000000`. Generic `color.ini` import captures standard Spicetify color schemes (`text`, `subtext`, `main`, `sidebar`, `player`, `card`, `button`, `button-active`, `notification`, `shadow`, etc.) for traditional Spicetify themes, **but cannot reproduce Liquify's glass refraction, floating playbar, or animated shader backdrop by itself**.
- **`user.css`** (`65.7 KiB`): Defines tunable variables (`--liquify-bg-blur`, `--liquify-bg-brightness`, `--liquify-glass-blur`, `--liquify-playbar-blur`, `--liquify-kawarp-brightness`, `--liquify-kawarp-contrast`) alongside heavy overrides of Spotify's obfuscated Webpack classes (`.ATzSlFakPhgCcp6m2wgQ`, `.e-10860-legacy-button`, etc.).
- **`theme.js`** (`755 KiB`): React-based settings modal (`SettingsContent.tsx`), SVG `feDisplacementMap` refraction host (`#liquify-filter-host`), and `@kawarp/core` WebGL2 background worker.
- **Architectural Split Implemented in Phase 0.3**:
  - **Generic Theme Infrastructure**: Clean-room parser for Spicetify `color.ini` sections + supported `--spice-*` and `--liquify-*` CSS custom properties (`blur`, `brightness`, `corner-radius`, `opacity`, palette colors), transparently reporting unsupported CSS selectors/rules instead of faking full CSS support.
  - **Native Liquid Glass Implementation**: Clean-room `egui_glow` OpenGL shader backdrop + translucent layered panels, Fresnel-inspired specular rim & refraction edge highlights, floating playback bar, dark/light variants, dynamic album-art color palette, and configurable transparency & corner radius.

---

## 5. Architectural Convergence Across All Lyrics Extensions

Liquid Lyrics (NMW & Abir), Spicy Lyrics, and Lyrics Plus all converge on the **exact same core pipeline**:
1. **Unified Lyrics Model**: Plain, Line-synced, Word/Syllable-synced (TTML + Enhanced LRC + LRC), instrumental interludes, background vocals (`ttm:role="x-bg"`), duet vocal alignment (`v1`/`v2` / `opposite-aligned`), track-local offset, and language annotations (romanization + furigana).
2. **Playback Clock & Cancellation**: High-precision interpolated playback clock synced to `App::now_playing()`, instant seek synchronization, and automatic generation-token cancellation on track change.
3. **Bounded Cache & Legal Providers**: Authorized Spotify session lyrics + `lrclib.net` + user-imported files inside a size-bounded LRU disk/memory cache (never fabricating word timestamps from line-only sources).
4. **Native GPU Presentation**: Smooth spring-scrolled karaoke + animated album-art GPU shader running inside Spotifast's existing single-process `egui`/`glow` renderer with automatic zero-CPU idle suspension when paused, minimized, occluded, or hidden.
