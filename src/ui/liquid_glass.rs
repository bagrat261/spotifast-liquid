//! Experimental native Liquid Glass theme coordinator & Settings UI (Phase 0.3).
//!
//! 100% clean-room MIT Rust + OpenGL (`egui_glow`) implementation:
//! - Window-wide GPU-accelerated animated frosted album-art backdrop (`ui::liquid_shader`)
//! - Translucent rounded glass panels with Fresnel specular rim & refraction highlights
//! - Floating rounded playback capsule
//! - Dark and Light glass variants
//! - Native settings dialog with live sliders & generic Spicetify `color.ini`/`user.css` importer
//! - Zero visual or performance impact when `app.exp_prefs.liquid_glass.enabled == false`.

use egui::{
    Color32, CornerRadius, Frame, Margin, Rect, Stroke, Ui,
};

use crate::app::App;
use crate::experimental_prefs::{ALLOWED_FPS_CAPS, LiquidGlassVariant};
use crate::i18n::gettext;
use crate::model::{Action, Dialog};
use crate::theme::{self, Icon, Palette};
use crate::ui::advanced_lyrics::window_is_visible;
use crate::ui::liquid_shader::{self, FluidShaderParams};

/// Shared crossfade duration matching the player bar tint transition.
const TRACK_TINT_FADE_SECONDS: f32 = 0.45;
const TRACK_TINT_SESSION_ID: &str = "ui-track-tint-session";
const ALBUM_COLORS_SYNC_PASS_ID: &str = "ui-album-colors-sync-pass";
/// Scales user transparency so translucent glass panels cleanly reveal the
/// animated album-art fluid backdrop while preserving crisp readability.
const GLASS_PANEL_ALPHA_SCALE: f32 = 0.78;

/// Uniform outer margin from every window edge (left, right, top, bottom) for
/// Liquid Glass cards.
pub const GLASS_OUTER: i8 = 8;
/// Half-gutter applied to each side of an internal boundary between adjacent
/// Liquid Glass cards so every horizontal and vertical gap is exactly `8px`.
pub const GLASS_HALF_GAP: i8 = 4;

/// Outer margin for the left library sidebar card in Liquid Glass mode.
pub const fn glass_sidebar_outer_margin() -> Margin {
    Margin {
        left: GLASS_OUTER,
        right: GLASS_HALF_GAP,
        top: GLASS_OUTER,
        bottom: GLASS_HALF_GAP,
    }
}

/// Outer margin for the central page or embedded Liquid Stage card in Liquid
/// Glass mode, adapting cleanly when the sidebar or right-hand panels toggle.
pub const fn glass_central_outer_margin(
    sidebar_visible: bool,
    right_panel_visible: bool,
) -> Margin {
    Margin {
        left: if sidebar_visible {
            GLASS_HALF_GAP
        } else {
            GLASS_OUTER
        },
        right: if right_panel_visible {
            GLASS_HALF_GAP
        } else {
            GLASS_OUTER
        },
        top: GLASS_OUTER,
        bottom: GLASS_HALF_GAP,
    }
}

/// Outer margin for a right-hand glass panel (queue, lyrics, or friends).
/// Only the outermost panel touching the window's right edge uses `GLASS_OUTER`;
/// inner stacked panels use `GLASS_HALF_GAP` so adjacent right panels keep an
/// exact `8px` gutter between them.
pub const fn glass_right_panel_outer_margin(outermost_right: bool) -> Margin {
    Margin {
        left: GLASS_HALF_GAP,
        right: if outermost_right {
            GLASS_OUTER
        } else {
            GLASS_HALF_GAP
        },
        top: GLASS_OUTER,
        bottom: GLASS_HALF_GAP,
    }
}

/// Outer margin for the floating bottom playback card in Liquid Glass mode so
/// its left, right, and bottom edges align pixel-for-pixel with the outer grid.
pub const fn glass_player_bar_outer_margin() -> Margin {
    Margin {
        left: GLASS_OUTER,
        right: GLASS_OUTER,
        top: GLASS_HALF_GAP,
        bottom: GLASS_OUTER,
    }
}

/// Returns whether the experimental Liquid Glass theme is currently active.
#[inline]
pub fn is_enabled(app: &App) -> bool {
    app.exp_prefs.liquid_glass.enabled
}

/// Resets the shared smooth track-tint animation session (e.g. on sign-out).
pub(crate) fn end_track_tint_session(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<u64>(egui::Id::unique(TRACK_TINT_SESSION_ID)));
}

/// Resolves the target track tint color when whole-UI track color sync is enabled.
/// Exposed as a pure helper for focused unit testing.
pub(crate) fn target_track_tint(
    sync_enabled: bool,
    now_playing_tint: Option<Color32>,
    album_primary_tint: Option<Color32>,
) -> Option<Color32> {
    if !sync_enabled {
        return None;
    }
    album_primary_tint.or(now_playing_tint)
}

/// Returns the active track's smoothly crossfaded tint color for harmonizing
/// the entire interface (sidebar, topbar, central panel, side panels, player bar).
/// Returns `None` immediately when `sync_ui_colors_with_track` is disabled.
pub fn active_track_tint(app: &App, ctx: &egui::Context) -> Option<Color32> {
    let album_primary = app
        .album_colors
        .has_extracted()
        .then(|| crate::ui::advanced_lyrics::primary_album_tint(app));
    let target = target_track_tint(
        app.exp_prefs.liquid_glass.sync_ui_colors_with_track,
        app.now_playing_tint(),
        album_primary,
    )?;
    let [r, g, b, _] = target.to_srgba_unmultiplied();
    let pass = ctx.cumulative_pass_nr();
    let session = ctx.data_mut(|data| {
        *data.get_temp_mut_or_insert_with(egui::Id::unique(TRACK_TINT_SESSION_ID), || pass)
    });
    let channel = |axis: &'static str, value: u8| {
        ctx.animate_value_with_time(
            egui::Id::unique(("ui-track-tint", session, axis)),
            f32::from(value),
            crate::motion::seconds(ctx, TRACK_TINT_FADE_SECONDS),
        )
        .round() as u8
    };
    Some(Color32::from_rgb(
        channel("r", r),
        channel("g", g),
        channel("b", b),
    ))
}

/// Paints a harmonious subtle vertical track-tinted surface fill for standard sidebars
/// (left library sidebar, right queue/friends panels) when Liquid Glass is disabled.
pub fn paint_side_panel_tint(ui: &egui::Ui, rect: Rect, palette: &Palette, tint: Color32) {
    let (top_amt, bot_amt) = if palette.dark {
        (0.16, 0.11)
    } else {
        (0.08, 0.05)
    };
    let top = super::blend(palette.panel, tint, top_amt);
    let bottom = super::blend(palette.panel, tint, bot_amt);
    super::widgets::paint_vertical_gradient(ui, rect, top, bottom);
}

/// Paints a full-height smooth track-tinted background gradient across the central panel
/// when Liquid Glass is disabled, avoiding an abrupt cut to flat un-tinted black halfway down.
pub fn paint_central_track_gradient(ui: &egui::Ui, rect: Rect, palette: &Palette, tint: Color32) {
    let (top_amt, bot_amt) = if palette.dark {
        (0.22, 0.08)
    } else {
        (0.09, 0.03)
    };
    let top = super::blend(palette.window, tint, top_amt);
    let bottom = super::blend(palette.window, tint, bot_amt);
    super::widgets::paint_vertical_gradient(ui, rect, top, bottom);
}

/// Computes the active UI `Palette` when Liquid Glass is active (respecting Dark/Light
/// variant and optional imported Spicetify `color.ini` / CSS variables).
pub fn effective_palette_from_base(
    lg: &crate::experimental_prefs::LiquidGlassPrefs,
    base: Palette,
) -> Palette {
    if !lg.enabled {
        return lg.imported_palette.unwrap_or(base);
    }
    let dark = lg.is_dark(base.dark);
    let mut p = if let Some(imported) = lg.imported_palette {
        if imported.dark == dark {
            imported
        } else if dark {
            let mut d = Palette::dark();
            d.accent = imported.accent;
            d.accent_hover = imported.accent_hover;
            d
        } else {
            let mut l = Palette::light();
            l.accent = imported.accent;
            l.accent_hover = imported.accent_hover;
            l
        }
    } else if dark {
        Palette::dark()
    } else {
        Palette::light()
    };

    let raw_alpha = lg.transparency.clamp(0.35, 0.92);
    let fill_alpha = (raw_alpha * GLASS_PANEL_ALPHA_SCALE * 255.0).round() as u8;
    if lg.is_oled() {
        p.window = Color32::from_rgba_unmultiplied(0, 0, 0, fill_alpha.max(190));
        p.panel = Color32::from_rgba_unmultiplied(5, 7, 11, fill_alpha.max(175));
        p.surface = Color32::from_rgba_unmultiplied(14, 18, 26, (fill_alpha + 36).min(238));
        p.surface_hover = Color32::from_rgba_unmultiplied(24, 30, 42, 244);
        p.surface_active = Color32::from_rgba_unmultiplied(36, 44, 62, 248);
        p.outline = Color32::from_rgba_unmultiplied(255, 255, 255, 36);
        p.overlay = Color32::from_rgba_unmultiplied(8, 10, 16, 244);
    } else if dark {
        p.window = Color32::from_rgba_unmultiplied(14, 18, 26, fill_alpha.saturating_sub(14));
        p.panel = Color32::from_rgba_unmultiplied(18, 23, 33, fill_alpha);
        p.surface = Color32::from_rgba_unmultiplied(32, 40, 54, (fill_alpha + 34).min(228));
        p.surface_hover = Color32::from_rgba_unmultiplied(46, 56, 74, (fill_alpha + 48).min(242));
        p.surface_active = Color32::from_rgba_unmultiplied(58, 70, 92, 244);
        p.outline = Color32::from_rgba_unmultiplied(255, 255, 255, 44);
        p.overlay = Color32::from_rgba_unmultiplied(20, 25, 36, 236);
    } else {
        p.window = Color32::from_rgba_unmultiplied(246, 249, 254, fill_alpha.saturating_sub(10));
        p.panel = Color32::from_rgba_unmultiplied(252, 253, 255, fill_alpha);
        p.surface = Color32::from_rgba_unmultiplied(255, 255, 255, (fill_alpha + 38).min(240));
        p.surface_hover = Color32::from_rgba_unmultiplied(238, 243, 250, 244);
        p.surface_active = Color32::from_rgba_unmultiplied(224, 232, 244, 248);
        p.outline = Color32::from_rgba_unmultiplied(15, 23, 42, 32);
        p.overlay = Color32::from_rgba_unmultiplied(252, 253, 255, 240);
    }
    p
}

/// Synchronizes `app.album_colors` once per egui pass regardless of whether
/// Liquid Glass is enabled or the Lyrics side panel is open.
///
/// Triggers async artwork palette extraction immediately on track changes so
/// the main UI, side panels, player bar, and lyrics panel always share one
/// unified vibrant album color without stalling on the previous track.
/// Returns `true` when colors are still crossfading toward the target.
pub fn sync_album_colors(app: &mut App, ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    if let Some((stamped_pass, moving)) =
        ctx.data(|d| d.get_temp::<(u64, bool)>(egui::Id::unique(ALBUM_COLORS_SYNC_PASS_ID)))
        && stamped_pass == pass
    {
        return moving;
    }

    let lg_on = app.exp_prefs.liquid_glass.enabled;
    let sync_track = app.exp_prefs.liquid_glass.sync_ui_colors_with_track;
    let lyrics_visible = app.exp_prefs.lyrics.enabled
        && (app.show_lyrics_panel || app.lyrics_fullscreen.is_some());
    if !(lg_on || sync_track || lyrics_visible) {
        app.frame_pacer.idle();
        return false;
    }

    let dark = if lyrics_visible && !lg_on {
        true
    } else {
        app.exp_prefs.liquid_glass.is_dark(app.palette.dark)
    };
    let need_art = sync_track || lyrics_visible || (lg_on && app.exp_prefs.liquid_glass.dynamic_album_colors);
    let lg_anim = lg_on && app.exp_prefs.liquid_glass.animated_background;
    let lyrics_anim = lyrics_visible && app.exp_prefs.lyrics.animated_background;
    let (moving, animate_motion) = step_album_colors(app, ctx, dark, need_art, lg_anim || lyrics_anim);

    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::unique(ALBUM_COLORS_SYNC_PASS_ID),
            (pass, moving),
        );
    });

    let visible = window_is_visible(app, ctx);
    let reduced = crate::motion::reduced(ctx);
    if visible && !reduced && (animate_motion || moving) {
        let fps = if app.exp_prefs.lyrics.low_power {
            30
        } else if lyrics_visible {
            app.exp_prefs.lyrics.effective_fps()
        } else {
            app.exp_prefs.lyrics.fps_cap.min(60)
        };
        let screen_hz = app.screen_hz;
        app.frame_pacer.request_frame(ctx, fps, screen_hz);
    } else if !lyrics_visible {
        app.frame_pacer.idle();
    }
    moving
}

/// Fallback sync entry point for `advanced_lyrics::prepare_playback_and_colors`:
/// reuses this pass's `sync_album_colors` result when `ui::show` already ran,
/// and steps directly in standalone unit tests.
pub(crate) fn sync_album_colors_if_needed(
    app: &mut App,
    ctx: &egui::Context,
    dark: bool,
) -> bool {
    let pass = ctx.cumulative_pass_nr();
    if let Some((stamped_pass, moving)) =
        ctx.data(|d| d.get_temp::<(u64, bool)>(egui::Id::unique(ALBUM_COLORS_SYNC_PASS_ID)))
        && stamped_pass == pass
    {
        return moving;
    }
    let animate = app.exp_prefs.lyrics.animated_background;
    let (moving, _) = step_album_colors(app, ctx, dark, true, animate);
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::unique(ALBUM_COLORS_SYNC_PASS_ID),
            (pass, moving),
        );
    });
    moving
}

fn step_album_colors(
    app: &mut App,
    ctx: &egui::Context,
    dark: bool,
    fetch_art: bool,
    allow_motion: bool,
) -> (bool, bool) {
    let (art_key, playing) = match app.now_playing() {
        Some(now) => (
            now.art_small
                .clone()
                .or(now.art_url.clone())
                .unwrap_or_else(|| now.uri.clone()),
            now.playing,
        ),
        None => (String::new(), false),
    };
    let extracted = if fetch_art {
        app.playing_art_colors()
    } else {
        None
    };
    let accent = app
        .exp_prefs
        .liquid_glass
        .imported_palette
        .map(|p| p.accent)
        .unwrap_or(app.palette.accent);
    app.album_colors
        .set_target_palette(&art_key, extracted.as_deref(), accent, dark);

    let visible = window_is_visible(app, ctx);
    let reduced = crate::motion::reduced(ctx);
    let animate_motion = visible && playing && !reduced && allow_motion;
    let moving = app.album_colors.step(
        ctx.input(|i| i.time),
        animate_motion,
        app.exp_prefs.lyrics.low_power,
    );
    (moving, animate_motion)
}

/// Paints the full-window GPU Liquid Glass animated backdrop onto the root `Ui`'s
/// painter before panels are drawn so every translucent panel renders cleanly on top.
/// Automatically halts animations when paused, minimized, or occluded.
pub fn paint_window_backdrop(app: &mut App, ui: &egui::Ui) {
    if !app.exp_prefs.liquid_glass.enabled {
        return;
    }
    let ctx = ui.ctx();
    if !window_is_visible(app, ctx) {
        app.frame_pacer.idle();
        return;
    }
    let _ = sync_album_colors(app, ctx);
    let lg = app.exp_prefs.liquid_glass.clone();
    let dark = lg.is_dark(app.palette.dark);

    let rect = ctx.viewport_rect();
    liquid_shader::paint_fluid_backdrop(
        ui.painter(),
        rect,
        FluidShaderParams {
            colors: app.album_colors.colors(),
            time_sec: app.album_colors.phase_sec(),
            mode: if app.exp_prefs.stage_flow(false) {
                5.0
            } else if lg.is_oled() {
                3.0
            } else if dark {
                1.0
            } else {
                2.0
            },
            warp: if !lg.animated_background {
                0.25
            } else if app.exp_prefs.lyrics.low_power {
                0.35
            } else {
                0.72
            },
            brightness: if app.exp_prefs.stage_flow(false) {
                0.82
            } else if dark { 0.88 } else { 0.96 },
            frost: lg.blur_strength,
        },
    );
}

/// Paints a Liquid Glass rounded surface behind an `egui` panel rect when enabled.
pub fn paint_panel_chrome(app: &App, ui: &Ui, rect: Rect) {
    let lg = &app.exp_prefs.liquid_glass;
    if !lg.enabled {
        return;
    }
    let dark = lg.is_dark(app.palette.dark);
    let oled = lg.is_oled();
    let tint = lg
        .dynamic_album_colors
        .then(|| crate::ui::advanced_lyrics::primary_album_tint(app));
    let effective_alpha = if app.exp_prefs.stage_flow(false) {
        (lg.transparency * 0.64).clamp(0.30, 0.62)
    } else if oled {
        lg.transparency
    } else {
        (lg.transparency.clamp(0.35, 0.92) * GLASS_PANEL_ALPHA_SCALE).clamp(0.32, 0.78)
    };
    liquid_shader::paint_docked_glass_surface_ex(
        ui.painter(),
        rect,
        lg.corner_radius,
        dark,
        oled,
        effective_alpha,
        lg.refraction_highlights,
        tint,
    );
}

/// Menu item placed in the Profile Menu.
pub fn profile_menu_item(ui: &mut fastframe_ui::MenuUi<'_>, app: &mut App) {
    if super::widgets::menu_item(
        ui,
        &app.palette,
        Some(Icon::Sparkles),
        "Liquid Glass & Lyrics",
    ) {
        app.actions.push(Action::ShowDialog(Dialog::LiquidGlass));
    }
}

/// Native `egui` settings dialog for the experimental Liquid Glass theme,
/// Spicetify `color.ini`/CSS variable importer, and Advanced Lyrics controls.
pub fn settings_dialog(app: &mut App, ui: &mut Ui) {
    let palette = app.palette;
    let mut changed = false;

    theme::text(
        ui,
        app.locale.liquid(
            "Liquid Glass Theme & Advanced Lyrics",
            "Liquid Glass и караоке",
        ),
        theme::bold(20.0),
        palette.text,
    );
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            egui::RichText::new(
                app.locale.liquid("Clean-room native GPU shaders and Apple Music-inspired karaoke (zero WebView/Electron).", "Нативные эффекты на видеокарте и караоке в стиле Apple Music без WebView и Electron."),
            )
            .font(theme::regular(12.5))
            .color(palette.secondary),
        )
        .wrap(),
    );
    ui.add_space(12.0);

    egui::ScrollArea::vertical()
        .max_height(460.0)
        .show(ui, |ui| {
            // --- Section 1: Liquid Glass Theme ---
            section_card(
                ui,
                &palette,
                app.locale.liquid(
                    "Liquid Glass Theme (Experimental)",
                    "Тема Liquid Glass (экспериментальная)",
                ),
                |ui| {
                    changed |= ui
                        .checkbox(
                            &mut app.exp_prefs.liquid_glass.enabled,
                            app.locale.liquid(
                                "Enable Native Liquid Glass Theme",
                                "Включить Liquid Glass",
                            ),
                        )
                        .changed();

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        theme::text(
                            ui,
                            app.locale.liquid("Variant:", "Вариант:"),
                            theme::semibold(13.0),
                            palette.text,
                        );
                        for (v, label) in [
                            (
                                LiquidGlassVariant::FollowPalette,
                                app.locale.liquid("Follow Theme", "Как в теме"),
                            ),
                            (
                                LiquidGlassVariant::Dark,
                                app.locale.liquid("Dark Glass", "Тёмное стекло"),
                            ),
                            (LiquidGlassVariant::Stage, "Liquid Stage"),
                            (
                                LiquidGlassVariant::Oled,
                                app.locale.liquid("OLED Black", "Чёрный OLED"),
                            ),
                            (
                                LiquidGlassVariant::Light,
                                app.locale.liquid("Light Glass", "Светлое стекло"),
                            ),
                        ] {
                            let sel = app.exp_prefs.liquid_glass.variant == v;
                            if ui.selectable_label(sel, label).clicked() {
                                app.exp_prefs.liquid_glass.variant = v;
                                if v == LiquidGlassVariant::Stage {
                                    app.exp_prefs.lyrics.enabled = true;
                                }
                                changed = true;
                            }
                        }
                    });

                    ui.add_space(6.0);
                    changed |= slider_row(
                        ui,
                        &palette,
                        app.locale.liquid("Panel Opacity", "Плотность фона"),
                        &mut app.exp_prefs.liquid_glass.transparency,
                        0.35..=0.92,
                    );
                    changed |= slider_row(
                        ui,
                        &palette,
                        app.locale
                            .liquid("Corner Radius (px)", "Скругление (пикс.)"),
                        &mut app.exp_prefs.liquid_glass.corner_radius,
                        4.0..=28.0,
                    );
                    changed |= slider_row(
                        ui,
                        &palette,
                        app.locale.liquid("Frost / Blur Depth", "Размытие стекла"),
                        &mut app.exp_prefs.liquid_glass.blur_strength,
                        0.0..=1.0,
                    );

                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.liquid_glass.floating_player_bar,
                                app.locale
                                    .liquid("Floating playback bar", "Плавающая панель"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.liquid_glass.animated_background,
                                app.locale
                                    .liquid("Animated GPU backdrop", "Анимированный фон"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.liquid_glass.dynamic_album_colors,
                                app.locale.liquid("Dynamic album colors", "Цвета обложки"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.liquid_glass.sync_ui_colors_with_track,
                                app.locale.liquid(
                                    "Sync interface colors with playing track",
                                    "Цвета интерфейса в тон треку",
                                ),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.liquid_glass.refraction_highlights,
                                app.locale.liquid(
                                    "Refraction & specular highlights",
                                    "Преломление и блики",
                                ),
                            )
                            .changed();
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    theme::text(
                        ui,
                        app.locale.liquid(
                            "Generic Spicetify Theme Importer (color.ini / CSS variables)",
                            "Импорт темы Spicetify (color.ini / переменные CSS)",
                        ),
                        theme::semibold(13.0),
                        palette.text,
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if theme::pill_button(
                            ui,
                            &palette,
                            app.locale.liquid(
                                "Import color.ini / user.css…",
                                "Импорт color.ini / user.css…",
                            ),
                            false,
                        )
                        .clicked()
                        {
                            app.pick_and_import_spicetify_theme(ui.ctx());
                        }
                        if app.exp_prefs.liquid_glass.imported_theme_name.is_some()
                            && theme::pill_button(
                                ui,
                                &palette,
                                app.locale.liquid("Clear imported", "Убрать тему"),
                                false,
                            )
                            .clicked()
                        {
                            app.exp_prefs.liquid_glass.imported_theme_name = None;
                            app.exp_prefs.liquid_glass.imported_palette = None;
                            app.exp_prefs.liquid_glass.imported_diagnostics.clear();
                            changed = true;
                        }
                    });
                    if let Some(name) = &app.exp_prefs.liquid_glass.imported_theme_name {
                        ui.add_space(4.0);
                        theme::text(
                            ui,
                            format!(
                                "{}: {name}",
                                app.locale
                                    .liquid("Active imported theme", "Импортированная тема")
                            ),
                            theme::semibold(12.0),
                            palette.accent,
                        );
                    }
                    for diag in &app.exp_prefs.liquid_glass.imported_diagnostics {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("• {diag}"))
                                    .font(theme::regular(11.5))
                                    .color(palette.secondary),
                            )
                            .wrap(),
                        );
                    }
                },
            );

            ui.add_space(10.0);

            // --- Section 2: Advanced Native Lyrics ---
            section_card(
                ui,
                &palette,
                app.locale
                    .liquid("Advanced Native Karaoke Lyrics", "Караоке"),
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.enabled,
                                app.locale
                                    .liquid("Enable Advanced Karaoke Mode", "Включить караоке"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.cinema_mode,
                                app.locale.liquid("Cinema mode", "Кинорежим"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.animated_background,
                                app.locale
                                    .liquid("Animated album backdrop", "Анимация обложки"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.show_media_controls,
                                app.locale.liquid("Media controls", "Управление плеером"),
                            )
                            .changed();
                    });
                    ui.horizontal_wrapped(|ui| {
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.show_romanization,
                                app.locale.liquid("CJK Romanization", "Латиница для CJK"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.show_furigana,
                                app.locale.liquid("Japanese Furigana", "Фуригана"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.oled_mode,
                                app.locale.liquid("OLED True-Black", "Глубокий чёрный OLED"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.low_power,
                                app.locale
                                    .liquid("Low-Power Mode (30 FPS)", "Экономия энергии (30 FPS)"),
                            )
                            .changed();
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        use crate::experimental_prefs::StageControlsPlacement;
                        theme::text(
                            ui,
                            app.locale.liquid("Stage Controls:", "Управление:"),
                            theme::semibold(12.5),
                            palette.text,
                        );
                        for (placement, label) in [
                            (
                                StageControlsPlacement::Bottom,
                                app.locale.liquid("Bottom Capsule", "Внизу"),
                            ),
                            (
                                StageControlsPlacement::UnderCover,
                                app.locale.liquid("Under Album Cover", "Под обложкой"),
                            ),
                        ] {
                            let sel = app.exp_prefs.lyrics.stage_controls == placement;
                            if ui.selectable_label(sel, label).clicked() && !sel {
                                app.exp_prefs.lyrics.stage_controls = placement;
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        theme::text(
                            ui,
                            app.locale.liquid("Animation FPS Cap:", "Лимит FPS:"),
                            theme::semibold(12.5),
                            palette.text,
                        );
                        for &fps in ALLOWED_FPS_CAPS {
                            let sel = app.exp_prefs.lyrics.fps_cap == fps
                                && !app.exp_prefs.lyrics.low_power;
                            if ui.selectable_label(sel, format!("{fps} FPS")).clicked() {
                                app.exp_prefs.lyrics.fps_cap = fps;
                                app.exp_prefs.lyrics.low_power = false;
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(4.0);
                    changed |= slider_row(
                        ui,
                        &palette,
                        app.locale.liquid("Font Scale", "Масштаб текста"),
                        &mut app.exp_prefs.lyrics.font_scale,
                        0.75..=1.50,
                    );
                    changed |= slider_row(
                        ui,
                        &palette,
                        app.locale.liquid("Line Spacing", "Интервал строк"),
                        &mut app.exp_prefs.lyrics.line_spacing,
                        0.75..=1.60,
                    );
                    changed |= slider_row(
                        ui,
                        &palette,
                        app.locale
                            .liquid("Inactive Opacity", "Яркость других строк"),
                        &mut app.exp_prefs.lyrics.inactive_opacity,
                        0.15..=0.75,
                    );
                    changed |= slider_row(
                        ui,
                        &palette,
                        app.locale
                            .liquid("Inactive Soft Blur", "Размытие других строк"),
                        &mut app.exp_prefs.lyrics.inactive_soft_blur,
                        0.0..=1.0,
                    );
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                    theme::text(
                        ui,
                        app.locale.liquid(
                            "Automatic Lyrics Providers & Sync Priority",
                            "Источники текста и приоритет синхронизации",
                        ),
                        theme::semibold(13.0),
                        palette.text,
                    );
                    ui.add_space(4.0);
                    let prev_providers = app.exp_prefs.lyrics.providers.clone();
                    ui.horizontal_wrapped(|ui| {
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.providers.auto_fetch_on_track_start,
                                app.locale
                                    .liquid("Auto-fetch on track start", "Искать при смене трека"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut app.exp_prefs.lyrics.providers.prefer_authentic_word_sync,
                                app.locale.liquid(
                                    "Upgrade to authentic word/syllable sync",
                                    "Предпочитать тайминги слов и слогов",
                                ),
                            )
                            .changed();
                    });
                    ui.horizontal(|ui| {
                        theme::text(
                            ui,
                            app.locale.liquid("Global Offset (ms):", "Общий сдвиг:"),
                            theme::regular(12.5),
                            palette.secondary,
                        );
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut app.exp_prefs.lyrics.global_offset_ms)
                                    .range(-5_000..=5_000)
                                    .speed(10)
                                    .suffix(" ms"),
                            )
                            .changed();
                        ui.add_space(10.0);
                        theme::text(
                            ui,
                            app.locale.liquid("Duration Tolerance:", "Допуск:"),
                            theme::regular(12.5),
                            palette.secondary,
                        );
                        changed |= ui
                            .add(
                                egui::DragValue::new(
                                    &mut app.exp_prefs.lyrics.providers.duration_tolerance_secs,
                                )
                                .range(1..=crate::lyrics_engine::STRICT_MAX_DURATION_TOLERANCE_SECS)
                                .suffix(" s"),
                            )
                            .changed();
                    });
                    if app.now_playing().is_some() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            theme::text(
                                ui,
                                format!(
                                    "{} ({}):",
                                    app.locale.liquid("Track Sync", "Сдвиг трека"),
                                    crate::ui::advanced_lyrics::format_lyrics_offset_secs(
                                        app.lyrics_user_offset_ms
                                    )
                                ),
                                theme::regular(12.5),
                                palette.secondary,
                            );
                            if ui
                                .small_button("-0.5s")
                                .on_hover_text(crate::ui::advanced_lyrics::lyrics_offset_tooltip(
                                    app.locale, -500,
                                ))
                                .clicked()
                            {
                                app.adjust_lyrics_offset(-500);
                            }
                            if ui
                                .small_button(app.locale.liquid("Reset", "Сброс"))
                                .on_hover_text(crate::ui::advanced_lyrics::lyrics_offset_tooltip(
                                    app.locale, 0,
                                ))
                                .clicked()
                            {
                                app.set_lyrics_offset(0);
                            }
                            if ui
                                .small_button("+0.5s")
                                .on_hover_text(crate::ui::advanced_lyrics::lyrics_offset_tooltip(
                                    app.locale, 500,
                                ))
                                .clicked()
                            {
                                app.adjust_lyrics_offset(500);
                            }
                        });
                    }
                    ui.add_space(4.0);
                    let order_snapshot = app.exp_prefs.lyrics.providers.provider_order.clone();
                    let len = order_snapshot.len();
                    for (idx, provider) in order_snapshot.into_iter().enumerate() {
                        let mut on = app.exp_prefs.lyrics.providers.is_enabled(provider);
                        ui.horizontal(|ui| {
                            let mut control = ui.checkbox(&mut on, provider.label());
                            if provider == crate::lyrics_engine::LyricsProviderKind::Unison {
                                control = control.on_hover_text(gettext(
                                    app.locale,
                                    "Sends the track title, artist, album and duration to Unison.",
                                ));
                            }
                            if control.changed() {
                                app.exp_prefs.lyrics.providers.set_enabled(provider, on);
                                changed = true;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if idx + 1 < len && ui.small_button("↓").clicked() {
                                        app.exp_prefs.lyrics.providers.move_down(provider);
                                        changed = true;
                                    }
                                    if idx > 0 && ui.small_button("↑").clicked() {
                                        app.exp_prefs.lyrics.providers.move_up(provider);
                                        changed = true;
                                    }
                                },
                            );
                        });
                    }
                    if app.exp_prefs.lyrics.providers != prev_providers {
                        app.clear_lyrics_prefetch();
                    }
                    if let Some(report) = &app.lyrics_lookup_report {
                        ui.add_space(4.0);
                        theme::text(
                            ui,
                            format!(
                                "{}: {}",
                                app.locale.liquid("Active track", "Текущий трек"),
                                report.localized_summary_badge(app.locale)
                            ),
                            theme::semibold(12.0),
                            palette.accent,
                        );
                        if let Some(attr) = &report.attribution {
                            theme::text(
                                ui,
                                format!("{}: {attr}", app.locale.liquid("Attribution", "Источник")),
                                theme::regular(11.5),
                                palette.secondary,
                            );
                        }
                    }
                },
            );
        });

    if changed {
        app.exp_prefs.lyrics.sanitize();
        app.exp_prefs.liquid_glass.sanitize();
        if !app.exp_prefs.stage_active() && app.show_queue_panel && app.show_lyrics_panel {
            app.show_lyrics_panel = false;
        }
        app.save_experimental_prefs();
    }
}

fn section_card(ui: &mut Ui, palette: &Palette, title: &str, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::text(ui, title, theme::bold(14.5), palette.text);
            ui.add_space(8.0);
            body(ui);
        });
}

fn slider_row(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    val: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized([150.0, 20.0], egui::Label::new(
            egui::RichText::new(label).font(theme::regular(12.5)).color(palette.secondary),
        ));
        changed = ui.add(egui::Slider::new(val, range)).changed();
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_track_tint_disables_cleanly_when_sync_is_off() {
        let blue = Color32::from_rgb(40, 120, 240);
        let red = Color32::from_rgb(220, 60, 70);
        assert_eq!(target_track_tint(true, Some(red), Some(blue)), Some(blue));
        assert_eq!(target_track_tint(true, Some(red), None), Some(red));
        assert_eq!(target_track_tint(true, None, None), None);
        assert_eq!(target_track_tint(false, Some(red), Some(blue)), None);
        assert_eq!(target_track_tint(false, Some(red), None), None);
    }

    #[test]
    fn glass_grid_margins_keep_exact_8px_edges_and_gutters() {
        let sidebar = glass_sidebar_outer_margin();
        let bar = glass_player_bar_outer_margin();
        let right_outer = glass_right_panel_outer_margin(true);
        let right_inner = glass_right_panel_outer_margin(false);

        // Outer window edges match pixel-for-pixel.
        assert_eq!(sidebar.left, GLASS_OUTER);
        assert_eq!(bar.left, GLASS_OUTER);
        assert_eq!(bar.right, GLASS_OUTER);
        assert_eq!(bar.bottom, GLASS_OUTER);
        assert_eq!(right_outer.right, GLASS_OUTER);
        assert_eq!(sidebar.top, GLASS_OUTER);
        assert_eq!(right_outer.top, GLASS_OUTER);
        assert_eq!(right_inner.top, GLASS_OUTER);

        // Every internal vertical and horizontal boundary sums to exact 8px.
        assert_eq!(sidebar.bottom + bar.top, GLASS_OUTER);
        assert_eq!(right_outer.bottom + bar.top, GLASS_OUTER);
        assert_eq!(right_inner.bottom + bar.top, GLASS_OUTER);
        assert_eq!(right_inner.right + right_outer.left, GLASS_OUTER);

        // Central panel adapts cleanly for all 4 sidebar/right-panel visibility states.
        for sidebar_visible in [false, true] {
            for right_visible in [false, true] {
                let central = glass_central_outer_margin(sidebar_visible, right_visible);
                assert_eq!(central.top, GLASS_OUTER);
                assert_eq!(central.bottom + bar.top, GLASS_OUTER);
                if sidebar_visible {
                    assert_eq!(sidebar.right + central.left, GLASS_OUTER);
                } else {
                    assert_eq!(central.left, GLASS_OUTER);
                }
                if right_visible {
                    assert_eq!(central.right + right_outer.left, GLASS_OUTER);
                } else {
                    assert_eq!(central.right, GLASS_OUTER);
                }
            }
        }
    }

    #[test]
    fn glass_grid_egui_panels_align_pixel_for_pixel() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let outer = f32::from(GLASS_OUTER);

        for (sidebar_on, queue_on, lyrics_on, friends_on) in [
            (true, false, true, false),
            (true, true, true, false),
            (true, false, false, true),
            (true, false, false, false),
            (false, false, true, false),
            (false, false, false, false),
        ] {
            let ctx = egui::Context::default();
            let mut bar_card = Rect::NOTHING;
            let mut sidebar_card = None;
            let mut queue_card = None;
            let mut lyrics_card = None;
            let mut friends_card = None;
            let mut central_card = Rect::NOTHING;

            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    egui::Panel::bottom("player-bar")
                        .exact_size(theme::PLAYER_BAR_HEIGHT + 4.0)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(
                            Frame::new()
                                .fill(Color32::TRANSPARENT)
                                .outer_margin(glass_player_bar_outer_margin())
                                .inner_margin(Margin::symmetric(16, 4)),
                        )
                        .show(ui, |ui| {
                            bar_card = ui.max_rect().expand2(egui::vec2(16.0, 4.0));
                        });

                    if sidebar_on {
                        egui::Panel::left("sidebar")
                            .resizable(true)
                            .default_size(250.0)
                            .show_separator_line(false)
                            .frame(
                                Frame::new()
                                    .fill(Color32::TRANSPARENT)
                                    .outer_margin(glass_sidebar_outer_margin())
                                    .inner_margin(Margin {
                                        left: 12,
                                        right: 8,
                                        top: 12,
                                        bottom: 8,
                                    }),
                            )
                            .show(ui, |ui| {
                                sidebar_card = Some(Rect::from_min_max(
                                    egui::pos2(
                                        ui.max_rect().left() - 12.0,
                                        ui.max_rect().top() - 12.0,
                                    ),
                                    egui::pos2(
                                        ui.max_rect().right() + 8.0,
                                        ui.max_rect().bottom() + 8.0,
                                    ),
                                ));
                                ui.allocate_space(ui.available_size());
                            });
                    }

                    if queue_on {
                        egui::Panel::right("queue-panel")
                            .resizable(true)
                            .default_size(300.0)
                            .show_separator_line(false)
                            .frame(
                                Frame::new()
                                    .fill(Color32::TRANSPARENT)
                                    .outer_margin(glass_right_panel_outer_margin(true))
                                    .inner_margin(Margin::symmetric(12, 12)),
                            )
                            .show(ui, |ui| {
                                queue_card = Some(ui.max_rect().expand(12.0));
                                ui.allocate_space(ui.available_size());
                            });
                    }

                    if lyrics_on {
                        egui::Panel::right("lyrics-panel")
                            .resizable(true)
                            .default_size(320.0)
                            .show_separator_line(false)
                            .frame(
                                Frame::new()
                                    .fill(Color32::TRANSPARENT)
                                    .outer_margin(glass_right_panel_outer_margin(!queue_on))
                                    .inner_margin(Margin::symmetric(14, 12)),
                            )
                            .show(ui, |ui| {
                                lyrics_card = Some(ui.max_rect().expand2(egui::vec2(14.0, 12.0)));
                                ui.allocate_space(ui.available_size());
                            });
                    }

                    if friends_on {
                        egui::Panel::right("friends-panel")
                            .resizable(true)
                            .default_size(300.0)
                            .show_separator_line(false)
                            .frame(
                                Frame::new()
                                    .fill(Color32::TRANSPARENT)
                                    .outer_margin(glass_right_panel_outer_margin(
                                        !queue_on && !lyrics_on,
                                    ))
                                    .inner_margin(Margin::symmetric(12, 12)),
                            )
                            .show(ui, |ui| {
                                friends_card = Some(ui.max_rect().expand(12.0));
                                ui.allocate_space(ui.available_size());
                            });
                    }

                    egui::CentralPanel::default()
                        .frame(
                            Frame::new()
                                .fill(Color32::TRANSPARENT)
                                .outer_margin(glass_central_outer_margin(
                                    sidebar_on,
                                    queue_on || lyrics_on || friends_on,
                                ))
                                .inner_margin(Margin::symmetric(6, 4)),
                        )
                        .show(ui, |ui| {
                            central_card = ui.max_rect().expand2(egui::vec2(6.0, 4.0));
                        });
                },
            );
            output.textures_delta.clear();

            assert!(
                (bar_card.left() - outer).abs() < 0.01,
                "bar_card={bar_card:?}"
            );
            assert!(
                (bar_card.right() - (screen.right() - outer)).abs() < 0.01,
                "bar_card={bar_card:?}"
            );
            assert!(
                (bar_card.bottom() - (screen.bottom() - outer)).abs() < 0.01,
                "bar_card={bar_card:?}"
            );

            assert!(
                (central_card.top() - outer).abs() < 0.01,
                "central_card={central_card:?}"
            );
            assert!(
                ((bar_card.top() - central_card.bottom()) - outer).abs() < 0.01,
                "bar_card={bar_card:?} central_card={central_card:?}"
            );

            if let Some(sb) = sidebar_card {
                assert!(
                    (sb.left() - bar_card.left()).abs() < 0.01,
                    "sb={sb:?} bar_card={bar_card:?}"
                );
                assert!(
                    (sb.top() - central_card.top()).abs() < 0.01,
                    "sb={sb:?} central_card={central_card:?}"
                );
                assert!(
                    (sb.bottom() - central_card.bottom()).abs() < 0.01,
                    "sb={sb:?} central_card={central_card:?}"
                );
                assert!(
                    ((central_card.left() - sb.right()) - outer).abs() < 0.01,
                    "sb={sb:?} central_card={central_card:?} bar_card={bar_card:?}"
                );
            } else {
                assert!(
                    (central_card.left() - bar_card.left()).abs() < 0.01,
                    "central_card={central_card:?} bar_card={bar_card:?}"
                );
            }

            let right_cards: Vec<Rect> = [friends_card, lyrics_card, queue_card]
                .into_iter()
                .flatten()
                .collect();
            if right_cards.is_empty() {
                assert!(
                    (central_card.right() - bar_card.right()).abs() < 0.01,
                    "central_card={central_card:?} bar_card={bar_card:?}"
                );
            } else {
                assert!(
                    ((right_cards[0].left() - central_card.right()) - outer).abs() < 0.01,
                    "right_cards={right_cards:?} central_card={central_card:?}"
                );
                for pair in right_cards.windows(2) {
                    assert!(
                        ((pair[1].left() - pair[0].right()) - outer).abs() < 0.01,
                        "pair={pair:?}"
                    );
                }
                let outermost = *right_cards.last().unwrap();
                assert!(
                    (outermost.right() - bar_card.right()).abs() < 0.01,
                    "outermost={outermost:?} bar_card={bar_card:?}"
                );
                for card in right_cards {
                    assert!(
                        (card.top() - central_card.top()).abs() < 0.01,
                        "card={card:?} central_card={central_card:?}"
                    );
                    assert!(
                        (card.bottom() - central_card.bottom()).abs() < 0.01,
                        "card={card:?} central_card={central_card:?}"
                    );
                }
            }
        }
    }
}
