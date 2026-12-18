# Spicetify Extension Compatibility Matrix (Phase 0.2 – Phase 0.4.1)

- **Date**: 2026-12-18
- **Branch**: `exp/phase-0.4.1-stabilization-validation`
- **Test Harness**: [`tests/spicetify_compat_regression.rs`](../tests/spicetify_compat_regression.rs) (17 automated tests: 29 unmodified upstream extensions verified byte-for-byte via SHA-256 + empirical runtime probes on 4 Phase 0.3 external AGPL/LGPL lyrics & theme bundles) + [`tests/phase_0_3_lyrics_and_themes.rs`](../tests/phase_0_3_lyrics_and_themes.rs) (8 integration tests) + [`tests/phase_0_4_usability_and_security.rs`](../tests/phase_0_4_usability_and_security.rs) (5 integration tests) + [`tests/phase_0_4_1_validation.rs`](../tests/phase_0_4_1_validation.rs) (9 offline tests + 1 live LRCLIB multi-language integration test verifying Marketplace provenance/tamper auditing, unpinned remote digest confirmation, snapshot deduplication, and detached VDOM pruning).
- **License Segregation**: 23 MIT-licensed extensions in `tests/fixtures/spicetify_extensions/`; 6 official LGPL-2.1 `spicetify/cli` extensions segregated strictly as test-only fixtures in `tests/fixtures/spicetify_extensions_lgpl/` (never compiled into `spotifast.exe`); all Phase 0.3 AGPL-3.0 / All-Rights-Reserved reference projects inspected strictly outside git in `C:\Users\shama\.gemini\antigravity\scratch\spicetify-reference\`.

---

## 1. Summary Breakdown (29 Tested Unmodified Extensions)

| Classification | Count | Share | Extensions |
|---|---:|---:|---|
| **Fully functional** (live native, zero mock needed) | **10** | 34.5% | `skipOrPlayLikedSongs.js`, `seekSong.js`, `autoSkipExplicit.js`, `autoSkipVideo.js`, `trashbin.js`, `volumePercentage.js`, `queueTime.js`, `writeify.js`, `formatColors.js`, `playNext.js` *(tracks live; albums/playlists verified via mediated `GraphQL` mock)* |
| **Partially functional** (core works natively or requires explicit host permission / Spotify Web API availability) | **5** | 17.2% | `wikify.js` *(live native UI + verified end-to-end with `MockCosmosTransport` once `en.wikipedia.org` granted)*, `songstats.js` *(renders 14-row native `egui::Grid` under controlled test fixture; blocked live by Spotify Dev Mode `/v1/audio-features` deprecation)*, `featureshuffle.js` *(context menu & UI work; live `/v1/audio-features` deprecated by Spotify Dev Mode)*, `keyboardShortcut.js` *(global shortcuts `m`, `/`, `shift+h`, `shift+l`, `ctrl+arrows` work; Vim DOM overlay unsupported)*, `keyboardShortcutMy.js` *(same)* |
| **Loads but does not function** (missing specific DOM container; safely contained/backed off) | **2** | 6.9% | `seekSongMyKeybinds.js` *(awaits `.Root__main-view .os-viewport` before binding keys)*, `loopyLoop.js` *(requires pixel geometry on `.playback-bar__progress-time-elapsed` -> adaptive backoff / auto-suspend)* |
| **Unsupported** (requires `Spicetify.React` / `ReactDOM.render` or arbitrary CSS layout skinning) | **10** | 34.5% | `shuffle+.js`, `phraseToPlaylist.js`, `autoSkip.js`, `sortByPlayCount.js`, `sortByRating.js`, `spotifyBackup.js`, `spotifyGenres.js`, `savePlaylists.js`, `oldSidebar.js`, `CoverAmbience.js` |
| **Blocked for security or API restrictions** (undocumented internal `spclient` / protobuf endpoints) | **2** | 6.9% | `playEnhancedSongs.js`, `getCanvas.js` |

> **Key Progression vs Phase 0.1**:
> - Phase 0.1 had **2** fully functional unmodified extensions (`skipOrPlayLikedSongs.js`, `seekSong.js`) and **0** working DOM/modal/CosmosAsync extensions.
> - Phase 0.2 achieves **10 Fully Functional + 5 Partially Functional (15 / 29 = 51.7% functionally active)** with **zero modifications to upstream JavaScript** and **zero Chromium/WebView processes**, while the remaining 14 extensions cleanly report `missing_apis` / `missing_dom_selectors`, enter adaptive backoff / auto-suspension (`0%` idle CPU), or are transparently blocked by security policy.

---

## 2. Detailed Per-Extension Verification Table (All 29 Unmodified Extensions)

> **Test Type Legend**:
> - **Live Native**: Verified directly against Spotifast's native QuickJS host & `egui` snapshot with zero mocked network responses.
> - **Mock-Backed (`CosmosAsync`)**: Verified with `MockCosmosTransport` fixtures because Spotify Web API calls / Wikipedia require live credentials or external network access unavailable in offline CI tests (and `/v1/audio-features` is deprecated in Spotify Development Mode).

| # | Extension | License | Priority | Classification | Test Mode | Verified Actual Behavior & Diagnostic Notes |
|---|---|---|---|---|---|---|
| 1 | `skipOrPlayLikedSongs.js` | MIT | High | **Fully functional** | Live Native | Registers Account Menu toggle, flips `isEnabled`, auto-skips unliked tracks (`ExtensionHostEvent::Next`) and leaves liked tracks playing |
| 2 | `seekSong.js` | MIT | High | **Fully functional** | Live Native | Registers 19 `Mousetrap` shortcuts (`0`–`9`, arrows, `+`/`-`, `.`, `,`); verified `5` -> `Seek(100_000)`, `right` -> `Seek(~110_000)`, `up` -> `SetVolume`, `+` -> `Next` |
| 3 | `playNext.js` | MIT | **Priority** | **Fully functional** | Live Native + Mock-Backed (`GraphQL`) | Filters track/album/playlist URIs; **Live**: inserts track at front of queue (`ExtensionHostEvent::PlayNext`) + toast; **Mock-Backed**: resolves album tracks via mediated `Spicetify.GraphQL.Request(getAlbumNameAndTracks)` -> `PlayNext` (2 tracks). Token-scraping line `:33` trapped cleanly |
| 4 | `volumePercentage.js` | MIT | **Priority** | **Fully functional** | Live Native | Finds semantic `.main-nowPlayingBar-volumeBar` anchor, reacts to `Platform.PlaybackAPI._events` `"volume"` with **0 active timers**, projects `75%` -> `40%` into native playbar status slot |
| 5 | `queueTime.js` | MIT | **Priority** | **Fully functional** | Live Native | Computes remaining playback + queue time every 1 s, writes `:root --queue-remaining`, projects `"00:06:00 Remaining"` into native Queue header badge |
| 6 | `autoSkipExplicit.js` | LGPL-2.1 (test) | **Priority** | **Fully functional** | Live Native | Registers toggle in Account Menu; skips explicit track (`Next`) while leaving clean track playing |
| 7 | `autoSkipVideo.js` | LGPL-2.1 (test) | High | **Fully functional** | Live Native | Listens to `songchange` + `metadata["media.type"] === "video"`; skips video items (`Next`) |
| 8 | `trashbin.js` | LGPL-2.1 (test) | **Priority** | **Fully functional** | Live Native | Context menu throws song/artist into trashbin (`LocalStorage`), auto-skips trashed song on play, listens to semantic `[data-testid="control-button-skip-back"]` click so stepping back bypasses auto-skip, and renders `.setting-row` switches/reset buttons natively in `PopupModal` *(browser `showSaveFilePicker` export button unsupported)* |
| 9 | `writeify.js` | MIT | High | **Fully functional** | Live Native | Registers `"Add Note"` context menu, opens `PopupModal` with multiline `<textarea>` + `Save` button mounted in semantic VDOM, persists per-track notes in isolated `LocalStorage`, and reloads them on re-open |
| 10 | `formatColors.js` | MIT | Medium | **Fully functional** | Live Native | Registers Topbar button `"Format Colors"`, reads Spotifast's active `Palette` reflected in `document.styleSheets[0].rules[0].cssText`, copies formatted INI colors via `ClipboardAPI`, and opens `"Formatted Colors"` modal |
| 11 | `wikify.js` | MIT | **Priority** | **Partially functional** | Live Native + Mock-Backed (`CosmosAsync`) | Filters track/artist URIs; enforces default-deny external HTTPS (`security:permission-denied` + surfaces `net:https:en.wikipedia.org` in Manager UI); once granted, fetches track + Wikipedia summary via `CosmosAsync` and displays extract in `PopupModal` *(live Spotify catalog read requires authenticated session)* |
| 12 | `songstats.js` | MIT | **Priority** | **Partially functional** | Mock-Backed (`CosmosAsync`) | Filters track URIs; under strict Spotify Dev Mode returns honest `403 compat:spotify-dev-mode-restricted` on `/v1/audio-features`; under controlled fixture (`MockCosmosTransport::new(true)`), renders 14-row `.stats-table` as a native `egui::Grid` (`VirtualFormWidget::Table`) |
| 13 | `featureshuffle.js` | MIT | **Priority** | **Partially functional** | Live Native + Mock-Backed (`CosmosAsync`) | Registers playlist context menu & UI cleanly; relies on Spotify's deprecated `/v1/audio-features` endpoint (honestly rejected with `403 compat:spotify-dev-mode-restricted` in live Dev Mode) |
| 14 | `keyboardShortcut.js` | LGPL-2.1 (test) | High | **Partially functional** | Live Native | Constructs `new Spicetify.Mousetrap(document)` and registers native playback/navigation shortcuts (`m`, `/`, `shift+h`, `shift+l`, `ctrl+left/right/up/down`); Chromium DOM scrolling (`j`/`k`) & Vim link overlay (`f`) require full DOM geometry |
| 15 | `keyboardShortcutMy.js` | MIT | Medium | **Partially functional** | Live Native | Same as `keyboardShortcut.js`: playback/navigation shortcuts bind cleanly; DOM scroll/Vim overlay unsupported |
| 16 | `seekSongMyKeybinds.js` | MIT | Medium | **Loads but does not function** | Live Native | Awaits `.Root__main-view .os-viewport` via `MutationObserver` before binding keys; zero crashes, `missing_dom_selectors` reported |
| 17 | `loopyLoop.js` | LGPL-2.1 (test) | **Priority** | **Loads but does not function** | Live Native | Polls `.playback-bar__progress-time-elapsed` & seekbar pixel geometry to drag A/B loop markers; adaptive timer scheduler backs off / auto-suspends cleanly (`0%` idle CPU) |
| 18 | `shuffle+.js` | LGPL-2.1 (test) | High | **Unsupported** | Live Native | Uses `Spicetify.React` / `ReactDOM` for modal/settings and internal `sp://` playlist/collection views; cleanly logged in `missing_apis` |
| 19 | `phraseToPlaylist.js` | MIT | Medium | **Unsupported** | Live Native | Requires `Spicetify.React` & `ReactDOM` UI rendering; cleanly classified without crash |
| 20 | `autoSkip.js` | MIT | Medium | **Unsupported** | Live Native | Uses `Spicetify.React` / `ReactDOM` & `spcr-settings` React components; cleanly reports `missing_apis` |
| 21 | `sortByPlayCount.js` | MIT | Medium | **Unsupported** | Live Native | Requires `Spicetify.React` + internal `spclient` playcount GraphQL operations |
| 22 | `sortByRating.js` | MIT | Medium | **Unsupported** | Live Native | Requires `Spicetify.React` + DOM tracklist injection |
| 23 | `spotifyBackup.js` | MIT | Medium | **Unsupported** | Live Native | Requires `Spicetify.React` / `ReactDOM` modal UI & browser file download/upload APIs |
| 24 | `spotifyGenres.js` | MIT | Medium | **Unsupported** | Live Native | Requires `Spicetify.React` + Chromium DOM tracklist injection |
| 25 | `savePlaylists.js` | MIT | Medium | **Unsupported** | Live Native | Requires `Spicetify.React` + internal rootlist APIs |
| 26 | `oldSidebar.js` | MIT | Low | **Unsupported** | Live Native | Pure Chromium CSS/DOM sidebar layout rewrite; auto-suspended cleanly by adaptive scheduler |
| 27 | `CoverAmbience.js` | MIT | Low | **Unsupported** | Live Native | Injects HTML `<canvas>` ambient blur CSS backdrop over Spotify's web DOM *(Spotifast provides native album-art tinting & MilkDrop)* |
| 28 | `playEnhancedSongs.js` | MIT | Medium | **Blocked for security or API restrictions** | Live Native | Targets internal undocumented `spclient` / `sp://` smart-shuffle/enhance endpoints blocked by Spotifast's `CosmosAsync` allowlist |
| 29 | `getCanvas.js` | MIT | Low | **Blocked for security or API restrictions** | Live Native | Targets internal `spclient.wg.spotify.com` protobuf canvas endpoint (`security:unallowlisted-internal-endpoint`) + `<video>` DOM injection |

---

## 3. Priority Extension Summary (All 9 Requested Targets Verified)

1. `playNext.js` — **Fully functional** (live track `PlayNext` + mediated `GraphQL` album/playlist resolution; token scrape trapped)
2. `wikify.js` — **Partially functional** (permission-gated external HTTPS; full Wikipedia extract flow verified via `MockCosmosTransport`)
3. `songstats.js` — **Partially functional** (native 14-row `egui::Grid` table verified with controlled fixture; honest `403 compat:spotify-dev-mode-restricted` in strict Dev Mode)
4. `featureshuffle.js` — **Partially functional** (registers cleanly; blocked live by Spotify's `/v1/audio-features` Dev Mode deprecation)
5. `queueTime.js` — **Fully functional** (projects live remaining queue duration into native Queue header badge)
6. `volumePercentage.js` — **Fully functional** (projects reactive volume % into native playbar status slot with 0 timers)
7. `autoSkipExplicit.js` — **Fully functional** (toggleable Account Menu item + live explicit track skipping)
8. `loopyLoop.js` — **Loads but does not function** (requires progress-bar pixel geometry; safely contained via adaptive timer backoff/auto-suspension)
9. `trashbin.js` — **Fully functional** (ban/unban songs & artists, auto-skip, semantic skip-back click bypass, native `.setting-row` `PopupModal`)

---

## 4. Phase 0.3 High-Priority Lyrics & Liquid Glass Reference Assessment

Phase 0.3 audited 6 reference lyrics/theme projects in depth (exact upstream commits, API/DOM/CSS/React dependencies, and license boundaries documented in [`docs/LIQUID_LYRICS_AND_THEMES_ANALYSIS.md`](LIQUID_LYRICS_AND_THEMES_ANALYSIS.md) and [`docs/PHASE_0_3_LICENSE_AUDIT.md`](PHASE_0_3_LICENSE_AUDIT.md)). Each project is explicitly classified across four distinct compatibility categories — **Original Runs Unmodified**, **Generic Compatibility Adapter**, **Clean-Room Native Equivalent**, and **Unsupported**:

| Project & Upstream Commit | License | Original Unmodified Status | Generic Adapter Coverage | Clean-Room Native Equivalent (MIT) | Key Technical & Licensing Reasons |
|---|---|---|---|---|---|
| **`NMWplays/Liquid-Lyrics`** (`f21a6572`) | **AGPL-3.0** | **Unsupported** *(loads safely in QuickJS, stalls on `Spicetify.React` & 14 Spotify web DOM selectors, auto-contained)* | Reusable Phase 0.3 APIs added (`PlayerAPI._state/_events`, `PlaybackAPI.getMuteHelper`, `LibraryAPI.containsSync`, `colorExtractor`) | **Yes — `src/lyrics_engine/` + `src/ui/advanced_lyrics.rs` + `src/ui/liquid_shader.rs`** | Relies on `ReactDOM` + Web Animations API + CSS `backdrop-filter` + Chromium Spotify DOM + third-party lyrics backends (`beautiful-lyrics` / `musixmatch`). Clean-room native Rust+GLSL delivers word/syllable karaoke, spring scroll, fullscreen/cinema/sidebar, animated GPU album backdrop, furigana/romanization, offset & TTML/ELRC/LRC import at `118–178 MiB` RAM & `< 0.3%` CPU with zero AGPL code. |
| **`abirwalker/liquid-lyrics`** (`6dd75568`) | **AGPL-3.0-only** | **Unsupported** *(same Chromium DOM / React / WebGL canvas dependency profile)* | Same reusable Phase 0.3 Spicetify APIs | **Yes — Same native Advanced Lyrics + GPU Fluid Shader** | Fork of Liquid-Lyrics with similar React/DOM/WebGL architecture and AGPL-3.0-only license. |
| **`NMWplays/Liquify`** (`92aaf92f`) | **AGPL-3.0** | **Unsupported as unmodified DOM/CSS injector** *(stalls on Spotify web DOM + Chromium CSS `backdrop-filter` / SVG `feDisplacementMap`)* | **Partial generic import via `src/theme_import.rs`**: imports Spicetify `color.ini` schemes & `--spice-*` / `--liquify-*` CSS variables with transparent diagnostics for skipped DOM CSS rules | **Yes — `src/ui/liquid_glass.rs` + `src/ui/liquid_shader.rs`** | Full Chromium `user.css` layout/selector rewriting cannot run on native `egui`. Clean-room native Liquid Glass provides Dark/Light variants, GPU frosted animated backdrop, translucent rounded panels, Fresnel specular rims, floating playback capsule, and native settings UI (`Dialog::LiquidGlass`) at `+0.6 MiB` RAM. |
| **`Spikerko/spicy-lyrics`** (`710ce3fd`) | **AGPL-3.0** | **Unsupported** *(bundles React, `three.js`/WebGL, custom CSS, and proprietary Spicy Lyrics remote backend)* | Shared lyrics clock & `Spicetify.*` APIs | **Yes (Core UX)** — Native syllable/word karaoke, duets, background vocals, animated GPU shader, Cinema/Fullscreen/Sidebar | Unmodified extension depends on Chromium DOM, WebGL, and external backend; native engine implements permitted local/TTML/ELRC/LRC + LRCLIB/Spotify lyrics without fabricating word timestamps or copying AGPL code. |
| **`spicetify/cli` `CustomApps/lyrics-plus`** (`1246195f`) | **LGPL-2.1** | **Unsupported unmodified** *(React Custom App using `Spicetify.React`, `ReactDOM`, `Platform.History` custom app routing, and Kuromoji/WanaKana/Pinyin DOM rendering)* | Shares `Spicetify.Player`, `Platform.History`, and `colorExtractor` APIs | **Yes (Core UX)** — Pure-Rust CJK romanization (Korean Revised Romanization, Japanese Hepburn + furigana, Chinese Pinyin, Cyrillic), RTL (`crate::bidi`), offset & multi-format sync | Unmodified execution requires a React/DOM runtime (evaluated & deferred in `docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md`); clean-room native engine provides zero-WebView multi-script karaoke. |
| **`superhe11/SpotifyLyrics`** (`e021d011`) | **No License (All Rights Reserved)** | **Unsupported / Excluded** | None *(standalone Node.js + Puppeteer Genius scraper, not a Spicetify extension)* | **Not adopted** | All Rights Reserved + Puppeteer scraping; excluded for both licensing and anti-scraping compliance. |

> **Honest Compatibility Boundary**: None of the 5 React/Chromium-DOM lyrics or full-CSS theme projects (`Liquid-Lyrics`, `Liquify`, `Spicy Lyrics`, `Lyrics Plus`) run unmodified inside QuickJS + `egui` without a browser engine. Rather than falsely claiming unmodified compatibility or adding a `~1.15 GiB` persistent Chromium/WebView runtime, Phase 0.3–0.4 delivers **clean-room MIT native equivalents** (shared universal multi-provider lyrics engine with LRCLIB + local files + Spotify session, native Lyrics Sync Editor, GPU fluid OLED/Dark/Light shader, Apple Music-inspired karaoke renderer with feathered word glow, Native Theme Manager with custom palettes & `color.ini`/JSON export, and generic `color.ini`/CSS-variable importer) while preserving `15 / 29` functionally active unmodified Spicetify extensions at `1` OS process.

---

## 5. Phase 0.4 Native Marketplace Catalog & Spicetify `manifest.json` Compatibility

Spotifast's native Marketplace (`Dialog::Marketplace`, `src/extensions/marketplace.rs`) supports standard Spicetify Marketplace `manifest.json` repositories (both single-object and array JSON formats) and explicitly classifies every entry into five transparent categories:

| Marketplace Badge | Meaning in Spotifast | Built-in Catalog Examples |
|---|---|---|
| **Fully Supported** | Verified end-to-end on Spotifast's native runtime without weakening QuickJS sandbox limits | 3 clean-room MIT Spotifast starters (`Now Playing Toast`, `Quick Seek Controls`, `Queue Summary Badge`), 3 native/`color.ini` themes (`Liquid Glass OLED`, `Midnight Emerald`, `Nordic Slate`), and verified unmodified upstream scripts (`playNext`, `volumePercentage`, `queueTime`, `autoSkipExplicit`, `trashbin`) |
| **Partially Supported** | Core UI works natively; specific features require explicit external HTTPS host grants or Spotify Web API endpoints restricted in Dev Mode | `wikify` (needs explicit `net:https:en.wikipedia.org` grant), `songstats` & `featureshuffle` (deprecated `/v1/audio-features`) |
| **Native Equivalent** | Original extension requires Chromium React/WebGL/DOM/CSS or AGPL-3.0 code; Spotifast offers a 1-click clean-room MIT native equivalent | `Liquid Lyrics`, `Spicy Lyrics` (-> Native Advanced Lyrics + Sync Editor), `Liquify` (-> Native Liquid Glass Dark/OLED/Light + Theme Manager) |
| **Unsupported** | Requires blocked internal `sp://` endpoints, ReactDOM, or Chromium pixel geometry; safely rejected or auto-suspended | `Shuffle+` (internal `sp://`), `Loopy Loop` (progress-bar DOM pixel geometry) |
| **Untested** | External Spicetify `manifest.json` imports not yet audited against Spotifast's regression suite | Any user-imported `manifest.json` URL (flagged `Untested` with extra security caution banner prior to approval) |

### Unsupported CSS Features in Native Theme Manager (Transparent Disclosure)
Spotifast's Theme Manager (`src/ui/theme_manager.rs`, `src/theme_import.rs`) natively maps Spicetify `color.ini` sections and `--spice-*` / `--liquify-*` custom properties. Arbitrary Chromium CSS features are **not** executed and are explicitly counted in import diagnostics:
- Arbitrary DOM/Webpack selectors (`.main-topBar-*`, hashed class selectors), CSS Grid/Flexbox layout rewrites, `backdrop-filter`, CSS `@keyframes` animations, SVG `url(#...)` displacement filters, and `::before`/`::after` pseudo-elements.
- Visual frosted glass, refraction rims, floating playbar, and dynamic album aurora are rendered natively via OpenGL GLSL shaders (`src/ui/liquid_shader.rs`) + `egui` surfaces.

### Phase 0.4.1 Extension Runtime & Marketplace Stability Additions
- **Zero-Regression Long-Session Compatibility**: Extensions without `onprogress`/`update` listeners skip redundant `2.5 Hz` progress-only `SyncPlayerState` JSON dispatches (while `Spicetify.Player.getProgress()` continues client-side interpolation), identical UI snapshots are deduplicated before revision bumps (`__sf_sync_ui`), detached virtual DOM subtrees are recursively pruned from `virtualNodesById`, and QuickJS runs periodic GC (`512 KiB` threshold + every 128 dispatches). All **15 / 29** functionally active unmodified extensions continue passing identically (`17/17` tests in `spicetify_compat_regression.rs`).
- **Marketplace Provenance & Integrity**: Installed Marketplace extensions persist `source_origin`, `digest_pinned`, `approved_at_unix`, and `previous_sha256`, verify on-disk SHA-256 integrity on load, gate unpinned remote HTTPS approvals behind an explicit URL+SHA-256 acknowledgement toggle, and remove orphaned backup directories on uninstall.
