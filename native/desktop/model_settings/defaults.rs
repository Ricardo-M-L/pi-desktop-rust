use super::{document::merge, service::Provider};
use crate::{app::Lang, latest::Latest, storage};
use anyhow::{Result, ensure};
use eframe::egui::{self, Ui};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

const LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const KEYS: [&str; 5] = [
    "defaultProvider",
    "defaultModel",
    "defaultThinkingLevel",
    "enabledModels",
    "modelThinkingLevels",
];

#[derive(Clone)]
struct Snapshot {
    before: Map<String, Value>,
    draft: Map<String, Value>,
}
impl Snapshot {
    fn load(path: &Path) -> Result<Self> {
        let all = storage::read_object(path)?;
        let before = KEYS
            .iter()
            .filter_map(|&k| all.get(k).map(|v| (k.to_owned(), v.clone())))
            .collect::<Map<_, _>>();
        Ok(Self {
            draft: before.clone(),
            before,
        })
    }

    fn save(&self, path: &Path) -> Result<Self> {
        let result = storage::try_edit_object(path, |current| {
            // A model ID belongs to its provider. Resolve the pair as one change.
            let pair =
                |map: &Map<String, Value>| (map.get(KEYS[0]).cloned(), map.get(KEYS[1]).cloned());
            let before = pair(&self.before);
            let draft = pair(&self.draft);
            if before != draft {
                let live = pair(current);
                ensure!(
                    live == before || live == draft,
                    "The default model was changed by another writer"
                );
                for key in &KEYS[..2] {
                    if let Some(v) = self.draft.get(*key) {
                        current.insert((*key).into(), v.clone());
                    } else {
                        current.remove(*key);
                    }
                }
            }
            for key in &KEYS[2..] {
                let old = self.before.get(*key);
                let draft = self.draft.get(*key);
                if old == draft {
                    continue;
                }
                if let Some(v) = merge(old, draft, current.get(*key), key)? {
                    current.insert((*key).into(), v);
                } else {
                    current.remove(*key);
                }
            }
            Ok(())
        })?;
        let before = KEYS
            .iter()
            .filter_map(|&k| result.get(k).map(|v| (k.to_owned(), v.clone())))
            .collect::<Map<_, _>>();
        Ok(Self {
            draft: before.clone(),
            before,
        })
    }
}

#[derive(Default)]
pub struct Defaults {
    worker: Option<Latest<Option<Snapshot>, Snapshot>>,
    snapshot: Option<Snapshot>,
    pub pending: bool,
    saving: bool,
    scope: String,
    filter: String,
    binding: String,
    level: String,
    pub error: String,
}
impl Defaults {
    pub fn open(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.worker = Some(Latest::start(ctx, move |s: Option<Snapshot>, _| match s {
            Some(s) => s.save(&path),
            None => Snapshot::load(&path),
        }));
        self.reload();
    }
    pub fn reload(&mut self) {
        self.error.clear();
        if let Some(worker) = &self.worker {
            match worker.submit(None) {
                Ok(()) => self.pending = true,
                Err(e) => self.error = e.to_string(),
            }
        }
    }
    pub fn dirty(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.before != s.draft)
    }
    pub fn save(&mut self) {
        if !self.dirty() {
            return;
        }
        if let (Some(worker), Some(s)) = (&self.worker, &self.snapshot) {
            match worker.submit(Some(s.clone())) {
                Ok(()) => {
                    self.pending = true;
                    self.saving = true;
                    self.error.clear();
                }
                Err(e) => self.error = e.to_string(),
            }
        }
    }
    pub fn discard(&mut self) {
        if let Some(s) = &mut self.snapshot {
            s.draft = s.before.clone();
            self.scope = scope_text(&s.draft);
        }
        self.error.clear();
    }
    pub fn poll(&mut self) -> bool {
        let Some(result) = self.worker.as_ref().and_then(Latest::take) else {
            return false;
        };
        self.pending = false;
        let saving = std::mem::take(&mut self.saving);
        match result {
            Ok(s) => {
                self.scope = scope_text(&s.draft);
                self.snapshot = Some(s);
                self.error.clear();
                saving
            }
            Err(e) => {
                self.error = e.to_string();
                false
            }
        }
    }
    pub fn show(&mut self, ui: &mut Ui, catalog: &[Provider], l: Lang) {
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        let panel = ui.collapsing(
            l.t(
                "Defaults for new sessions",
                "新会话默认设置",
                "Параметры новых сеансов",
            ),
            |ui| {
                let Some(s) = &mut self.snapshot else {
                    if self.pending {
                        ui.spinner();
                    }
                    return;
                };
                let automatic = l.t("Automatic", "自动", "Автоматически");
                let current = s
                    .draft
                    .get("defaultProvider")
                    .and_then(Value::as_str)
                    .zip(s.draft.get("defaultModel").and_then(Value::as_str))
                    .map(|(p, m)| format!("{p}/{m}"))
                    .unwrap_or_else(|| automatic.into());
                ui.label(l.t("Default model", "默认模型", "Модель по умолчанию"));
                let model_combo = egui::ComboBox::from_id_salt("default-provider-and-model")
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .selected_text(&current)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(current == automatic, automatic)
                            .clicked()
                        {
                            s.draft.remove("defaultProvider");
                            s.draft.remove("defaultModel");
                            ui.close();
                        }
                        if let Some((provider, id)) =
                            model_choice(ui, catalog, &mut self.filter, &current, l)
                        {
                            s.draft.insert("defaultProvider".into(), json!(provider));
                            s.draft.insert("defaultModel".into(), json!(id));
                        }
                    });
                super::target(ui, &model_combo.response, "Models default model");
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(
                    ui,
                    &model_combo.response,
                    &format!("Models selected default {current}"),
                );
                ui.label(l.t(
                    "Default thinking level",
                    "默认推理级别",
                    "Уровень рассуждений по умолчанию",
                ));
                let current = s
                    .draft
                    .get("defaultThinkingLevel")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mut picked = current.to_owned();
                let thinking_combo = egui::ComboBox::from_id_salt("default-thinking")
                    .selected_text(if current.is_empty() {
                        automatic
                    } else {
                        current
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut picked, String::new(), automatic);
                        for level in LEVELS {
                            let response =
                                ui.selectable_value(&mut picked, level.to_owned(), level);
                            #[cfg(feature = "qa-input")]
                            crate::qa_input::target_widget(
                                ui,
                                &response,
                                &format!("Models default level {level}"),
                            );
                            #[cfg(not(feature = "qa-input"))]
                            let _ = response;
                        }
                    });
                super::target(ui, &thinking_combo.response, "Models default thinking");
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(
                    ui,
                    &thinking_combo.response,
                    &format!("Models selected thinking {current}"),
                );
                if picked != current {
                    if picked.is_empty() {
                        s.draft.remove("defaultThinkingLevel");
                    } else {
                        s.draft.insert("defaultThinkingLevel".into(), picked.into());
                    }
                }
                ui.label(l.t(
                    "Model cycling patterns",
                    "模型轮换范围",
                    "Маски переключения моделей",
                ));
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut self.scope)
                            .desired_rows(2)
                            .hint_text("provider/model, provider/*"),
                    )
                    .changed()
                {
                    let values = self
                        .scope
                        .split([',', '\n'])
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .collect::<Vec<_>>();
                    if values.is_empty() {
                        s.draft.remove("enabledModels");
                    } else {
                        s.draft.insert("enabledModels".into(), json!(values));
                    }
                }
                ui.label(l.t(
                    "Per-model thinking levels",
                    "各模型的推理级别",
                    "Уровни рассуждений моделей",
                ));
                let mut remove = None;
                if let Some(map) = s
                    .draft
                    .get_mut("modelThinkingLevels")
                    .and_then(Value::as_object_mut)
                {
                    for (key, level) in map.iter_mut() {
                        ui.push_id(key, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.monospace(key);
                                egui::ComboBox::from_id_salt("level")
                                    .selected_text(level.as_str().unwrap_or(""))
                                    .show_ui(ui, |ui| {
                                        for name in LEVELS {
                                            ui.selectable_value(level, json!(name), name);
                                        }
                                    });
                                if ui.small_button("×").clicked() {
                                    remove = Some(key.clone());
                                }
                            })
                        });
                    }
                    if let Some(key) = remove {
                        map.remove(&key);
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("bound-model")
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .selected_text(if self.binding.is_empty() {
                            l.t("Choose model", "选择模型", "Выбор модели")
                        } else {
                            &self.binding
                        })
                        .show_ui(ui, |ui| {
                            if let Some((p, id)) =
                                model_choice(ui, catalog, &mut self.filter, &self.binding, l)
                            {
                                self.binding = format!("{p}/{id}");
                            }
                        });
                    if self.level.is_empty() {
                        self.level = "medium".into();
                    }
                    egui::ComboBox::from_id_salt("binding-level")
                        .selected_text(&self.level)
                        .show_ui(ui, |ui| {
                            for level in LEVELS {
                                ui.selectable_value(&mut self.level, level.into(), level);
                            }
                        });
                    if ui
                        .add_enabled(
                            !self.binding.is_empty(),
                            egui::Button::new(l.t("Set level", "设置级别", "Задать уровень")),
                        )
                        .clicked()
                    {
                        let map = s
                            .draft
                            .entry("modelThinkingLevels")
                            .or_insert_with(|| json!({}));
                        if let Some(map) = map.as_object_mut() {
                            map.insert(std::mem::take(&mut self.binding), json!(self.level));
                        }
                    }
                });
            },
        );
        super::target(ui, &panel.header_response, "Models Defaults");
    }
}

fn scope_text(map: &Map<String, Value>) -> String {
    map.get("enabledModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn model_choice(
    ui: &mut Ui,
    catalog: &[Provider],
    filter: &mut String,
    current: &str,
    l: Lang,
) -> Option<(String, String)> {
    let filter_input = ui.add(egui::TextEdit::singleline(filter).hint_text(l.t(
        "Filter models",
        "筛选模型",
        "Фильтр моделей",
    )));
    super::target(ui, &filter_input, "Models default filter");
    let needle = filter.to_lowercase();
    let mut picked = None;
    let mut matches = Vec::new();
    for provider in catalog {
        for model in provider.models.iter().filter(|m| m.available) {
            if needle.is_empty()
                || format!("{}/{}", provider.id, model.id)
                    .to_lowercase()
                    .contains(&needle)
            {
                matches.push((&provider.id, &model.id));
            }
        }
    }
    egui::ScrollArea::vertical().max_height(190.).show_rows(
        ui,
        ui.spacing().interact_size.y,
        matches.len(),
        |ui, range| {
            for &(provider, id) in &matches[range] {
                let label = format!("{provider}/{id}");
                let response = ui.selectable_label(label == current, &label);
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(
                    ui,
                    &response,
                    &format!("Models default choice {label}"),
                );
                if response.clicked() {
                    picked = Some((provider.clone(), id.clone()));
                    ui.close();
                }
            }
        },
    );
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saving_model_defaults_preserves_other_settings_and_unrelated_per_model_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"theme":"night","modelThinkingLevels":{"a/x":"low"}}"#,
        )
        .unwrap();
        let mut one = Snapshot::load(&path).unwrap();
        let mut other = one.clone();
        one.draft.insert("defaultProvider".into(), json!("a"));
        one.draft.insert("defaultModel".into(), json!("x"));
        one.draft["modelThinkingLevels"]["a/x"] = json!("high");
        other.draft["modelThinkingLevels"]["b/y"] = json!("max");
        other.save(&path).unwrap();
        one.save(&path).unwrap();
        let result = storage::read_object(&path).unwrap();
        assert_eq!(result["theme"], "night");
        assert_eq!(result["defaultModel"], "x");
        assert_eq!(
            result["modelThinkingLevels"],
            json!({"a/x":"high","b/y":"max"})
        );
        let mut latest = Snapshot::load(&path).unwrap();
        let mut concurrent = latest.clone();
        concurrent
            .draft
            .insert("defaultProvider".into(), json!("b"));
        concurrent.save(&path).unwrap();
        latest.draft.insert("defaultModel".into(), json!("z"));
        assert!(latest.save(&path).is_err());
    }
}
