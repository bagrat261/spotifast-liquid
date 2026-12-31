//! Optional native Apple Music-inspired synchronized karaoke lyrics renderer (Phase 0.3).
//!
//! Preserves Spotifast's existing classic lyrics modes untouched when `prefs.lyrics.enabled == false`.
//! Features:
//! - Progressive horizontal word-by-word & syllable-by-syllable sweep highlighting
//!   (ONLY when source provides real word/syllable timing; smooth line emphasis otherwise).
//! - Critically/lightly damped spring scrolling physics with manual-scroll override & Follow pill.
//! - GPU-accelerated fluid animated album-art shader background (`ui::liquid_shader`) + MilkDrop compat.
//! - Fullscreen side-by-side, edge-to-edge Cinema mode, and embedded center stage.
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
use crate::experimental_prefs::{ALLOWED_FPS_CAPS, AdvancedLyricsPrefs, StageControlsPlacement};
use crate::i18n::gettext;
use crate::lyrics_engine::{
    AttemptStatus, DuetSide, LyricLine, LyricWord, LyricsLookupReport, LyricsSource, SyncedLyrics,
    TimingPrecision, VocalRole, timed_words_at,
};
use crate::model::{Action, Loadable, Page};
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
            Loadable::Loaded(Some(basic)) => {
                Loadable::Loaded(Some(SyncedLyrics::from_basic(basic, LyricsSource::Unknown)))
            }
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
    primary_album_tint_from(
        &app.album_colors,
        app.now_playing_tint(),
        app.palette.accent,
    )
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
fn prepare_playback_and_colors(
    app: &mut App,
    ctx: &egui::Context,
    dark: bool,
) -> (u32, bool, bool) {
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

    app.lyrics_clock
        .sync_frame(&uri, pos_ms, dur_ms, playing, now_inst);
    let interp_pos = app.lyrics_clock.position_at(now_inst);

    // Reuse the once-per-frame sync from `ui::show` so `album_colors.step` never
    // runs twice in one frame; still sync directly in standalone unit tests.
    let colors_moving = crate::ui::liquid_glass::sync_album_colors_if_needed(app, ctx, dark);

    (interp_pos, playing, colors_moving)
}

mod panels;
pub use panels::side_panel;

pub fn embedded(app: &mut App, ui: &mut egui::Ui) {
    let glass = super::liquid_glass::is_enabled(app);
    let track_tint = (!glass)
        .then(|| super::liquid_glass::active_track_tint(app, ui.ctx()))
        .flatten();
    let right_panel_visible = app.show_queue_panel || app.show_friends_panel;
    let frame = if glass {
        Frame::new()
            .fill(Color32::TRANSPARENT)
            .outer_margin(super::liquid_glass::glass_central_outer_margin(
                app.settings.sidebar_visible,
                right_panel_visible,
            ))
            .inner_margin(Margin::symmetric(6, 4))
    } else {
        Frame::new().fill(app.palette.window)
    };
    egui::CentralPanel::default()
        .frame(frame)
        .show(ui, |ui| {
            let rect = ui.max_rect();
            if glass {
                super::liquid_glass::paint_panel_chrome(app, ui, rect.expand2(vec2(6.0, 4.0)));
            } else if let Some(track_tint) = track_tint {
                super::liquid_glass::paint_central_track_gradient(ui, rect, &app.palette, track_tint);
            }
            super::topbar::show(app, ui);
            let area = ui.available_rect_before_wrap().shrink(6.0);
            let mut content = ui.new_child(UiBuilder::new().max_rect(area));
            content.shrink_clip_rect(area);
            stage(app, &mut content, false);
        });
}

pub fn fullscreen(app: &mut App, ui: &mut egui::Ui) {
    if !app.exp_prefs.stage_active() {
        panels::fullscreen(app, ui);
        return;
    }
    egui::CentralPanel::default()
        .frame(Frame::new().fill(theme::Palette::dark().window))
        .show(ui, |ui| stage(app, ui, true));
}

/// Computes the GPU fluid backdrop parameters for the Liquid Stage surface.
///
/// When embedded inside the main window with Liquid Glass enabled (`!full && glass`),
/// returns `None` so the stage inherits the CentralPanel's translucent glass chrome
/// over the shared window backdrop seamlessly (matching the sidebar, topbar, player bar,
/// and classic lyrics side panel with zero opaque black seam).
/// In fullscreen (or non-glass fallback), uses the exact same luminous fluid shader
/// parameters as `panels::fullscreen`.
pub(crate) fn stage_backdrop_params(
    prefs: &AdvancedLyricsPrefs,
    glass_enabled: bool,
    full: bool,
    colors: [[f32; 3]; 4],
    time_sec: f32,
) -> Option<FluidShaderParams> {
    if !full && glass_enabled {
        return None;
    }
    if !prefs.animated_background {
        return None;
    }
    Some(FluidShaderParams {
        colors,
        time_sec,
        mode: if prefs.oled_mode { 3.0 } else { 0.0 },
        warp: if prefs.low_power { 0.35 } else { 0.85 },
        brightness: 0.78,
        frost: 0.68,
    })
}

const FULLSCREEN_CHROME_IDLE_SECS: f64 = 2.5;
const FULLSCREEN_CHROME_STATE_ID: &str = "adv-lyrics-fullscreen-chrome-state";
const FULLSCREEN_CHROME_ALPHA_ID: &str = "adv-lyrics-fullscreen-chrome-alpha";

#[derive(Clone, Copy, Debug)]
struct FullscreenChromeIdleState {
    last_pointer: Option<egui::Pos2>,
    last_activity: f64,
    last_alpha: f32,
}

/// Returns the latest computed fullscreen chrome opacity (`0.0..=1.0`) so window
/// caption buttons fade in sync with the fullscreen karaoke header and capsule.
pub(crate) fn fullscreen_chrome_alpha(ctx: &egui::Context) -> f32 {
    ctx.data(|d| {
        d.get_temp::<FullscreenChromeIdleState>(Id::unique(FULLSCREEN_CHROME_STATE_ID))
            .map(|s| s.last_alpha)
            .unwrap_or(1.0)
    })
}

/// Computes the smoothly animated opacity (`0.0..=1.0`) of fullscreen karaoke
/// chrome (header bar, window buttons, bottom capsule): automatically fades out
/// after `2.5s` of pointer inactivity and reappears immediately when the cursor
/// moves, hovers over interactive chrome, or a settings popup/dialog is open.
pub(super) fn fullscreen_chrome_opacity(
    app: &App,
    ctx: &egui::Context,
    keep_visible: bool,
    interactive_zones: &[Rect],
) -> f32 {
    let (now, pointer_pos, had_interaction) = ctx.input(|i| {
        let pos = i.pointer.hover_pos().or(i.pointer.interact_pos());
        let active = i.pointer.any_down()
            || i.pointer.any_released()
            || i.smooth_scroll_delta.length_sq() > 0.25
            || !i.keys_down.is_empty();
        (i.time, pos, active)
    });

    let hovering_chrome = pointer_pos
        .is_some_and(|p| interactive_zones.iter().any(|zone| zone.contains(p)));

    let id = Id::unique(FULLSCREEN_CHROME_STATE_ID);
    let mut state = ctx.data(|d| {
        d.get_temp::<FullscreenChromeIdleState>(id)
            .unwrap_or(FullscreenChromeIdleState {
                last_pointer: pointer_pos,
                last_activity: now,
                last_alpha: 1.0,
            })
    });

    let pointer_moved = match (state.last_pointer, pointer_pos) {
        (Some(prev), Some(cur)) => prev.distance_sq(cur) > 2.0,
        (None, Some(_)) => true,
        _ => false,
    };

    if pointer_moved || had_interaction || hovering_chrome || keep_visible || app.dialog.is_some() {
        state.last_activity = now;
    }
    state.last_pointer = pointer_pos;

    let elapsed = (now - state.last_activity).max(0.0);
    let visible_target = if keep_visible
        || app.dialog.is_some()
        || hovering_chrome
        || elapsed < FULLSCREEN_CHROME_IDLE_SECS
    {
        1.0
    } else {
        0.0
    };

    if visible_target > 0.5 && !keep_visible && app.dialog.is_none() && !hovering_chrome {
        let remaining = (FULLSCREEN_CHROME_IDLE_SECS - elapsed).max(0.05);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
    }

    let alpha = ctx.animate_value_with_time(
        Id::unique(FULLSCREEN_CHROME_ALPHA_ID),
        visible_target,
        crate::motion::seconds(ctx, 0.28),
    );
    state.last_alpha = alpha;
    ctx.data_mut(|d| d.insert_temp(id, state));
    alpha
}

fn columns(area: Rect, full: bool, under_cover_controls: bool) -> (Rect, Rect) {
    let w = area.width();
    let wide = full && w >= 950.0;
    let footer_h = if under_cover_controls { 124.0 } else { 88.0 };
    let left = area.left() + w * if wide { 0.05 } else { 0.035 };
    let compact = w < 640.0;
    let desired_side = if wide {
        w * 0.26
    } else if compact {
        (w * 0.23).min(146.0)
    } else {
        w * 0.30
    };
    let side = desired_side
        .min(area.height() - footer_h)
        .min(if wide { 480.0 } else { 440.0 })
        .max(0.0);
    let card_center_y = area.center().y;
    let card = Rect::from_min_size(
        pos2(left, (card_center_y - (side + footer_h) * 0.5).max(area.top())),
        vec2(side, side + footer_h),
    );
    let gap = if wide {
        (w * 0.045).clamp(32.0, 68.0)
    } else {
        (w * 0.03).clamp(16.0, 36.0)
    };
    let mut lyrics = area;
    lyrics.min.x = card.right() + gap;
    lyrics.max.x -= w * if wide { 0.045 } else { 0.025 };
    (card, lyrics)
}

fn centered_cover_card(area: Rect, full: bool, under_cover_controls: bool) -> Rect {
    let footer_h = if under_cover_controls { 126.0 } else { 88.0 };
    let status_reserve = 64.0;
    let max_side = if full { 480.0 } else { 400.0 };
    let side = (area.height() - footer_h - status_reserve)
        .min(area.width() * 0.56)
        .min(max_side)
        .max(0.0);
    let total_h = side + footer_h;
    let center_y = area.center().y - status_reserve * 0.35;
    Rect::from_min_size(
        pos2(
            area.center().x - side * 0.5,
            (center_y - total_h * 0.5).max(area.top()),
        ),
        vec2(side, total_h),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StageEmptyKind {
    NoLyrics { failed: bool },
    Instrumental,
}

fn stage_empty_kind(lyrics: &Loadable<Option<SyncedLyrics>>) -> Option<StageEmptyKind> {
    match lyrics {
        Loadable::Loaded(None) => Some(StageEmptyKind::NoLyrics { failed: false }),
        Loadable::Failed(_) => Some(StageEmptyKind::NoLyrics { failed: true }),
        Loadable::Loaded(Some(l)) if l.instrumental || l.lines.is_empty() => {
            Some(StageEmptyKind::Instrumental)
        }
        _ => None,
    }
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    let t = t.clamp(0.0, 1.0);
    Rect::from_min_max(
        pos2(
            egui::lerp(a.min.x..=b.min.x, t),
            egui::lerp(a.min.y..=b.min.y, t),
        ),
        pos2(
            egui::lerp(a.max.x..=b.max.x, t),
            egui::lerp(a.max.y..=b.max.y, t),
        ),
    )
}

fn preview_motion(ctx: &egui::Context) -> bool {
    ctx.data(|data| {
        data.get_temp::<bool>(Id::unique("stage-preview")).unwrap_or(false)
            && !data.get_temp::<bool>(Id::unique("stage-baseline")).unwrap_or(false)
    })
}

fn stage(app: &mut App, ui: &mut egui::Ui, full: bool) {
    if !window_is_visible(app, ui.ctx()) {
        app.frame_pacer.idle();
        return;
    }
    theme::apply_local(ui, &theme::Palette::dark());
    let rect = ui.max_rect();
    let prefs = app.exp_prefs.lyrics.clone();
    let (pos_ms, playing, moving) = prepare_playback_and_colors(app, ui.ctx(), true);
    let glass_enabled = super::liquid_glass::is_enabled(app);
    let flow = app.exp_prefs.stage_flow(full) || preview_motion(ui.ctx());
    if flow && prefs.animated_background && (full || preview_motion(ui.ctx())) {
        let params = FluidShaderParams {
            colors: app.album_colors.colors(),
            time_sec: app.album_colors.phase_sec(),
            mode: 5.0,
            warp: if prefs.low_power { 0.28 } else { 0.62 },
            brightness: 0.82,
            frost: 0.55,
        };
        liquid_shader::paint_fluid_backdrop(&ui.painter().with_clip_rect(rect), rect, params);
    } else if let Some(params) = stage_backdrop_params(
        &prefs,
        glass_enabled,
        full,
        app.album_colors.colors(),
        app.album_colors.phase_sec(),
    ) {
        liquid_shader::paint_fluid_backdrop(&ui.painter().with_clip_rect(rect), rect, params);
    } else if !full && glass_enabled {
        // Inherit the CentralPanel's translucent Liquid Glass surface seamlessly.
        // Only add a soft readability scrim when running over a Light glass palette.
        let lg = &app.exp_prefs.liquid_glass;
        if !lg.is_dark(app.palette.dark) {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(lg.corner_radius.round().clamp(0.0, 32.0) as u8),
                Color32::from_rgba_unmultiplied(10, 14, 24, 96),
            );
        }
    } else if full || !prefs.animated_background {
        super::lyrics::classic_background_for_advanced(app, ui, rect);
    }
    let inset = if full {
        theme::titlebar_inset(ui.ctx())
    } else {
        0.0
    };
    let margin = if full {
        (rect.width() * 0.035).clamp(16.0, 56.0)
    } else {
        (rect.width() * 0.04).clamp(12.0, 48.0)
    };
    let mut head = rect.shrink2(vec2(margin, 0.0));
    head.min.y += inset + 8.0;
    head.max.y = head.top() + 38.0;

    let mut area = rect;
    area.min.y = head.bottom() + 6.0;
    area.max.y -= 16.0;
    let (under_cover, _) = columns(area, full, true);
    let show_under_cover = prefs.show_media_controls
        && prefs.stage_controls == StageControlsPlacement::UnderCover
        && !prefs.cinema_mode
        && under_cover.width() >= 142.0;
    let show_bottom_rail = full && prefs.show_media_controls && !show_under_cover;
    if show_bottom_rail {
        // Keep the text in place when the capsule fades in or out.
        area.max.y -= 56.0;
    }
    let bar_rect = panels::floating_capsule_rect(rect);
    let rail_focused = show_bottom_rail && widgets::keyboard_within(ui, bar_rect);

    let chrome_alpha = if full {
        let header_zone = Rect::from_min_max(rect.min, pos2(rect.right(), head.bottom() + 8.0));
        let zones = if show_bottom_rail {
            vec![header_zone, bar_rect.expand(12.0)]
        } else {
            vec![header_zone]
        };
        fullscreen_chrome_opacity(
            app,
            ui.ctx(),
            app.lyrics_spring_fullscreen.settings_open || rail_focused,
            &zones,
        )
    } else {
        1.0
    };

    if chrome_alpha > 0.01 {
        let mut header = ui.new_child(UiBuilder::new().max_rect(head));
        header.multiply_opacity(chrome_alpha);
        header.horizontal_centered(|ui| {
            if ui.available_width() > 300.0 && (app.lyrics_following || ui.available_width() > 440.0) {
                theme::text(
                    ui,
                    if ui.ctx().data(|d| d.get_temp::<bool>(Id::unique("stage-live")).unwrap_or(false)) {
                        if flow { "STAGE   B    /    F8   A/B" } else { "STAGE   A    /    F8   A/B" }
                    } else if preview_motion(ui.ctx()) {
                        "STAGE   B    /    F8   Compare    F9   Replay"
                    } else if ui.ctx().data(|d| d.get_temp::<bool>(Id::unique("stage-preview")).unwrap_or(false)) {
                        "STAGE   A    /    F8   Compare    F9   Replay"
                    } else {
                        "L I Q U I D   K A R A O K E"
                    },
                    theme::bold(11.0),
                    Color32::from_gray(220),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if full {
                    ui.add_space(super::lyrics::fullscreen_right_controls_pad(ui));
                }
                let mut key = |icon, label: &'static str| {
                    theme::icon_button(
                        ui,
                        icon,
                        16.0,
                        Color32::from_gray(205),
                        Color32::WHITE,
                        &gettext(app.locale, label),
                    )
                    .clicked()
                };
                if !full && key(Icon::X, "Close") {
                    app.actions.push(Action::ToggleLyricsPanel);
                }
                if key(
                    if full { Icon::Shrink } else { Icon::Expand },
                    if full {
                        "Leave full screen (Esc)"
                    } else {
                        "Full screen lyrics"
                    },
                ) {
                    app.actions.push(Action::SetLyricsFullscreen(!full));
                }
                if key(Icon::Settings, "Settings") {
                    app.lyrics_spring_fullscreen.settings_open ^= true;
                }
                if !app.lyrics_following
                    && small_glass_chip(
                        ui,
                        &crate::i18n::pgettext(app.locale, "lyrics", "Follow"),
                        false,
                    )
                    .clicked()
                {
                    app.actions.push(Action::FollowLyrics);
                }
            });
        });
    }

    let (card, lyrics) = columns(area, full, show_under_cover);
    let resolved_lyrics = resolve_synced_lyrics(app);
    let empty_kind = stage_empty_kind(&resolved_lyrics);
    let centered_card = centered_cover_card(area, full, show_under_cover);
    let use_centered_cover = !prefs.cinema_mode
        && empty_kind.is_some()
        && app.now_playing().is_some()
        && centered_card.width() >= 96.0;
    let center_t = if crate::motion::reduced(ui.ctx()) || prefs.low_power {
        if use_centered_cover { 1.0 } else { 0.0 }
    } else {
        ui.ctx().animate_bool_with_time(
            Id::unique(("stage-center-cover", full)),
            use_centered_cover,
            0.30,
        )
    };
    let single = prefs.cinema_mode
        || card.width() < 76.0
        || lyrics.width() < 160.0
        || app.now_playing().is_none();
    let scrolling = if use_centered_cover {
        let target_card = if single {
            centered_card
        } else {
            lerp_rect(card, centered_card, center_t)
        };
        paint_cover_column(app, ui, target_card, pos_ms, show_under_cover);
        if let (Some(now), Some(kind)) = (app.now_playing(), empty_kind) {
            let status_rect = Rect::from_min_max(
                pos2(area.left() + margin, (target_card.bottom() + 8.0).min(area.bottom())),
                pos2(area.right() - margin, area.bottom()),
            );
            if status_rect.height() >= 22.0 {
                let mut status_ui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(status_rect)
                        .layout(Layout::top_down(Align::Center)),
                );
                status_ui.multiply_opacity(center_t.max(0.25));
                paint_centered_stage_status(app, &mut status_ui, &now.uri, kind);
            }
        }
        center_t < 0.999
    } else {
        let body = if single {
            area.shrink2(vec2(margin, 0.0))
        } else {
            let active_card = lerp_rect(card, centered_card, center_t);
            paint_cover_column(app, ui, active_card, pos_ms, show_under_cover);
            lyrics
        };
        let mut content = ui.new_child(UiBuilder::new().max_rect(body));
        content.shrink_clip_rect(body);
        if !single && center_t > 0.01 {
            content.multiply_opacity((1.0 - center_t).clamp(0.0, 1.0));
        }
        if single && let Some(now) = app.now_playing() {
            cinema_track_strip(app, &mut content, &now);
            content.add_space(10.0);
        }
        render_karaoke_list(app, &mut content, pos_ms, full) || (!single && center_t > 0.001)
    };
    // Keep the controls registered for Tab navigation while they are transparent.
    if show_bottom_rail {
        ui.scope(|ui| {
            ui.multiply_opacity(chrome_alpha);
            panels::paint_floating_media_controls(app, ui, bar_rect, pos_ms);
        });
    }
    if app.lyrics_spring_fullscreen.settings_open {
        let mut open = true;
        egui::Window::new(gettext(app.locale, "Liquid Karaoke"))
            .id(Id::unique("karaoke-options"))
            .open(&mut open)
            .default_width(470.0)
            .max_width(rect.width() - 24.0)
            .vscroll(true)
            .constrain_to(rect)
            .show(ui.ctx(), |ui| {
                theme::apply_local(ui, &theme::Palette::dark());
                ui.horizontal_wrapped(|ui| {
                    if small_glass_chip(ui, app.locale.liquid("Classic View", "Классика"), false)
                        .clicked()
                    {
                        app.exp_prefs.lyrics.enabled = false;
                        app.lyrics_spring_fullscreen.settings_open = false;
                        app.show_queue_panel = false;
                        app.show_friends_panel = false;
                        app.save_experimental_prefs();
                    }
                    if small_glass_chip(ui, app.locale.liquid("Cinema", "Кино"), prefs.cinema_mode)
                        .clicked()
                    {
                        app.exp_prefs.lyrics.cinema_mode ^= true;
                        app.save_experimental_prefs();
                    }
                    if small_glass_chip(
                        ui,
                        app.locale.liquid("Controls", "Плеер"),
                        prefs.show_media_controls,
                    )
                    .clicked()
                    {
                        app.exp_prefs.lyrics.show_media_controls ^= true;
                        app.save_experimental_prefs();
                    }
                    if small_glass_chip(ui, app.locale.liquid("Edit Sync", "Синхронизация"), false)
                        .clicked()
                    {
                        app.open_lyrics_editor();
                        app.actions
                            .push(Action::ShowDialog(crate::model::Dialog::LyricsEditor));
                    }
                    if let Some(label) = lyrics_attribution_badge(app) {
                        paint_attribution_pill(ui, &label);
                    }
                    lyrics_source_menu(app, ui);
                });
                inline_controls_card(app, ui, false);
            });
        if !open {
            app.lyrics_spring_fullscreen.settings_open = false;
        }
    }
    schedule_animation_frame(app, ui.ctx(), playing, scrolling || moving);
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
                paint_artist_links(
                    app,
                    ui,
                    now,
                    theme::regular(13.0),
                    Color32::from_rgba_unmultiplied(235, 240, 250, 200),
                    Color32::WHITE,
                    false,
                );
                if let Some(badge) = lyrics_attribution_badge(app) {
                    ui.add_space(6.0);
                    paint_attribution_pill(ui, &badge);
                }
                if let Some((alt_provider, alt_label)) = next_lyrics_alternative(app) {
                    ui.add_space(4.0);
                    if small_glass_chip(
                        ui,
                        &format!("{}: {alt_label}", app.locale.liquid("Switch", "Сменить")),
                        false,
                    )
                    .on_hover_text(format!(
                        "{}: {}",
                        app.locale
                            .liquid("Switch lyrics source to", "Сменить источник текста на"),
                        alt_provider.label()
                    ))
                    .clicked()
                    {
                        app.actions.push(Action::SwitchLyricsSource(alt_provider));
                    }
                }
            });
        });
    });
}

fn transport(app: &mut App, ui: &egui::Ui, row: Rect, now: &crate::app::NowPlaying) {
    use crate::player::RepeatMode;
    let repeat = if now.repeat == RepeatMode::Track {
        Icon::Repeat1
    } else {
        Icon::Repeat
    };
    let keys = [
        (Icon::Shuffle, "Shuffle", now.shuffle, Action::ToggleShuffle),
        (Icon::SkipBack, "Previous", false, Action::Previous),
        (
            if now.playing { Icon::Pause } else { Icon::Play },
            if now.playing { "Pause" } else { "Play" },
            false,
            Action::TogglePlay,
        ),
        (Icon::SkipForward, "Next", false, Action::Next),
        (
            repeat,
            "Repeat",
            now.repeat != RepeatMode::Off,
            Action::CycleRepeat,
        ),
    ];
    let slot = row.width() / 5.0;
    for (i, (icon, label, active, action)) in keys.into_iter().enumerate() {
        let cell = Rect::from_center_size(
            pos2(row.left() + (i as f32 + 0.5) * slot, row.center().y),
            egui::Vec2::splat((slot - 2.0).min(34.0)),
        );
        ui.painter().rect_stroke(
            cell,
            9,
            Stroke::new(1.0, Color32::from_white_alpha(32)),
            StrokeKind::Inside,
        );
        let color = if active {
            theme::Palette::dark().accent
        } else {
            Color32::from_gray(225)
        };
        if theme::icon_button_in_cell(
            ui,
            ui.scope_id().with(("karaoke-key", i)),
            cell,
            icon,
            if i == 2 { 17.0 } else { 14.0 },
            color,
            Color32::WHITE,
            false,
            &gettext(app.locale, label),
        )
        .clicked()
        {
            app.actions.push(action);
        }
    }
}

fn paint_cover_column(
    app: &mut App,
    ui: &mut egui::Ui,
    column: Rect,
    pos_ms: u32,
    show_controls: bool,
) {
    let Some(now) = app.now_playing() else { return };
    let side = column.width();
    let cover = Rect::from_min_size(column.min, vec2(side, side));
    let palette = theme::Palette::dark();
    if show_controls {
        liquid_shader::paint_docked_glass_surface_ex(
            ui.painter(),
            column,
            16.0,
            true,
            false,
            0.52,
            true,
            None,
        );
    }
    widgets::playing_cover(
        ui,
        &palette,
        app.backend.art(),
        "karaoke-cover",
        now.art_url.as_deref().or(now.art_small.as_deref()),
        cover,
        15.0,
    );
    if !now.is_episode
        && app.lyrics_fullscreen.is_none()
        && ui
            .interact(
                cover,
                ui.scope_id().with("karaoke-fullscreen"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .double_clicked()
    {
        app.actions
            .push(crate::model::Action::SetLyricsFullscreen(true));
    }
    ui.painter().rect_stroke(
        if show_controls { column } else { cover },
        16,
        Stroke::new(1.0, Color32::from_white_alpha(44)),
        StrokeKind::Inside,
    );
    if !now.is_episode {
        let liked = app.is_saved(&now.uri).unwrap_or(false);
        let heart = Rect::from_center_size(cover.right_top() + vec2(-23.0, 23.0), vec2(32.0, 32.0));
        ui.painter()
            .rect_filled(heart, 10, Color32::from_black_alpha(180));
        if theme::icon_button_in_cell(
            ui,
            ui.scope_id().with("stage-like"),
            heart,
            if liked {
                Icon::HeartFilled
            } else {
                Icon::Heart
            },
            16.0,
            if liked {
                palette.accent
            } else {
                Color32::WHITE
            },
            palette.accent_hover,
            false,
            &gettext(
                app.locale,
                if liked {
                    "Remove from Liked Songs"
                } else {
                    "Save to Liked Songs"
                },
            ),
        )
        .clicked()
        {
            app.actions.push(Action::ToggleSaved(now.uri.clone()));
        }
    }
    if show_controls {
        let center = column.center().x;
        let row = Rect::from_center_size(pos2(center, cover.bottom() + 24.0), vec2(side - 8.0, 36.0));
        transport(app, ui, row, &now);
        let y = cover.bottom() + 55.0;
        let track = Rect::from_center_size(pos2(center, y), vec2(side - 86.0, 20.0));
        let duration = now.duration_ms;
        let value = app
            .seek_preview
            .unwrap_or(pos_ms as f32 / duration.max(1) as f32)
            .clamp(0.0, 1.0);
        match widgets::thin_slider_at(
            ui,
            &palette,
            ui.scope_id().with("stage-seek"),
            &gettext(app.locale, "Playback position (%)"),
            value,
            track,
            None,
        ) {
            widgets::SliderEvent::Dragging(p) => app.seek_preview = Some(p),
            widgets::SliderEvent::Committed(p) => {
                app.seek_preview = None;
                if duration > 0 {
                    let seek = (duration as f32 * p) as u32;
                    app.lyrics_clock.seek(seek, Instant::now());
                    app.actions.push(Action::Seek(seek));
                }
            }
            widgets::SliderEvent::None => {}
        }
        for (x, time) in [
            (column.left() + 22.0, (duration as f32 * value) as u32),
            (column.right() - 22.0, duration),
        ] {
            ui.painter().text(
                pos2(x, y),
                egui::Align2::CENTER_CENTER,
                format_mmss(time),
                theme::regular(10.0),
                Color32::from_gray(205),
            );
        }
        let meta = Rect::from_min_max(
            pos2(column.left() + 8.0, y + 14.0),
            column.max - vec2(8.0, 3.0),
        );
        let mut text = ui.new_child(
            UiBuilder::new()
                .max_rect(meta)
                .layout(Layout::top_down(Align::Center)),
        );
        text.spacing_mut().item_spacing.y = 2.0;
        text.add(
            egui::Label::new(
                egui::RichText::new(&now.title)
                    .font(theme::bold(16.0))
                    .color(Color32::WHITE),
            )
            .truncate(),
        )
        .on_hover_text(&now.title);
        paint_artist_links(
            app,
            &mut text,
            &now,
            theme::medium(13.0),
            Color32::from_gray(195),
            Color32::WHITE,
            true,
        );
    } else {
        let meta = Rect::from_min_max(
            pos2(column.left() + 4.0, cover.bottom() + 14.0),
            column.max - vec2(4.0, 0.0),
        );
        let mut text = ui.new_child(
            UiBuilder::new()
                .max_rect(meta)
                .layout(Layout::top_down(Align::Center)),
        );
        text.spacing_mut().item_spacing.y = 4.0;
        text.add(
            egui::Label::new(
                egui::RichText::new(&now.title)
                    .font(theme::bold(18.0))
                    .color(Color32::WHITE),
            )
            .truncate(),
        )
        .on_hover_text(&now.title);
        paint_artist_links(
            app,
            &mut text,
            &now,
            theme::medium(13.5),
            Color32::from_gray(195),
            Color32::WHITE,
            true,
        );
        if let Some(badge) = lyrics_attribution_badge(app) {
            text.add_space(4.0);
            if let Some((alt_provider, alt_label)) = next_lyrics_alternative(app) {
                text.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    paint_attribution_pill(ui, &badge);
                    if small_glass_chip(
                        ui,
                        &format!("{}: {alt_label}", app.locale.liquid("Switch", "Сменить")),
                        false,
                    )
                    .on_hover_text(format!(
                        "{}: {}",
                        app.locale
                            .liquid("Switch lyrics source to", "Сменить источник текста на"),
                        alt_provider.label()
                    ))
                    .clicked()
                    {
                        app.actions.push(Action::SwitchLyricsSource(alt_provider));
                    }
                });
            } else {
                paint_attribution_pill(&mut text, &badge);
            }
        }
    }
}

fn artist_link_action(now: &crate::app::NowPlaying, clicked_index: Option<usize>) -> Option<Action> {
    if now.artists.is_empty() {
        return now.show_id.as_ref().map(|id| Action::Open(Page::Show(id.clone())));
    }
    let idx = clicked_index?;
    let id = now.artists.get(idx)?.id.as_ref()?;
    Some(Action::Open(Page::Artist(id.clone())))
}

fn paint_hover_link_segment(
    ui: &mut egui::Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    hover_color: Color32,
    clickable: bool,
    max_width: f32,
) -> egui::Response {
    let max_w = max_width.max(1.0);
    let galley = if crate::bidi::is_rtl(text) {
        crate::bidi::layout(
            ui.painter(),
            text,
            font,
            Color32::PLACEHOLDER,
            max_w,
            1,
            Some(crate::bidi::ELLIPSIS),
        )
    } else {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, Color32::PLACEHOLDER, max_w);
        job.wrap = egui::text::TextWrapping {
            max_rows: 1,
            overflow_character: Some(crate::bidi::ELLIPSIS),
            ..Default::default()
        };
        ui.painter().layout_job(job)
    };
    let sense = if clickable { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(galley.size(), sense);
    let active_color = if clickable && response.hovered() {
        hover_color
    } else {
        color
    };
    ui.painter().galley_with_override_text_color(rect.min, galley, active_color);
    if clickable {
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, ui.is_enabled(), text));
        theme::focus_ring(ui, &response);
        if response.hovered() {
            ui.painter().hline(
                rect.x_range(),
                rect.bottom() - 1.0,
                Stroke::new(1.0, hover_color),
            );
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Renders clickable comma-separated artist links (or show link for episodes).
/// Items without a destination ID stay plain text with no underline.
pub(super) fn paint_artist_links(
    app: &mut App,
    ui: &mut egui::Ui,
    now: &crate::app::NowPlaying,
    font: egui::FontId,
    color: Color32,
    hover_color: Color32,
    centered: bool,
) {
    let avail = ui.available_width().max(1.0);
    if now.artists.is_empty() {
        let label = now.subtitle.as_str();
        let clickable = now.show_id.is_some();
        let resp = if centered {
            let full_w = ui
                .painter()
                .layout_no_wrap(label.to_owned(), font.clone(), color)
                .size()
                .x;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if full_w < avail {
                    ui.add_space((avail - full_w) * 0.5);
                }
                paint_hover_link_segment(ui, label, font, color, hover_color, clickable, avail)
            })
            .inner
        } else {
            paint_hover_link_segment(ui, label, font, color, hover_color, clickable, avail)
        };
        if resp.clicked()
            && let Some(action) = artist_link_action(now, None)
        {
            app.actions.push(action);
        }
        let _ = resp.on_hover_text(label);
        return;
    }

    let mut total_w = 0.0_f32;
    for (idx, artist) in now.artists.iter().enumerate() {
        if idx > 0 {
            total_w += ui
                .painter()
                .layout_no_wrap(", ".into(), font.clone(), color)
                .size()
                .x;
        }
        total_w += ui
            .painter()
            .layout_no_wrap(artist.name.clone(), font.clone(), color)
            .size()
            .x;
    }
    let mut clicked_index = None;
    let sep_w = ui
        .painter()
        .layout_no_wrap(", ".into(), font.clone(), color)
        .size()
        .x;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if centered && total_w < avail {
            ui.add_space((avail - total_w) * 0.5);
        }
        for (idx, artist) in now.artists.iter().enumerate() {
            let remaining = ui.available_width();
            if remaining < 8.0 {
                break;
            }
            if idx > 0 {
                if remaining <= sep_w + 6.0 {
                    break;
                }
                paint_hover_link_segment(ui, ", ", font.clone(), color, hover_color, false, remaining);
            }
            let max_w = ui.available_width();
            let resp = paint_hover_link_segment(
                ui,
                &artist.name,
                font.clone(),
                color,
                hover_color,
                artist.id.is_some(),
                max_w,
            );
            if resp.clicked() && artist.id.is_some() {
                clicked_index = Some(idx);
            }
            let _ = resp.on_hover_text(&artist.name);
        }
    });
    if let Some(action) = artist_link_action(now, clicked_index) {
        app.actions.push(action);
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
        crate::lyrics_engine::LyricsProviderKind::Unison => "Unison",
        crate::lyrics_engine::LyricsProviderKind::CustomLrclib => "Custom",
        crate::lyrics_engine::LyricsProviderKind::SpotifySession => "Spotify",
        crate::lyrics_engine::LyricsProviderKind::LocalFiles => "Local",
        crate::lyrics_engine::LyricsProviderKind::UserEdits => "Edited",
    };
    Some((next_provider, short))
}

pub(super) fn show_unison_credit(ui: &mut egui::Ui, lyrics: &SyncedLyrics) {
    let Some(credit) = &lyrics.unison_credit else {
        return;
    };
    let Some((song, curator)) = credit.links() else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.hyperlink_to("Lyrics from Unison", song);
        ui.label("·");
        ui.hyperlink_to(&credit.curator_name, curator);
    });
}

fn timing_label(precision: TimingPrecision) -> &'static str {
    match precision {
        TimingPrecision::Syllable => "Syllable-synced",
        TimingPrecision::Word => "Word-synced",
        TimingPrecision::Line => "Line-synced",
        TimingPrecision::Plain => "Plain text",
    }
}

fn lyrics_attribution_badge(app: &App) -> Option<String> {
    let Loadable::Loaded(Some(rich)) = resolve_synced_lyrics(app) else {
        return None;
    };
    let badge = if let Some(report) = &app.lyrics_lookup_report {
        report.localized_summary_badge(app.locale)
    } else {
        let prec = gettext(app.locale, timing_label(rich.precision));
        let src = match rich.source {
            LyricsSource::SpotifySession => "Spotify",
            LyricsSource::Lrclib => "LRCLIB",
            LyricsSource::Netease => "NetEase",
            LyricsSource::Unison => "Unison",
            LyricsSource::CustomLrclib => "Custom LRCLIB",
            LyricsSource::UserImport => app.locale.liquid("User Import", "Импорт"),
            LyricsSource::LocalSidecarFile => app.locale.liquid("Local File", "Локальный файл"),
            LyricsSource::LocalAudioTag => app.locale.liquid("Audio Tag", "Тег файла"),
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
        Some(format!(
            "{badge} · {}",
            format_lyrics_offset_secs(total_off)
        ))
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
pub(crate) fn lyrics_offset_tooltip(locale: crate::i18n::Locale, delta_ms: i32) -> &'static str {
    match delta_ms {
        -500 => locale.liquid(
            "Shift this track's lyrics later by 0.5s",
            "Показывать текст позже на 0,5 с",
        ),
        -100 => locale.liquid(
            "Shift this track's lyrics later by 0.1s",
            "Показывать текст позже на 0,1 с",
        ),
        0 => locale.liquid(
            "Reset this track's sync offset to 0.0s",
            "Сбросить сдвиг текста для этого трека",
        ),
        100 => locale.liquid(
            "Shift this track's lyrics earlier by 0.1s",
            "Показывать текст раньше на 0,1 с",
        ),
        500 => locale.liquid(
            "Shift this track's lyrics earlier by 0.5s",
            "Показывать текст раньше на 0,5 с",
        ),
        d if d < 0 => locale.liquid("Shift this track's lyrics later", "Показывать текст позже"),
        _ => locale.liquid(
            "Shift this track's lyrics earlier",
            "Показывать текст раньше",
        ),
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

fn inline_controls_card(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let mut changed = false;
    let card_frame = Frame::new()
        .fill(Color32::from_rgba_unmultiplied(16, 20, 28, 225))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 45),
        ))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(12, 10));

    card_frame.show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .checkbox(
                    &mut app.exp_prefs.lyrics.animated_background,
                    app.locale.liquid("Animated BG", "Живой фон"),
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut app.exp_prefs.lyrics.show_romanization,
                    app.locale.liquid("Romanization", "Латиница"),
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut app.exp_prefs.lyrics.show_furigana,
                    app.locale.liquid("Furigana", "Фуригана"),
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut app.exp_prefs.lyrics.low_power,
                    app.locale.liquid("Low-Power (30 FPS)", "Экономия (30 FPS)"),
                )
                .changed();
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(app.locale.liquid("Stage Controls:", "Управление:"))
                    .size(12.0)
                    .color(Color32::from_gray(200)),
            );
            for (placement, label) in [
                (
                    StageControlsPlacement::Bottom,
                    app.locale.liquid("Bottom Bar", "Внизу"),
                ),
                (
                    StageControlsPlacement::UnderCover,
                    app.locale.liquid("Under Cover", "Под обложкой"),
                ),
            ] {
                let selected = app.exp_prefs.lyrics.stage_controls == placement;
                if small_glass_chip(ui, label, selected).clicked() && !selected {
                    app.exp_prefs.lyrics.stage_controls = placement;
                    changed = true;
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new("FPS:")
                    .size(12.0)
                    .color(Color32::from_gray(200)),
            );
            for &fps in ALLOWED_FPS_CAPS {
                let selected =
                    app.exp_prefs.lyrics.fps_cap == fps && !app.exp_prefs.lyrics.low_power;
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
                ui.label(
                    egui::RichText::new(app.locale.liquid("Size", "Размер"))
                        .size(12.0)
                        .color(Color32::from_gray(200)),
                );
                changed |= ui
                    .add(
                        egui::Slider::new(&mut app.exp_prefs.lyrics.font_scale, 0.75..=1.5)
                            .show_value(false),
                    )
                    .changed();
                ui.label(
                    egui::RichText::new(app.locale.liquid("Spacing", "Интервал"))
                        .size(12.0)
                        .color(Color32::from_gray(200)),
                );
                changed |= ui
                    .add(
                        egui::Slider::new(&mut app.exp_prefs.lyrics.line_spacing, 0.75..=1.6)
                            .show_value(false),
                    )
                    .changed();
                ui.label(
                    egui::RichText::new(app.locale.liquid("Dim", "Яркость"))
                        .size(12.0)
                        .color(Color32::from_gray(200)),
                );
                changed |= ui
                    .add(
                        egui::Slider::new(&mut app.exp_prefs.lyrics.inactive_opacity, 0.15..=0.75)
                            .show_value(false),
                    )
                    .changed();
                ui.label(
                    egui::RichText::new(app.locale.liquid("Soft Blur", "Размытие"))
                        .size(12.0)
                        .color(Color32::from_gray(200)),
                );
                changed |= ui
                    .add(
                        egui::Slider::new(&mut app.exp_prefs.lyrics.inactive_soft_blur, 0.0..=1.0)
                            .show_value(false),
                    )
                    .changed();
            });
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{}: {}",
                    app.locale.liquid("Track sync", "Сдвиг трека"),
                    format_lyrics_offset_secs(app.lyrics_user_offset_ms)
                ))
                .size(12.0)
                .color(Color32::from_gray(210)),
            );
            if small_glass_chip(ui, "-0.5s", false)
                .on_hover_text(lyrics_offset_tooltip(app.locale, -500))
                .clicked()
            {
                app.adjust_lyrics_offset(-500);
            }
            if small_glass_chip(ui, "-0.1s", false)
                .on_hover_text(lyrics_offset_tooltip(app.locale, -100))
                .clicked()
            {
                app.adjust_lyrics_offset(-100);
            }
            if small_glass_chip(
                ui,
                app.locale.liquid("Reset", "Сброс"),
                app.lyrics_user_offset_ms != 0,
            )
            .on_hover_text(lyrics_offset_tooltip(app.locale, 0))
            .clicked()
            {
                app.set_lyrics_offset(0);
            }
            if small_glass_chip(ui, "+0.1s", false)
                .on_hover_text(lyrics_offset_tooltip(app.locale, 100))
                .clicked()
            {
                app.adjust_lyrics_offset(100);
            }
            if small_glass_chip(ui, "+0.5s", false)
                .on_hover_text(lyrics_offset_tooltip(app.locale, 500))
                .clicked()
            {
                app.adjust_lyrics_offset(500);
            }
            lyrics_source_menu(app, ui);
            if small_glass_chip(
                ui,
                app.locale
                    .liquid("Import .ttml/.lrc…", "Импорт .ttml/.lrc…"),
                false,
            )
            .clicked()
            {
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
fn lookup_empty_description(report: Option<&LyricsLookupReport>, failed: bool) -> &'static str {
    let incomplete = report.is_some_and(|report| {
        report.attempts.iter().any(|attempt| match &attempt.status {
            AttemptStatus::Error(_) => true,
            AttemptStatus::Skipped(reason) => {
                matches!(
                    reason.as_str(),
                    "HTTP client unavailable" | "playback session offline"
                )
            }
            _ => false,
        })
    });
    if failed || incomplete {
        "Some lyrics sources could not be checked. Try the search again."
    } else {
        "No source found lyrics matching this recording."
    }
}

fn paint_centered_stage_status(
    app: &mut App,
    ui: &mut egui::Ui,
    track_uri: &str,
    kind: StageEmptyKind,
) {
    let palette = theme::Palette::dark();
    ui.spacing_mut().item_spacing.y = 6.0;
    match kind {
        StageEmptyKind::Instrumental => {
            ui.label(
                egui::RichText::new(gettext(app.locale, "Instrumental"))
                    .font(theme::medium(12.5))
                    .color(Color32::from_gray(175)),
            );
        }
        StageEmptyKind::NoLyrics { failed } => {
            let report = app
                .lyrics_lookup_report
                .as_ref()
                .filter(|report| report.track_uri == track_uri);
            let tooltip = gettext(app.locale, lookup_empty_description(report, failed));
            ui.label(
                egui::RichText::new(gettext(app.locale, "No lyrics"))
                    .font(theme::medium(12.5))
                    .color(Color32::from_gray(175)),
            )
            .on_hover_text(tooltip);
            if theme::pill_button(ui, &palette, &gettext(app.locale, "Retry search"), false)
                .clicked()
            {
                app.actions.push(Action::RetryLyrics);
            }
            lyrics_source_menu(app, ui);
        }
    }
}

/// Interludes use the provider's line boundaries. The display copy may
/// extend the final word past that boundary to smooth a missing end mark.
fn prepare_primary_line(
    lyrics: &mut SyncedLyrics,
    index: usize,
    pos_ms: u32,
    offset_ms: i32,
) -> Option<f32> {
    let original_end = lyrics.lines.get(index)?.end_ms;
    lyrics.prepare_karaoke_line(index);
    let (interlude, progress) = lyrics.active_interlude_at(pos_ms, offset_ms)?;
    (interlude.start_ms >= original_end?.saturating_sub(250)).then_some(progress)
}

fn lyrics_lookup_empty(app: &mut App, ui: &mut egui::Ui, track_uri: &str, failed: bool) {
    let palette = theme::Palette::dark();
    let report = app
        .lyrics_lookup_report
        .as_ref()
        .filter(|report| report.track_uri == track_uri);
    widgets::empty_state(
        ui,
        &palette,
        Icon::Mic,
        &gettext(app.locale, "No lyrics"),
        &gettext(app.locale, lookup_empty_description(report, failed)),
    );
    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        if theme::pill_button(ui, &palette, &gettext(app.locale, "Retry search"), false).clicked() {
            app.actions.push(Action::RetryLyrics);
        }
        lyrics_source_menu(app, ui);
    });
}

fn lyrics_source_menu(app: &mut App, ui: &mut egui::Ui) {
    if app.lyrics_alternatives.is_empty() {
        return;
    }
    let locale = app.locale;
    let selected = app
        .lyrics_lookup_report
        .as_ref()
        .and_then(|report| report.selected_provider);
    let picked = ui
        .menu_button(gettext(locale, "Choose lyrics source"), |ui| {
            for (provider, lyrics) in &app.lyrics_alternatives {
                let timing = timing_label(lyrics.precision);
                let name = format!("{} · {}", provider.label(), gettext(locale, timing));
                if ui
                    .selectable_label(Some(*provider) == selected, name)
                    .clicked()
                {
                    ui.close();
                    return Some(*provider);
                }
            }
            None
        })
        .inner
        .flatten();
    if let Some(provider) = picked {
        app.actions.push(Action::SwitchLyricsSource(provider));
    }
}

fn render_karaoke_list(app: &mut App, ui: &mut egui::Ui, pos_ms: u32, is_fullscreen: bool) -> bool {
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

    let mut lyrics = match resolve_synced_lyrics(app) {
        Loadable::NotLoaded | Loadable::Loading => {
            widgets::loading_row(ui, &dark, app.locale);
            return false;
        }
        Loadable::Failed(_) => {
            lyrics_lookup_empty(app, ui, &now.uri, true);
            return false;
        }
        Loadable::Loaded(None) => {
            lyrics_lookup_empty(app, ui, &now.uri, false);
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

    show_unison_credit(ui, &lyrics);

    let prefs = app.exp_prefs.lyrics.clone();
    let offset_ms = app.total_lyrics_offset_ms();
    let effective_pos = lyrics.effective_position_ms(pos_ms, offset_ms);
    let primary_active = lyrics.active_line_at(pos_ms, offset_ms);
    let interlude_progress = primary_active
        .and_then(|index| prepare_primary_line(&mut lyrics, index, pos_ms, offset_ms));
    let active_set = lyrics.active_lines_at(pos_ms, offset_ms);

    let spring = if is_fullscreen {
        &mut app.lyrics_spring_fullscreen
    } else {
        &mut app.lyrics_spring_sidebar
    };
    spring.reset_for_track(&now.uri);

    let viewport = ui.available_rect_before_wrap();
    let manual_scroll = ui.rect_contains_pointer(viewport)
        && ui.input(|i| {
            i.smooth_scroll_delta.y != 0.0
                || (i.pointer.primary_down() && i.pointer.delta().y != 0.0)
        });
    if manual_scroll && app.lyrics_following {
        app.actions.push(Action::PauseLyricsFollow);
    }

    // Quantized base font size (multiples of 2 pt) so the font atlas stays compact (#954),
    // scaling proportionally from compact sidebars up to 1440p/4K widescreen displays.
    let stage = app.exp_prefs.stage_active();
    let flow = app.exp_prefs.stage_flow(is_fullscreen) || preview_motion(ui.ctx());
    let raw_size = if !stage && is_fullscreen {
        ((ui.available_width() * 0.045).clamp(24.0, 44.0) * prefs.font_scale).clamp(20.0, 56.0)
    } else if !stage {
        ((ui.available_width() * 0.048).clamp(17.0, 24.0) * prefs.font_scale).clamp(15.0, 32.0)
    } else if is_fullscreen {
        ((ui.available_width() * 0.054).clamp(24.0, 52.0) * prefs.font_scale).clamp(20.0, 56.0)
    } else {
        ((ui.available_width() * 0.062).clamp(18.0, 40.0) * prefs.font_scale).clamp(16.0, 48.0)
    };
    let base_size = (raw_size * 0.5).round() * 2.0;
    let gap = (if is_fullscreen { 24.0 } else { 14.0 }) * prefs.line_spacing;
    let top_pad = if lyrics.precision != TimingPrecision::Plain {
        let ratio = match (stage, is_fullscreen) {
            (true, true) => 0.34,
            (true, false) => 0.36,
            (false, true) => 0.28,
            (false, false) => 0.26,
        };
        (viewport.height() * ratio).max(20.0)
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
    if is_fullscreen {
        area = area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    }
    if app.lyrics_following && !manual_scroll && spring.initialized {
        area = area.vertical_scroll_offset(current_scroll_y);
    }

    ui.spacing_mut().scroll.fade.strength = 0.0;
    let visible = window_is_visible(app, ui.ctx());
    let mut clicked_seek: Option<u32> = None;
    let out = area.show(ui, |ui| {
        let content_top = ui.cursor().top();
        ui.add_space(top_pad);

        let intro = lyrics.interludes.first().filter(|gap| gap.start_ms == 0);
        let intro_progress = intro
            .filter(|_| primary_active.is_none())
            .and_then(|gap| gap.progress_at(effective_pos));
        if intro_progress.is_some() || (stage && intro.is_some()) {
            // Keep Stage's first line in place when the dots disappear.
            paint_interlude_dots(ui, intro_progress, stage);
            ui.add_space(gap * 0.8);
            if stage && primary_active.is_none() {
                target_scroll_y = Some(0.0);
            }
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
                viewport,
                visible,
                stage,
                flow,
            );
            if is_primary {
                let line_center_rel = (line_top + resp.rect.height() * 0.5) - content_top;
                target_scroll_y = Some((line_center_rel - viewport.height() * if stage { 0.46 } else { 0.33 }).max(0.0));
            }
            if lyrics.precision != TimingPrecision::Plain
                && resp.clicked()
                && let Some(start) = line.start_ms
            {
                clicked_seek = Some(lyrics.raw_seek_position_ms(start, offset_ms));
            }

            // Show mid-song instrumental interlude pulsing dots right below the finished line.
            if is_primary && let Some(prog) = interlude_progress {
                ui.add_space(gap * 0.45);
                paint_interlude_dots(ui, Some(prog), stage);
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
        let (_, moving) = spring.step(
            target,
            ui.ctx().input(|i| i.time),
            crate::motion::reduced(ui.ctx()),
        );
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
    viewport: Rect,
    visible: bool,
    stage: bool,
    flow: bool,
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
    let quiet_alpha = if !visible {
        inactive_alpha
    } else {
        ui.ctx().animate_value_with_time(
            Id::unique("adv-lyric-alpha").with((track_uri, idx)),
            inactive_alpha,
            crate::motion::seconds(ui.ctx(), 0.20),
        )
    };
    let effective_alpha = egui::lerp(quiet_alpha..=1.0, lit);
    let depth = if flow && visible && !prefs.low_power && !crate::motion::reduced(ui.ctx()) {
        (distance.saturating_sub(1) as f32 * 0.32 * prefs.inactive_soft_blur)
            .min(1.0) * (1.0 - lit)
    } else {
        0.0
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
    } else if stage {
        Align::Center
    } else {
        Align::Min
    };

    // Edge fade near top/bottom of scroll viewport (tight so lines fill fullscreen cleanly)
    let approx_y = ui.cursor().top() + line_font_size * 0.6;
    let edge = ((approx_y - viewport.top()).min(viewport.bottom() - approx_y) / (base_size * 1.4))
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
                    line.end_ms,
                    // The line fades in over 240 ms, often longer than its first word.
                    if is_active { 1.0 } else { lit },
                    effective_alpha,
                    font.clone(),
                    avail_w,
                    right_aligned,
                    stage,
                    flow,
                    depth,
                    prefs.low_power,
                    is_bg,
                    line.is_rtl,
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
                    stage,
                    pos_ms,
                )
            } else {
                paint_line_synced_text(
                    ui,
                    &line.text,
                    font,
                    effective_alpha,
                    avail_w,
                    right_aligned,
                    stage,
                    depth,
                )
            };

            // Optional Romanization subtitle underneath (CJK scripts only, also hiding
            // any stale cached Cyrillic transliteration from older cache entries).
            if prefs.show_romanization
                && crate::lyrics_engine::needs_romanization(&line.text)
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

/// Paints progressive row-wide continuous sweep highlighting across genuine word/syllable
/// timestamps, with calm eased lift on active words and gentle per-letter emphasis reserved
/// strictly for sustained lead notes.
#[allow(clippy::too_many_arguments)]
fn paint_word_synced_line(
    ui: &mut egui::Ui,
    words: &[LyricWord],
    pos_ms: u32,
    line_end: Option<u32>,
    lit: f32,
    base_alpha: f32,
    font: egui::FontId,
    avail_w: f32,
    right_aligned: bool,
    centered: bool,
    flow: bool,
    depth: f32,
    low_power: bool,
    is_bg: bool,
    is_rtl: bool,
) -> egui::Response {
    let unlit_color = Color32::from_white_alpha((base_alpha * 0.65 * 255.0).round() as u8);
    let space_w = ui
        .painter()
        .layout_no_wrap(" ".into(), font.clone(), unlit_color)
        .size()
        .x
        .max(4.0);

    struct LaidWord {
        galley: std::sync::Arc<egui::Galley>,
        progress: f32,
        leading_space: f32,
        start_ms: u32,
        end_ms: u32,
        duration_ms: u32,
        char_count: usize,
    }

    let mut rows: Vec<(Vec<LaidWord>, f32, f32)> = vec![(Vec::new(), 0.0, 0.0)];
    let mut previous_has_space = false;
    for (index, (word, progress)) in timed_words_at(words, pos_ms, line_end).enumerate() {
        let next_start = words.get(index + 1).map(|next| next.start_ms);
        let effective_end = word.finish_at(next_start, line_end);
        let galley = ui.painter().layout_no_wrap(
            word.text.clone(),
            font.clone(),
            Color32::PLACEHOLDER,
        );
        let size = galley.size();
        let row = rows.last().unwrap();
        let mut leading_space = if previous_has_space && !row.0.is_empty() {
            space_w
        } else {
            0.0
        };
        if !row.0.is_empty() && row.1 + leading_space + size.x > avail_w {
            rows.push((Vec::new(), 0.0, 0.0));
            leading_space = 0.0;
        }

        let row = rows.last_mut().unwrap();
        let duration_ms = effective_end.saturating_sub(word.start_ms);
        let char_count = word.text.chars().filter(|c| !c.is_whitespace()).count();
        row.0.push(LaidWord {
            galley,
            progress,
            leading_space,
            start_ms: word.start_ms,
            end_ms: effective_end,
            duration_ms,
            char_count,
        });
        row.1 += leading_space + size.x;
        row.2 = row.2.max(size.y);
        previous_has_space = word.trailing_space;
    }

    let row_gap = 4.0;
    let total_h = (rows.iter().map(|(_, _, height)| height).sum::<f32>()
        + row_gap * rows.len().saturating_sub(1) as f32)
        .max(font.size);
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, total_h + 4.0), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(
            rect.expand2(vec2(10.0, 4.0)),
            CornerRadius::same(10),
            Color32::from_white_alpha(16),
        );
    }

    let reduced = crate::motion::reduced(ui.ctx());
    let smooth_motion = flow && !low_power && !reduced && lit > 0.0;
    let highlight_alpha = (255.0 * lit).round() as u8;
    let fade_w = (font.size * 0.85).clamp(14.0, 44.0);
    let mut y = rect.top() + 2.0;

    for (row_words, row_w, row_h) in rows {
        if y + row_h + 6.0 < painter.clip_rect().top() || y - 6.0 > painter.clip_rect().bottom() {
            y += row_h + row_gap;
            continue;
        }
        let mut cursor_x = aligned_row_start_x(rect, row_w, right_aligned, centered);
        let mut sweep_inputs = Vec::with_capacity(row_words.len());
        let mut xs = Vec::with_capacity(row_words.len());
        for word in &row_words {
            cursor_x += word.leading_space;
            let advance = word.galley.size().x;
            xs.push(cursor_x);
            sweep_inputs.push(SweepWordInput {
                x: cursor_x,
                width: advance,
                start_ms: word.start_ms,
                end_ms: word.end_ms,
                progress: word.progress,
                char_count: word.char_count,
            });
            cursor_x += advance;
        }
        let edges = row_sweep_edges(&sweep_inputs, pos_ms, fade_w);
        let row_edge = edges.last().copied().unwrap_or(rect.left() - fade_w);

        for (word, x) in row_words.into_iter().zip(xs) {
            let width = word.galley.size().x;
            let elapsed_ms = pos_ms.saturating_sub(word.start_ms);
            let pulse = if smooth_motion {
                word_pulse(word.progress, word.duration_ms) * lit
            } else {
                0.0
            };
            let base_lift = if smooth_motion {
                smooth_word_lift(word.progress, elapsed_ms, word.duration_ms, font.size) * lit
            } else {
                0.0
            };
            let pos = pos2(x, y - base_lift - (word.galley.size().y - row_h) * 0.5);

            // Sustained lead notes (>=1000ms, 2..=7 chars, not background, not RTL) get a
            // gentle staggered per-letter vertical lift + soft glow while preserving kerning.
            let sustained_spans = (smooth_motion
                && word.progress > 0.0
                && word.progress < 1.0
                && is_sustained_emphasis_word(word.duration_ms, word.char_count, is_bg, is_rtl))
            .then(|| {
                word.galley
                    .rows
                    .first()
                    .and_then(|row| visible_glyph_spans(&row.row.glyphs, width))
            })
            .flatten();

            if let Some(spans) = sustained_spans {
                let count = spans.len();
                let extra_lift_max = (font.size * 0.035).min(2.0);
                for (glyph_idx, (left, right)) in spans.into_iter().enumerate() {
                    let clip_l = pos.x + left;
                    let clip_r = pos.x + right;
                    let wave = sustained_letter_wave(glyph_idx, count, word.progress) * lit;
                    let letter_pos = pos2(pos.x, pos.y - extra_lift_max * wave);
                    let letter_clip = Rect::from_min_max(
                        pos2(clip_l, letter_pos.y - 3.0),
                        pos2(clip_r, letter_pos.y + word.galley.size().y + 3.0),
                    );
                    let lp = painter.with_clip_rect(letter_clip);
                    if wave > 0.01 {
                        soft_copies(
                            &lp,
                            letter_pos,
                            &word.galley,
                            1.1 + wave * 1.1,
                            (10.0 * wave).min(10.0),
                        );
                    }
                    paint_with_depth(&lp, letter_pos, &word.galley, unlit_color, depth);
                    paint_sweep_galley(
                        painter,
                        letter_pos,
                        &word.galley,
                        row_edge,
                        fade_w,
                        highlight_alpha,
                        clip_l,
                        clip_r,
                    );
                }
            } else {
                if pulse > 0.0 {
                    soft_copies(
                        painter,
                        pos,
                        &word.galley,
                        1.2 + pulse * 1.3,
                        (14.0 * pulse).min(14.0),
                    );
                }
                paint_with_depth(painter, pos, &word.galley, unlit_color, depth);
                paint_sweep_galley(
                    painter,
                    pos,
                    &word.galley,
                    row_edge,
                    fade_w,
                    highlight_alpha,
                    pos.x - 1.0,
                    pos.x + width + 1.0,
                );
            }
        }
        y += row_h + row_gap;
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SweepWordInput {
    x: f32,
    width: f32,
    start_ms: u32,
    end_ms: u32,
    progress: f32,
    char_count: usize,
}

/// Computes cumulative monotonic highlight sweep edges along a single wrapped row.
///
/// Each word begins where the preceding word left off (or `x - fade_w * 0.5` for
/// the first word) and carries the feathered light edge smoothly across its span
/// using syllable-paced `progress`, plus a small reach past the word so the soft
/// feather spills naturally across inter-word spaces. Gaps between words hold the
/// edge steady, and the final word eases any remaining trailing feather to fully
/// lit over 400 ms.
fn row_sweep_edges(words: &[SweepWordInput], pos_ms: u32, fade_w: f32) -> Vec<f32> {
    const ROW_END_RUSH_MS: f32 = 400.0;
    if words.is_empty() {
        return Vec::new();
    }
    let fade_w = fade_w.max(1.0);
    let half = fade_w * 0.5;
    let last_idx = words.len() - 1;
    let mut edges = Vec::with_capacity(words.len());
    let mut prev_edge = words[0].x - half;

    for (i, w) in words.iter().enumerate() {
        let is_last = i == last_idx;
        let reach = if is_last {
            fade_w * 0.25
        } else if w.char_count <= 2 {
            fade_w * 0.5
        } else {
            fade_w * 0.25
        };
        let p = w.progress.clamp(0.0, 1.0);
        let end_edge = (w.x + w.width + reach).max(prev_edge);
        let mut edge = if p <= 0.0 {
            prev_edge
        } else {
            prev_edge + (end_edge - prev_edge) * p
        };
        if is_last && p >= 1.0 && pos_ms > w.end_ms {
            let tail_t =
                (pos_ms.saturating_sub(w.end_ms) as f32 / ROW_END_RUSH_MS).clamp(0.0, 1.0);
            let tail_eased = tail_t * tail_t * (3.0 - 2.0 * tail_t);
            let final_edge = (w.x + w.width + fade_w).max(end_edge);
            edge = end_edge + (final_edge - end_edge) * tail_eased;
        }
        edge = edge.max(prev_edge);
        edges.push(edge);
        prev_edge = edge;
    }
    edges
}

/// Paints a word galley's continuous feathered highlight clipped to `[clip_left, clip_right]`
/// using 10 smoothstep slices across the feather span `[edge_x - fade_w/2, edge_x + fade_w/2]`.
#[allow(clippy::too_many_arguments)]
fn paint_sweep_galley(
    painter: &egui::Painter,
    pos: egui::Pos2,
    galley: &std::sync::Arc<egui::Galley>,
    edge_x: f32,
    fade_w: f32,
    highlight_alpha: u8,
    clip_left: f32,
    clip_right: f32,
) {
    const SWEEP_SLICES: usize = 10;
    if highlight_alpha == 0 || clip_right <= clip_left {
        return;
    }
    let fade_w = fade_w.max(1.0);
    let half = fade_w * 0.5;
    let solid_end = edge_x - half;
    let fade_end = edge_x + half;
    let y0 = pos.y - 2.0;
    let y1 = pos.y + galley.size().y + 2.0;

    if clip_left >= fade_end {
        return;
    }
    if clip_right <= solid_end {
        painter
            .with_clip_rect(Rect::from_min_max(pos2(clip_left, y0), pos2(clip_right, y1)))
            .galley(pos, galley.clone(), Color32::from_white_alpha(highlight_alpha));
        return;
    }
    let prefix_end = solid_end.min(clip_right);
    if prefix_end > clip_left {
        painter
            .with_clip_rect(Rect::from_min_max(pos2(clip_left, y0), pos2(prefix_end, y1)))
            .galley(pos, galley.clone(), Color32::from_white_alpha(highlight_alpha));
    }
    let n = SWEEP_SLICES as f32;
    for s in 0..SWEEP_SLICES {
        let s0 = (solid_end + fade_w * (s as f32 / n)).max(clip_left);
        let s1 = (solid_end + fade_w * ((s + 1) as f32 / n)).min(clip_right);
        if s1 <= s0 {
            continue;
        }
        let u = (s as f32 + 0.5) / n;
        let falloff = 1.0 - (u * u * (3.0 - 2.0 * u));
        let alpha = (falloff * f32::from(highlight_alpha)).round() as u8;
        if alpha == 0 {
            continue;
        }
        painter
            .with_clip_rect(Rect::from_min_max(pos2(s0, y0), pos2(s1, y1)))
            .galley(pos, galley.clone(), Color32::from_white_alpha(alpha));
    }
}

/// Reserves gentle per-letter lift/glow emphasis strictly for sustained lead words
/// (`>= 1000 ms`, `2..=7` visible characters, non-background, non-RTL) so fast
/// phrasing stays calm and never twitches.
fn is_sustained_emphasis_word(
    duration_ms: u32,
    char_count: usize,
    is_bg: bool,
    is_rtl: bool,
) -> bool {
    !is_bg && !is_rtl && duration_ms >= 1000 && (2..=7).contains(&char_count)
}

/// Smooth eased upward lift for an active word: ramps up over ~220 ms with
/// `ease_out_cubic`, holds subtly while active, and settles smoothly with no bounce.
fn smooth_word_lift(progress: f32, elapsed_ms: u32, duration_ms: u32, font_size: f32) -> f32 {
    if !(0.0..1.0).contains(&progress) || progress == 0.0 || duration_ms == 0 {
        return 0.0;
    }
    let ramp_in_t = (elapsed_ms as f32 / 220.0).clamp(0.0, 1.0);
    let ease_in = 1.0 - (1.0 - ramp_in_t).powi(3);
    let settle = if progress >= 0.85 {
        let s = ((1.0 - progress) / 0.15).clamp(0.0, 1.0);
        s * s * (3.0 - 2.0 * s)
    } else {
        1.0
    };
    let max_lift = (font_size * 0.045).min(2.6);
    max_lift * ease_in * settle
}

/// Staggered soft arch (`0..=1`) for an individual glyph inside a sustained lead word.
fn sustained_letter_wave(glyph_index: usize, glyph_count: usize, progress: f32) -> f32 {
    if glyph_count == 0 || progress <= 0.0 || progress >= 1.0 {
        return 0.0;
    }
    let window = 0.55_f32;
    let span = 1.0 - window;
    let center_t = if glyph_count == 1 {
        0.5
    } else {
        window * 0.5 + span * (glyph_index as f32 / (glyph_count - 1) as f32)
    };
    let dist = ((progress - center_t).abs() / (window * 0.5)).clamp(0.0, 1.0);
    let t = 1.0 - dist;
    t * t * (3.0 - 2.0 * t)
}

/// Partitions a shaped word galley into monotonic `[left, right]` glyph spans
/// (keeping zero-advance combining marks attached to the preceding glyph).
/// Returns `None` for RTL or non-monotonic runs so callers fall back safely.
fn visible_glyph_spans(
    glyphs: &[egui::epaint::text::Glyph],
    width: f32,
) -> Option<Vec<(f32, f32)>> {
    let mut xs = Vec::new();
    let mut prev_x = f32::NEG_INFINITY;
    for glyph in glyphs {
        if glyph.advance_width <= 0.01 {
            continue;
        }
        if glyph.pos.x < prev_x {
            return None;
        }
        prev_x = glyph.pos.x;
        xs.push(glyph.pos.x);
    }
    if xs.is_empty() {
        return None;
    }
    let mut spans = Vec::with_capacity(xs.len());
    for (i, &x) in xs.iter().enumerate() {
        let left = if i == 0 { -1.0 } else { x };
        let right = xs.get(i + 1).copied().unwrap_or(width + 1.0);
        spans.push((left, right));
    }
    Some(spans)
}

#[inline]
fn aligned_row_start_x(rect: Rect, row_w: f32, right_aligned: bool, centered: bool) -> f32 {
    if right_aligned {
        (rect.right() - row_w).max(rect.left())
    } else if centered {
        (rect.center().x - row_w * 0.5).max(rect.left())
    } else {
        rect.left()
    }
}

fn word_pulse(progress: f32, duration_ms: u32) -> f32 {
    if !(0.0..1.0).contains(&progress) || progress == 0.0 {
        return 0.0;
    }
    // Hold the emphasis through a sustained note without pulsing repeatedly.
    let ramp = if duration_ms > 800 { 0.25 } else { 0.5 };
    let t = (progress.min(1.0 - progress) / ramp).min(1.0);
    t * t * (3.0 - 2.0 * t)
}

fn soft_copies(
    painter: &egui::Painter, pos: egui::Pos2, galley: &std::sync::Arc<egui::Galley>,
    radius: f32, alpha: f32,
) {
    let color = Color32::from_white_alpha(alpha.round() as u8);
    for offset in [vec2(radius, 0.0), vec2(-radius, 0.0), vec2(0.0, radius), vec2(0.0, -radius)] {
        painter.galley_with_override_text_color(pos + offset, galley.clone(), color);
    }
}

fn paint_with_depth(
    painter: &egui::Painter, pos: egui::Pos2, galley: &std::sync::Arc<egui::Galley>,
    color: Color32, depth: f32,
) {
    if depth > 0.0 && painter.clip_rect().intersects(galley.rect.translate(pos.to_vec2())) {
        let alpha = f32::from(color.a());
        soft_copies(painter, pos, galley, depth * 1.6, alpha * 0.17 * depth);
        painter.galley_with_override_text_color(
            pos, galley.clone(), Color32::from_white_alpha((alpha * (1.0 - 0.65 * depth)) as u8),
        );
    } else {
        painter.galley(pos, galley.clone(), color);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_line_synced_text(
    ui: &mut egui::Ui,
    text: &str,
    font: egui::FontId,
    alpha: f32,
    avail_w: f32,
    right_aligned: bool,
    centered: bool,
    depth: f32,
) -> egui::Response {
    let color = Color32::from_rgba_unmultiplied(255, 255, 255, (alpha * 255.0).round() as u8);
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, avail_w);
    job.halign = if right_aligned {
        Align::Max
    } else if centered {
        Align::Center
    } else {
        Align::Min
    };
    let mut galley = ui.painter().layout_job(job);
    crate::bidi::reorder(&mut galley);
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
        rect.right_top()
    } else if centered {
        rect.center_top()
    } else {
        rect.left_top()
    };
    paint_with_depth(ui.painter(), pos, &galley, color, depth);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Splits unannotated furigana text spans into wrappable tokens (ASCII/Latin words
/// kept whole, CJK/kana characters individually wrappable) while keeping annotated
/// Kanji+reading pairs atomic so ruby never separates from its base characters.
fn tokenize_furigana_spans(spans: &[crate::lyrics_engine::FuriganaSpan]) -> Vec<(String, Option<String>)> {
    let mut tokens = Vec::with_capacity(spans.len() * 2);
    for span in spans {
        if span.reading.is_some() {
            tokens.push((span.surface.clone(), span.reading.clone()));
            continue;
        }
        let mut latin_buf = String::new();
        for ch in span.surface.chars() {
            if ch.is_ascii_whitespace() {
                if !latin_buf.is_empty() {
                    latin_buf.push(' ');
                    tokens.push((std::mem::take(&mut latin_buf), None));
                } else {
                    tokens.push((" ".to_string(), None));
                }
            } else if ch.is_ascii() {
                latin_buf.push(ch);
            } else {
                if !latin_buf.is_empty() {
                    tokens.push((std::mem::take(&mut latin_buf), None));
                }
                tokens.push((ch.to_string(), None));
            }
        }
        if !latin_buf.is_empty() {
            tokens.push((latin_buf, None));
        }
    }
    tokens
}

// Word and ruby boundaries can differ. Map each ruby token onto the timed
// characters only when both streams represent the same text.
fn furigana_word_progress(
    tokens: &[(String, Option<String>)],
    words: &[LyricWord],
    position_ms: u32,
    line_end: Option<u32>,
) -> Option<Vec<f32>> {
    fn letters(s: &str) -> impl Iterator<Item = char> + '_ {
        s.chars().filter(|c| !c.is_whitespace())
    }
    if words.is_empty()
        || !tokens
            .iter()
            .flat_map(|(surface, _)| letters(surface))
            .eq(words.iter().flat_map(|word| letters(&word.text)))
    {
        return None;
    }
    let mut coverage = timed_words_at(words, position_ms, line_end).flat_map(|(word, progress)| {
        let length = letters(&word.text).count();
        let covered = progress * length as f32;
        (0..length).map(move |index| (covered - index as f32).clamp(0.0, 1.0))
    });
    Some(
        tokens
            .iter()
            .map(|(surface, _)| {
                let length = letters(surface).count();
                coverage.by_ref().take(length).sum::<f32>() / length.max(1) as f32
            })
            .collect(),
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_furigana_line(
    ui: &mut egui::Ui,
    line: &LyricLine,
    alpha: f32,
    lit: f32,
    base_size: f32,
    avail_w: f32,
    right_aligned: bool,
    centered: bool,
    position_ms: u32,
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

    struct LaidFuri {
        g_main: std::sync::Arc<egui::Galley>,
        g_furi: Option<std::sync::Arc<egui::Galley>>,
        w: f32,
        is_space_only: bool,
        progress: Option<f32>,
    }

    let tokens = tokenize_furigana_spans(&line.furigana);
    let progress = (!line.is_rtl)
        .then(|| furigana_word_progress(&tokens, &line.words, position_ms, line.end_ms))
        .flatten();
    let mut rows: Vec<(Vec<LaidFuri>, f32)> = vec![(Vec::new(), 0.0)];

    for (i, (surface, reading)) in tokens.into_iter().enumerate() {
        let is_space_only = reading.is_none() && surface.trim().is_empty();
        let g_main = ui
            .painter()
            .layout_no_wrap(surface, main_font.clone(), Color32::PLACEHOLDER);
        let g_furi = reading.map(|r| {
            ui.painter()
                .layout_no_wrap(r, furi_font.clone(), furi_color)
        });
        let w = g_main
            .size()
            .x
            .max(g_furi.as_ref().map_or(0.0, |g| g.size().x));

        let cur = rows.last_mut().unwrap();
        if !cur.0.is_empty() && cur.1 + w > avail_w {
            rows.push((Vec::new(), 0.0));
        }
        let cur = rows.last_mut().unwrap();
        // Skip leading whitespace token on a freshly wrapped row so alignment stays flush.
        if cur.0.is_empty() && is_space_only {
            continue;
        }
        cur.0.push(LaidFuri {
            g_main,
            g_furi,
            w,
            is_space_only,
            progress: progress.as_ref().map(|values| values[i]),
        });
        cur.1 += w;
    }

    let row_h = furi_size + 3.0 + base_size * 1.25;
    let row_gap = 4.0;
    let total_h = (rows.len().max(1) as f32) * row_h
        + (rows.len().saturating_sub(1) as f32) * row_gap;
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, total_h), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.expand2(vec2(10.0, 4.0)),
            CornerRadius::same(10),
            Color32::from_rgba_unmultiplied(255, 255, 255, 16),
        );
    }

    let painter = ui.painter().with_clip_rect(rect.expand2(vec2(2.0, 2.0)));
    let mut y = rect.top();
    for (row_items, row_w) in rows {
        let mut x = aligned_row_start_x(rect, row_w, right_aligned, centered);
        for item in row_items {
            if !item.is_space_only {
                if let Some(gf) = item.g_furi {
                    let fx = x + (item.w - gf.size().x) * 0.5;
                    painter.galley(pos2(fx, y), gf, furi_color);
                }
                let width = item.g_main.size().x;
                let origin = pos2(x + (item.w - width) * 0.5, y + furi_size + 2.0);
                if let Some(progress) = item.progress.filter(|_| lit > 0.0) {
                    let dim = main_color.gamma_multiply(1.0 - 0.52 * lit);
                    painter.galley(origin, item.g_main.clone(), dim);
                    let fill =
                        Rect::from_min_size(origin, vec2(progress * width, item.g_main.size().y));
                    if fill.is_positive() {
                        painter
                            .with_clip_rect(fill)
                            .galley(origin, item.g_main, main_color);
                    }
                } else {
                    painter.galley(origin, item.g_main, main_color);
                }
            }
            x += item.w;
        }
        y += row_h + row_gap;
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Three Apple Music-style pulsing dots indicating an instrumental interlude.
fn paint_interlude_dots(ui: &mut egui::Ui, progress: Option<f32>, centered: bool) {
    let width = if centered { ui.available_width() } else { 60.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
    let Some(progress) = progress else {
        return;
    };
    let p = ui.painter();
    for i in 0..3 {
        let seg_start = i as f32 / 3.0;
        let seg_end = (i + 1) as f32 / 3.0;
        let local = ((progress - seg_start) / (seg_end - seg_start)).clamp(0.0, 1.0);
        let radius = 4.2 + 2.2 * local;
        let alpha = (75.0 + 180.0 * local).round() as u8;
        let center = pos2(rect.center().x + (i as f32 - 1.0) * 18.0, rect.center().y);
        p.circle_filled(
            center,
            radius,
            Color32::from_rgba_unmultiplied(255, 255, 255, alpha),
        );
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
fn schedule_animation_frame(
    app: &mut App,
    ctx: &egui::Context,
    playing: bool,
    transition_active: bool,
) {
    if !window_is_visible(app, ctx) {
        app.frame_pacer.idle();
        return;
    }
    let reduced = crate::motion::reduced(ctx);
    let active_motion = (playing
        && (app.exp_prefs.lyrics.animated_background
            || matches!(&app.synced_lyrics, Loadable::Loaded(Some(l)) if l.has_word_sync())))
        || transition_active;
    if !active_motion || reduced {
        app.frame_pacer.idle();
        // Still wake at the exact next line boundary if paused-animation or line-only lyrics are playing.
        if playing && let Loadable::Loaded(Some(rich)) = resolve_synced_lyrics(app) {
            let now_ms = app.lyrics_clock.position_at(Instant::now());
            let eff = rich.effective_position_ms(now_ms, app.total_lyrics_offset_ms());
            if let Some(next_ms) = rich
                .lines
                .iter()
                .flat_map(|line| [line.start_ms, line.vocal_end_ms()].into_iter().flatten())
                .filter(|&ms| ms > eff)
                .min()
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
    fn stage_centers_cover_when_no_lyrics_or_instrumental() {
        let area = Rect::from_min_size(pos2(0.0, 50.0), vec2(1280.0, 700.0));
        let centered = centered_cover_card(area, true, false);
        assert!(centered.width() >= 280.0);
        assert!(
            (centered.center().x - area.center().x).abs() < 1.0,
            "centered cover must align horizontally with stage center"
        );
        assert_eq!(
            stage_empty_kind(&Loadable::Loaded(None)),
            Some(StageEmptyKind::NoLyrics { failed: false })
        );
        assert_eq!(
            stage_empty_kind(&Loadable::Failed("err".into())),
            Some(StageEmptyKind::NoLyrics { failed: true })
        );
        assert_eq!(stage_empty_kind(&Loadable::Loading), None);
        let inst = SyncedLyrics {
            instrumental: true,
            ..Default::default()
        };
        assert_eq!(
            stage_empty_kind(&Loadable::Loaded(Some(inst))),
            Some(StageEmptyKind::Instrumental)
        );
    }

    #[test]
    fn stage_emphasis_settles_at_word_boundaries_and_holds_long_notes() {
        for duration in [0, 240, 1_600] {
            assert_eq!(word_pulse(0.0, duration), 0.0);
            assert_eq!(word_pulse(1.0, duration), 0.0);
            assert_eq!(word_pulse(0.5, duration), 1.0);
        }
        assert!(word_pulse(0.25, 240) < word_pulse(0.25, 1_600));
        assert_eq!(word_pulse(0.75, 1_600), 1.0);
    }

    #[test]
    fn row_sweep_edges_carries_smoothly_across_words_pauses_and_row_end() {
        let words = [
            SweepWordInput {
                x: 0.0,
                width: 60.0,
                start_ms: 100,
                end_ms: 500,
                progress: 0.0,
                char_count: 5,
            },
            SweepWordInput {
                x: 72.0,
                width: 60.0,
                start_ms: 900,
                end_ms: 1500,
                progress: 0.0,
                char_count: 5,
            },
        ];
        let fade_w = 30.0;

        // Before first word starts: edge sits half-feather behind word 0.
        let before = row_sweep_edges(&words, 0, fade_w);
        assert_eq!(before, vec![-15.0, -15.0]);

        // Mid word 0: monotonic sweep moving across word 0.
        let mut mid0 = words;
        mid0[0].progress = 0.5;
        let e_mid0 = row_sweep_edges(&mid0, 300, fade_w);
        assert!(e_mid0[0] > -15.0 && e_mid0[0] < 60.0);
        assert_eq!(e_mid0[1], e_mid0[0]);

        // Pause after word 0 finishes: spills slightly across space (60 + 0.25*30 = 67.5)
        // and holds steady during the 500..900ms vocal pause.
        let mut pause = words;
        pause[0].progress = 1.0;
        let e_pause_early = row_sweep_edges(&pause, 520, fade_w);
        let e_pause_late = row_sweep_edges(&pause, 880, fade_w);
        assert!((e_pause_early[0] - 67.5).abs() < 0.01);
        assert_eq!(e_pause_early, e_pause_late);

        // Word 1 progressing: starts from carried edge 67.5 and never moves backward.
        let mut mid1 = pause;
        mid1[1].progress = 0.5;
        let e_mid1 = row_sweep_edges(&mid1, 1200, fade_w);
        assert!(e_mid1[1] > e_pause_late[1] && e_mid1[1] < 140.0);

        // Row end finishes trailing feather smoothly over 400ms.
        let mut done = mid1;
        done[1].progress = 1.0;
        let e_done_0 = row_sweep_edges(&done, 1500, fade_w);
        let e_done_200 = row_sweep_edges(&done, 1700, fade_w);
        let e_done_400 = row_sweep_edges(&done, 1900, fade_w);
        assert!(e_done_0[1] < e_done_200[1]);
        assert!(e_done_200[1] < e_done_400[1]);
        assert!((e_done_400[1] - (132.0 + fade_w)).abs() < 0.01);
    }

    #[test]
    fn row_sweep_edges_gives_short_words_wider_inter_word_reach() {
        let make = |char_count| {
            [
                SweepWordInput {
                    x: 0.0,
                    width: 24.0,
                    start_ms: 0,
                    end_ms: 200,
                    progress: 1.0,
                    char_count,
                },
                SweepWordInput {
                    x: 36.0,
                    width: 60.0,
                    start_ms: 200,
                    end_ms: 600,
                    progress: 0.0,
                    char_count: 5,
                },
            ]
        };
        let short_edge = row_sweep_edges(&make(2), 200, 30.0)[0];
        let normal_edge = row_sweep_edges(&make(4), 200, 30.0)[0];
        assert!((short_edge - (24.0 + 15.0)).abs() < 0.01);
        assert!((normal_edge - (24.0 + 7.5)).abs() < 0.01);
        assert!(short_edge > normal_edge);
    }

    #[test]
    fn sustained_emphasis_and_smooth_word_lift_match_boundaries() {
        assert!(!is_sustained_emphasis_word(999, 4, false, false));
        assert!(is_sustained_emphasis_word(1_000, 2, false, false));
        assert!(is_sustained_emphasis_word(1_000, 7, false, false));
        assert!(!is_sustained_emphasis_word(1_000, 1, false, false));
        assert!(!is_sustained_emphasis_word(1_000, 8, false, false));
        assert!(!is_sustained_emphasis_word(1_500, 4, true, false));
        assert!(!is_sustained_emphasis_word(1_500, 4, false, true));

        assert_eq!(smooth_word_lift(0.0, 0, 500, 40.0), 0.0);
        assert_eq!(smooth_word_lift(1.0, 500, 500, 40.0), 0.0);
        let peak = smooth_word_lift(0.5, 220, 1000, 40.0);
        assert!((peak - (40.0 * 0.045_f32).min(2.6)).abs() < 0.01);
        assert!(smooth_word_lift(0.95, 950, 1000, 40.0) < peak);
        assert!(smooth_word_lift(0.5, 220, 1000, 100.0) <= 2.6 + 0.001);

        assert_eq!(sustained_letter_wave(0, 4, 0.0), 0.0);
        assert_eq!(sustained_letter_wave(0, 4, 1.0), 0.0);
        assert!(sustained_letter_wave(0, 4, 0.25) > sustained_letter_wave(3, 4, 0.25));
        assert!(sustained_letter_wave(3, 4, 0.75) > sustained_letter_wave(0, 4, 0.75));
    }

    #[test]
    fn visible_glyph_spans_handles_ltr_and_rejects_reversed_rtl_runs() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                "Wi".into(),
                egui::FontId::proportional(32.0),
                Color32::WHITE,
            );
            let glyphs = &galley.rows[0].row.glyphs;
            let width = galley.size().x;
            let spans = visible_glyph_spans(glyphs, width).unwrap();
            assert_eq!(spans.len(), 2);
            assert_eq!(spans[0], (-1.0, glyphs[1].pos.x));
            assert_eq!(spans[1], (glyphs[1].pos.x, width + 1.0));

            let mut reversed = glyphs.clone();
            reversed.reverse();
            assert!(visible_glyph_spans(&reversed, width).is_none());
        });
        output.textures_delta.clear();
    }

    #[test]
    fn artist_link_action_emits_only_for_destinations_with_ids() {
        use crate::api::models::ArtistRef;
        let base = crate::app::NowPlaying {
            local: false,
            device_name: None,
            device_kind: None,
            uri: "spotify:track:1".into(),
            id: Some("1".into()),
            title: "SICKO MODE".into(),
            artists: vec![
                ArtistRef {
                    id: Some("artist-1".into()),
                    name: "Travis Scott".into(),
                    uri: Some("spotify:artist:artist-1".into()),
                },
                ArtistRef {
                    id: None,
                    name: "Unlinked Guest".into(),
                    uri: None,
                },
            ],
            subtitle: "Travis Scott, Unlinked Guest".into(),
            album_name: "ASTROWORLD".into(),
            album_id: Some("alb-1".into()),
            show_id: None,
            art_url: None,
            art_small: None,
            duration_ms: 312_000,
            position_ms: 0,
            playing: true,
            loading: false,
            shuffle: false,
            repeat: crate::player::RepeatMode::Off,
            volume_percent: 80,
            can_control: true,
            can_set_volume: true,
            is_episode: false,
            resuming: false,
        };
        assert!(matches!(
            artist_link_action(&base, Some(0)),
            Some(Action::Open(Page::Artist(id))) if id == "artist-1"
        ));
        assert!(artist_link_action(&base, Some(1)).is_none());
        assert!(artist_link_action(&base, None).is_none());

        let mut episode = base;
        episode.artists.clear();
        episode.is_episode = true;
        episode.show_id = Some("show-9".into());
        assert!(matches!(
            artist_link_action(&episode, None),
            Some(Action::Open(Page::Show(id))) if id == "show-9"
        ));
        episode.show_id = None;
        assert!(artist_link_action(&episode, None).is_none());
    }

    #[test]
    fn stage_scope_round_trips_and_old_presets_default_to_a() {
        use crate::experimental_prefs::{ExperimentalUiPrefs, StageStyle};
        let mut prefs: ExperimentalUiPrefs = serde_json::from_str(
            r#"{"liquid_glass":{"enabled":true,"variant":"Stage"},"lyrics":{"enabled":true}}"#,
        ).unwrap();
        assert_eq!(prefs.liquid_glass.stage_style, StageStyle::Classic);
        for (style, window, full) in [
            (StageStyle::Classic, false, false),
            (StageStyle::Flow, true, true),
            (StageStyle::FullscreenFlow, false, true),
        ] {
            prefs.liquid_glass.stage_style = style;
            let saved: ExperimentalUiPrefs = serde_json::from_str(&prefs.encode().unwrap()).unwrap();
            assert_eq!(saved.stage_flow(false), window);
            assert_eq!(saved.stage_flow(true), full);
        }
        prefs.liquid_glass.enabled = false;
        assert!(!prefs.stage_flow(true));
    }

    #[test]
    fn timed_furigana_uses_real_word_boundaries() {
        let tokens = [
            ("か".into(), None),
            ("な".into(), None),
            ("うた".into(), None),
        ];
        let words = [
            LyricWord {
                text: "かな".into(),
                start_ms: 1000,
                end_ms: Some(2000),
                trailing_space: false,
                syllables: vec![],
            },
            LyricWord {
                text: "うた".into(),
                start_ms: 2100,
                end_ms: Some(3100),
                trailing_space: false,
                syllables: vec![],
            },
        ];
        assert_eq!(
            furigana_word_progress(&tokens, &words, 1500, None),
            Some(vec![1.0, 0.0, 0.0])
        );
        assert_eq!(
            furigana_word_progress(&tokens, &words, 2600, None),
            Some(vec![1.0, 1.0, 0.5])
        );
        assert!(furigana_word_progress(&tokens, &words[..1], 1500, None).is_none());
    }

    #[test]
    fn russian_badge_keeps_source_and_timing() {
        use crate::i18n::Locale;
        let report = LyricsLookupReport {
            selected_provider: Some(crate::lyrics_engine::LyricsProviderKind::Lrclib),
            selected_precision: Some(TimingPrecision::Word),
            from_cache: true,
            ..Default::default()
        };
        assert_eq!(
            report.localized_summary_badge(Locale::Russian),
            "По словам · LRCLIB (lrclib.net) (из кэша)"
        );
        assert_eq!(
            report.summary_badge(),
            "Word-synced · LRCLIB (lrclib.net) (cached)"
        );
    }

    #[test]
    fn empty_lookup_distinguishes_no_match_and_unavailable_sources() {
        use crate::lyrics_engine::{LyricsProviderKind, ProviderAttempt};

        let mut report = LyricsLookupReport {
            attempts: vec![ProviderAttempt {
                provider: LyricsProviderKind::Lrclib,
                status: AttemptStatus::Miss,
                latency_ms: 0,
                match_score: None,
                duration_delta_ms: None,
                note: None,
            }],
            ..LyricsLookupReport::default()
        };
        assert!(lookup_empty_description(Some(&report), false).contains("matching"));
        report.attempts[0].status = AttemptStatus::Error("raw error detail".into());
        let description = lookup_empty_description(Some(&report), false);
        assert!(description.contains("could not be checked"));
        assert!(!description.contains("raw error detail"));
        assert!(lookup_empty_description(None, true).contains("could not be checked"));
    }

    #[test]
    fn interlude_dots_survive_extended_final_word() {
        let mut lyrics = SyncedLyrics {
            source: LyricsSource::Lrclib,
            precision: TimingPrecision::Word,
            lines: vec![LyricLine {
                start_ms: Some(0),
                end_ms: Some(400),
                words: [0, 400]
                    .into_iter()
                    .map(|start_ms| LyricWord {
                        text: "cue".into(),
                        start_ms,
                        end_ms: None,
                        trailing_space: true,
                        syllables: Vec::new(),
                    })
                    .collect(),
                ..Default::default()
            }],
            interludes: vec![crate::lyrics_engine::InstrumentalInterlude {
                start_ms: 400,
                end_ms: 10_400,
            }],
            ..Default::default()
        };
        assert_eq!(prepare_primary_line(&mut lyrics, 0, 5_400, 0), Some(0.5));
        assert_eq!(lyrics.lines[0].end_ms, Some(800));
    }

    #[test]
    fn stage_interlude_dots_align_with_the_lyrics_column() {
        for width in [240.0, 860.0] {
            let ctx = egui::Context::default();
            let mut midpoint = 0.0;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 160.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui.add_space(12.0);
                midpoint = ui.available_rect_before_wrap().center().x;
                paint_interlude_dots(ui, Some(0.5), true);
            });
            out.textures_delta.clear();
            let centers: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Circle(circle) => Some(circle.center.x),
                    _ => None,
                })
                .collect();
            assert_eq!(centers.len(), 3);
            for (center, offset) in centers.into_iter().zip([-18.0, 0.0, 18.0]) {
                assert!((center - midpoint - offset).abs() < 0.5);
            }
        }
    }

    #[test]
    fn stage_intro_indicator_reserves_the_same_space_when_it_disappears() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let start = ui.cursor().top();
            paint_interlude_dots(ui, Some(0.5), true);
            let hidden_start = ui.cursor().top();
            paint_interlude_dots(ui, None, true);
            assert!((hidden_start - start - (ui.cursor().top() - hidden_start)).abs() < 0.5);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn karaoke_columns_fit_narrow_and_wide_stages() {
        for (width, height, full) in [
            (420., 320., false),
            (820., 560., false),
            (1280., 600., true),
            (1920., 950., true),
        ] {
            for under_cover in [false, true] {
                let stage = Rect::from_min_size(pos2(220., 80.), vec2(width, height));
                let (card, lyrics) = columns(stage, full, under_cover);
                assert!(stage.contains_rect(card) && stage.contains_rect(lyrics));
                assert!(card.width() >= 96. && lyrics.width() >= 160.);
                if width < 640.0 {
                    assert!(card.width() <= width * 0.24);
                    assert!(lyrics.width() >= width * 0.66);
                }
                assert!(card.right() + 12. <= lyrics.left());
            }
        }
    }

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
        assert!(
            (last_y - 420.0).abs() < 3.0,
            "spring should converge near 420, got {last_y}"
        );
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
        assert!(lyrics_offset_tooltip(crate::i18n::Locale::English, -500).contains("later"));
        assert!(lyrics_offset_tooltip(crate::i18n::Locale::English, -100).contains("later"));

        // With +500 ms offset, at raw 7_500 ms effective pos is 8_000 -> line 0 IS active (lyrics appear EARLIER).
        assert_eq!(rich.effective_position_ms(7_500, 500), 8_000);
        assert_eq!(rich.active_line_at(7_500, 500), Some(0));
        assert!(lyrics_offset_tooltip(crate::i18n::Locale::English, 500).contains("earlier"));
        assert!(lyrics_offset_tooltip(crate::i18n::Locale::English, 100).contains("earlier"));

        assert!(lyrics_offset_tooltip(crate::i18n::Locale::English, 0).contains("Reset"));
        use crate::i18n::Locale::Russian;
        assert!(lyrics_offset_tooltip(Russian, -500).contains("позже на 0,5"));
        assert!(lyrics_offset_tooltip(Russian, 100).contains("раньше на 0,1"));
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
                [72, 74, 58],  // dull greyish-olive background
                [24, 96, 218], // bright sapphire-blue focal butterfly
                [52, 54, 48],  // shadow grey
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
    fn fullscreen_floating_capsule_is_compact_and_fits_narrow_viewports() {
        for (width, height, expected_min, expected_max) in [
            (1920.0, 1080.0, 420.0, 520.0),
            (1240.0, 800.0, 420.0, 520.0),
            (1000.0, 720.0, 420.0, 520.0),
            (920.0, 680.0, 420.0, 520.0),
            (400.0, 600.0, 300.0, 352.0),
        ] {
            let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height));
            let capsule = panels::floating_capsule_rect(viewport);
            assert_eq!(capsule.height(), 44.0);
            assert!(
                capsule.width() >= expected_min && capsule.width() <= expected_max,
                "viewport {width}x{height} -> capsule width {}",
                capsule.width()
            );
            assert!((capsule.center().x - viewport.center().x).abs() < 0.01);
            assert!(viewport.contains_rect(capsule));
        }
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

    #[test]
    fn stage_backdrop_inherits_liquid_glass_when_embedded_and_matches_fullscreen_shader() {
        let prefs = AdvancedLyricsPrefs::default();
        let colors = [[0.2, 0.3, 0.4]; 4];

        // Embedded under Liquid Glass must inherit the panel's translucent glass chrome
        // instead of painting an opaque black box over the card.
        assert!(stage_backdrop_params(&prefs, true, false, colors, 1.5).is_none());

        // Fullscreen Liquid Stage must use the exact same luminous fluid shader as
        // classic fullscreen Liquid Karaoke (mode 0.0, brightness 0.78; mode 3.0 in OLED).
        let fs = stage_backdrop_params(&prefs, true, true, colors, 1.5)
            .expect("fullscreen stage should render luminous fluid backdrop");
        assert_eq!(fs.mode, 0.0);
        assert!((fs.brightness - 0.78).abs() < 0.001);

        let mut oled_prefs = prefs.clone();
        oled_prefs.oled_mode = true;
        let fs_oled = stage_backdrop_params(&oled_prefs, true, true, colors, 1.5)
            .expect("fullscreen OLED stage should render OLED aurora backdrop");
        assert_eq!(fs_oled.mode, 3.0);

        let mut static_prefs = prefs;
        static_prefs.animated_background = false;
        assert!(stage_backdrop_params(&static_prefs, true, true, colors, 1.5).is_none());
    }

    #[test]
    fn lyric_row_alignment_keeps_classic_themes_left_and_liquid_stage_centered() {
        let rect = Rect::from_min_size(pos2(20.0, 0.0), vec2(400.0, 40.0));
        // Classic themes (`centered = false`) remain flush-left.
        assert_eq!(aligned_row_start_x(rect, 120.0, false, false), 20.0);
        // Liquid Stage (`centered = true`) centers horizontally.
        assert_eq!(aligned_row_start_x(rect, 120.0, false, true), 160.0);
        // RTL / right-side duet always aligns right regardless of theme.
        assert_eq!(aligned_row_start_x(rect, 120.0, true, false), 300.0);
        assert_eq!(aligned_row_start_x(rect, 120.0, true, true), 300.0);
    }

    #[test]
    fn furigana_long_mixed_line_wraps_within_narrow_sidebar_width() {
        let ctx = egui::Context::default();
        let text = "俺達の夜は忙しい oh yeah (oh yeah)";
        let line = LyricLine {
            text: text.to_string(),
            furigana: crate::lyrics_engine::furigana_spans(text),
            ..Default::default()
        };
        let avail_w = 240.0;
        let mut measured_h = 0.0;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let resp = paint_furigana_line(ui, &line, 1.0, 1.0, 22.0, avail_w, false, false, 0);
            measured_h = resp.rect.height();
            assert!(
                (resp.rect.width() - avail_w).abs() < 0.5,
                "allocated width should stay inside sidebar ({avail_w}), got {}",
                resp.rect.width()
            );
        });
        out.textures_delta.clear();
        let single_row_h = 9.0 + 3.0 + 22.0 * 1.25;
        assert!(
            measured_h > single_row_h * 1.5,
            "long mixed furigana line must wrap into >= 2 rows (height {measured_h} vs single {single_row_h})"
        );
    }
}
