//! Per-model compaction token overrides. Apply row edits to the latest disk
//! snapshot so an unrelated CLI update survives a delayed save.
use super::{Settings, count, limits};
use crate::{app::Lang, latest::Latest, model_settings, storage::Paths};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Ui};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

const FIELDS: [&str; 2] = ["reserveTokens", "keepRecentTokens"];
type Counts = [Option<u64>; 2];

fn records(doc: &Settings) -> BTreeMap<String, Counts> {
    doc.get("compaction")
        .and_then(|v| v.get("modelOverrides"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(key, value)| {
            (
                key.clone(),
                FIELDS.map(|field| value[field].as_f64().and_then(count::count)),
            )
        })
        .collect()
}

#[derive(Clone)]
struct Row {
    key: String,
    values: Counts,
    original: Option<(String, Counts)>,
}

impl Row {
    fn changed(&self) -> bool {
        self.original
            .as_ref()
            .is_none_or(|(key, values)| key != &self.key || values != &self.values)
    }
}

#[derive(Clone, Default)]
pub(super) struct Overrides {
    rows: Option<Vec<Row>>,
    deleted: BTreeMap<String, Counts>,
}

impl Overrides {
    pub(super) fn dirty(&self) -> bool {
        !self.deleted.is_empty() || self.rows.iter().flatten().any(Row::changed)
    }

    fn rows(&mut self, doc: &Settings) -> &mut Vec<Row> {
        self.rows.get_or_insert_with(|| {
            records(doc)
                .into_iter()
                .map(|(key, values)| Row {
                    original: Some((key.clone(), values)),
                    key,
                    values,
                })
                .collect()
        })
    }

    pub(super) fn apply(&self, doc: &mut Settings) -> Result<()> {
        if !self.dirty() {
            return Ok(());
        }
        let mut latest = records(doc);
        for (key, original) in &self.deleted {
            ensure!(
                latest.get(key).is_none_or(|v| v == original),
                "Compaction override changed before removal: {key}"
            );
            latest.remove(key);
        }
        let mut writes = Vec::new();
        for row in self.rows.iter().flatten().filter(|r| r.changed()) {
            let mut merged = row.values;
            if let Some((old, original)) = &row.original {
                let current = latest
                    .remove(old)
                    .with_context(|| format!("Compaction override removed while editing: {old}"))?;
                for (i, field) in FIELDS.iter().enumerate() {
                    if row.values[i] == original[i] {
                        merged[i] = current[i];
                    } else {
                        ensure!(
                            current[i] == original[i] || current[i] == row.values[i],
                            "Compaction override changed while editing {old} {field}"
                        );
                    }
                }
            }
            writes.push((row.key.as_str(), merged));
        }
        for (key, values) in writes {
            ensure!(
                !latest.contains_key(key),
                "Compaction override already exists: {key}"
            );
            latest.insert(key.into(), values);
        }
        let mut normalized = Settings::new();
        for (key, values) in latest {
            if !key.contains('/') {
                continue;
            }
            let entry: Settings = FIELDS
                .into_iter()
                .zip(values)
                .filter_map(|(field, value)| Some((field.to_owned(), value?.into())))
                .collect();
            if !entry.is_empty() {
                normalized.insert(key.trim().into(), Value::Object(entry));
            }
        }
        let compaction = doc
            .entry("compaction")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("Invalid compaction in Pi settings")?;
        if normalized.is_empty() {
            compaction.remove("modelOverrides");
        } else {
            compaction.insert("modelOverrides".into(), Value::Object(normalized));
        }
        Ok(())
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        doc: &Settings,
        candidates: &[(String, String)],
    ) {
        ui.label(limits::label(lang, "compactionOverrides"))
            .on_hover_text(limits::label(lang, "compactionOverridesDesc"));
        let rows = self.rows(doc);
        let mut rename = None;
        let mut remove = None;
        if !rows.is_empty() {
            egui::Grid::new("pi-compaction-overrides").show(ui, |ui| {
                ui.small(limits::label(lang, "overrideModel"));
                ui.small("reserve");
                ui.small("keepRecent");
                ui.end_row();
                for (index, row) in rows.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let id = ui.make_persistent_id(("pi-override-name", &row.key));
                        let mut name = ui
                            .data(|d| d.get_temp::<String>(id))
                            .unwrap_or_else(|| row.key.clone());
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut name)
                                .id(id)
                                .desired_width(155.0),
                        );
                        model_settings::target(
                            ui,
                            &field,
                            &format!("Pi override model {}", row.key),
                        );
                        if field.lost_focus() {
                            ui.data_mut(|d| d.remove::<String>(id));
                            if name.trim() != row.key {
                                rename = Some((index, name.trim().to_owned()));
                            }
                        } else if field.has_focus() {
                            ui.data_mut(|d| d.insert_temp(id, name));
                        }
                        let menu = ui.menu_button("▾", |ui| {
                            let mut filter = ui
                                .data(|d| d.get_temp::<String>(id.with("filter")))
                                .unwrap_or_default();
                            ui.add(
                                egui::TextEdit::singleline(&mut filter)
                                    .hint_text(limits::label(lang, "overrideModel")),
                            );
                            let query = filter.to_lowercase();
                            ui.data_mut(|d| d.insert_temp(id.with("filter"), filter));
                            egui::ScrollArea::vertical()
                                .max_height(200.)
                                .show(ui, |ui| {
                                    for (provider, model) in candidates {
                                        let candidate = format!("{provider}/{model}");
                                        if !query.is_empty()
                                            && !candidate.to_lowercase().contains(&query)
                                        {
                                            continue;
                                        }
                                        let option =
                                            ui.selectable_label(candidate == row.key, &candidate);
                                        model_settings::target(
                                            ui,
                                            &option,
                                            &format!("Pi override choose {candidate}"),
                                        );
                                        if option.clicked() {
                                            rename = Some((index, candidate));
                                            ui.data_mut(|d| d.remove::<String>(id.with("filter")));
                                            ui.close();
                                        }
                                    }
                                });
                        });
                        model_settings::target(
                            ui,
                            &menu.response,
                            &format!("Pi override suggestions {}", row.key),
                        );
                    });
                    for (i, field) in FIELDS.iter().enumerate() {
                        let id = ui.make_persistent_id(("pi-override-value", &row.key, field));
                        let hint = if i == 0 { "16384" } else { "20000" };
                        if let Some(value) = count::field(
                            ui,
                            id,
                            row.values[i],
                            hint,
                            &format!("Pi override {field} {}", row.key),
                        ) {
                            row.values[i] = value;
                        }
                    }
                    let button =
                        ui.small_button("×")
                            .on_hover_text(lang.t("Delete", "删除", "Удалить"));
                    model_settings::target(ui, &button, &format!("Remove Pi override {}", row.key));
                    if button.clicked() {
                        remove = Some(index);
                    }
                    ui.end_row();
                }
            });
        }
        if let Some((index, key)) = rename
            && !key.is_empty()
            && !rows.iter().any(|r| r.key == key)
        {
            rows[index].key = key;
        }
        let add = ui.small_button(limits::label(lang, "overrideAdd"));
        model_settings::target(ui, &add, "Add Pi compaction override");
        if add.clicked() {
            let key = candidates
                .iter()
                .map(|(p, id)| format!("{p}/{id}"))
                .find(|k| !rows.iter().any(|r| r.key == *k))
                .unwrap_or_else(|| {
                    let mut n = rows.len() + 1;
                    loop {
                        let key = format!("provider/model-{n}");
                        if !rows.iter().any(|r| r.key == key) {
                            break key;
                        }
                        n += 1;
                    }
                });
            rows.push(Row {
                key,
                values: [None; 2],
                original: None,
            });
        }
        if let Some(index) = remove
            && let Some((key, values)) = rows.remove(index).original
        {
            self.deleted.insert(key, values);
        }
        ui.add_space(6.);
    }
}

#[derive(Default)]
pub(super) struct Candidates {
    agent: Option<PathBuf>,
    task: Option<Latest<Paths, Vec<(String, String)>>>,
    values: Vec<(String, String)>,
}

impl Candidates {
    pub(super) fn available<'a>(
        &'a mut self,
        ctx: &egui::Context,
        paths: &Paths,
        live: &'a [(String, String)],
    ) -> &'a [(String, String)] {
        if !live.is_empty() {
            return live;
        }
        if self.agent.as_ref() != Some(&paths.agent) {
            self.agent = Some(paths.agent.clone());
            self.values.clear();
            let task = Latest::start(ctx, |paths: Paths, cancelled| {
                let reply: Value = model_settings::request(
                    &paths,
                    &json!({"operation":"list","scope":"available"}),
                    cancelled,
                )?;
                Ok(reply["models"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|model| {
                        Some((
                            model["provider"].as_str()?.to_owned(),
                            model["id"].as_str()?.to_owned(),
                        ))
                    })
                    .collect())
            });
            if task.submit(paths.clone()).is_ok() {
                self.task = Some(task);
            }
        }
        if let Some(result) = self.task.as_ref().and_then(Latest::take) {
            self.values = result.unwrap_or_default();
            self.task = None;
        }
        &self.values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(value: Value) -> Settings {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn edits_rename_latest_counts_and_preserve_independent_writes() {
        let mut latest = document(
            json!({"compaction":{"modelOverrides":{"mock/a":{"reserveTokens":1,"keepRecentTokens":2}},"other":true},"otherRoot":7}),
        );
        let mut edit = Overrides::default();
        let row = &mut edit.rows(&latest)[0];
        row.key = "mock/c".into();
        row.values[0] = Some(0);
        latest["compaction"]["modelOverrides"]["mock/a"]["keepRecentTokens"] = 9.into();
        latest["compaction"]["modelOverrides"]["mock/b"] = json!({"reserveTokens":4});
        edit.apply(&mut latest).unwrap();
        assert_eq!(
            Value::Object(latest),
            json!({"compaction":{"modelOverrides":{"mock/c":{"reserveTokens":0,"keepRecentTokens":9},"mock/b":{"reserveTokens":4}},"other":true},"otherRoot":7})
        );
    }

    #[test]
    fn refuses_field_collisions_deletions_and_new_destination_keys_without_modifying_disk() {
        let original =
            document(json!({"compaction":{"modelOverrides":{"mock/a":{"reserveTokens":1}}}}));
        let mut draft = Overrides::default();
        draft.rows(&original)[0].values[0] = Some(3);
        for raw in [json!({"mock/a":{"reserveTokens":4}}), json!({})] {
            let mut latest = document(json!({"compaction":{"modelOverrides":raw}}));
            let before = latest.clone();
            assert!(draft.apply(&mut latest).is_err());
            assert_eq!(latest, before);
        }
        let mut rename = Overrides::default();
        rename.rows(&original)[0].key = "mock/b".into();
        let mut occupied = original.clone();
        occupied["compaction"]["modelOverrides"]["mock/b"] = json!({"keepRecentTokens":0});
        let before = occupied.clone();
        assert!(rename.apply(&mut occupied).is_err());
        assert_eq!(occupied, before);
        let mut delete = Overrides::default();
        delete.deleted.insert("mock/a".into(), [Some(1), None]);
        occupied["compaction"]["modelOverrides"]["mock/a"]["keepRecentTokens"] = 5.into();
        let before = occupied.clone();
        assert!(delete.apply(&mut occupied).is_err());
        assert_eq!(occupied, before);
    }

    #[test]
    fn normalization_drops_malformed_and_empty_rows_and_removes_the_last_override() {
        let mut settings = document(
            json!({"compaction":{"modelOverrides":{"missing-slash":{"reserveTokens":2},"mock/invalid":{"reserveTokens":-1,"keepRecentTokens":1.5},"mock/ok":{"reserveTokens":0,"keepRecentTokens":42}},"enabled":true}}),
        );
        let mut draft = Overrides::default();
        draft
            .rows(&settings)
            .iter_mut()
            .find(|r| r.key == "mock/ok")
            .unwrap()
            .values = [None, None];
        draft.apply(&mut settings).unwrap();
        assert_eq!(settings["compaction"], json!({"enabled":true}));
    }
}
