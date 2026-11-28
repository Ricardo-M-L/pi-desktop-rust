//! The session snapshot supplies effective project values while edits target the global Pi file.
use super::{Settings, limits::label};
use crate::{app::Lang, model_settings::target};
use anyhow::{Context, Result};
use eframe::egui::{self, Ui};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const QUEUE: &[(&str, &str)] = &[("one-at-a-time", "queueOneAtATime"), ("all", "queueAll")];

fn lookup<'a>(doc: &'a Settings, key: &str) -> Option<&'a Value> {
    match key.split_once('.') {
        Some((section, field)) => doc.get(section)?.get(field),
        None => doc.get(key),
    }
}

#[derive(Default, Clone)]
pub(super) struct Fields(BTreeMap<&'static str, Value>);

impl Fields {
    pub(super) fn dirty(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn apply(&self, doc: &mut Settings) -> Result<()> {
        for (&key, value) in &self.0 {
            let (object, field) = if let Some((section, field)) = key.split_once('.') {
                (
                    doc.entry(section)
                        .or_insert_with(|| json!({}))
                        .as_object_mut()
                        .with_context(|| format!("Invalid {section} in Pi settings"))?,
                    field,
                )
            } else {
                (&mut *doc, key)
            };
            if value.is_null() {
                object.remove(field);
            } else {
                object.insert(field.into(), value.clone());
            }
        }
        Ok(())
    }

    fn change(&mut self, key: &'static str, original: &Value, value: Value) {
        if &value == original {
            self.0.remove(key);
        } else {
            self.0.insert(key, value);
        }
    }

    fn flag(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        doc: &Settings,
        key: &'static str,
        title: &str,
        default: bool,
    ) {
        let original = lookup(doc, key).and_then(Value::as_bool).unwrap_or(default);
        let mut value = self.0.get(key).and_then(Value::as_bool).unwrap_or(original);
        let response = ui.checkbox(&mut value, label(lang, title));
        target(ui, &response, &format!("Pi {key}"));
        if response.changed() {
            self.change(key, &original.into(), value.into());
        }
    }

    fn choice(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        doc: &Settings,
        key: &'static str,
        options: &[(&str, &str)],
    ) {
        let original = lookup(doc, key)
            .and_then(Value::as_str)
            .unwrap_or(options[0].0);
        let current = self.0.get(key).and_then(Value::as_str).unwrap_or(original);
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.label(label(lang, key));
            let display = options
                .iter()
                .find(|(value, _)| *value == current)
                .map_or(current, |(_, title)| label(lang, title));
            let combo = egui::ComboBox::from_id_salt(("pi-choice", key))
                .selected_text(display)
                .show_ui(ui, |ui| {
                    for &(value, title) in options {
                        let item = ui.selectable_label(current == value, label(lang, title));
                        target(ui, &item, &format!("Pi {key} {value}"));
                        if item.clicked() {
                            chosen = Some(value);
                        }
                    }
                });
            target(ui, &combo.response, &format!("Pi {key}"));
        });
        if let Some(value) = chosen {
            self.change(key, &original.into(), value.into());
        }
    }

    fn timeout(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        doc: &Settings,
        key: &'static str,
        title: &str,
        default: u64,
    ) {
        let original = lookup(doc, key).and_then(Value::as_u64).unwrap_or(default);
        let mut value = self.0.get(key).and_then(Value::as_u64).unwrap_or(original);
        ui.horizontal(|ui| {
            ui.label(label(lang, title));
            let field = ui.add(
                egui::DragValue::new(&mut value)
                    .range(0..=9_007_199_254_740_991u64)
                    .speed(1000.),
            );
            target(ui, &field, &format!("Pi {key}"));
            if field.changed() {
                self.change(key, &original.into(), value.into());
            }
        });
    }

    fn text(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        doc: &Settings,
        key: &'static str,
        title: &str,
        hint: &str,
    ) {
        let original = lookup(doc, key).unwrap_or(&Value::Null);
        let current = self.0.get(key).unwrap_or(original);
        let id = ui.make_persistent_id(("pi-session-text", key));
        let mut buffer =
            ui.data(|data| data.get_temp::<String>(id))
                .unwrap_or_else(|| match current {
                    Value::Array(parts) => parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" "),
                    _ => current.as_str().unwrap_or_default().to_owned(),
                });
        ui.horizontal(|ui| {
            ui.label(label(lang, title));
            let field = ui.add(
                egui::TextEdit::singleline(&mut buffer)
                    .id(id)
                    .hint_text(label(lang, hint)),
            );
            target(ui, &field, &format!("Pi {key}"));
            if field.lost_focus() {
                ui.data_mut(|data| data.remove::<String>(id));
                let value = if key == "npmCommand" {
                    let parts: Vec<_> = buffer.split_whitespace().collect();
                    if parts.is_empty() {
                        Value::Null
                    } else {
                        json!(parts)
                    }
                } else if buffer.is_empty() {
                    Value::Null
                } else {
                    Value::String(buffer.clone())
                };
                self.change(key, original, value);
            } else if field.has_focus() {
                ui.data_mut(|data| data.insert_temp(id, buffer.clone()));
            }
        });
    }

    pub(super) fn conversation(&mut self, ui: &mut Ui, l: Lang, active: &Settings) {
        ui.heading(label(l, "sectionConversation"));
        self.choice(ui, l, active, "steeringMode", QUEUE);
        self.choice(ui, l, active, "followUpMode", QUEUE);
        self.flag(ui, l, active, "hideThinkingBlock", "hideThinking", false);
        self.flag(ui, l, active, "showCacheMissNotices", "cacheNotices", false);
    }

    pub(super) fn network(&mut self, ui: &mut Ui, l: Lang, global: &Settings, active: &Settings) {
        ui.heading(label(l, "sectionNetwork"));
        self.choice(
            ui,
            l,
            active,
            "transport",
            &[
                ("auto", "transportAuto"),
                ("sse", "SSE"),
                ("websocket", "WebSocket"),
                ("websocket-cached", "transportWsCached"),
            ],
        );
        self.timeout(
            ui,
            l,
            global,
            "httpConnectTimeoutMs",
            "httpConnectTimeout",
            30000,
        );
        self.timeout(
            ui,
            l,
            active,
            "httpIdleTimeoutMs",
            "httpIdleTimeout",
            300000,
        );
        self.timeout(
            ui,
            l,
            active,
            "websocketConnectTimeoutMs",
            "wsTimeout",
            15000,
        );
        self.choice(
            ui,
            l,
            global,
            "cacheWarming",
            &[
                ("streaming", "cacheWarmingStreaming"),
                ("idle", "cacheWarmingIdle"),
                ("off", "cacheWarmingOff"),
            ],
        );
    }

    pub(super) fn tools_and_projects(&mut self, ui: &mut Ui, l: Lang, active: &Settings) {
        ui.heading(label(l, "sectionToolShell"));
        self.text(
            ui,
            l,
            active,
            "shellPath",
            "shellPath",
            "shellPathPlaceholder",
        );
        self.text(
            ui,
            l,
            active,
            "shellCommandPrefix",
            "shellPrefix",
            "shellPrefixPlaceholder",
        );
        self.text(ui, l, active, "npmCommand", "npmCommand", "npm");
        ui.heading(label(l, "sectionImages"));
        self.flag(ui, l, active, "images.autoResize", "imageAutoResize", true);
        self.flag(ui, l, active, "images.blockImages", "blockImages", false);
        ui.heading(label(l, "sectionTrust"));
        self.choice(
            ui,
            l,
            active,
            "defaultProjectTrust",
            &[
                ("ask", "trustAsk"),
                ("always", "trustAlways"),
                ("never", "trustNever"),
            ],
        );
        self.flag(ui, l, active, "enableSkillCommands", "skillCommands", true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_individual_fields_and_removes_cleared_command() {
        let mut doc = json!({"images":{"autoResize":false,"futureMode":"pixel"},"shellCommandPrefix":"old","other":7})
            .as_object().unwrap().clone();
        let mut draft = Fields::default();
        draft.change("images.blockImages", &false.into(), true.into());
        draft.change("shellCommandPrefix", &"old".into(), Value::Null);
        draft.change("steeringMode", &"one-at-a-time".into(), "all".into());
        draft.change(
            "steeringMode",
            &"one-at-a-time".into(),
            "one-at-a-time".into(),
        );
        draft.apply(&mut doc).unwrap();
        assert_eq!(
            json!(doc),
            json!({"images":{"autoResize":false,"blockImages":true,"futureMode":"pixel"},"other":7})
        );
    }
}
