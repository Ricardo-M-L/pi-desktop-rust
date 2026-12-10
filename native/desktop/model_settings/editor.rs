use crate::app::Lang;
use eframe::egui::{self, Ui};
use serde_json::{Map, Value, json};

pub fn string(
    ui: &mut Ui,
    fields: &mut Map<String, Value>,
    key: &str,
    label: &str,
    password: bool,
    target_name: &str,
) -> bool {
    let mut text = fields
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    ui.label(label);
    let response = ui.add(
        egui::TextEdit::singleline(&mut text)
            .id_salt(key)
            .password(password),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, ui.is_enabled(), label)
    });
    super::target(ui, &response, target_name);
    ui.end_row();
    if response.changed() {
        if text.is_empty() {
            fields.remove(key);
        } else {
            fields.insert(key.to_owned(), Value::String(text));
        }
    }
    response.changed()
}

pub fn boolean(
    ui: &mut Ui,
    fields: &mut Map<String, Value>,
    key: &str,
    label: &str,
    l: Lang,
) -> bool {
    let original = fields.get(key).and_then(Value::as_bool);
    let mut value = original;
    ui.label(label);
    let name = |v| match v {
        Some(true) if key == "authHeader" => l.t("Always send", "总是发送", ""),
        Some(false) if key == "authHeader" => l.t("Never send", "不发送", ""),
        None if key == "authHeader" => l.t("Provider default", "使用供应商默认值", ""),
        Some(true) => l.t("On", "开", "Вкл"),
        Some(false) => l.t("Off", "关", "Выкл"),
        None => l.t("Default", "默认", "По умолчанию"),
    };
    egui::ComboBox::from_id_salt(key)
        .selected_text(name(original))
        .show_ui(ui, |ui| {
            for v in [None, Some(true), Some(false)] {
                ui.selectable_value(&mut value, v, name(v));
            }
        });
    ui.end_row();
    if value == original {
        return false;
    }
    if let Some(v) = value {
        fields.insert(key.into(), v.into());
    } else {
        fields.remove(key);
    }
    true
}

fn number(
    ui: &mut Ui,
    fields: &mut Map<String, Value>,
    key: &str,
    label: &str,
    integer: bool,
    l: Lang,
) -> bool {
    ui.label(label);
    let mut text = fields
        .get(key)
        .and_then(Value::as_number)
        .map(ToString::to_string)
        .unwrap_or_default();
    let id = ui.make_persistent_id(("model-number", key));
    if let Some(buffer) = ui.data(|d| d.get_temp::<String>(id)) {
        text = buffer;
    }
    let mut changed = false;
    let response = ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(id)
            .desired_width(112.)
            .hint_text(l.t("Default", "默认", "По умолчанию")),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, ui.is_enabled(), label)
    });
    if key == "contextWindow" {
        super::target(ui, &response, "Model contextWindow");
    }
    if key == "maxTokens" {
        super::target(ui, &response, "Model maxTokens");
    }
    if response.changed() {
        if text.trim().is_empty() {
            changed = fields.remove(key).is_some();
        } else if let Some(n) = if integer {
            text.trim().parse::<u64>().ok().map(Into::into)
        } else {
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| *v >= 0.)
                .and_then(serde_json::Number::from_f64)
        } {
            fields.insert(key.into(), Value::Number(n));
            changed = true;
        }
    }
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else if response.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    ui.end_row();
    changed
}

pub fn model(ui: &mut Ui, fields: &mut Map<String, Value>, l: Lang) -> bool {
    let mut dirty = false;
    egui::Grid::new("model-entry-fields")
        .num_columns(2)
        .show(ui, |ui| {
            dirty |= string(
                ui,
                fields,
                "name",
                l.t("Model display name", "模型显示名称", "Название модели"),
                false,
                "Model display name",
            );
            dirty |= string(
                ui,
                fields,
                "api",
                l.t("Model API override", "覆盖模型 API", "API модели"),
                false,
                "Model API override",
            );
            dirty |= boolean(
                ui,
                fields,
                "reasoning",
                l.t("Reasoning", "推理", "Рассуждения"),
                l,
            );
            dirty |= number(
                ui,
                fields,
                "contextWindow",
                l.t("Context window", "上下文窗口", "Окно контекста"),
                true,
                l,
            );
            dirty |= number(
                ui,
                fields,
                "maxTokens",
                l.t(
                    "Maximum output tokens",
                    "最大输出 Token",
                    "Макс. токенов вывода",
                ),
                true,
                l,
            );
            ui.label(l.t("Image input", "图片输入", "Изображения"));
            let mut enabled = fields
                .get("input")
                .and_then(Value::as_array)
                .is_some_and(|v| v.iter().any(|s| s == "image"));
            if ui.checkbox(&mut enabled, "").changed() {
                let input = fields.entry("input").or_insert_with(|| json!(["text"]));
                if let Some(values) = input.as_array_mut() {
                    values.retain(|v| v != "image");
                    if enabled {
                        values.push("image".into());
                    }
                    dirty = true;
                }
            }
            ui.end_row();
        });
    ui.collapsing(
        l.t(
            "Token pricing per million",
            "每百万 Token 的定价",
            "Стоимость миллиона токенов",
        ),
        |ui| {
            let mut cost = fields
                .get("cost")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut updated = false;
            egui::Grid::new("model-cost-fields").show(ui, |ui| {
                for (key, label) in [
                    ("input", l.t("Input", "输入", "Ввод")),
                    ("output", l.t("Output", "输出", "Вывод")),
                    ("cacheRead", l.t("Cache read", "缓存读取", "Чтение кэша")),
                    ("cacheWrite", l.t("Cache write", "缓存写入", "Запись кэша")),
                ] {
                    updated |= number(ui, &mut cost, key, label, false, l);
                }
            });
            if updated {
                if cost.is_empty() {
                    fields.remove("cost");
                } else {
                    fields.insert("cost".into(), Value::Object(cost));
                }
                dirty = true;
            }
        },
    );
    dirty
}

pub struct JsonField {
    pub key: String,
    pub text: String,
    error: String,
}
impl JsonField {
    pub fn valid(&self) -> bool {
        self.error.is_empty()
    }
    pub fn show(
        slot: &mut Option<Self>,
        ui: &mut Ui,
        fields: &mut Map<String, Value>,
        keys: &[&str],
        l: Lang,
    ) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            for &key in keys {
                if ui
                    .selectable_label(slot.as_ref().is_some_and(|s| s.key == key), key)
                    .clicked()
                {
                    *slot = Some(Self {
                        key: key.to_owned(),
                        text: fields
                            .get(key)
                            .and_then(|v| serde_json::to_string_pretty(v).ok())
                            .unwrap_or_default(),
                        error: String::new(),
                    });
                }
            }
        });
        if let Some(form) = slot {
            let input = ui.add(
                egui::TextEdit::multiline(&mut form.text)
                    .code_editor()
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            if input.changed() {
                if form.text.trim().is_empty() {
                    fields.remove(&form.key);
                    form.error.clear();
                } else {
                    match serde_json::from_str::<Value>(&form.text) {
                        Ok(v) => {
                            fields.insert(form.key.clone(), v);
                            form.error.clear();
                        }
                        Err(e) => {
                            form.error = format!("Invalid JSON ({}, {})", e.line(), e.column())
                        }
                    }
                }
                changed = true;
            }
            if !form.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &form.error);
            }
            if ui
                .button(l.t("Close field", "关闭字段", "Закрыть поле"))
                .clicked()
                && form.error.is_empty()
            {
                *slot = None;
            }
        }
        changed
    }
}
