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

## Experimental Fork — Phase 0.1 & Phase 0.2 Native Spicetify Compatibility

> **Status & Compliance Notice**: This branch (`exp/phase-0.1-spicetify-compat`, forked from upstream `crmne/spotifast` `v0.18.0` @ `f2c2d40a`, Phase 0.1 preserved at tag `phase-0.1-final` @ `f862ace`) is an **experimental research prototype** for native Spicetify extension compatibility. It is **not** intended for public binary distribution prior to a Spotify Developer Terms and integration compliance review. It contains zero proprietary Spotify code or assets, zero ad-block/DRM/Premium bypasses, and never modifies existing host Spotify or Spicetify installations.

### What Was Added (Preserving Native Spotifast)

Spotifast's native `egui` UI, `librespot` / Soloist playback engines, mini players, Winamp & WMP skins, MilkDrop visualizers, lyrics, equalizer, and Spotify Connect remain intact and unmodified. Behind the optional Cargo feature `extensions` (enabled by default, zero Chromium/WebView/Electron), Phase 0.2 delivers:

- **Hardened Sandboxed QuickJS-NG Runtime (`src/extensions/`)**: Isolated `rquickjs 0.15` `Runtime` + `Context` per extension on `spotifast-ext-host`, strict per-extension `LocalStorage` partitioning (`namespaces[ext_id][key]`), `8 MiB` heap / `512 KiB` stack / `50 ms` sync / `25 ms` & `4,096`-callback microtask limits, `128` events/turn cap, `64` timers >= `10 ms`, frozen dispatch & credential traps, adaptive missing-DOM exponential backoff (`<= 30 s`), and optional auto-suspension (`SuspendedIncompatible`).
- **Capability-Scoped `CosmosAsync` & Mediated `GraphQL` (`src/extensions/cosmos.rs`)**: Async `GET`/`POST`/`PUT`/`DELETE` over an explicit Spotify Web API allowlist + per-extension external HTTPS consent (`net:https:<host>`), token-bucket rate limits & concurrency caps, `1 MiB` response cap, `10 s` timeout & unload cancellation, DNS + manual HTTP redirect SSRF protection (blocking private/loopback/IPv6-mapped/metadata & internal `spclient` hosts), zero OAuth token access, and honest `403 compat:spotify-dev-mode-restricted` handling for deprecated endpoints.
- **Extended `Spicetify.*` APIs & Semantic Virtual DOM Bridge (`src/extensions/bootstrap.js`, `src/ui/`)**: Full `Platform.{PlayerAPI,PlaybackAPI,LibraryAPI,PlaylistAPI,History,ClipboardAPI}`, `SettingsSection` (`spcr-settings`), `PopupModal` (`<textarea>`, `<table>`/`.stats-table` -> `egui::Grid`, `.setting-row` toggles), semantic native UI anchors (`[data-testid="control-button-skip-back"]`, `.main-nowPlayingBar-volumeBar` -> playbar status, `#queue-panel`/`--queue-remaining` -> Queue header badge, `document.styleSheets` `Palette` reflection), bounded `MutationObserver`, and missing-API diagnostic proxy.
- **Native Extensions Manager (`Dialog::Extensions`)**: Global enable switch, Safe Mode (`--extensions-safe-mode` + crash-recovery boot sentinel), Auto-suspend incompatible toggle, debounced `notify` hot reload, local `.js` installation (`Install .js…`) with explicit User Approval preview card, per-extension permissions & `SettingsSection` controls, CPU/Heap metrics, and one-click Copy Diagnostics.

### CLI Usage (Demo, Safe Mode & Testing)

```sh
# Launch release executable in demo mode with an isolated extensions directory
./target/release/spotifast.exe --demo --extensions-dir ./tests/fixtures/spicetify_extensions

# Launch in Safe Mode (discover extensions without executing JS)
./target/release/spotifast.exe --demo --extensions-safe-mode

# Disable the extension host completely for this session
./target/release/spotifast.exe --demo --disable-extensions

# Run automated compatibility (29 unmodified extensions) & adversarial security (9 vectors) suites
cargo test --no-default-features --features extensions,demo --test spicetify_compat_regression
cargo test --no-default-features --features extensions,demo --test spicetify_security_adversarial
```

### Measured Performance Summary (Windows x86_64 Release Demo — Median / p95)

| Configuration | Binary Size | Startup Median / p95 | Idle WS Median | Idle Tree Priv | Idle CPU Median / p95 | Demo Playback CPU Median |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Unmodified Spotifast `v0.18.0` | `39.55 MiB` | `438.36 / 759.99 ms` | `113.67 MiB` | `117.87 MiB` | `0.000% / 0.000%` | `0.308%` |
| Phase 0.1 (`f862ace`, 10 mixed ext) | `41.17 MiB` | `436.09 / 442.16 ms` | `127.55 MiB` | `125.00 MiB` | `0.435% / 0.972%` | `0.633%` |
| Phase 0.2 (`0` extensions) | `41.48 MiB` | `444.79 / 687.17 ms` | `114.52 MiB` | `115.70 MiB` | `0.000% / 0.000%` | `0.325%` |
| Phase 0.2 (`1` extension) | `41.48 MiB` | `468.06 / 508.14 ms` | `121.23 MiB` | `117.10 MiB` | `0.000% / 0.751%` | `0.395%` |
| Phase 0.2 (`5` compatible ext) | `41.48 MiB` | `455.53 / 470.46 ms` | `125.08 MiB` | `120.69 MiB` | `0.000% / 0.628%` | `0.390%` |
| Phase 0.2 (`10` compatible ext) | `41.48 MiB` | `450.40 / 485.62 ms` | `130.63 MiB` | `124.65 MiB` | **`0.065%`** `/ 0.667%` | `0.390%` |
| Phase 0.2 (`10` mixed — Phase 0.1 set) | `41.48 MiB` | `461.33 / 477.79 ms` | `130.53 MiB` | `125.96 MiB` | **`0.051%` / `0.384%`** | `0.515%` |
| Phase 0.2 (`20` extensions) | `41.48 MiB` | `525.31 / 666.20 ms` | `139.79 MiB` | `136.10 MiB` | `0.065% / 0.586%` | `0.130%` |

*(45 s soak test with 10 compatible extensions: `+0.68 MiB` private delta, `0.000%` median CPU, 1 OS process in tree.)*

### Technical Documentation (Phase 0.1 & Phase 0.2)

- [`docs/USER_TESTING_GUIDE.md`](docs/USER_TESTING_GUIDE.md) — Manual launch, Safe Mode, local `.js` installation & log collection
- [`docs/PHASE_0_2_BENCHMARKS.md`](docs/PHASE_0_2_BENCHMARKS.md) — Phase 0.2 side-by-side scaling (0/1/5/10/20) & 45 s soak benchmarks (`docs/benchmarks/phase_0_2_benchmarks.json`)
- [`docs/COMPATIBILITY_MATRIX.md`](docs/COMPATIBILITY_MATRIX.md) — 29 unmodified Spicetify extensions behavioral verification & 5-tier classification
- [`docs/SECURITY_REVIEW.md`](docs/SECURITY_REVIEW.md) — 9-vector adversarial security review & in-process sandboxing boundaries
- [`docs/VIRTUAL_DOM_EVALUATION.md`](docs/VIRTUAL_DOM_EVALUATION.md) — Semantic Virtual DOM bridge evaluation (zero WebView)
- [`docs/PHASE_0_1_VERIFICATION.md`](docs/PHASE_0_1_VERIFICATION.md) — Phase 0.1 audit & isolation hardening findings
- [`docs/CURRENT_STATE.md`](docs/CURRENT_STATE.md) — Milestone progress ledger
- [`docs/EXTENSION_RUNTIME_ARCHITECTURE.md`](docs/EXTENSION_RUNTIME_ARCHITECTURE.md) · [`docs/JS_ENGINE_EVALUATION.md`](docs/JS_ENGINE_EVALUATION.md) · [`docs/WEBVIEW_EVALUATION.md`](docs/WEBVIEW_EVALUATION.md) · [`docs/ARCHITECTURE_RECOMMENDATION.md`](docs/ARCHITECTURE_RECOMMENDATION.md)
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
