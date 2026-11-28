use crate::{app::App, storage, ui::attempt};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Ui};
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    General,
    Appearance,
    Models,
    Tools,
    Resources,
    Usage,
    Adapters,
    Mcp,
    Notifications,
}
#[derive(Default)]
pub struct Preferences {
    pub usage: crate::usage_ui::UsageView,
    pub mcp: crate::mcp_ui::Panel,
    pub section: Section,
    model: ModelForm,
    filter: String,
    document: Option<(PathBuf, String, String)>,
    feedback: String,
}
#[derive(Default)]
pub struct ModelForm {
    pub provider: String,
    pub base_url: String,
    pub api: String,
    pub key: String,
    pub model: String,
    pub name: String,
}
impl ModelForm {
    pub fn save(&self, file: &Path) -> Result<()> {
        let provider = self.provider.trim();
        let model = self.model.trim();
        ensure!(
            !provider.is_empty() && !provider.chars().any(char::is_control),
            "Provider ID is required"
        );
        ensure!(
            !model.is_empty() && !model.chars().any(char::is_control),
            "Model ID is required"
        );
        let u = url::Url::parse(self.base_url.trim()).context("Enter a complete endpoint URL")?;
        ensure!(
            matches!(u.scheme(), "http" | "https") && u.host_str().is_some(),
            "Use an HTTP or HTTPS endpoint"
        );
        let api = if self.api.is_empty() {
            "openai-completions"
        } else {
            self.api.trim()
        };
        storage::try_edit_object(file, |root| {
            let providers = root
                .entry("providers")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .context("providers must be an object")?;
            let p = providers
                .entry(provider)
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .context("Invalid provider definition")?;
            p.insert("baseUrl".into(), json!(self.base_url.trim()));
            p.insert("api".into(), json!(api));
            if !self.key.is_empty() {
                p.insert("apiKey".into(), json!(self.key.trim()));
            }
            let models = p
                .entry("models")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .context("models must be an array")?;
            if let Some(entry) = models.iter_mut().find(|v| v["id"] == model) {
                if !self.name.trim().is_empty() {
                    entry
                        .as_object_mut()
                        .context("Invalid model")?
                        .insert("name".into(), json!(self.name.trim()));
                }
            } else {
                let mut m = Map::new();
                m.insert("id".into(), json!(model));
                if !self.name.trim().is_empty() {
                    m.insert("name".into(), json!(self.name.trim()));
                }
                models.push(Value::Object(m));
            }
            Ok(())
        })?;
        Ok(())
    }
}
impl App {
    pub fn preferences_contents(&mut self, ui: &mut Ui, ctx: &egui::Context) -> bool {
        let l = self.lang;
        let mut choose = None;
        ui.horizontal_wrapped(|ui| {
            for (s, title) in [
                (Section::General, l.t("General", "常规", "Общие")),
                (Section::Appearance, l.t("Appearance", "外观", "Оформление")),
                (Section::Models, l.t("Models", "模型", "Модели")),
                (Section::Tools, l.t("Tools", "工具", "Инструменты")),
                (
                    Section::Resources,
                    l.t("Skills & prompts", "技能和提示词", "Навыки и шаблоны"),
                ),
                (Section::Mcp, "MCP"),
                (Section::Notifications, l.t("Alerts", "提醒", "Оповещения")),
                (Section::Adapters, l.t("Adapters", "扩展适配器", "Адаптеры")),
                (Section::Usage, l.t("Usage", "用量", "Использование")),
            ] {
                if ui
                    .selectable_label(self.preferences.section == s, title)
                    .clicked()
                {
                    choose = Some(s);
                }
            }
        });
        if let Some(s) = choose {
            if s != Section::Appearance && self.themes.close() {
                self.apply_style(ctx);
            }
            self.preferences.section = s;
            self.preferences.feedback.clear();
            let cmd = match s {
                Section::Models => "get_available_models",
                Section::Tools => "desktop_tools",
                Section::Resources => "desktop_resources",
                Section::Usage => {
                    self.refresh_usage(ctx);
                    ""
                }
                Section::Adapters => {
                    self.reload_adapters();
                    ""
                }
                Section::Mcp => {
                    self.load_mcp(ctx, true);
                    ""
                }
                Section::General | Section::Notifications | Section::Appearance => "",
            };
            if !cmd.is_empty() && self.selected.is_some() {
                attempt!(self, self.command(json!({"type":cmd}), ctx));
            }
        }
        ui.separator();
        match self.preferences.section {
            Section::General => return true,
            Section::Appearance => self.theme_settings(ui, ctx),
            Section::Models => self.model_preferences(ui, ctx),
            Section::Mcp => self.mcp_ui(ui, ctx),
            Section::Notifications => self.notification_settings(ui, ctx),
            Section::Tools => self.tool_preferences(ui, ctx),
            Section::Resources => self.resource_preferences(ui, ctx),
            Section::Usage => self.usage_ui(ui, ctx),
            Section::Adapters => {
                if ui
                    .small_button(l.t("Reload adapters", "重载适配器", "Обновить адаптеры"))
                    .clicked()
                {
                    self.reload_adapters();
                }
                egui::ScrollArea::vertical()
                    .id_salt("adapter-catalog")
                    .max_height(450.)
                    .show(ui, |ui| {
                        for a in &self.adapters.items {
                            ui.push_id(a.id(), |ui| {
                                ui.collapsing(a.label(l, "displayName"), |ui| {
                                    ui.label(a.label(l, "description"));
                                    ui.monospace(a.id());
                                    if let Some(p) = &a.source {
                                        ui.small(p.display().to_string());
                                    }
                                    let note = a.data["config"]["i18n"][l.code()]["note"]
                                        .as_str()
                                        .or_else(|| a.data["config"]["note"].as_str());
                                    if let Some(s) = note {
                                        ui.label(s);
                                    }
                                    for cmd in a.data["match"]["commands"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .filter_map(|v| v.as_str())
                                    {
                                        if ui.small_button(cmd).clicked() {
                                            if let Some(i) = self.selected {
                                                self.chats[i].draft = cmd.into();
                                                self.settings = false;
                                                self.editor_focus = true;
                                            }
                                        }
                                    }
                                })
                            });
                        }
                        for error in &self.adapters.errors {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                    });
            }
        }
        if !self.preferences.feedback.is_empty() {
            ui.label(&self.preferences.feedback);
        }
        false
    }
    fn model_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let l = self.lang;
        let mut picked = None;
        if let Some(i) = self.selected {
            ui.label(l.t(
                "Default model for new sessions",
                "新会话默认模型",
                "Модель для новых сеансов",
            ));
            ui.add(
                egui::TextEdit::singleline(&mut self.preferences.filter).hint_text(l.t(
                    "Filter models",
                    "筛选模型",
                    "Фильтр",
                )),
            );
            egui::ScrollArea::vertical()
                .id_salt("model-prefs-list")
                .max_height(160.)
                .show(ui, |ui| {
                    let filter = self.preferences.filter.to_lowercase();
                    for (provider, id) in &self.chats[i].models {
                        let name = format!("{provider}/{id}");
                        if !name.to_lowercase().contains(&filter) {
                            continue;
                        }
                        if ui.button(name).clicked() {
                            picked = Some((provider.clone(), id.clone()));
                        }
                    }
                });
        }
        if let Some((p, id)) = picked {
            attempt!(
                self,
                self.command(
                    json!({"type":"desktop_defaults","provider":p,"modelId":id}),
                    ctx
                )
            );
        }
        ui.separator();
        ui.strong(l.t("Custom provider", "自定义供应商", "Настраиваемый провайдер"));
        let form = &mut self.preferences.model;
        egui::Grid::new("model-fields")
            .num_columns(2)
            .show(ui, |ui| {
                for (label, field) in [
                    (
                        l.t("Provider ID", "供应商 ID", "ID провайдера"),
                        &mut form.provider,
                    ),
                    (l.t("Base URL", "服务地址", "Адрес"), &mut form.base_url),
                    (l.t("Model ID", "模型 ID", "ID модели"), &mut form.model),
                    (l.t("Display name", "显示名称", "Название"), &mut form.name),
                ] {
                    ui.label(label);
                    ui.text_edit_singleline(field);
                    ui.end_row();
                }
                ui.label("API");
                egui::ComboBox::from_id_salt("model-api")
                    .selected_text(if form.api.is_empty() {
                        "openai-completions"
                    } else {
                        &form.api
                    })
                    .show_ui(ui, |ui| {
                        for api in [
                            "openai-completions",
                            "openai-responses",
                            "anthropic-messages",
                            "google-generative-ai",
                            "mistral-conversations",
                        ] {
                            ui.selectable_value(&mut form.api, api.into(), api);
                        }
                    });
                ui.end_row();
                ui.label(l.t(
                    "API key / environment variable",
                    "API 密钥或环境变量",
                    "Ключ API / переменная",
                ));
                ui.add(egui::TextEdit::singleline(&mut form.key).password(true));
                ui.end_row();
            });
        if ui
            .button(l.t(
                "Save provider and model",
                "保存供应商和模型",
                "Сохранить провайдера и модель",
            ))
            .clicked()
        {
            match form.save(&self.paths.agent.join("models.json")) {
                Ok(()) => {
                    form.key.clear();
                    self.preferences.feedback = l.t("Saved", "已保存", "Сохранено").into();
                    if let Some(i) = self.selected {
                        if !self.chats[i].busy {
                            attempt!(self, self.command(json!({"type":"desktop_reload"}), ctx));
                        }
                    }
                }
                Err(e) => self.preferences.feedback = e.to_string(),
            }
        }
    }
    fn tool_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let Some(i) = self.selected else { return };
        let t = &self.chats[i].tools;
        let mut active: Vec<String> = t["active"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_owned))
            .collect();
        let mut changed = false;
        egui::ScrollArea::vertical()
            .max_height(440.)
            .show(ui, |ui| {
                for tool in t["all"].as_array().into_iter().flatten() {
                    let Some(name) = tool["name"].as_str() else {
                        continue;
                    };
                    let mut checked = active.iter().any(|s| s == name);
                    if ui
                        .checkbox(&mut checked, name)
                        .on_hover_text(tool["description"].as_str().unwrap_or(""))
                        .changed()
                    {
                        changed = true;
                        if checked {
                            active.push(name.into());
                        } else {
                            active.retain(|n| n != name);
                        }
                    }
                }
            });
        if changed {
            attempt!(
                self,
                self.command(json!({"type":"desktop_set_tools","names":active}), ctx)
            );
        }
    }
    fn resource_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let Some(i) = self.selected else { return };
        let l = self.lang;
        let r = &self.chats[i].resources;
        let mut add = None;
        let mut edit = None;
        egui::ScrollArea::vertical()
            .max_height(260.)
            .show(ui, |ui| {
                for (key, prefix) in [("skills", "/skill:"), ("prompts", "/")] {
                    for entry in r[key][key].as_array().into_iter().flatten() {
                        let Some(name) = entry["name"].as_str() else {
                            continue;
                        };
                        ui.horizontal(|ui| {
                            if ui
                                .button(format!("{prefix}{name}"))
                                .on_hover_text(entry["description"].as_str().unwrap_or(""))
                                .clicked()
                            {
                                add = Some(format!("{prefix}{name} "));
                            }
                            if let Some(file) = entry["filePath"].as_str() {
                                if ui.small_button(l.t("Edit", "编辑", "Изменить")).clicked()
                                {
                                    edit = Some(PathBuf::from(file));
                                }
                            }
                        });
                    }
                }
            });
        if let Some(cmd) = add {
            self.chats[i].draft.push_str(&cmd);
            self.settings = false;
            self.editor_focus = true;
        }
        if let Some(path) = edit {
            match fs::read_to_string(&path) {
                Ok(original) => {
                    self.preferences.document = Some((path, original.clone(), original))
                }
                Err(e) => self.preferences.feedback = e.to_string(),
            }
        }
        let mut save = false;
        if let Some((path, _, text)) = &mut self.preferences.document {
            ui.label(path.display().to_string());
            ui.add(
                egui::TextEdit::multiline(text)
                    .code_editor()
                    .desired_rows(10)
                    .desired_width(f32::INFINITY),
            );
            save = ui
                .button(l.t("Save file", "保存文件", "Сохранить файл"))
                .clicked();
        }
        if save {
            if let Some((path, original, text)) = &mut self.preferences.document {
                match save_text(path, original, text) {
                    Ok(()) => {
                        original.clone_from(text);
                        self.preferences.feedback = l.t("Saved", "已保存", "Сохранено").into();
                        attempt!(self, self.command(json!({"type":"desktop_reload"}), ctx));
                    }
                    Err(e) => self.preferences.feedback = e.to_string(),
                }
            }
        }
        if ui
            .button(l.t("Reload resources", "重新加载资源", "Обновить ресурсы"))
            .clicked()
        {
            attempt!(self, self.command(json!({"type":"desktop_reload"}), ctx));
        }
    }
}
fn save_text(path: &Path, previous: &str, text: &str) -> Result<()> {
    let dest = fs::canonicalize(path)?;
    ensure!(
        fs::read_to_string(&dest)? == previous,
        "File changed on disk; reopen it to review changes"
    );
    let mut tmp = tempfile::NamedTempFile::new_in(dest.parent().context("Missing parent")?)?;
    tmp.as_file()
        .set_permissions(fs::metadata(&dest)?.permissions())?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&dest)?;
    Ok(())
}
