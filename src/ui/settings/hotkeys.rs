use super::{RowText, filtered_row_sized, section, section_matches};
use crate::{
    app::App,
    global_hotkeys::{Binding, Status},
    model::{Action, Page},
    theme,
};

fn id() -> egui::Id {
    egui::Id::unique("record-global-hotkey")
}

pub(crate) fn recording(ctx: &egui::Context) -> Option<usize> {
    ctx.data_mut(|d| d.get_temp(id()))
}

pub(crate) fn cancel(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<usize>(id()));
}

pub(crate) fn capture(app: &mut App, ctx: &egui::Context) -> bool {
    let Some(slot) = recording(ctx) else {
        return false;
    };
    if !matches!(app.page(), Page::Settings) || app.dialog.is_some() || !ctx.input(|i| i.focused) {
        cancel(ctx);
        return false;
    }
    let key = ctx.input_mut(|i| {
        let mut first = None;
        i.events.retain(|event| match event {
            egui::Event::Key {
                key,
                physical_key,
                modifiers,
                pressed,
                repeat,
                ..
            } => {
                if *pressed && !repeat {
                    first.get_or_insert((physical_key.unwrap_or(*key), *modifiers));
                }
                false
            }
            egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Cut | egui::Event::Copy => {
                false
            }
            _ => true,
        });
        first
    });
    if let Some((key, mods)) = key {
        if key == egui::Key::Escape {
            cancel(ctx);
            app.global_hotkeys.status[slot] = Status::Idle;
        } else if let Some(binding) = Binding::from_key(key, mods) {
            cancel(ctx);
            if app.exp_prefs.global_hotkeys[1 - slot] == Some(binding) {
                app.global_hotkeys.status[slot] = Status::Busy;
            } else {
                app.actions
                    .push(Action::SetGlobalHotkey(slot, Some(binding)));
            }
        }
    }
    true
}

pub(super) fn show(app: &mut App, ui: &mut egui::Ui, needle: &str) -> bool {
    let l = app.locale;
    let palette = app.palette;
    let title = l.liquid("Global hotkeys", "Глобальные горячие клавиши");
    let rows = [
        l.liquid("Previous track", "Предыдущий трек"),
        l.liquid("Next track", "Следующий трек"),
    ]
    .map(|name| {
        RowText::new(
            name,
            l.liquid(
                "Works while another app is active.",
                "Работает и в других приложениях.",
            ),
        )
    });
    if !section_matches(needle, title, &rows) {
        cancel(ui.ctx());
        return false;
    }
    section(ui, &palette, title, |ui| {
        for (slot, mut row) in rows.into_iter().enumerate() {
            let active = recording(ui.ctx()) == Some(slot);
            let state = app.global_hotkeys.status[slot];
            let binding = app.exp_prefs.global_hotkeys[slot];
            let label = if active {
                l.liquid("Press keys…", "Нажмите клавиши…").to_owned()
            } else {
                binding
                    .map(Binding::label)
                    .unwrap_or_else(|| l.liquid("Assign", "Назначить").to_owned())
            };
            let clear = l.liquid("Clear", "Снять");
            let width = theme::soft_button_width(ui, &label)
                + if binding.is_some() {
                    theme::soft_button_width(ui, clear) + ui.spacing().item_spacing.x
                } else {
                    0.0
                };
            if !row.matches(needle, title) {
                if active {
                    cancel(ui.ctx());
                }
                continue;
            }
            if active {
                row.description = l
                    .liquid(
                        "Ctrl or Alt + key, or F1–F11. Esc cancels.",
                        "Ctrl или Alt + клавиша, либо F1–F11. Esc для отмены.",
                    )
                    .into();
            } else {
                row.description = match state {
                    Status::Busy => l
                        .liquid(
                            "Shortcut already in use. Try another.",
                            "Сочетание занято. Выберите другое.",
                        )
                        .into(),
                    Status::Unavailable => l
                        .liquid(
                            "Windows could not register this shortcut.",
                            "Windows не удалось назначить сочетание.",
                        )
                        .into(),
                    Status::Pending => l.liquid("Applying…", "Применяем…").into(),
                    Status::Idle => row.description,
                };
            }
            filtered_row_sized(ui, &palette, "", title, &row, width, |ui| {
                ui.add_enabled_ui(state != Status::Pending, |ui| {
                    ui.horizontal(|ui| {
                        if theme::soft_button(ui, &palette, None, &label, false).clicked() {
                            if active {
                                cancel(ui.ctx());
                                app.global_hotkeys.status[slot] = Status::Idle;
                            } else {
                                app.global_hotkeys.status[slot] = Status::Idle;
                                ui.ctx().data_mut(|d| d.insert_temp(id(), slot));
                            }
                        }
                        if binding.is_some()
                            && theme::soft_button(ui, &palette, None, clear, false).clicked()
                        {
                            cancel(ui.ctx());
                            app.actions.push(Action::SetGlobalHotkey(slot, None));
                        }
                    });
                });
            });
        }
    });
    true
}
