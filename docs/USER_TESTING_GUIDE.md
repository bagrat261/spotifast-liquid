# User Testing Guide — Spotifast Phase 0.2 (Experimental Spicetify Compatibility)

This guide explains how to manually launch and test the Phase 0.2 release executable without touching any existing official Spotify or Spicetify installation on your machine.

---

## 1. Release Executable Location

- **Windows Release Binary (with Extensions + Demo Mode)**:
  `C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe`
- **Build features**: `--no-default-features --features extensions,demo`
- **Non-demo release check**: `--no-default-features --features extensions` also compiles cleanly without `demo`.
- **Host isolation guarantee**: Spotifast never reads, modifies, or injects into `%APPDATA%\Spotify`, `%LOCALAPPDATA%\Spotify`, `%APPDATA%\spicetify`, or `%LOCALAPPDATA%\spicetify`. All extension files, isolated `LocalStorage` data, and permissions live strictly inside Spotifast's own config/state directories (or an explicit `--demo-data` / `--extensions-dir` folder).

---

## 2. Launching the Application

### Option A — Demo Mode (Recommended First Launch, No Spotify Login Required)

Launch with sample tracks, visualizers, mini players, Winamp skins, and an isolated temporary state folder:

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo
```

To test with a specific folder of `.js` extensions (for example, the 23 MIT fixtures in this repository):

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --extensions-dir C:\Users\shama\.gemini\antigravity\scratch\spotifast\tests\fixtures\spicetify_extensions
```

To keep demo data completely isolated in a throwaway folder:

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --demo-data C:\Temp\spotifast-test-data
```

### Option B — Normal Mode (Real Spotify Account)

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe
```

*(Note: Official Spotify Web API Development Mode restricts deprecated endpoints such as `/v1/audio-features`; Spotifast surfaces `403 compat:spotify-dev-mode-restricted` transparently and never exposes OAuth tokens to extensions.)*

---

## 3. Opening the Extensions Manager & Enabling Extensions

1. Click your **Account / Profile menu** in the top-right corner of Spotifast.
2. Click **Extensions** to open the native `egui` **Extensions Manager** dialog (`Dialog::Extensions`).
3. Inside the Extensions Manager you can:
   - Toggle the global **Enable extensions** kill-switch.
   - Toggle **Safe mode**, **Auto-suspend incompatible**, and **Hot reload** (`notify` file watcher, `300 ms` debounce).
   - Toggle individual extensions on or off using the checkbox beside each extension.
   - Expand **Settings** for extensions using `Spicetify.SettingsSection`.
   - Expand **Permissions** to review and explicitly grant or revoke per-extension capabilities (for example, `net:https:en.wikipedia.org` for `wikify.js`).
   - Click **Reset** on any `Faulted`, `Quarantined`, or `Suspended (Incompatible)` extension to reboot it cleanly.

---

## 4. Installing Local `.js` Extensions via the UI

1. Open **Account Menu -> Extensions**.
2. Click **Install .js…**.
3. Pick any local Spicetify `.js` file (up to `2 MiB`, valid UTF-8).
4. Review the **Approve Local Extension** security card:
   - Filename, file size, and SHA-256 digest prefix.
   - Parsed header metadata (`// NAME:`, `// AUTHOR:`, `// DESCRIPTION:` or `@name`/`@author`).
   - Statically detected `Spicetify.*` APIs.
   - Referenced external `https://` hosts (which remain **blocked by default** until explicitly granted in Permissions).
   - Warning badge if the script references `Spicetify.React` / `ReactDOM`.
5. Click **Approve & Install** (atomically copies the file into Spotifast's `extensions` folder and boots it) or **Cancel**.

Alternatively, click **Open folder** to open Spotifast's `extensions` directory in Explorer, drop `.js` files there, and let **Hot reload** (or **Reload all**) load them automatically.

---

## 5. Safe Mode & Disabling Extensions

### Entering Safe Mode (Discover Extensions Without Executing Any JS)

- **CLI flag**:
  ```powershell
  C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --extensions-safe-mode
  ```
- **Environment variable**:
  ```powershell
  $env:SPOTIFAST_EXTENSIONS_SAFE_MODE = "1"
  C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo
  ```
- **UI toggle**: Open **Account Menu -> Extensions** and check **Safe mode** (or click **Exit Safe Mode** on the warning banner to resume normal execution).
- **Automatic Crash Recovery**: If Spotifast ever terminates abnormally while booting extensions, the `<state_dir>/extensions_boot.sentinel` marker automatically starts the next session in Safe Mode with a diagnostic banner.

### Completely Disabling the Extension Host for One Session

```powershell
C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --disable-extensions
```

---

## 6. Collecting Diagnostic Logs

1. **Per-extension diagnostics (one click)**:
   - Open **Account Menu -> Extensions**, expand **Logs & Diagnostics** on any extension, and click **Copy diagnostics**.
   - This copies extension status, CPU time (`ms` & `%`), QuickJS heap (`KiB`), unsupported APIs (`missing_apis`), unsupported DOM selectors (`missing_dom_selectors`), structured diagnostics (e.g. `security:permission-denied`, `scheduler:backoff`, `compat:spotify-dev-mode-restricted`), and recent console output to your clipboard.
2. **Application runtime logs**:
   - Launch with `--verbose` to increase tracing output from `spotifast-ext-host` and the playback backend:
     ```powershell
     C:\Users\shama\.gemini\antigravity\scratch\spotifast\target\release\spotifast.exe --demo --verbose
     ```
   - Extension configuration and isolated storage files live strictly in Spotifast's own directories:
     - Config / permissions / toggles: `<spotifast_config_dir>/extensions.json`
     - Isolated `LocalStorage`: `<spotifast_state_dir>/extensions_storage.json`
     - Boot crash sentinel (transient): `<spotifast_state_dir>/extensions_boot.sentinel`
