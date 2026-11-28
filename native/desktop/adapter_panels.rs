mod discovery;
mod list;
mod source;
#[cfg(test)]
mod tests;
mod trellis;

use crate::{
    adapters::{Adapter, Catalog, identity},
    app::{App, Dock, Lang},
    latest::Latest,
    storage::Paths,
};
use anyhow::{Result, ensure};
use eframe::egui::{self, Ui};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Panels {
    catalog: BTreeMap<String, Adapter>,
    views: HashMap<String, View>,
}

struct Task {
    root: PathBuf,
    adapter: Adapter,
    paths: Paths,
}
enum Content {
    Tasks(Value),
    Tree(Value),
    List(list::Rows),
    Json(String),
}
#[derive(Default)]
struct View {
    worker: Option<Latest<Task, Content>>,
    content: Option<Result<Content, String>>,
    expanded: Option<String>,
}

impl Dock {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Canvas => "canvas",
            Self::Browser => "browser",
            Self::Review => "review",
            Self::Files => "files",
            Self::Tree => "tree",
            Self::Run => "run",
            Self::Context => "context",
            Self::Github => "github",
            Self::Worktrees => "worktrees",
            Self::Adapter(id) => id,
        }
    }
    pub(crate) fn from_panel_id(id: &str) -> Self {
        match id {
            "canvas" => Self::Canvas,
            "browser" => Self::Browser,
            "review" => Self::Review,
            "files" => Self::Files,
            "tree" => Self::Tree,
            "run" => Self::Run,
            "context" => Self::Context,
            "github" => Self::Github,
            "worktrees" => Self::Worktrees,
            _ => Self::Adapter(id.to_owned()),
        }
    }
}
impl App {
    pub(crate) fn open_adapter_panel(&mut self, panel_id: &str) -> Result<()> {
        ensure!(
            self.adapter_panels.catalog.contains_key(panel_id),
            "Panel unavailable: {panel_id}"
        );
        self.open_dock(Dock::from_panel_id(panel_id))
    }
}

impl Panels {
    pub fn reload(&mut self, catalog: &Catalog, paths: &Paths, root: Option<&Path>) {
        self.views.clear();
        self.catalog.clear();
        let mut installed = None;
        for adapter in &catalog.items {
            let panel = &adapter.data["sidePanel"];
            if adapter.data["tier"] == "none"
                || panel["panelComponent"].as_str().is_none()
                || (!panel["source"].is_object() && !panel["stateProvider"].is_string())
            {
                continue;
            }
            if adapter.data["kind"] != "desktop" && adapter.data["alwaysVisible"] != true {
                let names =
                    installed.get_or_insert_with(|| discovery::installed_names(paths, root));
                if !adapter.data["match"]["names"]
                    .as_array()
                    .is_some_and(|keys| {
                        keys.iter()
                            .filter_map(Value::as_str)
                            .any(|key| names.contains(&identity(key)))
                    })
                {
                    continue;
                }
            }
            let id = panel["panelId"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("adapter:{}", adapter.id()));
            self.catalog.insert(id, adapter.clone());
        }
    }

    pub fn docks<'a>(&'a self, config: &'a Map<String, Value>) -> impl Iterator<Item = Dock> + 'a {
        self.catalog.iter().filter_map(move |(id, adapter)| {
            let enabled = config
                .get("rightPanelPrefs")
                .and_then(|prefs| prefs[id].as_bool())
                .unwrap_or_else(|| {
                    adapter.data["sidePanel"]["defaultEnabled"]
                        .as_bool()
                        .unwrap_or(true)
                });
            let dock = Dock::from_panel_id(id);
            (enabled && matches!(dock, Dock::Adapter(_))).then_some(dock)
        })
    }
    pub fn label<'a>(&'a self, dock: &'a Dock, lang: Lang) -> &'a str {
        match self.catalog.get(dock.id()) {
            Some(a) => a.data["i18n"][lang.code()]["sidePanel"]["label"]
                .as_str()
                .or_else(|| a.data["sidePanel"]["label"].as_str())
                .unwrap_or_else(|| a.label(lang, "displayName")),
            None => crate::ui::tab_name(dock, lang),
        }
    }
    pub(crate) fn has(&self, id: &str) -> bool {
        self.catalog.contains_key(id)
    }
    pub fn refresh(&mut self, id: &str) {
        self.views.remove(id);
    }
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.views.retain(|id, _| keep(id));
    }
    pub fn ui(&mut self, ui: &mut Ui, id: &str, lang: Lang, root: Option<&Path>, paths: &Paths) {
        let Some(root) = root else {
            ui.weak(lang.t("Open a project", "打开项目", "Открыть проект"));
            return;
        };
        let Some(adapter) = self.catalog.get(id) else {
            ui.weak(lang.t("Panel unavailable", "面板不可用", "Панель недоступна"));
            return;
        };
        if !self.views.contains_key(id) {
            self.views.insert(id.to_owned(), View::default());
        }
        let view = self.views.get_mut(id).expect("Created panel view");
        if view.content.is_none() && view.worker.is_none() {
            let task = Task {
                root: root.to_owned(),
                adapter: adapter.clone(),
                paths: paths.clone(),
            };
            let reader = Latest::start(ui.ctx(), |task: Task, cancelled| {
                let state = source::state(&task.root, &task.adapter, &task.paths, cancelled)?;
                let mode = task.adapter.data["sidePanel"]["panelComponent"].as_str();
                Ok(match mode {
                    Some("workspace-tasks") => Content::Tasks(state),
                    Some("tree") => Content::Tree(state),
                    Some("list") => Content::List(list::Rows::from_state(state)),
                    _ => Content::Json(serde_json::to_string_pretty(&state)?),
                })
            });
            match reader.submit(task) {
                Ok(()) => view.worker = Some(reader),
                Err(e) => view.content = Some(Err(e.to_string())),
            }
        }
        if let Some(result) = view.worker.as_ref().and_then(Latest::take) {
            view.worker = None;
            view.content = Some(result.map_err(|e| e.to_string()));
            if let Some(Ok(Content::Tasks(state))) = &view.content
                && let Some(tasks) = state["tasks"].as_array()
            {
                view.expanded = tasks
                    .iter()
                    .find(|t| t["isCurrent"] == true)
                    .or_else(|| tasks.first())
                    .and_then(|t| t["name"].as_str())
                    .map(str::to_owned);
            }
        }
        let refresh = ui.add_enabled(
            view.worker.is_none(),
            egui::Button::new(lang.t("Refresh", "刷新", "Обновить")),
        );
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(ui, &refresh, &format!("Refresh adapter {id}"));
        if refresh.clicked() {
            self.refresh(id);
            ui.ctx().request_repaint();
            return;
        }
        let Some(result) = &mut view.content else {
            ui.spinner();
            return;
        };
        let content = match result {
            Ok(value) => value,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                return;
            }
        };
        match content {
            Content::Tasks(state) => trellis::ui(ui, lang, state, &mut view.expanded),
            Content::List(rows) => rows.show(ui, id, lang),
            Content::Tree(state) => {
                egui::ScrollArea::vertical()
                    .id_salt(("adapter-content", id))
                    .show(ui, |ui| tree(ui, state, 0));
            }
            Content::Json(text) => {
                egui::ScrollArea::vertical()
                    .id_salt(("adapter-content", id))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text.as_str()).monospace()).wrap(),
                        );
                    });
            }
        }
    }
}

fn display(v: &Value) -> std::borrow::Cow<'_, str> {
    v.as_str()
        .map(Into::into)
        .unwrap_or_else(|| v.to_string().into())
}

fn tree(ui: &mut Ui, state: &Value, depth: usize) {
    fn branch(ui: &mut Ui, key: &str, value: &Value, depth: usize) {
        let _node = egui::CollapsingHeader::new(key)
            .id_salt((ui.id(), key))
            .default_open(depth == 0)
            .show(ui, |ui| tree(ui, value, depth + 1));
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(ui, &_node.header_response, &format!("Adapter tree {key}"));
    }
    if depth < 12 {
        match state {
            Value::Array(rows) => {
                for (index, row) in rows.iter().take(100).enumerate() {
                    branch(ui, &index.to_string(), row, depth);
                }
                return;
            }
            Value::Object(rows) => {
                for (key, row) in rows.iter().take(100) {
                    branch(ui, key, row, depth);
                }
                return;
            }
            _ => {}
        }
    }
    ui.label(display(state).as_ref());
}
