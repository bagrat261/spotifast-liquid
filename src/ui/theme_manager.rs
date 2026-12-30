//! Native Theme Manager Studio (Phase 0.4).
//!
//! Supports:
//! - Original Spotifast appearance (disables Liquid Glass cleanly)
//! - Liquid Glass Dark, Liquid Glass OLED (true-black), and Liquid Glass Light
//! - Built-in curated & user-saved custom color schemes with live RGB color pickers
//! - Spicetify `color.ini` and supported CSS custom property (`--spice-*`, `--liquify-*`) import
//! - Honest diagnostics listing unsupported Chromium CSS selectors / SVG filters
//! - Instant live preview with 1-click Revert Preview
//! - Theme export (`color.ini` and `spotifast-theme.json`) off the UI thread
//! - Reset to defaults

use egui::{Color32, CornerRadius, Frame, Margin, Stroke, Ui};

use crate::app::App;
use crate::experimental_prefs::{LiquidGlassPrefs, LiquidGlassVariant};
use crate::model::{Action, Dialog};
use crate::theme::{self, Icon, Palette};
use crate::theme_import::{SavedThemeScheme, builtin_custom_schemes};

/// Profile menu entry opening the Native Theme Manager.
pub fn profile_menu_item(ui: &mut fastframe_ui::MenuUi<'_>, app: &mut App) {
    if super::widgets::menu_item(
        ui,
        &app.palette,
        Some(Icon::Sun),
        "Theme Manager",
    ) {
        app.theme_manager_snapshot = Some((
            app.exp_prefs.liquid_glass.clone(),
            app.exp_prefs.lyrics.enabled,
        ));
        app.actions.push(Action::ShowDialog(Dialog::ThemeManager));
    }
}

/// Renders the Native Theme Manager inside `Dialog::ThemeManager`.
pub fn show(app: &mut App, ui: &mut Ui) {
    let palette = app.palette;
    if app.theme_manager_snapshot.is_none() {
        app.theme_manager_snapshot = Some((
            app.exp_prefs.liquid_glass.clone(),
            app.exp_prefs.lyrics.enabled,
        ));
    }

    let mut changed = false;

    // --- Header ---
    ui.horizontal(|ui| {
        theme::text(ui, "Native Theme Manager", theme::bold(20.0), palette.text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::pill_button(ui, &palette, "Reset Defaults", false).clicked() {
                app.exp_prefs.liquid_glass = LiquidGlassPrefs::default();
                changed = true;
                app.toast("Reset theme to Original Spotifast defaults");
            }
            if let Some((snap_lg, snap_lyrics_enabled)) = app.theme_manager_snapshot.clone()
                && (snap_lg != app.exp_prefs.liquid_glass
                    || snap_lyrics_enabled != app.exp_prefs.lyrics.enabled)
                && theme::pill_button(ui, &palette, "Revert Preview", false).clicked()
            {
                app.exp_prefs.liquid_glass = snap_lg;
                app.exp_prefs.lyrics.enabled = snap_lyrics_enabled;
                changed = true;
            }
        });
    });
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            egui::RichText::new(
                "Live-preview built-in presets, custom color schemes, and Spicetify color.ini / CSS variable imports. Original Liquify Chromium user.css is not executed; Liquid Glass is a clean-room native equivalent.",
            )
            .font(theme::regular(12.0))
            .color(palette.secondary),
        )
        .wrap(),
    );
    ui.add_space(10.0);

    egui::ScrollArea::vertical()
        .id_salt("theme-manager-scroll")
        .max_height(460.0)
        .show(ui, |ui| {
            // --- 1. Core Built-In Presets ---
            card(ui, &palette, "Built-In Appearances (Live Preview)", |ui| {
                egui::Grid::new("theme-manager-builtin-grid")
                    .num_columns(4)
                    .spacing([10.0, 10.0])
                    .show(ui, |ui| {
                        let is_orig = !app.exp_prefs.liquid_glass.enabled
                            && app.exp_prefs.liquid_glass.imported_palette.is_none();
                        if preset_tile(
                            ui,
                            &palette,
                            "Original Spotifast",
                            "Untouched native look",
                            [
                                Color32::from_rgb(0x12, 0x12, 0x12),
                                Color32::from_rgb(0x1E, 0xD7, 0x60),
                            ],
                            is_orig,
                        ) {
                            app.exp_prefs.liquid_glass.enabled = false;
                            app.exp_prefs.liquid_glass.imported_theme_name = None;
                            app.exp_prefs.liquid_glass.imported_palette = None;
                            app.exp_prefs.liquid_glass.imported_diagnostics.clear();
                            changed = true;
                        }

                        let is_dark = app.exp_prefs.liquid_glass.enabled
                            && app.exp_prefs.liquid_glass.variant == LiquidGlassVariant::Dark
                            && app.exp_prefs.liquid_glass.imported_palette.is_none();
                        if preset_tile(
                            ui,
                            &palette,
                            "Liquid Glass Dark",
                            "Frosted obsidian + glow",
                            [
                                Color32::from_rgb(0x12, 0x18, 0x26),
                                Color32::from_rgb(0x38, 0xBD, 0xF8),
                            ],
                            is_dark,
                        ) {
                            app.exp_prefs.liquid_glass.enabled = true;
                            app.exp_prefs.liquid_glass.variant = LiquidGlassVariant::Dark;
                            app.exp_prefs.liquid_glass.imported_palette = None;
                            app.exp_prefs.liquid_glass.imported_theme_name = None;
                            changed = true;
                        }

                        let is_oled = app.exp_prefs.liquid_glass.enabled
                            && app.exp_prefs.liquid_glass.variant == LiquidGlassVariant::Oled
                            && app.exp_prefs.liquid_glass.imported_palette.is_none();
                        if preset_tile(
                            ui,
                            &palette,
                            "Liquid Glass OLED",
                            "True #000000 + aurora",
                            [
                                Color32::BLACK,
                                Color32::from_rgb(0xA8, 0x55, 0xF7),
                            ],
                            is_oled,
                        ) {
                            app.exp_prefs.liquid_glass.enabled = true;
                            app.exp_prefs.liquid_glass.variant = LiquidGlassVariant::Oled;
                            app.exp_prefs.liquid_glass.imported_palette = None;
                            app.exp_prefs.liquid_glass.imported_theme_name = None;
                            changed = true;
                        }

                        let is_light = app.exp_prefs.liquid_glass.enabled
                            && app.exp_prefs.liquid_glass.variant == LiquidGlassVariant::Light
                            && app.exp_prefs.liquid_glass.imported_palette.is_none();
                        if preset_tile(
                            ui,
                            &palette,
                            "Liquid Glass Light",
                            "Luminous frosted glass",
                            [
                                Color32::from_rgb(0xF1, 0xF5, 0xF9),
                                Color32::from_rgb(0x02, 0x84, 0xC7),
                            ],
                            is_light,
                        ) {
                            app.exp_prefs.liquid_glass.enabled = true;
                            app.exp_prefs.liquid_glass.variant = LiquidGlassVariant::Light;
                            app.exp_prefs.liquid_glass.imported_palette = None;
                            app.exp_prefs.liquid_glass.imported_theme_name = None;
                            changed = true;
                        }
                        ui.end_row();
                        use crate::experimental_prefs::StageStyle;
                        for (style, name, detail, accent) in [
                            (StageStyle::Classic, "Liquid Stage A", "Classic", Color32::from_gray(230)),
                            (StageStyle::Flow, "Liquid Stage B", "Whole app", Color32::from_rgb(128, 209, 255)),
                            (StageStyle::FullscreenFlow, "Stage A + B", "B in full screen", Color32::from_rgb(190, 166, 255)),
                        ] {
                            let selected = app.exp_prefs.stage_active()
                                && app.exp_prefs.liquid_glass.stage_style == style
                                && app.exp_prefs.liquid_glass.imported_palette.is_none();
                            if preset_tile(ui, &palette, name, detail, [Color32::from_gray(9), accent], selected) {
                                let glass = &mut app.exp_prefs.liquid_glass;
                                glass.enabled = true;
                                glass.variant = LiquidGlassVariant::Stage;
                                glass.stage_style = style;
                                glass.imported_palette = None;
                                glass.imported_theme_name = None;
                                glass.imported_diagnostics.clear();
                                app.exp_prefs.lyrics.enabled = true;
                                changed = true;
                            }
                        }
                        ui.end_row();
                    });
            });

            ui.add_space(10.0);

            // --- 2. Curated & Saved Custom Color Schemes ---
            card(ui, &palette, "Curated & Custom Color Schemes", |ui| {
                egui::Grid::new("theme-manager-schemes-grid")
                    .num_columns(4)
                    .spacing([10.0, 10.0])
                    .show(ui, |ui| {
                        let schemes = builtin_custom_schemes();
                        for (idx, scheme) in schemes.into_iter().enumerate() {
                            let active = app
                                .exp_prefs
                                .liquid_glass
                                .imported_theme_name
                                .as_deref()
                                == Some(scheme.name.as_str());
                            if preset_tile(
                                ui,
                                &palette,
                                &scheme.name,
                                if scheme.palette.dark { "Dark custom" } else { "Light custom" },
                                [scheme.palette.window, scheme.palette.accent],
                                active,
                            ) {
                                apply_saved_scheme(&mut app.exp_prefs.liquid_glass, &scheme);
                                changed = true;
                            }
                            if idx % 4 == 3 {
                                ui.end_row();
                            }
                        }
                    });

                if !app.exp_prefs.saved_themes.is_empty() {
                    ui.add_space(6.0);
                    theme::text(ui, "Your Saved Schemes:", theme::semibold(12.5), palette.secondary);
                    let mut remove_idx: Option<usize> = None;
                    let saved = app.exp_prefs.saved_themes.clone();
                    ui.horizontal_wrapped(|ui| {
                        for (idx, scheme) in saved.iter().enumerate() {
                            let active = app
                                .exp_prefs
                                .liquid_glass
                                .imported_theme_name
                                .as_deref()
                                == Some(scheme.name.as_str());
                            ui.horizontal(|ui| {
                                if ui.selectable_label(active, &scheme.name).clicked() {
                                    apply_saved_scheme(&mut app.exp_prefs.liquid_glass, scheme);
                                    changed = true;
                                }
                                if ui.small_button("×").on_hover_text("Delete saved scheme").clicked() {
                                    remove_idx = Some(idx);
                                }
                            });
                        }
                    });
                    if let Some(i) = remove_idx {
                        app.exp_prefs.saved_themes.remove(i);
                        changed = true;
                    }
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                theme::text(ui, "Custom Palette Editor (Live):", theme::semibold(12.5), palette.text);
                let mut custom_pal = app
                    .exp_prefs
                    .liquid_glass
                    .imported_palette
                    .unwrap_or(palette);
                let mut pal_edited = false;
                ui.horizontal_wrapped(|ui| {
                    pal_edited |= color_swatch_edit(ui, "Accent", &mut custom_pal.accent);
                    pal_edited |= color_swatch_edit(ui, "Window", &mut custom_pal.window);
                    pal_edited |= color_swatch_edit(ui, "Panel", &mut custom_pal.panel);
                    pal_edited |= color_swatch_edit(ui, "Surface", &mut custom_pal.surface);
                    pal_edited |= color_swatch_edit(ui, "Text", &mut custom_pal.text);
                });
                if pal_edited {
                    custom_pal.accent_hover = custom_pal.accent;
                    app.exp_prefs.liquid_glass.imported_palette = Some(custom_pal);
                    if app.exp_prefs.liquid_glass.imported_theme_name.is_none() {
                        app.exp_prefs.liquid_glass.imported_theme_name = Some("Custom".into());
                    }
                    changed = true;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [180.0, 22.0],
                        egui::TextEdit::singleline(&mut app.theme_manager_new_name)
                            .hint_text("Scheme name…"),
                    );
                    if theme::pill_button(ui, &palette, "Save Custom Scheme", false).clicked() {
                        let name = if app.theme_manager_new_name.trim().is_empty() {
                            format!("Custom {}", app.exp_prefs.saved_themes.len() + 1)
                        } else {
                            app.theme_manager_new_name.trim().to_string()
                        };
                        let scheme = SavedThemeScheme {
                            name: name.clone(),
                            palette: custom_pal,
                            liquid_glass: app.exp_prefs.liquid_glass.enabled,
                            variant: app.exp_prefs.liquid_glass.variant,
                            transparency: app.exp_prefs.liquid_glass.transparency,
                            corner_radius: app.exp_prefs.liquid_glass.corner_radius,
                            blur_strength: app.exp_prefs.liquid_glass.blur_strength,
                        };
                        app.exp_prefs.saved_themes.retain(|s| s.name != name);
                        app.exp_prefs.saved_themes.push(scheme);
                        app.exp_prefs.liquid_glass.imported_theme_name = Some(name.clone());
                        app.theme_manager_new_name.clear();
                        changed = true;
                        app.toast(format!("Saved custom theme '{name}'"));
                    }
                });
            });

            ui.add_space(10.0);

            // --- 3. Liquid Glass Tuning ---
            card(ui, &palette, "Liquid Glass Surface Parameters", |ui| {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui
                        .checkbox(&mut app.exp_prefs.liquid_glass.enabled, "Enable Liquid Glass")
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut app.exp_prefs.liquid_glass.floating_player_bar,
                            "Floating playback bar",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut app.exp_prefs.liquid_glass.animated_background,
                            "Animated GPU backdrop",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut app.exp_prefs.liquid_glass.dynamic_album_colors,
                            "Dynamic album colors",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut app.exp_prefs.liquid_glass.sync_ui_colors_with_track,
                            "Sync interface colors with playing track",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut app.exp_prefs.liquid_glass.refraction_highlights,
                            "Refraction & specular rim",
                        )
                        .changed();
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Opacity:");
                    changed |= ui
                        .add(egui::Slider::new(
                            &mut app.exp_prefs.liquid_glass.transparency,
                            0.35..=0.92,
                        ))
                        .changed();
                    ui.label("Radius:");
                    changed |= ui
                        .add(egui::Slider::new(
                            &mut app.exp_prefs.liquid_glass.corner_radius,
                            4.0..=28.0,
                        ))
                        .changed();
                });
                ui.horizontal(|ui| {
                    ui.label("Frost Depth:");
                    changed |= ui
                        .add(egui::Slider::new(
                            &mut app.exp_prefs.liquid_glass.blur_strength,
                            0.0..=1.0,
                        ))
                        .changed();
                });
            });

            ui.add_space(10.0);

            // --- 4. Import & Export (Spicetify color.ini / CSS variables / JSON) ---
            card(ui, &palette, "Spicetify Import & Theme Export", |ui| {
                ui.horizontal_wrapped(|ui| {
                    if theme::pill_button(ui, &palette, "Import color.ini / user.css…", true)
                        .clicked()
                    {
                        app.pick_and_import_spicetify_theme(ui.ctx());
                    }
                    if theme::pill_button(ui, &palette, "Export color.ini…", false).clicked() {
                        app.export_active_theme(false, ui.ctx());
                    }
                    if theme::pill_button(ui, &palette, "Export theme.json…", false).clicked() {
                        app.export_active_theme(true, ui.ctx());
                    }
                });

                if let Some(name) = &app.exp_prefs.liquid_glass.imported_theme_name {
                    ui.add_space(6.0);
                    theme::text(
                        ui,
                        format!("Active scheme: {name}"),
                        theme::semibold(12.5),
                        palette.accent,
                    );
                }
                if !app.exp_prefs.liquid_glass.imported_diagnostics.is_empty() {
                    ui.add_space(4.0);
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
                } else {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                "Supported CSS subset: --spice-* palette variables & --liquify-* blur/radius/opacity variables. Arbitrary DOM selectors, @keyframes, CSS backdrop-filter, and SVG feDisplacementMap filters are reported as unsupported.",
                            )
                            .font(theme::regular(11.5))
                            .color(palette.dim),
                        )
                        .wrap(),
                    );
                }
            });
        });

    if changed {
        app.exp_prefs.liquid_glass.sanitize();
        if !app.exp_prefs.stage_active() && app.show_queue_panel && app.show_lyrics_panel {
            app.show_lyrics_panel = false;
        }
        app.save_experimental_prefs();
    }
}

fn apply_saved_scheme(lg: &mut LiquidGlassPrefs, scheme: &SavedThemeScheme) {
    lg.enabled = scheme.liquid_glass;
    lg.variant = scheme.variant;
    lg.transparency = scheme.transparency;
    lg.corner_radius = scheme.corner_radius;
    lg.blur_strength = scheme.blur_strength;
    lg.imported_theme_name = Some(scheme.name.clone());
    lg.imported_palette = Some(scheme.palette);
    lg.imported_diagnostics.clear();
}

fn preset_tile(
    ui: &mut Ui,
    palette: &Palette,
    title: &str,
    subtitle: &str,
    swatches: [Color32; 2],
    selected: bool,
) -> bool {
    let tile_size = egui::vec2(148.0, 68.0);
    let (rect, response) = ui.allocate_exact_size(tile_size, egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            palette.surface_active
        } else if response.hovered() {
            palette.surface_hover
        } else {
            palette.window
        };
        let stroke = Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected { palette.accent } else { palette.outline },
        );
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(10), fill);
        painter.rect_stroke(rect, CornerRadius::same(10), stroke, egui::StrokeKind::Inside);

        for (i, sw) in swatches.iter().enumerate() {
            let sw_rect = egui::Rect::from_min_size(
                rect.left_top() + egui::vec2(10.0 + i as f32 * 20.0, 10.0),
                egui::vec2(14.0, 14.0),
            );
            painter.rect_filled(sw_rect, CornerRadius::same(4), *sw);
            painter.rect_stroke(
                sw_rect,
                CornerRadius::same(4),
                Stroke::new(0.8, palette.outline),
                egui::StrokeKind::Inside,
            );
        }
        painter.text(
            rect.left_top() + egui::vec2(10.0, 31.0),
            egui::Align2::LEFT_TOP,
            title,
            theme::semibold(12.0),
            palette.text,
        );
        painter.text(
            rect.left_top() + egui::vec2(10.0, 48.0),
            egui::Align2::LEFT_TOP,
            subtitle,
            theme::regular(10.5),
            palette.secondary,
        );
    }
    response.clicked()
}

fn color_swatch_edit(ui: &mut Ui, label: &str, color: &mut Color32) -> bool {
    let mut edited = false;
    ui.horizontal(|ui| {
        ui.label(label);
        edited = ui.color_edit_button_srgba(color).changed();
    });
    edited
}

fn card(ui: &mut Ui, palette: &Palette, title: &str, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::text(ui, title, theme::bold(14.0), palette.text);
            ui.add_space(6.0);
            body(ui);
        });
}
