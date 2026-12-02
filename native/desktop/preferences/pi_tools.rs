//! Global Pi tool defaults are independent of an individual session's active tools.
mod budgets;
mod count;
mod environment;
mod overrides;
mod limits;
mod live;
mod session_fields;
pub(crate) use live::LivePiSettings;

use crate::{app::Lang, latest::Latest, model_settings::target, storage};
use anyhow::{Context, Result};
use eframe::egui::{self, Ui};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

const DEFAULT: [&str; 4] = ["read", "bash", "edit", "write"];
const BUILTIN: &[&str] = &[
    "read", "bash", "edit", "write", "grep", "find", "ls",
    #[cfg(windows)]
    "powershell",
];
type Settings = Map<String, Value>;

fn valid(entry: &str) -> bool {
    let name = entry.strip_prefix(['+', '-']).unwrap_or(entry);
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn toggle(set: &mut Vec<String>, name: &str, enable: bool) {
    if enable {
        if !set.iter().any(|s| s == name) {
            set.push(name.into());
        }
    } else {
        set.retain(|s| s != name);
    }
}

fn effective(raw: Option<&Value>) -> Vec<String> {
    let defaults = || DEFAULT.iter().map(|s| (*s).into()).collect::<Vec<String>>();
    let Some(array) = raw.and_then(Value::as_array) else {
        return defaults();
    };
    let names = array
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| valid(s))
        .collect::<Vec<_>>();
    let only_deltas = !names.is_empty() && names.iter().all(|s| s.starts_with(['+', '-']));
    let mut result = if only_deltas { defaults() } else { Vec::new() };
    for name in names.iter().filter(|s| !s.starts_with(['+', '-'])) {
        toggle(&mut result, name, true);
    }
    for name in names {
        if let Some(add) = name.strip_prefix('+') {
            toggle(&mut result, add, true);
        } else if let Some(remove) = name.strip_prefix('-') {
            toggle(&mut result, remove, false);
        }
    }
    result
}

#[derive(Default, Clone)]
struct Draft {
    tools: Vec<(String, bool)>,
    mode: Option<String>,
    budget: Option<u64>,
    limits: limits::Limits,
    thinking: budgets::Budgets,
    session_fields: session_fields::Fields,
    overrides: overrides::Overrides,
}
impl Draft {
    fn dirty(&self) -> bool {
        !self.tools.is_empty()
            || self.mode.is_some()
            || self.budget.is_some()
            || self.limits.dirty()
            || self.thinking.dirty()
            || self.session_fields.dirty()
            || self.overrides.dirty()
    }
    fn apply(&self, settings: &mut Settings) -> Result<()> {
        if !self.tools.is_empty() {
            let mut set = effective(settings.get("defaultTools"));
            for (name, on) in &self.tools {
                toggle(&mut set, name, *on);
            }
            let entries: Vec<_> = DEFAULT
                .iter()
                .filter(|name| !set.iter().any(|s| s == **name))
                .map(|name| format!("-{name}"))
                .chain(
                    set.iter()
                        .filter(|s| !DEFAULT.contains(&s.as_str()))
                        .map(|s| format!("+{s}")),
                )
                .collect();
            if entries.is_empty() {
                settings.remove("defaultTools");
            } else {
                settings.insert("defaultTools".into(), json!(entries));
            }
        }
        if self.mode.is_some() || self.budget.is_some() {
            let code = settings
                .entry("codemode")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .context("Invalid codemode in Pi settings")?;
            if let Some(mode) = &self.mode {
                code.insert("mode".into(), json!(mode));
            }
            if let Some(budget) = self.budget {
                code.insert("inlineBudget".into(), json!(budget));
            }
        }
        self.session_fields.apply(settings)?;
        self.thinking.apply(settings);
        self.overrides.apply(settings)?;
        self.limits.apply(settings)
    }
}

enum Request {
    Read(PathBuf),
    Save(PathBuf, Draft),
}

#[derive(Default)]
pub(crate) struct Panel {
    path: Option<PathBuf>,
    worker: Option<Latest<Request, Settings>>,
    document: Option<Settings>,
    draft: Draft,
    candidates: overrides::Candidates,
    environment: environment::Environment,
    saving: bool,
    busy: bool,
    feedback: String,
}

impl Panel {
    pub(crate) fn invalidate_global(&mut self) { self.revisit(); }
    pub(super) fn revisit(&mut self) {
        self.environment = Default::default();
        if !self.busy && !self.draft.dirty() {
            self.path = None;
            self.candidates = Default::default();
        }
    }
    pub(super) fn environment(&mut self, ui: &mut Ui, l: Lang, paths: &storage::Paths,
                              project: Option<&std::path::Path>, live: Option<&LivePiSettings>) {
        if self.path.as_ref() != Some(&paths.settings()) { return; }
        if let Some(doc) = self.document.as_ref() {
            let live = match live { Some(LivePiSettings::Ready(values)) => Some(values), _ => None };
            self.environment.show(ui, l, paths, project, doc, live);
        }
    }
    fn request(&mut self, ctx: &egui::Context, cmd: Request) {
        let worker = self.worker.get_or_insert_with(|| {
            Latest::start(ctx, |req, _| match req {
                Request::Read(path) => storage::read_object(&path),
                Request::Save(path, draft) => {
                    storage::pi_settings::edit(&path, |doc| draft.apply(doc))
                }
            })
        });
        self.saving = matches!(cmd, Request::Save(..));
        self.feedback.clear();
        match worker.submit(cmd) {
            Ok(_) => self.busy = true,
            Err(e) => {
                self.busy = false;
                self.feedback = e.to_string();
            }
        }
    }
    pub(crate) fn poll(&mut self, l: Lang) -> bool {
        let Some(result) = self.worker.as_ref().and_then(Latest::take) else {
            return false;
        };
        self.busy = false;
        let saved = std::mem::take(&mut self.saving) && result.is_ok();
        match result {
            Ok(doc) => {
                self.document = Some(doc);
                self.draft = Draft::default();
                if saved {
                    self.feedback = l.t("Saved", "已保存", "Сохранено").into();
                }
            }
            Err(e) => self.feedback = e.to_string(),
        }
        saved
    }
    pub(super) fn loading_document(&mut self, ctx: &egui::Context, paths: &storage::Paths) -> bool {
        let path = paths.settings();
        if self.path.as_ref() != Some(&path) && !self.busy {
            self.path = Some(path.clone());
            self.document = None;
            self.draft = Draft::default();
            self.request(ctx, Request::Read(path));
        }
        self.document.is_none() && self.busy
    }

    pub(super) fn show(&mut self, ui: &mut Ui, l: Lang, paths: &storage::Paths, active: Option<&mut LivePiSettings>, models: &[(String,String)]) {
        let settings = paths.settings();
        let path = settings.as_path();
        if !self.feedback.is_empty() {
            ui.label(&self.feedback);
        }
        let Some(doc) = self.document.as_ref() else {
            if self.busy {
                ui.weak(l.t("Loading…", "正在加载…", "Загрузка…"));
            } else if ui.button(l.t("Retry", "重试", "Повторить")).clicked() {
                self.path = None;
            }
            return;
        };
        let baseline = effective(doc.get("defaultTools"));
        let mode = doc
            .get("codemode")
            .and_then(|s| s["mode"].as_str())
            .unwrap_or("on");
        let budget = doc
            .get("codemode")
            .and_then(|s| s["inlineBudget"].as_u64())
            .unwrap_or(3000);
        ui.add_enabled_ui(!self.busy, |ui| {
            let snapshot = match active {
                None => Some((doc, false)),
                Some(LivePiSettings::Ready(values)) => Some((&*values, true)),
                Some(state) => { state.show_status(ui, l); None }
            };
            let extended = snapshot.filter(|(values, live)| !*live ||
                values.get("schema").and_then(Value::as_str) == Some("desktop-session-preferences-v2"))
                .map(|(values, _)| values);
            if let Some(values) = extended {
                self.draft.session_fields.conversation(ui, l, values);
            }
            self.draft.thinking.show(ui, l, doc);
            if let Some(values) = extended {
                self.draft.session_fields.network(ui, l, doc, values);
            }
            if let Some((values, live)) = snapshot {
                self.draft.limits.show(ui, l, doc, live.then_some(values));
            }

            let candidates = self.candidates.available(ui.ctx(),paths,models);
            self.draft.overrides.show(ui,l,doc,candidates);

            ui.heading(limits::label(l, "sectionTools"));
            ui.label(limits::label(l, "builtinTools"));
            ui.horizontal_wrapped(|ui| {
                for &name in BUILTIN {
                    self.draft.checkbox(ui, &baseline, name, name);
                }
            });
            let code = self.draft.checkbox(ui, &baseline, "codemode", "Codemode");
            if code {
                ui.horizontal(|ui| {
                    ui.label(limits::label(l, "codemodeMode"));
                    let selected = self.draft.mode.as_deref().unwrap_or(mode);
                    let mut choice = selected;
                    for name in ["on", "only"] {
                        let r = ui.selectable_value(&mut choice, name, name);
                        target(ui, &r, &format!("Codemode mode {name}"));
                    }
                    if choice != selected {
                        self.draft.mode = (choice != mode).then(|| choice.to_owned());
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(limits::label(l, "codemodeBudget"));
                    let mut value = self.draft.budget.unwrap_or(budget);
                    let r = ui
                        .add(egui::DragValue::new(&mut value).range(0..=9_007_199_254_740_991u64));
                    target(ui, &r, "Codemode inline budget");
                    if r.changed() {
                        self.draft.budget = (value != budget).then_some(value);
                    }
                });
            }
            self.draft
                .checkbox(ui, &baseline, "tool_search", "Tool Search");
            if let Some(values) = extended {
                self.draft.session_fields.tools_and_projects(ui, l, values);
            }
        });
        if self.draft.dirty() {
            ui.add_enabled_ui(!self.busy, |ui| {
                ui.horizontal(|ui| {
                    let save = ui.button(l.t("Save changes", "保存更改", "Сохранить изменения"));
                    target(ui, &save, "Save Pi default tools");
                    if save.clicked() {
                        self.request(ui.ctx(), Request::Save(path.to_owned(), self.draft.clone()));
                    }
                    let discard = ui.button(l.t("Discard", "放弃更改", "Отменить изменения"));
                    target(ui, &discard, "Discard Pi default tools");
                    if discard.clicked() {
                        self.draft = Draft::default();
                    }
                })
            });
        }
    }
}

impl Draft {
    fn checkbox(&mut self, ui: &mut Ui, baseline: &[String], name: &str, label: &str) -> bool {
        let previous = baseline.iter().any(|s| s == name);
        let mut enabled = self
            .tools
            .iter()
            .find(|(n, _)| n == name)
            .map_or(previous, |(_, e)| *e);
        let r = ui.checkbox(&mut enabled, label);
        target(ui, &r, &format!("Pi default tool {name}"));
        if r.changed() {
            self.tools.retain(|(n, _)| n != name);
            if enabled != previous {
                self.tools.push((name.into(), enabled));
            }
        }
        enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_replacement_empty_and_delta_lists_like_the_original_settings_form() {
        assert_eq!(effective(None), DEFAULT);
        assert!(effective(Some(&json!([]))).is_empty());
        assert!(effective(Some(&json!(["+not-valid", "++echo", 4]))).is_empty());
        assert_eq!(
            effective(Some(&json!(["-bash", "+codemode", "+codemode"]))),
            ["read", "edit", "write", "codemode"]
        );
        assert_eq!(
            effective(Some(&json!(["mine", "read", "-mine", "+other"]))),
            ["read", "other"]
        );
    }

    #[test]
    fn save_keeps_concurrent_plugin_tools_and_sibling_settings_and_restores_the_default() {
        let mut data =
            json!({"defaultTools":["+plugin_a"],"codemode":{"other":"keep"},"theme":"blue"})
                .as_object()
                .unwrap()
                .clone();
        let draft = Draft {
            tools: vec![("edit".into(), false), ("ls".into(), true)],
            mode: Some("on".into()),
            budget: Some(0),
            ..Default::default()
        };
        draft.apply(&mut data).unwrap();
        assert_eq!(data["defaultTools"], json!(["-edit", "+plugin_a", "+ls"]));
        assert_eq!(
            data["codemode"],
            json!({"other":"keep","mode":"on","inlineBudget":0})
        );
        assert_eq!(data["theme"], "blue");
        let undo = Draft {
            tools: vec![
                ("edit".into(), true),
                ("ls".into(), false),
                ("plugin_a".into(), false),
            ],
            ..Draft::default()
        };
        undo.apply(&mut data).unwrap();
        assert!(!data.contains_key("defaultTools"));
    }
}
