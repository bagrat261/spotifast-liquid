# User Testing Guide — Spotifast Phase 0.4.1 (Stabilization & Real-World Validation)

This guide explains how to launch, test, and troubleshoot the Phase 0.4.1 Windows x64 portable package and development release build without touching any existing official Spotify or Spicetify installation on your machine.

---

## 1. Portable Release Package & Demo Media Locations

- **Standalone Portable Windows x64 Package (Recommended — runs outside the dev repository)**:
  `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4.1-win64\`
  - `spotifast.exe` (built with `--no-default-features --features extensions,demo`, built-in Windows system DLLs only, zero Electron/WebView runtime)
  - `spotifast-portable.txt` (`spotifast-portable-v1` marker activating automatic portable data isolation in `spotifast-data\`)
  - `spotifast-data\` (isolated portable config, state, extensions, lyrics cache, Marketplace state, and logs)
  - `LICENSE` (MIT) · `THIRD_PARTY_NOTICES.md` · `README_PORTABLE.md`
- **Local Phase 0.4.1 Visual Verification Screenshots (stored outside git)**:
  `C:\Users\shama\.gemini\antigravity\scratch\phase-0.4.1-demos\`
  - `01_karaoke_fullscreen_v041.png` — Fullscreen Liquid Karaoke with precision/provider attribution pill (`Syllable-synced · Demo TTML`) and cover specular catchlight
  - `02_karaoke_oled_cinema_v041.png` — True-Black OLED Cinema Karaoke with glass attribution pill
  - `03_liquid_glass_light_v041.png` — Liquid Glass Light with outer silhouette hairline & calibrated floating capsule catchlight
  - `04_native_marketplace_v041.png` — Native Marketplace with high-contrast pill toggles, bordered action buttons & on-disk SHA-256 integrity indicators
- **Host Isolation Guarantee**: Spotifast never reads, modifies, or injects into `%APPDATA%\Spotify`, `%LOCALAPPDATA%\Spotify`, `%APPDATA%\spicetify`, or `%LOCALAPPDATA%\spicetify`.

---

## 2. Launching Spotifast

### Option A — Real Spotify Account (User-Controlled Live Validation)
Double-click `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4.1-win64\spotifast.exe` (or run from PowerShell):

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4.1-win64\spotifast.exe
```

**First-time user-controlled Spotify sign-in (requires Spotify Premium for playback)**:
1. Open the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard), create an app with Redirect URI `http://127.0.0.1:8989/login`, and check **Web API**.
2. Paste your Client ID into Spotifast and click **Sign in with Spotify**, approving in your browser.
3. Click the device icon in the bottom player bar -> **Set up playback here** (or open **Settings**) to authorize local `librespot` / Soloist audio playback and Spotify Connect.
4. Close and relaunch `spotifast.exe` to confirm automatic session restoration from Windows Credential Manager (while all app state stays isolated in `spotifast-data\`).
5. See [`docs/PHASE_0_4_1_REAL_WORLD_VALIDATION.md`](PHASE_0_4_1_REAL_WORLD_VALIDATION.md) for the complete user-controlled live verification checklist.

### Option B — Offline Demo Mode (No Spotify Account Required)
```powershell
$exe = "C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4.1-win64\spotifast.exe"

# Standard demo
& $exe --demo

# Direct Phase 0.4.1 surfaces & exact FPS cap tests (30 / 60 / 120 / 144 / 240 FPS)
& $exe --demo --demo-show advanced-lyrics-fullscreen --lyrics-fps 120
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

## 3. What Is New & Stabilized in Phase 0.4.1

All dialogs are accessible from the **Account / Profile menu** (top-right corner):

1. **Exact FPS Pacer (`src/ui/frame_pacer.rs`)**:
   - Selecting `30`, `60`, `120`, `144`, or `240 FPS` in **Profile Menu -> Liquid Glass & Lyrics** (or `--lyrics-fps <N>`) now enforces the exact target cap across both `144 Hz` and `240 Hz` monitors (a `120 FPS` cap delivers `~120.0 FPS` instead of running away to `238 FPS`).
   - Uses a scoped RAII Windows `timeBeginPeriod(1)` guard that activates only during active `> 60 FPS` pacing and releases immediately when paused, minimized, occluded, or lowered to `<= 60 FPS`.
   - Unfocused secondary-monitor karaoke windows continue animating smoothly rather than freezing when focus moves to another monitor.
2. **Per-Process GPU & VRAM Telemetry (`src/gpu_telemetry.rs`)**:
   - Passing `--bench-frame-times <path.json>` writes exact frame-time percentiles (`median_frame_ms`, `p95_frame_ms`, `mean_frame_ms`) alongside strict **per-process DXGI Dedicated VRAM and Shared GPU Memory** (`IDXGIAdapter3::QueryVideoMemoryInfo`) strictly for Spotifast's own PID.
3. **Marketplace Provenance & Integrity Auditing (`Profile Menu -> Marketplace`)**:
   - Installed packages persist `source_origin`, `digest_pinned`, `approved_at_unix`, and `previous_sha256`, and verify on-disk SHA-256 integrity (`SHA-256 Verified`, `On-Disk Verified`, `Modified On Disk!`, `Missing On Disk`).
   - Remote HTTPS packages without a pinned manifest SHA-256 require toggling `"Confirm source URL & SHA-256"` before `"Approve & Install"` / `"Approve & Update"` unlocks.
   - High-contrast bordered pill toggles (`Safe Mode`, `Installed only`) and card action buttons (`Install…`, `Update`, `Pin`, `Rollback`, `Uninstall`). Uninstalling cleanly removes rollback backups.
4. **Automatic Synchronized Lyrics (`Profile Menu -> Liquid Glass & Lyrics`)**:
   - Verified against live `https://lrclib.net/api` on 12 real EN/JA/KO/RU songs (`12/12` hits, honest `Line-synced` precision without fabricating word timestamps, pure-Rust furigana/romaji/Hangul/Cyrillic support).
   - Strictly honors server `Retry-After` headers and validates custom HTTPS LRCLIB URLs against SSRF / private IPs / non-443 ports.
5. **Long-Session Memory Stability**:
   - Eliminated offline artwork retry storms (`ArtLoader`, `LyricsBackdrop`, `SoftenedCovers` bounded exponential backoff), deduplicated unchanged JS UI snapshots, pruned detached virtual DOM subtrees, and enabled periodic QuickJS GC.

---

## 4. Safe Mode, Official Spotify Read-Only Comparison & Diagnostic Logs

```powershell
# Start with extension JS execution paused
& $exe --extensions-safe-mode

# Disable extension host completely
& $exe --disable-extensions

# Verbose diagnostics
& $exe --verbose

# Export frame-time + per-process DXGI VRAM telemetry JSON
& $exe --demo --demo-show advanced-lyrics-fullscreen --lyrics-fps 120 --bench-frame-times C:\Temp\frame_times.json

# Optional read-only comparison while your own official Spotify + Spicetify is open
python C:\Users\shama\.gemini\antigravity\scratch\spotifast\tools\benchmark_phase_0_4_1.py --compare-spotify --output C:\Temp\spotify_compare.json
```

---

## 5. Cargo `target/` Size & Safe Manual Cleanup Procedure

> **Policy**: Build caches and repository files are **never** deleted automatically without your explicit approval.

Current measured Cargo `target/` disk footprint:
- `target/debug/`: **`19,294,418,859` bytes (`17.97 GiB`)**
- `target/release/`: **`2,332,339,106` bytes (`2.17 GiB`)**
- **Total `target/`**: **`21,626,759,527` bytes (`20.14 GiB`)**

### Safe Manual Cleanup Procedure (Only When You Choose to Reclaim Disk Space)
1. Confirm the finished portable release exists outside the repository at `C:\Users\shama\.gemini\antigravity\scratch\spotifast-portable-v0.4.1-win64\spotifast.exe`.
2. Close any running `spotifast.exe` processes.
3. Remove only disposable Cargo build artifacts and Python bytecode caches (never touching `src/`, `tests/`, `docs/`, `.git/`, `spotifast-portable-v0.4.1-win64/`, or `phase-0.4.1-demos/`):

```powershell
Remove-Item -Path "C:\Users\shama\.gemini\antigravity\scratch\spotifast\target" -Recurse -Force
Remove-Item -Path "C:\Users\shama\.gemini\antigravity\scratch\spotifast\tools\__pycache__" -Recurse -Force -ErrorAction SilentlyContinue
```
