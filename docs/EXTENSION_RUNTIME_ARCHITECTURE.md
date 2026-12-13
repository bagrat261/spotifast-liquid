# Spicetify Extension Runtime Architecture — Spotifast Phase 0.1

## 1. Design Goals

1. **Preserve Native Performance**: Never run JavaScript on the `egui` UI thread; keep idle CPU overhead at `0%` when no extension timers or player changes occur.
2. **Isolate Extensions Completely**: Each enabled `.js` extension executes inside its own dedicated **QuickJS-NG (`rquickjs 0.15`)** `Runtime` and `Context`, preventing cross-extension state corruption or resource exhaustion.
3. **Hard Security Boundaries**: Block filesystem access, shell/process spawning, credential/OAuth token extraction, and unmediated network/SSRF calls.
4. **Generic Native UI Integration**: Project standard Spicetify registration APIs (`Topbar`, `Playbar`, `Menu`, `ContextMenu`, `PopupModal`, `showNotification`, `Mousetrap`/`Keyboard`) onto Spotifast's native `egui` widgets without per-extension hardcoding.
5. **Upstream Mergeability**: Isolate all runtime logic in `src/extensions/` and `src/ui/extensions.rs` behind the optional Cargo feature `extensions`, keeping core Spotifast files minimal and `src/settings.rs` untouched.

---

## 2. Threading & Lock-Free Data Flow

```text
+-----------------------------------+       mpsc::Sender<ExtensionCommand>      +-------------------------------------+
|        egui UI Thread (App)       | ----------------------------------------> |   Dedicated OS Thread               |
|                                   |   SyncPlayerState (throttled >=400ms)     |   "spotifast-ext-host"              |
|  - Draws topbar/playbar/menus     |   TriggerTopbar / Playbar / Menu / Ctx    |                                     |
|  - Reads Arc<ExtensionUiSnapshot> |   EvaluateContextMenu / TriggerShortcut   |   Per-extension isolated runtimes:  |
|    via non-blocking RwLock::read  |   TriggerModalWidget / SetEnabled/Reload  |   +-------------------------------+ |
|  - Never executes JS or waits     |                                           |   | Ext A: rquickjs::Runtime+Ctx  | |
|    on JS locks                    | <---------------------------------------- |   | Ext B: rquickjs::Runtime+Ctx  | |
|                                   |       mpsc::Receiver<ExtensionHostEvent>  |   | ...                           | |
|  - Applies Playback/Queue/Toast   |       + Arc<RwLock<Arc<UiSnapshot>>>      |   +-------------------------------+ |
|    actions in App::tick/apply     |       + Waker::wake() (only on change)    |   - Blocks on recv() when 0 timers  |
+-----------------------------------+                                           +-------------------------------------+
```

### Zero-Wakeup Idle Behavior
- When no extension has active `setTimeout`/`setInterval` timers, `spotifast-ext-host` blocks cleanly on `cmd_rx.recv()`, consuming **0% CPU**.
- `App::sync_extensions()` compares each `PlayerSnapshot` against the last sent snapshot: state transitions (track/pause/shuffle/repeat/volume/mute/queue changes) sync immediately, while playback progress ticks sync at most once every `400 ms` only while playing — and **never** while paused.
- `Waker::wake()` is invoked only when `spotifast-ext-host` actually publishes a snapshot revision change or emits an `ExtensionHostEvent` (guarded by `event_sent: AtomicBool`), avoiding idle frame churn.

---

## 3. Sandbox & Resource Limits (`src/extensions/security.rs`, `src/extensions/host.rs`)

| Control | Enforced Mechanism | Default Limit |
| --- | --- | --- |
| **Per-Extension Heap** | `rquickjs::Runtime::set_memory_limit` | **8 MiB** |
| **Per-Extension Call Stack** | `rquickjs::Runtime::set_max_stack_size` | **512 KiB** |
| **Synchronous Execution Deadline** | `rquickjs::Runtime::set_interrupt_handler` (checked by QuickJS bytecode loop) | **50 ms** per eval/callback |
| **Fault Containment & Quarantine** | Fault counter per extension; resets runtime state cleanly | **3 faults -> `Quarantined`** |
| **Timer Quota & Floor** | Host-managed timer heap (no JS spin timers) | **64 timers/ext**, **>= 10 ms** interval |
| **Storage Quota** | Atomic JSON persistence in `<dirs.state>/extensions_storage.json` (`src/extensions/storage.rs`) | **2 MiB/ext**, **8 MiB global** |
| **Filesystem / Process / Shell** | Absent from QuickJS intrinsics (no `std`, `os`, `fs`, `child_process`, `require`, `process`) | **0 access** |
| **Credential Protection** | Hard JS `Proxy` traps on `Platform.AuthorizationAPI`, `_tokenProvider._token.*`, `Platform.Session.*token*` | **Always blocked + logged (`[security:credential-access-denied]`)** |
| **Network / SSRF Policy** | `NetworkPolicy::DenyByDefault` + explicit RFC1918/loopback/link-local/metadata IP blocklist | **Denied by default in Phase 0.1** |

---

## 4. Compatibility Shim Layer (`src/extensions/bootstrap.js`)

The bootstrap injects a standards-aligned `Spicetify` global plus lightweight browser shims (`EventTarget`, `CustomEvent`, `console`, `setTimeout`/`setInterval`, `localStorage`, `atob`/`btoa`, `URL`, `URLSearchParams`, and a diagnostic virtual DOM):

- **`Spicetify.Player` & `Spicetify.Queue`**: Exposes both modern `Player.data.item` and legacy `Player.data.track` (including `metadata["collection.in_collection"]`, `metadata.is_explicit`, `metadata.duration`, `artists`, `album`), events (`songchange`, `onplaypause`, `onprogress`, `appchange`), transport (`play`, `pause`, `togglePlay`, `next`, `back`, `seek`, `skipForward`, `skipBack`, `setVolume`, `increaseVolume`, `decreaseVolume`, `setMute`, `setShuffle`, `setRepeat`, `toggleHeart`, `formatTime`), and `Spicetify.addToQueue` / `Platform.PlayerAPI.{getQueue, addToQueue, insertIntoQueue}`.
- **`Spicetify.URI`**: Complete URI parser, builder, `Type` enum (`TRACK`, `ALBUM`, `ARTIST`, `PLAYLIST`, `PLAYLIST_V2`, `EPISODE`, `SHOW`, `LOCAL`, etc.), predicates (`isTrack`, `isPlaylistV1OrV2`, etc.), `toURL()`, and base62/hex conversion.
- **`Spicetify.LocalStorage` & `window.localStorage`**: Namespaced per extension (with cross-key compatibility inside each extension) persisted atomically to `<dirs.state>/extensions_storage.json`, isolated from host Spicetify/Spotify.
- **Two-Stage `ContextMenu` Evaluation**:
  1. At registration time, `bootstrap.js` pre-probes `shouldAdd([sampleUri])` against canonical URI types (`track`, `album`, `artist`, `playlist`, `episode`, `show`) so the first right-click frame can filter instantaneously with zero latency.
  2. When a user opens a context menu on concrete URIs, `src/ui/extensions.rs` dispatches `EvaluateContextMenu { uris, context_uri }` asynchronously to `spotifast-ext-host`, running exact JS `shouldAdd(uris, undefined, contextUri)` and updating `ContextMenuEvalCache` cleanly via `Waker`.
- **Generic Virtual-DOM `PopupModal` Projection**:
  - When an extension passes an HTML/DOM fragment (`document.createElement(...)`) into `Spicetify.PopupModal.display({ title, content })`, `bootstrap.js` walks the virtual element tree and serializes standard semantic controls (`Heading`, `Paragraph`, `Button`, `Checkbox`, `TextInput`, `Slider`, `Select`) with stable `node_id`s.
  - `src/ui/extensions.rs` renders these as native `egui` widgets and dispatches user interactions back via `TriggerModalWidget { ext_id, node_id, kind, payload_json }`.
- **Diagnostic DOM Telemetry**:
  - Calls to `document.querySelector` / `querySelectorAll` targeting Spotify Desktop Chromium CSS selectors (e.g., `.main-nowPlayingBar-volumeBar`) and `<style>` injections are recorded transparently in `ExtensionDescriptor.missing_dom_selectors` and `diagnostics` so users and developers can inspect why a Tier C DOM extension degrades in `Dialog::Extensions`.

---

## 5. Native `egui` Integration Points (`src/ui/extensions.rs`)

All UI surfaces gracefully early-return when no extension registers widgets in that slot, guaranteeing **zero layout or pixel drift** when 0 extensions are enabled:

- **Topbar (`src/ui/topbar.rs`)**: `Spicetify.Topbar.Button` icon buttons + Account Menu (`Extensions` manager launcher + `Spicetify.Menu.Item` / `SubMenu`).
- **Player Bar (`src/ui/player_bar.rs`)**: `Spicetify.Playbar.Button` / `Widget` icon controls.
- **Context Menus (`src/ui/widgets.rs`)**: `Spicetify.ContextMenu.Item` / `SubMenu` appended after a separator on track, episode, album, artist, playlist, and show menus.
- **Keyboard Shortcuts (`src/ui/keys.rs`)**: `Spicetify.Mousetrap` & `Spicetify.Keyboard` bindings active only when `!editing_text && app.dialog.is_none()`.
- **Dialogs (`src/ui/dialogs.rs`, `src/ui/mod.rs`)**: Native `Dialog::Extensions` manager (enable/disable toggles persisted in `<dirs.config>/extensions.json`, Open Folder, Reload All, per-extension heap KiB & diagnostics) + `Spicetify.PopupModal` overlay.
