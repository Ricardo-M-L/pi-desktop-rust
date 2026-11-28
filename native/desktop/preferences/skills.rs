//! Desktop presentation is keyed by the worker's native identity, even for WSL paths.
use super::right_panels;
use crate::{app::Lang, model_settings::target, storage, wsl};
use anyhow::{Context, Result};
use eframe::egui::{self, Ui};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const ICONS: [(&str, &str); 6] = [
    ("list", "Wrench"),
    ("book-open", "BookOpen"),
    ("sparkles", "Sparkles"),
    ("terminal", "Terminal"),
    ("wrench", "Wrench"),
    ("boxes", "Boxes"),
];

#[derive(Default)]
struct Change {
    alias: Option<String>,
    icon: Option<String>,
}

#[derive(Default)]
pub(super) struct State {
    expanded: Option<String>,
    query: String,
    changes: BTreeMap<String, Change>,
}

#[derive(Default)]
pub(super) struct Actions {
    pub edit: Option<PathBuf>,
    pub insert: Option<String>,
    pub save: bool,
}

fn identity(distro: Option<&str>, path: &str, source: &str) -> Option<String> {
    let source = if source.is_empty() { "unknown" } else { source };
    let (runtime, path) = match distro {
        Some(d) => (format!("wsl:{d}"), wsl::path::guest(d, path).ok()?),
        None => ("host".to_owned(), path.to_owned()),
    };
    Some(format!(
        "{runtime}|{}|{source}",
        path.replace('\\', "/").trim_end_matches('/')
    ))
}

fn metadata<'a>(config: &'a Map<String, Value>, key: &str) -> &'a Value {
    config
        .get("skillPresentation")
        .and_then(|map| map.get(key))
        .unwrap_or(&Value::Null)
}

fn icon_label(key: &str, l: Lang) -> &'static str {
    match key {
        "list" => l.t("List", "列表", "Список"),
        "book-open" => l.t("Guide", "指南", "Книга"),
        "sparkles" => l.t("Creative", "创意", "Творчество"),
        "terminal" => l.t("Terminal", "终端", "Терминал"),
        "boxes" => l.t("Components", "组件", "Компоненты"),
        _ => l.t("Tool", "工具", "Инструмент"),
    }
}

impl State {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        skills: &Value,
        config: &Map<String, Value>,
        panels: &mut right_panels::State,
        l: Lang,
    ) -> Actions {
        let mut action = Actions::default();
        let search = ui.add(egui::TextEdit::singleline(&mut self.query).hint_text(l.t(
            "Search name, description, command, or path",
            "搜索名称、描述、命令或路径",
            "Поиск по имени, описанию, команде или пути",
        )));
        target(ui, &search, "Search skills");
        let query = self.query.trim().to_lowercase();
        let runtime = match wsl::Runtime::configured(config) {
            Ok(runtime) => runtime,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                return action;
            }
        };
        let distro = runtime.as_ref().and_then(|r| r.distro.as_deref());
        let theme = config.get("iconTheme").and_then(Value::as_str);
        let mut rows = Vec::new();
        for skill in skills.as_array().into_iter().flatten() {
            let (Some(name), Some(file)) = (skill["name"].as_str(), skill["filePath"].as_str())
            else {
                continue;
            };
            let source = skill["sourceInfo"]["source"].as_str().unwrap_or("unknown");
            let Some(key) = identity(distro, file, source) else {
                continue;
            };
            let meta = metadata(config, &key);
            let saved = meta["alias"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(name);
            let alias = self
                .changes
                .get(&key)
                .and_then(|m| m.alias.as_deref())
                .unwrap_or(saved);
            let description = skill["description"].as_str().unwrap_or_default();
            let command = format!("/skill:{name}");
            if !query.is_empty()
                && ![alias, name, description, file, source, &command]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
            {
                continue;
            }
            rows.push((saved, key, skill, name, file, command));
        }
        rows.sort_by_cached_key(|(saved, ..)| saved.to_lowercase());
        if rows.is_empty() {
            ui.weak(l.t(
                "No matching Skills",
                "没有匹配的技能",
                "Нет подходящих навыков",
            ));
        }
        for (_, key, skill, name, file, command) in rows {
            let meta = metadata(config, &key);
            let previous = self.changes.get(&key);
            let alias = previous
                .and_then(|p| p.alias.as_deref())
                .or_else(|| meta["alias"].as_str())
                .unwrap_or_default();
            let display = if alias.trim().is_empty() { name } else { alias };
            let icon = previous
                .and_then(|p| p.icon.as_deref())
                .or_else(|| meta["icon"].as_str())
                .unwrap_or("wrench");
            let glyph = ICONS
                .iter()
                .find(|(k, _)| *k == icon)
                .map_or("Wrench", |(_, g)| g);
            let info = &skill["sourceInfo"];
            let editable = info["origin"] == "top-level"
                && matches!(info["scope"].as_str(), Some("user" | "project"));
            let expanded = self.expanded.as_deref() == Some(&key);
            let mut alias_update = None;
            let mut icon_update = None;
            ui.push_id(&key, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let image = panels.navigation_icon(ui.ctx(), theme, glyph, 16.);
                    let detail = ui.add(
                        egui::Button::image_and_text(image, display)
                            .image_tint_follows_text_color(true)
                            .selected(expanded),
                    );
                    target(ui, &detail, &format!("Skill details {name} ({display})"));
                    if detail.clicked() {
                        self.expanded = (!expanded).then(|| key.clone());
                    }
                    let insert = ui.small_button(&command);
                    target(ui, &insert, &format!("Insert skill {command}"));
                    if insert.clicked() {
                        action.insert = Some(format!("{command} "));
                    }
                    if editable {
                        let edit = ui.small_button(l.t("Edit", "编辑", "Изменить"));
                        target(ui, &edit, &format!("Edit resource {command}"));
                        if edit.clicked() {
                            action.edit = Some(file.into())
                        }
                    }
                });
                if let Some(description) = skill["description"].as_str().filter(|s| !s.is_empty()) {
                    ui.weak(description);
                }
                if expanded {
                    ui.monospace(file);
                    if let Some(source) = info["source"].as_str() {
                        ui.small(source);
                    }
                    ui.label(l.t("Desktop display name", "桌面显示名称", "Отображаемое имя"));
                    let mut input = alias.to_owned();
                    let edit = ui.add(egui::TextEdit::singleline(&mut input).hint_text(name));
                    target(ui, &edit, &format!("Skill display name {name}"));
                    if edit.changed() {
                        alias_update = Some(input);
                    }
                    ui.label(l.t("Desktop icon", "桌面图标", "Значок"));
                    ui.horizontal_wrapped(|ui| {
                        for (choice, glyph) in ICONS {
                            let image = panels.navigation_icon(ui.ctx(), theme, glyph, 16.);
                            let button = ui
                                .add(
                                    egui::Button::image(image)
                                        .image_tint_follows_text_color(true)
                                        .selected(icon == choice),
                                )
                                .on_hover_text(icon_label(choice, l));
                            target(ui, &button, &format!("Skill icon {name} {choice}"));
                            if button.clicked() {
                                icon_update = Some(choice.to_owned());
                            }
                        }
                    });
                }
                ui.separator();
            });
            if alias_update.is_some() || icon_update.is_some() {
                let change = self.changes.entry(key.clone()).or_default();
                if let Some(alias) = alias_update {
                    change.alias =
                        (alias != meta["alias"].as_str().unwrap_or_default()).then_some(alias);
                }
                if let Some(icon) = icon_update {
                    change.icon = (Some(icon.as_str()) != meta["icon"].as_str()).then_some(icon);
                }
                if change.icon.is_none() && change.alias.is_none() {
                    self.changes.remove(&key);
                }
            }
        }
        if !self.changes.is_empty() {
            ui.horizontal(|ui| {
                let save = ui.button(l.t("Save changes", "保存更改", "Сохранить изменения"));
                target(ui, &save, "Save skill presentation");
                action.save = save.clicked();
                let discard = ui.button(l.t("Discard", "放弃更改", "Отменить изменения"));
                target(ui, &discard, "Discard skill presentation");
                if discard.clicked() {
                    self.changes.clear();
                }
            });
        }
        action
    }

    pub(super) fn save(&mut self, path: &Path) -> Result<Map<String, Value>> {
        let config = storage::try_edit_object(path, |object| {
            let all = object
                .entry("skillPresentation")
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .context("Invalid skill presentation settings")?;
            for (key, change) in &self.changes {
                let row = all
                    .entry(key)
                    .or_insert_with(|| Value::Object(Map::new()))
                    .as_object_mut()
                    .context("Invalid skill presentation entry")?;
                for (field, update) in [("alias", &change.alias), ("icon", &change.icon)] {
                    if let Some(value) = update {
                        if value.trim().is_empty() {
                            row.remove(field);
                        } else {
                            row.insert(field.into(), value.clone().into());
                        }
                    }
                }
                if row.is_empty() {
                    all.remove(key);
                }
            }
            Ok(())
        })?;
        self.changes.clear();
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn uses_electron_keys_across_host_and_guest_filesystems() {
        assert_eq!(
            identity(None, r"C:\Pi\Read\SKILL.md", "").unwrap(),
            "host|C:/Pi/Read/SKILL.md|unknown"
        );
        assert_eq!(
            identity(
                Some("Ubuntu"),
                r"\\wsl.localhost\Ubuntu\home\pi\skills\Doc\SKILL.md",
                "auto"
            )
            .unwrap(),
            "wsl:Ubuntu|/home/pi/skills/Doc/SKILL.md|auto"
        );
        assert!(identity(Some("Ubuntu"), r"\\wsl$\Debian\home\pi\SKILL.md", "auto").is_none());
    }

    #[test]
    fn commits_only_edited_fields_and_can_remove_last_override() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut state = State::default();
        state.changes.insert(
            "one".into(),
            Change {
                alias: Some("Docs".into()),
                icon: None,
            },
        );
        std::fs::write(&path, json!({"other":42,"skillPresentation":{"one":{"icon":"terminal"},"two":{"alias":"Other"}}}).to_string()).unwrap();
        let saved = state.save(&path).unwrap();
        assert_eq!(saved["other"], 42);
        assert_eq!(
            saved["skillPresentation"],
            json!({"one":{"icon":"terminal","alias":"Docs"},"two":{"alias":"Other"}})
        );
        state.changes.insert(
            "two".into(),
            Change {
                alias: Some(String::new()),
                icon: None,
            },
        );
        assert!(
            state.save(&path).unwrap()["skillPresentation"]
                .get("two")
                .is_none()
        );

        state.changes.insert(
            "one".into(),
            Change {
                alias: None,
                icon: Some("boxes".into()),
            },
        );
        std::fs::write(&path, b"broken").unwrap();
        assert!(state.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"broken");
        assert_eq!(state.changes.len(), 1);
    }
}
