# Optional WebView Evaluation — Spotifast Phase 0.1

## 1. Purpose and Scope

In Phase 0.1, our analysis of 36 real Spicetify extensions ([COMPATIBILITY_MATRIX.md](COMPATIBILITY_MATRIX.md)) showed a clear structural split across the Spicetify ecosystem:

- **Tier A & Tier B (18 / 36 extensions, 50.0%)**: Extensions driven primarily by `Spicetify.Player`, `URI`, `LocalStorage`, `Menu`, `ContextMenu`, `Topbar`, `Playbar`, `PopupModal`, `showNotification`, `Mousetrap`, and (in Phase 0.2) mediated Web API queries. These run natively in QuickJS-NG (`rquickjs`) with native `egui` UI surfaces and **zero browser processes**.
- **Tier C (18 / 36 extensions, 50.0%)**: Extensions and Spicetify **Custom Apps** (e.g., `spicetify-marketplace`, `lyrics-plus`, `new-releases`, `reddit`, `powerBar`, `oldSidebar`, `hidePodcasts`, `queueTime`, `volumePercentage`) that directly mutate Spotify Desktop's internal Chromium DOM (`document.querySelector('.main-trackList-trackListRow')`, `MutationObserver`, CSS custom properties `--spice-*`) or mount full React component trees (`Spicetify.React`, `Spicetify.ReactDOM.render`).

This document evaluates **whether and how** a system WebView should be used in future phases, comparing three candidate architectures against Spotifast's measured native baseline and Phase 0.1 constraints.

---

## 2. Measured Host Baseline & System WebView Footprint

All measurements below were recorded on the test machine (`Windows x86_64`, NVIDIA RTX 5070):

| Metric | Spotifast v0.18.0 Native `egui` Baseline (Measured) | QuickJS-NG Per-Extension Runtime (Measured) | Installed Host Edge WebView2 Runtime (`158.0.4370.61`) |
| --- | --- | --- | --- |
| **On-Disk Runtime Footprint** | `39.55 MiB` (`41,473,024` bytes, self-contained demo binary) | Included in Rust binary (no external runtime) | **`1,151.28 MiB`** (`1,207,204,862` bytes) on disk |
| **Cold Startup to Window** | `566.34 ms` median (5 trials) | `< 5 ms` per extension load | Adds Chromium browser + GPU + renderer init (+300–900 ms typical) |
| **Idle Working Set / Private Bytes** | `113.43 MiB` WS / `111.90 MiB` Priv | ~`300–500 KiB` QuickJS heap per extension | Multi-process Chromium baseline (~`120–250 MiB` Private across browser/GPU/renderer/network processes) |
| **Idle CPU** | `0.000%` | `0.000%` (blocking `mpsc::recv` when idle) | Non-zero background timers, compositor & IPC threads |
| **Active Demo Playback RAM / CPU** | `117.85 MiB` WS / `115.08 MiB` Priv, `0.266%` CPU | Same host thread, throttled 400 ms progress diffs | Separate GPU texture compositing + DOM reflow overhead |

> **Note on measurement honesty:** No WebView crate (`wry`, `webview2-com`, `tao`, `tauri`) was added to `Cargo.toml` in Phase 0.1, in strict compliance with the Phase 0.1 rule *"Do not permanently introduce a browser process until benchmark results justify it."* The `1,151.28 MiB` WebView2 figure is a direct filesystem measurement of the host's installed `Microsoft.WebView2.FixedVersionRuntime` / `EdgeWebView\Application\158.0.4370.61` installation; WebView runtime RAM/startup ranges reflect documented Chromium/WebView2 multi-process characteristics and must be benchmarked directly in a dedicated Phase 0.3 prototype before any production adoption.

---

## 3. Architecture Comparison

### Option A — Pure Native `egui` + Embedded QuickJS-NG (`rquickjs`) *(Current Phase 0.1)*

- **Design**: Main UI remains 100% native `egui` (`fastframe-shell` + `egui_glow`). Extensions run inside isolated QuickJS-NG contexts on a single background OS thread (`spotifast-ext-host`) and register native buttons, menus, context menus, shortcuts, notifications, and virtual-DOM form modals.
- **Strengths**:
  - Preserves Spotifast's native performance (`~566 ms` startup, `~113 MiB` idle RAM, `0.0%` idle CPU), Winamp/WMP skins, MilkDrop, visualizers, lyrics, and upstream mergeability.
  - Sub-megabyte memory overhead per extension; hard heap (`8 MiB`), stack (`512 KiB`), CPU interrupt (`50 ms`), and credential isolation enforced in Rust.
  - Zero external browser runtime dependencies across Windows, macOS, and Linux.
- **Limitations**:
  - Cannot render arbitrary React Custom Apps (e.g., `spicetify-marketplace` browser, `lyrics-plus` rich web layouts) or perform arbitrary CSS/DOM surgery on Spotify Desktop's internal Chromium tree (which does not exist in Spotifast).

### Option B — Hybrid Native `egui` + On-Demand Ephemeral Out-of-Process System WebView (`spotifast-webview-host`)

- **Design**:
  - The main Spotifast application remains **100% native `egui`** with **zero WebView initialization at startup**.
  - Headless/menu/shortcut/modal extensions continue running in the lightweight QuickJS-NG host (Option A).
  - Only when a user explicitly opens a **React Custom App** (or an extension opts into a dedicated HTML/React settings pane), Spotifast spawns an **isolated child helper process** (`spotifast-webview-host`) using the OS system WebView (`WebView2` on Windows, `WKWebView` on macOS, `WebKitGTK` on Linux).
  - The child process receives a strictly scoped local IPC bridge (JSON-RPC over an authenticated local pipe / `custom-protocol://` handler) exposing only approved `Spicetify.*` RPC methods — **never** OAuth tokens, **never** unrestricted filesystem access, and **never** arbitrary Spotify DOM hooks.
  - When the user closes the Custom App view/window, Spotifast **terminates the helper process immediately**, reclaiming 100% of Chromium/WebKit memory back to native baseline.
- **Strengths**:
  - **0 MiB RAM and 0 ms startup penalty** for users who do not open React Custom Apps (and when Custom Apps are closed).
  - Crash & security isolation: a renderer crash, OOM, or WebView sandbox bug in a Custom App cannot crash audio playback (`librespot` / Soloist) or the main `egui` window.
  - Preserves upstream Spotifast architecture cleanly: the helper lives in a separate Cargo feature/binary (`--features custom-app-webview`), requiring minimal hooks in the main crate.
- **Limitations**:
  - Still does **not** magically fix Tier C DOM-patching extensions that expect Spotify Desktop's internal `.main-trackList-*` or `.Root__nav-bar` DOM classes — those extensions depend on Spotify's proprietary web frontend structure, not merely on having a WebView.
  - Cross-platform packaging & window-embedding ergonomics differ across Windows (`WebView2` HWND), macOS (`WKWebView` NSView), and Linux (`WebKitGTK` Wayland/X11), making a standalone top-level helper window far more reliable than child-HWND embedding inside `egui_glow`.

### Option C — Full Web-Based Main UI Backed by Existing Rust Core

- **Design**: Replace Spotifast's native `egui` UI with a permanent WebView (Tauri/Electron-style HTML/CSS/React frontend) communicating with Spotifast's existing Rust `librespot` / Web API / equalizer backend.
- **Strengths**:
  - Theoretically unlocks CSS theme compatibility (`user.css`, `--spice-*` variables) and arbitrary DOM/React injection *if* the replacement web UI also re-implemented Spotify Desktop's proprietary CSS class hierarchy and React internal fiber tree.
- **Critical Drawbacks**:
  1. **Directly violates Spotifast's purpose and Phase 0.1 constraints**: Permanently imposes Chromium/WebKit multi-process RAM (+120–250 MiB), slower cold startup, higher GPU compositing cost, and higher idle CPU on *every* user, erasing Spotifast's core advantage over Spotify Desktop.
  2. **Destroys upstream mergeability**: Rewriting the entire `src/ui/` tree (~40+ modules including Winamp `.wsz` & WMP `.wmz` skin engines, MilkDrop, lyrics, custom `fastframe` theming, accessibility, and keyboard navigation) would permanently fork Spotifast from `crmne/spotifast`.
  3. **Still incomplete for Spicetify DOM extensions**: Even a custom web UI would NOT match Spotify Desktop's minified internal React class names (`.main-topBar-*`, `.main-nowPlayingBar-*`, internal `React.__SECRET_INTERNALS` / `Platform` undocumented properties) without recreating Spotify's proprietary frontend internals — which is both fragile across upstream Spotify changes and prohibited by our constraints.

---

## 4. Decision Matrix

| Criterion | Option A: Pure Native `egui` + QuickJS | Option B: Hybrid `egui` + On-Demand Ephemeral WebView Helper | Option C: Full Web-Based Main UI |
| --- | --- | --- | --- |
| **Preserves native `egui` startup & idle RAM** | Yes (0 browser processes) | Yes (0 RAM when closed; pay-as-you-go when open) | No (permanent browser tax) |
| **Preserves Winamp / WMP / MilkDrop / upstream merges** | Yes (minimal `#[cfg]` hooks) | Yes (separate helper binary/feature) | No (full UI rewrite) |
| **Unlocks Tier A/B Spicetify extensions** | Yes (18/36 analyzed) | Yes | Yes |
| **Unlocks React Custom Apps (`marketplace`, `lyrics-plus`, etc.)** | No | **Yes (isolated, on-demand)** | Yes |
| **Unlocks Spotify-DOM-patching extensions (`.main-trackList-*`)** | No (diagnostic telemetry only) | No (no Spotify DOM exists) | Only if replicating Spotify DOM (unacceptable) |
| **Security & fault isolation** | High (in-process QuickJS limits) | Very High (OS process boundary + QuickJS) | Medium (full main UI inside web renderer) |
| **Recommended Phase** | **Phase 0.1 & Phase 0.2 (Default)** | **Phase 0.3 (Optional, gated by benchmarks)** | **Rejected** |

---

## 5. Recommendation

1. **Do NOT adopt Option C (Web-based main UI)** and **do NOT embed a permanent WebView in the main process.**
2. **Focus Phase 0.2 on Option A + a mediated Rust Web API proxy (`CosmosAsync` safe subset)**:
   - Our 36-extension audit showed that **13 of 36 extensions** call `Spicetify.CosmosAsync` (and several of our tested real extensions — `wikify`, `songstats`, `featureshuffle` — already register cleanly in QuickJS/egui and only block on mediated read-only metadata/playlist APIs).
   - Unlocking mediated, permission-gated Spotify Web API / public Wikipedia read endpoints through Rust's existing authenticated `ApiClient` (without ever exposing OAuth tokens to JavaScript) delivers far more real-world compatibility per megabyte of RAM than introducing Chromium/WebView2.
3. **Evaluate Option B (On-Demand Ephemeral `spotifast-webview-host`) only in Phase 0.3**, gated on explicit benchmark acceptance criteria:
   - Main process idle RAM delta with WebView feature compiled in: **< 1 MiB**.
   - Startup latency delta when no Custom App is open: **< 5 ms**.
   - Memory reclaimed within 2 seconds of closing a Custom App window: **100% of helper process RSS**.
   - Zero raw Spotify credentials transmitted across the helper IPC boundary.
