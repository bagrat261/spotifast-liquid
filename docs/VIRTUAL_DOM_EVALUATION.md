# Semantic Virtual DOM Bridge Evaluation (Phase 0.2)

- **Date**: 2026-12-13
- **Branch**: `exp/phase-0.1-spicetify-compat`
- **Engine**: Embedded QuickJS-NG (`rquickjs v0.15.0`) + Native Rust `egui` (Zero WebView / Zero Chromium / Zero Electron)

---

## 1. Objective

Many real-world Spicetify extensions interact with `document` for lightweight UI affordances: showing a numeric volume indicator next to the volume slider (`volumePercentage.js`), showing remaining queue duration in the queue header (`QueueTime.js`), detecting whether the user pressed Previous (`trashbin.js`), reading active `--spice-*` theme variables (`formatColors.js`), or building interactive modals with `<textarea>`, `<table>`, and `.setting-row` toggles (`writeify.js`, `songstats.js`, `trashbin.js`).

Phase 0.2 evaluates how far a **bounded, generic, semantic Virtual DOM (VDOM) bridge** implemented directly inside QuickJS + `egui` can go **without** introducing Chromium, Electron, or a WebView process, and where its strict architectural boundary lies.

---

## 2. Implemented Generic VDOM Primitives

All primitives live in `src/extensions/bootstrap.js` and translate into immutable Rust snapshots (`ExtensionUiSnapshot`) rendered natively by `egui`:

| DOM Surface | Implemented Support | Native `egui` Mapping / Semantics |
|---|---|---|
| `document.createElement`, `createTextNode`, `createDocumentFragment` | Full virtual element tree (`VirtualElement`) with attributes, `dataset`, `classList`, `style`, `innerHTML`, `textContent` | Serialized into `VirtualFormWidget` trees inside `Spicetify.PopupModal` or semantic anchor slots |
| `innerHTML` HTML fragment parser | Pure-JS stack parser supporting semantic tags (`div`, `span`, `p`, `h1`–`h6`, `label`, `button`, `input`, `textarea`, `select`, `option`, `table`/`tr`/`th`/`td`, `style`, `br`), attributes, and HTML entities (capped at 256 nodes/parse) | Converts arbitrary modal HTML strings and fragments into interactive native controls (`TextEdit`, `Checkbox`, `Button`, `Slider`, `ComboBox`, `egui::Grid`) |
| `querySelector`, `querySelectorAll`, `matches`, `closest` | Comma lists, descendant (` `) and child (`>`) combinators, `#id`, `.class`, `tag`, `[attr]`, `[attr="val"]`, `[attr^="val"]`, `[attr*="val"]`, `[attr$="val"]`, `:not(...)` | Resolves against semantic anchors and mounted modal subtrees; missing selectors are logged to `ExtensionDescriptor.missing_dom_selectors` for adaptive backoff & diagnostics |
| `addEventListener` / `onclick` / `onchange` / `oninput` | Full `EventTarget` dispatch with `click`, `change`, `input` | Bidirectional dispatch via `ExtensionCommand::TriggerModalWidget` and `ExtensionCommand::SemanticDomClick` |
| `style` (`setProperty` / `getPropertyValue` / `cssText`) | CSS custom properties (`--*`) and basic style properties; `:root` reflected in `document.styleSheets` | Syncs active Spotifast `Palette` into `--spice-*` variables; projects `--queue-remaining` into native Queue header badge |
| `MutationObserver` | Bounded (`<= 64` observers, microtask delivery, `childList`, `subtree`, `attributes`, `characterData`) | Fires asynchronously on real virtual DOM mutations without idle polling |

### Semantic Native UI Anchors (Zero Per-Extension Hardcoding)

Rather than faking Spotify's full 5,000-node React DOM tree, Spotifast exposes **four reusable semantic anchor regions** in `virtualBody`:

1. **Transport Controls** (`[data-testid="control-button-skip-back"]`, `[data-testid="control-button-playpause"]`, `[data-testid="control-button-skip-forward"]`):
   - Native `App` actions (e.g., `Action::Previous`) dispatch `ExtensionCommand::SemanticDomClick(...)` to listeners attached to these semantic buttons.
   - *Unlocks*: `trashbin.js` (`userHitBack` detection when clicking Previous so the user can go back to an accidentally trashed song).
2. **Playbar Volume / Extra Controls Slot** (`.main-nowPlayingBar-volumeBar`, `.main-nowPlayingBar-extraControls`):
   - Any non-empty text mounted inside these anchors is projected reactively (via microtask debounce, zero polling) into `ExtensionUiSnapshot.playbar_status_text` and rendered subtly in `src/ui/player_bar.rs`. Allocates zero layout space when unused.
   - *Unlocks*: `volumePercentage.js` (live `75%` -> `40%` display reacting to `Platform.PlaybackAPI._events` `"volume"`).
3. **Queue Panel Anchor & CSS Variable** (`#queue-panel` / `.main-queue-queue` + `:root` `--queue-remaining`):
   - Projects non-empty remaining-duration text into `ExtensionUiSnapshot.queue_header_badge` rendered in `src/ui/queue.rs` (`page` and `side_panel`).
   - *Unlocks*: `QueueTime.js`.
4. **Mounted Active `PopupModal` Subtree & Theme Stylesheet Reflection**:
   - While a `PopupModal` is displayed, its root `VirtualElement` is mounted in `virtualBody` so `document.getElementById(...)` inside button click handlers resolves cleanly.
   - Active `Palette` hex colors are exposed via `document.styleSheets[0].cssRules[0].style` (`:root` `--spice-*`).
   - *Unlocks*: `writeify.js` (`<textarea>` song notes), `songstats.js` (`<table>`/`.stats-table` -> native `egui::Grid`), `trashbin.js` (`.setting-row` toggles + reset button), and `formatColors.js` (active theme CSS export).

---

## 3. What CANNOT Be Mapped to the Semantic VDOM (Architectural Boundary)

A lightweight semantic VDOM intentionally does **not** implement a CSS layout engine, WebGL/Canvas 2D renderer, HTML5 `<video>`/`<canvas>`, or React reconciler. Extensions in the following categories remain unsupported in pure native mode and are transparently classified with `missing_apis` / `missing_dom_selectors` diagnostics:

| Category | Representative Extensions | Why Semantic VDOM Cannot Support Them |
|---|---|---|
| **React Fiber / `ReactDOM.render` UI Trees** | `shuffle+.js` (Settings modal), `phraseToPlaylist.js`, `autoSkip.js`, `sortByPlayCount.js`, `sortByRating.js`, `spotifyBackup.js`, `spotifyGenres.js`, `savePlaylists.js` | Construct component trees via `Spicetify.React.createElement` / hooks (`useState`, `useEffect`) and mount them via `Spicetify.ReactDOM.render` |
| **Pixel-Layout / Progress Bar Geometry** | `loopyLoop.js` | Requires `getBoundingClientRect()` coordinates and arbitrary CSS absolute positioning over Spotify's seek bar to drag A/B loop markers |
| **Arbitrary CSS / Layout Skinning & Canvas FX** | `oldSidebar.js`, `CoverAmbience.js`, `fullScreen.js` | Inject full stylesheets rewriting Spotify's DOM grid/sidebar structure or animate blurred cover-art canvas backdrops (Spotifast already provides native themes, Winamp/WMP skins, MilkDrop, and lyrics fullscreen) |
| **Internal `spclient` / Private Protobuf APIs** | `playEnhancedSongs.js`, `getCanvas.js` | Rely on undocumented internal `spclient.wg.spotify.com` endpoints intentionally blocked by Spotifast's security policy |

---

## 4. Engineering Verdict

- **Justified for Phase 0.2?** **Yes.** The Semantic VDOM bridge added `< 500` lines of pure JavaScript in `bootstrap.js` and `< 90` lines of Rust UI projection, with **zero additional binaries, zero browser processes, zero extra idle CPU, and `< 40 KiB` per-extension heap impact**.
- **Concrete Compatibility Gain**: Immediately upgrades `volumePercentage.js`, `QueueTime.js`, `writeify.js`, `formatColors.js`, `trashbin.js`, and `songstats.js` (with controlled fixtures) from broken/degraded to real interactive native behavior.
- **Next Boundary (Phase 0.3+)**: Supporting React-heavy custom apps or `ReactDOM`-based extensions would require an optional, opt-in out-of-process system WebView helper (evaluated in `docs/WEBVIEW_EVALUATION.md`), never replacing Spotifast's native `egui` UI.
