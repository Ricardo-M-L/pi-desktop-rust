use super::service::Query;
use super::{Confirm, JsonField, Panel, button, document, editor, service, target};
use crate::app::Lang;
use eframe::egui::{self, Ui};
use serde_json::Value;

impl Panel {
    pub(super) fn models(&mut self, ui: &mut Ui, l: Lang) {
        let selected = &mut self.selection;
        let doc = self.document.as_mut().unwrap();
        let Some(provider) = doc.providers_mut().get_mut(&selected.provider) else {
            return;
        };
        ui.separator();
        ui.strong(l.t("Models", "模型列表", ""));
        let mut insert = None;
        let mut bulk = false;
        let mut manual_ids = Vec::new();
        let mut fill = false;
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
        });
        ui.horizontal_wrapped(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut selected.add_id)
                    .desired_width(125.)
                    .hint_text("Model ID"),
            );
            target(ui, &r, "Models New model ID");
            if r.changed() { selected.invalid_model_id = false; }
            let add = ui.add_enabled(!selected.add_id.trim().is_empty(),
                egui::Button::new(l.t("Add model", "添加模型", "")));
            target(ui, &add, "Models Add model");
            if add.clicked() {
                insert = Some(selected.add_id.clone());
            }
            let existing = provider["models"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let base = provider["baseUrl"].as_str().unwrap_or("");
            let suggest = ui.button(l.t("Find models", "查找模型", "Поиск моделей"));
            egui::Popup::menu(&suggest)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    let input = ui.add(egui::TextEdit::singleline(&mut selected.add_id).hint_text(
                        l.t(
                            "Search by ID or name",
                            "按 ID 或名称搜索",
                            "Поиск по ID или имени",
                        ),
                    ));
                    target(ui, &input, "Models suggestion filter");
                    if selected.suggestion_key.as_ref().is_none_or(|(q, u, n)| {
                        q != &selected.add_id || u != base || *n != existing.len()
                    }) {
                        selected.suggestions = self.upstream.suggestions(
                            &selected.add_id,
                            &selected.provider,
                            base,
                            &selected.remote_ids,
                            &self.catalog,
                            existing,
                        );
                        selected.suggestion_key =
                            Some((selected.add_id.clone(), base.into(), existing.len()));
                    }
                    egui::ScrollArea::vertical()
                        .max_height(220.)
                        .show(ui, |ui| {
                            for m in &selected.suggestions {
                                let r = ui
                                    .add_enabled(!m.added, egui::Button::selectable(false, &m.id));
                                #[cfg(feature = "qa-input")]
                                target(ui, &r, &format!("Models suggestion {}", m.id));
                                let clicked = r.clicked();
                                r.on_hover_ui(|ui| {
                                    ui.label(&m.name);
                                    ui.label(&m.source);
                                    if let Some(n) = m.context {
                                        ui.label(format!("contextWindow · {n}"));
                                    }
                                    if let Some(n) = m.output {
                                        ui.label(format!("maxTokens · {n}"));
                                    }
                                });
                                if clicked {
                                    insert = Some(m.id.clone());
                                    ui.close();
                                }
                            }
                        });
                });
            target(ui, &suggest, "Models find");
            if !selected.remote_ids.is_empty() {
                ui.menu_button(
                    l.t("Remote models", "远程模型", "Удалённые модели"),
                    |ui| {
                        if ui
                            .button(l.t(
                                "Add all new models",
                                "添加所有新模型",
                                "Добавить все новые модели",
                            ))
                            .clicked()
                        {
                            bulk = true;
                            ui.close();
                        }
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
        if selected.invalid_model_id {
            ui.colored_label(ui.visuals().warn_fg_color, l.t("Enter a valid model ID.", "请输入有效的模型 ID。", ""));
        }
        let batch_section = ui.collapsing(
            l.t(
                "Add multiple model IDs",
                "批量添加模型 ID",
                "Добавить несколько ID",
            ),
            |ui| {
                let r = ui.add(
                    egui::TextEdit::multiline(&mut selected.batch)
                        .desired_rows(2)
                        .hint_text(l.t(
                            "One ID per line, or separate with commas",
                            "每行一个 ID，或用逗号分隔",
                            "По одному ID в строке или через запятую",
                        )),
                );
                target(ui, &r, "Models batch IDs");
                let submit = button(
                    ui,
                    l.t("Add models", "添加模型", "Добавить модели"),
                    "Models add batch",
                ) || (r.has_focus()
                    && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)));
                if submit {
                    manual_ids = document::manual_ids(
                        &selected.batch,
                        provider["models"]
                            .as_array()
                            .map(Vec::as_slice)
                            .unwrap_or(&[]),
                    );
                    if manual_ids.is_empty() {
                        self.message = l
                            .t(
                                "Enter a new, valid model ID",
                                "请输入有效且尚未添加的模型 ID",
                                "Введите новый допустимый ID",
                            )
                            .into();
                    } else {
                        selected.batch.clear();
                    }
                }
            },
        );
        target(ui, &batch_section.header_response, "Models batch");
        let base_url = provider["baseUrl"].as_str().unwrap_or_default().to_owned();
        if !self.upstream.snapshot.models.is_empty() {
            fill = button(
                ui,
                l.t(
                    "Fill missing specifications",
                    "补全缺失参数",
                    "Заполнить недостающие параметры",
                ),
                "Models fill missing",
            );
        }
        if fill && let Some(models) = provider.get_mut("models").and_then(Value::as_array_mut) {
            for row in models.iter_mut().filter_map(Value::as_object_mut) {
                if let Some(spec) = row
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| self.upstream.resolve(id, &selected.provider, &base_url))
                {
                    self.dirty |= spec.fill(row, false);
                }
            }
        }
        let additions = if bulk {
            let existing: std::collections::HashSet<_> = provider["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["id"].as_str())
                .collect();
            selected
                .remote_ids
                .iter()
                .filter(|id| !existing.contains(id.as_str()))
                .cloned()
                .collect()
        } else {
            if let Some(id) = insert {
                let clean: String = id.chars().filter(|c| !c.is_whitespace()).collect();
                if document::valid_manual_id(&clean)
                    || selected.remote_ids.contains(&id)
                    || selected.suggestions.iter().any(|s| s.id == id)
                {
                    manual_ids.push(if selected.remote_ids.contains(&id) {
                        id
                    } else {
                        clean
                    });
                } else {
                    selected.invalid_model_id = true;
                }
            }
            manual_ids
        };
        for id in additions {
            let spec = self.upstream.resolve(&id, &selected.provider, &base_url);
            match document::add_model(provider, &id, spec) {
                Ok(()) => {
                    selected.model = id.trim().into();
                    selected.model_field = None;
                    selected.add_id.clear();
                    selected.invalid_model_id = false;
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
        if let Some(spec) = self
            .upstream
            .resolve(&selected.model, &selected.provider, &base_url)
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} · {}", spec.provider_name, spec.name));
                if button(
                    ui,
                    l.t(
                        "Apply upstream specifications",
                        "应用上游参数",
                        "Применить параметры каталога",
                    ),
                    "Models apply upstream",
                ) {
                    self.dirty |= spec.fill(fields, true);
                }
            });
        }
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

    pub(super) fn sdk_catalog(&mut self, ui: &mut Ui, l: Lang) {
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
