mod right_panels;
use crate::{app::App, ui::attempt};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Ui};
use serde_json::json;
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
    RightPanels,
    Models,
    Voice,
    Tools,
    Resources,
    Usage,
    Adapters,
    Mcp,
    Notifications,
}
#[derive(Default)]
pub struct Preferences {
    pub adapter: Option<crate::adapters::panel::ConfigPanel>,
    pub usage: crate::usage_ui::UsageView,
    pub mcp: crate::mcp_ui::Panel,
    pub section: Section,
    pub(crate) panels: right_panels::State,
    pub(crate) voice: crate::voice::Voice,
    pub models: crate::model_settings::Panel,
    document: Option<(PathBuf, String, String)>,
    feedback: String,
}
impl App {
    pub fn preferences_contents(&mut self, ui: &mut Ui, ctx: &egui::Context) -> bool {
        let l = self.lang;
        let mut choose = None;
        ui.horizontal_wrapped(|ui| {
            for (s, title) in [
                (Section::General, l.t("General", "常规", "Общие")),
                (Section::Appearance, l.t("Appearance", "外观", "Оформление")),
                (Section::RightPanels, l.t("Right panels", "右侧面板", "Правые панели")),
                (Section::Models, l.t("Models", "模型", "Модели")),
                (Section::Voice, l.t("Voice", "语音", "Голос")),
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
                let response = ui.selectable_label(self.preferences.section == s, title);
                #[cfg(feature = "qa-input")]
                if s == Section::RightPanels { crate::qa_input::target_widget(ui, &response, "Settings Right panels"); }
                #[cfg(feature = "qa-input")]
                if s == Section::Appearance {crate::qa_input::target_widget(ui, &response, "Settings Appearance");}
                if s == Section::Voice { crate::model_settings::target(ui, &response, "Settings Voice"); }
                if s == Section::Models {
                    crate::model_settings::target(ui, &response, "Settings Models");
                }
                if response.clicked() {
                    choose = Some(s);
                }
            }
        });
        if let Some(s) = choose {
            if s != Section::Adapters {
                self.preferences.adapter = None;
            }
            if s != Section::Appearance && self.themes.close() {
                self.apply_style(ctx);
            }
            self.preferences.section = s;
            self.preferences.feedback.clear();
            let cmd = match s {
                Section::Models | Section::Voice | Section::RightPanels => "",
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
            Section::RightPanels => self.panel_preferences(ui),
            Section::Appearance => self.theme_settings(ui, ctx),
            Section::Voice => self.voice_settings(ui, ctx),
            Section::Models => self.model_preferences(ui, ctx),
            Section::Mcp => self.mcp_ui(ui, ctx),
            Section::Notifications => self.notification_settings(ui, ctx),
            Section::Tools => self.tool_preferences(ui, ctx),
            Section::Resources => self.resource_preferences(ui, ctx),
            Section::Usage => self.usage_ui(ui, ctx),
            Section::Adapters => {
                if let Some(panel) = &mut self.preferences.adapter {
                    if panel.show(ui, l, &self.paths) {
                        self.preferences.adapter = None;
                    } else if let Some(id) = panel.reload_action.take() {
                        self.run_adapter_reload(id);
                    }
                    return false;
                }
                let mut configure = None;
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
                                    if a.data["config"].is_object()
                                        && ui.button(l.t("Configure", "配置", "Настроить")).clicked()
                                    {
                                        configure = Some(a.clone());
                                    }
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
                if let Some(adapter) = configure {
                    let workspace = self.project.as_deref().unwrap_or_else(|| Path::new(""));
                    self.preferences.adapter = Some(crate::adapters::panel::ConfigPanel::open(
                        adapter, &self.paths, workspace,
                    ));
                }
            }
        }
        if !self.preferences.feedback.is_empty() {
            ui.label(&self.preferences.feedback);
        }
        false
    }
    fn model_preferences(&mut self, ui: &mut Ui, _ctx: &egui::Context) {
        self.preferences
            .models
            .show(ui, &self.paths.agent, &self.paths.desktop, self.lang);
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
