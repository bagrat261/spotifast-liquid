//! Windows-only playback shortcuts. The OS owns each chord while the app runs.
mod windows;

use crate::{app::App, backend::Waker, model::Action};
use egui::{Key, Modifiers};
use serde::{Deserialize, Serialize};
use windows::Listener;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub modifiers: u32,
    pub vk: u32,
}

impl Binding {
    pub(crate) fn from_key(key: Key, mods: Modifiers) -> Option<Self> {
        let modifiers =
            u32::from(mods.alt) | (u32::from(mods.ctrl) << 1) | (u32::from(mods.shift) << 2);
        let vk = match key {
            Key::ArrowLeft => 0x25,
            Key::ArrowUp => 0x26,
            Key::ArrowRight => 0x27,
            Key::ArrowDown => 0x28,
            Key::PageUp => 0x21,
            Key::PageDown => 0x22,
            Key::End => 0x23,
            Key::Home => 0x24,
            Key::Space => 0x20,
            _ => match key.name().as_bytes() {
                [b @ (b'A'..=b'Z' | b'0'..=b'9')] => u32::from(*b),
                [b'F', ..] => 0x6f + key.name()[1..].parse::<u32>().ok()?,
                _ => return None,
            },
        };
        let binding = Self { modifiers, vk };
        binding.valid().then_some(binding)
    }

    fn valid(self) -> bool {
        // Never take unmodified typing keys, Shift+letter, Alt+F4 or debugger F12.
        let function = matches!(self.vk, 0x70..=0x7a | 0x7c..=0x87);
        self.modifiers <= 7
            && (function
                || (self.modifiers & 3 != 0
                    && matches!(self.vk, 0x20..=0x28 | 0x30..=0x39 | 0x41..=0x5a)))
            && !(self.vk == 0x73 && self.modifiers == 1)
    }

    pub(crate) fn label(self) -> String {
        let mut out = String::new();
        for (bit, name) in [(2, "Ctrl+"), (1, "Alt+"), (4, "Shift+")] {
            if self.modifiers & bit != 0 {
                out.push_str(name);
            }
        }
        match self.vk {
            0x20..=0x28 => out.push_str(
                ["Space", "PgUp", "PgDn", "End", "Home", "←", "↑", "→", "↓"]
                    [(self.vk - 0x20) as usize],
            ),
            0x70..=0x87 => out.push_str(&format!("F{}", self.vk - 0x6f)),
            _ => out.push(char::from(self.vk as u8)),
        }
        out
    }
}

pub(crate) fn read_bindings<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<[Option<Binding>; 2], D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(std::array::from_fn(|i| {
        serde_json::from_value::<Binding>(value.get(i)?.clone())
            .ok()
            .filter(|b| b.valid())
    }))
}

enum Event {
    Pressed(usize),
    Registered(usize, Option<Binding>),
    Failed(usize, u32),
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) enum Status {
    #[default]
    Idle,
    Pending,
    Busy,
    Unavailable,
}

pub(crate) struct Hotkeys {
    wake: Option<Waker>,
    listener: Option<Listener>,
    pub(crate) status: [Status; 2],
}

impl Hotkeys {
    pub(crate) fn new(wake: Option<Waker>, bindings: [Option<Binding>; 2]) -> Self {
        let mut state = Self {
            wake,
            listener: None,
            status: [Status::Idle; 2],
        };
        if state.wake.is_some() {
            for (slot, binding) in bindings.into_iter().enumerate() {
                if binding.is_some() {
                    state.set(slot, binding);
                }
            }
        }
        state
    }

    pub(crate) fn set(&mut self, slot: usize, binding: Option<Binding>) {
        if slot >= 2 || self.status[slot] == Status::Pending || binding.is_some_and(|b| !b.valid())
        {
            return;
        }
        if self.listener.is_none()
            && let Some(wake) = self.wake.clone()
        {
            self.listener = Listener::start(move || wake.wake()).ok();
        }
        self.status[slot] = if self.listener.as_ref().is_some_and(|l| l.set(slot, binding)) {
            Status::Pending
        } else {
            Status::Unavailable
        };
    }
}

impl App {
    pub(crate) fn handle_global_hotkeys(&mut self, ctx: &egui::Context) {
        while let Some(event) = self
            .global_hotkeys
            .listener
            .as_ref()
            .and_then(Listener::try_recv)
        {
            match event {
                Event::Pressed(slot) => {
                    if let Some(target) = crate::ui::settings::hotkeys::recording(ctx) {
                        crate::ui::settings::hotkeys::cancel(ctx);
                        self.global_hotkeys.status[target] = if slot != target {
                            Status::Busy
                        } else {
                            Status::Idle
                        };
                    } else if self.global_hotkeys.status[slot] != Status::Pending {
                        self.actions.push(if slot == 0 {
                            Action::Previous
                        } else {
                            Action::Next
                        });
                    }
                }
                Event::Registered(slot, binding) => {
                    self.global_hotkeys.status[slot] = Status::Idle;
                    if self.exp_prefs.global_hotkeys[slot] != binding {
                        self.exp_prefs.global_hotkeys[slot] = binding;
                        self.save_experimental_prefs();
                    }
                }
                Event::Failed(slot, code) => {
                    self.global_hotkeys.status[slot] = if code == 1409 {
                        Status::Busy
                    } else {
                        Status::Unavailable
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn global_hotkey_keys_and_persistence() {
        assert_eq!(Binding::from_key(Key::A, Modifiers::SHIFT), None);
        assert_eq!(Binding::from_key(Key::F12, Modifiers::CTRL), None);
        assert_eq!(Binding::from_key(Key::F4, Modifiers::ALT), None);
        let b = Binding::from_key(Key::ArrowRight, Modifiers::CTRL | Modifiers::ALT).unwrap();
        assert_eq!(b.label(), "Ctrl+Alt+→");
        assert_eq!(
            Binding::from_key(Key::F9, Modifiers::NONE).unwrap().vk,
            0x78
        );
        assert_eq!(
            Binding::from_key(Key::Num1, Modifiers::CTRL).unwrap().vk,
            0x31
        );
        let mut prefs = crate::experimental_prefs::ExperimentalUiPrefs::default();
        prefs.global_hotkeys[1] = Some(b);
        let json = prefs.encode().unwrap();
        let restored: crate::experimental_prefs::ExperimentalUiPrefs =
            serde_json::from_str(&json).unwrap();
        assert_eq!(restored.global_hotkeys, [None, Some(b)]);
        let invalid: crate::experimental_prefs::ExperimentalUiPrefs = serde_json::from_str(
            r#"{"custom_titlebar":true,"global_hotkeys":[{"modifiers":0,"vk":65},null]}"#,
        )
        .unwrap();
        assert_eq!(invalid.global_hotkeys, [None; 2]);
        assert_eq!(invalid.custom_titlebar, Some(true));
    }
}
