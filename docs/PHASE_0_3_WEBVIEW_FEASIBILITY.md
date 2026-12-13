# Phase 0.3 Optional WebView Feasibility Assessment

- **Date**: 2026-12-13
- **Branch**: `exp/phase-0.3-lyrics-liquid-glass`
- **Decision**: **Keep WebView disabled and unbundled in Phase 0.3.** Native Rust + `egui_glow` OpenGL delivers superior visual smoothness, memory efficiency, security isolation, and MIT license compliance for the user's top-priority features (Liquid Lyrics, Liquid Glass, synchronized karaoke, and animated album-art backgrounds).

---

## 1. Why WebView Was Re-Evaluated in Phase 0.3

As documented in [`docs/LIQUID_LYRICS_AND_THEMES_ANALYSIS.md`](LIQUID_LYRICS_AND_THEMES_ANALYSIS.md), unmodified upstream bundles of **NMWplays/Liquid-Lyrics**, **abirwalker/liquid-lyrics**, **NMWplays/Liquify**, **Spikerko/spicy-lyrics**, and **spicetify/cli Lyrics Plus** all require a browser runtime (`Spicetify.React`, Chromium DOM layout, SVG `feDisplacementMap`, `WebGL2` + `OffscreenCanvas` + Web Workers, and `IndexedDB`) and cannot execute functionally inside QuickJS + Semantic VDOM alone.

However, evaluating an optional on-demand isolated system WebView (`WebView2` / `WKWebView` / `WebKitGTK`) against our Phase 0.3 clean-room native implementation reveals decisive engineering and legal trade-offs:

| Criterion | Phase 0.3 Native Rust + `egui_glow` (Implemented) | Optional Isolated On-Demand WebView Helper (Evaluated) |
|---|---|---|
| **Process Count** | **1 OS process** (`spotifast.exe`) | **5–8 OS processes** while open (main + helper + WebView2 Browser/GPU/Renderer/Network/Utility) |
| **Memory Overhead (Process Tree)** | **~115–155 MiB** total working set (even with animated GPU shader + karaoke + 10 extensions) | **+180–350 MiB** additional working set while WebView2 is alive (Edge WebView2 runtime on disk: `1,151.28 MiB` measured in Phase 0.1) |
| **Licensing Risk** | **100% MIT clean-room** — zero AGPL-3.0 contamination | Loading AGPL-3.0 Liquid Lyrics / Liquify / Spicy Lyrics only works if user downloads them independently; still breaks on blocked `spclient.wg.spotify.com` internal endpoints and Spotify Webpack class selectors |
| **Theme Integration (Liquify)** | Native Liquid Glass seamlessly styles Spotifast's real `egui` sidebar, main view, queue, lyrics, and floating playbar | **Cannot theme `egui` chrome** — a separate WebView pane cannot inject `user.css` or SVG displacement filters onto Spotifast's native OpenGL `egui` widgets |
| **Security Surface** | Zero browser process, zero DOM XSS surface, zero credential exposure, `SocketAddr`-pinned `CosmosAsync` | Requires custom IPC bridge, strict CSP, disabled DevTools/file:// access, explicit network proxy filtering, and hard process-kill guarantees on close |
| **Refresh Rate & Power** | Native `30/60/120/144/240 FPS` pacing + `0%` CPU when minimized/occluded/paused | Separate compositor swap chain + Chromium background timers + higher GPU/VRAM overhead |

---

## 2. Recommended Architecture If Opt-In WebView Is Ever Built (Phase 0.4+)

Because the user's highest-priority features (synchronized word-by-word karaoke, TTML/ELRC/LRC, CJK romanization & furigana, dynamic animated album-art GPU shaders, fullscreen/cinema/sidebar lyrics, and Liquid Glass theme) are now delivered **natively** in Phase 0.3 without a browser process, an optional WebView helper is **not justified for lyrics or theming**.

If a future phase introduces an opt-in WebView strictly for **React Custom Apps** (such as `spicetify-marketplace` browsing), it MUST obey these hard isolation invariants:
1. **Disabled by default**; zero browser crates linked into `spotifast.exe` (separate helper binary `spotifast-webview-host`).
2. **Ephemeral lifecycle**: spawned only when a React Custom App tab is explicitly opened, and terminated via OS Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` on Windows / `PR_SET_PDEATHSIG` on Linux) the instant the tab closes.
3. **Zero credential exposure**: OAuth tokens and `librespot` keys never cross IPC; allowlisted API calls route back through Spotifast's Rust `CosmosAsync` mediator (with Phase 0.3 `SocketAddr`-pinned SSRF & redirect protection).
4. **Locked-down WebView sandbox**: no `file://` scheme, no local filesystem/shell bindings, explicit per-app HTTPS host permission prompts, and strict CSP.
