# Phase 0.3 License & Redistribution Audit — Spotifast Fork

- **Date**: 2026-12-13
- **Branch**: `exp/phase-0.3-lyrics-liquid-glass`
- **Spotifast Upstream License**: **MIT** (`crmne/spotifast`, `v0.18.0` @ `f2c2d40a2a9b91ccfce9f9a0b11937ed7f1cee17`)
- **Status**: Internal experimental research build — **no public binary release authorized prior to legal/Spotify ToS review**.

---

## 1. Upstream Reference Projects Audited (Cloned Outside Git)

All external reference repositories were cloned strictly into an untracked external directory (`C:/Users/shama/.gemini/antigravity/scratch/spicetify-reference/`) solely for interoperability research and API dependency analysis. **Zero code, CSS, GLSL shaders, TypeScript/JS files, icons, fonts, or lookup tables from AGPL-3.0 or unlicensed repositories are copied into Spotifast.**

| Project | Repository | Audited Commit | License | Clean-Room Boundary / Obligations |
|---|---|---|---|---|
| **Liquid Lyrics (NMWplays)** | `https://github.com/NMWplays/Liquid-Lyrics` | `f21a657226bf1bf9ee8bed7f9fe75596ed95beba` | **AGPL-3.0** (`LICENSE`) | **Strong copyleft (AGPL-3.0)**. Incorporating derived code, shaders, CSS, or TS modules into Spotifast would require relicensing the combined work under AGPL-3.0 (incompatible with MIT-only distribution). **Strict clean-room isolation enforced**: zero code/assets copied; external probe runs only when the user supplies the file locally. |
| **Liquify (NMWplays)** | `https://github.com/NMWplays/Liquify` | `92aaf92fc00bb14c1f33a00a5661054ce4391e98` | **AGPL-3.0** (`LICENSE.txt`) | **Strong copyleft (AGPL-3.0)**. Zero code, `user.css`, icons, or shaders copied. Spotifast's experimental Liquid Glass theme and `color.ini`/CSS variable importer are 100% original clean-room Rust + GLSL implementations under MIT. |
| **Liquid Lyrics (abirwalker)** | `https://github.com/abirwalker/liquid-lyrics` | `6dd75568fa07a729333d571485bec75c4785f1dd` | **AGPL-3.0-only** (`LICENSE`, `package.json`) | **Strong copyleft (AGPL-3.0-only)**. Zero code or `@applemusic-like-lyrics/core` artifacts copied into Spotifast. |
| **Spicy Lyrics** | `https://github.com/Spikerko/spicy-lyrics` | `710ce3fdce6954acb14423b613cbd900e567ecf8` | **AGPL-3.0** (`LICENSE`) | **Strong copyleft (AGPL-3.0)**. Zero code, styles, or API clients copied into Spotifast. |
| **SpotifyLyrics** | `https://github.com/superhe11/SpotifyLyrics` | `e021d0119732d4eb195cd0cc5599c065ed1c1778` | **No License (All Rights Reserved)** | **Cannot copy, modify, or redistribute** without explicit copyright-holder permission. Also depends on headless Puppeteer web scraping of Genius (`server.js`), which violates Spotifast's architecture and provider-compliance rules. |
| **Spicetify CLI (`lyrics-plus` + CLI extensions)** | `https://github.com/spicetify/cli` | `1246195f8ea5d3c4d4233643e81422cff7a54c23` | **LGPL-2.1** (`LICENSE`) | Weak copyleft. Six unmodified CLI `.js` extensions exist *strictly as test-only fixtures* in `tests/fixtures/spicetify_extensions_lgpl/` accompanied by verbatim LGPL-2.1 `LICENSE` and are **never compiled into `spotifast.exe`**. `lyrics-plus` is NOT embedded. |
| **Spicetify Marketplace** | `https://github.com/spicetify/marketplace` | `0bd5f545e08b1cd210e523dc710c9462e5cc1c7c` | **MIT** (`LICENSE`) | Permissive; upstream copyright notices preserved when referencing specs. |

---

## 2. AGPL-3.0 Compliance Strategy (Three Architectural Options Evaluated)

1. **Option A — Incorporating AGPL-3.0 Code Directly into Spotifast (REJECTED)**:
   - Linking or porting AGPL-3.0 code (Liquid Lyrics, Liquify, Spicy Lyrics) into Spotifast would require licensing the resulting combined application under AGPL-3.0, conflicting with Spotifast's MIT-only upstream contribution model and creating network-interaction source-disclosure obligations.
2. **Option B — Independent User-Installed Plugin Loading at Runtime (SUPPORTED WITH BOUNDARIES)**:
   - Spotifast's `src/extensions/` host is a **generic, license-neutral Spicetify API runtime** (`Spicetify.Player`, `Platform`, `CosmosAsync`, `Menu`, `ContextMenu`, `PopupModal`, `SettingsSection`, Semantic VDOM) plus a generic `color.ini` / CSS-variable theme importer.
   - If a user independently downloads an AGPL-3.0 or LGPL-2.1 Spicetify `.js` script or `color.ini` file and loads it locally via `Install .js…` or `--extensions-dir`, Spotifast does not distribute or link that third-party work into `spotifast.exe`. (In practice, as documented in `docs/LIQUID_LYRICS_AND_THEMES_ANALYSIS.md`, unmodified AGPL Liquid Lyrics / Liquify / Spicy Lyrics require Chromium DOM + React + WebGL2 Workers and do not function inside native `egui` without a browser engine.)
3. **Option C — Clean-Room Independent Native Rust/GLSL Implementation (SELECTED FOR PHASE 0.3)**:
   - Spotifast's **Universal Native Lyrics Engine**, **Native Advanced Lyrics Renderer**, **GLSL Animated Album-Art & Liquid Glass Shaders**, **CJK Romanization/Furigana Engine**, and **Spicetify `color.ini` / CSS-Variable Importer** are written from scratch in Rust + GLSL under MIT, using only standard public specifications (W3C TTML, LRC/Enhanced LRC, Hepburn Japanese romanization, Revised Romanization of Korean via Unicode Hangul Jamo decomposition, standard Pinyin mappings, and classic computer-graphics multi-lobe smoothstep/simplex-style fluid gradients & Fresnel edge shading).

---

## 3. Audit of Dependencies, Shaders, Icons, Fonts, and Lyrics Providers

### 3.1 Cargo Dependencies
- **Zero new external crates** are required for Phase 0.3 beyond Spotifast's existing audited `Cargo.toml` tree (`eframe`/`egui`/`egui_glow` MIT/Apache-2.0, `rquickjs` MIT, `reqwest`/`rustls` MIT/Apache-2.0/ISC, `image` MIT/Apache-2.0, `unicode-bidi` MIT/Apache-2.0, `notify` CC0/Artistic-2.0, `sha2` MIT/Apache-2.0, `fastframe-*` MIT).
- `.github/scripts/check-dependency-sources.py` continues to enforce that every crate comes strictly from `crates.io` or `github.com/crmne/`.

### 3.2 Shaders, Icons, and Fonts
- **GLSL Shaders**: 100% original minimal GLSL ES 3.00 / OpenGL 3.30 shaders authored directly in `src/ui/` for this fork (MIT). Zero code from `@kawarp/core`, `@applemusic-like-lyrics/core`, Shadertoy CC-BY-NC shaders, or AGPL repos.
- **Icons**: Exclusively reuses Spotifast's bundled Lucide icon set via `fastframe-icons` (ISC License, already audited by upstream Spotifast).
- **Fonts**: Exclusively reuses Spotifast's existing bundled Inter + Noto Emoji + OS fallback system fonts (`fastframe-fonts` / `src/system_fonts.rs`, OFL-1.1 / OS-provided). No proprietary Apple SF Pro or Spotify Circular fonts are bundled or downloaded.

### 3.3 Lyrics Providers & Legal/ToS Boundaries
| Provider / Source | Access Mechanism in Spotifast | Legal & ToS Status |
|---|---|---|
| **Authorized Spotify Playback Session** | Existing upstream `librespot` / playback session transcription (`src/lyrics.rs::from_spotify`) | Permitted only for the user's own authenticated session; never exposed to untrusted JS extensions via raw OAuth tokens. |
| **LRCLIB (`https://lrclib.net/api`)** | Existing upstream Spotifast HTTP client (`src/lyrics.rs`, open public API, no key/DRM bypass) | Permitted public lyrics database; respects `Retry-After` and rate limits. |
| **User-Imported Local Files** | Local `.lrc`, `.elrc`, `.ttml`, `.xml`, `.txt` files explicitly chosen by the user (`rfd` file picker or local track sidecar) | Fully user-controlled local data; never uploaded or redistributed. |
| **Synthetic / Original Test Lyrics** | Original public-domain / synthetic poems authored specifically for Spotifast's test suite and local demo recordings | 100% copyright-clean; zero copyrighted commercial song lyrics committed into tests or screenshots. |
| **Prohibited Sources** | Undocumented `spclient.wg.spotify.com` extension scraping, Genius Puppeteer scraping (`SpotifyLyrics`), proprietary Apple Music TTML token endpoints, Musixmatch DRM/private-token bypasses | **Explicitly NOT implemented and blocked by policy.** |

---

## 4. Redistribution Restrictions Summary

1. **No Public Binary Release Yet**: Per project constraints, no public builds, installers, or extension marketplace listings may be published until a formal review of Spotify Developer Terms and third-party notices is completed.
2. **Preserve All Upstream MIT Notices**: Upstream `crmne/spotifast` copyright/LICENSE and all 23 MIT extension notices in `THIRD_PARTY_NOTICES.md` remain intact.
3. **Test-Only LGPL Segregation**: `tests/fixtures/spicetify_extensions_lgpl/` stays strictly in test fixtures, never linked into or bundled with `spotifast.exe`.
4. **Zero AGPL / Unlicensed Contamination**: Reference clones in `../spicetify-reference/` remain completely outside the Spotifast repository and git history.
