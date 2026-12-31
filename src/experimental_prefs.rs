//! Persistent configuration for Phase 0.3 experimental features:
//! - Advanced Native Lyrics (karaoke, spring scroll, CJK romanization/furigana, FPS cap, low-power)
//! - Native Liquid Glass Theme & generic Spicetify `color.ini` / CSS-variable import
//!
//! Stored separately in `<spotifast_config_dir>/experimental_ui.json` so upstream
//! `src/settings.rs` remains completely untouched and merge-clean.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::theme::Palette;

/// Supported refresh-rate caps for animated lyrics and Liquid Glass shader backgrounds.
pub const ALLOWED_FPS_CAPS: &[u32] = &[30, 60, 120, 144, 240];

/// Where playback controls are shown in the `Liquid Stage` karaoke theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageControlsPlacement {
    /// Floating bottom capsule in fullscreen (and standard player bar in windowed mode);
    /// keeps the album cover clean without duplicate buttons.
    #[default]
    Bottom,
    /// Compact playback controls card directly under the album cover (hides the
    /// floating bottom capsule so controls are never duplicated).
    UnderCover,
}

/// Settings for the optional native Apple Music-inspired advanced lyrics renderer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdvancedLyricsPrefs {
    /// When `false`, Spotifast draws its original unmodified classic lyrics UI.
    pub enabled: bool,
    /// Centered edge-to-edge karaoke view without the large side cover column.
    pub cinema_mode: bool,
    /// Show translucent floating transport controls inside fullscreen/cinema lyrics.
    pub show_media_controls: bool,
    /// Where playback controls are placed in `Liquid Stage` (`Bottom` vs `UnderCover`).
    pub stage_controls: StageControlsPlacement,
    /// Display romanized text (Japanese romaji, Korean RR, Chinese Pinyin, Cyrillic) when available.
    pub show_romanization: bool,
    /// Display Japanese furigana readings above Kanji when available.
    pub show_furigana: bool,
    /// Render GPU-accelerated fluid animated album-art shader background behind lyrics.
    pub animated_background: bool,
    /// Opacity multiplier for inactive lyric lines (`0.15..=0.75`).
    pub inactive_opacity: f32,
    /// Optical soft-focus halo / depth-attenuation strength on inactive lines (`0.0..=1.0`).
    pub inactive_soft_blur: f32,
    /// Typography scale factor (`0.75..=1.50`).
    pub font_scale: f32,
    /// Vertical line spacing multiplier (`0.75..=1.60`).
    pub line_spacing: f32,
    /// Maximum animation frame rate (`30`, `60`, `120`, `144`, or `240`).
    pub fps_cap: u32,
    /// Low-power mode: caps motion to 30 FPS and simplifies background shading.
    pub low_power: bool,
    /// Expanded width mode for the right-side lyrics panel.
    pub sidebar_expanded: bool,
    /// OLED-friendly true-black dark appearance for karaoke backdrops.
    pub oled_mode: bool,
    /// Global synchronization offset applied to every track in addition to per-track offset (`-5000..=5000 ms`).
    pub global_offset_ms: i32,
    /// Unified automatic lyrics provider ordering, tolerances, and local folder settings.
    pub providers: crate::lyrics_engine::LyricsProviderConfig,
}

impl Default for AdvancedLyricsPrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            cinema_mode: false,
            show_media_controls: true,
            stage_controls: StageControlsPlacement::Bottom,
            show_romanization: true,
            show_furigana: true,
            animated_background: true,
            inactive_opacity: 0.34,
            inactive_soft_blur: 0.55,
            font_scale: 1.0,
            line_spacing: 1.0,
            fps_cap: 60,
            low_power: false,
            sidebar_expanded: false,
            oled_mode: false,
            global_offset_ms: 0,
            providers: crate::lyrics_engine::LyricsProviderConfig::default(),
        }
    }
}

impl AdvancedLyricsPrefs {
    pub fn sanitize(&mut self) {
        self.inactive_opacity = self.inactive_opacity.clamp(0.15, 0.75);
        self.inactive_soft_blur = self.inactive_soft_blur.clamp(0.0, 1.0);
        self.font_scale = self.font_scale.clamp(0.75, 1.50);
        self.line_spacing = self.line_spacing.clamp(0.75, 1.60);
        self.global_offset_ms = self.global_offset_ms.clamp(-5_000, 5_000);
        self.providers.sanitize();
        if !ALLOWED_FPS_CAPS.contains(&self.fps_cap) {
            self.fps_cap = 60;
        }
    }

    pub fn effective_fps(&self) -> u32 {
        if self.low_power {
            30
        } else {
            self.fps_cap.clamp(30, 240)
        }
    }
}

/// Dark/Light/OLED surface mode for the experimental native Liquid Glass theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiquidGlassVariant {
    #[default]
    FollowPalette,
    Dark,
    Stage,
    Oled,
    Light,
}

/// Scope of the alternate Stage lighting and word motion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageStyle {
    #[default]
    Classic,
    Flow,
    FullscreenFlow,
}

/// Settings for the experimental native Liquid Glass theme & Spicetify theme importer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiquidGlassPrefs {
    /// Master toggle for the experimental native Liquid Glass chrome & GPU backdrop.
    pub enabled: bool,
    /// Dark/light glass tone or follow Spotifast's active palette.
    pub variant: LiquidGlassVariant,
    pub stage_style: StageStyle,
    /// Translucent glass fill opacity (`0.35..=0.92`; lower = more transparent).
    pub transparency: f32,
    /// Corner radius in logical points (`4.0..=28.0`) for glass panels & floating playbar.
    pub corner_radius: f32,
    /// Float the bottom playback bar inside a rounded glass capsule.
    pub floating_player_bar: bool,
    /// Animate the GPU fluid album-art glass backdrop when playing & visible.
    pub animated_background: bool,
    /// Extract dynamic colors from the currently playing track's album artwork.
    pub dynamic_album_colors: bool,
    /// Synchronize the entire interface (sidebar, topbar, center view, side panels,
    /// player bar) with the playing track's cover color.
    #[serde(default = "default_true")]
    pub sync_ui_colors_with_track: bool,
    /// Paint Fresnel-inspired edge refraction and top-left specular rim highlights.
    pub refraction_highlights: bool,
    /// Background softening / frosted depth factor (`0.0..=1.0`).
    pub blur_strength: f32,
    /// Optional imported Spicetify `color.ini` / CSS variable theme name.
    pub imported_theme_name: Option<String>,
    /// Optional palette derived from an imported Spicetify `color.ini` / CSS variable file.
    pub imported_palette: Option<Palette>,
    /// Transparent diagnostic summary of unsupported CSS selectors/rules skipped on import.
    pub imported_diagnostics: Vec<String>,
}

fn default_true() -> bool {
    true
}

impl Default for LiquidGlassPrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            variant: LiquidGlassVariant::FollowPalette,
            stage_style: StageStyle::Classic,
            transparency: 0.56,
            corner_radius: 16.0,
            floating_player_bar: true,
            animated_background: true,
            dynamic_album_colors: true,
            sync_ui_colors_with_track: true,
            refraction_highlights: true,
            blur_strength: 0.65,
            imported_theme_name: None,
            imported_palette: None,
            imported_diagnostics: Vec::new(),
        }
    }
}

impl LiquidGlassPrefs {
    pub fn sanitize(&mut self) {
        self.transparency = self.transparency.clamp(0.35, 0.92);
        self.corner_radius = self.corner_radius.clamp(4.0, 28.0);
        self.blur_strength = self.blur_strength.clamp(0.0, 1.0);
    }

    pub fn is_dark(&self, base_dark: bool) -> bool {
        match self.variant {
            LiquidGlassVariant::FollowPalette => base_dark,
            LiquidGlassVariant::Dark | LiquidGlassVariant::Oled | LiquidGlassVariant::Stage => true,
            LiquidGlassVariant::Light => false,
        }
    }

    pub fn is_oled(&self) -> bool {
        self.variant == LiquidGlassVariant::Oled
    }
}

/// Settings for native Discord Rich Presence (Local IPC, zero extra crates).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordRpcPrefs {
    /// Enable Discord Rich Presence updates over local IPC.
    pub enabled: bool,
    /// Optional custom Discord Application ID (empty uses the built-in Spotifast Liquid ID).
    pub custom_app_id: String,
    /// Show track details while paused (timestamps omitted so the progress bar freezes).
    pub show_when_paused: bool,
    /// Include the "Open in Spotify" button when a track or episode URI is available.
    pub show_spotify_button: bool,
}

impl Default for DiscordRpcPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            custom_app_id: String::new(),
            show_when_paused: true,
            show_spotify_button: true,
        }
    }
}

#[test]
fn discord_id_handles_multibyte_input_at_limit() {
    let mut prefs = DiscordRpcPrefs {
        custom_app_id: format!("{}\u{0416}", "1".repeat(31)),
        ..Default::default()
    };
    prefs.sanitize();
    assert_eq!(prefs.custom_app_id, "1".repeat(31));
}

impl DiscordRpcPrefs {
    pub fn sanitize(&mut self) {
        self.custom_app_id = self.custom_app_id.trim().to_owned();
        if self.custom_app_id.len() > 32 {
            let end = self.custom_app_id.floor_char_boundary(32);
            self.custom_app_id.truncate(end);
        }
    }
}

/// Settings for anonymous Sentry crash/stability telemetry (zero new crates).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetryPrefs {
    /// Send anonymous crash reports and stability telemetry (enabled by default for beta).
    pub enabled: bool,
    /// Randomly generated anonymous installation UUID v4 stored locally.
    pub install_id: String,
}

impl Default for TelemetryPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            install_id: String::new(),
        }
    }
}

impl TelemetryPrefs {
    pub fn sanitize(&mut self) {
        self.install_id = self.install_id.trim().to_owned();
        if !self.install_id.is_empty() && !crate::telemetry::is_valid_install_id(&self.install_id) {
            self.install_id.clear();
        }
    }

    /// Ensures a random anonymous UUID v4 `install_id` is populated.
    /// Returns `true` if a new ID was generated so the caller can persist it.
    pub fn ensure_install_id(&mut self) -> bool {
        if crate::telemetry::is_valid_install_id(&self.install_id) {
            return false;
        }
        self.install_id = crate::telemetry::generate_uuid_v4();
        true
    }
}

/// Root persisted experimental UI configuration file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExperimentalUiPrefs {
    pub lyrics: AdvancedLyricsPrefs,
    pub liquid_glass: LiquidGlassPrefs,
    pub discord_rpc: DiscordRpcPrefs,
    pub telemetry: TelemetryPrefs,
    #[cfg(windows)]
    #[serde(default, deserialize_with = "crate::global_hotkeys::read_bindings")]
    pub global_hotkeys: [Option<crate::global_hotkeys::Binding>; 2],
    /// User-saved custom color schemes from the Native Theme Manager.
    pub saved_themes: Vec<crate::theme_import::SavedThemeScheme>,
    /// Optional override for Spotifast's borderless custom title bar (`None` defaults
    /// to `true` on Windows and falls back to `settings.custom_titlebar` elsewhere).
    #[serde(default)]
    pub custom_titlebar: Option<bool>,
}

impl ExperimentalUiPrefs {
    /// Older presets always keep the right-hand lyrics panel.
    pub fn stage_active(&self) -> bool {
        self.lyrics.enabled
            && self.liquid_glass.enabled
            && self.liquid_glass.variant == LiquidGlassVariant::Stage
    }

    pub fn stage_flow(&self, fullscreen: bool) -> bool {
        self.stage_active()
            && match self.liquid_glass.stage_style {
                StageStyle::Classic => false,
                StageStyle::Flow => true,
                StageStyle::FullscreenFlow => fullscreen,
            }
    }

    pub fn file_path(config_dir: &Path) -> PathBuf {
        config_dir.join("experimental_ui.json")
    }

    pub fn effective_custom_titlebar(&self, settings_custom_titlebar: bool) -> bool {
        self.effective_custom_titlebar_for_os(settings_custom_titlebar, cfg!(target_os = "windows"))
    }

    pub fn effective_custom_titlebar_for_os(
        &self,
        settings_custom_titlebar: bool,
        is_windows: bool,
    ) -> bool {
        match self.custom_titlebar {
            Some(v) => v,
            None if is_windows => true,
            None => settings_custom_titlebar,
        }
    }

    pub fn load(config_dir: &Path) -> Self {
        let path = Self::file_path(config_dir);
        let mut prefs: Self = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        prefs.lyrics.sanitize();
        prefs.liquid_glass.sanitize();
        prefs.discord_rpc.sanitize();
        prefs.telemetry.sanitize();
        prefs
    }

    pub fn encode(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }

    pub fn save_atomic(&self, config_dir: &Path) -> Result<(), String> {
        let path = Self::file_path(config_dir);
        let body = self.encode()?;
        fastframe_file::write(&path, body).map_err(|e| e.to_string())
    }
}

enum LyricsOverrideOp {
    SetOffset {
        uri: String,
        offset_ms: i32,
    },
    SetPreferredProvider {
        uri: String,
        provider: Option<crate::lyrics_engine::LyricsProviderKind>,
    },
    SaveEditor {
        uri: String,
        offset_ms: i32,
        imported: crate::lyrics_engine::SyncedLyrics,
    },
    ImportFile {
        uri: String,
        path: PathBuf,
        reply_tx: std::sync::mpsc::Sender<(
            String,
            Result<crate::lyrics_engine::SyncedLyrics, String>,
        )>,
        on_done: Option<Box<dyn FnOnce() + Send>>,
    },
}

struct QueuedLyricsOverrideOp {
    seq: u64,
    op: LyricsOverrideOp,
}

struct LyricsOverrideQueue {
    ops: VecDeque<QueuedLyricsOverrideOp>,
    enqueued_seq: u64,
    completed_seq: u64,
    worker_started: bool,
    in_flight: bool,
    closed: bool,
}

struct LyricsOverrideWriterInner {
    overrides_dir: PathBuf,
    state: Mutex<LyricsOverrideQueue>,
    cvar: Condvar,
}

impl LyricsOverrideWriterInner {
    fn enqueue(self: &Arc<Self>, op: LyricsOverrideOp) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed {
            return;
        }
        let seq = guard.enqueued_seq.wrapping_add(1).max(1);
        guard.enqueued_seq = seq;
        if let LyricsOverrideOp::SetOffset {
            ref uri,
            offset_ms,
        } = op
            && let Some(QueuedLyricsOverrideOp {
                seq: prev_seq,
                op:
                    LyricsOverrideOp::SetOffset {
                        uri: prev_uri,
                        offset_ms: prev_offset,
                    },
            }) = guard.ops.back_mut()
            && prev_uri == uri
        {
            *prev_offset = offset_ms;
            *prev_seq = seq;
            self.cvar.notify_one();
            return;
        }
        if let LyricsOverrideOp::SetPreferredProvider { ref uri, provider } = op
            && let Some(QueuedLyricsOverrideOp {
                seq: prev_seq,
                op:
                    LyricsOverrideOp::SetPreferredProvider {
                        uri: prev_uri,
                        provider: prev_provider,
                    },
            }) = guard.ops.back_mut()
            && prev_uri == uri
        {
            *prev_provider = provider;
            *prev_seq = seq;
            self.cvar.notify_one();
            return;
        }
        guard.ops.push_back(QueuedLyricsOverrideOp { seq, op });
        if !guard.worker_started {
            guard.worker_started = true;
            let worker = Arc::clone(self);
            if let Err(err) = std::thread::Builder::new()
                .name("spotifast-lyrics-overrides".to_owned())
                .spawn(move || worker.run_worker())
            {
                guard.worker_started = false;
                guard.ops.clear();
                guard.completed_seq = guard.enqueued_seq;
                self.cvar.notify_all();
                log::warn!("failed to spawn lyrics override writer thread: {err}");
                return;
            }
        }
        self.cvar.notify_one();
    }

    fn run_worker(self: Arc<Self>) {
        let store = crate::lyrics_engine::UserLyricsStore::new(self.overrides_dir.clone());
        loop {
            let queued = {
                let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
                while guard.ops.is_empty() && !guard.closed {
                    guard = self.cvar.wait(guard).unwrap_or_else(|p| p.into_inner());
                }
                let Some(queued) = guard.ops.pop_front() else {
                    break;
                };
                guard.in_flight = true;
                queued
            };

            match queued.op {
                LyricsOverrideOp::SetOffset { uri, offset_ms } => {
                    let mut ov = store.load(&uri).unwrap_or_default();
                    ov.offset_ms = offset_ms;
                    if let Err(err) = store.save(&uri, &ov) {
                        log::warn!("failed to save lyrics offset override for {uri}: {err}");
                    }
                }
                LyricsOverrideOp::SetPreferredProvider { uri, provider } => {
                    let mut ov = store.load(&uri).unwrap_or_default();
                    ov.preferred_provider = provider;
                    if let Err(err) = store.save(&uri, &ov) {
                        log::warn!(
                            "failed to save preferred lyrics source override for {uri}: {err}"
                        );
                    }
                }
                LyricsOverrideOp::SaveEditor {
                    uri,
                    offset_ms,
                    imported,
                } => {
                    let mut ov = store.load(&uri).unwrap_or_default();
                    ov.offset_ms = offset_ms;
                    ov.imported = Some(imported);
                    ov.preferred_provider = Some(crate::lyrics_engine::LyricsProviderKind::UserEdits);
                    if let Err(err) = store.save(&uri, &ov) {
                        log::warn!("failed to save lyrics editor override for {uri}: {err}");
                    }
                }
                LyricsOverrideOp::ImportFile {
                    uri,
                    path,
                    reply_tx,
                    on_done,
                } => {
                    let res = store.import_from_file(&uri, &path);
                    let _ = reply_tx.send((uri, res));
                    if let Some(cb) = on_done {
                        cb();
                    }
                }
            }

            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.in_flight = false;
            guard.completed_seq = guard.completed_seq.max(queued.seq);
            self.cvar.notify_all();
        }
    }

    fn wait_for_seq(&self, target_seq: u64, timeout: Duration) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let deadline = Instant::now() + timeout;
        while guard.completed_seq < target_seq && (!guard.ops.is_empty() || guard.in_flight) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next_guard, _) = self
                .cvar
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|p| p.into_inner());
            guard = next_guard;
        }
        guard.completed_seq >= target_seq
    }

    fn flush(&self, timeout: Duration) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.worker_started && guard.ops.is_empty() {
            return true;
        }
        let deadline = Instant::now() + timeout;
        while !guard.ops.is_empty() || guard.in_flight {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next_guard, _) = self
                .cvar
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|p| p.into_inner());
            guard = next_guard;
        }
        true
    }
}

/// Cloneable non-owning handle to enqueue serialized `lyrics_overrides/` writes from
/// background helpers such as the native file-picker thread.
#[derive(Clone)]
pub struct LyricsOverrideHandle {
    inner: Arc<LyricsOverrideWriterInner>,
}

impl LyricsOverrideHandle {
    pub fn wait_for_seq(&self, target_seq: u64, timeout: Duration) -> bool {
        self.inner.wait_for_seq(target_seq, timeout)
    }

    pub fn enqueue_import_file(
        &self,
        uri: String,
        path: PathBuf,
        reply_tx: std::sync::mpsc::Sender<(
            String,
            Result<crate::lyrics_engine::SyncedLyrics, String>,
        )>,
        on_done: impl FnOnce() + Send + 'static,
    ) {
        self.inner.enqueue(LyricsOverrideOp::ImportFile {
            uri,
            path,
            reply_tx,
            on_done: Some(Box::new(on_done)),
        });
    }
}

/// Single-worker serialized writer for `lyrics_overrides/` so rapid offset adjustments,
/// editor saves, and file imports execute in strict FIFO order without races or UI blocking.
pub struct LyricsOverrideWriter {
    inner: Arc<LyricsOverrideWriterInner>,
}

impl LyricsOverrideWriter {
    pub fn new(overrides_dir: PathBuf) -> Self {
        Self {
            inner: Arc::new(LyricsOverrideWriterInner {
                overrides_dir,
                state: Mutex::new(LyricsOverrideQueue {
                    ops: VecDeque::new(),
                    enqueued_seq: 0,
                    completed_seq: 0,
                    worker_started: false,
                    in_flight: false,
                    closed: false,
                }),
                cvar: Condvar::new(),
            }),
        }
    }

    pub fn handle(&self) -> LyricsOverrideHandle {
        LyricsOverrideHandle {
            inner: Arc::clone(&self.inner),
        }
    }

    pub fn enqueue_offset(&self, uri: String, offset_ms: i32) {
        self.inner
            .enqueue(LyricsOverrideOp::SetOffset { uri, offset_ms });
    }

    pub fn enqueue_preferred_provider(
        &self,
        uri: String,
        provider: Option<crate::lyrics_engine::LyricsProviderKind>,
    ) {
        self.inner
            .enqueue(LyricsOverrideOp::SetPreferredProvider { uri, provider });
    }

    /// Returns a non-blocking barrier token if any override writes are currently queued
    /// or in flight, so background lyrics lookups can wait for prior saves to land on disk
    /// without blocking the UI thread.
    pub fn pending_sync(&self) -> Option<(LyricsOverrideHandle, u64)> {
        let guard = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard.completed_seq >= guard.enqueued_seq {
            None
        } else {
            Some((
                LyricsOverrideHandle {
                    inner: Arc::clone(&self.inner),
                },
                guard.enqueued_seq,
            ))
        }
    }

    pub fn enqueue_editor_save(
        &self,
        uri: String,
        offset_ms: i32,
        imported: crate::lyrics_engine::SyncedLyrics,
    ) {
        self.inner.enqueue(LyricsOverrideOp::SaveEditor {
            uri,
            offset_ms,
            imported,
        });
    }

    pub fn flush(&self, timeout: Duration) -> bool {
        self.inner.flush(timeout)
    }
}

impl Drop for LyricsOverrideWriter {
    fn drop(&mut self) {
        let mut guard = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.closed = true;
        self.inner.cvar.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_test_dir(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "spotifast-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn experimental_prefs_writer_keeps_latest_edit_without_races() {
        let dir = unique_test_dir("exp-prefs-order");
        let writer = fastframe_file::Writer::new();
        let path = ExperimentalUiPrefs::file_path(&dir);

        for i in 1..=40i32 {
            let mut prefs = ExperimentalUiPrefs::default();
            prefs.lyrics.global_offset_ms = i * 50;
            prefs.liquid_glass.enabled = i % 2 == 0;
            let body = prefs.encode().expect("encode prefs");
            writer.write(&path, body, fastframe_file::Access::Default);
        }

        assert!(writer.flush(Duration::from_secs(5)));
        let loaded = ExperimentalUiPrefs::load(&dir);
        assert_eq!(loaded.lyrics.global_offset_ms, 40 * 50);
        assert!(loaded.liquid_glass.enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lyrics_override_writer_serializes_offsets_and_editor_saves() {
        let dir = unique_test_dir("lyrics-ov-order");
        let writer = LyricsOverrideWriter::new(dir.clone());
        let uri = "spotify:track:orderedTest123";

        for i in 1..=20 {
            writer.enqueue_offset(uri.to_owned(), i * 100);
        }

        let imported = crate::lyrics_engine::SyncedLyrics::from_basic(
            &crate::lyrics::Lyrics {
                synced: true,
                instrumental: false,
                lines: vec![crate::lyrics::Line {
                    at_ms: Some(1_000),
                    text: "Hello world".to_owned(),
                    words: Vec::new(),
                }],
            },
            crate::lyrics_engine::LyricsSource::UserImport,
        );
        writer.enqueue_editor_save(uri.to_owned(), 2_000, imported);

        for i in 1..=10 {
            writer.enqueue_offset(uri.to_owned(), 2_000 + i * 50);
        }

        assert!(writer.flush(Duration::from_secs(5)));
        let store = crate::lyrics_engine::UserLyricsStore::new(dir.clone());
        let saved = store.load(uri).expect("override written");
        assert_eq!(saved.offset_ms, 2_500);
        let saved_imported = saved.imported.expect("editor import preserved");
        assert_eq!(saved_imported.lines.len(), 1);
        assert_eq!(saved_imported.lines[0].text, "Hello world");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lyrics_override_writer_persists_preferred_provider_offset_and_legacy_profiles() {
        use crate::lyrics_engine::{LyricsProviderKind, LyricsSource, SyncedLyrics, UserLyricsStore};

        let dir = unique_test_dir("lyrics-ov-preferred");
        let store = UserLyricsStore::new(dir.clone());

        // 1. Backward compatibility: legacy JSON without `preferred_provider`, plus unknown future value.
        let legacy_uri = "spotify:track:legacyProfile01";
        let legacy_ov: crate::lyrics_engine::TrackLyricsOverride =
            serde_json::from_str(r#"{"offset_ms": -350, "imported": null}"#).expect("legacy parses");
        assert_eq!(legacy_ov.offset_ms, -350);
        assert!(legacy_ov.preferred_provider.is_none());
        store.save(legacy_uri, &legacy_ov).unwrap();

        let unknown_provider_ov: crate::lyrics_engine::TrackLyricsOverride = serde_json::from_str(
            r#"{"offset_ms": 125, "imported": null, "preferred_provider": "future_provider_v99"}"#,
        )
        .expect("unknown future preferred_provider degrades cleanly");
        assert_eq!(unknown_provider_ov.offset_ms, 125);
        assert!(unknown_provider_ov.preferred_provider.is_none());

        // 2. Async FIFO writer preserves independent offset + preferred_provider across two tracks,
        // coalesces rapid source switches, and synchronizes via pending_sync/wait_for_seq.
        let writer = LyricsOverrideWriter::new(dir.clone());
        let track_a = "spotify:track:rememberSourceA";
        let track_b = "spotify:track:rememberSourceB";

        writer.enqueue_offset(track_a.to_owned(), 300);
        writer.enqueue_preferred_provider(track_a.to_owned(), Some(LyricsProviderKind::Netease));
        writer.enqueue_preferred_provider(track_a.to_owned(), Some(LyricsProviderKind::Lrclib));
        writer.enqueue_offset(track_b.to_owned(), -200);
        writer.enqueue_preferred_provider(
            track_b.to_owned(),
            Some(LyricsProviderKind::LocalFiles),
        );

        if let Some((handle, seq)) = writer.pending_sync() {
            assert!(handle.wait_for_seq(seq, Duration::from_secs(5)));
        }

        let saved_a = store.load(track_a).expect("track A persisted");
        assert_eq!(saved_a.offset_ms, 300);
        assert_eq!(saved_a.preferred_provider, Some(LyricsProviderKind::Lrclib));

        let saved_b = store.load(track_b).expect("track B persisted");
        assert_eq!(saved_b.offset_ms, -200);
        assert_eq!(
            saved_b.preferred_provider,
            Some(LyricsProviderKind::LocalFiles)
        );

        // 3. Editor save updates preferred_provider to UserEdits without losing offset,
        // and remove_imported clears UserEdits preference while preserving non-zero offset.
        let edited = SyncedLyrics::from_basic(
            &crate::lyrics::Lyrics {
                synced: true,
                instrumental: false,
                lines: vec![crate::lyrics::Line {
                    at_ms: Some(1_000),
                    text: "Synthetic edit line".to_owned(),
                    words: Vec::new(),
                }],
            },
            LyricsSource::UserImport,
        );
        writer.enqueue_editor_save(track_a.to_owned(), 300, edited);
        assert!(writer.flush(Duration::from_secs(5)));

        let saved_a_edit = store.load(track_a).expect("track A edit persisted");
        assert_eq!(saved_a_edit.offset_ms, 300);
        assert_eq!(
            saved_a_edit.preferred_provider,
            Some(LyricsProviderKind::UserEdits)
        );
        assert!(saved_a_edit.imported.is_some());

        // Switching away keeps imported lyrics non-destructively; remove_imported preserves other preference.
        writer.enqueue_preferred_provider(track_a.to_owned(), Some(LyricsProviderKind::Lrclib));
        assert!(writer.flush(Duration::from_secs(5)));
        let switched_a = store.load(track_a).expect("track A switched");
        assert_eq!(
            switched_a.preferred_provider,
            Some(LyricsProviderKind::Lrclib)
        );
        assert!(switched_a.imported.is_some());

        store.remove_imported(track_a);
        let after_remove = store.load(track_a).expect("track A keeps offset + Lrclib pref");
        assert!(after_remove.imported.is_none());
        assert_eq!(after_remove.offset_ms, 300);
        assert_eq!(
            after_remove.preferred_provider,
            Some(LyricsProviderKind::Lrclib)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_custom_titlebar_defaults_true_on_windows_and_respects_overrides() {
        let mut prefs = ExperimentalUiPrefs::default();
        assert!(prefs.effective_custom_titlebar_for_os(false, true));
        assert!(prefs.effective_custom_titlebar_for_os(true, true));
        assert!(!prefs.effective_custom_titlebar_for_os(false, false));
        assert!(prefs.effective_custom_titlebar_for_os(true, false));

        prefs.custom_titlebar = Some(false);
        assert!(!prefs.effective_custom_titlebar_for_os(true, true));
        assert!(!prefs.effective_custom_titlebar_for_os(true, false));

        prefs.custom_titlebar = Some(true);
        assert!(prefs.effective_custom_titlebar_for_os(false, true));
        assert!(prefs.effective_custom_titlebar_for_os(false, false));
    }

    #[test]
    fn sync_ui_colors_with_track_defaults_true_and_roundtrips() {
        let defaults = LiquidGlassPrefs::default();
        assert!(defaults.sync_ui_colors_with_track);

        let legacy: LiquidGlassPrefs = serde_json::from_str("{}").expect("legacy JSON parses");
        assert!(legacy.sync_ui_colors_with_track);

        let disabled: LiquidGlassPrefs =
            serde_json::from_str(r#"{"sync_ui_colors_with_track": false}"#).expect("parses");
        assert!(!disabled.sync_ui_colors_with_track);
    }
}
