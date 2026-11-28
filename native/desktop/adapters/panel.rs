use super::{Adapter, config};
use crate::{app::Lang, storage::Paths};
use eframe::egui::{self, Ui};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) struct ConfigPanel {
    pub(crate) adapter: Adapter,
    workspace: PathBuf,
    original: Value,
    draft: Value,
    error: Option<String>,
    loaded: bool,
}

impl ConfigPanel {
    pub fn open(adapter: Adapter, paths: &Paths, workspace: &Path) -> Self {
        let mut panel = Self {
            adapter,
            workspace: workspace.to_owned(),
            original: Value::Null,
            draft: Value::Null,
            error: None,
            loaded: false,
        };
        panel.reload(paths);
        panel
    }
    fn reload(&mut self, paths: &Paths) {
        match config::read_view(&self.adapter, paths, &self.workspace) {
            Ok(view) => {
                self.draft = view.clone();
                self.original = view;
                self.error = None;
                self.loaded = true;
            }
            Err(e) => {
                self.error = Some(e.to_string());
                self.loaded = false;
            }
        }
    }
    pub(crate) fn show(&mut self, ui: &mut Ui, lang: Lang, paths: &Paths) -> bool {
        let config = &self.adapter.data["config"];
        let localized = &self.adapter.data["i18n"][lang.code()];
        let fallback = &self.adapter.data["i18n"]["en"];
        let close = ui
            .button(lang.t("Back to adapters", "返回适配器", "Все адаптеры"))
            .clicked();
        ui.heading(self.adapter.label(lang, "displayName"));
        if let Some(note) = config["i18n"][lang.code()]["note"]
            .as_str()
            .or(config["note"].as_str())
        {
            ui.weak(note);
        }
        egui::ScrollArea::vertical()
            .max_height(360.)
            .id_salt(("config-fields", self.adapter.id()))
            .show(ui, |ui| {
                for section in config["sections"].as_array().into_iter().flatten() {
                    if let Some(title) = section["i18n"][lang.code()]["title"]
                        .as_str()
                        .or(section["title"].as_str())
                    {
                        ui.strong(title);
                    }
                    for field in section["fields"].as_array().into_iter().flatten() {
                        let Some(key) = field["key"].as_str() else {
                            continue;
                        };
                        let label = localized["fieldLabels"][key]
                            .as_str()
                            .or_else(|| {
                                (lang != Lang::Zh)
                                    .then(|| fallback["fieldLabels"][key].as_str())
                                    .flatten()
                            })
                            .or(field["label"].as_str())
                            .unwrap_or(key);
                        let description = localized["fieldDescriptions"][key]
                            .as_str()
                            .or(field["description"].as_str());
                        ui.push_id(key, |ui| {
                            ui.add_enabled_ui(self.loaded && field["readOnly"] != true, |ui| {
                                let r = field_input(ui, field, label, &mut self.draft);
                                #[cfg(feature = "qa-input")]
                                crate::qa_input::target_widget(
                                    ui,
                                    &r,
                                    &format!("Adapter field {key}"),
                                );
                                if let Some(tip) = description {
                                    r.on_hover_text(tip);
                                }
                            });
                        });
                    }
                }
            });
        let mut save = false;
        let mut reload = false;
        ui.horizontal(|ui| {
            let r = ui.add_enabled(
                self.loaded && self.draft != self.original,
                egui::Button::new(lang.t("Save", "保存", "Сохранить")),
            );
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &r, "Save adapter settings");
            save = r.clicked();
            let r = ui.button(lang.t("Reload", "重新载入", "Обновить"));
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &r, "Reload adapter settings");
            reload = r.clicked();
        });
        if save {
            match config::save(
                &self.adapter,
                paths,
                &self.workspace,
                &self.original,
                &self.draft,
            ) {
                Ok(next) => {
                    self.draft = next.clone();
                    self.original = next;
                    self.error = None;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        } else if reload {
            self.reload(paths);
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        close
    }
}

fn field_input(ui: &mut Ui, field: &Value, label: &str, draft: &mut Value) -> egui::Response {
    let key = field["key"].as_str().unwrap();
    let value = &draft[key];
    if field["type"] == "boolean" {
        let mut v = value.as_bool().unwrap_or(false);
        let r = ui.checkbox(&mut v, label);
        if r.changed() {
            draft[key] = json!(v);
        }
        return r;
    }
    let title = ui.label(label);
    if field["type"] == "select"
        && let Some(options) = field["options"].as_array()
        && !options.is_empty()
        && field["optionsFrom"].is_null()
    {
        let mut selected = value.as_str().unwrap_or("").to_owned();
        let r = egui::ComboBox::from_id_salt("value")
            .selected_text(&selected)
            .show_ui(ui, |ui| {
                for opt in options.iter().filter_map(Value::as_str) {
                    ui.selectable_value(&mut selected, opt.to_owned(), opt);
                }
            })
            .response;
        if value.as_str().unwrap_or("") != selected {
            draft[key] = json!(selected);
        }
        return r.labelled_by(title.id);
    }
    let secret = field["type"] == "secret";
    let masked = secret && value == "••••••••";
    let mut text = if masked || value.is_null() {
        String::new()
    } else {
        value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string())
    };
    let r = ui
        .add(
            egui::TextEdit::singleline(&mut text)
                .password(secret)
                .hint_text(if masked {
                    "••••••••"
                } else {
                    ""
                }),
        )
        .labelled_by(title.id);
    if r.changed() {
        draft[key] = if field["type"] == "number" {
            text.parse::<serde_json::Number>()
                .map(Value::Number)
                .unwrap_or(Value::String(text))
        } else {
            Value::String(text)
        };
    }
    r
}
