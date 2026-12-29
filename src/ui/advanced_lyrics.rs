//! Optional native Apple Music-inspired synchronized karaoke lyrics renderer (Phase 0.3).
//!
//! Preserves Spotifast's existing classic lyrics modes untouched when `prefs.lyrics.enabled == false`.
//! Features:
//! - Progressive horizontal word-by-word & syllable-by-syllable sweep highlighting
//!   (ONLY when source provides real word/syllable timing; smooth line emphasis otherwise).
//! - Critically/lightly damped spring scrolling physics with manual-scroll override & Follow pill.
//! - GPU-accelerated fluid animated album-art shader background (`ui::liquid_shader`) + MilkDrop compat.
//! - Fullscreen side-by-side, edge-to-edge Cinema mode, and expandable Sidebar panel.
//! - Background vocals (`VocalRole::Background`), duet alignment (`DuetSide::Right`),
//!   instrumental interlude pulsing indicator, Unicode/RTL (`crate::bidi`), romanization, and furigana.
//! - Configurable 30/60/120/144/240 FPS cap, Low-Power mode, and automatic zero-CPU pause
//!   when minimized, occluded, hidden, or paused.
//! - Font-atlas safe (#954): uses quantized discrete sizes + `scaled()` transform rather than
//!   continuously changing font point sizes per frame.

use std::time::Instant;

use egui::{
    Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Rect, Sense, Stroke, StrokeKind,
    UiBuilder, pos2, vec2,
};

use crate::app::App;
use crate::experimental_prefs::{ALLOWED_FPS_CAPS, AdvancedLyricsPrefs};
use crate::i18n::gettext;
use crate::lyrics_engine::{
    DuetSide, LyricLine, LyricWord, LyricsSource, SyncedLyrics, TimingPrecision, VocalRole,
};
use crate::model::{Action, Loadable};
use crate::theme::{self, Icon};
use crate::ui::liquid_shader::{self, FluidShaderParams};
use crate::ui::widgets;

/// Spring scrolling state kept per lyrics surface (sidebar vs fullscreen/cinema).
#[derive(Clone, Debug, Default)]
pub struct SpringScrollState {
    pub track_uri: String,
    pub current_y: f32,
    pub velocity: f32,
    pub initialized: bool,
    pub last_time: Option<f64>,
    pub settings_open: bool,
}

impl SpringScrollState {
    /// Steps a critically/gently-underdamped spring toward `target_y`.
    /// Returns `(new_y, still_moving)`.
    pub fn step(&mut self, target_y: f32, ctx_time: f64, reduced_motion: bool) -> (f32, bool) {
        if !self.initialized || reduced_motion {
            self.current_y = target_y;
            self.velocity = 0.0;
            self.initialized = true;
            self.last_time = Some(ctx_time);
            return (self.current_y, false);
        }
        let dt = self
            .last_time
            .map(|prev| (ctx_time - prev).clamp(0.001, 0.05) as f32)
            .unwrap_or(1.0 / 60.0);
        self.last_time = Some(ctx_time);

        let displacement = target_y - self.current_y;
        // Snap gently if the user jumped across a very long distance (large seek) to avoid multi-screen overshoot.
        if displacement.abs() > 2_400.0 {
            self.current_y = target_y - displacement.signum() * 320.0;
            self.velocity = 0.0;
        }

        // Smooth Apple Music-style spring: stiffness k = 85, damping c = 17.5 (~zeta 0.95)
        let stiffness = 85.0_f32;
        let damping = 17.5_f32;
        let accel = stiffness * (target_y - self.current_y) - damping * self.velocity;
        self.velocity += accel * dt;
        self.current_y = (self.current_y + self.velocity * dt).max(0.0);

        let moving = (target_y - self.current_y).abs() > 0.6 || self.velocity.abs() > 1.5;
        if !moving {
            self.current_y = target_y.max(0.0);
            self.velocity = 0.0;
        }
        (self.current_y, moving)
    }

    pub fn reset_for_track(&mut self, uri: &str) {
        if self.track_uri != uri {
            self.track_uri = uri.to_string();
            self.current_y = 0.0;
            self.velocity = 0.0;
            self.initialized = false;
        }
    }
}

/// Checks whether the window is actually visible on screen (not minimized, hidden, or occluded).
///
/// Unfocused windows on a secondary display remain visible so multi-monitor karaoke
/// continues updating smoothly; minimized/hidden/occluded windows emit zero repaints.
pub fn window_is_visible(app: &App, ctx: &egui::Context) -> bool {
    if app.window_hidden {
        return false;
    }
    ctx.input(|i| {
        !i.viewport().minimized.unwrap_or(false) && !i.viewport().occluded.unwrap_or(false)
    })
}

/// Resolves the best available `SyncedLyrics` for the current track, upgrading classic
/// `app.lyrics` transparently if needed without ever fabricating word timestamps.
fn resolve_synced_lyrics(app: &App) -> Loadable<Option<SyncedLyrics>> {
    match &app.synced_lyrics {
        Loadable::Loaded(Some(rich)) => Loadable::Loaded(Some(rich.clone())),
        Loadable::Failed(err) => Loadable::Failed(err.clone()),
        Loadable::Loading => Loadable::Loading,
        Loadable::NotLoaded | Loadable::Loaded(None) => match &app.lyrics {
            Loadable::Loaded(Some(basic)) => Loadable::Loaded(Some(SyncedLyrics::from_basic(
                basic,
                LyricsSource::Unknown,
            ))),
            Loadable::Loaded(None) => Loadable::Loaded(None),
            Loadable::Loading => Loadable::Loading,
            Loadable::Failed(err) => Loadable::Failed(err.clone()),
            Loadable::NotLoaded => Loadable::NotLoaded,
        },
    }
}

/// Pure tint selection helper shared by [`primary_album_tint`] and unit tests.
pub(crate) fn primary_album_tint_from(
    album_colors: &liquid_shader::AlbumColorAnimator,
    now_playing_tint: Option<Color32>,
    fallback_accent: Color32,
) -> Color32 {
    if album_colors.has_extracted() {
        let vibrant = liquid_shader::select_vibrant_album_rgb(&album_colors.colors());
        liquid_shader::rgb_to_vibrant_tint(vibrant, true)
    } else if let Some(tint) = now_playing_tint {
        tint
    } else {
        fallback_accent
    }
}

/// Derives the active track's smoothly interpolated dominant album tint color
/// using the most expressive chromatic bucket of `app.album_colors`, falling back
/// to `app.now_playing_tint()` and then `app.palette.accent` only when no track
/// art colors are loaded.
pub fn primary_album_tint(app: &App) -> Color32 {
    primary_album_tint_from(&app.album_colors, app.now_playing_tint(), app.palette.accent)
}

/// Chooses the volume icon matching the player bar's exact mute/level semantics.
pub(crate) fn floating_volume_icon(volume_percent: u8) -> Icon {
    match volume_percent {
        0 => Icon::VolumeX,
        1..=33 => Icon::Volume,
        34..=66 => Icon::Volume1,
        _ => Icon::Volume2,
    }
}

/// Clamps a normalized slider fraction (`0.0..=1.0`) to a volume percentage (`0..=100`).
pub(crate) fn clamp_volume_percent(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// Syncs `app.lyrics_clock` and dynamic album-art color target for the current frame.
fn prepare_playback_and_colors(app: &mut App, ctx: &egui::Context, dark: bool) -> (u32, bool, bool) {
    let now_inst = Instant::now();
    let (uri, pos_ms, dur_ms, playing) = match app.now_playing() {
        Some(now) => (
            now.uri.clone(),
            now.position_ms,
            now.duration_ms,
            now.playing,
        ),
        None => (String::new(), 0, 0, false),
    };

    app.lyrics_clock.sync(&uri, pos_ms, dur_ms, playing, now_inst);
    let interp_pos = app.lyrics_clock.position_at(now_inst);

    // Reuse the once-per-frame sync from `ui::show` so `album_colors.step` never
    // runs twice in one frame; still sync directly in standalone unit tests.
    let colors_moving = crate::ui::liquid_glass::sync_album_colors_if_needed(app, ctx, dark);

    (interp_pos, playing, colors_moving)
}

/// Renders the optional Advanced Karaoke Lyrics inside the expandable right sidebar.
pub fn side_panel(app: &mut App, ui: &mut egui::Ui) {
    let prefs = app.exp_prefs.lyrics.clone();
    let max_width = if prefs.sidebar_expanded { 780.0 } else { 560.0 };
    let desired = if prefs.sidebar_expanded {
        app.settings.lyrics_width.max(460.0)
    } else {
        app.settings.lyrics_width
    };
    let fit = super::yielding_panel(
        ui,
        "lyrics-panel",
        theme::SIDE_PANEL_MIN_WIDTH..=max_width,
        desired,
        ui.available_width() - super::topbar::least_width(ui.ctx()),
    );

    let glass_on = app.exp_prefs.liquid_glass.enabled;
    let panel_fill = if glass_on {
        Color32::TRANSPARENT
    } else {
        theme::Palette::dark().window
    };
    let panel_frame = if glass_on {
        Frame::new()
            .fill(panel_fill)
            .outer_margin(Margin {
                left: 4,
                right: 8,
                top: 8,
                bottom: 6,
            })
            .inner_margin(Margin::symmetric(14, 12))
    } else {
        Frame::new()
            .fill(panel_fill)
            .inner_margin(Margin::symmetric(14, 12))
    };

    let panel = egui::Panel::right("lyrics-panel")
        .resizable(true)
        .default_size(desired)
        .size_range(fit.range.clone())
        .show_separator_line(false)
        .frame(panel_frame);

    let response = panel.show(ui, |ui| {
        let rect = ui.max_rect().expand2(vec2(14.0, 12.0));
        if !window_is_visible(app, ui.ctx()) {
            // Window is minimized or occluded: reserve the panel space so layout stays
            // stable without running GPU shaders, font shaping, or animation repaints.
            app.frame_pacer.idle();
            ui.allocate_space(ui.available_size());
            return;
        }
        let (pos_ms, playing, colors_moving) = prepare_playback_and_colors(app, ui.ctx(), true);

        // Background: when full-window Liquid Glass is active, blend seamlessly
        // over the shared animated backdrop with frosted glass chrome and a soft
        // contrast scrim instead of drawing a second mismatched shader seam.
        if glass_on {
            let lg = &app.exp_prefs.liquid_glass;
            let painter = ui.painter().with_clip_rect(rect);
            let dark_glass = lg.is_dark(app.palette.dark);
            let effective_alpha = if lg.is_oled() {
                lg.transparency.max(0.68)
            } else {
                (lg.transparency.clamp(0.35, 0.92) * 0.72).clamp(0.32, 0.70)
            };
            liquid_shader::paint_glass_surface_ex(
                &painter,
                rect,
                lg.corner_radius,
                true,
                lg.is_oled(),
                effective_alpha,
                lg.refraction_highlights,
                Some(primary_album_tint(app)),
            );
            if !dark_glass {
                // Keep white karaoke text legible over the Light Liquid Glass backdrop.
                painter.rect_filled(
                    rect,
                    CornerRadius::same(lg.corner_radius.round().clamp(0.0, 32.0) as u8),
                    Color32::from_rgba_unmultiplied(10, 14, 24, 96),
                );
            }
        } else if prefs.animated_background {
            liquid_shader::paint_fluid_backdrop(
                &ui.painter().with_clip_rect(rect),
                rect,
                FluidShaderParams {
                    colors: app.album_colors.colors(),
                    time_sec: app.album_colors.phase_sec(),
                    mode: if prefs.oled_mode { 3.0 } else { 0.0 },
                    warp: if prefs.low_power { 0.35 } else { 0.72 },
                    brightness: 0.68,
                    frost: 0.70,
                },
            );
        }

        let window_controls = super::window_controls_reservation(
            ui.ctx(),
            app.show_queue_panel,
            app.show_lyrics_panel,
            ui.available_width(),
        );
        ui.add_space(window_controls.lyrics_top);

        let dark = theme::Palette::dark();
        // Row 1: truncated title on the left, close & fullscreen icon buttons on the right.
        ui.horizontal(|ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(gettext(app.locale, "Lyrics"))
                        .font(theme::bold(18.0))
                        .color(Color32::WHITE),
                )
                .truncate(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::icon_button(
                    ui,
                    Icon::X,
                    18.0,
                    Color32::from_gray(200),
                    Color32::WHITE,
                    &gettext(app.locale, "Close"),
                )
                .clicked()
                {
                    app.actions.push(Action::ToggleLyricsPanel);
                }
                if theme::icon_button(
                    ui,
                    Icon::Expand,
                    18.0,
                    Color32::from_gray(200),
                    Color32::WHITE,
                    &gettext(app.locale, "Full screen lyrics"),
                )
                .clicked()
                {
                    app.actions.push(Action::SetLyricsFullscreen(true));
                }
            });
        });
        ui.add_space(4.0);
        // Row 2: wrapping compact control chips so narrow widths / locales never collide.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            if small_glass_chip(ui, "Classic", false).clicked() {
                app.exp_prefs.lyrics.enabled = false;
                app.save_experimental_prefs();
            }
            if small_glass_chip(ui, "Edit", false).clicked() {
                app.open_lyrics_editor();
                app.actions
                    .push(Action::ShowDialog(crate::model::Dialog::LyricsEditor));
            }
            if small_glass_chip(ui, "⚙", app.lyrics_spring_sidebar.settings_open).clicked() {
                app.lyrics_spring_sidebar.settings_open = !app.lyrics_spring_sidebar.settings_open;
            }
            let expand_label = if app.exp_prefs.lyrics.sidebar_expanded {
                "Narrow"
            } else {
                "Wide"
            };
            if small_glass_chip(ui, expand_label, app.exp_prefs.lyrics.sidebar_expanded).clicked() {
                app.exp_prefs.lyrics.sidebar_expanded = !app.exp_prefs.lyrics.sidebar_expanded;
                app.save_experimental_prefs();
            }
            if matches!(&app.lyrics, Loadable::Loaded(Some(_)))
                && !app.lyrics_following
                && theme::pill_button(ui, &dark, "Follow", false).clicked()
            {
                app.lyrics_following = true;
                app.lyrics_line_shown = None;
            }
        });

        if app.lyrics_spring_sidebar.settings_open {
            ui.add_space(6.0);
            inline_controls_card(app, ui, true);
        }

        ui.add_space(8.0);
        let spring_moving = render_karaoke_list(app, ui, pos_ms, false);
        schedule_animation_frame(app, ui.ctx(), playing, spring_moving || colors_moving);
    });

    let current_width = response.response.rect.width();
    if (app.settings.lyrics_width - current_width).abs() > 1.0
        && super::panel_width_chosen(ui, "lyrics-panel", &fit)
    {
        app.settings.lyrics_width = current_width;
        app.actions.push(Action::SettingsChanged);
    }
}

/// Renders the optional Advanced Karaoke Lyrics in Fullscreen or Cinema mode.
/// Preserves MilkDrop backdrop toggle when MilkDrop is active!
pub fn fullscreen(app: &mut App, ui: &mut egui::Ui) {
    let prefs = app.exp_prefs.lyrics.clone();

    egui::CentralPanel::default()
        .frame(Frame::new().fill(theme::Palette::dark().window))
        .show(ui, |ui| {
            let rect = ui.max_rect();
            if !window_is_visible(app, ui.ctx()) {
                // Window is minimized or occluded: pause all fullscreen karaoke shaders,
                // layout updates, and animation repaints until visible again.
                app.frame_pacer.idle();
                return;
            }
            let (pos_ms, playing, colors_moving) = prepare_playback_and_colors(app, ui.ctx(), true);

            // Background layer: GPU Fluid Shader -> Blurred Cover
            if prefs.animated_background {
                liquid_shader::paint_fluid_backdrop(
                    &ui.painter().with_clip_rect(rect),
                    rect,
                    FluidShaderParams {
                        colors: app.album_colors.colors(),
                        time_sec: app.album_colors.phase_sec(),
                        mode: if prefs.oled_mode { 3.0 } else { 0.0 },
                        warp: if prefs.low_power { 0.35 } else { 0.85 },
                        brightness: 0.78,
                        frost: 0.68,
                    },
                );
            } else {
                super::lyrics::classic_background_for_advanced(app, ui, rect);
            }

            let top = theme::titlebar_inset(ui.ctx()) + 20.0;
            let bottom_reserve = if prefs.show_media_controls { 86.0 } else { 24.0 };
            let outer = Rect::from_min_max(
                pos2(rect.left() + 40.0, rect.top() + top),
                pos2(rect.right() - 40.0, (rect.bottom() - bottom_reserve).max(rect.top() + top + 120.0)),
            );

            let mut header_ui = ui.new_child(UiBuilder::new().max_rect(outer));
            fullscreen_header_bar(app, &mut header_ui);

            if app.lyrics_spring_fullscreen.settings_open {
                header_ui.add_space(8.0);
                inline_controls_card(app, &mut header_ui, false);
            }

            let below = Rect::from_min_max(
                pos2(outer.left(), header_ui.min_rect().bottom() + 18.0),
                outer.max,
            );

            let spring_moving = if prefs.cinema_mode || rect.width() < 920.0 {
                // Cinema / single-column centered karaoke
                let col_w = (below.width() * 0.78).clamp(360.0, 960.0).min(below.width());
                let col = Rect::from_min_max(
                    pos2(below.center().x - col_w * 0.5, below.top()),
                    pos2(below.center().x + col_w * 0.5, below.bottom()),
                );
                let mut content = ui.new_child(UiBuilder::new().max_rect(col));
                if let Some(now) = app.now_playing() {
                    cinema_track_strip(app, &mut content, &now);
                    content.add_space(12.0);
                }
                render_karaoke_list(app, &mut content, pos_ms, true)
            } else {
                // Side-by-side: floating cover glass card on the left, progressive karaoke on the right
                let gap = 56.0;
                let side = (below.width() * 0.34)
                    .min(below.height() - 120.0)
                    .clamp(220.0, 440.0);
                let lyrics_w = (below.width() - side - gap).clamp(320.0, 760.0);
                let total_w = side + gap + lyrics_w;
                let left = below.center().x - total_w * 0.5;

                let cover_col = Rect::from_min_size(
                    pos2(left, below.center().y - (side + 110.0) * 0.5),
                    vec2(side, side + 110.0),
                );
                paint_cover_column(app, ui, cover_col);

                let lyrics_rect = Rect::from_min_max(
                    pos2(cover_col.right() + gap, below.top()),
                    pos2(cover_col.right() + gap + lyrics_w, below.bottom()),
                );
                let mut content = ui.new_child(UiBuilder::new().max_rect(lyrics_rect));
                render_karaoke_list(app, &mut content, pos_ms, true)
            };

            if prefs.show_media_controls {
                let bar_w = (rect.width() * 0.58)
                    .clamp(640.0, 700.0)
                    .min((rect.width() - 48.0).max(320.0));
                let bar_rect = Rect::from_center_size(
                    pos2(rect.center().x, rect.bottom() - 42.0),
                    vec2(bar_w, 56.0),
                );
                paint_floating_media_controls(app, ui, bar_rect, pos_ms);
            }

            schedule_animation_frame(app, ui.ctx(), playing, spring_moving || colors_moving);
        });
}

fn fullscreen_header_bar(app: &mut App, ui: &mut egui::Ui) {
    let dark = theme::Palette::dark();
    let compact = ui.available_width() < 780.0;
    let draw_chips = |app: &mut App, ui: &mut egui::Ui| {
        if small_glass_chip(ui, "Classic View", false).clicked() {
            app.exp_prefs.lyrics.enabled = false;
            app.save_experimental_prefs();
        }
        if small_glass_chip(ui, "Cinema", app.exp_prefs.lyrics.cinema_mode).clicked() {
            app.exp_prefs.lyrics.cinema_mode = !app.exp_prefs.lyrics.cinema_mode;
            app.save_experimental_prefs();
        }
        if small_glass_chip(ui, "Controls", app.exp_prefs.lyrics.show_media_controls).clicked() {
            app.exp_prefs.lyrics.show_media_controls = !app.exp_prefs.lyrics.show_media_controls;
            app.save_experimental_prefs();
        }
        if small_glass_chip(
            ui,
            &format!("{} FPS", app.exp_prefs.lyrics.effective_fps()),
            app.exp_prefs.lyrics.low_power,
        )
        .clicked()
        {
            app.lyrics_spring_fullscreen.settings_open = !app.lyrics_spring_fullscreen.settings_open;
        }
        if small_glass_chip(ui, "Settings", app.lyrics_spring_fullscreen.settings_open).clicked() {
            app.lyrics_spring_fullscreen.settings_open = !app.lyrics_spring_fullscreen.settings_open;
        }
        if small_glass_chip(ui, "Edit Sync", false).clicked() {
            app.open_lyrics_editor();
            app.actions
                .push(Action::ShowDialog(crate::model::Dialog::LyricsEditor));
        }
    };

    ui.horizontal(|ui| {
        theme::text(ui, "Liquid Karaoke", theme::bold(18.0), Color32::WHITE);
        if !compact {
            ui.add_space(8.0);
            draw_chips(app, ui);
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let right_pad = super::lyrics::fullscreen_right_controls_pad(ui);
            if right_pad > 0.0 {
                ui.add_space(right_pad);
            }
            if theme::icon_button(
                ui,
                Icon::Shrink,
                18.0,
                Color32::WHITE,
                Color32::WHITE,
                &gettext(app.locale, "Leave full screen (Esc)"),
            )
            .clicked()
            {
                app.actions.push(Action::SetLyricsFullscreen(false));
            }
            if matches!(&app.lyrics, Loadable::Loaded(Some(_)))
                && !app.lyrics_following
                && theme::pill_button(ui, &dark, "Follow", false).clicked()
            {
                app.actions.push(Action::FollowLyrics);
            }
        });
    });

    if compact {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            draw_chips(app, ui);
        });
    }
}

fn cinema_track_strip(app: &mut App, ui: &mut egui::Ui, now: &crate::app::NowPlaying) {
    ui.horizontal(|ui| {
        let size = 48.0;
        let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
        widgets::playing_cover(
            ui,
            &theme::Palette::dark(),
            app.backend.art(),
            "cinema-lyrics-cover",
            app.small_art(now, size),
            rect,
            8.0,
        );
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&now.title)
                        .font(theme::semibold(19.0))
                        .color(Color32::WHITE),
                )
                .truncate(),
            );
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&now.subtitle)
                                .font(theme::regular(13.0))
                                .color(Color32::from_rgba_unmultiplied(235, 240, 250, 200)),
                        )
                        .truncate(),
                    );
                    if let Some(badge) = lyrics_attribution_badge(app) {
                        ui.add_space(6.0);
                        paint_attribution_pill(ui, &badge);
                    }
                    if let Some((alt_provider, alt_label)) = next_lyrics_alternative(app) {
                        ui.add_space(4.0);
                        if small_glass_chip(ui, &format!("Switch: {alt_label}"), false)
                            .on_hover_text(format!("Switch lyrics source to {}", alt_provider.label()))
                            .clicked()
                        {
                            app.actions.push(Action::SwitchLyricsSource(alt_provider));
                        }
                    }
                });
        });
    });
}

fn paint_cover_column(app: &mut App, ui: &mut egui::Ui, column: Rect) {
    let Some(now) = app.now_playing() else {
        return;
    };
    let side = column.width();
    let cover = Rect::from_min_size(column.min, vec2(side, side));
    let radius = 16.0;
    ui.painter().add(
        egui::epaint::Shadow {
            offset: [0, 22],
            blur: 56,
            spread: 0,
            color: Color32::from_black_alpha(150),
        }
        .as_shape(cover, radius),
    );
    widgets::playing_cover(
        ui,
        &theme::Palette::dark(),
        app.backend.art(),
        "adv-fullscreen-lyrics",
        now.art_url.as_deref().or(now.art_small.as_deref()),
        cover,
        radius,
    );
    // Subtle specular glass border around the album cover
    ui.painter().rect_stroke(
        cover,
        CornerRadius::same(radius as u8),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 58)),
        StrokeKind::Inside,
    );

    let text_rect = Rect::from_min_max(pos2(column.left(), cover.bottom() + 20.0), column.max);
    let mut text = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text.spacing_mut().item_spacing.y = 4.0;
    text.add(
        egui::Label::new(
            egui::RichText::new(&now.title)
                .font(theme::bold(24.0))
                .color(Color32::WHITE),
        )
        .truncate(),
    );
    text.add(
        egui::Label::new(
            egui::RichText::new(&now.subtitle)
                .font(theme::regular(15.0))
                .color(Color32::from_rgba_unmultiplied(230, 236, 245, 200)),
        )
        .truncate(),
    );
    if let Some(badge) = lyrics_attribution_badge(app) {
        text.add_space(8.0);
        text.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            paint_attribution_pill(ui, &badge);
            if let Some((alt_provider, alt_label)) = next_lyrics_alternative(app)
                && small_glass_chip(ui, &format!("Switch: {alt_label}"), false)
                    .on_hover_text(format!("Switch lyrics source to {}", alt_provider.label()))
                    .clicked()
            {
                app.actions.push(Action::SwitchLyricsSource(alt_provider));
            }
        });
    }
}

fn next_lyrics_alternative(
    app: &App,
) -> Option<(crate::lyrics_engine::LyricsProviderKind, &'static str)> {
    if app.lyrics_alternatives.len() <= 1 {
        return None;
    }
    let current = app
        .lyrics_lookup_report
        .as_ref()
        .and_then(|r| r.selected_provider);
    let cur_idx = current.and_then(|c| app.lyrics_alternatives.iter().position(|(p, _)| *p == c));
    let next_idx = match cur_idx {
        Some(i) => (i + 1) % app.lyrics_alternatives.len(),
        None => 0,
    };
    let next_provider = app.lyrics_alternatives[next_idx].0;
    if Some(next_provider) == current {
        return None;
    }
    let short = match next_provider {
        crate::lyrics_engine::LyricsProviderKind::Lrclib => "LRCLIB",
        crate::lyrics_engine::LyricsProviderKind::Netease => "NetEase",
        crate::lyrics_engine::LyricsProviderKind::CustomLrclib => "Custom",
        crate::lyrics_engine::LyricsProviderKind::SpotifySession => "Spotify",
        crate::lyrics_engine::LyricsProviderKind::LocalFiles => "Local",
        crate::lyrics_engine::LyricsProviderKind::UserEdits => "Edited",
    };
    Some((next_provider, short))
}

fn lyrics_attribution_badge(app: &App) -> Option<String> {
    let Loadable::Loaded(Some(rich)) = resolve_synced_lyrics(app) else {
        return None;
    };
    let badge = if let Some(report) = &app.lyrics_lookup_report {
        report.summary_badge()
    } else {
        let prec = match rich.precision {
            TimingPrecision::Syllable => "Syllable-synced",
            TimingPrecision::Word => "Word-synced",
            TimingPrecision::Line => "Line-synced",
            TimingPrecision::Plain => "Unsynced",
        };
        let src = match rich.source {
            LyricsSource::SpotifySession => "Spotify",
            LyricsSource::Lrclib => "LRCLIB",
            LyricsSource::Netease => "NetEase",
            LyricsSource::CustomLrclib => "Custom LRCLIB",
            LyricsSource::UserImport => "User Import",
            LyricsSource::LocalSidecarFile => "Local File",
            LyricsSource::LocalAudioTag => "Audio Tag",
            LyricsSource::SyntheticDemo => "Demo TTML",
            LyricsSource::Unknown => "",
        };
        if src.is_empty() {
            prec.to_string()
        } else {
            format!("{prec} · {src}")
        }
    };
    let total_off = app.total_lyrics_offset_ms();
    if total_off != 0 {
        Some(format!("{badge} · {}", format_lyrics_offset_secs(total_off)))
    } else {
        Some(badge)
    }
}

/// Formats a lyrics synchronization offset in seconds (e.g. `0.0s`, `-0.5s`, `+0.5s`).
pub fn format_lyrics_offset_secs(offset_ms: i32) -> String {
    if offset_ms == 0 {
        return "0.0s".into();
    }
    if offset_ms % 100 == 0 {
        format!("{:+.1}s", offset_ms as f32 / 1000.0)
    } else {
        format!("{:+.2}s", offset_ms as f32 / 1000.0)
    }
}

/// Accurate tooltip for a lyrics sync offset adjustment chip/button.
///
/// Matches [`SyncedLyrics::effective_position_ms`]: a positive offset advances
/// the effective lyric clock (`raw + offset`), so lyrics appear **earlier**;
/// a negative offset delays it, so lyrics appear **later**.
pub(crate) fn lyrics_offset_tooltip(delta_ms: i32) -> &'static str {
    match delta_ms {
        -500 => "Shift this track's lyrics later by 0.5s",
        -100 => "Shift this track's lyrics later by 0.1s",
        0 => "Reset this track's sync offset to 0.0s",
        100 => "Shift this track's lyrics earlier by 0.1s",
        500 => "Shift this track's lyrics earlier by 0.5s",
        d if d < 0 => "Shift this track's lyrics later",
        _ => "Shift this track's lyrics earlier",
    }
}

fn paint_attribution_pill(ui: &mut egui::Ui, label: &str) {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 24))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 48),
        ))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(label)
                    .font(theme::medium(11.0))
                    .color(Color32::from_rgba_unmultiplied(235, 242, 255, 225)),
            );
        });
}

fn paint_floating_media_controls(app: &mut App, ui: &mut egui::Ui, rect: Rect, pos_ms: u32) {
    let Some(now) = app.now_playing() else {
        return;
    };
    let album_tint = primary_album_tint(app);
    let play_hover = super::blend(album_tint, Color32::WHITE, 0.35);
    liquid_shader::paint_glass_surface(
        ui.painter(),
        rect,
        24.0,
        true,
        0.68,
        true,
        Some(album_tint),
    );
    let inner = rect.shrink2(vec2(18.0, 8.0));
    let mut bar = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    bar.spacing_mut().item_spacing.x = 12.0;

    if theme::icon_button(
        &mut bar,
        Icon::SkipBack,
        18.0,
        Color32::from_gray(220),
        Color32::WHITE,
        "Previous",
    )
    .clicked()
    {
        app.actions.push(Action::Previous);
    }
    let play_icon = if now.playing { Icon::Pause } else { Icon::Play };
    if theme::icon_button(
        &mut bar,
        play_icon,
        22.0,
        Color32::WHITE,
        play_hover,
        if now.playing { "Pause" } else { "Play" },
    )
    .clicked()
    {
        app.actions.push(Action::TogglePlay);
    }
    if theme::icon_button(
        &mut bar,
        Icon::SkipForward,
        18.0,
        Color32::from_gray(220),
        Color32::WHITE,
        "Next",
    )
    .clicked()
    {
        app.actions.push(Action::Next);
    }

    bar.add_space(6.0);
    bar.label(
        egui::RichText::new(format_mmss(pos_ms))
            .font(theme::regular(12.0))
            .color(Color32::from_gray(210)),
    );

    // Reserve exact room for the duration label plus the vertical separator,
    // mute button, and sleek volume slider on the right.
    let dur_text = format_mmss(now.duration_ms);
    let dur_color = Color32::from_gray(180);
    let dur_w = bar
        .painter()
        .layout_no_wrap(dur_text.clone(), theme::regular(12.0), dur_color)
        .size()
        .x
        + bar.spacing().item_spacing.x
        + 4.0;
    let vol_slider_w = 80.0;
    let vol_icon_w = 18.0 + theme::ICON_BUTTON_PAD;
    let sep_w = 1.0;
    let vol_section_w = sep_w + vol_icon_w + vol_slider_w + bar.spacing().item_spacing.x * 3.0;
    let remaining_w = (bar.available_width() - dur_w - vol_section_w).max(40.0);
    let (track_rect, track_resp) =
        bar.allocate_exact_size(vec2(remaining_w, 16.0), Sense::click_and_drag());
    let cy = track_rect.center().y;
    let rail = Rect::from_min_max(pos2(track_rect.left(), cy - 2.5), pos2(track_rect.right(), cy + 2.5));
    bar.painter()
        .rect_filled(rail, CornerRadius::same(3), Color32::from_rgba_unmultiplied(255, 255, 255, 45));
    let frac = if now.duration_ms > 0 {
        (pos_ms as f32 / now.duration_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let filled = Rect::from_min_max(rail.min, pos2(rail.left() + rail.width() * frac, rail.bottom()));
    bar.painter()
        .rect_filled(filled, CornerRadius::same(3), Color32::WHITE);
    if (track_resp.clicked() || track_resp.dragged())
        && now.duration_ms > 0
        && let Some(pointer) = track_resp.interact_pointer_pos()
    {
        let p = ((pointer.x - rail.left()) / rail.width().max(1.0)).clamp(0.0, 1.0);
        let seek_ms = (p * now.duration_ms as f32).round() as u32;
        app.lyrics_clock.seek(seek_ms, Instant::now());
        app.actions.push(Action::Seek(seek_ms));
    }

    bar.label(
        egui::RichText::new(dur_text)
            .font(theme::regular(12.0))
            .color(dur_color),
    );

    // Subtle translucent separator hairline between seek & volume controls.
    let (sep_rect, _) = bar.allocate_exact_size(vec2(1.0, 18.0), Sense::hover());
    bar.painter().rect_filled(
        sep_rect,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(255, 255, 255, 35),
    );

    let volume = now.volume_percent;
    let shown = match app.volume_preview {
        Some(fraction) => clamp_volume_percent(fraction),
        None => volume,
    };
    let adjustable = !app.soloist_waiting() && now.can_set_volume;
    let vol_controls = bar.add_enabled_ui(adjustable, |ui| {
        let icon = floating_volume_icon(shown);
        let vol_tip = if shown == 0 {
            gettext(app.locale, "Unmute")
        } else {
            gettext(app.locale, "Mute")
        };
        if theme::icon_button(
            ui,
            icon,
            18.0,
            Color32::from_gray(220),
            play_hover,
            &vol_tip,
        )
        .clicked()
        {
            app.actions.push(Action::ToggleMute);
        }

        let (vol_rect, vol_resp) =
            ui.allocate_exact_size(vec2(vol_slider_w, 16.0), Sense::click_and_drag());
        let vcy = vol_rect.center().y;
        let vrail = Rect::from_min_max(
            pos2(vol_rect.left(), vcy - 2.5),
            pos2(vol_rect.right(), vcy + 2.5),
        );
        ui.painter().rect_filled(
            vrail,
            CornerRadius::same(3),
            Color32::from_rgba_unmultiplied(255, 255, 255, 45),
        );
        let vfrac = (f32::from(shown) / 100.0).clamp(0.0, 1.0);
        let vfilled = Rect::from_min_max(
            vrail.min,
            pos2(vrail.left() + vrail.width() * vfrac, vrail.bottom()),
        );
        ui.painter()
            .rect_filled(vfilled, CornerRadius::same(3), Color32::WHITE);
        if vol_resp.hovered() || vol_resp.dragged() {
            let thumb_x = vrail.left() + vrail.width() * vfrac;
            ui.painter()
                .circle_filled(pos2(thumb_x, vcy), 5.0, Color32::WHITE);
        }

        if let Some(pointer) = vol_resp.interact_pointer_pos() {
            let p = ((pointer.x - vrail.left()) / vrail.width().max(1.0)).clamp(0.0, 1.0);
            if vol_resp.dragged() {
                app.volume_preview = Some(p);
                app.actions.push(Action::PreviewVolume(clamp_volume_percent(p)));
            } else if vol_resp.drag_stopped() || vol_resp.clicked() {
                app.volume_preview = None;
                app.actions.push(Action::SetVolume(clamp_volume_percent(p)));
            }
        }
        if vol_resp.hovered() {
            let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll_y.abs() > 0.5 {
                let delta = (scroll_y / 120.0) * 0.05;
                let base = app
                    .volume_preview
                    .unwrap_or_else(|| f32::from(shown) / 100.0);
                let next = (base + delta).clamp(0.0, 1.0);
                app.volume_preview = None;
                app.actions.push(Action::SetVolume(clamp_volume_percent(next)));
            }
        }
    });
    if !adjustable {
        bar.interact(
            vol_controls.response.rect,
            egui::Id::unique("adv-lyrics-volume-fixed"),
            Sense::hover(),
        )
        .on_hover_text(gettext(
            app.locale,
            "This device's volume can't be changed from Spotifast",
        ));
    }
}

fn inline_controls_card(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let mut changed = false;
    let card_frame = Frame::new()
        .fill(Color32::from_rgba_unmultiplied(16, 20, 28, 225))
        .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 45)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(12, 10));

    card_frame.show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .checkbox(&mut app.exp_prefs.lyrics.animated_background, "Animated BG")
                .changed();
            changed |= ui
                .checkbox(&mut app.exp_prefs.lyrics.show_romanization, "Romanization")
                .changed();
            changed |= ui
                .checkbox(&mut app.exp_prefs.lyrics.show_furigana, "Furigana")
                .changed();
            changed |= ui
                .checkbox(&mut app.exp_prefs.lyrics.low_power, "Low-Power (30 FPS)")
                .changed();
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("FPS:").size(12.0).color(Color32::from_gray(200)));
            for &fps in ALLOWED_FPS_CAPS {
                let selected = app.exp_prefs.lyrics.fps_cap == fps && !app.exp_prefs.lyrics.low_power;
                if small_glass_chip(ui, &fps.to_string(), selected).clicked() {
                    app.exp_prefs.lyrics.fps_cap = fps;
                    app.exp_prefs.lyrics.low_power = false;
                    changed = true;
                }
            }
        });
        if !compact {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Size").size(12.0).color(Color32::from_gray(200)));
                changed |= ui
                    .add(egui::Slider::new(&mut app.exp_prefs.lyrics.font_scale, 0.75..=1.5).show_value(false))
                    .changed();
                ui.label(egui::RichText::new("Spacing").size(12.0).color(Color32::from_gray(200)));
                changed |= ui
                    .add(egui::Slider::new(&mut app.exp_prefs.lyrics.line_spacing, 0.75..=1.6).show_value(false))
                    .changed();
                ui.label(egui::RichText::new("Dim").size(12.0).color(Color32::from_gray(200)));
                changed |= ui
                    .add(egui::Slider::new(&mut app.exp_prefs.lyrics.inactive_opacity, 0.15..=0.75).show_value(false))
                    .changed();
                ui.label(egui::RichText::new("Soft Blur").size(12.0).color(Color32::from_gray(200)));
                changed |= ui
                    .add(egui::Slider::new(&mut app.exp_prefs.lyrics.inactive_soft_blur, 0.0..=1.0).show_value(false))
                    .changed();
            });
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "Track sync: {}",
                    format_lyrics_offset_secs(app.lyrics_user_offset_ms)
                ))
                .size(12.0)
                .color(Color32::from_gray(210)),
            );
            if small_glass_chip(ui, "-0.5s", false)
                .on_hover_text(lyrics_offset_tooltip(-500))
                .clicked()
            {
                app.adjust_lyrics_offset(-500);
            }
            if small_glass_chip(ui, "-0.1s", false)
                .on_hover_text(lyrics_offset_tooltip(-100))
                .clicked()
            {
                app.adjust_lyrics_offset(-100);
            }
            if small_glass_chip(ui, "Reset", app.lyrics_user_offset_ms != 0)
                .on_hover_text(lyrics_offset_tooltip(0))
                .clicked()
            {
                app.set_lyrics_offset(0);
            }
            if small_glass_chip(ui, "+0.1s", false)
                .on_hover_text(lyrics_offset_tooltip(100))
                .clicked()
            {
                app.adjust_lyrics_offset(100);
            }
            if small_glass_chip(ui, "+0.5s", false)
                .on_hover_text(lyrics_offset_tooltip(500))
                .clicked()
            {
                app.adjust_lyrics_offset(500);
            }
            if let Some((alt_provider, alt_label)) = next_lyrics_alternative(app)
                && small_glass_chip(ui, &format!("Switch: {alt_label}"), false)
                    .on_hover_text(format!("Switch lyrics source to {}", alt_provider.label()))
                    .clicked()
            {
                app.actions.push(Action::SwitchLyricsSource(alt_provider));
            }
            if small_glass_chip(ui, "Import .ttml/.lrc…", false).clicked() {
                app.pick_and_import_lyrics_file(ui.ctx());
            }
        });
    });

    if changed {
        app.exp_prefs.lyrics.sanitize();
        app.save_experimental_prefs();
    }
}

/// Core karaoke list with spring-based scrolling, progressive word sweep,
/// background vocals, duets, instrumental interludes, furigana, romanization, and RTL.
/// Returns `true` if the scroll spring is currently moving.
fn render_karaoke_list(
    app: &mut App,
    ui: &mut egui::Ui,
    pos_ms: u32,
    is_fullscreen: bool,
) -> bool {
    let dark = theme::Palette::dark();
    let Some(now) = app.now_playing() else {
        widgets::empty_state(
            ui,
            &dark,
            Icon::Mic,
            &gettext(app.locale, "Nothing playing"),
            &gettext(app.locale, "Play a song to see its lyrics."),
        );
        return false;
    };

    let lyrics = match resolve_synced_lyrics(app) {
        Loadable::NotLoaded | Loadable::Loading => {
            widgets::loading_row(ui, &dark, app.locale);
            return false;
        }
        Loadable::Failed(err) => {
            theme::text(ui, format!("Couldn't fetch lyrics: {err}"), theme::regular(13.0), Color32::WHITE);
            ui.add_space(8.0);
            if theme::pill_button(ui, &dark, &gettext(app.locale, "Try again"), false).clicked() {
                app.actions.push(Action::RetryLyrics);
            }
            return false;
        }
        Loadable::Loaded(None) => {
            widgets::empty_state(
                ui,
                &dark,
                Icon::Mic,
                &gettext(app.locale, "No lyrics"),
                &gettext(app.locale, "Import a .ttml, .elrc, or .lrc file from Settings."),
            );
            return false;
        }
        Loadable::Loaded(Some(l)) if l.instrumental => {
            widgets::empty_state(
                ui,
                &dark,
                Icon::Music,
                &gettext(app.locale, "Instrumental"),
                &gettext(app.locale, "No timed lyrics for this track."),
            );
            return false;
        }
        Loadable::Loaded(Some(l)) => l,
    };

    let prefs = app.exp_prefs.lyrics.clone();
    let offset_ms = app.total_lyrics_offset_ms();
    let effective_pos = lyrics.effective_position_ms(pos_ms, offset_ms);
    let primary_active = lyrics.active_line_at(pos_ms, offset_ms);
    let active_set = lyrics.active_lines_at(pos_ms, offset_ms);
    let active_interlude = lyrics.active_interlude_at(pos_ms, offset_ms);

    let spring = if is_fullscreen {
        &mut app.lyrics_spring_fullscreen
    } else {
        &mut app.lyrics_spring_sidebar
    };
    spring.reset_for_track(&now.uri);

    let viewport = ui.available_rect_before_wrap();
    let manual_scroll = ui.rect_contains_pointer(viewport)
        && ui.input(|i| {
            i.smooth_scroll_delta.y != 0.0 || (i.pointer.primary_down() && i.pointer.delta().y != 0.0)
        });
    if manual_scroll && app.lyrics_following {
        app.actions.push(Action::PauseLyricsFollow);
    }

    // Quantized base font size (multiples of 2 pt) so the font atlas stays compact (#954),
    // scaling proportionally from compact sidebars up to 1440p/4K widescreen displays.
    let raw_size = if is_fullscreen {
        ((ui.available_width() * 0.045).clamp(24.0, 44.0) * prefs.font_scale).clamp(20.0, 56.0)
    } else {
        ((ui.available_width() * 0.048).clamp(17.0, 24.0) * prefs.font_scale).clamp(15.0, 32.0)
    };
    let base_size = (raw_size * 0.5).round() * 2.0;
    let gap = (if is_fullscreen { 24.0 } else { 14.0 }) * prefs.line_spacing;
    let top_pad = if lyrics.precision != TimingPrecision::Plain {
        (viewport.height() * 0.30).max(24.0)
    } else {
        16.0
    };

    let scroll_salt = if is_fullscreen {
        ("adv-lyrics-full", &now.uri)
    } else {
        ("adv-lyrics-side", &now.uri)
    };

    let mut target_scroll_y: Option<f32> = None;
    let current_scroll_y = spring.current_y;

    let mut area = egui::ScrollArea::vertical()
        .id_salt(scroll_salt)
        .auto_shrink([false, false]);
    if app.lyrics_following && !manual_scroll && spring.initialized {
        area = area.vertical_scroll_offset(current_scroll_y);
    }

    ui.spacing_mut().scroll.fade.strength = 0.0;
    let visible = window_is_visible(app, ui.ctx());
    let mut clicked_seek: Option<u32> = None;
    let out = area.show(ui, |ui| {
        let content_top = ui.cursor().top();
        ui.add_space(top_pad);

        // Intro interlude indicator (pulsing dots) before first lyric
        if let Some((inter, prog)) = active_interlude
            && primary_active.is_none()
        {
            paint_interlude_dots(ui, prog, inter.end_ms.saturating_sub(inter.start_ms));
            ui.add_space(gap * 0.8);
        }

        for (idx, line) in lyrics.lines.iter().enumerate() {
            let is_active = active_set.contains(&idx);
            let is_primary = primary_active == Some(idx);
            let dist = primary_active
                .map(|a| (idx as isize - a as isize).unsigned_abs())
                .unwrap_or(idx);

            let line_top = ui.cursor().top();
            let resp = paint_lyric_line(
                ui,
                line,
                idx,
                &now.uri,
                effective_pos,
                is_active,
                dist,
                base_size,
                &prefs,
                app.palette.accent,
                viewport,
                visible,
            );
            if is_primary {
                let line_center_rel = (line_top + resp.rect.height() * 0.5) - content_top;
                target_scroll_y = Some((line_center_rel - viewport.height() * 0.33).max(0.0));
            }
            if lyrics.precision != TimingPrecision::Plain
                && resp.clicked()
                && let Some(start) = line.start_ms
            {
                clicked_seek = Some(lyrics.raw_seek_position_ms(start, offset_ms));
            }

            // Show mid-song instrumental interlude pulsing dots right below the finished line.
            if is_primary
                && let Some((inter, prog)) = active_interlude
                && line.end_ms.is_some_and(|e| inter.start_ms >= e.saturating_sub(250))
            {
                ui.add_space(gap * 0.45);
                paint_interlude_dots(ui, prog, inter.end_ms.saturating_sub(inter.start_ms));
            }

            ui.add_space(if line.role == VocalRole::Background {
                gap * 0.55
            } else {
                gap
            });
        }

        ui.add_space(viewport.height() * 0.55);
    });

    if let Some(seek_ms) = clicked_seek {
        app.lyrics_clock.seek(seek_ms, Instant::now());
        app.actions.push(Action::Seek(seek_ms));
        app.actions.push(Action::FollowLyrics);
    }

    let spring = if is_fullscreen {
        &mut app.lyrics_spring_fullscreen
    } else {
        &mut app.lyrics_spring_sidebar
    };
    if !visible {
        false
    } else if !app.lyrics_following || manual_scroll {
        spring.current_y = out.state.clamped_offset().y;
        spring.velocity = 0.0;
        spring.initialized = true;
        false
    } else if let Some(target) = target_scroll_y {
        let (_, moving) =
            spring.step(target, ui.ctx().input(|i| i.time), crate::motion::reduced(ui.ctx()));
        moving
    } else {
        false
    }
}

/// Paints a single lyric line with progressive word/syllable sweep (when real word timing
/// is present), furigana, romanization, duet alignment, background vocal styling, and
/// optical depth attenuation.
#[allow(clippy::too_many_arguments)]
fn paint_lyric_line(
    ui: &mut egui::Ui,
    line: &LyricLine,
    idx: usize,
    track_uri: &str,
    pos_ms: u32,
    is_active: bool,
    distance: usize,
    base_size: f32,
    prefs: &AdvancedLyricsPrefs,
    accent: Color32,
    viewport: Rect,
    visible: bool,
) -> egui::Response {
    // When minimized/occluded, skip egui bool animations so zero rapid repaints are requested.
    let lit = if !visible {
        if is_active { 1.0 } else { 0.0 }
    } else {
        ui.ctx().animate_bool_with_time(
            Id::unique("adv-lyric-lit").with((track_uri, idx)),
            is_active,
            crate::motion::seconds(ui.ctx(), 0.24),
        )
    };

    // Distance-based soft optical attenuation for inactive lines
    let dist_falloff = (1.0 - (distance as f32 * 0.14 * prefs.inactive_soft_blur)).clamp(0.32, 1.0);
    let inactive_alpha = (prefs.inactive_opacity * dist_falloff).clamp(0.10, 0.85);
    let target_alpha = inactive_alpha + (1.0 - inactive_alpha) * lit;
    // Animate final opacity smoothly so neighboring lines never snap brightness in 1 frame
    // when the primary active line advances and distance falloff shifts.
    let effective_alpha = if !visible {
        target_alpha
    } else {
        ui.ctx().animate_value_with_time(
            Id::unique("adv-lyric-alpha").with((track_uri, idx)),
            target_alpha,
            crate::motion::seconds(ui.ctx(), 0.24),
        )
    };

    let is_bg = line.role == VocalRole::Background;
    // Keep font size quantized cleanly (background lines 0.76x, lead lines 1.0x)
    let line_font_size = if is_bg {
        ((base_size * 0.76) * 0.5).round() * 2.0
    } else {
        base_size
    };
    let font = if is_bg {
        theme::semibold(line_font_size)
    } else {
        theme::bold(line_font_size)
    };

    let avail_w = ui.available_width().max(80.0);
    let right_aligned = line.is_rtl || line.duet == DuetSide::Right;
    let align = if right_aligned {
        Align::Max
    } else {
        Align::Min
    };

    // Edge fade near top/bottom of scroll viewport
    let approx_y = ui.cursor().top() + line_font_size * 0.6;
    let edge = ((approx_y - viewport.top()).min(viewport.bottom() - approx_y) / (base_size * 2.2))
        .clamp(0.0, 1.0);
    let edge_smooth = edge * edge * (3.0 - 2.0 * edge);

    ui.scope(|ui| {
        ui.multiply_opacity(edge_smooth);
        ui.with_layout(Layout::top_down(align), |ui| {
            // Optional Japanese Furigana spans above Kanji
            let show_furi = prefs.show_furigana && !line.furigana.is_empty();
            let main_resp = if line.has_word_timing() && !line.is_rtl && !show_furi {
                paint_word_synced_line(
                    ui,
                    &line.words,
                    pos_ms,
                    lit,
                    effective_alpha,
                    prefs.inactive_soft_blur,
                    font.clone(),
                    avail_w,
                    right_aligned,
                    accent,
                )
            } else if show_furi {
                paint_furigana_line(
                    ui,
                    line,
                    effective_alpha,
                    lit,
                    line_font_size,
                    avail_w,
                    right_aligned,
                )
            } else {
                paint_line_synced_text(
                    ui,
                    &line.text,
                    font,
                    effective_alpha,
                    avail_w,
                    right_aligned,
                )
            };

            // Optional Romanization subtitle underneath
            if prefs.show_romanization
                && let Some(roman) = &line.romanized
            {
                let rom_size = ((line_font_size * 0.46).clamp(11.0, 17.0) * 0.5).round() * 2.0;
                let rom_alpha = ((effective_alpha * 0.78) * 255.0).round() as u8;
                let rom_color = Color32::from_rgba_unmultiplied(220, 230, 245, rom_alpha);
                ui.add_space(2.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(roman)
                            .font(theme::regular(rom_size))
                            .color(rom_color),
                    )
                    .wrap(),
                );
            }

            if let Some(trans) = &line.translation {
                let tr_size = ((line_font_size * 0.44).clamp(11.0, 16.0) * 0.5).round() * 2.0;
                let tr_alpha = ((effective_alpha * 0.65) * 255.0).round() as u8;
                ui.add_space(1.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(trans)
                            .font(theme::regular(tr_size))
                            .color(Color32::from_rgba_unmultiplied(195, 212, 232, tr_alpha)),
                    )
                    .wrap(),
                );
            }

            main_resp
        })
        .inner
    })
    .inner
}

/// Paints progressive horizontal sweep highlighting across genuine word/syllable timestamps.
#[allow(clippy::too_many_arguments)]
fn paint_word_synced_line(
    ui: &mut egui::Ui,
    words: &[LyricWord],
    pos_ms: u32,
    lit: f32,
    base_alpha: f32,
    soft_blur: f32,
    font: egui::FontId,
    avail_w: f32,
    right_aligned: bool,
    accent: Color32,
) -> egui::Response {
    // Pre-layout each word once in quiet unlit color to compute clean wrapped rows.
    let unlit_alpha = ((base_alpha * (0.58 + 0.14 * lit)).clamp(0.12, 0.72) * 255.0).round() as u8;
    let unlit_color = Color32::from_rgba_unmultiplied(255, 255, 255, unlit_alpha);
    let bright_color = Color32::WHITE;
    let glow_color = Color32::from_rgba_unmultiplied(
        accent.r().saturating_add(90),
        accent.g().saturating_add(90),
        accent.b().saturating_add(90),
        (52.0 * lit) as u8,
    );

    let space_w = ui
        .painter()
        .layout_no_wrap(" ".to_string(), font.clone(), unlit_color)
        .size()
        .x
        .max(4.0);

    struct LaidWord {
        galley_dim: std::sync::Arc<egui::Galley>,
        galley_lit: std::sync::Arc<egui::Galley>,
        progress: f32,
        trailing_space: bool,
        width: f32,
        height: f32,
    }

    let mut rows: Vec<(Vec<LaidWord>, f32, f32)> = vec![(Vec::new(), 0.0, 0.0)];
    for (idx, w) in words.iter().enumerate() {
        // Lay out with `Color32::PLACEHOLDER` so `painter.galley(..., color)` applies
        // translucent glow, feathered leading-edge, and halo colors instead of baked opaque white.
        let g_dim = ui
            .painter()
            .layout_no_wrap(w.text.clone(), font.clone(), Color32::PLACEHOLDER);
        let g_lit = ui
            .painter()
            .layout_no_wrap(w.text.clone(), font.clone(), Color32::PLACEHOLDER);
        let sz = g_dim.size();
        let has_sp = w.trailing_space && idx + 1 < words.len();
        let extra = if has_sp { space_w } else { 0.0 };

        let cur = rows.last_mut().unwrap();
        if !cur.0.is_empty() && cur.1 + sz.x > avail_w {
            rows.push((Vec::new(), 0.0, 0.0));
        }
        let cur = rows.last_mut().unwrap();
        cur.0.push(LaidWord {
            galley_dim: g_dim,
            galley_lit: g_lit,
            progress: w.progress_at(pos_ms),
            trailing_space: has_sp,
            width: sz.x,
            height: sz.y,
        });
        cur.1 += sz.x + extra;
        cur.2 = cur.2.max(sz.y);
    }

    let row_gap = 4.0;
    let total_h: f32 = rows
        .iter()
        .enumerate()
        .map(|(i, (_, _, h))| *h + if i > 0 { row_gap } else { 0.0 })
        .sum::<f32>()
        .max(font.size);
    let total_w = avail_w;

    let (rect, resp) = ui.allocate_exact_size(vec2(total_w, total_h + 4.0), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(
            rect.expand2(vec2(10.0, 4.0)),
            CornerRadius::same(10),
            Color32::from_rgba_unmultiplied(255, 255, 255, 16),
        );
    }

    let mut y = rect.top() + 2.0;
    for (row_words, row_w, row_h) in rows {
        let mut x = if right_aligned {
            (rect.right() - row_w).max(rect.left())
        } else {
            rect.left()
        };
        for lw in row_words {
            // Subtle Apple Music-style active-word upward lift (`-2.2 px` while singing)
            let lift = if lit > 0.05 && lw.progress > 0.0 && lw.progress < 1.0 {
                -2.2 * (lw.progress * std::f32::consts::PI).sin() * lit
            } else {
                0.0
            };
            let pos = pos2(x, y + lift);

            // Soft optical bloom / depth blur layer for inactive lines when `soft_blur > 0`
            if lit < 0.25 && soft_blur > 0.15 {
                let halo_a = ((unlit_alpha as f32 * 0.22 * soft_blur) as u8).max(4);
                let halo = Color32::from_rgba_unmultiplied(255, 255, 255, halo_a);
                painter.galley(pos + vec2(0.8 * soft_blur, 0.0), lw.galley_dim.clone(), halo);
                painter.galley(pos - vec2(0.8 * soft_blur, 0.0), lw.galley_dim.clone(), halo);
            }

            // Base unlit word
            painter.galley(pos, lw.galley_dim, unlit_color);

            // Progressive illuminated sweep with soft 3-band feathered leading edge
            if lw.progress > 0.001 && lit > 0.02 {
                let sweep_w = (lw.width * lw.progress).clamp(0.0, lw.width);
                let feather = if lw.progress < 0.995 {
                    (lw.width * 0.14).clamp(6.0, 18.0)
                } else {
                    0.0
                };
                let core_w = (sweep_w - feather * 0.45).max(0.0);
                let clip_core = Rect::from_min_size(
                    pos2(x - 1.0, y - 6.0),
                    vec2(core_w + 1.5, lw.height + 12.0),
                )
                .intersect(painter.clip_rect());

                // Soft ambient radiant bloom behind actively illuminated glyphs
                if glow_color.a() > 0 {
                    painter.with_clip_rect(clip_core).galley(
                        pos + vec2(0.0, 0.9),
                        lw.galley_lit.clone(),
                        glow_color,
                    );
                    painter.with_clip_rect(clip_core).galley(
                        pos - vec2(0.0, 0.5),
                        lw.galley_lit.clone(),
                        Color32::from_rgba_unmultiplied(
                            glow_color.r(),
                            glow_color.g(),
                            glow_color.b(),
                            glow_color.a() / 2,
                        ),
                    );
                }
                painter
                    .with_clip_rect(clip_core)
                    .galley(pos, lw.galley_lit.clone(), bright_color);

                // Feathered leading-edge gradient bands for liquid Apple Music light glide
                if feather > 0.5 && core_w < lw.width {
                    let mid_clip = Rect::from_min_size(
                        pos2(x + core_w, y - 6.0),
                        vec2(feather * 0.55, lw.height + 12.0),
                    )
                    .intersect(painter.clip_rect());
                    let tip_clip = Rect::from_min_size(
                        pos2(x + core_w + feather * 0.55, y - 6.0),
                        vec2(feather * 0.55, lw.height + 12.0),
                    )
                    .intersect(painter.clip_rect());
                    painter.with_clip_rect(mid_clip).galley(
                        pos,
                        lw.galley_lit.clone(),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 200),
                    );
                    painter.with_clip_rect(tip_clip).galley(
                        pos,
                        lw.galley_lit,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 115),
                    );
                }
            }

            x += lw.width + if lw.trailing_space { space_w } else { 0.0 };
        }
        y += row_h + row_gap;
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[allow(clippy::too_many_arguments)]
fn paint_line_synced_text(
    ui: &mut egui::Ui,
    text: &str,
    font: egui::FontId,
    alpha: f32,
    avail_w: f32,
    right_aligned: bool,
) -> egui::Response {
    let color = Color32::from_rgba_unmultiplied(255, 255, 255, (alpha * 255.0).round() as u8);
    let galley = crate::bidi::layout(ui.painter(), text, font, color, avail_w, usize::MAX, None);
    let size = galley.size();
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, size.y + 2.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.expand2(vec2(10.0, 4.0)),
            CornerRadius::same(10),
            Color32::from_rgba_unmultiplied(255, 255, 255, 16),
        );
    }
    let pos = if right_aligned {
        pos2((rect.right() - size.x).max(rect.left()), rect.top())
    } else {
        rect.left_top()
    };
    ui.painter().galley(pos, galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_furigana_line(
    ui: &mut egui::Ui,
    line: &LyricLine,
    alpha: f32,
    lit: f32,
    base_size: f32,
    avail_w: f32,
    right_aligned: bool,
) -> egui::Response {
    let main_color = Color32::from_rgba_unmultiplied(255, 255, 255, (alpha * 255.0).round() as u8);
    let furi_size = ((base_size * 0.42).clamp(9.0, 14.0) * 0.5).round() * 2.0;
    let furi_color = Color32::from_rgba_unmultiplied(
        220,
        235,
        255,
        ((alpha * (0.72 + 0.22 * lit)) * 255.0).round() as u8,
    );
    let main_font = theme::bold(base_size);
    let furi_font = theme::regular(furi_size);

    let mut total_w = 0.0f32;
    let mut laid = Vec::with_capacity(line.furigana.len());
    for span in &line.furigana {
        let g_main = ui
            .painter()
            .layout_no_wrap(span.surface.clone(), main_font.clone(), main_color);
        let g_furi = span
            .reading
            .as_ref()
            .map(|r| ui.painter().layout_no_wrap(r.clone(), furi_font.clone(), furi_color));
        let w = g_main
            .size()
            .x
            .max(g_furi.as_ref().map_or(0.0, |g| g.size().x));
        total_w += w;
        laid.push((g_main, g_furi, w));
    }

    let row_h = furi_size + 3.0 + base_size * 1.25;
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, row_h), Sense::click());
    let mut x = if right_aligned {
        (rect.right() - total_w).max(rect.left())
    } else {
        rect.left()
    };

    for (g_main, g_furi, w) in laid {
        if let Some(gf) = g_furi {
            let fx = x + (w - gf.size().x) * 0.5;
            ui.painter().galley(pos2(fx, rect.top()), gf, furi_color);
        }
        let mx = x + (w - g_main.size().x) * 0.5;
        ui.painter()
            .galley(pos2(mx, rect.top() + furi_size + 2.0), g_main, main_color);
        x += w;
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Three Apple Music-style pulsing dots indicating an instrumental interlude.
fn paint_interlude_dots(ui: &mut egui::Ui, progress: f32, _duration_ms: u32) {
    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 22.0), Sense::hover());
    let p = ui.painter();
    for i in 0..3 {
        let seg_start = i as f32 / 3.0;
        let seg_end = (i + 1) as f32 / 3.0;
        let local = ((progress - seg_start) / (seg_end - seg_start)).clamp(0.0, 1.0);
        let radius = 4.2 + 2.2 * local;
        let alpha = (75.0 + 180.0 * local).round() as u8;
        let center = pos2(rect.left() + 12.0 + i as f32 * 18.0, rect.center().y);
        p.circle_filled(center, radius, Color32::from_rgba_unmultiplied(255, 255, 255, alpha));
    }
}

fn small_glass_chip(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let fill = if active {
        Color32::from_rgba_unmultiplied(255, 255, 255, 58)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 22)
    };
    let stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(255, 255, 255, if active { 120 } else { 42 }),
    );
    ui.add(
        egui::Button::new(
            egui::RichText::new(label)
                .font(theme::semibold(11.5))
                .color(Color32::WHITE),
        )
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(12)),
    )
}

fn format_mmss(ms: u32) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Requests the next animation frame ONLY when the window is visible, playing (or
/// spring/color crossfade settling), and enforces the user's exact 30/60/120/144/240 FPS
/// cap via [`crate::ui::frame_pacer::FramePacer`]. Releases any elevated Windows timer
/// resolution and emits ZERO repaints when minimized, hidden, occluded, or paused.
fn schedule_animation_frame(app: &mut App, ctx: &egui::Context, playing: bool, transition_active: bool) {
    if !window_is_visible(app, ctx) {
        app.frame_pacer.idle();
        return;
    }
    let reduced = crate::motion::reduced(ctx);
    let active_motion =
        (playing && (app.exp_prefs.lyrics.animated_background || matches!(&app.synced_lyrics, Loadable::Loaded(Some(l)) if l.has_word_sync())))
            || transition_active;
    if !active_motion || reduced {
        app.frame_pacer.idle();
        // Still wake at the exact next line boundary if paused-animation or line-only lyrics are playing.
        if playing
            && let Loadable::Loaded(Some(rich)) = resolve_synced_lyrics(app)
        {
            let now_ms = app.lyrics_clock.position_at(Instant::now());
            let eff = rich.effective_position_ms(now_ms, app.total_lyrics_offset_ms());
            if let Some(next_ms) = rich
                .lines
                .iter()
                .filter_map(|l| l.start_ms)
                .find(|&s| s > eff)
            {
                ctx.request_repaint_after(std::time::Duration::from_millis(u64::from(
                    next_ms - eff,
                )));
            }
        }
        return;
    }

    let fps = app.exp_prefs.lyrics.effective_fps();
    let screen_hz = app.screen_hz;
    app.frame_pacer.request_frame(ctx, fps, screen_hz);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_scroll_converges_smoothly_without_nan_or_negative() {
        let mut s = SpringScrollState::default();
        let (y0, moving0) = s.step(100.0, 0.0, false);
        assert_eq!(y0, 100.0);
        assert!(!moving0);

        let mut t = 0.0;
        let mut last_y = y0;
        for _ in 0..90 {
            t += 1.0 / 60.0;
            let (y, _) = s.step(420.0, t, false);
            assert!(y.is_finite() && y >= 0.0);
            last_y = y;
        }
        assert!((last_y - 420.0).abs() < 3.0, "spring should converge near 420, got {last_y}");
    }

    #[test]
    fn spring_scroll_reduced_motion_snaps_immediately() {
        let mut s = SpringScrollState::default();
        s.step(10.0, 0.0, false);
        let (y, moving) = s.step(600.0, 0.016, true);
        assert_eq!(y, 600.0);
        assert!(!moving);
    }

    #[test]
    fn offset_tooltips_match_effective_position_direction() {
        let rich = crate::lyrics_engine::synthetic_demo_karaoke_lyrics();
        // Line 0 starts at 8_000 ms.
        // With -500 ms offset, at raw 8_000 ms effective pos is 7_500 -> line 0 has NOT started yet (lyrics appear LATER).
        assert_eq!(rich.effective_position_ms(8_000, -500), 7_500);
        assert_eq!(rich.active_line_at(8_000, -500), None);
        assert!(lyrics_offset_tooltip(-500).contains("later"));
        assert!(lyrics_offset_tooltip(-100).contains("later"));

        // With +500 ms offset, at raw 7_500 ms effective pos is 8_000 -> line 0 IS active (lyrics appear EARLIER).
        assert_eq!(rich.effective_position_ms(7_500, 500), 8_000);
        assert_eq!(rich.active_line_at(7_500, 500), Some(0));
        assert!(lyrics_offset_tooltip(500).contains("earlier"));
        assert!(lyrics_offset_tooltip(100).contains("earlier"));

        assert!(lyrics_offset_tooltip(0).contains("Reset"));
    }

    #[test]
    fn format_lyrics_offset_secs_formats_signed_seconds() {
        assert_eq!(format_lyrics_offset_secs(0), "0.0s");
        assert_eq!(format_lyrics_offset_secs(-500), "-0.5s");
        assert_eq!(format_lyrics_offset_secs(500), "+0.5s");
        assert_eq!(format_lyrics_offset_secs(-150), "-0.15s");
    }

    #[test]
    fn primary_album_tint_uses_blue_album_color_and_falls_back_when_empty() {
        let mut animator = liquid_shader::AlbumColorAnimator::default();
        let fallback_green = Color32::from_rgb(0x1E, 0xD7, 0x60);
        // Without extracted artwork colors or now_playing_tint, fall back to palette accent.
        assert_eq!(
            primary_album_tint_from(&animator, None, fallback_green),
            fallback_green
        );

        // If only now_playing_tint is available, prefer it over fallback green.
        let cover_purple = Color32::from_rgb(130, 80, 220);
        assert_eq!(
            primary_album_tint_from(&animator, Some(cover_purple), fallback_green),
            cover_purple
        );

        // With a blue album cover loaded into AlbumColorAnimator, tint must be distinctly blue.
        animator.set_target_palette("track:blue", Some(&[[24, 110, 245]]), fallback_green, true);
        for i in 0..120 {
            animator.step(i as f64 * (1.0 / 60.0), false, false);
        }
        let tint = primary_album_tint_from(&animator, None, fallback_green);
        assert!(
            tint.b() > tint.g() && tint.b() > tint.r(),
            "expected blue tint for blue album cover, got {tint:?}"
        );
    }

    #[test]
    fn primary_album_tint_prefers_vibrant_secondary_over_dull_olive() {
        let mut animator = liquid_shader::AlbumColorAnimator::default();
        let fallback_green = Color32::from_rgb(0x1E, 0xD7, 0x60);
        animator.set_target_palette(
            "track:school-days",
            Some(&[
                [72, 74, 58],   // dull greyish-olive background
                [24, 96, 218],  // bright sapphire-blue focal butterfly
                [52, 54, 48],   // shadow grey
            ]),
            fallback_green,
            true,
        );
        for i in 0..120 {
            animator.step(i as f64 * (1.0 / 60.0), false, false);
        }
        let tint = primary_album_tint_from(&animator, None, fallback_green);
        assert!(
            tint.b() > tint.r() + 40 && tint.b() > tint.g() + 20,
            "expected sapphire blue tint instead of olive-grey, got {tint:?}"
        );
    }

    #[test]
    fn floating_volume_icon_and_clamping_match_player_bar_semantics() {
        assert_eq!(clamp_volume_percent(-0.5), 0);
        assert_eq!(clamp_volume_percent(0.0), 0);
        assert_eq!(clamp_volume_percent(0.334), 33);
        assert_eq!(clamp_volume_percent(0.666), 67);
        assert_eq!(clamp_volume_percent(1.4), 100);

        assert_eq!(floating_volume_icon(0), Icon::VolumeX);
        assert_eq!(floating_volume_icon(1), Icon::Volume);
        assert_eq!(floating_volume_icon(33), Icon::Volume);
        assert_eq!(floating_volume_icon(34), Icon::Volume1);
        assert_eq!(floating_volume_icon(66), Icon::Volume1);
        assert_eq!(floating_volume_icon(67), Icon::Volume2);
        assert_eq!(floating_volume_icon(100), Icon::Volume2);
    }
}
