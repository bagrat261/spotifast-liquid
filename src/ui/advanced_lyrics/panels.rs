//! Original sidebar and fullscreen layouts for the existing themes.
use super::*;

/// Renders the optional Advanced Karaoke Lyrics inside the expandable right sidebar.
pub fn side_panel(app: &mut App, ui: &mut egui::Ui) {
    let prefs = app.exp_prefs.lyrics.clone();
    let max_width = if prefs.sidebar_expanded { 780.0 } else { 560.0 };
    let desired = if prefs.sidebar_expanded {
        app.settings.lyrics_width.max(460.0)
    } else {
        app.settings.lyrics_width
    };
    let fit = crate::ui::yielding_panel(
        ui,
        "lyrics-panel",
        theme::SIDE_PANEL_MIN_WIDTH..=max_width,
        desired,
        ui.available_width() - crate::ui::topbar::least_width(ui.ctx()),
    );

    let glass_on = app.exp_prefs.liquid_glass.enabled;
    let panel_fill = if glass_on {
        Color32::TRANSPARENT
    } else {
        theme::Palette::dark().window
    };
    let outermost_right = !app.show_queue_panel;
    let panel_frame = if glass_on {
        Frame::new()
            .fill(panel_fill)
            .outer_margin(crate::ui::liquid_glass::glass_right_panel_outer_margin(
                outermost_right,
            ))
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

        let window_controls = crate::ui::window_controls_reservation(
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
        && crate::ui::panel_width_chosen(ui, "lyrics-panel", &fit)
    {
        app.settings.lyrics_width = current_width;
        app.actions.push(Action::SettingsChanged);
    }
}

/// Renders the optional Advanced Karaoke Lyrics in Fullscreen or Cinema mode.
/// Preserves MilkDrop backdrop toggle when MilkDrop is active!
pub(super) fn fullscreen(app: &mut App, ui: &mut egui::Ui) {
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
                crate::ui::lyrics::classic_background_for_advanced(app, ui, rect);
            }

            let top = theme::titlebar_inset(ui.ctx()) + 20.0;
            let bottom_reserve = if prefs.show_media_controls { 70.0 } else { 24.0 };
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
                let bar_rect = floating_capsule_rect(rect);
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
            let right_pad = crate::ui::lyrics::fullscreen_right_controls_pad(ui);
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

pub(super) const FLOATING_CAPSULE_HEIGHT: f32 = 44.0;
pub(super) const FLOATING_CAPSULE_BOTTOM_OFFSET: f32 = 34.0;

/// Computes the sleek miniature centered capsule rect for fullscreen Liquid
/// Karaoke (`420..=520 x 44px` on normal windows, clamping gracefully when narrow).
pub(super) fn floating_capsule_rect(viewport: Rect) -> Rect {
    let width = (viewport.width() * 0.44)
        .clamp(420.0, 520.0)
        .min((viewport.width() - 48.0).max(300.0));
    Rect::from_center_size(
        pos2(
            viewport.center().x,
            viewport.bottom() - FLOATING_CAPSULE_BOTTOM_OFFSET,
        ),
        vec2(width, FLOATING_CAPSULE_HEIGHT),
    )
}

fn paint_floating_media_controls(app: &mut App, ui: &mut egui::Ui, rect: Rect, pos_ms: u32) {
    let Some(now) = app.now_playing() else {
        return;
    };
    let album_tint = primary_album_tint(app);
    let play_hover = crate::ui::blend(album_tint, Color32::WHITE, 0.35);
    liquid_shader::paint_glass_surface(
        ui.painter(),
        rect,
        FLOATING_CAPSULE_HEIGHT * 0.5,
        true,
        0.72,
        true,
        Some(album_tint),
    );
    let inner = rect.shrink2(vec2(14.0, 6.0));
    let mut bar = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let gap = 6.0;
    bar.spacing_mut().item_spacing.x = gap;

    if theme::icon_button(
        &mut bar,
        Icon::SkipBack,
        15.0,
        Color32::from_gray(220),
        Color32::WHITE,
        &gettext(app.locale, "Previous"),
    )
    .clicked()
    {
        app.actions.push(Action::Previous);
    }

    let (play_rect, play_resp) = bar.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let play_fill = if play_resp.hovered() {
        play_hover
    } else {
        Color32::WHITE
    };
    bar.painter()
        .circle_filled(play_rect.center(), 15.0, play_fill);
    let play_icon = if now.playing {
        Icon::PauseFilled
    } else {
        Icon::PlayFilled
    };
    let play_glyph = 14.0;
    play_icon
        .image(Color32::from_rgb(14, 18, 26), play_glyph)
        .paint_at(
            &bar,
            Rect::from_center_size(
                play_rect.center() + theme::play_glyph_offset(play_icon, play_glyph),
                egui::Vec2::splat(play_glyph),
            ),
        );
    let play_resp = play_resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(gettext(
            app.locale,
            if now.playing { "Pause" } else { "Play" },
        ));
    if play_resp.clicked() {
        app.actions.push(Action::TogglePlay);
    }

    if theme::icon_button(
        &mut bar,
        Icon::SkipForward,
        15.0,
        Color32::from_gray(220),
        Color32::WHITE,
        &gettext(app.locale, "Next"),
    )
    .clicked()
    {
        app.actions.push(Action::Next);
    }

    bar.label(
        egui::RichText::new(format_mmss(pos_ms))
            .font(theme::regular(11.5))
            .color(Color32::from_gray(210)),
    );

    // Reserve exact room for duration, hairline, mute button, and sleek volume rail
    // so all controls stay crisp with zero cramping or overflow down to 920px width.
    let dur_text = format_mmss(now.duration_ms);
    let dur_color = Color32::from_gray(180);
    let dur_w = bar
        .painter()
        .layout_no_wrap(dur_text.clone(), theme::regular(11.5), dur_color)
        .size()
        .x;
    let vol_slider_w = if inner.width() < 340.0 { 44.0 } else { 64.0 };
    let vol_icon_w = 15.0 + theme::ICON_BUTTON_PAD;
    let sep_w = 1.0;
    let right_reserve = dur_w + sep_w + vol_icon_w + vol_slider_w + gap * 4.0 + 2.0;
    let remaining_w = (bar.available_width() - right_reserve).max(36.0);
    let (track_rect, track_resp) =
        bar.allocate_exact_size(vec2(remaining_w, 16.0), Sense::click_and_drag());
    let cy = track_rect.center().y;
    let rail = Rect::from_min_max(
        pos2(track_rect.left(), cy - 1.5),
        pos2(track_rect.right(), cy + 1.5),
    );
    bar.painter().rect_filled(
        rail,
        CornerRadius::same(2),
        Color32::from_rgba_unmultiplied(255, 255, 255, 48),
    );
    let frac = if now.duration_ms > 0 {
        (pos_ms as f32 / now.duration_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let filled = Rect::from_min_max(
        rail.min,
        pos2(rail.left() + rail.width() * frac, rail.bottom()),
    );
    bar.painter()
        .rect_filled(filled, CornerRadius::same(2), Color32::WHITE);
    if track_resp.hovered() || track_resp.dragged() {
        let thumb_x = rail.left() + rail.width() * frac;
        bar.painter()
            .circle_filled(pos2(thumb_x, cy), 4.5, Color32::WHITE);
    }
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
            .font(theme::regular(11.5))
            .color(dur_color),
    );

    // Subtle translucent separator hairline between seek & volume controls.
    let (sep_rect, _) = bar.allocate_exact_size(vec2(1.0, 16.0), Sense::hover());
    bar.painter().rect_filled(
        sep_rect,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(255, 255, 255, 38),
    );

    let volume = now.volume_percent;
    let shown = match app.volume_preview {
        Some(fraction) => clamp_volume_percent(fraction),
        None => volume,
    };
    let adjustable = !app.soloist_waiting() && now.can_set_volume;
    let vol_controls = bar.add_enabled_ui(adjustable, |ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let icon = floating_volume_icon(shown);
        let vol_tip = if shown == 0 {
            gettext(app.locale, "Unmute")
        } else {
            gettext(app.locale, "Mute")
        };
        if theme::icon_button(
            ui,
            icon,
            15.0,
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
            pos2(vol_rect.left(), vcy - 1.5),
            pos2(vol_rect.right(), vcy + 1.5),
        );
        ui.painter().rect_filled(
            vrail,
            CornerRadius::same(2),
            Color32::from_rgba_unmultiplied(255, 255, 255, 48),
        );
        let vfrac = (f32::from(shown) / 100.0).clamp(0.0, 1.0);
        let vfilled = Rect::from_min_max(
            vrail.min,
            pos2(vrail.left() + vrail.width() * vfrac, vrail.bottom()),
        );
        ui.painter()
            .rect_filled(vfilled, CornerRadius::same(2), Color32::WHITE);
        if vol_resp.hovered() || vol_resp.dragged() {
            let thumb_x = vrail.left() + vrail.width() * vfrac;
            ui.painter()
                .circle_filled(pos2(thumb_x, vcy), 4.5, Color32::WHITE);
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
