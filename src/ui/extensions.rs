//! Native `egui` integration for Spicetify-compatible JavaScript extensions.
//!
//! All widgets here are strictly generic: they render whatever topbar buttons,
//! playbar buttons, account menu items, context menu items, modals, and
//! shortcuts extensions register through the `Spicetify.*` host API without
//! per-extension special cases.

use egui::{Align, Color32, CornerRadius, Frame, Key, Layout, Margin, Modifiers, RichText, Ui};
use fastframe_ui::MenuUi;

use crate::app::App;
use crate::extensions::{
    ExtensionStatus, ExtensionUiAction, UiModalState, UiSettingFieldKind, UiSettingsSection,
    VirtualFormWidget,
};
use crate::model::{Action, Dialog};
use crate::theme::{self, Icon};

use super::widgets::{menu_item, menu_item_enabled, menu_separator, menu_submenu};

/// Maps common Spicetify icon identifiers / SVG hints to Spotifast's native Lucide icon set.
pub fn map_icon(name: &str) -> Icon {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return Icon::Sparkles;
    }
    match lower.as_str() {
        "heart" | "heart-active" | "like" => Icon::Heart,
        "heart-filled" => Icon::HeartFilled,
        "play" => Icon::Play,
        "pause" => Icon::Pause,
        "shuffle" => Icon::Shuffle,
        "repeat" => Icon::Repeat,
        "repeat-once" | "repeat1" => Icon::Repeat1,
        "skip-forward" | "next" => Icon::SkipForward,
        "skip-back" | "prev" | "previous" => Icon::SkipBack,
        "queue" | "add-to-queue" => Icon::ListEnd,
        "playlist" | "list-music" => Icon::ListMusic,
        "plus" | "plus2px" | "plus-alt" => Icon::Plus,
        "minus" | "x" | "close" => Icon::Minus,
        "check" | "check-alt-fill" => Icon::Check,
        "search" => Icon::Search,
        "settings" | "gear" | "sliders" => Icon::Settings,
        "info" | "information" | "question" => Icon::Info,
        "lyrics" | "mic" => Icon::Mic,
        "volume" | "volume-high" => Icon::Volume2,
        "volume-off" | "mute" => Icon::VolumeX,
        "trash" | "delete" | "block" => Icon::Trash,
        "copy" => Icon::Copy,
        "external-link" | "link" => Icon::ExternalLink,
        "edit" | "pencil" => Icon::Pencil,
        "refresh" | "reload" => Icon::Refresh,
        "clock" | "timer" => Icon::Clock,
        "radio" => Icon::Radio,
        "bookmark" => Icon::Bookmark,
        "artist" | "user" => Icon::User,
        "album" | "disc" => Icon::Disc,
        "track" | "music" => Icon::Music,
        "eye" => Icon::Eye,
        "eye-off" | "hide" => Icon::EyeOff,
        "lock" => Icon::Lock,
        "zap" | "bolt" => Icon::Zap,
        "chart-up" | "stats" => Icon::TrendingUp,
        _ => {
            if lower.contains("heart") {
                Icon::Heart
            } else if lower.contains("shuffle") {
                Icon::Shuffle
            } else if lower.contains("repeat") {
                Icon::Repeat
            } else if lower.contains("queue") {
                Icon::ListEnd
            } else if lower.contains("search") {
                Icon::Search
            } else if lower.contains("trash") || lower.contains("delete") {
                Icon::Trash
            } else if lower.contains("setting") || lower.contains("gear") {
                Icon::Settings
            } else if lower.contains("info") {
                Icon::Info
            } else if lower.contains("play") {
                Icon::Play
            } else {
                Icon::Sparkles
            }
        }
    }
}

/// Renders buttons registered via `Spicetify.Topbar.Button`.
/// Early-returns without allocating layout space when no extension buttons exist.
pub fn topbar_buttons(app: &mut App, ui: &mut Ui) {
    let Some(manager) = &app.extensions else {
        return;
    };
    let snap = manager.snapshot();
    if !snap.topbar_buttons.iter().any(|b| !b.hidden) {
        return;
    }
    let palette = app.palette;
    for btn in &snap.topbar_buttons {
        if btn.hidden {
            continue;
        }
        let icon = map_icon(&btn.icon);
        let response = ui.add_enabled_ui(!btn.disabled, |ui| {
            theme::icon_button(
                ui,
                icon,
                19.0,
                palette.secondary,
                palette.text,
                &btn.label,
            )
        });
        if response.inner.clicked() {
            app.actions
                .push(Action::Extension(ExtensionUiAction::TriggerTopbar {
                    ext_id: btn.ext_id.clone(),
                    id: btn.id,
                }));
        }
    }
}

/// Renders buttons and widgets registered via `Spicetify.Playbar.Button` / `Widget`.
/// Early-returns without allocating layout space when none exist.
pub fn playbar_buttons(app: &mut App, ui: &mut Ui) {
    let Some(manager) = &app.extensions else {
        return;
    };
    let snap = manager.snapshot();
    if snap.playbar_buttons.is_empty() {
        return;
    }
    let palette = app.palette;
    for btn in &snap.playbar_buttons {
        let icon = map_icon(&btn.icon);
        let color = if btn.active {
            palette.accent
        } else {
            palette.secondary
        };
        let response = ui.add_enabled_ui(!btn.disabled, |ui| {
            theme::icon_button(ui, icon, 18.0, color, palette.text, &btn.label)
        });
        if response.inner.clicked() {
            app.actions
                .push(Action::Extension(ExtensionUiAction::TriggerPlaybar {
                    ext_id: btn.ext_id.clone(),
                    id: btn.id,
                }));
        }
    }
}

/// Renders subtle semantic status text projected from `.main-nowPlayingBar-volumeBar`
/// (e.g. `volumePercentage.js`). Allocates zero layout space when `None`.
pub fn playbar_status_text(app: &App, ui: &mut Ui) {
    let Some(manager) = &app.extensions else {
        return;
    };
    let snap = manager.snapshot();
    let Some(text) = snap.playbar_status_text.as_deref() else {
        return;
    };
    ui.label(
        RichText::new(text)
            .font(theme::medium(11.5))
            .color(app.palette.secondary),
    );
}

/// Renders a subtle semantic badge projected from `#queue-panel` / `--queue-remaining`
/// (e.g. `QueueTime.js`). Allocates zero layout space when `None`.
pub fn queue_header_badge(app: &App, ui: &mut Ui) {
    let Some(manager) = &app.extensions else {
        return;
    };
    let snap = manager.snapshot();
    let Some(badge) = snap.queue_header_badge.as_deref() else {
        return;
    };
    ui.label(
        RichText::new(badge)
            .font(theme::regular(12.0))
            .color(app.palette.secondary),
    );
}

/// Renders declarative `Spicetify.SettingsSection` controls for an extension inside `Dialog::Extensions`.
pub fn render_settings_sections(
    app: &mut App,
    ui: &mut Ui,
    sections: &[UiSettingsSection],
    ext_id: &str,
) {
    let palette = app.palette;
    for sec in sections.iter().filter(|s| s.ext_id == ext_id) {
        egui::CollapsingHeader::new(
            RichText::new(format!("Settings: {}", sec.name))
                .font(theme::medium(12.0))
                .color(palette.text),
        )
        .id_salt(("ext-settings-sec", ext_id, &sec.settings_id))
        .show(ui, |ui| {
            for field in &sec.fields {
                ui.horizontal(|ui| {
                    match &field.kind {
                        UiSettingFieldKind::Button { button_text } => {
                            ui.label(
                                RichText::new(&field.description)
                                    .font(theme::regular(12.0))
                                    .color(palette.secondary),
                            );
                            if ui.button(button_text).clicked() {
                                app.actions.push(Action::Extension(
                                    ExtensionUiAction::UpdateSettingField {
                                        ext_id: ext_id.to_string(),
                                        settings_id: sec.settings_id.clone(),
                                        field_id: field.id.clone(),
                                        value_json: "true".into(),
                                    },
                                ));
                            }
                        }
                        UiSettingFieldKind::Toggle { value } => {
                            let mut v = *value;
                            if ui.checkbox(&mut v, &field.description).changed() {
                                app.actions.push(Action::Extension(
                                    ExtensionUiAction::UpdateSettingField {
                                        ext_id: ext_id.to_string(),
                                        settings_id: sec.settings_id.clone(),
                                        field_id: field.id.clone(),
                                        value_json: serde_json::json!(v).to_string(),
                                    },
                                ));
                            }
                        }
                        UiSettingFieldKind::Input { value, placeholder } => {
                            ui.label(
                                RichText::new(&field.description)
                                    .font(theme::regular(12.0))
                                    .color(palette.secondary),
                            );
                            let buf_id = egui::Id::unique((
                                "spicetify-setting-input",
                                ext_id,
                                &sec.settings_id,
                                &field.id,
                            ));
                            let mut buf = ui
                                .ctx()
                                .data(|d| d.get_temp::<String>(buf_id))
                                .unwrap_or_else(|| value.clone());
                            if ui
                                .add(egui::TextEdit::singleline(&mut buf).hint_text(placeholder))
                                .changed()
                            {
                                ui.ctx().data_mut(|d| d.insert_temp(buf_id, buf.clone()));
                                app.actions.push(Action::Extension(
                                    ExtensionUiAction::UpdateSettingField {
                                        ext_id: ext_id.to_string(),
                                        settings_id: sec.settings_id.clone(),
                                        field_id: field.id.clone(),
                                        value_json: serde_json::json!(buf).to_string(),
                                    },
                                ));
                            }
                        }
                        UiSettingFieldKind::Dropdown { value, options } => {
                            ui.label(
                                RichText::new(&field.description)
                                    .font(theme::regular(12.0))
                                    .color(palette.secondary),
                            );
                            let mut selected = value.clone();
                            let mut changed = false;
                            egui::ComboBox::from_id_salt((
                                "spicetify-setting-drop",
                                ext_id,
                                &sec.settings_id,
                                &field.id,
                            ))
                            .selected_text(&selected)
                            .show_ui(ui, |ui| {
                                for opt in options {
                                    if ui
                                        .selectable_value(&mut selected, opt.clone(), opt)
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                            if changed {
                                app.actions.push(Action::Extension(
                                    ExtensionUiAction::UpdateSettingField {
                                        ext_id: ext_id.to_string(),
                                        settings_id: sec.settings_id.clone(),
                                        field_id: field.id.clone(),
                                        value_json: serde_json::json!(selected).to_string(),
                                    },
                                ));
                            }
                        }
                    }
                });
            }
        });
    }
}

/// Renders the Extensions manager entry and any `Spicetify.Menu.Item` / `SubMenu`
/// entries inside Spotifast's account menu.
pub fn account_menu_items(ui: &mut MenuUi<'_>, app: &mut App) {
    let Some(manager) = &app.extensions else {
        return;
    };
    let palette = app.palette;
    let snap = manager.snapshot();

    if menu_item(ui, &palette, Some(Icon::Sparkles), "Extensions") {
        app.actions.push(Action::ShowDialog(Dialog::Extensions));
    }

    if snap.menu_items.is_empty() && snap.menu_submenus.is_empty() {
        return;
    }

    menu_separator(ui, &palette);

    for item in &snap.menu_items {
        let icon = if item.is_enabled {
            Some(Icon::Check)
        } else if !item.icon.is_empty() {
            Some(map_icon(&item.icon))
        } else {
            Some(Icon::Sparkles)
        };
        if menu_item(ui, &palette, icon, &item.name) {
            app.actions
                .push(Action::Extension(ExtensionUiAction::TriggerMenu {
                    ext_id: item.ext_id.clone(),
                    id: item.id,
                }));
        }
    }

    for sub in &snap.menu_submenus {
        let sub_icon = if !sub.icon.is_empty() {
            Some(map_icon(&sub.icon))
        } else {
            Some(Icon::Sparkles)
        };
        menu_submenu(ui, &palette, sub_icon, &sub.name, |sub_ui| {
            sub_ui.ui().set_min_width(200.0);
            sub_ui.ui().set_max_width(300.0);
            for item in &sub.items {
                let icon = if item.is_enabled {
                    Some(Icon::Check)
                } else {
                    None
                };
                if menu_item(sub_ui, &palette, icon, &item.name) {
                    app.actions
                        .push(Action::Extension(ExtensionUiAction::TriggerMenu {
                            ext_id: item.ext_id.clone(),
                            id: item.id,
                        }));
                }
            }
        });
    }
}

/// Renders matching `Spicetify.ContextMenu.Item` and `SubMenu` entries inside
/// Spotifast's native right-click context menus.
pub fn context_menu_items(
    ui: &mut MenuUi<'_>,
    app: &mut App,
    uris: &[String],
    context_uri: Option<&str>,
) {
    let Some(manager) = &app.extensions else {
        return;
    };
    if uris.is_empty() {
        return;
    }
    let snap = manager.snapshot();
    if snap.context_items.is_empty() && snap.context_submenus.is_empty() {
        return;
    }

    // Request exact JS `shouldAdd` evaluation whenever the target changes.
    let target_key = (uris.to_vec(), context_uri.map(str::to_string));
    let eval_id = egui::Id::unique("spotifast-ext-ctx-eval-target");
    let already_requested = ui
        .ui()
        .ctx()
        .data(|d| d.get_temp::<(Vec<String>, Option<String>)>(eval_id))
        .as_ref()
        == Some(&target_key);
    let cache_matches = snap
        .context_eval
        .as_ref()
        .is_some_and(|c| c.uris == uris && c.context_uri.as_deref() == context_uri);
    if !cache_matches && !already_requested {
        ui.ui()
            .ctx()
            .data_mut(|d| d.insert_temp(eval_id, target_key));
        app.actions
            .push(Action::Extension(ExtensionUiAction::EvaluateContextMenu {
                uris: uris.to_vec(),
                context_uri: context_uri.map(str::to_string),
            }));
    }

    let matching_items: Vec<_> = snap
        .context_items
        .iter()
        .filter(|item| {
            snap.is_context_item_visible(
                &item.ext_id,
                item.id,
                &item.uri_types,
                uris,
                context_uri,
            )
        })
        .collect();

    let matching_submenus: Vec<_> = snap
        .context_submenus
        .iter()
        .filter(|sub| {
            snap.is_context_item_visible(&sub.ext_id, sub.id, &sub.uri_types, uris, context_uri)
        })
        .collect();

    if matching_items.is_empty() && matching_submenus.is_empty() {
        return;
    }

    let palette = app.palette;
    menu_separator(ui, &palette);

    for item in matching_items {
        let icon = Some(map_icon(&item.icon));
        if menu_item_enabled(ui, &palette, icon, &item.name, !item.disabled) {
            app.actions
                .push(Action::Extension(ExtensionUiAction::TriggerContextMenu {
                    ext_id: item.ext_id.clone(),
                    id: item.id,
                    uris: uris.to_vec(),
                    context_uri: context_uri.map(str::to_string),
                }));
        }
    }

    for sub in matching_submenus {
        let sub_icon = Some(map_icon(&sub.icon));
        menu_submenu(ui, &palette, sub_icon, &sub.name, |sub_ui| {
            sub_ui.ui().set_min_width(200.0);
            sub_ui.ui().set_max_width(300.0);
            for item in &sub.items {
                let visible = snap.is_context_item_visible(
                    &item.ext_id,
                    item.id,
                    &item.uri_types,
                    uris,
                    context_uri,
                );
                if !visible {
                    continue;
                }
                let icon = Some(map_icon(&item.icon));
                if menu_item_enabled(sub_ui, &palette, icon, &item.name, !item.disabled) {
                    app.actions.push(Action::Extension(
                        ExtensionUiAction::TriggerContextMenu {
                            ext_id: item.ext_id.clone(),
                            id: item.id,
                            uris: uris.to_vec(),
                            context_uri: context_uri.map(str::to_string),
                        },
                    ));
                }
            }
        });
    }
}

/// Renders the native Extensions Manager modal (`Dialog::Extensions`).
pub fn manager_dialog(app: &mut App, ui: &mut Ui) {
    let palette = app.palette;
    theme::text(ui, "Extensions", theme::bold(20.0), palette.text);
    ui.add_space(4.0);

    let Some(manager) = &app.extensions else {
        ui.label(
            RichText::new("Extension host is disabled for this session (--disable-extensions).")
                .font(theme::regular(13.5))
                .color(palette.secondary),
        );
        ui.add_space(16.0);
        if theme::pill_button(ui, &palette, "Close", true).clicked() {
            app.actions.push(Action::CloseDialog);
        }
        return;
    };

    let snap = manager.snapshot();
    let total_kib = snap.total_memory_bytes() as f64 / 1024.0;
    let total_cpu_pct: f32 = snap.extensions.iter().map(|e| e.cpu_percent_recent).sum();
    ui.label(
        RichText::new(format!(
            "{} enabled / {} discovered · QuickJS heap: {:.1} KiB · Host CPU: {:.2}%",
            snap.enabled_count(),
            snap.extensions.len(),
            total_kib,
            total_cpu_pct,
        ))
        .font(theme::regular(12.5))
        .color(palette.secondary),
    );
    ui.label(
        RichText::new(format!("Folder: {}", snap.extensions_dir.display()))
            .font(theme::regular(11.5))
            .color(palette.dim),
    );

    if snap.safe_mode {
        ui.add_space(8.0);
        Frame::new()
            .fill(palette.surface_active)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Safe Mode Active — no extension JavaScript is executing")
                        .font(theme::semibold(12.5))
                        .color(palette.warning),
                );
                if let Some(reason) = &snap.safe_mode_reason {
                    ui.label(
                        RichText::new(reason)
                            .font(theme::regular(11.5))
                            .color(palette.secondary),
                    );
                }
                ui.add_space(4.0);
                if ui.button("Exit Safe Mode").clicked() {
                    app.actions
                        .push(Action::Extension(ExtensionUiAction::SetSafeMode(false)));
                }
            });
    }

    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        let mut global_enabled = snap.global_enabled;
        if ui.checkbox(&mut global_enabled, "Enable extensions").changed() {
            app.actions
                .push(Action::Extension(ExtensionUiAction::SetGlobalEnabled(global_enabled)));
        }
        let mut safe_mode = snap.safe_mode;
        if ui.checkbox(&mut safe_mode, "Safe mode").changed() {
            app.actions
                .push(Action::Extension(ExtensionUiAction::SetSafeMode(safe_mode)));
        }
        let mut auto_suspend = snap.auto_suspend_incompatible;
        if ui
            .checkbox(&mut auto_suspend, "Auto-suspend incompatible")
            .changed()
        {
            app.actions
                .push(Action::Extension(ExtensionUiAction::SetAutoSuspend(auto_suspend)));
        }
        let mut hot_reload = snap.hot_reload;
        if ui.checkbox(&mut hot_reload, "Hot reload").changed() {
            app.actions
                .push(Action::Extension(ExtensionUiAction::SetHotReload(hot_reload)));
        }
    });

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if theme::pill_button(ui, &palette, "Install .js…", false).clicked() {
            app.actions
                .push(Action::Extension(ExtensionUiAction::PickLocalExtension));
        }
        if theme::pill_button(ui, &palette, "Open folder", false).clicked() {
            app.actions
                .push(Action::Extension(ExtensionUiAction::OpenExtensionsFolder));
        }
        if theme::pill_button(ui, &palette, "Reload all", false).clicked() {
            app.actions
                .push(Action::Extension(ExtensionUiAction::ReloadAll));
        }
    });

    // Explicit user approval card before installing a local `.js` extension
    if let Some(pending) = app.pending_ext_install.clone() {
        ui.add_space(10.0);
        Frame::new()
            .fill(palette.surface_active)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!("Approve Local Extension: {}", pending.file_name))
                        .font(theme::semibold(13.5))
                        .color(palette.text),
                );
                let title_line = if !pending.metadata.author.is_empty() {
                    format!(
                        "{} by {} · {:.1} KiB · SHA-256: {}…",
                        pending.metadata.name,
                        pending.metadata.author,
                        pending.size_bytes as f64 / 1024.0,
                        &pending.sha256[..16.min(pending.sha256.len())]
                    )
                } else {
                    format!(
                        "{} · {:.1} KiB · SHA-256: {}…",
                        pending.metadata.name,
                        pending.size_bytes as f64 / 1024.0,
                        &pending.sha256[..16.min(pending.sha256.len())]
                    )
                };
                ui.label(
                    RichText::new(title_line)
                        .font(theme::regular(11.5))
                        .color(palette.secondary),
                );
                if !pending.metadata.description.is_empty() {
                    ui.label(
                        RichText::new(&pending.metadata.description)
                            .font(theme::regular(11.5))
                            .color(palette.secondary),
                    );
                }
                if !pending.detected_apis.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Detected APIs: {}",
                            pending.detected_apis.join(", ")
                        ))
                        .font(theme::regular(11.0))
                        .color(palette.dim),
                    );
                }
                if !pending.detected_external_hosts.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "External HTTPS hosts referenced (blocked until explicitly granted): {}",
                            pending.detected_external_hosts.join(", ")
                        ))
                        .font(theme::regular(11.0))
                        .color(palette.warning),
                    );
                }
                if pending.uses_react_dom {
                    ui.label(
                        RichText::new(
                            "Warning: this script references Spicetify.React / ReactDOM and may not function in native mode.",
                        )
                        .font(theme::regular(11.0))
                        .color(palette.warning),
                    );
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if theme::pill_button(ui, &palette, "Approve & Install", true).clicked() {
                        app.actions
                            .push(Action::Extension(ExtensionUiAction::ApprovePendingInstall));
                    }
                    if theme::pill_button(ui, &palette, "Cancel", false).clicked() {
                        app.actions
                            .push(Action::Extension(ExtensionUiAction::CancelPendingInstall));
                    }
                });
            });
    }

    ui.add_space(12.0);

    if snap.extensions.is_empty() {
        Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(
                        "Click \"Install .js…\" or drop Spicetify .js extension files into the extensions folder.",
                    )
                    .font(theme::regular(13.0))
                    .color(palette.secondary),
                );
            });
    } else {
        egui::ScrollArea::vertical()
            .max_height(340.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for ext in &snap.extensions {
                    Frame::new()
                        .fill(palette.surface)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let mut enabled = ext.enabled;
                                if ui.checkbox(&mut enabled, "").changed() {
                                    app.actions.push(Action::Extension(
                                        ExtensionUiAction::SetEnabled {
                                            ext_id: ext.id.clone(),
                                            enabled,
                                        },
                                    ));
                                }
                                let title = if ext.metadata.name.is_empty() || ext.metadata.name == ext.id {
                                    ext.id.clone()
                                } else {
                                    format!("{} ({})", ext.metadata.name, ext.id)
                                };
                                ui.label(
                                    RichText::new(title)
                                        .font(theme::semibold(13.5))
                                        .color(palette.text),
                                );
                                let (badge_text, badge_color) = match &ext.status {
                                    ExtensionStatus::Running if ext.backed_off_timers > 0 => {
                                        ("Polling Backoff", palette.warning)
                                    }
                                    ExtensionStatus::Running
                                        if !ext.missing_apis.is_empty()
                                            || !ext.missing_dom_selectors.is_empty() =>
                                    {
                                        ("Partial", palette.warning)
                                    }
                                    ExtensionStatus::Running => ("Compatible", palette.accent),
                                    ExtensionStatus::Disabled => ("Disabled", palette.dim),
                                    ExtensionStatus::SuspendedIncompatible(_) => {
                                        ("Suspended (Incompatible)", palette.warning)
                                    }
                                    ExtensionStatus::Faulted(_) => ("Faulted", palette.warning),
                                    ExtensionStatus::Quarantined(_) => {
                                        ("Quarantined", palette.danger)
                                    }
                                };
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if matches!(
                                        ext.status,
                                        ExtensionStatus::Faulted(_)
                                            | ExtensionStatus::Quarantined(_)
                                            | ExtensionStatus::SuspendedIncompatible(_)
                                    ) && ui.small_button("Reset").clicked()
                                    {
                                        app.actions.push(Action::Extension(
                                            ExtensionUiAction::ResetExtension(ext.id.clone()),
                                        ));
                                    }
                                    ui.label(
                                        RichText::new(badge_text)
                                            .font(theme::medium(11.5))
                                            .color(badge_color),
                                    );
                                });
                            });

                            ui.label(
                                RichText::new(format!(
                                    "CPU: {:.2} ms ({:.2}%) · Heap: {:.1} KiB · Timers: {} ({} backed off, {} fires) · Net: {} · UI: M{} C{} T{} P{} K{}",
                                    ext.total_cpu_time_us as f64 / 1000.0,
                                    ext.cpu_percent_recent,
                                    ext.memory_bytes as f64 / 1024.0,
                                    ext.active_timers,
                                    ext.backed_off_timers,
                                    ext.timer_fires,
                                    ext.in_flight_requests,
                                    ext.menu_count,
                                    ext.context_menu_count,
                                    ext.topbar_count,
                                    ext.playbar_count,
                                    ext.shortcut_count,
                                ))
                                .font(theme::regular(11.0))
                                .color(palette.secondary),
                            );

                            if let ExtensionStatus::Faulted(err)
                            | ExtensionStatus::Quarantined(err)
                            | ExtensionStatus::SuspendedIncompatible(err) = &ext.status
                            {
                                let col = if matches!(ext.status, ExtensionStatus::SuspendedIncompatible(_)) {
                                    palette.warning
                                } else {
                                    palette.danger
                                };
                                ui.label(
                                    RichText::new(err)
                                        .font(theme::regular(11.5))
                                        .color(col),
                                );
                            }

                            if !ext.missing_apis.is_empty() {
                                let preview: Vec<&str> = ext
                                    .missing_apis
                                    .iter()
                                    .take(4)
                                    .map(String::as_str)
                                    .collect();
                                ui.label(
                                    RichText::new(format!(
                                        "Unsupported APIs ({}): {}",
                                        ext.missing_apis.len(),
                                        preview.join(", ")
                                    ))
                                    .font(theme::regular(11.0))
                                    .color(palette.warning),
                                );
                            }

                            if !ext.missing_dom_selectors.is_empty() {
                                let preview: Vec<&str> = ext
                                    .missing_dom_selectors
                                    .iter()
                                    .take(4)
                                    .map(String::as_str)
                                    .collect();
                                ui.label(
                                    RichText::new(format!(
                                        "Unsupported DOM selectors ({}): {}",
                                        ext.missing_dom_selectors.len(),
                                        preview.join(", ")
                                    ))
                                    .font(theme::regular(11.0))
                                    .color(palette.warning),
                                );
                            }

                            render_settings_sections(app, ui, &snap.settings_sections, &ext.id);

                            // Per-extension permission review checkboxes
                            let mut all_perms: Vec<String> = ext
                                .requested_permissions
                                .iter()
                                .chain(ext.granted_permissions.iter())
                                .cloned()
                                .collect();
                            all_perms.sort();
                            all_perms.dedup();
                            if !all_perms.is_empty() {
                                egui::CollapsingHeader::new(
                                    RichText::new(format!("Permissions ({})", all_perms.len()))
                                        .font(theme::medium(11.5))
                                        .color(palette.text),
                                )
                                .id_salt(("ext-perms", &ext.id))
                                .show(ui, |ui| {
                                    for perm_key in &all_perms {
                                        let mut granted = ext.granted_permissions.contains(perm_key);
                                        if ui.checkbox(&mut granted, perm_key).changed() {
                                            app.actions.push(Action::Extension(
                                                ExtensionUiAction::SetPermission {
                                                    ext_id: ext.id.clone(),
                                                    permission: perm_key.clone(),
                                                    granted,
                                                },
                                            ));
                                        }
                                    }
                                });
                            }

                            // Per-extension diagnostics & console logs + one-click Copy Diagnostics
                            if !ext.diagnostics.is_empty() || !ext.console_tail.is_empty() {
                                egui::CollapsingHeader::new(
                                    RichText::new(format!(
                                        "Logs & Diagnostics ({} diag, {} console)",
                                        ext.diagnostics.len(),
                                        ext.console_tail.len()
                                    ))
                                    .font(theme::medium(11.5))
                                    .color(palette.secondary),
                                )
                                .id_salt(("ext-logs", &ext.id))
                                .show(ui, |ui| {
                                    if ui.small_button("Copy diagnostics").clicked() {
                                        let report = format!(
                                            "Extension: {}\nStatus: {:?}\nCPU: {:.2} ms ({:.2}%)\nHeap: {:.1} KiB\nMissing APIs: {:?}\nMissing DOM: {:?}\nDiagnostics:\n{}\nConsole:\n{}",
                                            ext.id,
                                            ext.status,
                                            ext.total_cpu_time_us as f64 / 1000.0,
                                            ext.cpu_percent_recent,
                                            ext.memory_bytes as f64 / 1024.0,
                                            ext.missing_apis,
                                            ext.missing_dom_selectors,
                                            ext.diagnostics.join("\n"),
                                            ext.console_tail.join("\n"),
                                        );
                                        ui.ctx().copy_text(report);
                                    }
                                    for line in ext.diagnostics.iter().rev().take(8) {
                                        ui.label(
                                            RichText::new(line)
                                                .font(theme::regular(10.5))
                                                .color(palette.warning),
                                        );
                                    }
                                    for line in ext.console_tail.iter().rev().take(8) {
                                        ui.label(
                                            RichText::new(line)
                                                .font(theme::regular(10.5))
                                                .color(palette.dim),
                                        );
                                    }
                                });
                            }
                        });
                    ui.add_space(6.0);
                }
            });
    }

    ui.add_space(16.0);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
        Layout::right_to_left(Align::Center),
        |ui| {
            if theme::pill_button(ui, &palette, "Done", true).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        },
    );
}

/// Renders an active `Spicetify.PopupModal` overlay if any extension opened one.
pub fn show_popup_modal(app: &mut App, ctx: &egui::Context) {
    let Some(manager) = &app.extensions else {
        return;
    };
    let snap = manager.snapshot();
    let Some(modal) = snap.active_modal.clone() else {
        return;
    };
    render_popup_modal(app, ctx, &modal);
}

fn render_popup_modal(app: &mut App, ctx: &egui::Context, modal: &UiModalState) {
    let palette = app.palette;
    let width = if modal.is_large { 560.0 } else { 420.0 };
    let mut open = true;
    let close_clicked = std::cell::Cell::new(false);

    let response = fastframe_ui::Dialog::new("spicetify-popup-modal")
        .width(width + 48.0)
        .padding(24.0)
        .close_button(false)
        .centered()
        .entrance(fastframe_ui::DialogEntrance::Fade)
        .show(ctx, &mut open, |ui| {
            ui.set_width(width);
            theme::text(ui, &modal.title, theme::bold(19.0), palette.text);
            ui.label(
                RichText::new(format!("Extension: {}", modal.ext_id))
                    .font(theme::regular(11.5))
                    .color(palette.dim),
            );
            ui.add_space(10.0);

            egui::ScrollArea::vertical()
                .max_height(380.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if modal.widgets.is_empty() {
                        if !modal.body_text.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&modal.body_text)
                                        .font(theme::regular(13.5))
                                        .color(palette.secondary),
                                )
                                .wrap(),
                            );
                        }
                    } else {
                        for widget in &modal.widgets {
                            render_virtual_widget(app, ui, &modal.ext_id, widget, palette.text, palette.secondary);
                            ui.add_space(6.0);
                        }
                    }
                });

            ui.add_space(14.0);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if theme::pill_button(ui, &palette, "Close", true).clicked() {
                        close_clicked.set(true);
                    }
                },
            );
        });

    if response.closed || !open || close_clicked.get() {
        app.actions
            .push(Action::Extension(ExtensionUiAction::CloseModal));
    }
}

fn render_virtual_widget(
    app: &mut App,
    ui: &mut Ui,
    ext_id: &str,
    widget: &VirtualFormWidget,
    text_color: Color32,
    secondary_color: Color32,
) {
    match widget {
        VirtualFormWidget::Heading { text, .. } => {
            ui.label(RichText::new(text).font(theme::semibold(15.0)).color(text_color));
        }
        VirtualFormWidget::Paragraph { text, .. } => {
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .font(theme::regular(13.5))
                        .color(secondary_color),
                )
                .wrap(),
            );
        }
        VirtualFormWidget::Button {
            node_id,
            label,
            disabled,
        } => {
            if ui
                .add_enabled(!*disabled, egui::Button::new(label))
                .clicked()
            {
                app.actions.push(Action::Extension(
                    ExtensionUiAction::TriggerModalWidget {
                        ext_id: ext_id.to_string(),
                        node_id: *node_id,
                        kind: "click".into(),
                        payload_json: "{}".into(),
                    },
                ));
            }
        }
        VirtualFormWidget::Checkbox {
            node_id,
            label,
            checked,
            disabled,
        } => {
            let mut val = *checked;
            if ui
                .add_enabled(!*disabled, egui::Checkbox::new(&mut val, label))
                .changed()
            {
                app.actions.push(Action::Extension(
                    ExtensionUiAction::TriggerModalWidget {
                        ext_id: ext_id.to_string(),
                        node_id: *node_id,
                        kind: "checkbox".into(),
                        payload_json: serde_json::json!({ "checked": val }).to_string(),
                    },
                ));
            }
        }
        VirtualFormWidget::TextInput {
            node_id,
            label,
            value,
            placeholder,
            multiline,
        } => {
            if !label.is_empty() {
                ui.label(RichText::new(label).font(theme::medium(12.5)).color(text_color));
            }
            let buf_id = egui::Id::unique(("spicetify-modal-input", ext_id, *node_id));
            let mut buf = ui
                .ctx()
                .data(|d| d.get_temp::<String>(buf_id))
                .unwrap_or_else(|| value.clone());
            let edit = if *multiline {
                egui::TextEdit::multiline(&mut buf)
                    .desired_rows(4)
                    .hint_text(placeholder)
            } else {
                egui::TextEdit::singleline(&mut buf).hint_text(placeholder)
            };
            let resp = ui.add(edit);
            if resp.changed() {
                ui.ctx().data_mut(|d| d.insert_temp(buf_id, buf.clone()));
                app.actions.push(Action::Extension(
                    ExtensionUiAction::TriggerModalWidget {
                        ext_id: ext_id.to_string(),
                        node_id: *node_id,
                        kind: "value".into(),
                        payload_json: serde_json::json!({ "value": buf }).to_string(),
                    },
                ));
            }
        }
        VirtualFormWidget::Slider {
            node_id,
            label,
            value,
            min,
            max,
            step,
        } => {
            let mut val = *value;
            let slider = egui::Slider::new(&mut val, *min..=*max)
                .step_by((*step).max(0.001))
                .text(label);
            if ui.add(slider).changed() {
                app.actions.push(Action::Extension(
                    ExtensionUiAction::TriggerModalWidget {
                        ext_id: ext_id.to_string(),
                        node_id: *node_id,
                        kind: "value".into(),
                        payload_json: serde_json::json!({ "value": val.to_string() }).to_string(),
                    },
                ));
            }
        }
        VirtualFormWidget::Select {
            node_id,
            label,
            value,
            options,
        } => {
            let mut selected = value.clone();
            let selected_label = options
                .iter()
                .find(|o| o.value == selected)
                .map(|o| o.label.as_str())
                .unwrap_or(&selected);
            let mut changed = false;
            egui::ComboBox::from_id_salt(("spicetify-modal-select", ext_id, *node_id))
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    for opt in options {
                        if ui
                            .selectable_value(&mut selected, opt.value.clone(), &opt.label)
                            .changed()
                        {
                            changed = true;
                        }
                    }
                });
            if !label.is_empty() {
                ui.label(RichText::new(label).font(theme::regular(12.0)).color(secondary_color));
            }
            if changed {
                app.actions.push(Action::Extension(
                    ExtensionUiAction::TriggerModalWidget {
                        ext_id: ext_id.to_string(),
                        node_id: *node_id,
                        kind: "value".into(),
                        payload_json: serde_json::json!({ "value": selected }).to_string(),
                    },
                ));
            }
        }
        VirtualFormWidget::Table { node_id, rows } => {
            egui::Grid::new(("spicetify-modal-table", ext_id, *node_id))
                .striped(true)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    for (row_idx, row) in rows.iter().enumerate() {
                        for (col_idx, cell) in row.iter().enumerate() {
                            let color = if row_idx == 0 || col_idx == 0 {
                                text_color
                            } else {
                                secondary_color
                            };
                            let font = if row_idx == 0 {
                                theme::semibold(12.5)
                            } else {
                                theme::regular(12.5)
                            };
                            ui.label(RichText::new(cell).font(font).color(color));
                        }
                        ui.end_row();
                    }
                });
        }
    }
}

/// Checks keyboard shortcuts registered by extensions via `Spicetify.Mousetrap` / `Keyboard`.
/// Called only when `!editing_text && app.dialog.is_none()`.
pub fn handle_shortcuts(app: &mut App, input: &mut egui::InputState) -> Vec<Action> {
    let Some(manager) = &app.extensions else {
        return Vec::new();
    };
    let snap = manager.snapshot();
    if snap.shortcuts.is_empty() {
        return Vec::new();
    }

    let mut triggered = Vec::new();
    for combo in snap.shortcuts.keys() {
        if let Some((mods, key)) = parse_mousetrap_combo(combo)
            && input.consume_key(mods, key)
        {
            triggered.push(Action::Extension(ExtensionUiAction::TriggerShortcut(
                combo.clone(),
            )));
        }
    }
    triggered
}

fn parse_mousetrap_combo(combo: &str) -> Option<(Modifiers, Key)> {
    let normalized = combo.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    // Literal '+' key (e.g. `Mousetrap.bind('+', ...)`).
    if normalized == "+" {
        return Some((Modifiers::NONE, Key::Plus));
    }

    let mut mods = Modifiers::NONE;
    let mut key_token: Option<&str> = None;

    for part in normalized.split('+') {
        let token = part.trim();
        match token {
            "" => {}
            "mod" | "command" | "cmd" | "meta" => mods |= Modifiers::COMMAND,
            "ctrl" | "control" => mods |= Modifiers::CTRL,
            "shift" => mods |= Modifiers::SHIFT,
            "alt" | "option" => mods |= Modifiers::ALT,
            other => key_token = Some(other),
        }
    }

    let key = match key_token? {
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        "7" => Key::Num7,
        "8" => Key::Num8,
        "9" => Key::Num9,
        "a" => Key::A,
        "b" => Key::B,
        "c" => Key::C,
        "d" => Key::D,
        "e" => Key::E,
        "f" => Key::F,
        "g" => Key::G,
        "h" => Key::H,
        "i" => Key::I,
        "j" => Key::J,
        "k" => Key::K,
        "l" => Key::L,
        "m" => Key::M,
        "n" => Key::N,
        "o" => Key::O,
        "p" => Key::P,
        "q" => Key::Q,
        "r" => Key::R,
        "s" => Key::S,
        "t" => Key::T,
        "u" => Key::U,
        "v" => Key::V,
        "w" => Key::W,
        "x" => Key::X,
        "y" => Key::Y,
        "z" => Key::Z,
        "left" | "arrowleft" => Key::ArrowLeft,
        "right" | "arrowright" => Key::ArrowRight,
        "up" | "arrowup" => Key::ArrowUp,
        "down" | "arrowdown" => Key::ArrowDown,
        "space" => Key::Space,
        "enter" | "return" => Key::Enter,
        "esc" | "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "tab" => Key::Tab,
        "-" | "minus" => Key::Minus,
        "=" | "equals" => Key::Equals,
        "+" | "plus" => Key::Plus,
        "," | "comma" => Key::Comma,
        "." | "period" => Key::Period,
        "/" | "slash" => Key::Slash,
        ";" | "semicolon" => Key::Semicolon,
        "[" => Key::OpenBracket,
        "]" => Key::CloseBracket,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => return None,
    };

    Some((mods, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mousetrap_combo_handles_digits_arrows_punctuation_and_modifiers() {
        assert_eq!(parse_mousetrap_combo("0"), Some((Modifiers::NONE, Key::Num0)));
        assert_eq!(parse_mousetrap_combo("5"), Some((Modifiers::NONE, Key::Num5)));
        assert_eq!(parse_mousetrap_combo("9"), Some((Modifiers::NONE, Key::Num9)));
        assert_eq!(parse_mousetrap_combo("left"), Some((Modifiers::NONE, Key::ArrowLeft)));
        assert_eq!(parse_mousetrap_combo("right"), Some((Modifiers::NONE, Key::ArrowRight)));
        assert_eq!(parse_mousetrap_combo("up"), Some((Modifiers::NONE, Key::ArrowUp)));
        assert_eq!(parse_mousetrap_combo("down"), Some((Modifiers::NONE, Key::ArrowDown)));
        assert_eq!(parse_mousetrap_combo("+"), Some((Modifiers::NONE, Key::Plus)));
        assert_eq!(parse_mousetrap_combo("-"), Some((Modifiers::NONE, Key::Minus)));
        assert_eq!(parse_mousetrap_combo("."), Some((Modifiers::NONE, Key::Period)));
        assert_eq!(parse_mousetrap_combo(","), Some((Modifiers::NONE, Key::Comma)));
        assert_eq!(
            parse_mousetrap_combo("mod+k"),
            Some((Modifiers::COMMAND, Key::K))
        );
        assert_eq!(
            parse_mousetrap_combo("shift+up"),
            Some((Modifiers::SHIFT, Key::ArrowUp))
        );
        assert_eq!(
            parse_mousetrap_combo("alt+left"),
            Some((Modifiers::ALT, Key::ArrowLeft))
        );
        assert_eq!(parse_mousetrap_combo(""), None);
    }

    #[test]
    fn map_icon_resolves_spicetify_names_and_defaults_safely() {
        assert!(matches!(map_icon("heart"), Icon::Heart));
        assert!(matches!(map_icon("shuffle"), Icon::Shuffle));
        assert!(matches!(map_icon("queue"), Icon::ListEnd));
        assert!(matches!(map_icon("trash"), Icon::Trash));
        assert!(matches!(map_icon("unknown-custom-svg"), Icon::Sparkles));
        assert!(matches!(map_icon(""), Icon::Sparkles));
    }
}

