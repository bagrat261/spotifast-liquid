//! Sandboxed JavaScript extension host for native Spicetify compatibility (Phase 0.1).
//!
//! Each enabled extension runs in its own isolated QuickJS-NG (`rquickjs`) `Runtime`
//! and `Context` on a single dedicated background OS thread (`spotifast-ext-host`),
//! enforcing hard heap, stack, synchronous execution-time, timer, storage, and
//! network/credential boundaries.
//!
//! The `egui` UI thread never executes JavaScript or waits on extension locks:
//! `ExtensionManager` publishes immutable `Arc<ExtensionUiSnapshot>` updates and
//! communicates asynchronously via bounded/unbounded channels plus Spotifast's
//! `Waker`.

pub mod cosmos;
pub mod host;
pub mod marketplace;
pub mod security;
pub mod storage;

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use std::sync::mpsc::{Receiver, Sender};
use serde::{Deserialize, Serialize};

use crate::extensions::cosmos::CosmosTransport;
use crate::extensions::security::{ExtensionMetadata, NetworkPolicy, ResourceLimits};

/// Configuration for booting the extension host.
#[derive(Clone)]
pub struct ExtensionConfig {
    /// Directory containing user `.js` extensions (Spotifast's own config subdir or CLI override).
    pub extensions_dir: PathBuf,
    /// Path to `<dirs.config>/extensions.json` storing disabled IDs, safe mode, and permissions.
    pub registry_config_path: PathBuf,
    /// Path to `<dirs.state>/extensions_storage.json` backing `Spicetify.LocalStorage`.
    pub storage_path: PathBuf,
    /// Locale code exposed via `Spicetify.Locale.getLocale()`.
    pub locale: String,
    /// Per-extension CPU/memory/timer/storage limits.
    pub limits: ResourceLimits,
    /// Network & SSRF policy (defaults to `DenyByDefault`).
    pub network_policy: NetworkPolicy,
    /// CLI/env override forcing Safe Mode (no extension JS executed on startup).
    pub safe_mode_override: bool,
    /// Optional custom `CosmosAsync` transport (production `LiveCosmosTransport` if `None`).
    pub cosmos_transport: Option<Arc<dyn CosmosTransport>>,
}

impl std::fmt::Debug for ExtensionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtensionConfig")
            .field("extensions_dir", &self.extensions_dir)
            .field("registry_config_path", &self.registry_config_path)
            .field("storage_path", &self.storage_path)
            .field("locale", &self.locale)
            .field("safe_mode_override", &self.safe_mode_override)
            .field("has_custom_cosmos_transport", &self.cosmos_transport.is_some())
            .finish()
    }
}

impl ExtensionConfig {
    pub fn from_app_dirs(dirs: &crate::paths::AppDirs, override_dir: Option<PathBuf>, locale: &str) -> Self {
        let extensions_dir = override_dir.unwrap_or_else(|| dirs.config.join("extensions"));
        let storage_path = std::env::var_os("SPOTIFAST_EXT_STORAGE_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| dirs.state.join("extensions_storage.json"));
        Self {
            extensions_dir,
            registry_config_path: dirs.config.join("extensions.json"),
            storage_path,
            locale: locale.to_string(),
            limits: ResourceLimits::default(),
            network_policy: NetworkPolicy::DenyByDefault,
            safe_mode_override: false,
            cosmos_transport: None,
        }
    }
}

/// Normalized artist reference passed into `Spicetify.Player.data`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistSnapshot {
    pub name: String,
    pub uri: String,
}

/// Normalized track/episode snapshot passed into `Spicetify.Player.data` (both `.item` and `.track`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackSnapshot {
    pub kind: String,
    pub uri: String,
    pub uid: String,
    pub name: String,
    pub duration_ms: u32,
    pub album_name: String,
    pub album_uri: String,
    pub artists: Vec<ArtistSnapshot>,
    pub image_url: String,
    pub is_explicit: bool,
    pub is_local: bool,
    pub is_liked: bool,
    pub is_video: bool,
}

/// Complete playback snapshot synced from `App` to all loaded extensions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub track: Option<TrackSnapshot>,
    pub context_uri: String,
    pub is_paused: bool,
    pub position_ms: u32,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    /// 0 = Off, 1 = Context, 2 = Track
    pub repeat: u8,
    pub next_tracks: Vec<TrackSnapshot>,
    #[serde(default)]
    pub prev_tracks: Vec<TrackSnapshot>,
    #[serde(default)]
    pub liked_uris: Vec<String>,
    #[serde(default)]
    pub current_page_path: String,
    #[serde(default)]
    pub theme_colors: BTreeMap<String, String>,
}

/// UI button registered via `Spicetify.Topbar.Button`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTopbarButton {
    pub ext_id: String,
    pub id: u64,
    pub label: String,
    pub icon: String,
    pub disabled: bool,
    pub is_right: bool,
    pub hidden: bool,
}

/// UI button or widget registered via `Spicetify.Playbar.Button` / `Widget`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPlaybarButton {
    pub ext_id: String,
    pub id: u64,
    pub label: String,
    pub icon: String,
    pub disabled: bool,
    pub active: bool,
    pub is_widget: bool,
}

/// Account menu entry registered via `Spicetify.Menu.Item`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiMenuItem {
    pub ext_id: String,
    pub id: u64,
    pub name: String,
    pub is_enabled: bool,
    pub icon: String,
}

/// Account menu submenu registered via `Spicetify.Menu.SubMenu`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiMenuSubMenu {
    pub ext_id: String,
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub items: Vec<UiMenuItem>,
}

/// Right-click context menu entry registered via `Spicetify.ContextMenu.Item`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiContextMenuItem {
    pub ext_id: String,
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub disabled: bool,
    /// Canonical URI types (`track`, `album`, `artist`, `playlist`, `episode`, `show`)
    /// probed at registration time for fast O(1) initial filtering.
    pub uri_types: Vec<String>,
}

/// Right-click context menu submenu registered via `Spicetify.ContextMenu.SubMenu`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiContextMenuSubMenu {
    pub ext_id: String,
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub disabled: bool,
    pub uri_types: Vec<String>,
    pub items: Vec<UiContextMenuItem>,
}

/// Select option inside a virtual DOM `<select>` modal widget.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualSelectOption {
    pub value: String,
    pub label: String,
}

/// Generic native `egui` form control translated from a virtual DOM tree passed
/// to `Spicetify.PopupModal.display({ title, content })`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VirtualFormWidget {
    Heading {
        node_id: u64,
        text: String,
    },
    Paragraph {
        node_id: u64,
        text: String,
    },
    Button {
        node_id: u64,
        label: String,
        #[serde(default)]
        disabled: bool,
    },
    Checkbox {
        node_id: u64,
        label: String,
        #[serde(default)]
        checked: bool,
        #[serde(default)]
        disabled: bool,
    },
    TextInput {
        node_id: u64,
        #[serde(default)]
        label: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        multiline: bool,
    },
    Slider {
        node_id: u64,
        #[serde(default)]
        label: String,
        #[serde(default)]
        value: f64,
        #[serde(default)]
        min: f64,
        #[serde(default = "default_slider_max")]
        max: f64,
        #[serde(default = "default_slider_step")]
        step: f64,
    },
    Select {
        node_id: u64,
        #[serde(default)]
        label: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        options: Vec<VirtualSelectOption>,
    },
    Table {
        node_id: u64,
        #[serde(default)]
        rows: Vec<Vec<String>>,
    },
}

/// Declarative setting field registered via `Spicetify.SettingsSection` (`spcr-settings`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiSettingFieldKind {
    Button {
        button_text: String,
    },
    Toggle {
        value: bool,
    },
    Input {
        value: String,
        #[serde(default)]
        placeholder: String,
    },
    Dropdown {
        value: String,
        options: Vec<String>,
    },
}

/// One field inside an extension's `Spicetify.SettingsSection`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSettingField {
    pub id: String,
    pub description: String,
    #[serde(flatten)]
    pub kind: UiSettingFieldKind,
}

/// Declarative settings panel registered by an extension via `Spicetify.SettingsSection`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSettingsSection {
    pub ext_id: String,
    pub settings_id: String,
    pub name: String,
    pub fields: Vec<UiSettingField>,
}

fn default_slider_max() -> f64 {
    100.0
}
fn default_slider_step() -> f64 {
    1.0
}

/// Active modal displayed by an extension via `Spicetify.PopupModal.display`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiModalState {
    pub ext_id: String,
    pub title: String,
    pub body_text: String,
    pub is_large: bool,
    pub widgets: Vec<VirtualFormWidget>,
}

/// Live status and telemetry for one discovered extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionStatus {
    Running,
    Disabled,
    SuspendedIncompatible(String),
    Faulted(String),
    Quarantined(String),
}

/// Preview metadata staged for explicit user approval before installing a local `.js` extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingExtensionInstall {
    pub source_path: PathBuf,
    pub file_name: String,
    pub size_bytes: usize,
    pub sha256: String,
    pub metadata: ExtensionMetadata,
    pub detected_apis: Vec<String>,
    pub detected_external_hosts: Vec<String>,
    pub uses_react_dom: bool,
}

/// Inspects raw UTF-8 extension JS bytes in memory before presenting an explicit user approval card.
pub fn inspect_extension_bytes(
    raw_name: &str,
    bytes: &[u8],
    source_path: PathBuf,
) -> Result<PendingExtensionInstall, String> {
    use sha2::{Digest, Sha256};

    let file_name = security::sanitize_extension_id(raw_name);
    if !file_name.ends_with(".js") || file_name.len() < 4 {
        return Err("Extension filename must end with .js".into());
    }
    const MAX_INSTALL_BYTES: usize = 2 * 1024 * 1024;
    if bytes.is_empty() || bytes.len() > MAX_INSTALL_BYTES {
        return Err(format!(
            "Extension file size ({} bytes) must be between 1 byte and {} MiB.",
            bytes.len(),
            MAX_INSTALL_BYTES / (1024 * 1024)
        ));
    }
    let source = String::from_utf8(bytes.to_vec())
        .map_err(|_| "Extension file must be valid UTF-8 JavaScript.".to_string())?;
    let digest = Sha256::digest(bytes);
    let sha256 = digest.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let metadata = security::parse_extension_metadata(&source_path, &source);

    let mut detected_apis = Vec::new();
    for api in [
        "Spicetify.Player",
        "Spicetify.Queue",
        "Spicetify.Menu",
        "Spicetify.ContextMenu",
        "Spicetify.Topbar",
        "Spicetify.Playbar",
        "Spicetify.PopupModal",
        "Spicetify.SettingsSection",
        "Spicetify.CosmosAsync",
        "Spicetify.GraphQL",
        "Spicetify.Platform",
        "Spicetify.Mousetrap",
        "Spicetify.Keyboard",
        "Spicetify.LocalStorage",
        "Spicetify.React",
        "Spicetify.ReactDOM",
    ] {
        if source.contains(api) {
            detected_apis.push(api.to_string());
        }
    }

    let mut host_set = std::collections::BTreeSet::new();
    for segment in source.split("https://").skip(1) {
        let host: String = segment
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
            .collect();
        let lower = host.to_ascii_lowercase();
        if lower.contains('.') && !lower.ends_with(".spotify.com") && lower != "spotify.com" {
            host_set.insert(lower);
        }
    }
    let uses_react_dom = source.contains("Spicetify.ReactDOM")
        || source.contains("Spicetify.React.createElement")
        || source.contains("ReactDOM.render");

    Ok(PendingExtensionInstall {
        source_path,
        file_name,
        size_bytes: bytes.len(),
        sha256,
        metadata,
        detected_apis,
        detected_external_hosts: host_set.into_iter().take(12).collect(),
        uses_react_dom,
    })
}

/// Inspects a local `.js` file on disk before presenting the explicit user approval card.
pub fn inspect_local_extension_file(path: &std::path::Path) -> Result<PendingExtensionInstall, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    if ext.as_deref() != Some("js") {
        return Err("Only .js extension files can be installed.".into());
    }
    let raw_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid extension filename.".to_string())?;
    let meta_fs = std::fs::metadata(path).map_err(|e| format!("Failed to read file metadata: {e}"))?;
    const MAX_INSTALL_BYTES: u64 = 2 * 1024 * 1024;
    if meta_fs.len() == 0 || meta_fs.len() > MAX_INSTALL_BYTES {
        return Err(format!(
            "Extension file size ({} bytes) must be between 1 byte and {} MiB.",
            meta_fs.len(),
            MAX_INSTALL_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Failed to read extension file: {e}"))?;
    inspect_extension_bytes(raw_name, &bytes, path.to_path_buf())
}

/// Per-extension diagnostic & resource summary rendered in the Extensions Manager UI.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionDescriptor {
    pub id: String,
    pub path: PathBuf,
    pub metadata: ExtensionMetadata,
    pub enabled: bool,
    pub status: ExtensionStatus,
    pub memory_bytes: usize,
    pub total_cpu_time_us: u64,
    pub cpu_percent_recent: f32,
    pub timer_fires: u64,
    pub active_timers: usize,
    pub backed_off_timers: usize,
    pub redundant_dom_poll_streak: u32,
    pub in_flight_requests: usize,
    pub fault_count: u32,
    pub topbar_count: usize,
    pub playbar_count: usize,
    pub menu_count: usize,
    pub context_menu_count: usize,
    pub shortcut_count: usize,
    pub granted_permissions: Vec<String>,
    pub requested_permissions: Vec<String>,
    pub missing_apis: Vec<String>,
    pub missing_dom_selectors: Vec<String>,
    pub diagnostics: Vec<String>,
    pub console_tail: Vec<String>,
}

/// Cached exact evaluation of `shouldAdd(uris, undefined, contextUri)` for a right-click target.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextMenuEvalCache {
    pub uris: Vec<String>,
    pub context_uri: Option<String>,
    /// Visible `(ext_id, item_id)` pairs returned by exact JS `shouldAdd` execution.
    pub visible: HashSet<(String, u64)>,
}

/// Immutable UI snapshot published lock-free from `spotifast-ext-host` to `App`.
#[derive(Clone, Debug, Default)]
pub struct ExtensionUiSnapshot {
    pub revision: u64,
    pub extensions_dir: PathBuf,
    pub global_enabled: bool,
    pub safe_mode: bool,
    pub safe_mode_reason: Option<String>,
    pub auto_suspend_incompatible: bool,
    pub hot_reload: bool,
    pub extensions: Vec<ExtensionDescriptor>,
    pub topbar_buttons: Vec<UiTopbarButton>,
    pub playbar_buttons: Vec<UiPlaybarButton>,
    pub menu_items: Vec<UiMenuItem>,
    pub menu_submenus: Vec<UiMenuSubMenu>,
    pub context_items: Vec<UiContextMenuItem>,
    pub context_submenus: Vec<UiContextMenuSubMenu>,
    pub settings_sections: Vec<UiSettingsSection>,
    pub shortcuts: BTreeMap<String, Vec<String>>,
    pub playbar_status_text: Option<String>,
    pub queue_header_badge: Option<String>,
    pub active_modal: Option<UiModalState>,
    pub context_eval: Option<ContextMenuEvalCache>,
}

impl ExtensionUiSnapshot {
    pub fn total_memory_bytes(&self) -> usize {
        self.extensions.iter().map(|e| e.memory_bytes).sum()
    }

    pub fn enabled_count(&self) -> usize {
        self.extensions.iter().filter(|e| e.enabled).count()
    }

    /// Returns whether a context menu item should be shown for `uris` and `context_uri`.
    /// Uses exact JS `shouldAdd` result once evaluated for this target, falling back
    /// to registration-time URI-type probing on the very first frame.
    pub fn is_context_item_visible(
        &self,
        ext_id: &str,
        item_id: u64,
        uri_types: &[String],
        uris: &[String],
        context_uri: Option<&str>,
    ) -> bool {
        if let Some(cache) = &self.context_eval
            && cache.uris == uris
            && cache.context_uri.as_deref() == context_uri
        {
            return cache.visible.contains(&(ext_id.to_string(), item_id));
        }
        if uri_types.is_empty() {
            return false;
        }
        uris.first()
            .and_then(|u| crate::util::uri_kind(u))
            .is_some_and(|kind| uri_types.iter().any(|allowed| allowed == kind))
    }
}

/// Commands dispatched from `App` (`egui` / UI actions) to `spotifast-ext-host`.
#[derive(Clone, Debug)]
pub enum ExtensionCommand {
    SyncPlayerState(PlayerSnapshot),
    TriggerTopbar {
        ext_id: String,
        id: u64,
    },
    TriggerPlaybar {
        ext_id: String,
        id: u64,
    },
    TriggerMenu {
        ext_id: String,
        id: u64,
    },
    EvaluateContextMenu {
        uris: Vec<String>,
        context_uri: Option<String>,
    },
    TriggerContextMenu {
        ext_id: String,
        id: u64,
        uris: Vec<String>,
        context_uri: Option<String>,
    },
    TriggerShortcut(String),
    TriggerModalWidget {
        ext_id: String,
        node_id: u64,
        kind: String,
        payload_json: String,
    },
    CloseModal,
    SemanticDomClick(String),
    UpdateSettingField {
        ext_id: String,
        settings_id: String,
        field_id: String,
        value_json: String,
    },
    SetExtensionEnabled {
        ext_id: String,
        enabled: bool,
    },
    SetPermission {
        ext_id: String,
        permission: String,
        granted: bool,
    },
    SetGlobalEnabled(bool),
    SetSafeMode(bool),
    SetAutoSuspend(bool),
    SetHotReload(bool),
    ResetExtension(String),
    InstallLocalFile {
        source_path: PathBuf,
    },
    CompleteAsyncRequest {
        ext_id: String,
        req_id: u64,
        ok: bool,
        payload_json: String,
    },
    ReloadAll,
    /// Loads an inline script in tests/diagnostics.
    LoadInline {
        ext_id: String,
        source: String,
    },
    /// Synchronizes a barrier so tests can deterministically await command processing.
    Flush(Sender<()>),
    Shutdown,
}

/// Playback & desktop actions requested by extensions for `App` to apply safely.
#[derive(Clone, Debug, PartialEq)]
pub enum ExtensionHostEvent {
    Play,
    Pause,
    Next,
    Previous,
    Seek(u32),
    SetVolume(f32),
    SetMute(bool),
    SetShuffle(bool),
    SetRepeat(u8),
    SetHeart { saved: bool, uri: String },
    PlayUri(String),
    AddToQueue(Vec<String>),
    PlayNext(Vec<String>),
    ClearQueue,
    RemoveFromQueue(Vec<String>),
    CopyToClipboard(String),
    Navigate(String),
    NavigateHistory(i8),
    ShowNotification {
        ext_id: String,
        message: String,
        is_error: bool,
        timeout_ms: u64,
    },
}

/// UI actions emitted by `src/ui/` views and applied inside `src/app.rs`.
#[derive(Clone, Debug)]
pub enum ExtensionUiAction {
    TriggerTopbar {
        ext_id: String,
        id: u64,
    },
    TriggerPlaybar {
        ext_id: String,
        id: u64,
    },
    TriggerMenu {
        ext_id: String,
        id: u64,
    },
    EvaluateContextMenu {
        uris: Vec<String>,
        context_uri: Option<String>,
    },
    TriggerContextMenu {
        ext_id: String,
        id: u64,
        uris: Vec<String>,
        context_uri: Option<String>,
    },
    TriggerShortcut(String),
    TriggerModalWidget {
        ext_id: String,
        node_id: u64,
        kind: String,
        payload_json: String,
    },
    CloseModal,
    UpdateSettingField {
        ext_id: String,
        settings_id: String,
        field_id: String,
        value_json: String,
    },
    SetEnabled {
        ext_id: String,
        enabled: bool,
    },
    SetPermission {
        ext_id: String,
        permission: String,
        granted: bool,
    },
    SetGlobalEnabled(bool),
    SetSafeMode(bool),
    SetAutoSuspend(bool),
    SetHotReload(bool),
    ResetExtension(String),
    PickLocalExtension,
    ApprovePendingInstall,
    CancelPendingInstall,
    ReloadAll,
    OpenExtensionsFolder,
}

/// Handle owned by `App` for communicating with the background `spotifast-ext-host` thread.
pub struct ExtensionManager {
    cmd_tx: Sender<ExtensionCommand>,
    event_rx: Receiver<ExtensionHostEvent>,
    snapshot: Arc<RwLock<Arc<ExtensionUiSnapshot>>>,
    extensions_dir: PathBuf,
    worker: Option<JoinHandle<()>>,
}

impl ExtensionManager {
    /// Starts the dedicated `spotifast-ext-host` thread and loads discovered `.js` extensions.
    pub fn start(config: ExtensionConfig, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let initial = Arc::new(ExtensionUiSnapshot {
            extensions_dir: config.extensions_dir.clone(),
            ..Default::default()
        });
        let snapshot = Arc::new(RwLock::new(initial));
        let extensions_dir = config.extensions_dir.clone();

        let snap_clone = Arc::clone(&snapshot);
        let worker_cmd_tx = cmd_tx.clone();
        let worker = std::thread::Builder::new()
            .name("spotifast-ext-host".into())
            .spawn(move || {
                host::run_host_loop(config, worker_cmd_tx, cmd_rx, event_tx, snap_clone, wake);
            })
            .ok();

        Self {
            cmd_tx,
            event_rx,
            snapshot,
            extensions_dir,
            worker,
        }
    }

    /// Cheap, non-blocking snapshot borrow for `src/ui/` drawing.
    pub fn snapshot(&self) -> Arc<ExtensionUiSnapshot> {
        self.snapshot
            .read()
            .map(|g| Arc::clone(&g))
            .unwrap_or_default()
    }

    pub fn extensions_dir(&self) -> &PathBuf {
        &self.extensions_dir
    }

    /// Sends an asynchronous command to `spotifast-ext-host` without blocking the UI thread.
    pub fn send(&self, cmd: ExtensionCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// Drains all pending host events (player controls, notifications, clipboard copies).
    pub fn drain_events(&self) -> Vec<ExtensionHostEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Blocks until all previously queued commands have been processed (for tests).
    pub fn flush(&self, timeout: Duration) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.cmd_tx.send(ExtensionCommand::Flush(tx)).is_err() {
            return false;
        }
        rx.recv_timeout(timeout).is_ok()
    }
}

impl Drop for ExtensionManager {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(ExtensionCommand::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
