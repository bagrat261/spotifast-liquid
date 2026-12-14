# User Testing Guide — Spotifast Phase 0.4 (Real-World Usability Update)

This guide explains how to launch, test, and troubleshoot the Phase 0.4 Windows x64 portable package and development release build without touching any existing official Spotify or Spicetify installation on your machine.

---

## 1. Portable Release Package & Demo Media Locations

- **Standalone Portable Windows x64 Package (Recommended — runs outside the dev repository)**:
  `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4-win64\`
  - `spotifast.exe` (`44,608,000` bytes / `42.54 MiB`, built with `--no-default-features --features extensions,demo`, built-in Windows system DLLs only, zero Electron/WebView runtime)
  - `spotifast-portable.txt` (`spotifast-portable-v1` marker activating automatic portable data isolation in `spotifast-data\`)
  - `spotifast-data\` (isolated portable config, state, extensions, lyrics cache, Marketplace state, and logs)
  - `LICENSE` (MIT) · `THIRD_PARTY_NOTICES.md` · `README_PORTABLE.md`
- **Local Phase 0.4 Screenshots & Demonstration Recordings (stored outside git)**:
  `C:\Users\shama\.gemini\antigravity\scratch\phase-0.4-demos\`
  - `01_karaoke_fullscreen_v04.png` — Fullscreen Liquid Karaoke (feathered word sweep, duets, Japanese furigana & romaji, GPU aurora shader, floating glass controls)
  - `02_karaoke_oled_cinema.png` — True-Black OLED Cinema Karaoke
  - `03_lyrics_sync_editor.png` — Native Lyrics Sync Editor (line/word timestamps, Tap-to-Sync, offsets, TTML/ELRC/LRC/Plain export)
  - `04_liquid_glass_dark_v04.png` — Native Liquid Glass Dark (refractive sheen + floating playback bar)
  - `05_liquid_glass_oled.png` — Native Liquid Glass OLED (`#000000` true-black obsidian glass)
  - `06_liquid_glass_light_v04.png` — Native Liquid Glass Light
  - `07_theme_manager.png` — Native Theme Manager (4-column presets, custom color schemes, live RGB color pickers, import/export)
  - `08_native_marketplace.png` — Native Extension & Theme Marketplace (search, filters, compatibility badges, Safe Mode, Spicetify `manifest.json` import)
  - `demo_01_karaoke_feathered_144hz.mp4` · `demo_02_liquid_glass_oled.mp4` · `demo_03_marketplace_and_theme.mp4`
- **Host Isolation Guarantee**: Spotifast never reads, modifies, or injects into `%APPDATA%\Spotify`, `%LOCALAPPDATA%\Spotify`, `%APPDATA%\spicetify`, or `%LOCALAPPDATA%\spicetify`.

---

## 2. Launching Spotifast

### Option A — Real Spotify Account (Daily Driver)
Double-click `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4-win64\spotifast.exe` (or run from PowerShell):

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4-win64\spotifast.exe
```

**First-time user-controlled Spotify sign-in (requires Spotify Premium for playback)**:
1. Open the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard), create an app with Redirect URI `http://127.0.0.1:8989/login`, and check **Web API**.
2. Paste your Client ID into Spotifast and click **Sign in with Spotify**, approving in your browser.
3. Click the device icon in the bottom player bar -> **Set up playback here** (or open **Settings**) to authorize local `librespot` / Soloist audio playback and Spotify Connect.
4. See [`docs/PHASE_0_4_AUDIT_AND_PLAYBACK_VERIFICATION.md`](PHASE_0_4_AUDIT_AND_PLAYBACK_VERIFICATION.md) for the complete 15-item live playback manual verification checklist.

### Option B — Offline Demo Mode (No Spotify Account Required)
```powershell
$exe = "C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4-win64\spotifast.exe"

# Standard demo
& $exe --demo

# Direct demo surfaces
& $exe --demo --demo-show advanced-lyrics-fullscreen --lyrics-fps 144
& $exe --demo --demo-show advanced-lyrics-cinema
& $exe --demo --demo-show lyrics-editor
& $exe --demo --demo-show liquid-glass-dark
& $exe --demo --demo-show liquid-glass-oled
& $exe --demo --demo-show liquid-glass-light
& $exe --demo --demo-show theme-manager
& $exe --demo --demo-show marketplace
```

---

## 3. Using Phase 0.4 Daily-Driver Features

All Phase 0.4 dialogs are accessible from the **Account / Profile menu** (top-right corner):

1. **Marketplace (`Profile Menu -> Marketplace`)**:
   - Browse curated clean-room MIT starters, verified upstream Spicetify extensions, native themes, and transparently labeled **Native Equivalent** / **Partially Supported** / **Unsupported** entries.
   - Import external Spicetify `manifest.json` repositories via the HTTPS URL box (imported entries are automatically marked **Untested**).
   - Click **Install…** to inspect SHA-256, SPDX license, detected `Spicetify.*` APIs, and external HTTPS hosts; nothing is written or executed until you click **Approve & Install**.
   - Installed packages support **Update**, **Pin / Unpin** (blocks updates while pinned), **Rollback** (restores SHA-256-verified prior version), **Uninstall**, and **Safe Mode**.
2. **Extensions Manager (`Profile Menu -> Extensions`)**:
   - Manage per-extension enable switches, **Permissions** (explicitly grant/revoke `net:https:<host>`), `SettingsSection` UI, **Install .js…** local file approval, **Hot reload**, **Auto-suspend incompatible**, **Safe mode**, CPU/QuickJS heap stats, and one-click **Copy diagnostics**.
3. **Native Theme Manager (`Profile Menu -> Theme Manager`)**:
   - Live-preview **Original Spotifast**, **Liquid Glass Dark**, **Liquid Glass OLED** (`#000000` true black), and **Liquid Glass Light**, plus 4 curated custom color schemes (*Midnight Emerald*, *Aurora Violet*, *Nordic Slate*, *Daylight Frost*).
   - Customize Accent, Window, Panel, Surface, and Text colors live with RGB color pickers, save custom schemes, **Revert Preview**, **Reset Defaults**, import Spicetify `color.ini` / `--spice-*` / `--liquify-*` CSS variables (with honest unsupported-CSS diagnostics), and export as Spicetify `color.ini` or Spotifast `.json`.
4. **Automatic Synchronized Lyrics (`Profile Menu -> Liquid Glass & Lyrics`)**:
   - Automatic track-start lookup across prioritized providers (**User Edits** -> **Local Files** -> **Spotify Session** -> **LRCLIB** -> optional HTTPS custom LRCLIB).
   - Reorder provider priorities (`↑`/`↓`), toggle individual providers, adjust duration tolerance (`2–60 s`) and global timing offset (`±5,000 ms`), inspect live lookup diagnostics & attribution, and choose `30 / 60 / 120 / 144 / 240 FPS` or **Low-Power (30 FPS)**.
5. **Native Lyrics Sync Editor (`Fullscreen / Sidebar Karaoke -> Edit Sync`)**:
   - Play/Pause, `-2s`/`+2s`, click any line's `▶` to seek preview, edit line & word timestamps inline, **Tap-to-Sync** (`Space` or button in Line or Word mode), adjust per-track & global offsets, **Shift All ±100ms**, **Undo / Redo** (64 steps), **Revert to Provider** (non-destructive), **Save Local Edit**, and import/export `.ttml`, `.elrc`, `.lrc`, or `.txt`.

---

## 4. Safe Mode & Diagnostic Logs

```powershell
# Start with extension JS execution paused
& $exe --extensions-safe-mode

# Disable extension host completely
& $exe --disable-extensions

# Verbose diagnostics
& $exe --verbose

# Export frame-time telemetry JSON
& $exe --demo --demo-show advanced-lyrics-fullscreen --bench-frame-times C:\Temp\frame_times.json
```

---

## 5. Cargo `target/` Size & Safe Manual Cleanup Procedure

During Phase 0.4 development and testing (`debug` test binaries + `release` LTO build), the Cargo build directory grew to:
- `target/debug/`: **`18,048,694,183` bytes (`17,212.58 MiB` / `16.809 GiB`)**
- `target/release/`: **`2,331,254,337` bytes (`2,223.26 MiB` / `2.171 GiB`)**
- **Total `target/`**: **`20,379,953,170` bytes (`19,435.84 MiB` / `18.980 GiB`)**

### Safe Cleanup Procedure (Preserves Source Repo, Portable Release & Demo Media)
1. Confirm the finished portable release package exists outside the repository at `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4-win64\spotifast.exe`.
2. Close any running `spotifast.exe` processes.
3. Remove only disposable Cargo build artifacts and Python bytecode caches (never touching `src/`, `tests/`, `docs/`, `.git/`, `spotifast-portable-v0.4-win64/`, or `phase-0.4-demos/`):

```powershell
# Reclaim ~19 GiB of Cargo build artifacts safely (re-run `cargo build --release ...` anytime to rebuild)
Remove-Item -Path "C:\Users\shama\.gemini\antigravity\scratch\spotifast\target" -Recurse -Force
Remove-Item -Path "C:\Users\shama\.gemini\antigravity\scratch\spotifast\tools\__pycache__" -Recurse -Force -ErrorAction SilentlyContinue
```
