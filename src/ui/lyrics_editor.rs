//! Native `egui` Lyrics Synchronization Editor dialog (Phase 0.4).
//!
//! Features:
//! - Edit line timestamps (`start_ms`, `end_ms`) and word timestamps directly
//! - Tap-to-Sync (Line mode or Word mode) driven by Spacebar or button during live playback
//! - Playback preview controls (Play/Pause, Seek to line, `-2s`/`+2s` jump, live clock)
//! - Global and per-track timing offsets + bulk timestamp shifting
//! - Full Undo / Redo history (`Ctrl+Z` / `Ctrl+Y`)
//! - Import & Export (`.ttml`, `.elrc`, `.lrc`, `.txt`) off the UI thread
//! - Non-destructive local storage (`UserLyricsStore`) preserving original provider data

use std::time::Instant;

use egui::{Color32, CornerRadius, Frame, Margin, Stroke, Ui};

use crate::app::App;
use crate::lyrics_engine::{
    DuetSide, LyricsExportFormat, TimingPrecision, VocalRole, format_lrc_clock,
};
use crate::model::Action;
use crate::theme::{self, Icon};

/// Renders the native Lyrics Synchronization Editor inside `Dialog::LyricsEditor`.
pub fn show(app: &mut App, ui: &mut Ui) {
    let palette = app.palette;

    if app.lyrics_editor.is_none() {
        app.open_lyrics_editor();
    }
    let Some(mut session) = app.lyrics_editor.take() else {
        theme::text(
            ui,
            "Start playing a track to edit or synchronize its lyrics.",
            theme::regular(14.0),
            palette.secondary,
        );
        return;
    };

    // Sync live playback clock for Tap-to-Sync & preview
    let now_inst = Instant::now();
    let (live_pos_ms, is_playing, duration_ms) = if let Some(now) = app.now_playing() {
        app.lyrics_clock.sync_frame(
            &now.uri,
            now.position_ms,
            now.duration_ms,
            now.playing,
            now_inst,
        );
        (
            app.lyrics_clock.position_at(now_inst),
            now.playing,
            now.duration_ms,
        )
    } else {
        (0, false, 0)
    };

    // Keyboard shortcuts inside editor when no TextEdit has focus
    let typing = ui.ctx().egui_wants_keyboard_input();
    if !typing {
        let (undo_key, redo_key, space_key) = ui.input(|i| {
            let cmd = i.modifiers.command;
            let undo = cmd && !i.modifiers.shift && i.key_pressed(egui::Key::Z);
            let redo = (cmd && i.key_pressed(egui::Key::Y))
                || (cmd && i.modifiers.shift && i.key_pressed(egui::Key::Z));
            let space = i.key_pressed(egui::Key::Space);
            (undo, redo, space)
        });
        if undo_key {
            session.undo();
        } else if redo_key {
            session.redo();
        } else if space_key && session.tap_sync_active {
            session.tap_stamp_at(live_pos_ms);
        }
    }

    // --- Header ---
    ui.horizontal(|ui| {
        let dirty_mark = if session.dirty { " *" } else { "" };
        theme::text(
            ui,
            format!("Lyrics Sync Editor{dirty_mark}"),
            theme::bold(20.0),
            palette.text,
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::pill_button(ui, &palette, "Save Local Edit", true).clicked() {
                app.save_lyrics_editor_session(&mut session);
            }
            if session.provider_original.is_some()
                && theme::pill_button(ui, &palette, "Revert to Provider", false).clicked()
            {
                session.revert_to_provider_original();
            }
            ui.add_enabled_ui(session.can_redo(), |ui| {
                if ui.button("Redo").clicked() {
                    session.redo();
                }
            });
            ui.add_enabled_ui(session.can_undo(), |ui| {
                if ui.button("Undo").clicked() {
                    session.undo();
                }
            });
        });
    });

    super::advanced_lyrics::show_unison_credit(ui, &session.working);

    let prec_label = match session.working.precision {
        TimingPrecision::Syllable => "Syllable-synced",
        TimingPrecision::Word => "Word-synced",
        TimingPrecision::Line => "Line-synced",
        TimingPrecision::Plain => "Plain text",
    };
    ui.horizontal_wrapped(|ui| {
        theme::text(
            ui,
            format!("{} — {}  ·  {}", session.track_title, session.track_artist, prec_label),
            theme::regular(12.5),
            palette.secondary,
        );
        if let Some(report) = &app.lyrics_lookup_report
            && let Some(attr) = &report.attribution
        {
            theme::text(
                ui,
                format!("·  Source: {attr}"),
                theme::regular(12.0),
                palette.dim,
            );
        }
    });
    ui.add_space(8.0);

    // --- Live Playback Preview & Tap-to-Sync Bar ---
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if theme::icon_button(
                    ui,
                    if is_playing { Icon::Pause } else { Icon::Play },
                    18.0,
                    palette.text,
                    palette.accent,
                    if is_playing { "Pause preview" } else { "Play preview" },
                )
                .clicked()
                {
                    app.actions.push(Action::TogglePlay);
                }
                if ui.small_button("-2s").clicked() {
                    let target = live_pos_ms.saturating_sub(2_000);
                    app.lyrics_clock.seek(target, now_inst);
                    app.actions.push(Action::Seek(target));
                }
                if ui.small_button("+2s").clicked() {
                    let target = (live_pos_ms + 2_000).min(duration_ms.max(live_pos_ms + 2_000));
                    app.lyrics_clock.seek(target, now_inst);
                    app.actions.push(Action::Seek(target));
                }
                theme::text(
                    ui,
                    format!("Clock: {}", format_lrc_clock(live_pos_ms)),
                    theme::semibold(13.0),
                    palette.accent,
                );
                ui.separator();
                ui.checkbox(&mut session.tap_sync_active, "Tap-to-Sync (Space)");
                ui.selectable_value(&mut session.tap_sync_word_mode, false, "Line");
                ui.selectable_value(&mut session.tap_sync_word_mode, true, "Word");
                if theme::pill_button(
                    ui,
                    &palette,
                    if session.tap_sync_word_mode {
                        "Tap Word Now"
                    } else {
                        "Tap Line Now"
                    },
                    session.tap_sync_active,
                )
                .clicked()
                {
                    session.tap_stamp_at(live_pos_ms);
                }
            });

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                theme::text(ui, "Track Offset:", theme::regular(12.0), palette.secondary);
                let mut track_off = app.lyrics_user_offset_ms;
                if ui
                    .add(
                        egui::DragValue::new(&mut track_off)
                            .range(-10_000..=10_000)
                            .speed(10)
                            .suffix(" ms"),
                    )
                    .changed()
                {
                    app.set_lyrics_offset(track_off);
                }
                ui.add_space(8.0);
                theme::text(ui, "Global Offset:", theme::regular(12.0), palette.secondary);
                if ui
                    .add(
                        egui::DragValue::new(&mut app.exp_prefs.lyrics.global_offset_ms)
                            .range(-5_000..=5_000)
                            .speed(10)
                            .suffix(" ms"),
                    )
                    .changed()
                {
                    app.exp_prefs.lyrics.sanitize();
                    app.save_experimental_prefs();
                }
                ui.add_space(8.0);
                if ui.small_button("Shift All -100ms").clicked() {
                    session.shift_all_timestamps(-100);
                }
                if ui.small_button("Shift All +100ms").clicked() {
                    session.shift_all_timestamps(100);
                }
            });
        });

    if let Some(msg) = &session.status_message {
        ui.add_space(4.0);
        theme::text(ui, msg, theme::regular(12.0), palette.accent);
    }

    ui.add_space(8.0);

    // --- Scrollable Line & Word Timeline ---
    let mut pending_text_edit: Option<(usize, String)> = None;
    let mut pending_timing_edit: Option<(usize, Option<u32>, Option<u32>)> = None;
    let mut pending_nudge: Option<(usize, i32)> = None;
    let mut pending_word_edit: Option<(usize, usize, u32, Option<u32>)> = None;
    let mut pending_prepare_words: Option<usize> = None;
    let mut pending_add_after: Option<usize> = None;
    let mut pending_delete: Option<usize> = None;
    let mut pending_toggle_bg: Option<usize> = None;
    let mut pending_toggle_duet: Option<usize> = None;
    let mut seek_preview_ms: Option<u32> = None;

    egui::ScrollArea::vertical()
        .id_salt("lyrics-editor-lines")
        .max_height(330.0)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let row_outer_w = 752.0_f32.min(ui.available_width());
            ui.set_max_width(row_outer_w);
            let line_count = session.working.lines.len();
            for idx in 0..line_count {
                let is_selected = session.selected_line == idx;
                let line_snapshot = session.working.lines[idx].clone();
                let row_fill = if is_selected {
                    palette.surface_active
                } else if idx % 2 == 0 {
                    palette.surface
                } else {
                    Color32::TRANSPARENT
                };

                Frame::new()
                    .fill(row_fill)
                    .stroke(if is_selected {
                        Stroke::new(1.0, palette.accent)
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        let inner_w = (row_outer_w - 16.0).max(480.0);
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            if ui
                                .selectable_label(is_selected, format!("{:02}", idx + 1))
                                .clicked()
                            {
                                session.selected_line = idx;
                                session.selected_word = None;
                            }
                            if let Some(s) = line_snapshot.start_ms
                                && ui.small_button("▶").on_hover_text("Preview from line").clicked()
                            {
                                seek_preview_ms = Some(s);
                            }
                            let mut start_val = line_snapshot.start_ms.unwrap_or(0);
                            if ui
                                .add(
                                    egui::DragValue::new(&mut start_val)
                                        .range(0..=3_600_000)
                                        .speed(25)
                                        .prefix("S:")
                                        .suffix("ms"),
                                )
                                .changed()
                            {
                                pending_timing_edit =
                                    Some((idx, Some(start_val), line_snapshot.end_ms));
                            }
                            let mut end_val =
                                line_snapshot.end_ms.unwrap_or(start_val.saturating_add(3_000));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut end_val)
                                        .range(0..=3_600_000)
                                        .speed(25)
                                        .prefix("E:")
                                        .suffix("ms"),
                                )
                                .changed()
                            {
                                pending_timing_edit =
                                    Some((idx, line_snapshot.start_ms.or(Some(start_val)), Some(end_val)));
                            }
                            if ui.small_button("-50").clicked() {
                                pending_nudge = Some((idx, -50));
                            }
                            if ui.small_button("+50").clicked() {
                                pending_nudge = Some((idx, 50));
                            }

                            let mut line_text = line_snapshot.text.clone();
                            let edit_w = (ui.available_width() - 172.0).clamp(150.0, 275.0);
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut line_text)
                                        .desired_width(edit_w),
                                )
                                .changed()
                            {
                                pending_text_edit = Some((idx, line_text));
                            }

                            let bg_on = line_snapshot.role == VocalRole::Background;
                            if ui.selectable_label(bg_on, "BG").on_hover_text("Background vocal").clicked() {
                                pending_toggle_bg = Some(idx);
                            }
                            let right_on = line_snapshot.duet == DuetSide::Right;
                            if ui.selectable_label(right_on, "R").on_hover_text("Duet right-align").clicked() {
                                pending_toggle_duet = Some(idx);
                            }
                            if ui.small_button("Words").on_hover_text("Edit per-word timestamps").clicked() {
                                pending_prepare_words = Some(idx);
                            }
                            if ui.small_button("+").on_hover_text("Insert line below").clicked() {
                                pending_add_after = Some(idx);
                            }
                            if line_count > 1 && ui.small_button("×").on_hover_text("Delete line").clicked() {
                                pending_delete = Some(idx);
                            }
                        });

                        // Inline Word-by-Word Timestamp Editor for the selected line
                        if is_selected && !line_snapshot.words.is_empty() {
                            ui.add_space(4.0);
                            egui::Grid::new(("lyrics-editor-words", idx))
                                .num_columns(4)
                                .spacing([6.0, 4.0])
                                .show(ui, |ui| {
                                    for (widx, word) in line_snapshot.words.iter().enumerate() {
                                        let w_sel = session.selected_word == Some(widx);
                                        Frame::new()
                                            .fill(if w_sel {
                                                palette.accent.gamma_multiply(0.25)
                                            } else {
                                                palette.window
                                            })
                                            .stroke(Stroke::new(
                                                1.0,
                                                if w_sel { palette.accent } else { palette.outline },
                                            ))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(6, 3))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    if ui
                                                        .selectable_label(w_sel, &word.text)
                                                        .clicked()
                                                    {
                                                        session.selected_word = Some(widx);
                                                    }
                                                    let mut ws = word.start_ms;
                                                    if ui
                                                        .add(
                                                            egui::DragValue::new(&mut ws)
                                                                .range(0..=3_600_000)
                                                                .speed(10)
                                                                .suffix("ms"),
                                                        )
                                                        .changed()
                                                    {
                                                        pending_word_edit =
                                                            Some((idx, widx, ws, word.end_ms));
                                                    }
                                                });
                                            });
                                        if widx % 4 == 3 {
                                            ui.end_row();
                                        }
                                    }
                                });
                        }
                    });
                ui.add_space(3.0);
            }
        });

    if let Some((idx, txt)) = pending_text_edit {
        session.edit_line_text(idx, txt);
    }
    if let Some((idx, s, e)) = pending_timing_edit {
        session.edit_line_timing(idx, s, e);
    }
    if let Some((idx, delta)) = pending_nudge {
        session.nudge_line_timing(idx, delta);
    }
    if let Some((lidx, widx, ws, we)) = pending_word_edit {
        session.edit_word_timing(lidx, widx, ws, we);
    }
    if let Some(idx) = pending_prepare_words {
        session.prepare_line_for_word_editing(idx);
    }
    if let Some(idx) = pending_add_after {
        session.add_line_after(idx, Some(live_pos_ms), String::new());
    }
    if let Some(idx) = pending_delete {
        session.delete_line(idx);
    }
    if let Some(idx) = pending_toggle_bg {
        session.toggle_vocal_role(idx);
    }
    if let Some(idx) = pending_toggle_duet {
        session.toggle_duet_side(idx);
    }
    if let Some(ms) = seek_preview_ms {
        app.lyrics_clock.seek(ms, now_inst);
        app.actions.push(Action::Seek(ms));
    }

    // --- Import & Export Bar ---
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if theme::pill_button(ui, &palette, "Import .ttml / .lrc…", false).clicked() {
            app.pick_and_import_lyrics_file(ui.ctx());
        }
        ui.separator();
        theme::text(ui, "Export:", theme::semibold(12.5), palette.secondary);
        for fmt in [
            LyricsExportFormat::Ttml,
            LyricsExportFormat::EnhancedLrc,
            LyricsExportFormat::Lrc,
            LyricsExportFormat::Plain,
        ] {
            if ui.button(fmt.label()).clicked() {
                app.export_lyrics_editor_session(&session, fmt, ui.ctx());
            }
        }
    });

    // Keep live clock ticking smoothly while Tap-to-Sync preview is playing
    if is_playing && session.tap_sync_active {
        theme::visualiser_frame(ui.ctx(), Some(30));
    }

    app.lyrics_editor = Some(session);
}
