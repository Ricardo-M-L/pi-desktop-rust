use super::tr;
use crate::{app::Lang, storage};
use anyhow::Result;
use eframe::egui::{self, Event, Key, Modifiers};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shortcut {
    Palette,
    Help,
    Notification,
}
pub(super) const SHORTCUTS: [Shortcut; 3] =
    [Shortcut::Palette, Shortcut::Help, Shortcut::Notification];
impl Shortcut {
    pub(super) fn label(self, lang: Lang) -> &'static str {
        tr(
            lang,
            match self {
                Self::Palette => "shortcuts.commandPalette",
                Self::Help => "shortcuts.thisSheet",
                Self::Notification => "shortcuts.completionNotification",
            },
        )
    }
    pub(super) fn field_id(self) -> &'static str {
        match self {
            Self::Palette => "commandPalette",
            Self::Help => "shortcuts",
            Self::Notification => "completionNotification",
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Binding {
    key: String,
    #[serde(default)]
    ctrl: bool,
    #[serde(default)]
    meta: bool,
    #[serde(default)]
    shift: bool,
    #[serde(default)]
    alt: bool,
}
impl Binding {
    fn from_key(key: &str, mods: Modifiers) -> Self {
        let command = mods.ctrl || mods.mac_cmd || mods.command;
        Self {
            key: key.to_lowercase(),
            ctrl: command,
            meta: command,
            shift: mods.shift,
            alt: mods.alt,
        }
    }
    fn matches(&self, key: &str, mods: Modifiers) -> bool {
        self.key.eq_ignore_ascii_case(key)
            && self.shift == mods.shift
            && self.alt == mods.alt
            && (self.ctrl || self.meta) == (mods.ctrl || mods.mac_cmd || mods.command)
    }
    pub(super) fn display(&self) -> String {
        let mac = cfg!(target_os = "macos");
        let mut parts = Vec::new();
        if self.ctrl || self.meta {
            parts.push(if mac { "⌘" } else { "Ctrl" });
        }
        if self.shift {
            parts.push(if mac { "⇧" } else { "Shift" });
        }
        if self.alt {
            parts.push(if mac { "⌥" } else { "Alt" });
        }
        let key = match self.key.as_str() {
            " " => "Space".into(),
            "arrowup" => "↑".into(),
            "arrowdown" => "↓".into(),
            "arrowright" => "→".into(),
            "arrowleft" => "←".into(),
            s if s.chars().count() == 1
                || s.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok()) =>
            {
                s.to_uppercase()
            }
            s => {
                let mut chars = s.chars();
                chars.next().map_or(String::new(), |c| {
                    c.to_uppercase().to_string() + chars.as_str()
                })
            }
        };
        parts.push(&key);
        parts.join(if mac { "" } else { "+" })
    }
}
#[derive(Clone, Debug, Serialize)]
pub(super) struct Bindings {
    #[serde(rename = "commandPalette")]
    palette: Binding,
    shortcuts: Binding,
    #[serde(rename = "completionNotification")]
    notification: Binding,
}
impl Default for Bindings {
    fn default() -> Self {
        let command = Modifiers::COMMAND;
        Self {
            palette: Binding::from_key("k", command),
            shortcuts: Binding::from_key("/", command),
            notification: Binding::from_key("n", Modifiers::SHIFT | command),
        }
    }
}
impl Bindings {
    pub(super) fn get(&self, which: Shortcut) -> &Binding {
        match which {
            Shortcut::Palette => &self.palette,
            Shortcut::Help => &self.shortcuts,
            Shortcut::Notification => &self.notification,
        }
    }
    fn set(&mut self, which: Shortcut, value: Binding) {
        *match which {
            Shortcut::Palette => &mut self.palette,
            Shortcut::Help => &mut self.shortcuts,
            Shortcut::Notification => &mut self.notification,
        } = value;
    }
    fn decode(data: Value) -> Self {
        let mut out = Self::default();
        for which in SHORTCUTS {
            if let Ok(binding) = serde_json::from_value::<Binding>(data[which.field_id()].clone())
                && !binding.key.is_empty()
            {
                out.set(which, binding);
            }
        }
        out
    }
    fn read(profile: &Path, native: &Path) -> Result<Self> {
        if native.try_exists()? {
            return Ok(Self::decode(storage::read_json(native)?));
        }
        let db = profile.join("Local Storage/leveldb");
        if !db.join("CURRENT").try_exists()? {
            return Ok(Self::default());
        }
        Ok(storage::chromium::read_item(
            &db,
            b"_file://\0\x01pi-desktop:shortcut-bindings",
            |raw| {
                let value =
                    serde_json::from_str(&storage::chromium::text(raw)?).unwrap_or(Value::Null);
                Ok(Self::decode(value))
            },
        )?
        .unwrap_or_default())
    }
    pub(super) fn load(profile: &Path) -> Result<Self> {
        let native = profile.join("native-shortcuts.json");
        if native.try_exists()? || !profile.join("Local Storage/leveldb/CURRENT").try_exists()? {
            return Self::read(profile, &native);
        }
        storage::edit_json_from(&native, |p| Self::read(profile, p), |_| Ok(()))
    }
    pub(super) fn save(
        profile: &Path,
        which: Shortcut,
        key: &str,
        mods: Modifiers,
    ) -> Result<Self> {
        storage::edit_json_from(
            &profile.join("native-shortcuts.json"),
            |p| Self::read(profile, p),
            |all| {
                all.set(which, Binding::from_key(key, mods));
                Ok(())
            },
        )
    }
}

/// Convert the logical egui key to KeyboardEvent.key used by the Electron profile.
pub(super) fn key_name(key: Key) -> &'static str {
    match key {
        Key::ArrowUp => "ArrowUp",
        Key::ArrowDown => "ArrowDown",
        Key::ArrowLeft => "ArrowLeft",
        Key::ArrowRight => "ArrowRight",
        Key::Space => " ",
        k if k.symbol_or_name().chars().count() == 1 => k.symbol_or_name(),
        k => k.name(),
    }
}
pub(super) struct Press {
    pub key: Key,
    pub text: String,
    pub mods: Modifiers,
}
pub(super) fn take(
    ctx: &egui::Context,
    repeat_arrows: bool,
    accepts: impl Fn(&str, Key, Modifiers) -> bool,
) -> Option<Press> {
    ctx.input_mut(|input| {
        let found = input.events.iter().enumerate().find_map(|(index, event)| {
            let Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                return None;
            };
            if *repeat
                && !(repeat_arrows
                    && matches!(
                        key,
                        Key::ArrowDown | Key::ArrowUp | Key::ArrowLeft | Key::ArrowRight
                    ))
            {
                return None;
            }
            let logical = key_name(*key);
            let adjacent = match input.events.get(index + 1) {
                Some(Event::Text(text))
                    if text.chars().count() == 1
                        && logical.chars().count() == 1
                        && (text.eq_ignore_ascii_case(logical)
                            || ((modifiers.shift || modifiers.alt)
                                && !modifiers.command
                                && !modifiers.ctrl
                                && !modifiers.mac_cmd)) =>
                {
                    Some(text.as_str())
                }
                _ => None,
            };
            let text = adjacent.unwrap_or(logical);
            accepts(text, *key, *modifiers).then(|| {
                (
                    index,
                    adjacent.is_some(),
                    Press {
                        key: *key,
                        text: text.to_owned(),
                        mods: *modifiers,
                    },
                )
            })
        })?;
        let (index, with_text, pressed) = found;
        input
            .events
            .drain(index..index + 1 + usize::from(with_text));
        Some(pressed)
    })
}
pub(super) fn shortcut(
    bindings: &Bindings,
    text: &str,
    key: Key,
    mods: Modifiers,
) -> Option<Shortcut> {
    SHORTCUTS.into_iter().find(|&which| {
        let b = bindings.get(which);
        b.matches(text, mods) || b.matches(key_name(key), mods)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn partial_profile_preserves_valid_bindings_and_requires_exact_modifiers() {
        let saved = Bindings::decode(json!({
            "commandPalette":{"key":"j","meta":true,"alt":true},
            "shortcuts":{"key":42},
            "completionNotification":{"key":""}
        }));
        for command in [Modifiers::MAC_CMD, Modifiers::CTRL] {
            let mods = command | Modifiers::ALT;
            assert_eq!(shortcut(&saved, "J", Key::J, mods), Some(Shortcut::Palette));
            assert_eq!(shortcut(&saved, "J", Key::J, mods | Modifiers::SHIFT), None);
            assert_eq!(shortcut(&saved, "J", Key::J, command), None);
        }
        for which in [Shortcut::Help, Shortcut::Notification] {
            assert_eq!(saved.get(which), Bindings::default().get(which));
        }
    }

    #[test]
    fn independently_recorded_shortcuts_merge_across_windows() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path();
        std::thread::scope(|scope| {
            scope.spawn(|| Bindings::save(path, Shortcut::Palette, "p", Modifiers::ALT).unwrap());
            scope.spawn(|| Bindings::save(path, Shortcut::Help, "h", Modifiers::SHIFT).unwrap());
        });
        let saved = Bindings::load(path).unwrap();
        assert_eq!(saved.palette, Binding::from_key("p", Modifiers::ALT));
        assert_eq!(saved.shortcuts, Binding::from_key("h", Modifiers::SHIFT));
        assert_eq!(saved.notification, Bindings::default().notification);
    }

    #[test]
    fn commands_preserve_following_text_and_allow_held_arrows_in_the_list() {
        let mods = Modifiers::COMMAND;
        let key = |k, repeat, m| Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat,
            modifiers: m,
        };
        let input = egui::RawInput {
            events: vec![
                key(Key::K, false, mods),
                Event::Text("g".into()),
                key(Key::ArrowDown, false, Modifiers::NONE),
                key(Key::ArrowDown, true, Modifiers::NONE),
            ],
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let _ = ctx.run(input, |ctx| {
            assert_eq!(take(ctx, false, |_, k, _| k == Key::K).unwrap().text, "K");
            assert!(take(ctx, false, |_, k, _| k == Key::ArrowDown).is_some());
            assert!(take(ctx, false, |_, k, _| k == Key::ArrowDown).is_none());
            assert!(take(ctx, true, |_, k, _| k == Key::ArrowDown).is_some());
            assert!(ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e,Event::Text(t) if t=="g"))
            }));
        });
    }
}
