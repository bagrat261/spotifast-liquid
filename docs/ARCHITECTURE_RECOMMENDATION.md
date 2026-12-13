# Architecture Recommendation for Phase 0.2 & Beyond

## Executive Summary

Phase 0.1 proves that Spotifast can run **unmodified, real-world Spicetify JavaScript extensions** natively inside an embedded, resource-bounded **QuickJS-NG (`rquickjs`)** runtime integrated with Spotifast's native **`egui`** interface — preserving Spotifast's native performance, upstream mergeability, Winamp/WMP skins, MilkDrop visualizers, lyrics, equalizer, and Spotify Connect while blocking credential scraping and runaway scripts.

For the next development phase (**Phase 0.2**), we recommend **doubling down on the native QuickJS + `egui` compatibility layer** rather than introducing a browser engine. Specifically, adding a **capability-scoped, token-free mediated API proxy** for `Spicetify.CosmosAsync` and `Spicetify.Platform` services will unlock the largest number of remaining non-DOM extensions with near-zero RAM overhead. An **ephemeral, out-of-process system WebView helper** should remain deferred to **Phase 0.3** strictly for React Custom Apps.

---

## 1. What Phase 0.1 Validated

1. **Zero-Browser Native Compatibility Works for Real Unmodified JS**:
   - Unmodified MIT extensions such as `skipOrPlayLikedSongs.js` and `seekSong.js` load and execute end-to-end (account menu toggles, `LocalStorage` persistence, notifications, `songchange` auto-skip, `Mousetrap` seek/volume/skip shortcuts) with **zero source edits**.
   - Context-menu extensions (`wikify.js`, `songstats.js`, `featureshuffle.js`, `playNext.js`) register cleanly and pass two-stage `shouldAdd(uris)` URI filtering natively in Spotifast's right-click menus.
2. **Real-World Security Boundaries Are Essential**:
   - Inspecting and testing `daksh2k/playNext.js` revealed direct attempts to read `Spicetify.Platform.AuthorizationAPI._tokenProvider._token.accessToken`.
   - Keeping OAuth/session credentials strictly inside Spotifast's Rust `Backend` and trapping all credential property paths in QuickJS (`[security:credential-access-denied]`) prevents untrusted community JavaScript from exfiltrating Spotify account tokens.
3. **Upstream Mergeability Is Preserved**:
   - All extension runtime logic lives in `src/extensions/` and `src/ui/extensions.rs`, gated behind the optional Cargo feature `extensions`.
   - Core Spotifast files (`src/app.rs`, `src/model.rs`, `src/entrypoint.rs`, `src/ui/*.rs`) only carry small `#[cfg(feature = "extensions")]` hooks; `src/settings.rs` was not modified (passing upstream CI's `check-new-settings.py`).

---

## 2. Recommended Phase 0.2 Priorities (Ordered by Compatibility Impact)

### Priority 1 — Mediated, Capability-Scoped `CosmosAsync` & `Platform` Service Proxy
- **Why**: In our 36-extension survey, `CosmosAsync` (13/36) and `Platform` (24/36) are the #1 blocker preventing already-loaded Tier B extensions (`wikify`, `songstats`, `featureshuffle`, `autoSkipExplicit`, `trashbin` remote actions) from completing their full workflows.
- **Design**:
  - Route approved `sp://` and `https://api.spotify.com/v1/...` paths (tracks, audio-features, artist metadata, playlist tracks, queue mutations) through Rust's existing `ApiClient` / `Backend` on the Tokio runtime.
  - **Never** expose `Authorization` headers or bearer tokens to QuickJS; JavaScript only sees sanitized JSON response payloads.
  - Enforce an explicit per-extension **permission manifest** (default deny for external domains such as `en.wikipedia.org` or `api.lrclib.net`, with user consent UI in `Dialog::Extensions` and strict SSRF IP/DNS blocking preserved in Rust).

### Priority 2 — Declarative Native Settings & Richer Modal Projection
- **Why**: Many Spicetify extensions use `Spicetify.PopupModal` or `spcr-settings` (`SettingsSection`) to build configuration forms.
- **Design**:
  - Phase 0.1 already projects virtual DOM form controls (`<h1>`–`<h6>`, `<p>`, `<button>`, `<input type="checkbox|text|range">`, `<select>`) into native `egui` widgets.
  - Phase 0.2 should add a native `Spicetify.SettingsSection` helper (compatible with `spcr-settings` conventions) and table/key-value rendering inside `PopupModal` so extensions like `songstats` and `wikify` render structured native cards cleanly.

### Priority 3 — Live File Watcher & Per-Extension Diagnostics UX
- **Why**: Developers and power users iterating on `.js` extensions benefit from automatic reload on file save and a dedicated diagnostic inspector.
- **Design**:
  - Watch `<dirs.config>/extensions/` with debounced reload (reusing the same `notify` pattern Spotifast already uses for custom themes).
  - Add a "Copy Diagnostics" button and permission toggle controls inside `Dialog::Extensions`.

### Priority 4 — Playback & Queue Event Fidelity
- **Why**: Extensions like `loopyLoop.js`, `trashbin.js`, and `playNext.js` expect fine-grained queue manipulation (`addToQueue`, `removeFromQueue`, `playNext` insert-at-head) and `onprogress` / `onplaypause` / `songchange` precision.
- **Design**:
  - Wire `Platform.PlayerAPI.addToQueue` / `insertIntoQueue` directly to Spotifast's existing `Action::PlayNext` and `Action::QueueMany` actions when targeting local playback.
  - Expose real `is_explicit`, `is_local`, `is_liked`, and `queue` updates continuously as Spotifast's `App` library cache updates.

---

## 3. Deferred to Phase 0.3 (Conditional on Benchmarks)

- **On-Demand Ephemeral Out-of-Process System WebView (`spotifast-webview-host`)**:
  - Only implement if users require React-based **Spicetify Custom Apps** (such as a Marketplace browser or custom rich web views).
  - Must remain a separate opt-in Cargo feature / child executable that consumes **0 MiB RAM and 0 ms startup** when closed and terminates immediately when the view closes.
  - See [WEBVIEW_EVALUATION.md](WEBVIEW_EVALUATION.md) for the full analysis and benchmark acceptance gates.

---

## 4. Non-Goals & Compliance Gates Before Any Public Release

Before any public binary distribution or public fork announcement:
1. **Legal & Spotify Terms Review**: Verify compliance with Spotify Developer Terms of Service and third-party extension licensing before publishing binaries or an extension directory.
2. **Zero Ad-Block / DRM / Premium Bypass Support**: Continue refusing compatibility shims for ad-blocking, Premium-gate bypassing, or stream ripping.
3. **Zero Host Interference**: Keep Spotifast's extension directory (`<dirs.config>/extensions/`) and storage (`<dirs.state>/extensions_storage.json`) completely separate from any existing Spotify Desktop or Spicetify CLI installation on the user's machine.
