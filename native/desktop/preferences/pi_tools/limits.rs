//! Each field is committed against the most recent nested settings object.
use super::Settings;
use crate::{app::Lang, model_settings::target};
use anyhow::{Context, Result};
use eframe::egui::{self, Ui};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn label<'a>(lang: Lang, key: &'a str) -> &'a str {
    let language = lang.code();
    include!(concat!(env!("OUT_DIR"), "/pi-settings-labels.rs"))
}

#[derive(Default, Clone)]
pub(super) struct Limits(BTreeMap<(&'static str, &'static str), Value>);

impl Limits {
    pub(super) fn dirty(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn apply(&self, doc: &mut Settings) -> Result<()> {
        for (&(section, field), value) in &self.0 {
            let group = doc
                .entry(section)
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .with_context(|| format!("Invalid {section} in Pi settings"))?;
            group.insert(field.into(), value.clone());
        }
        Ok(())
    }

    fn change(&mut self, key: (&'static str, &'static str), original: Value, value: Value) {
        if original == value {
            self.0.remove(&key);
        } else {
            self.0.insert(key, value);
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, lang: Lang, doc: &Settings, effective: Option<&Settings>) {
        let active = effective.unwrap_or(doc);
        #[cfg(feature = "qa-input")]
        let mut shown = serde_json::Map::new();
        for (section, title, toggle_label, fields) in [
            (
                "retry",
                "sectionRetry",
                "retryEnabled",
                &[
                    ("maxRetries", "retryMax", 3_u64, 1.0),
                    ("baseDelayMs", "retryDelay", 2000, 500.0),
                    ("maxAgentDelayMs", "retryMaxDelay", 60000, 5000.0),
                ][..],
            ),
            (
                "compaction",
                "sectionCompaction",
                "autoCompaction",
                &[
                    ("reserveTokens", "compactionReserve", 16384, 512.0),
                    ("keepRecentTokens", "compactionKeep", 20000, 512.0),
                ][..],
            ),
        ] {
            ui.heading(label(lang, title));
            let original = active
                .get(section)
                .and_then(|s| s["enabled"].as_bool())
                .unwrap_or(true);
            let mut enabled = self
                .0
                .get(&(section, "enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(original);
            #[cfg(feature = "qa-input")]
            shown.insert(format!("{section}.enabled"), enabled.into());
            let toggle = ui.checkbox(&mut enabled, label(lang, toggle_label));
            target(ui, &toggle, &format!("Pi {section}.enabled"));
            if toggle.changed() {
                self.change((section, "enabled"), original.into(), enabled.into());
            }
            ui.add_enabled_ui(section != "retry" || enabled, |ui| {
                for &(field, title, fallback, step) in fields {
                    // The original settings form always reads the provider wait ceiling globally.
                    let source = if field == "maxAgentDelayMs" { doc } else { active };
                    let original = source
                        .get(section)
                        .and_then(|s| s[field].as_u64())
                        .unwrap_or(fallback);
                    let mut current = self
                        .0
                        .get(&(section, field))
                        .and_then(Value::as_u64)
                        .unwrap_or(original);
                    #[cfg(feature = "qa-input")]
                    shown.insert(format!("{section}.{field}"), current.into());
                    ui.horizontal(|ui| {
                        ui.label(label(lang, title));
                        let response = ui.add(
                            egui::DragValue::new(&mut current)
                                .range(0..=9_007_199_254_740_991u64)
                                .speed(step),
                        );
                        target(ui, &response, &format!("Pi {section}.{field}"));
                        if response.changed() {
                            self.change((section, field), original.into(), current.into());
                        }
                    });
                }
            });
            ui.add_space(6.);
        }
        #[cfg(feature = "qa-input")]
        if ui.data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-pi-limits"))).unwrap_or(false) {
            shown.insert("live".into(), effective.is_some().into());
            println!("PI_SETTINGS_LIMITS {}", Value::Object(shown));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_merge_each_field_and_do_not_recreate_discarded_changes() {
        let mut draft = Limits::default();
        draft.change(("retry", "enabled"), true.into(), false.into());
        draft.change(("compaction", "keepRecentTokens"), 20000.into(), 0.into());
        draft.change(("retry", "maxRetries"), 3.into(), 4.into());
        draft.change(("retry", "maxRetries"), 3.into(), 3.into());
        let mut settings =
            json!({"retry":{"maxRetries":7,"fromCli":1},"compaction":{"reserveTokens":512}})
                .as_object()
                .unwrap()
                .clone();
        draft.apply(&mut settings).unwrap();
        assert_eq!(
            settings["retry"],
            json!({"enabled":false,"maxRetries":7,"fromCli":1})
        );
        assert_eq!(
            settings["compaction"],
            json!({"keepRecentTokens":0,"reserveTokens":512})
        );
    }
}
