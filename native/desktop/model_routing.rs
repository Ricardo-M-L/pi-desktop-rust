//! Editors stay in the desktop process. The active SDK validates and writes their configuration.
mod editor;
mod graph;
use crate::{app::Lang, latest::Latest, model_settings, storage::Paths};
use anyhow::{Result, bail};
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

fn label<'a>(lang: Lang, key: &'a str) -> &'a str {
    let language = lang.code();
    include!(concat!(env!("OUT_DIR"), "/routing-labels.rs"))
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Target {
    model: String,
    thinking: String,
}
impl Target {
    fn new(model: &str, thinking: &str) -> Self {
        Self {
            model: model.into(),
            thinking: thinking.into(),
        }
    }
}
#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Branch {
    label: String,
    criteria: String,
    #[serde(flatten)]
    target: Target,
}
#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Router {
    id: String,
    name: String,
    enabled: bool,
    classifier: String,
    question: String,
    branches: Vec<Branch>,
    fallback: Target,
    classify_each_message: bool,
    after_edit: Option<Target>,
    retry_on: Option<Target>,
}

#[derive(Default, Deserialize)]
struct Catalog {
    classifiers: Vec<Choice>,
    models: Vec<Choice>,
}
#[derive(Deserialize)]
struct Choice {
    provider: String,
    id: String,
    name: String,
    #[serde(default)]
    available: bool,
    #[serde(skip)]
    key: String,
}
#[derive(Deserialize)]
struct Document {
    routers: Vec<Router>,
    problems: Vec<String>,
}

enum Operation {
    Read,
    Save(Vec<Router>),
}
struct Loaded {
    document: Document,
    catalog: Option<Catalog>,
    saved: bool,
}

fn request<T: serde::de::DeserializeOwned>(
    paths: &Paths,
    value: Value,
    cancelled: &dyn Fn() -> bool,
) -> Result<T> {
    let response: Value = model_settings::request(paths, &value, cancelled)?;
    if let Some(error) = response["error"].as_str() {
        bail!("{error}");
    }
    Ok(serde_json::from_value(response)?)
}

fn run(paths: &Paths, op: Operation, cancelled: &dyn Fn() -> bool) -> Result<Loaded> {
    match op {
        Operation::Save(routers) => Ok(Loaded {
            document: request(
                paths,
                json!({"operation":"saverouters","routers":routers}),
                cancelled,
            )?,
            catalog: None,
            saved: true,
        }),
        Operation::Read => {
            let raw: Value =
                model_settings::request(paths, &json!({"operation":"readrouters"}), cancelled)?;
            let mut document = match raw["error"].as_str() {
                Some(error) => Document {
                    routers: Vec::new(),
                    problems: vec![error.to_owned()],
                },
                None => serde_json::from_value(raw)?,
            };
            let mut catalog: Catalog =
                match request(paths, json!({"operation":"routerchoices"}), cancelled) {
                    Ok(catalog) => catalog,
                    Err(e) => {
                        document.problems.push(e.to_string());
                        Catalog::default()
                    }
                };
            catalog.classifiers.sort_by_key(|choice| !choice.available);
            for choice in catalog.models.iter_mut().chain(&mut catalog.classifiers) {
                choice.key = format!("{}/{}", choice.provider, choice.id);
            }
            Ok(Loaded {
                document,
                catalog: Some(catalog),
                saved: false,
            })
        }
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    agent: PathBuf,
    file: Option<Latest<Operation, Loaded>>,
    loaded: bool,
    busy: bool,
    catalog: Catalog,
    routers: Vec<Router>,
    saved: Vec<Router>,
    selected: usize,
    notice: String,
    error: bool,
}

impl Panel {
    pub(crate) fn poll(&mut self, lang: Lang) -> bool {
        let Some(result) = self.file.as_ref().and_then(Latest::take) else {
            return false;
        };
        self.busy = false;
        match result {
            Err(err) => {
                self.error = true;
                self.notice = err.to_string();
                false
            }
            Ok(result) => {
                self.loaded = true;
                if let Some(catalog) = result.catalog {
                    self.catalog = catalog;
                }
                self.routers = result.document.routers;
                self.saved.clone_from(&self.routers);
                self.selected = self.selected.min(self.routers.len().saturating_sub(1));
                self.error = !result.document.problems.is_empty();
                self.notice = if result.saved {
                    label(lang, "saved").into()
                } else {
                    result.document.problems.join("\n")
                };
                result.saved
            }
        }
    }

    fn submit(&mut self, op: Operation) {
        if let Some(file) = &self.file {
            match file.submit(op) {
                Ok(()) => {
                    self.busy = true;
                    self.notice.clear();
                }
                Err(e) => {
                    self.notice = e.to_string();
                    self.error = true;
                }
            }
        }
    }

    fn add(&mut self) {
        let mut index = self.routers.len() + 1;
        let id = loop {
            let id = if index == 1 {
                "auto".into()
            } else {
                format!("auto-{index}")
            };
            if !self.routers.iter().any(|r| r.id == id) {
                break id;
            }
            index += 1;
        };
        let classifier = self
            .catalog
            .classifiers
            .iter()
            .find(|c| c.available && c.id.contains("jev"))
            .or_else(|| self.catalog.classifiers.iter().find(|c| c.available));
        self.selected = self.routers.len();
        self.routers.push(Router {
            id,
            name: "Auto".into(),
            enabled: true,
            classifier: classifier.map(|c| c.key.clone()).unwrap_or_default(),
            question: "How demanding is the software engineering work requested in `prompt`?"
                .into(),
            branches: [
                (
                    "complex",
                    "Subtle design, cross-cutting changes, or hard debugging",
                    "high",
                ),
                (
                    "standard",
                    "Ordinary features, fixes, reviews, or questions",
                    "medium",
                ),
            ]
            .into_iter()
            .map(|(label, criteria, level)| Branch {
                label: label.into(),
                criteria: criteria.into(),
                target: Target::new("", level),
            })
            .collect(),
            fallback: Target::new(
                self.catalog
                    .models
                    .first()
                    .map(|c| c.key.as_str())
                    .unwrap_or(""),
                "inherit",
            ),
            classify_each_message: false,
            after_edit: None,
            retry_on: None,
        });
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, l: Lang, paths: &Paths) {
        if self.agent != paths.agent || self.file.is_none() {
            let paths = paths.clone();
            *self = Self {
                agent: paths.agent.clone(),
                file: Some(Latest::start(ui.ctx(), move |op, cancel| {
                    run(&paths, op, cancel)
                })),
                ..Default::default()
            };
            self.submit(Operation::Read);
        }
        if !self.notice.is_empty() {
            let message = if self.error {
                ui.colored_label(ui.visuals().error_fg_color, &self.notice)
            } else {
                ui.label(&self.notice)
            };
            model_settings::target(
                ui,
                &message,
                if self.error {
                    "Router error"
                } else {
                    "Router status"
                },
            );
        }
        if !self.loaded {
            if self.busy {
                ui.spinner();
            } else if ui.button(l.t("Reload", "重新加载", "Обновить")).clicked() {
                self.submit(Operation::Read);
            }
            return;
        }
        ui.add_enabled_ui(!self.busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                if editor::button(ui, label(l, "add"), "Router add") {
                    self.add();
                }
                if self.routers == self.saved
                    && editor::button(ui, l.t("Reload", "重新加载", "Обновить"), "Router reload")
                {
                    self.submit(Operation::Read);
                }
                if self.routers != self.saved {
                    if editor::button(ui, l.t("Save", "保存", "Сохранить"), "Router save")
                    {
                        self.submit(Operation::Save(self.routers.clone()));
                    }
                    if editor::button(
                        ui,
                        l.t("Discard", "放弃更改", "Отменить изменения"),
                        "Router discard",
                    ) {
                        self.routers.clone_from(&self.saved);
                        self.selected = self.selected.min(self.routers.len().saturating_sub(1));
                        self.notice.clear();
                    }
                }
            });
            if self.routers.is_empty() {
                ui.weak(label(l, "empty"));
                return;
            }
            ui.horizontal_wrapped(|ui| {
                for (i, router) in self.routers.iter().enumerate() {
                    let choice = ui.selectable_label(
                        self.selected == i,
                        format!("{} · router/{}", router.name, router.id),
                    );
                    if choice.clicked() {
                        self.selected = i;
                    }
                }
            });
            ui.separator();
            if let Some(router) = self.routers.get_mut(self.selected) {
                ui.push_id(self.selected, |ui| {
                    editor::show(ui, l, router, &self.catalog)
                });
                if editor::button(ui, label(l, "remove"), "Router delete") {
                    self.routers.remove(self.selected);
                    self.selected = self.selected.saturating_sub(1);
                }
            }
        });
    }
}
