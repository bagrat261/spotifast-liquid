# Spicetify Extension Dependency Analysis & Compatibility Matrix

This document records the static and manual dependency audit of **36 real, unmodified Spicetify extensions** (10 official extensions from `spicetify/cli` and 26 popular community extensions across 10 GitHub repositories, strictly excluding ad-blocking or subscription/DRM bypass scripts).

Raw machine-generated analysis data: [`docs/benchmarks/extension_analysis.json`](benchmarks/extension_analysis.json) (reproducible via `python tools/analyze_spicetify_extensions.py`).

## 1. Executive Summary (Compatibility Tier Distribution)

| Compatibility Tier | Count | Share | Architectural Mechanism |
|---|---:|---:|---|
| **Tier A (Native Direct Compatible)** | 6 | 16.7% | Runs unmodified on embedded QuickJS + native `egui` UI & Rust services |
| **Tier B (Partial / Degraded Native)** | 11 | 30.6% | Core lifecycle/menus/storage run natively; CosmosAsync/network/cosmetic DOM degraded or mediated |
| **Tier C (Needs Optional WebView)** | 13 | 36.1% | Requires React / `ReactDOM.render` / `Spicetify.ReactComponent` (Phase 0.2+ optional ephemeral WebView) |
| **Tier D (Unsupported DOM/WebAudio Patcher)** | 6 | 16.7% | Mutates proprietary Spotify Chromium DOM (`MutationObserver`/Bootstrap HTML) or WebAudio/Canvas overlays |

**Key finding**: **17/36 (47.2%)** of inspected real-world extensions fall into Tier A or Tier B and run natively or partially natively on an embedded QuickJS runtime with zero Chromium/Electron overhead.

## 2. Prioritized Shared API Surface (Ranked by Extension Reach)

| Priority | Spicetify API / Global | Extensions Using It | Share | Phase 0.1 Status |
|---:|---|---:|---:|---|
| 1 | `Spicetify.Player` | 24/36 | 66.7% | Implemented (native Rust playback bridge + events + legacy `.track` & modern `.item`) |
| 2 | `Spicetify.Platform` | 24/36 | 66.7% | Safe subset implemented (`ClipboardAPI`, `History`, `PlayerAPI`, `PlaybackAPI`, `LibraryAPI`); `AuthorizationAPI`/tokens strictly blocked |
| 3 | `Spicetify.showNotification` | 15/36 | 41.7% | Implemented (native Spotifast toast overlay) |
| 4 | `Spicetify.CosmosAsync` | 13/36 | 36.1% | Controlled stub / mediated boundary (raw OAuth token access prohibited; Phase 0.2 read-only mediation) |
| 5 | `Spicetify.URI` | 13/36 | 36.1% | Implemented (full parser, `Type` enum, static predicates, URL/base62/hex helpers) |
| 6 | `Spicetify.LocalStorage` | 12/36 | 33.3% | Implemented (atomic quota-enforced JSON store in Spotifast state dir + `window.localStorage`) |
| 7 | `Spicetify.React` | 12/36 | 33.3% | Unsupported natively (defer to optional ephemeral WebView in Phase 0.2+) |
| 8 | `Spicetify.Locale` | 11/36 | 30.6% | Implemented (`_locale`, `getLocale()`, `get()`) |
| 9 | `Spicetify.PopupModal` | 11/36 | 30.6% | Implemented (native `egui` dialog supporting text + generic virtual DOM form widgets) |
| 10 | `Spicetify.ContextMenu` | 10/36 | 27.8% | Implemented (native `egui` right-click menus + dynamic `shouldAdd(uris)` evaluation) |
| 11 | `Spicetify.ReactDOM` | 10/36 | 27.8% | Unsupported natively (defer to optional ephemeral WebView in Phase 0.2+) |
| 12 | `Spicetify.Menu` | 9/36 | 25.0% | Implemented (native account menu `Item`/`SubMenu` with checkmark state) |
| 13 | `Spicetify.SVGIcons` | 9/36 | 25.0% | Implemented (standard icon registry mapped to native `egui` glyphs) |
| 14 | `Spicetify.GraphQL` | 8/36 | 22.2% | Deferred (mediated read-only queries in Phase 0.2 without exposing user tokens) |
| 15 | `Spicetify.Queue` | 7/36 | 19.4% | Implemented (live queue snapshot + `addToQueue`/`removeFromQueue` hooks) |
| 16 | `Spicetify.ReactComponent` | 5/36 | 13.9% | Unsupported natively (Spotify proprietary React components) |
| 17 | `Spicetify.Tippy` | 5/36 | 13.9% | Implemented as safe no-op tooltip metadata shim (native `egui` hover tooltips) |
| 18 | `Spicetify.TippyProps` | 5/36 | 13.9% | Evaluated / Low frequency |
| 19 | `Spicetify.Topbar` | 5/36 | 13.9% | Implemented (`Topbar.Button` rendered natively in Spotifast topbar) |
| 20 | `Spicetify.Playbar` | 5/36 | 13.9% | Implemented (`Playbar.Button` & `Playbar.Widget` rendered natively in player bar) |
| 21 | `Spicetify.Mousetrap` | 4/36 | 11.1% | Implemented (`bind`/`unbind` forwarded to native `egui` keyboard handler) |
| 22 | `Spicetify.addToQueue` | 3/36 | 8.3% | Evaluated / Low frequency |

## 3. Web Platform Globals, DOM Selectors & CSS Variables Observed

### Browser / Web Globals Frequency
| Global / API | Extensions | Phase 0.1 Handling |
|---|---:|---|
| `setTimeout/setInterval` | 35/36 | Implemented on `spotifast-ext-host` event loop (max 64 timers/ext, >=10 ms interval floor) |
| `document.head/style` | 16/36 | Virtual diagnostic sink (records ignored CSS injections without crashing pure-API extensions) |
| `fetch` | 10/36 | Blocked by default (`NetworkPolicy::DenyByDefault` + SSRF private-IP rejection) |
| `localStorage` | 7/36 | Implemented (shares isolated quota-enforced `LocalStorageService` with `Spicetify.LocalStorage`) |
| `Canvas` | 5/36 | Unsupported in QuickJS (Spotifast provides native visualizers & MilkDrop) |
| `window.open` | 2/36 | Blocked / not exposed to prevent arbitrary URI/shell launches from untrusted scripts |
| `WebSocket` | 1/36 | Blocked by default (prevents unauthenticated local/remote exfiltration) |
| `navigator.clipboard` | 1/36 | Implemented (`writeText` routed safely through native `Action::CopyText`) |

### Most Frequent Spotify-Specific DOM Selectors & CSS Variables
- **Top Spotify DOM selectors** (non-portable Chromium/React internals): `[data-testid=` (3), `.main-trackCreditsModal-header` (3), `h1.main-type-alto` (3), `.main-nowPlayingBar-left` (2), `.Root__main-view h1` (1), `.Root__main-view h2` (1), `.Root__main-view h3` (1), `.Root__main-view a` (1), `.Root__main-view .main-entityHeader-background` (1), `.Root__main-view img` (1), `.main-yourLibraryX-navLinkActive` (1), `.main-skipBackButton-button` (1)
- **Top CSS variables**: `--spice-text` (16), `--spice-rgb-shadow` (11), `--spice-rgb-text` (10), `--spice-subtext` (6), `--spice-button` (6), `--spice-button-disabled` (6), `--spice-card` (5), `--spice-main-elevated` (3), `--spice-custom-link-hover` (3), `--spice-custom-success` (3), `--spice-player` (2), `--spice-highlight-elevated` (2)
- **Security finding from real extension source**: `daksh2k/playNext.js` (line 33) directly reads `Spicetify.Platform.AuthorizationAPI._tokenProvider._token.accessToken` to send bearer-authenticated `fetch()` requests. Spotifast explicitly traps and denies `AuthorizationAPI` / `Session` token reads (`[security:credential-access-denied]`) to satisfy the zero-credential-exposure invariant.

## 4. Full 36-Extension Compatibility Matrix

| # | Extension | License | Tier | Key `Spicetify.*` APIs | DOM / React / CSS | Documented Compatibility Rationale |
|---:|---|---|---|---|---|---|
| 1 | `cli/autoSkipExplicit.js` | `LGPL-2.1` | **Tier A** | `Events`, `LocalStorage`, `Menu`, `Player`, `Queue` | None | Pure Spicetify.Events.webpackLoaded + LocalStorage + Menu.Item + Player(songchange/next); zero Chromium DOM dependency |
| 2 | `cli/autoSkipVideo.js` | `LGPL-2.1` | **Tier A** | `Player`, `Queue` | None | Pure Spicetify.Player(songchange/data/next) + Queue; zero Chromium DOM dependency |
| 3 | `cli/bookmark.js` | `LGPL-2.1` | **Tier C** | `ContextMenu`, `CosmosAsync`, `GraphQL`, `Locale`, `Platform`, `Player` (+9) | React, 6 DOM sel, 4 CSS vars | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 4 | `cli/fullAppDisplay.js` | `LGPL-2.1` | **Tier C** | `Config`, `GraphQL`, `Keyboard`, `LocalStorage`, `Locale`, `Mousetrap` (+7) | React, 4 CSS vars | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 5 | `cli/keyboardShortcut.js` | `LGPL-2.1` | **Tier B** | `CosmosAsync`, `Keyboard`, `Mousetrap`, `Platform`, `Player` | 1 DOM sel, 2 CSS vars | uses Spicetify.CosmosAsync/GraphQL; queries 1 Spotify DOM selector(s) |
| 6 | `cli/loopyLoop.js` | `LGPL-2.1` | **Tier D** | `LocalStorage`, `Playbar`, `Player`, `showNotification` | 1 DOM sel, 2 CSS vars | Polls document.querySelector('[data-testid="playback-progressbar"]') to inject [ / ] markers & DOM contextmenu directly onto Chromium progress bar |
| 7 | `cli/popupLyrics.js` | `LGPL-2.1` | **Tier D** | `Config`, `PopupModal`, `SVGIcons`, `Topbar`, `URI` | 3 CSS vars | requires HTML5 Canvas overlay |
| 8 | `cli/shuffle+.js` | `LGPL-2.1` | **Tier B** | `ContextMenu`, `CosmosAsync`, `GraphQL`, `LocalStorage`, `Locale`, `Menu` (+7) | 4 CSS vars | uses Spicetify.CosmosAsync/GraphQL |
| 9 | `cli/trashbin.js` | `LGPL-2.1` | **Tier B** | `ContextMenu`, `LocalStorage`, `Menu`, `Platform`, `Playbar`, `Player` (+5) | 3 DOM sel, 4 CSS vars | Core skip/storage/ContextMenu/Menu/Playbar.Widget/PopupModal logic is API-driven; startup checks [data-testid='control-button-skip-back'] for skip-back direction |
| 10 | `cli/webnowplaying.js` | `LGPL-2.1` | **Tier B** | `CosmosAsync`, `Platform`, `Player` | None | uses Spicetify.CosmosAsync/GraphQL; uses external network fetch/WebSocket (blocked by default sandbox policy) |
| 11 | `daksh2k/playNext.js` | `MIT` | **Tier B** | `ContextMenu`, `CosmosAsync`, `GraphQL`, `Locale`, `Platform`, `Player` (+4) | None | ContextMenu + URI + Queue logic works; album/playlist expansion uses CosmosAsync/GraphQL and line 33 reads AuthorizationAPI._tokenProvider._token.accessToken (blocked by security policy) |
| 12 | `daksh2k/volumePercentage.js` | `MIT` | **Tier B** | `Platform`, `Player` | 1 DOM sel | queries 1 Spotify DOM selector(s) |
| 13 | `daksh2k/savePlaylists.js` | `MIT` | **Tier D** | `ContextMenu`, `CosmosAsync`, `Platform`, `URI`, `showNotification` | None | requires HTML5 Canvas overlay |
| 14 | `daksh2k/auto-skip` | `MIT` | **Tier C** | `CosmosAsync`, `GraphQL`, `Locale`, `Menu`, `Platform`, `Player` (+4) | React, 1 DOM sel | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 15 | `daksh2k/full-screen` | `MIT` | **Tier C** | `CosmosAsync`, `GraphQL`, `LocalStorage`, `Locale`, `Mousetrap`, `Platform` (+10) | React, 2 DOM sel, MutationObserver, 5 CSS vars | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 16 | `tetrax10/seekSong.js` | `MIT` | **Tier A** | `Mousetrap`, `Player` | None | Pure Spicetify.Player + Spicetify.Mousetrap keybind extension; zero Chromium DOM dependency |
| 17 | `tetrax10/skipOrPlayLikedSongs.js` | `MIT` | **Tier A** | `LocalStorage`, `Menu`, `Player`, `showNotification` | None | Pure Spicetify.Player + LocalStorage + Menu.Item/SubMenu + showNotification; zero Chromium DOM dependency |
| 18 | `tetrax10/sortByPlayCount.js` | `MIT` | **Tier C** | `ContextMenu`, `CosmosAsync`, `LocalStorage`, `Menu`, `Platform`, `Player` (+7) | React, 2 DOM sel, 7 CSS vars | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 19 | `tetrax10/spotifyGenres.js` | `MIT` | **Tier D** | `CosmosAsync`, `LocalStorage`, `Platform`, `Playbar`, `Player`, `PopupModal` (+1) | 2 DOM sel, MutationObserver, 9 CSS vars | mutates Spotify DOM (2 internal selectors) |
| 20 | `tetrax10/spotifyBackup.js` | `MIT` | **Tier C** | `CosmosAsync`, `LocalStorage`, `Menu`, `Platform`, `PopupModal`, `React` (+2) | React, 2 DOM sel, 7 CSS vars | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 21 | `theblockbuster1/sleepTimer.js` | `MIT` | **Tier D** | `Playbar`, `Player` | MutationObserver, 9 CSS vars | Injects 10k-line Bootstrap HTML/CSS panel into div.main-nowPlayingBar-extraControls via MutationObserver + insertAdjacentHTML |
| 22 | `theblockbuster1/queueTime.js` | `MIT` | **Tier A** | `Player`, `Queue` | 1 CSS vars | Uses core Spicetify JS APIs backed natively by QuickJS + egui |
| 23 | `theblockbuster1/coverAmbience.js` | `MIT` | **Tier D** | `ContextMenu`, `CosmosAsync`, `GraphQL`, `Platform`, `Player`, `PopupModal` (+1) | 3 DOM sel, MutationObserver, 9 CSS vars | mutates Spotify DOM (3 internal selectors) |
| 24 | `rxri/featureshuffle.js` | `MIT` | **Tier B** | `ContextMenu`, `URI` | None | ContextMenu + URI work natively; makePlaylist calls CosmosAsync (/v1/me, /v1/playlists, /v1/audio-features) requiring mediated API |
| 25 | `rxri/songstats.js` | `MIT` | **Tier B** | `Locale`, `PopupModal`, `URI` | 2 CSS vars | ContextMenu + URI + Locale + PopupModal work natively; stats fetch uses CosmosAsync (/v1/audio-features, /v1/tracks) |
| 26 | `rxri/wikify.js` | `MIT` | **Tier B** | `ContextMenu`, `URI` | None | ContextMenu + URI + Locale + PopupModal work natively; Wikipedia/Spotify fetch uses CosmosAsync (caught cleanly with fallback modal) |
| 27 | `rxri/phraseToPlaylist.js` | `MIT` | **Tier C** | `Events`, `PopupModal`, `Topbar`, `showNotification` | None | Uses Spicetify.Events, Topbar.Button, PopupModal, plus React/ReactDOM.render (ButtonPrimary + textarea) and CosmosAsync |
| 28 | `rxri/oldSidebar.js` | `MIT` | **Tier B** | `Platform` | 2 DOM sel | queries 2 Spotify DOM selector(s) |
| 29 | `ohitstom/sleepTimer.js` | `GPL-3.0` | **Tier C** | `Platform`, `Player`, `React`, `ReactComponent`, `ReactDOM`, `Tippy` (+2) | React, 2 DOM sel, MutationObserver, 1 CSS vars | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 30 | `ohitstom/quickQueue.js` | `GPL-3.0` | **Tier C** | `LocalStorage`, `Locale`, `Menu`, `Platform`, `React`, `ReactDOM` (+4) | React, MutationObserver | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 31 | `ohitstom/playbarClock.js` | `GPL-3.0` | **Tier C** | `Platform`, `React`, `ReactComponent`, `ReactDOM`, `Tippy`, `TippyProps` | React, 2 DOM sel, MutationObserver, 1 CSS vars | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 32 | `ohitstom/volumePercentage.js` | `GPL-3.0` | **Tier A** | `Platform`, `Tippy`, `TippyProps` | 2 CSS vars | Uses core Spicetify JS APIs backed natively by QuickJS + egui |
| 33 | `ohitstom/toggleDJ.js` | `GPL-3.0` | **Tier C** | `Locale`, `Platform`, `React`, `ReactDOM`, `showNotification` | React | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 34 | `hoeci/sort-play.js` | `MIT` | **Tier C** | `ContextMenu`, `CosmosAsync`, `GraphQL`, `LocalStorage`, `Locale`, `Platform` (+7) | React, 15 DOM sel, MutationObserver, 7 CSS vars | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 35 | `theRealPadster/hidePodcasts.js` | `GPL-3.0` | **Tier C** | `Locale`, `Menu`, `Platform`, `Player`, `React`, `ReactDOM` | React, 1 DOM sel, MutationObserver | Relies on Spicetify.React/ReactDOM or Spotify ReactComponent tree |
| 36 | `itsmeow/getCanvas.js` | `MIT` | **Tier B** | `Platform`, `Player` | None | uses external network fetch/WebSocket (blocked by default sandbox policy) |

## 5. Documented Reasons for Unsupported Functionality

1. **Spotify Internal DOM & CSS Selectors (`.main-*`, `.Root__*`, `[data-testid=...]`)**: Spotifast renders a native immediate-mode `egui` UI over OpenGL (`glow`), not Chromium HTML/CSS. Emulating Spotify's ever-changing proprietary React DOM tree would require shipping a full browser engine and reimplementing Spotify Web Player's internal markup, directly contradicting native performance goals and upstream maintainability.
2. **`Spicetify.React`, `ReactDOM`, `ReactComponent`, `ReactHook`, `ReactQuery`**: Extensions and Custom Apps that mount JSX/React component trees depend on React reconciler internals and Spotify's bundled design-system components. These belong strictly in an **opt-in ephemeral out-of-process WebView** (evaluated in `docs/WEBVIEW_EVALUATION.md`), never inside the default native UI loop.
3. **Direct OAuth Token & Credential Access (`Spicetify.Platform.AuthorizationAPI`, `Session.accessToken`)**: Deliberately denied for security. Extensions must never receive raw Spotify account tokens; catalog operations should instead be exposed through audited, least-privilege Rust backend mediators in Phase 0.2.
4. **Unrestricted `fetch()` / `WebSocket` / `AudioContext` / `Canvas`**: Blocked by default in the QuickJS sandbox to prevent SSRF, credential exfiltration, and background CPU/GPU drain. Audio DSP (equalizer, spectrum, waveform, MilkDrop) is already handled natively in Spotifast's Rust audio pipeline.
