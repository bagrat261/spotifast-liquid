# User Testing Guide — Spotifast Phase 0.3 (Advanced Lyrics, Liquid Glass & Spicetify Compatibility)

This guide explains how to manually launch and test the Phase 0.3 release executable without touching any existing official Spotify or Spicetify installation on your machine.

---

## 1. Release Executable & Local Demo Media Locations

- **Windows Release Binary (Extensions + Demo + Native Advanced Lyrics + Liquid Glass)**:
  `C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe`
- **Build features**: `--no-default-features --features extensions,demo` (`41.93 MiB`, single OS process, zero WebView/Electron)
- **Non-demo verification**: `--no-default-features --features extensions` also compiles cleanly without `demo`.
- **Local Screenshots & Demonstration Recordings (stored outside git)**:
  `C:\Users\shama\.gemini\antigravity\scratch\phase-0.3-demos\`
  - `01_advanced_lyrics_fullscreen.png` — Native Fullscreen Karaoke (word-by-word sweep, duets, background vocals, Japanese furigana & romaji, GPU fluid shader, floating glass media bar)
  - `02_advanced_lyrics_cinema.png` — Cinema Mode
  - `03_advanced_lyrics_sidebar.png` — Expandable Sidebar Karaoke (with Korean romanization & Arabic RTL)
  - `04_liquid_glass_dark.png` — Native Liquid Glass Theme (Dark variant + floating playback capsule)
  - `05_liquid_glass_light.png` — Native Liquid Glass Theme (Light variant)
  - `06_liquid_glass_settings_dialog.png` — Native Liquid Glass & Advanced Lyrics Settings Dialog (`Dialog::LiquidGlass`)
  - `demo_01_advanced_karaoke.mp4` — 7 s `1600×1000` H.264 recording of live progressive word-by-word karaoke & GPU fluid motion
  - `demo_02_liquid_glass_dark.mp4` — 5 s `1600×1000` H.264 recording of Liquid Glass Dark
  - `demo_03_liquid_glass_light.mp4` — 5 s `1600×1000` H.264 recording of Liquid Glass Light
- **Host Isolation Guarantee**: Spotifast never reads, modifies, or injects into `%APPDATA%\Spotify`, `%LOCALAPPDATA%\Spotify`, `%APPDATA%\spicetify`, or `%LOCALAPPDATA%\spicetify`. All extension files, isolated `LocalStorage`, permissions, lyrics caches, and `experimental_ui.json` live strictly inside Spotifast's own config/state/cache directories (or an explicit `--demo-data` / `--extensions-dir` folder).

---

## 2. Launching the Application

### Option A — Demo Mode (Recommended First Launch, No Spotify Login Required)

Launch with sample tracks, visualizers, mini players, Winamp skins, word-synced demo lyrics, and an isolated state folder:

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo
```

Launch directly into **Native Advanced Karaoke Lyrics (Fullscreen)**:

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --demo-show advanced-lyrics-fullscreen --lyrics-fps 60
```

Launch directly into **Cinema Mode**, **Low-Power Mode (30 FPS)**, or **High-Refresh (240 FPS)**:

```powershell
# Cinema mode
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --demo-show advanced-lyrics-cinema

# Low-Power mode (30 FPS motion cap & simplified shader)
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --demo-show advanced-lyrics-fullscreen --low-power

# High refresh-rate target (120 / 144 / 240 FPS on high-refresh monitors)
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --demo-show advanced-lyrics-fullscreen --lyrics-fps 240
```

Launch directly with **Experimental Native Liquid Glass Theme** (Dark or Light):

```powershell
# Liquid Glass Dark
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --demo-show liquid-glass-dark

# Liquid Glass Light
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --demo-show liquid-glass-light
```

Launch with a specific folder of `.js` extensions (for example, the 23 MIT fixtures in this repository):

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --extensions-dir C:\Users\shama\.gemini\antigravity\scratch\spotifast\tests\fixtures\spicetify_extensions
```

### Option B — Normal Mode (Real Spotify Account)

```powershell
# Standard Spotifast
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe

# Normal mode starting with Native Liquid Glass + Advanced Karaoke enabled
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --liquid-glass --advanced-lyrics
```

*(Note: Official Spotify Web API Development Mode restricts deprecated endpoints such as `/v1/audio-features`; Spotifast surfaces `403 compat:spotify-dev-mode-restricted` transparently and never exposes OAuth tokens to extensions.)*

---

## 3. Using Native Advanced Lyrics & Liquid Glass Theme

1. Click your **Account / Profile menu** in the top-right corner of Spotifast.
2. Click **Liquid Glass & Lyrics** to open the native `Dialog::LiquidGlass` settings dialog.
3. **Liquid Glass Theme Controls**:
   - Enable/disable **Native Liquid Glass Theme**.
   - Switch between **Follow Theme**, **Dark Glass**, and **Light Glass** variants.
   - Adjust **Panel Opacity**, **Corner Radius (px)**, and **Frost / Blur Depth** sliders live.
   - Toggle **Floating playback bar**, **Animated GPU backdrop**, **Dynamic album colors**, and **Refraction & specular highlights**.
   - Click **Import color.ini / user.css…** to import a Spicetify `color.ini` scheme or `--spice-*` / `--liquify-*` CSS custom properties; unsupported arbitrary DOM CSS selectors are honestly listed under diagnostics rather than silently ignored.
4. **Advanced Native Karaoke Lyrics Controls**:
   - Toggle **Advanced Karaoke Mode** directly from the dialog or using the **Liquid Karaoke / Classic View** pill in the Lyrics sidebar or Fullscreen lyrics view (classic Spotifast lyrics and MilkDrop modes remain completely intact).
   - Inside Fullscreen / Sidebar Karaoke:
     - Click any lyric line to **click-to-seek** directly to that timestamp.
     - Toggle **Cinema**, **Controls** (floating glass playback capsule), **Wide/Narrow** expandable sidebar, **CJK/Cyrillic Romanization**, **Japanese Furigana**, **Low-Power (30 FPS)**, or select **30 / 60 / 120 / 144 / 240 FPS** cap.
     - Open the inline **Settings** (`⚙`) card to adjust **Timing Offset (`-50 ms` / `+50 ms` / reset)** or click **Import `.ttml`/`.lrc`…** to load local TTML, Enhanced LRC, LRC, or plain lyrics files (saved per track in Spotifast's own state directory).

---

## 4. Opening the Extensions Manager & Enabling Extensions

1. Click your **Account / Profile menu** -> **Extensions** (`Dialog::Extensions`).
2. Inside the Extensions Manager you can:
   - Toggle the global **Enable extensions** kill-switch.
   - Toggle **Safe mode**, **Auto-suspend incompatible**, and **Hot reload** (`notify` file watcher, `300 ms` debounce).
   - Toggle individual extensions on or off, expand **Settings** (`Spicetify.SettingsSection`), expand **Permissions** (grant/revoke per-extension capabilities like `net:https:en.wikipedia.org`), or click **Reset** on any `Faulted`, `Quarantined`, or `Suspended (Incompatible)` extension.

---

## 5. Installing Local `.js` Extensions via the UI

1. Open **Account Menu -> Extensions** and click **Install .js…**.
2. Pick any local Spicetify `.js` file (up to `2 MiB`, valid UTF-8).
3. Review the **Approve Local Extension** security preview card (filename, size, SHA-256 prefix, metadata header, detected `Spicetify.*` APIs, external HTTPS hosts which remain blocked by default, and any `React`/`ReactDOM` warning).
4. Click **Approve & Install** (atomically copies into Spotifast's `extensions` folder and loads it) or **Cancel**.

---

## 6. Safe Mode & Disabling Extensions

- **CLI flag**:
  ```powershell
  C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --extensions-safe-mode
  ```
- **Environment variable**:
  ```powershell
  $env:SPOTIFAST_EXTENSIONS_SAFE_MODE = "1"
  C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo
  ```
- **UI toggle**: Open **Account Menu -> Extensions** and check **Safe mode** (or click **Exit Safe Mode** on the warning banner).
- **Automatic Crash Recovery**: If Spotifast terminates abnormally while booting extensions, `<state_dir>/extensions_boot.sentinel` automatically starts the next session in Safe Mode.
- **Disable extension host completely**:
  ```powershell
  C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --disable-extensions
  ```

---

## 7. Collecting Diagnostic Logs

1. **Per-extension diagnostics (one click)**: Open **Account Menu -> Extensions**, expand **Logs & Diagnostics** on any extension, and click **Copy diagnostics** (includes status, CPU time, QuickJS heap, `missing_apis`, `missing_dom_selectors`, structured `security:*`/`scheduler:*`/`compat:*` codes, and console logs).
2. **Application runtime & frame-time telemetry**:
   ```powershell
   # Verbose runtime tracing
   C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --verbose

   # Export real UI frame-time JSON telemetry (median/p95 ms & effective FPS)
   C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --demo-show advanced-lyrics-fullscreen --bench-frame-times C:\Temp\frame_times.json
   ```
3. **Spotifast-owned state/config files** (strictly isolated from host Spotify):
   - `<spotifast_config_dir>/experimental_ui.json` — Phase 0.3 Advanced Lyrics & Liquid Glass preferences
   - `<spotifast_config_dir>/extensions.json` — Extension toggles & granted permissions
   - `<spotifast_state_dir>/extensions_storage.json` — Per-extension isolated `LocalStorage`
   - `<spotifast_state_dir>/user_lyrics/` — User-imported `.ttml`/`.elrc`/`.lrc` overrides & timing offsets
   - `<spotifast_cache_dir>/rich_lyrics/` — Bounded LRU rich lyrics disk cache (`<= 256` files / `<= 16 MiB`)
