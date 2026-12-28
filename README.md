<p align="center">
  <img src="docs/assets/images/logo.svg" alt="Spotifast logo" width="88" height="88">
</p>

<h1 align="center">Spotifast</h1>

<p align="center"><strong>Spotify, native and fast.</strong><br>A lightweight music app for Linux, macOS, and Windows.</p>

<p align="center">
  <a href="https://spotifast.rocks/download/"><strong>Download</strong></a> ·
  <a href="https://spotifast.rocks/getting-started/">Getting started</a> ·
  <a href="https://spotifast.rocks/using-spotifast/">User guide</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

<p align="center">
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Built_with-Rust-1ed760" alt="Built with Rust"></a>
  <a href="https://spotifast.rocks/download/"><img src="https://img.shields.io/badge/Linux_%C2%B7_macOS_%C2%B7_Windows-24292f" alt="Linux, macOS, and Windows"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-1ed760" alt="MIT license"></a>
</p>

Spotifast is a Spotify client written in Rust with
[egui](https://www.egui.rs) and [fastframe](https://fastframe.dev), the
framework behind a family of native desktop apps. It plays music through
[Spotify Soloist](https://spotifast.rocks/soloist/) or the built-in
[librespot](https://github.com/librespot-org/librespot) player, and has no browser engine.

The interface includes complete
[translations for all supported languages](docs/_reference/translating.md#languages-and-coverage).

**Playback needs Spotify Premium.** Free accounts can browse and search, but
cannot play music through Spotifast.

![Spotifast Home with the playlist library, recommendations, queue, and player visible](docs/screenshot.png)

<details>
<summary><strong>Watch Spotifast in action</strong></summary>

https://github.com/user-attachments/assets/a5f669ce-b3b7-4f8e-9933-976a78876c7e

</details>

[Features](#your-music-on-your-desktop) · [Install](#install) · [First playback](#start-listening) · [Mini player](#the-winamp-mini-player) · [MilkDrop](#music-in-motion) · [Help](#guides-and-help)

Since 0.15, setup leads with Spotify's
[Soloist player](https://spotifast.rocks/soloist/), with guided key setup,
one-time pairing and automatic renewal of expiring builds. New listeners and
people updating see this choice once after sign-in on supported platforms.
**Use the built-in player** keeps librespot, with Spotifast's EQ, visualizers,
local files and full queue editing. The choice is remembered.
On Linux with PipeWire, Soloist also supports Spotifast’s EQ and visualizers
through a private audio route. [Native audio support](https://spotifast.rocks/soloist/#native-audio)
adds EQ and visualizers on macOS 14.2 or newer, and visualizers on Windows 11,
including MilkDrop. Windows Soloist playback does not support audible EQ.
The Mac route keeps Soloist at full volume after redirecting its output,
then applies Spotifast’s volume after the visualizers, including mute. Phone
volume changes adjust that output level; Spotify’s indicator returns to 100%.
Windows visuals keep their level as Soloist’s volume falls and stop only when it is muted.
When enabled, Soloist appears as **This computer**; settings show the controls
that apply to it. Turning it off restores the built-in player's preferences.
While Soloist starts and its account is verified, the Spotify loading screen shows
**Verifying Soloist…** and waits to accept playback commands. Setup takes three
steps, and ends with choosing the named device in Spotify, with the built-in
player available as a quiet alternative below the card. If Soloist stops later,
a banner over the app says so while Spotifast restarts it, and offers **Try
again** if that does not work. **Settings → Spotify Soloist → Spotify access**
connects the separate Spotify session for Made for you, listening activity and
Spotify lyrics without changing players.

## Your music, on your desktop

| Feature | What you can do |
|---|---|
| **Library and search** | Browse playlists, Liked Songs, albums, artists, and podcasts. Discover upcoming albums on artist pages and open their countdown to pre-save. Search the catalogue and edit playlists you own. Copy a song's link, title, or artists from its menu. |
| **Local files** | Play the local files your playlists list from a folder you choose in Settings, at any sample rate. Names show spaces and accents correctly, including in cached playlists. |
| **Lyrics** | Spotify lyrics when the playback session is signed in, with LRCLIB as fallback. Temporary LRCLIB overloads retry and try search; older cached lyrics remain available during outages. |
| **Spotify Connect** | Play on this computer or control playback on your other devices, including Google Cast speakers and groups. Cast devices appear as they are discovered; frequently and recently chosen outputs rise to the top. Remote volume keeps your chosen level while Spotify updates. |
| **Queue** | Add songs to the queue, or choose **Play next** to put a song or selection first when playing on this computer. |
| **Themes** | Choose light, dark, system appearance, or custom colours, with one theme for light mode and one for dark mode that switch with the system. On Omarchy, follow your desktop theme, in the panel, selection and muted shades each theme defines ([details](https://spotifast.rocks/settings-and-files/#follow-an-omarchy-theme)). |
| **Desktop controls** | Use keyboard shortcuts and media keys. Keep music playing from the tray when supported by your desktop and settings, and start Spotifast with your computer, with its window or in the tray. |
| **Winamp mini player** | Use classic skins with an equalizer, playlist, and animated sound displays. |
| **MilkDrop** | Watch music-reactive visuals in a separate window or full screen. See platform availability below. |

## Install

On Linux and macOS, run:

```sh
curl -fsSL https://spotifast.rocks/install | sh
```

On Linux it adds Plenty's signed package repository and installs Spotifast,
so it updates with your system; on a Mac it uses Homebrew. On Windows, run
the installer from the [Download page](https://spotifast.rocks/download/#windows).
If none of that fits, the Download page has
[every other way to install](https://spotifast.rocks/download/#if-the-installer-doesnt-work).

## Start listening

1. Register Spotifast with Spotify, as the sign-in screen shows: in the
   [Spotify developer dashboard](https://developer.spotify.com/dashboard),
   click **Create app**, Spotify's name for this registration, with the
   redirect URI `http://127.0.0.1:8989/login` and **Web API** ticked. It takes
   about two minutes and gives you a Client ID. Spotify requires Premium on the
   account that registers, so a Free account can't do this step itself.
   [Getting started](https://spotifast.rocks/getting-started/#make-a-spotify-app)
   has the steps.
2. Paste the Client ID into Spotifast and choose **Sign in with Spotify**.
   Approve access in your browser, then return to the app to see your library.
3. To listen on this computer, open the device menu in the bottom player bar
   and choose **Set up playback here**, also available in Settings.
4. Complete the separate playback approval in your browser. Your computer
   appears as a Spotify Connect device named **Spotifast**.

Library access and local playback have separate approvals. Spotifast remembers
both using your computer's protected storage. See
[Getting started](https://spotifast.rocks/getting-started/) for the full walkthrough
and [How it connects](https://spotifast.rocks/how-it-connects/) for the details.

## The Winamp mini player

A classic look for your music, with Winamp 2 `.wsz` and Windows Media Player `.wmz` skins, an equalizer,
a playlist, and animated sound displays. Switch with **Ctrl+M**
(**Cmd+Shift+M** on macOS), the shrink button, or Settings.
The spectrum analyser and oscilloscope also work in the collapsed title bar.

<p align="center">
  <img src="docs/assets/images/winamp.png" alt="Spotifast's Winamp mini player with the built-in skin, equalizer, and playlist" width="320">
</p>

[Explore the mini player](https://spotifast.rocks/winamp/), including skins,
window sizes, controls, and the return to the main player.

## Music in motion

MilkDrop reacts to music playing on this computer, with more than 10,000
presets downloaded on first use. Open it from the visualiser button,
Settings, or the mini player's **V** menu.

![MilkDrop visualiser displaying coloured concentric patterns in Spotifast](docs/assets/images/milkdrop-poster.jpg)

Included on **Linux**, **macOS**, and **Windows Intel/AMD** builds.
It is not included in the Windows on ARM download.
[Read the MilkDrop guide](https://spotifast.rocks/milkdrop/) for presets,
controls, and fullscreen mode.

## Guides and help

The complete guide lives at **[spotifast.rocks](https://spotifast.rocks/)**.

| You want to… | Read |
|---|---|
| Sign in, set up playback, or configure themes, fonts, and proxies | [Getting started](https://spotifast.rocks/getting-started/) |
| Learn shortcuts, command-line controls, and updates | [Everyday use](https://spotifast.rocks/using-spotifast/) |
| Check storage sizes, clear cached audio and find stored files | [Settings and files](https://spotifast.rocks/settings-and-files/) |
| Understand scrolling performance and reduce loading delays | [Make it even faster](https://spotifast.rocks/make-it-even-faster/) |
| Fix "Spotify refused the audio key" or "Spotify is being slow" | [When something goes wrong](https://spotifast.rocks/troubleshooting/) |
| Understand what is stored and sent | [Privacy](https://spotifast.rocks/privacy/) · [How it connects](https://spotifast.rocks/how-it-connects/) |
| Check Spotify and librespot limitations | [What Spotify allows](https://spotifast.rocks/what-spotify-allows/) |
| Is it safe for my account? | [Account safety](https://spotifast.rocks/what-is-spotifast/#account-safety) |
| Report a bug or propose a feature | Read [Contributing](CONTRIBUTING.md), then use the [issue forms](https://github.com/crmne/spotifast/issues/new/choose). |

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening an issue or pull
request. To look at the interface without a Spotify account, run:

```sh
cargo run --features demo -- --demo
```

Translations live in `assets/i18n/`; see
[Translating Spotifast](docs/_reference/translating.md). Release packaging
is described in [PACKAGING.md](PACKAGING.md).

## More native apps

**Want WhatsApp just as fast and native?** [ZapFast](https://zapfast.rocks)
is Spotifast's sibling. Both are built on
[fastframe](https://fastframe.dev).

## Spotify Connect updates

With local playback enabled, Spotify pushes changes from other devices over
Spotifast's existing Connect session. Playback changes trigger a refresh.
Volume-only changes appear directly for the active playback device without
an extra request; an unconfirmed volume change made in Spotifast takes
precedence. Push-triggered refreshes are at least a second apart and wait for
a pending playback read to finish. Changes received during that read are
folded into one follow-up.
Connect pushes are ignored when this computer is the active device both
before and after. A seek on another device triggers a refresh; the position
updates Spotify sends as a song plays on cause no requests. Regular polling
remains the fallback.

## Sonos playback

Sonos speakers use the Spotify Connect session for playback control. Enable
local playback first, then select the speaker in the device picker.

## Experimental Fork — Phase 0.1–0.4.1 Native Spicetify Compatibility, Synchronized Lyrics, Liquid Glass & Marketplace

> **Status & Compliance Notice**: This branch (`exp/phase-0.4.1-stabilization-validation`, forked from upstream `crmne/spotifast` `v0.18.0` @ `f2c2d40a`, preserving `phase-0.1-final` @ `f862ace`, `phase-0.2-final` @ `c7cabe8`, `phase-0.3-final` @ `978e199`, and `phase-0.4-final` @ `56df17c`) is an **experimental research prototype**. It is **not** intended for public binary distribution prior to a Spotify Developer Terms and third-party licensing review. It contains **zero** proprietary Spotify code/assets, **zero** AGPL-3.0 or unlicensed code/assets (100% clean-room MIT Rust + GLSL), **zero** ad-block/DRM/Premium bypasses, and never modifies existing host Spotify or Spicetify installations.

### Use a proxy for Spotifast only

In **Settings > Proxy**, enter the host and port of your running SOCKS5
or HTTP proxy. The built-in player now uses SOCKS5 and authenticated HTTP
alongside the catalogue. For a local proxy, use its loopback address and
configured port. Spotifast does not install or start a proxy service.
The browser sign-in page and Soloist use their own network settings.
LAN receivers and sandboxed extension requests keep their own routing.
See [connection details](docs/_reference/how-it-connects.md#proxy).

### Experimental SNI mode (without WARP, opt-in)

To connect Spotify service hosts directly through a user-supplied IP or
candidate IP list without WARP, VPN, or OS `hosts`/DNS changes, launch
Spotifast explicitly with `--sni-ip` or `--sni-list` (or use **Settings >
Proxy > Experimental SNI mode**):

```sh
# Probe candidate IPs without tokens and exit (non-GUI verification)
spotifast --sni-ip 203.0.113.10 --sni-ip 203.0.113.11 --sni-check

# Launch with automatic route selection (temporarily overrides saved WARP proxy in memory)
spotifast --sni-ip 203.0.113.10
spotifast --sni-list path/to/sni-ips.txt
```

SNI mode works like `curl --resolve <host>:443:<ip>` inside this process only:
it routes strictly exact allowlisted Spotify hostnames (`api.spotify.com`,
`accounts.spotify.com`, `spclient.wg.spotify.com`, plus verified auxiliary
Spotify hosts), enforces standard `rustls` TLS certificate and SNI verification,
leaves all non-Spotify traffic direct, fails closed if no candidate passes, and
never overwrites your saved `settings.json` or WARP profile. Spotify Soloist
runs as Spotify's own child process with its own network stack and is not
routed by SNI mode (use the built-in `librespot` player for SNI playback).
See [connection details](docs/_reference/how-it-connects.md#experimental-sni-mode).

### What Was Added (Preserving Native Spotifast)

Spotifast's native `egui` UI, `librespot` / Soloist playback engines, mini players, Winamp & WMP skins, MilkDrop visualizers, classic lyrics, equalizer, and Spotify Connect remain intact and unmodified. With **zero Chromium/WebView/Electron** and **zero new Cargo crates** beyond Phase 0.1's `rquickjs`, Phase 0.4 transforms the prototype into a daily-driver native music client:

- **Unified Automatic Multi-Provider Lyrics Engine (`src/lyrics_engine/providers.rs`)**: Track-start automatic retrieval across prioritized providers (**User Edits** -> **Local Files** -> **Spotify Session** -> **LRCLIB** -> optional HTTPS custom LRCLIB), duration matching & scoring, instrumental detection, bounded `24 h` negative-result cache (transient errors never poisoned), immediate `AbortHandle` track-change cancellation, global & per-track offsets, attribution diagnostics, authentic syllable/word > line > plain priority (never fabricating word timestamps), and a strictly token-free HTTP client (`build_lyrics_http_client()` via `rustls` ring).
- **Native Lyrics Synchronization Editor (`src/lyrics_engine/editor.rs`, `src/ui/lyrics_editor.rs`)**: Line & inline word timestamp editing, live playback preview (`Play/Pause`, `-2s`/`+2s`, seek-to-line), **Tap-to-Sync** (Line & Word modes with Spacebar), global & per-track offsets, `Shift All ±100ms`, 64-step Undo/Redo, non-destructive local storage with 1-click **Revert to Provider**, and TTML / Enhanced LRC / Standard LRC / Plain Text import & export.
- **Upgraded Apple Music-Inspired Karaoke & Liquid Glass Visuals (`src/ui/{advanced_lyrics,liquid_shader,liquid_glass}.rs`)**: 3-band feathered progressive word sweep + dual-layer ambient glow, true-black **Liquid Glass OLED** (`#000000`) aurora shader, upper curved-glass refraction sheen, tactile hover pills, HiDPI 1440p/4K typography scaling, native VSync high-refresh pacing (`30 / 60 / 120 / 144 / 240 FPS` verified up to `~240 FPS`), and `0.000%` CPU pause when minimized.
- **Native Theme Manager (`src/ui/theme_manager.rs`, `src/theme_import.rs`)**: Original Spotifast, Liquid Glass Dark / OLED / Light presets, 4 curated clean-room custom schemes + user-saved schemes with live RGB color pickers, instant live preview + 1-click **Revert Preview**, **Reset Defaults**, Spicetify `color.ini` / `--spice-*` / `--liquify-*` CSS variable import (with honest unsupported-CSS diagnostics), and `.ini` / `.json` theme export.
- **Secure Native Extension & Theme Marketplace (`src/extensions/marketplace.rs`, `src/ui/marketplace.rs`)**: Curated clean-room MIT starters + verified upstream extensions + native themes + Spicetify `manifest.json` (single & array) URL import, transparent 5-tier compatibility indicators (**Fully Supported / Partially Supported / Native Equivalent / Unsupported / Untested**), explicit user permission & SHA-256 approval gate before writing or executing any JS, Zip-Slip & Zip-Bomb archive defense, DNS-pinned SSRF HTTPS downloads, **Version Pinning**, **Atomic Rollback**, **Uninstall**, and **Safe Mode** integration — without ever weakening the QuickJS sandbox (**15 / 29** unmodified upstream extensions functionally active).

- **Exact FPS Pacer, Per-Process DXGI VRAM & Memory Stabilization (Phase 0.4.1 — `src/ui/frame_pacer.rs`, `src/gpu_telemetry.rs`, `src/images.rs`)**: Phase-locked `30 / 60 / 120 / 144 / 240 FPS` pacing with scoped RAII Windows `timeBeginPeriod(1)` (`120 FPS` verified at `119.9–120.1 FPS` on both `144 Hz` and `240 Hz` displays), native per-process DXGI `IDXGIAdapter3` Dedicated/Shared VRAM telemetry, bounded exponential artwork retry backoff (`ArtLoader`, `LyricsBackdrop`, `SoftenedCovers`), QuickJS periodic GC / snapshot deduplication / VDOM pruning, Marketplace provenance + on-disk SHA-256 tamper audit + unpinned-remote confirmation gate, and strict LRCLIB `Retry-After` & custom-URL SSRF checks.

### CLI Usage (Phase 0.4.1 Daily-Driver & Demo Surfaces)

```sh
# Launch directly into Phase 0.4.1 surfaces (works from portable package or target/release/spotifast.exe)
./spotifast.exe --demo --demo-show advanced-lyrics-fullscreen --lyrics-fps 120
./spotifast.exe --demo --demo-show advanced-lyrics-fullscreen --lyrics-fps 144
./spotifast.exe --demo --demo-show advanced-lyrics-cinema
./spotifast.exe --demo --demo-show lyrics-editor
./spotifast.exe --demo --demo-show liquid-glass-dark
./spotifast.exe --demo --demo-show liquid-glass-oled
./spotifast.exe --demo --demo-show liquid-glass-light
./spotifast.exe --demo --demo-show theme-manager
./spotifast.exe --demo --demo-show marketplace

# Safe Mode or host disabled
./spotifast.exe --demo --extensions-safe-mode
./spotifast.exe --demo --disable-extensions

# Run all Phase 0.1–0.4.1 integration & adversarial security tests (48/48 passing)
cargo test --no-default-features --features extensions,demo --test phase_0_4_1_validation --test phase_0_4_usability_and_security --test phase_0_3_lyrics_and_themes --test spicetify_compat_regression --test spicetify_security_adversarial
```

### Measured Phase 0.4.1 Performance Summary (Windows x64 Release `42.57 MiB`, Dual-Monitor 144 Hz & 240 Hz, `1` OS Process)

| Configuration | Monitor | WS Med (MiB) | Private Med (MiB) | CPU Med / p95 | Frame Time Med (`~FPS`) | DXGI VRAM / Per-PID GPU SM |
| --- | --- | ---: | ---: | ---: | --- | --- |
| Standard Idle (`0` ext, LG OFF) | `DISPLAY1` `1080p@144Hz` | **`114.43`** | `106.88` | **`0.000%`** `/ 0.000%` | — | **`19.26 MiB`** / `0.0%` |
| `10` Compatible Ext (Idle, LG OFF) | `DISPLAY1` `1080p@144Hz` | **`131.10`** | `120.04` | **`0.041%`** `/ 0.452%` | — | **`19.26 MiB`** / `0.0%` |
| `10` Ext + Adv. Lyrics `60 FPS` + LG Dark | `DISPLAY1` `1080p@144Hz` | **`130.52`** | `124.56` | **`0.329%`** `/ 0.391%` | `16.54 ms` (**`60.5 FPS`**) | **`20.64 MiB`** / `0.0%` |
| Minimized Playback (`10` ext + AdvLyrics) | `DISPLAY1` `IsIconic=True` | **`129.81`** | `120.37` | **`0.041%`** `/ 0.043%` | Paused | **`19.14 MiB`** / `0.0%` |
| Adv. Lyrics `30 / 60 / 120 / 144 / 240 FPS` | `DISPLAY1` `1080p@144Hz` | `117.69–118.36` | `105.82–109.75` | `0.21%–0.87%` | **`30.2 / 60.4 / 119.9 / 143.9 / 240.8 FPS`** | `17.14–18.64 MiB` / `0.0%–5.0%` |
| Adv. Lyrics 1440p `30 / 60 / 120 / 144 / 240 FPS` | `DISPLAY2` `1440p@240Hz` | `118.41–118.79` | `119.80–122.15` | `~0.4%–0.9%` | **`30.2 / 60.6 / 120.1 / 144.1 / 240.4 FPS`** | **`37.26 MiB`** / `0.0%–9.5%` |

*(Offline `--demo` runs with warmed shader cache; live LRCLIB verified 12/12 across EN/JA/KO/RU tracks; official Spotify + Spicetify `2.46.7` detected read-only as not running. See `docs/PHASE_0_4_1_BENCHMARKS_AND_SOAK.md` & `docs/PHASE_0_4_1_REAL_WORLD_VALIDATION.md`.)*

### Technical Documentation (Phase 0.1–0.4.1)

- [`docs/USER_TESTING_GUIDE.md`](docs/USER_TESTING_GUIDE.md) — Portable package (`spotifast-portable-v0.4.1-win64`), real Spotify login, Safe Mode & safe `target/` cleanup (`20.14 GiB`)
- [`docs/PHASE_0_4_1_BENCHMARKS_AND_SOAK.md`](docs/PHASE_0_4_1_BENCHMARKS_AND_SOAK.md) — Exact 30–240 FPS verification, DXGI VRAM + `nvidia-smi pmon` per-PID GPU telemetry & Private Bytes leak root-cause fix
- [`docs/PHASE_0_4_1_REAL_WORLD_VALIDATION.md`](docs/PHASE_0_4_1_REAL_WORLD_VALIDATION.md) — Live 12-track EN/JA/KO/RU LRCLIB validation, user-controlled Spotify auth checklist, visual polish & read-only official Spotify audit
- [`docs/PHASE_0_4_1_COMPLIANCE_AND_MARKETPLACE_AUDIT.md`](docs/PHASE_0_4_1_COMPLIANCE_AND_MARKETPLACE_AUDIT.md) — Marketplace provenance/tamper auditing, unpinned remote digest gate, LRCLIB `Retry-After`/SSRF & MIT licensing compliance
- [`docs/COMPATIBILITY_MATRIX.md`](docs/COMPATIBILITY_MATRIX.md) · [`docs/SECURITY_REVIEW.md`](docs/SECURITY_REVIEW.md) · [`docs/PHASE_0_4_BENCHMARKS.md`](docs/PHASE_0_4_BENCHMARKS.md)
- [`docs/LIQUID_LYRICS_AND_THEMES_ANALYSIS.md`](docs/LIQUID_LYRICS_AND_THEMES_ANALYSIS.md) · [`docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md`](docs/PHASE_0_3_WEBVIEW_FEASIBILITY.md) · [`docs/CURRENT_STATE.md`](docs/CURRENT_STATE.md)
- [`ROADMAP.md`](ROADMAP.md) · [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) · [`AGENTS.md`](AGENTS.md) · [`GEMINI.md`](GEMINI.md)

## Acknowledgements

Spotifast uses [librespot](https://github.com/librespot-org/librespot),
[egui](https://www.egui.rs), [fastframe](https://fastframe.dev), the [Inter](https://rsms.me/inter/)
typeface (OFL), and [Lucide](https://lucide.dev) icons (ISC).

Spotifast is an independent project and is not affiliated with Spotify.
Spotify is a trademark of Spotify AB.

Licensed under the [MIT License](LICENSE).

## Star history

<a href="https://www.star-history.com/?repos=crmne%2Fspotifast&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=crmne/spotifast&amp;type=date&amp;theme=dark">
    <img alt="Spotifast GitHub stars over time" src="https://api.star-history.com/chart?repos=crmne/spotifast&amp;type=date">
  </picture>
</a>
