//! Native Extension & Theme Marketplace UI (`Dialog::Marketplace`).
//!
//! Displays curated clean-room starter packages, verified upstream Spicetify
//! extensions, native equivalents, and user-imported Spicetify `manifest.json`
//! entries with explicit compatibility badges, author/license attribution,
//! rendered preview cards, explicit user approval before any JS execution,
//! version pinning, rollback, Safe Mode integration, and uninstall controls.

use egui::{Align2, Color32, CornerRadius, Frame, Margin, Rect, RichText, Stroke, Ui, Vec2, vec2};
use fastframe_ui::MenuUi;

use crate::app::App;
use crate::extensions::marketplace::{
    MarketplaceCategory, MarketplaceCompat, MarketplaceEntry, MarketplaceKind,
    NativeEquivalentTarget, PackageIntegrityStatus, PackageSource, PreviewStyle,
    builtin_marketplace_catalog, verify_installed_integrity,
};
use crate::extensions::ExtensionUiAction;
use crate::model::{Action, Dialog};
use crate::theme::{self, Icon, Palette};

/// UI-only filter and input state for `Dialog::Marketplace`.
#[derive(Clone, Debug, Default)]
pub struct MarketplaceUiState {
    pub search: String,
    pub category: Option<MarketplaceCategory>,
    pub compat: Option<MarketplaceCompat>,
    pub installed_only: bool,
    pub manifest_url_input: String,
    /// Explicit acknowledgement required before approving a remote HTTPS package without a pinned SHA-256.
    pub ack_unpinned_remote: bool,
    pub ack_entry_sha: String,
}

/// Adds the `"Marketplace"` entry to the account menu.
pub fn profile_menu_item(ui: &mut MenuUi<'_>, app: &mut App) {
    if super::widgets::menu_item(ui, &app.palette, Some(Icon::Compass), "Marketplace") {
        app.actions.push(Action::ShowDialog(Dialog::Marketplace));
    }
}

/// Renders the native Marketplace dialog (`Dialog::Marketplace`).
pub fn show(app: &mut App, ui: &mut Ui) {
    let palette = app.palette;

    let safe_mode = app
        .extensions
        .as_ref()
        .is_some_and(|m| m.snapshot().safe_mode);
    let extensions_available = app.extensions.is_some();

    let mut all_entries = builtin_marketplace_catalog();
    all_entries.extend(app.marketplace_state.imported_entries.clone());

    // Header row
    ui.horizontal(|ui| {
        theme::text(ui, "Marketplace", theme::bold(20.0), palette.text);
        ui.add_space(8.0);
        let summary = format!(
            "{} packages · {} installed",
            all_entries.len(),
            app.marketplace_state.installed.len()
        );
        ui.label(
            RichText::new(summary)
                .font(theme::regular(12.5))
                .color(palette.secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if extensions_available {
                let mut sm = safe_mode;
                if toggle_pill(
                    ui,
                    &palette,
                    if sm { "Safe Mode: ON" } else { "Safe Mode" },
                    sm,
                    "Pause all extension execution while reviewing or managing packages.",
                ) {
                    sm = !sm;
                    app.actions
                        .push(Action::Extension(ExtensionUiAction::SetSafeMode(sm)));
                }
                if card_action_button(ui, &palette, "Manage Installed…", true, false).clicked() {
                    app.actions.push(Action::ShowDialog(Dialog::Extensions));
                }
            }
        });
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "Discover Spicetify extensions, native themes, and Spicetify manifest.json repositories. Downloaded JavaScript never executes without your explicit permission review and SHA-256 verification.",
        )
        .font(theme::regular(12.0))
        .color(palette.secondary),
    );

    if safe_mode {
        ui.add_space(8.0);
        Frame::new()
            .fill(palette.surface_active)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Safe Mode is active — extensions can be installed, updated, rolled back, or removed safely without executing any JavaScript.")
                            .font(theme::semibold(12.0))
                            .color(palette.warning),
                    );
                });
            });
    }

    // Explicit approval & permission review panel (blocks execution until approved!)
    if let Some(pending) = app.pending_marketplace_approval.clone() {
        ui.add_space(10.0);
        approval_panel(app, ui, &palette, &pending);
    }

    // Async download/import activity indicator
    if app.marketplace_busy_label.is_some() {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            theme::spinner(ui, 14.0, palette.accent);
            if let Some(msg) = &app.marketplace_busy_label {
                ui.label(
                    RichText::new(msg)
                        .font(theme::medium(12.0))
                        .color(palette.secondary),
                );
            }
        });
    }

    ui.add_space(10.0);

    // Search + Spicetify manifest.json URL import row
    ui.horizontal(|ui| {
        ui.add_sized(
            [240.0, 28.0],
            egui::TextEdit::singleline(&mut app.marketplace_ui.search)
                .hint_text("Search name, author, tag, license…"),
        );
        ui.add_space(8.0);
        ui.add_sized(
            [330.0, 28.0],
            egui::TextEdit::singleline(&mut app.marketplace_ui.manifest_url_input)
                .hint_text("https://raw.githubusercontent.com/.../manifest.json"),
        );
        let url_ready = !app.marketplace_ui.manifest_url_input.trim().is_empty()
            && app.marketplace_busy_label.is_none();
        if ui
            .add_enabled(url_ready, egui::Button::new("Import manifest.json"))
            .on_hover_text("Fetch a Spicetify Marketplace manifest.json via SSRF-protected HTTPS. Entries are marked Untested until reviewed.")
            .clicked()
        {
            let url = app.marketplace_ui.manifest_url_input.trim().to_string();
            app.start_marketplace_manifest_import(url);
        }
    });

    ui.add_space(6.0);

    // Category filter bar
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Category:")
                .font(theme::medium(11.5))
                .color(palette.dim),
        );
        filter_chip(
            ui,
            &palette,
            "All",
            app.marketplace_ui.category.is_none(),
            || {
                app.marketplace_ui.category = None;
            },
        );
        for cat in MarketplaceCategory::ALL {
            let active = app.marketplace_ui.category == Some(cat);
            filter_chip(ui, &palette, cat.label(), active, || {
                app.marketplace_ui.category = Some(cat);
            });
        }
        ui.add_space(8.0);
        if toggle_pill(
            ui,
            &palette,
            "Installed only",
            app.marketplace_ui.installed_only,
            "Show only extensions currently installed through Marketplace.",
        ) {
            app.marketplace_ui.installed_only = !app.marketplace_ui.installed_only;
        }
    });

    ui.add_space(4.0);

    // Compatibility filter bar
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Compatibility:")
                .font(theme::medium(11.5))
                .color(palette.dim),
        );
        filter_chip(
            ui,
            &palette,
            "All",
            app.marketplace_ui.compat.is_none(),
            || {
                app.marketplace_ui.compat = None;
            },
        );
        for compat in MarketplaceCompat::ALL {
            let active = app.marketplace_ui.compat == Some(compat);
            filter_chip(ui, &palette, compat.label(), active, || {
                app.marketplace_ui.compat = Some(compat);
            });
        }
    });

    ui.add_space(10.0);

    // Filter entries
    let query = app.marketplace_ui.search.trim().to_ascii_lowercase();
    let filtered: Vec<MarketplaceEntry> = all_entries
        .into_iter()
        .filter(|e| {
            if let Some(cat) = app.marketplace_ui.category
                && e.category != cat
            {
                return false;
            }
            if let Some(compat) = app.marketplace_ui.compat
                && e.compat != compat
            {
                return false;
            }
            if app.marketplace_ui.installed_only
                && !app.marketplace_state.installed.contains_key(&e.id)
            {
                return false;
            }
            if !query.is_empty() {
                let hay = format!(
                    "{} {} {} {} {} {}",
                    e.name,
                    e.author,
                    e.description,
                    e.license,
                    e.category.label(),
                    e.tags.join(" ")
                )
                .to_ascii_lowercase();
                if !hay.contains(&query) {
                    return false;
                }
            }
            true
        })
        .collect();

    let room = (ui.clip_rect().bottom() - ui.cursor().top() - 8.0).clamp(220.0, 520.0);
    egui::ScrollArea::vertical()
        .id_salt("marketplace-catalog-scroll")
        .max_height(room)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if filtered.is_empty() {
                ui.add_space(24.0);
                ui.label(
                    RichText::new("No Marketplace entries match your current search or filters.")
                        .font(theme::regular(13.5))
                        .color(palette.secondary),
                );
                return;
            }

            let col_gap = 12.0;
            let avail = ui.available_width();
            let card_w = ((avail - col_gap) * 0.5).max(320.0);

            for pair in filtered.chunks(2) {
                ui.horizontal_top(|ui| {
                    for (idx, entry) in pair.iter().enumerate() {
                        if idx > 0 {
                            ui.add_space(col_gap);
                        }
                        ui.allocate_ui_with_layout(
                            vec2(card_w, 0.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                render_entry_card(app, ui, &palette, entry, extensions_available);
                            },
                        );
                    }
                });
                ui.add_space(10.0);
            }
        });
}

fn approval_panel(
    app: &mut App,
    ui: &mut Ui,
    palette: &Palette,
    pending: &crate::extensions::marketplace::PendingMarketplaceApproval,
) {
    let border_col = if matches!(
        pending.compat,
        MarketplaceCompat::Unsupported | MarketplaceCompat::Untested
    ) || pending.uses_react_dom
    {
        palette.warning
    } else {
        palette.accent
    };

    Frame::new()
        .fill(palette.surface_active)
        .stroke(Stroke::new(1.5, border_col))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let action_label = if pending.is_update {
                "Approve Package Update"
            } else {
                "Approve Package Installation"
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{action_label}: {} (v{})",
                        pending.name, pending.version
                    ))
                    .font(theme::bold(14.0))
                    .color(palette.text),
                );
                compat_badge(ui, palette, pending.compat);
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "File: {} · Author: {} · License: {} · {:.1} KiB · Origin: {}",
                    pending.file_name,
                    pending.author,
                    pending.license,
                    pending.source_bytes.len() as f64 / 1024.0,
                    pending.source_origin,
                ))
                .font(theme::regular(11.5))
                .color(palette.secondary),
            );
            let digest_note = if pending.expected_sha256.is_some() {
                format!("SHA-256 Verified (pinned): {}", pending.sha256)
            } else {
                format!("SHA-256 (computed, unpinned remote): {}", pending.sha256)
            };
            ui.label(
                RichText::new(digest_note)
                    .font(theme::regular(11.0))
                    .color(if pending.expected_sha256.is_some() {
                        palette.accent
                    } else {
                        palette.warning
                    }),
            );
            ui.label(
                RichText::new(
                    "Sandbox Isolation: QuickJS limits enforced; external HTTPS hosts & write scopes remain DENY-BY-DEFAULT after install.",
                )
                .font(theme::regular(10.5))
                .color(palette.dim),
            );

            if !pending.detected_apis.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "Detected APIs: {}",
                        pending.detected_apis.join(", ")
                    ))
                    .font(theme::regular(11.0))
                    .color(palette.secondary),
                );
            }
            if !pending.detected_external_hosts.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "External HTTPS hosts referenced (remain BLOCKED until explicitly granted in Extensions Manager): {}",
                        pending.detected_external_hosts.join(", ")
                    ))
                    .font(theme::medium(11.0))
                    .color(palette.warning),
                );
            }
            if pending.uses_react_dom {
                ui.label(
                    RichText::new(
                        "Caution: this script references Spicetify.React / ReactDOM and may not function fully in native mode.",
                    )
                    .font(theme::medium(11.0))
                    .color(palette.warning),
                );
            }
            if matches!(
                pending.compat,
                MarketplaceCompat::Unsupported | MarketplaceCompat::Untested
            ) {
                ui.label(
                    RichText::new(
                        "Caution: this entry is marked Unsupported or Untested. The QuickJS sandbox limits remain strictly enforced.",
                    )
                    .font(theme::medium(11.0))
                    .color(palette.warning),
                );
            }

            let needs_unpinned_ack = pending.unpinned_remote_digest();
            if app.marketplace_ui.ack_entry_sha != pending.sha256 {
                app.marketplace_ui.ack_entry_sha = pending.sha256.clone();
                app.marketplace_ui.ack_unpinned_remote = false;
            }
            if needs_unpinned_ack {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Unpinned remote digest: the upstream manifest did not supply an expected SHA-256. Verify the source URL and computed SHA-256 above before approving.",
                    )
                    .font(theme::medium(11.0))
                    .color(palette.warning),
                );
                ui.add_space(4.0);
                if toggle_pill(
                    ui,
                    palette,
                    if app.marketplace_ui.ack_unpinned_remote {
                        "✓ Verified source URL & SHA-256"
                    } else {
                        "Confirm source URL & SHA-256"
                    },
                    app.marketplace_ui.ack_unpinned_remote,
                    "Explicitly confirm you reviewed the unpinned remote HTTPS source and SHA-256 digest.",
                ) {
                    app.marketplace_ui.ack_unpinned_remote = !app.marketplace_ui.ack_unpinned_remote;
                }
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let confirm_text = if pending.is_update {
                    "Approve & Update"
                } else {
                    "Approve & Install"
                };
                let can_approve = !needs_unpinned_ack || app.marketplace_ui.ack_unpinned_remote;
                if ui
                    .add_enabled_ui(can_approve, |ui| {
                        theme::pill_button(ui, palette, confirm_text, true)
                    })
                    .inner
                    .clicked()
                {
                    app.marketplace_ui.ack_unpinned_remote = false;
                    app.approve_pending_marketplace_install();
                }
                if theme::pill_button(ui, palette, "Cancel", false).clicked() {
                    app.marketplace_ui.ack_unpinned_remote = false;
                    app.pending_marketplace_approval = None;
                }
            });
        });
}

fn render_entry_card(
    app: &mut App,
    ui: &mut Ui,
    palette: &Palette,
    entry: &MarketplaceEntry,
    extensions_available: bool,
) {
    let installed = app.marketplace_state.installed.get(&entry.id).cloned();

    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Native preview card banner (screenshot-equivalent visual preview without external beacons)
            paint_preview_banner(ui, palette, entry.preview_style, entry.kind);
            ui.add_space(8.0);

            // Title + Kind + Compatibility badge
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(&entry.name)
                        .font(theme::semibold(14.0))
                        .color(palette.text),
                );
                compat_badge(ui, palette, entry.compat);
            });

            // Author + License + Version row
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {} · v{}",
                        entry.kind.label(),
                        entry.author,
                        entry.license,
                        entry.version,
                    ))
                    .font(theme::regular(11.0))
                    .color(palette.dim),
                );
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(&entry.description)
                    .font(theme::regular(12.0))
                    .color(palette.secondary),
            );
            ui.add_space(3.0);
            ui.label(
                RichText::new(&entry.compat_notes)
                    .font(theme::regular(11.0))
                    .color(palette.dim),
            );

            if !entry.required_permissions.is_empty() {
                ui.add_space(3.0);
                ui.label(
                    RichText::new(format!(
                        "Permissions: {}",
                        entry.required_permissions.join(", ")
                    ))
                    .font(theme::regular(10.5))
                    .color(palette.secondary),
                );
            }

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| match &entry.source {
                PackageSource::NativeOnly(target) => {
                    let label = match target {
                        NativeEquivalentTarget::AdvancedLyrics => "Open Native Lyrics",
                        NativeEquivalentTarget::LiquidGlass => "Open Liquid Glass",
                        NativeEquivalentTarget::ThemeManager => "Open Theme Manager",
                    };
                    if theme::pill_button(ui, palette, label, true).clicked() {
                        match target {
                            NativeEquivalentTarget::AdvancedLyrics => {
                                app.exp_prefs.lyrics.enabled = true;
                                app.save_experimental_prefs();
                                app.actions.push(Action::ShowDialog(Dialog::LiquidGlass));
                            }
                            NativeEquivalentTarget::LiquidGlass => {
                                app.exp_prefs.liquid_glass.enabled = true;
                                app.save_experimental_prefs();
                                app.actions.push(Action::ShowDialog(Dialog::ThemeManager));
                            }
                            NativeEquivalentTarget::ThemeManager => {
                                app.actions.push(Action::ShowDialog(Dialog::ThemeManager));
                            }
                        }
                    }
                }
                PackageSource::BuiltinTheme {
                    preset_id,
                    color_ini,
                } => {
                    if theme::pill_button(ui, palette, "Apply Theme", true).clicked() {
                        app.apply_marketplace_builtin_theme(
                            &entry.name,
                            preset_id,
                            color_ini.as_deref(),
                        );
                    }
                }
                PackageSource::BuiltinExtension { .. } | PackageSource::RemoteHttps { .. } => {
                    let busy = app.marketplace_busy_label.is_some();
                    if let Some(pkg) = installed {
                        let integrity = app
                            .extensions
                            .as_ref()
                            .map(|m| verify_installed_integrity(&pkg, m.extensions_dir()));
                        ui.label(
                            RichText::new(if pkg.pinned {
                                format!("Installed v{} (Pinned)", pkg.version)
                            } else {
                                format!("Installed v{}", pkg.version)
                            })
                            .font(theme::semibold(11.5))
                            .color(palette.accent),
                        );
                        if let Some(status) = integrity {
                            let (badge_txt, badge_col) = match status {
                                PackageIntegrityStatus::Verified => (
                                    if pkg.digest_pinned {
                                        "SHA-256 Verified"
                                    } else {
                                        "On-Disk Verified"
                                    },
                                    Color32::from_rgb(76, 224, 128),
                                ),
                                PackageIntegrityStatus::ModifiedOnDisk { .. } => (
                                    "Modified On Disk!",
                                    Color32::from_rgb(245, 118, 118),
                                ),
                                PackageIntegrityStatus::MissingOnDisk => {
                                    ("Missing On Disk", palette.warning)
                                }
                            };
                            ui.label(
                                RichText::new(format!("· {badge_txt}"))
                                    .font(theme::medium(10.5))
                                    .color(badge_col),
                            );
                        }

                        if let Some(next_ver) = entry.next_update_version(&pkg) {
                            let btn = card_action_button(
                                ui,
                                palette,
                                &format!("Update → v{next_ver}"),
                                !pkg.pinned && !busy && extensions_available,
                                true,
                            );
                            let btn = if pkg.pinned {
                                btn.on_disabled_hover_text(
                                    "Version is pinned. Unpin to allow updates.",
                                )
                            } else {
                                btn
                            };
                            if btn.clicked() {
                                app.begin_marketplace_install(entry.clone(), true);
                            }
                        }

                        let pin_label = if pkg.pinned { "Unpin" } else { "Pin" };
                        if card_action_button(ui, palette, pin_label, true, false).clicked() {
                            app.toggle_marketplace_pin(&entry.id);
                        }

                        if !pkg.backups.is_empty()
                            && card_action_button(ui, palette, "Rollback", true, false)
                                .on_hover_text("Restore the previously installed verified version.")
                                .clicked()
                        {
                            app.rollback_marketplace_package(&entry.id);
                        }

                        if card_action_button(ui, palette, "Uninstall", true, false).clicked() {
                            app.uninstall_marketplace_package(&entry.id);
                        }
                    } else {
                        let btn_label = if entry.kind == MarketplaceKind::Theme {
                            "Import Theme…"
                        } else if entry.compat == MarketplaceCompat::Unsupported {
                            "Review (Unsupported)…"
                        } else {
                            "Install…"
                        };
                        let enabled = !busy
                            && (entry.kind == MarketplaceKind::Theme || extensions_available);
                        let primary = entry.compat == MarketplaceCompat::FullySupported;
                        if card_action_button(ui, palette, btn_label, enabled, primary).clicked() {
                            app.begin_marketplace_install(entry.clone(), false);
                        }
                    }
                }
            });
        });
}

fn toggle_pill(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    active: bool,
    hover: &str,
) -> bool {
    let fill = if active {
        palette.accent
    } else {
        palette.surface_hover
    };
    let fg = if active {
        Color32::from_rgb(10, 14, 12)
    } else {
        palette.text
    };
    let stroke = Stroke::new(
        1.0,
        if active {
            palette.accent
        } else {
            Color32::from_rgba_unmultiplied(
                palette.text.r(),
                palette.text.g(),
                palette.text.b(),
                58,
            )
        },
    );
    ui.add(
        egui::Button::new(RichText::new(label).font(theme::semibold(11.5)).color(fg))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(12)),
    )
    .on_hover_text(hover)
    .clicked()
}

fn card_action_button(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    enabled: bool,
    accent: bool,
) -> egui::Response {
    let fill = if accent {
        Color32::from_rgba_unmultiplied(
            palette.accent.r(),
            palette.accent.g(),
            palette.accent.b(),
            36,
        )
    } else {
        palette.surface_hover
    };
    let stroke = Stroke::new(
        1.0,
        if accent {
            palette.accent
        } else {
            Color32::from_rgba_unmultiplied(
                palette.text.r(),
                palette.text.g(),
                palette.text.b(),
                48,
            )
        },
    );
    let fg = if accent { palette.text } else { palette.text };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).font(theme::semibold(11.5)).color(fg))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(10)),
    )
}

fn filter_chip(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    active: bool,
    on_click: impl FnOnce(),
) {
    let fill = if active {
        palette.accent
    } else {
        palette.surface_hover
    };
    let fg = if active {
        Color32::from_rgb(10, 14, 12)
    } else {
        palette.text
    };
    let resp = ui.add(
        egui::Button::new(RichText::new(label).font(theme::medium(11.5)).color(fg))
            .fill(fill)
            .corner_radius(CornerRadius::same(12)),
    );
    if resp.clicked() {
        on_click();
    }
}

fn compat_badge(ui: &mut Ui, palette: &Palette, compat: MarketplaceCompat) {
    let (bg, fg) = match compat {
        MarketplaceCompat::FullySupported => (
            Color32::from_rgba_unmultiplied(29, 185, 84, 42),
            Color32::from_rgb(76, 224, 128),
        ),
        MarketplaceCompat::PartiallySupported => (
            Color32::from_rgba_unmultiplied(240, 180, 41, 42),
            palette.warning,
        ),
        MarketplaceCompat::NativeEquivalent => (
            Color32::from_rgba_unmultiplied(56, 189, 248, 42),
            Color32::from_rgb(106, 214, 255),
        ),
        MarketplaceCompat::Unsupported => (
            Color32::from_rgba_unmultiplied(235, 87, 87, 42),
            Color32::from_rgb(245, 118, 118),
        ),
        MarketplaceCompat::Untested => (
            Color32::from_rgba_unmultiplied(168, 162, 158, 36),
            palette.secondary,
        ),
    };
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(compat.label())
                    .font(theme::semibold(10.5))
                    .color(fg),
            );
        });
}

fn paint_preview_banner(
    ui: &mut Ui,
    palette: &Palette,
    style: PreviewStyle,
    kind: MarketplaceKind,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 54.0), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    let (bg, accent1, accent2, tag_text) = match style {
        PreviewStyle::Karaoke => (
            Color32::from_rgb(16, 20, 34),
            Color32::from_rgb(104, 178, 255),
            Color32::from_rgb(232, 138, 255),
            "SYNCED KARAOKE",
        ),
        PreviewStyle::LiquidGlass => (
            Color32::from_rgb(14, 24, 34),
            Color32::from_rgb(122, 220, 255),
            Color32::from_rgb(80, 138, 245),
            "LIQUID GLASS",
        ),
        PreviewStyle::OledTheme => (
            Color32::from_rgb(2, 2, 4),
            Color32::from_rgb(38, 214, 122),
            Color32::from_rgb(66, 138, 255),
            "TRUE BLACK OLED",
        ),
        PreviewStyle::EmeraldTheme => (
            Color32::from_rgb(10, 18, 16),
            Color32::from_rgb(26, 217, 130),
            Color32::from_rgb(41, 240, 150),
            "COLOR.INI THEME",
        ),
        PreviewStyle::NordicTheme => (
            Color32::from_rgb(22, 27, 36),
            Color32::from_rgb(136, 192, 208),
            Color32::from_rgb(143, 188, 187),
            "NORDIC SLATE",
        ),
        PreviewStyle::PlayerControl => (
            Color32::from_rgb(18, 24, 22),
            palette.accent,
            Color32::from_rgb(120, 198, 255),
            "PLAYBACK",
        ),
        PreviewStyle::QueueBadge => (
            Color32::from_rgb(22, 20, 30),
            Color32::from_rgb(166, 138, 255),
            palette.accent,
            "QUEUE",
        ),
        PreviewStyle::ModalTool => (
            Color32::from_rgb(24, 22, 26),
            Color32::from_rgb(244, 180, 72),
            Color32::from_rgb(112, 188, 255),
            "NATIVE MODAL",
        ),
        PreviewStyle::KeyboardTool => (
            Color32::from_rgb(20, 24, 30),
            Color32::from_rgb(98, 216, 182),
            Color32::from_rgb(130, 168, 255),
            "SHORTCUTS",
        ),
    };

    painter.rect_filled(rect, CornerRadius::same(7), bg);
    // Decorative soft chromatic accents
    painter.circle_filled(
        rect.left_top() + vec2(34.0, 26.0),
        22.0,
        accent1.linear_multiply(0.32),
    );
    painter.circle_filled(
        rect.right_bottom() - vec2(44.0, 18.0),
        26.0,
        accent2.linear_multiply(0.26),
    );
    // Miniature UI bars inside preview
    let bar1 = Rect::from_min_size(rect.left_top() + vec2(14.0, 16.0), vec2(96.0, 7.0));
    let bar2 = Rect::from_min_size(rect.left_top() + vec2(14.0, 29.0), vec2(64.0, 6.0));
    painter.rect_filled(bar1, CornerRadius::same(3), accent1.linear_multiply(0.85));
    painter.rect_filled(
        bar2,
        CornerRadius::same(3),
        Color32::from_white_alpha(95),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0, Color32::from_white_alpha(28)),
        egui::StrokeKind::Inside,
    );
    let badge = format!("{} · {}", kind.label().to_ascii_uppercase(), tag_text);
    painter.text(
        rect.right_center() - vec2(12.0, 0.0),
        Align2::RIGHT_CENTER,
        badge,
        theme::semibold(10.0),
        Color32::from_white_alpha(190),
    );
}
