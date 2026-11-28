use super::{
    Adapter, config,
    network::{self, Operation},
    operations::Operations,
};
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
    pub(super) operations: Operations,
    pub(crate) reload_action: Option<String>,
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
            operations: Default::default(),
            reload_action: None,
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
        self.operations.poll();
        let declaration = self.adapter.data.clone();
        let config = &declaration["config"];
        let localized = &declaration["i18n"][lang.code()];
        let fallback = &declaration["i18n"]["en"];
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
                                let dynamic = field["optionsFrom"].is_object();
                                let id = format!("options:{key}");
                                if dynamic {
                                    let busy = self.operations.busy(&id);
                                    let caption =
                                        lang.t("Refresh list", "刷新列表", "Обновить список");
                                    let refresh = ui.add_enabled(!busy, egui::Button::new(caption));
                                    #[cfg(feature = "qa-input")]
                                    crate::qa_input::target_widget(
                                        ui,
                                        &refresh,
                                        &format!("Refresh adapter options {key}"),
                                    );
                                    let first =
                                        !network::from_project(&self.adapter, &self.workspace)
                                            && !busy
                                            && !self.operations.options.contains_key(&id)
                                            && !self.operations.messages.contains_key(&id);
                                    if first || refresh.clicked() {
                                        self.operations.start(
                                            Operation::Options,
                                            key,
                                            ui.ctx(),
                                            &self.adapter,
                                            paths,
                                            &self.workspace,
                                        );
                                    }
                                    if let Some(Err(e)) = self.operations.messages.get(&id) {
                                        ui.colored_label(ui.visuals().error_fg_color, e);
                                    }
                                }
                                let r = field_input(
                                    ui,
                                    field,
                                    label,
                                    &mut self.draft,
                                    self.operations.options.get(&id).map(Vec::as_slice),
                                );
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
                    for row in section["derived"].as_array().into_iter().flatten() {
                        let label = row["label"].as_str().unwrap_or_default();
                        let available = network::template(
                            row["available"].as_str().unwrap_or_default(),
                            &self.original,
                        ) == "true";
                        let detail = network::template(
                            row["detail"].as_str().unwrap_or_default(),
                            &self.original,
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.label(if available { "✓" } else { "−" });
                            ui.monospace(label);
                            ui.weak(detail);
                        });
                    }
                }
            });
        if let Some(file) = config["configFile"].as_str() {
            ui.weak(file);
        }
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
        for action in config["actions"].as_array().into_iter().flatten() {
            let Some(id) = action["id"].as_str() else {
                continue;
            };
            let key = format!("action:{id}");
            let label = localized["actionLabels"][id]
                .as_str()
                .or(action["label"].as_str())
                .unwrap_or(id);
            let response = ui.add_enabled(
                self.loaded && !self.operations.busy(&key),
                egui::Button::new(label),
            );
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &response, &format!("Run adapter action {id}"));
            if response.clicked() {
                if action["type"] == "reload" {
                    self.reload_action = Some(id.into());
                } else {
                    self.operations.start(
                        Operation::Action,
                        id,
                        ui.ctx(),
                        &self.adapter,
                        paths,
                        &self.workspace,
                    );
                }
            }
            if let Some(result) = self.operations.messages.get(&key) {
                match result {
                    Ok(msg) => {
                        let response = ui.monospace(msg);
                        #[cfg(feature="qa-input")]
                        crate::qa_input::target_widget(ui,&response,&format!("Adapter result {id} {msg}"));
                        let _=response;
                    }
                    Err(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                }
            }
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        close
    }
}

fn field_input(
    ui: &mut Ui,
    field: &Value,
    label: &str,
    draft: &mut Value,
    dynamic: Option<&[String]>,
) -> egui::Response {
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
    if field["type"] == "select" {
        let mut selected = value.as_str().unwrap_or_default().to_owned();
        let selected_label = if selected.is_empty() {
            "—"
        } else {
            selected.as_str()
        };
        let r = egui::ComboBox::from_id_salt("value")
            .selected_text(selected_label)
            .show_ui(ui, |ui| {
                let mut choice = |opt: &str| {
                    let r = ui.selectable_value(&mut selected, opt.to_owned(), opt);
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &r, &format!("Adapter option {key} {opt}"));
                    let _ = r;
                };
                if !field["optionsFrom"].is_null() {
                    for opt in dynamic.unwrap_or_default() {
                        choice(opt);
                    }
                } else {
                    for opt in field["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        choice(opt);
                    }
                }
            })
            .response;
        if value.as_str().unwrap_or_default() != selected {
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
