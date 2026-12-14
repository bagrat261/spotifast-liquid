//! Persistent configuration for Phase 0.3 experimental features:
//! - Advanced Native Lyrics (karaoke, spring scroll, CJK romanization/furigana, FPS cap, low-power)
//! - Native Liquid Glass Theme & generic Spicetify `color.ini` / CSS-variable import
//!
//! Stored separately in `<spotifast_config_dir>/experimental_ui.json` so upstream
//! `src/settings.rs` remains completely untouched and merge-clean.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::theme::Palette;

/// Supported refresh-rate caps for animated lyrics and Liquid Glass shader backgrounds.
pub const ALLOWED_FPS_CAPS: &[u32] = &[30, 60, 120, 144, 240];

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
    Oled,
    Light,
}

/// Settings for the experimental native Liquid Glass theme & Spicetify theme importer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiquidGlassPrefs {
    /// Master toggle for the experimental native Liquid Glass chrome & GPU backdrop.
    pub enabled: bool,
    /// Dark/light glass tone or follow Spotifast's active palette.
    pub variant: LiquidGlassVariant,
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

impl Default for LiquidGlassPrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            variant: LiquidGlassVariant::FollowPalette,
            transparency: 0.72,
            corner_radius: 16.0,
            floating_player_bar: true,
            animated_background: true,
            dynamic_album_colors: true,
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
            LiquidGlassVariant::Dark | LiquidGlassVariant::Oled => true,
            LiquidGlassVariant::Light => false,
        }
    }

    pub fn is_oled(&self) -> bool {
        self.variant == LiquidGlassVariant::Oled
    }
}

/// Root persisted experimental UI configuration file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExperimentalUiPrefs {
    pub lyrics: AdvancedLyricsPrefs,
    pub liquid_glass: LiquidGlassPrefs,
    /// User-saved custom color schemes from the Native Theme Manager.
    pub saved_themes: Vec<crate::theme_import::SavedThemeScheme>,
}

impl ExperimentalUiPrefs {
    pub fn file_path(config_dir: &Path) -> PathBuf {
        config_dir.join("experimental_ui.json")
    }

    pub fn load(config_dir: &Path) -> Self {
        let path = Self::file_path(config_dir);
        let mut prefs: Self = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        prefs.lyrics.sanitize();
        prefs.liquid_glass.sanitize();
        prefs
    }

    pub fn save_atomic(&self, config_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(config_dir).map_err(|e| e.to_string())?;
        let path = Self::file_path(config_dir);
        let tmp = path.with_extension("tmp");
        let body = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(())
    }
}
