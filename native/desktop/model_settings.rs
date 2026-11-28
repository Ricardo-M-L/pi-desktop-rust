mod defaults;
mod document;
mod editor;
mod service;

use crate::{app::Lang, latest::Latest};
pub(crate) use document::Document;
use document::add_model;
use editor::JsonField;
use eframe::egui::{self, Ui};
use serde::Deserialize;
use serde_json::{Map, Value};
use service::{FileOperation, Provider, Query, QueryResult};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Deserialize)]
struct Preset {
    label: String,
    key: String,
    config: Value,
}
static PRESETS: LazyLock<Vec<Preset>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("model_settings/presets.json")).expect("provider presets")
});

#[derive(Default)]
struct Selection {
    provider: String,
    model: String,
    rename: String,
    add_id: String,
    reveal_key: bool,
    provider_field: Option<JsonField>,
    model_field: Option<JsonField>,
    remote_ids: Vec<String>,
}
enum Confirm {
    RemoveProvider(String),
    RemoveModel(String, String),
    Reload,
}
#[derive(Default)]
pub struct Panel {
    agent: PathBuf,
    defaults: defaults::Defaults,
    save_defaults_after_models: bool,
    document: Option<Document>,
    file: Option<Latest<FileOperation, Document>>,
    query: Option<Latest<Query, QueryResult>>,
    pending_file: bool,
    saving: bool,
    pending_query: bool,
    dirty: bool,
    message: String,
    file_error: bool,
    catalog_message: String,
    catalog: Vec<Provider>,
    search: String,
    selection: Selection,
    confirm: Option<Confirm>,
}

pub(super) fn target(ui: &Ui, response: &egui::Response, name: &str) {
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, response, name);
}
fn button(ui: &mut Ui, title: &str, id: &str) -> bool {
    let r = ui.button(title);
    target(ui, &r, id);
    r.clicked()
}

impl Selection {
    fn select_provider(&mut self, key: &str, doc: &Document) {
        *self = Self {
            provider: key.into(),
            rename: key.into(),
            ..Default::default()
        };
        self.model = doc
            .providers()
            .get(key)
            .and_then(|p| p["models"].as_array())
            .and_then(|rows| rows.first())
            .and_then(|m| m["id"].as_str())
            .unwrap_or_default()
            .into();
    }
}

impl Panel {
    fn open(&mut self, agent: &Path, ctx: &egui::Context) {
        if self.file.is_some() && self.agent == agent {
            return;
        }
        *self = Self {
            agent: agent.into(),
            file: Some(service::file_worker(ctx, agent.into())),
            query: Some(service::query_worker(ctx, agent.into())),
            ..Default::default()
        };
        self.defaults.open(agent.join("settings.json"), ctx);
        self.load();
    }
    fn load(&mut self) {
        self.message.clear();
        self.file_error = false;
        self.enqueue_file(FileOperation::Read(self.agent.join("models.json")));
        self.request(Query::Catalog);
    }
    fn enqueue_file(&mut self, op: FileOperation) {
        self.saving = matches!(op, FileOperation::Save(..));
        match self.file.as_ref().unwrap().submit(op) {
            Ok(()) => self.pending_file = true,
            Err(e) => {
                self.message = e.to_string();
                self.saving = false;
            }
        }
    }
    fn request(&mut self, query: Query) {
        self.catalog_message.clear();
        match self.query.as_ref().unwrap().submit(query) {
            Ok(()) => self.pending_query = true,
            Err(e) => self.catalog_message = e.to_string(),
        }
    }
    pub fn poll(&mut self, l: Lang) -> bool {
        let mut saved = self.defaults.poll();
        if saved {
            self.message = l.t("Saved", "已保存", "Сохранено").into();
        }
        if let Some(result) = self.file.as_ref().and_then(Latest::take) {
            self.pending_file = false;
            let was_saving = std::mem::take(&mut self.saving);
            match result {
                Ok(doc) => {
                    self.file_error = false;
                    self.dirty = false;
                    let previous_model = std::mem::take(&mut self.selection.model);
                    let provider = doc
                        .providers()
                        .get_key_value(&self.selection.provider)
                        .or_else(|| doc.providers().iter().next())
                        .map(|(key, _)| key.as_str())
                        .unwrap_or_default();
                    let keep_model = provider == self.selection.provider
                        && doc
                            .providers()
                            .get(provider)
                            .and_then(|p| p["models"].as_array())
                            .is_some_and(|models| models.iter().any(|m| m["id"] == previous_model));
                    self.selection.select_provider(provider, &doc);
                    if keep_model {
                        self.selection.model = previous_model;
                    }
                    self.document = Some(doc);
                    if was_saving {
                        if std::mem::take(&mut self.save_defaults_after_models) {
                            self.defaults.save();
                        }
                        saved = true;
                        self.message = l.t("Saved", "已保存", "Сохранено").into();
                        self.request(Query::Catalog);
                    }
                }
                Err(e) => {
                    self.message = e.to_string();
                    self.file_error = true;
                }
            }
        }
        if let Some(result) = self.query.as_ref().and_then(Latest::take) {
            self.pending_query = false;
            match result {
                Ok(QueryResult::Catalog(catalog)) => self.catalog = catalog,
                Ok(QueryResult::Discovered { provider, ids })
                    if provider == self.selection.provider =>
                {
                    self.selection.remote_ids = ids
                }
                Ok(_) => {}
                Err(e) => self.catalog_message = e.to_string(),
            }
        }
        saved
    }

    pub fn show(&mut self, ui: &mut Ui, agent: &Path, l: Lang) {
        self.open(agent, ui.ctx());
        let mut save = false;
        let mut discard = false;
        let mut reload = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(l.t("Model configuration", "模型配置", "Настройка моделей"));
            ui.add_enabled_ui(
                (self.dirty || self.defaults.dirty())
                    && !self.pending_file
                    && !self.defaults.pending,
                |ui| {
                    save = button(ui, l.t("Save", "保存", "Сохранить"), "Models Save");
                    discard = button(
                        ui,
                        l.t("Discard", "放弃更改", "Отменить изменения"),
                        "Models Discard",
                    );
                },
            );
            ui.add_enabled_ui(!self.pending_file, |ui| {
                reload = button(ui, l.t("Reload", "重新加载", "Обновить"), "Models Reload");
            });
            if self.pending_file {
                ui.spinner();
            }
        });
        ui.small(self.agent.join("models.json").display().to_string());
        if !self.message.is_empty() {
            let r = ui.label(&self.message);
            if self.file_error {
                target(ui, &r, "Models Error");
            }
        }
        if self.document.is_some() {
            ui.add_enabled_ui(!self.pending_file, |ui| self.edit(ui, l));
        }
        if reload {
            if self.dirty || self.defaults.dirty() {
                self.confirm = Some(Confirm::Reload);
            } else {
                self.defaults.reload();
                self.load();
            }
        }
        if discard {
            self.defaults.discard();
        }
        if discard && let Some(doc) = &mut self.document {
            doc.draft = doc.baseline.clone();
            let id = if doc.providers().contains_key(&self.selection.provider) {
                self.selection.provider.clone()
            } else {
                doc.providers().keys().next().cloned().unwrap_or_default()
            };
            self.selection.select_provider(&id, doc);
            self.dirty = false;
            self.message.clear();
            self.confirm = None;
        }
        self.confirmation(ui, l);
        if save
            && [
                self.selection.provider_field.as_ref(),
                self.selection.model_field.as_ref(),
            ]
            .into_iter()
            .flatten()
            .any(|field| !field.valid())
        {
            self.message = l
                .t(
                    "Correct the highlighted JSON field before saving",
                    "保存前请修正 JSON 字段",
                    "Исправьте JSON перед сохранением",
                )
                .into();
            self.file_error = true;
        } else if save && let Some(doc) = self.document.clone() {
            self.message.clear();
            if self.dirty {
                self.save_defaults_after_models = self.defaults.dirty();
                self.enqueue_file(FileOperation::Save(self.agent.join("models.json"), doc));
            } else {
                self.defaults.save();
            }
        }
        ui.add_enabled_ui(!self.defaults.pending && !self.pending_file, |ui| {
            self.defaults.show(ui, &self.catalog, l)
        });
        self.sdk_catalog(ui, l);
    }

    fn edit(&mut self, ui: &mut Ui, l: Lang) {
        let doc = self.document.as_mut().unwrap();
        let selected = &mut self.selection;
        let mut picked = None;
        let mut preset = None;
        ui.horizontal_wrapped(|ui| {
            let combo = egui::ComboBox::from_id_salt("configured-provider")
                .selected_text(if selected.provider.is_empty() {
                    l.t("Choose provider", "选择供应商", "Выберите провайдера")
                } else {
                    &selected.provider
                })
                .show_ui(ui, |ui| {
                    for id in doc.providers().keys() {
                        let r = ui.selectable_label(id == &selected.provider, id);
                        #[cfg(feature = "qa-input")]
                        target(ui, &r, &format!("Model provider {id}"));
                        if r.clicked() {
                            picked = Some(id.clone());
                        }
                    }
                });
            target(ui, &combo.response, "Models Provider");
            let add = ui.menu_button(
                l.t("Add provider", "添加供应商", "Добавить провайдера"),
                |ui| {
                    for (i, p) in PRESETS.iter().enumerate() {
                        let r = ui.button(&p.label);
                        #[cfg(feature = "qa-input")]
                        target(ui, &r, &format!("Model preset {}", p.label));
                        if r.clicked() {
                            preset = Some(i);
                            ui.close();
                        }
                    }
                },
            );
            target(ui, &add.response, "Models Add provider");
        });
        if let Some(index) = preset {
            let p = &PRESETS[index];
            let mut key = p.key.clone();
            for n in 2.. {
                if !doc.providers().contains_key(&key) {
                    break;
                }
                key = format!("{}-{n}", p.key);
            }
            doc.providers_mut().insert(key.clone(), p.config.clone());
            picked = Some(key);
            self.dirty = true;
        }
        if let Some(id) = picked {
            selected.select_provider(&id, doc);
        }
        let mut rename = false;
        let mut discover = None;
        let Some(provider) = doc.providers_mut().get_mut(&selected.provider) else {
            return;
        };
        let Some(fields) = provider.as_object_mut() else {
            ui.label(l.t(
                "Invalid provider definition",
                "供应商配置格式无效",
                "Неверная конфигурация провайдера",
            ));
            return;
        };
        ui.push_id(&selected.provider, |ui| {
            egui::Grid::new("provider-fields")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label(l.t("Provider ID", "供应商 ID", "ID провайдера"));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut selected.rename).desired_width(145.),
                        );
                        if selected.rename != selected.provider {
                            rename = button(
                                ui,
                                l.t("Rename", "重命名", "Переименовать"),
                                "Models Rename",
                            );
                        }
                    });
                    ui.end_row();
                    self.dirty |= editor::string(
                        ui,
                        fields,
                        "name",
                        l.t("Provider name", "供应商名称", "Имя провайдера"),
                        false,
                        "Model provider name",
                    );
                    self.dirty |= editor::string(
                        ui,
                        fields,
                        "baseUrl",
                        l.t("Base URL", "服务地址", "Адрес API"),
                        false,
                        "Model provider baseUrl",
                    );
                    self.dirty |=
                        editor::string(ui, fields, "api", "API", false, "Model provider API");
                    self.dirty |= editor::string(
                        ui,
                        fields,
                        "apiKey",
                        l.t(
                            "API key or variable",
                            "API 密钥或环境变量",
                            "API-ключ или переменная",
                        ),
                        !selected.reveal_key,
                        "Model provider key",
                    );
                    ui.label("");
                    ui.checkbox(
                        &mut selected.reveal_key,
                        l.t("Show key", "显示密钥", "Показать ключ"),
                    );
                    ui.end_row();
                    self.dirty |= editor::boolean(
                        ui,
                        fields,
                        "authHeader",
                        l.t(
                            "Authorization header",
                            "授权请求头",
                            "Заголовок авторизации",
                        ),
                        l,
                    );
                });
            ui.collapsing(
                l.t(
                    "Advanced provider fields",
                    "供应商高级字段",
                    "Дополнительные параметры провайдера",
                ),
                |ui| {
                    self.dirty |= JsonField::show(
                        &mut selected.provider_field,
                        ui,
                        fields,
                        &["headers", "compat", "oauth", "modelOverrides"],
                        l,
                    );
                },
            );
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!self.pending_query, |ui| {
                    if button(
                        ui,
                        l.t("Fetch model IDs", "获取模型列表", "Получить модели"),
                        "Models Discover",
                    ) {
                        let config = Map::from_iter(
                            ["baseUrl", "apiKey", "authHeader"]
                                .into_iter()
                                .filter_map(|k| fields.get(k).map(|v| (k.into(), v.clone()))),
                        );
                        discover = Some(Query::Discover {
                            provider: selected.provider.clone(),
                            config: Value::Object(config),
                        });
                    }
                });
                if button(
                    ui,
                    l.t("Remove provider", "移除供应商", "Удалить провайдера"),
                    "Models Remove provider",
                ) {
                    self.confirm = Some(Confirm::RemoveProvider(selected.provider.clone()));
                }
            });
        });
        let provider_key = selected.provider.clone();
        if rename {
            match doc.rename(&provider_key, &selected.rename) {
                Ok(key) => {
                    selected.select_provider(&key, doc);
                    self.dirty = true;
                }
                Err(e) => self.message = e.to_string(),
            }
        }
        if let Some(query) = discover {
            self.request(query);
        }
        self.models(ui, l);
    }

    fn models(&mut self, ui: &mut Ui, l: Lang) {
        let selected = &mut self.selection;
        let doc = self.document.as_mut().unwrap();
        let Some(provider) = doc.providers_mut().get_mut(&selected.provider) else {
            return;
        };
        ui.separator();
        let mut insert = None;
        ui.horizontal_wrapped(|ui| {
            let combo = egui::ComboBox::from_id_salt("configured-model")
                .selected_text(if selected.model.is_empty() {
                    l.t("Select model", "选择模型", "Выберите модель")
                } else {
                    &selected.model
                })
                .show_ui(ui, |ui| {
                    for row in provider["models"].as_array().into_iter().flatten() {
                        if let Some(id) = row["id"].as_str() {
                            let r = ui.selectable_label(selected.model == id, id);
                            #[cfg(feature = "qa-input")]
                            target(ui, &r, &format!("Model row {id}"));
                            if r.clicked() {
                                selected.model = id.into();
                                selected.model_field = None;
                            }
                        }
                    }
                });
            target(ui, &combo.response, "Models Model");
            let r = ui.add(
                egui::TextEdit::singleline(&mut selected.add_id)
                    .desired_width(125.)
                    .hint_text("Model ID"),
            );
            target(ui, &r, "Models New model ID");
            if button(
                ui,
                l.t("Add model", "添加模型", "Добавить модель"),
                "Models Add model",
            ) {
                insert = Some(selected.add_id.clone());
            }
            if !selected.remote_ids.is_empty() {
                ui.menu_button(
                    l.t("Remote models", "远程模型", "Удалённые модели"),
                    |ui| {
                        for id in &selected.remote_ids {
                            if ui.button(id).clicked() {
                                insert = Some(id.clone());
                                ui.close();
                            }
                        }
                    },
                );
            }
        });
        let scoped_catalog = self.catalog.iter().find(|p| p.id == selected.provider);
        if let Some(id) = insert {
            let spec = scoped_catalog.and_then(|p| p.models.iter().find(|m| m.id == id.trim()));
            match add_model(provider, &id, spec) {
                Ok(()) => {
                    selected.model = id.trim().into();
                    selected.model_field = None;
                    selected.add_id.clear();
                    self.dirty = true;
                }
                Err(e) => self.message = e.to_string(),
            }
        }
        let Some(fields) = provider
            .get_mut("models")
            .and_then(Value::as_array_mut)
            .and_then(|items| items.iter_mut().find(|r| r["id"] == selected.model))
            .and_then(Value::as_object_mut)
        else {
            return;
        };
        ui.push_id((&selected.provider, &selected.model), |ui| {
            self.dirty |= editor::model(ui, fields, l);
            ui.collapsing(
                l.t(
                    "Advanced model fields",
                    "模型高级字段",
                    "Дополнительные параметры модели",
                ),
                |ui| {
                    self.dirty |= JsonField::show(
                        &mut selected.model_field,
                        ui,
                        fields,
                        &[
                            "baseUrl",
                            "headers",
                            "input",
                            "inputLimits",
                            "thinkingLevelMap",
                            "promptCache",
                            "samplingParams",
                            "samplingParamsByThinkingLevel",
                            "cost",
                            "compat",
                        ],
                        l,
                    );
                },
            );
            if button(
                ui,
                l.t("Remove model", "移除模型", "Удалить модель"),
                "Models Remove model",
            ) {
                self.confirm = Some(Confirm::RemoveModel(
                    selected.provider.clone(),
                    selected.model.clone(),
                ));
            }
        });
    }

    fn confirmation(&mut self, ui: &mut Ui, l: Lang) {
        let Some(confirm) = &self.confirm else { return };
        let caption = match confirm {
            Confirm::RemoveProvider(id) | Confirm::RemoveModel(_, id) => {
                format!("{} {id}?", l.t("Remove", "移除", "Удалить"))
            }
            Confirm::Reload => l
                .t(
                    "Discard edits and reload?",
                    "放弃更改并重新加载？",
                    "Отменить изменения и обновить?",
                )
                .into(),
        };
        let mut accepted = false;
        let mut cancelled = false;
        egui::Modal::new(egui::Id::new("model-confirm")).show(ui.ctx(), |ui| {
            ui.label(caption);
            ui.horizontal(|ui| {
                accepted = button(ui, l.t("Confirm", "确认", "Подтвердить"), "Models Confirm");
                cancelled = button(ui, l.t("Cancel", "取消", "Отмена"), "Models Cancel");
            });
        });
        if cancelled {
            self.confirm = None;
            return;
        }
        if !accepted {
            return;
        }
        let Some(action) = self.confirm.take() else {
            return;
        };
        let Some(doc) = &mut self.document else {
            return;
        };
        match action {
            Confirm::Reload => {
                self.defaults.reload();
                self.load();
            }
            Confirm::RemoveProvider(id) => {
                doc.providers_mut().remove(&id);
                self.selection.select_provider(
                    doc.providers()
                        .keys()
                        .next()
                        .map(String::as_str)
                        .unwrap_or_default(),
                    doc,
                );
                self.dirty = true;
            }
            Confirm::RemoveModel(id, model) => {
                if let Some(rows) = doc
                    .providers_mut()
                    .get_mut(&id)
                    .and_then(|p| p.get_mut("models"))
                    .and_then(Value::as_array_mut)
                {
                    rows.retain(|m| m["id"] != model);
                    self.selection.model = rows
                        .first()
                        .and_then(|m| m["id"].as_str())
                        .unwrap_or_default()
                        .into();
                    self.selection.model_field = None;
                    self.dirty = true;
                }
            }
        }
    }
    fn sdk_catalog(&mut self, ui: &mut Ui, l: Lang) {
        if !self.catalog_message.is_empty() {
            ui.label(&self.catalog_message);
        }
        ui.collapsing(
            l.t("SDK model catalogue", "SDK 模型目录", "Каталог моделей SDK"),
            |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(l.t(
                        "Filter models",
                        "筛选模型",
                        "Фильтр моделей",
                    )));
                    if self.pending_query {
                        ui.spinner();
                    } else if ui.button(l.t("Refresh", "刷新", "Обновить")).clicked() {
                        self.request(Query::Catalog);
                    }
                });
                let filter = self.search.to_lowercase();
                for p in &self.catalog {
                    let all = filter.is_empty()
                        || p.id.to_lowercase().contains(&filter)
                        || p.name.to_lowercase().contains(&filter);
                    let matches = |m: &service::Model| all || m.id.to_lowercase().contains(&filter);
                    let count = if all {
                        p.models.len()
                    } else {
                        p.models.iter().filter(|m| matches(m)).count()
                    };
                    if count == 0 {
                        continue;
                    }
                    let auth = if p.auth.is_empty() {
                        l.t(
                            "No credentials configured",
                            "未配置凭据",
                            "Нет учётных данных",
                        )
                    } else {
                        &p.auth
                    };
                    ui.collapsing(format!("{}  ·  {count}  ·  {auth}", p.name), |ui| {
                        let ids: Vec<_> = p.models.iter().filter(|m| matches(m)).collect();
                        egui::ScrollArea::vertical()
                            .max_height(210.)
                            .id_salt(("models-sdk", &p.id))
                            .show_rows(
                                ui,
                                ui.text_style_height(&egui::TextStyle::Monospace),
                                ids.len(),
                                |ui, range| {
                                    for row in &ids[range] {
                                        ui.monospace(&row.id);
                                    }
                                },
                            );
                    });
                }
            },
        );
    }
}
