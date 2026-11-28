//! Desktop presentation is keyed by the worker's native identity, even for WSL paths.
mod legacy;

use super::{
    prompt_inventory, resource_editor, right_panels,
    skill_transfer::{Scope, Transfer},
};
use crate::{app::Lang, model_settings::target, storage, wsl};
use anyhow::{Context, Result};
use eframe::egui::{self, Ui};
use serde_json::{Map, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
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

#[derive(Clone, Copy, PartialEq, Default)]
enum Filter {
    #[default]
    All,
    Enabled,
    Disabled,
    Global,
    Project,
    Readonly,
}
impl Filter {
    fn title(self, l: Lang) -> &'static str {
        match self {
            Self::All => l.t("All", "全部", "Все"),
            Self::Enabled => l.t("Enabled", "已启用", "Включённые"),
            Self::Disabled => l.t("Disabled", "已禁用", "Отключённые"),
            Self::Global => l.t("Global", "全局", "Глобальные"),
            Self::Project => l.t("This project", "当前项目", "Этот проект"),
            Self::Readonly => l.t("Read-only", "只读", "Только чтение"),
        }
    }
    fn matches(self, enabled: bool, scope: &Value, editable: bool) -> bool {
        match self {
            Self::All => true,
            Self::Enabled => enabled,
            Self::Disabled => !enabled,
            Self::Global => scope == "user",
            Self::Project => scope == "project",
            Self::Readonly => !editable,
        }
    }
}

pub(super) enum Operation {
    MigrateLegacy,
    Save,
    Description(PathBuf, String),
    Copy(Transfer),
}
#[derive(Clone, Default)]
struct Change {
    alias: Option<String>,
    icon: Option<String>,
}

#[derive(Default)]
pub(super) struct State {
    migration_attempted: bool,
    expanded: Option<String>,
    description: String,
    query: String,
    filter: Filter,
    // Only read the global overrides for losers: their enabled flag is independent of
    // whether another skill with the same name is currently effective.
    shadowed_disabled: Option<BTreeSet<String>>,
    read_flags: Option<crate::latest::Latest<PathBuf, BTreeSet<String>>>,
    changes: BTreeMap<String, Change>,
    overrides: BTreeMap<String, bool>,
}

#[derive(Default)]
pub(super) struct Actions {
    pub edit: Option<PathBuf>,
    pub insert: Option<String>,
    pub operation: Option<Operation>,
}

struct SkillRow<'a> {
    bucket: &'static str,
    title: &'a str,
    key: String,
    skill: &'a Value,
    name: &'a str,
    file: &'a str,
    native: Cow<'a, str>,
    command: String,
    confirmed: bool,
}

fn identity<'a>(
    distro: Option<&str>,
    file: &'a str,
    source: &str,
) -> Option<(String, Cow<'a, str>)> {
    let source = if source.is_empty() { "unknown" } else { source };
    let path = match distro {
        Some(d) => Cow::Owned(wsl::path::guest(d, file).ok()?),
        None => Cow::Borrowed(file),
    };
    let path = if path.contains('\\') {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        path
    };
    let path = match path {
        Cow::Borrowed(s) => Cow::Borrowed(s.trim_end_matches('/')),
        Cow::Owned(mut s) => {
            s.truncate(s.trim_end_matches('/').len());
            Cow::Owned(s)
        }
    };
    let key = match distro {
        Some(d) => format!("wsl:{d}|{path}|{source}"),
        None => format!("host|{path}|{source}"),
    };
    Some((key, path))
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
        agent: &Path,
        has_project: bool,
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
        if skills["shadowed"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
            && self.shadowed_disabled.is_none()
        {
            let read = self.read_flags.get_or_insert_with(|| {
                let task = crate::latest::Latest::start(ui.ctx(), |file: PathBuf, _| {
                    let data = storage::read_object(&file)?;
                    Ok(data
                        .get("desktopSkillOverrides")
                        .and_then(Value::as_object)
                        .into_iter()
                        .flatten()
                        .filter(|(_, value)| value.as_bool() == Some(false))
                        .filter_map(|(key, _)| key.strip_prefix("path:"))
                        .map(|path| path.replace('\\', "/").trim_end_matches('/').to_owned())
                        .collect::<BTreeSet<_>>())
                });
                let _ = task.submit(agent.join("settings.json"));
                task
            });
            if let Some(reply) = read.take() {
                self.read_flags = None;
                match reply {
                    Ok(disabled) => self.shadowed_disabled = Some(disabled),
                    Err(error) => {
                        self.shadowed_disabled = Some(BTreeSet::new());
                        ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                    }
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            for filter in [
                Filter::All,
                Filter::Enabled,
                Filter::Disabled,
                Filter::Global,
                Filter::Project,
                Filter::Readonly,
            ] {
                let response = ui.selectable_label(self.filter == filter, filter.title(l));
                target(
                    ui,
                    &response,
                    &format!("Skill filter {}", filter.title(Lang::En)),
                );
                if response.clicked() {
                    self.filter = filter;
                }
            }
        });
        let mut rows = Vec::new();
        let mut enabled_count = 0usize;
        let mut total = 0usize;
        let complete = skills["complete"].as_bool().unwrap_or(false);
        for (bucket, skill) in ["skills", "disabled", "shadowed"]
            .into_iter()
            .flat_map(|bucket| {
                skills[bucket]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(move |skill| (bucket, skill))
            })
        {
            let (Some(name), Some(file)) = (skill["name"].as_str(), skill["filePath"].as_str())
            else {
                continue;
            };
            let source = skill["sourceInfo"]["source"].as_str().unwrap_or("unknown");
            let Some((key, native)) = identity(distro, file, source) else {
                continue;
            };
            let info = &skill["sourceInfo"];
            let editable = info["origin"] == "top-level"
                && matches!(info["scope"].as_str(), Some("user" | "project"));
            let confirmed = bucket == "skills"
                || (bucket == "shadowed"
                    && !self
                        .shadowed_disabled
                        .as_ref()
                        .is_some_and(|paths| paths.contains(native.as_ref())));
            let enabled = self
                .overrides
                .get(native.as_ref())
                .copied()
                .unwrap_or(confirmed);
            total += 1;
            enabled_count += usize::from(enabled);
            if !self.filter.matches(enabled, &info["scope"], editable) {
                continue;
            }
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
                && ![alias, saved, name, description, file, source, &command]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
            {
                continue;
            }
            rows.push(SkillRow {
                bucket,
                title: saved,
                key,
                skill,
                name,
                file,
                native,
                command,
                confirmed,
            });
        }
        rows.sort_by(|a, b| {
            b.confirmed
                .cmp(&a.confirmed)
                .then_with(|| (b.bucket == "skills").cmp(&(a.bucket == "skills")))
                .then_with(|| crate::ui::collation::COLLATOR.compare(a.title, b.title))
        });
        #[cfg(feature = "qa-input")]
        if ui
            .ctx()
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-skills-status")))
            .unwrap_or(false)
        {
            println!(
                "PI_SKILLS_STATUS {}",
                serde_json::json!({
                    "query":self.query, "filter":self.filter.title(Lang::En),
                    "visible":rows.len(), "enabled":enabled_count, "total":total,
                    "expanded":self.expanded, "first":rows.first().map(|r| r.file),
                    "last":rows.last().map(|r| r.file),
                })
            );
        }
        ui.small(format!(
            "{enabled_count} / {total} {}",
            l.t("enabled", "已启用", "включено")
        ));
        if rows.is_empty() {
            let empty = ui.weak(l.t(
                "No matching Skills",
                "没有匹配的技能",
                "Нет подходящих навыков",
            ));
            target(ui, &empty, "No matching Skills");
        }
        for SkillRow {
            bucket,
            key,
            skill,
            name,
            file,
            native,
            command,
            confirmed,
            ..
        } in rows
        {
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
                        self.description =
                            skill["description"].as_str().unwrap_or_default().to_owned();
                    }
                    let effective = bucket == "skills";
                    let insert = ui.add_enabled(effective, egui::Button::new(&command).small());
                    target(ui, &insert, &format!("Insert skill {command}"));
                    if insert.clicked() {
                        action.insert = Some(format!("{command} "));
                    }
                    if complete && bucket != "shadowed" {
                        let native = native.as_ref();
                        let mut enabled = self.overrides.get(native).copied().unwrap_or(confirmed);
                        let toggle = ui.checkbox(&mut enabled, l.t("Enabled", "启用", "Включено"));
                        target(ui, &toggle, &format!("Skill enabled {name}"));
                        if toggle.changed() {
                            if enabled == confirmed {
                                self.overrides.remove(native);
                            } else {
                                self.overrides.insert(native.to_owned(), enabled);
                            }
                        }
                    }
                    if bucket == "shadowed" {
                        ui.weak(l.t(
                            "Shadowed by another skill",
                            "已被同名技能覆盖",
                            "Переопределён другим навыком",
                        ));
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
                    if complete {
                        ui.horizontal_wrapped(|ui| {
                            for scope in [Scope::Global, Scope::Project] {
                                if info["scope"] == scope.key()
                                    || (scope == Scope::Project && !has_project)
                                {
                                    continue;
                                }
                                let title = match scope {
                                    Scope::Global => l.t(
                                        "Copy to global",
                                        "复制到全局",
                                        "Копировать в глобальные",
                                    ),
                                    Scope::Project => l.t(
                                        "Copy to this project",
                                        "复制到当前项目",
                                        "Копировать в этот проект",
                                    ),
                                };
                                let copy = ui.button(title);
                                target(ui, &copy, &format!("Copy skill {name} to {}", scope.key()));
                                if copy.clicked() {
                                    action.operation = Some(Operation::Copy(Transfer {
                                        file: file.into(),
                                        source: info["source"].as_str().unwrap_or("unknown").into(),
                                        destination: scope,
                                    }));
                                }
                            }
                        });
                    }
                    if editable {
                        ui.label(l.t("Skill description", "技能描述", "Описание навыка"));
                        let field = ui.add(
                            egui::TextEdit::multiline(&mut self.description)
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                        target(ui, &field, &format!("Skill description {name}"));
                        let dirty = self.description.trim()
                            != skill["description"].as_str().unwrap_or_default().trim();
                        let save = ui.add_enabled(
                            dirty,
                            egui::Button::new(l.t(
                                "Save description",
                                "保存描述",
                                "Сохранить описание",
                            )),
                        );
                        target(ui, &save, &format!("Save skill description {name}"));
                        if save.clicked() {
                            action.operation = Some(Operation::Description(
                                file.into(),
                                self.description.clone(),
                            ));
                        }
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
        if !self.changes.is_empty() || !self.overrides.is_empty() {
            ui.horizontal(|ui| {
                let save = ui.button(l.t("Save changes", "保存更改", "Сохранить изменения"));
                target(ui, &save, "Save skill presentation");
                if save.clicked() {
                    action.operation = Some(Operation::Save);
                }
                let discard = ui.button(l.t("Discard", "放弃更改", "Отменить изменения"));
                target(ui, &discard, "Discard skill presentation");
                if discard.clicked() {
                    self.changes.clear();
                    self.overrides.clear();
                }
            });
        }
        action
    }

    pub(super) fn save(&mut self, path: &Path) -> Result<Map<String, Value>> {
        if self.changes.is_empty() {
            return storage::read_object(path);
        }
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

type Saved = Result<Map<String, Value>>;
pub(super) struct Pending {
    pub root: PathBuf,
    pub changes_runtime: bool,
    pub saves_draft: bool,
    // The outer result records the worker commit. An independently failed presentation
    // write can then be retried without keeping the old runtime catalog on screen.
    pub reply: std::sync::mpsc::Receiver<Result<Saved>>,
}

impl State {
    pub(super) fn migrate_on_open_or_retry(&mut self, ui: &mut Ui, l: Lang) -> bool {
        if !std::mem::replace(&mut self.migration_attempted, true) {
            return true;
        }
        let retry = ui.button(l.t("Retry migration", "重试迁移", "Повторить перенос"));
        target(ui, &retry, "Retry skill migration");
        retry.clicked()
    }

    pub(super) fn start_save(
        &self,
        paths: &storage::Paths,
        root: &Path,
        ctx: &egui::Context,
        operation: Operation,
    ) -> Result<Pending> {
        let root = root.to_owned();
        let cwd = root.clone();
        let context = ctx.clone();
        let paths = paths.clone();
        let saves_draft = matches!(operation, Operation::Save);
        let changes_runtime = !saves_draft || !self.overrides.is_empty();
        let overrides = self.overrides.clone();
        let mut draft = Self {
            changes: self.changes.clone(),
            ..Self::default()
        };
        let (tx, reply) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("save-skill-settings".into())
            .spawn(move || {
                let result = (|| {
                    match operation {
                        Operation::MigrateLegacy => return legacy::migrate(&paths).map(Ok),
                        Operation::Description(file, text) => {
                            let mut doc = resource_editor::Document::open(&paths.agent, &file)?;
                            doc.save_skill_description(&text)?;
                            return Ok(storage::read_object(&paths.config()));
                        }
                        Operation::Copy(copy) => {
                            copy.run(&paths, &cwd, &context)?;
                            return Ok(storage::read_object(&paths.config()));
                        }
                        Operation::Save => {}
                    }
                    if !overrides.is_empty() {
                        prompt_inventory::detached_command(
                            serde_json::json!({"type":"desktop_set_skills","changes":overrides}),
                            &paths,
                            &cwd,
                            &context,
                            &|| false,
                        )?;
                    }
                    Ok(draft.save(&paths.config()))
                })();
                let _ = tx.send(result);
                context.request_repaint();
            })?;
        Ok(Pending {
            root,
            reply,
            changes_runtime,
            saves_draft,
        })
    }

    pub(super) fn recheck_flags(&mut self) {
        self.shadowed_disabled = None;
        self.read_flags = None;
    }
    pub(super) fn saved(&mut self, presentation_saved: bool) {
        self.overrides.clear();
        if presentation_saved {
            self.changes.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn uses_electron_keys_across_host_and_guest_filesystems() {
        assert_eq!(
            identity(None, r"C:\Pi\Read\SKILL.md", "").unwrap().0,
            "host|C:/Pi/Read/SKILL.md|unknown"
        );
        assert_eq!(
            identity(
                Some("Ubuntu"),
                r"\\wsl.localhost\Ubuntu\home\pi\skills\Doc\SKILL.md",
                "auto"
            )
            .unwrap()
            .0,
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
