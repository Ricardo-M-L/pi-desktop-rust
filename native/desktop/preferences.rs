mod right_panels;
pub(crate) mod workers;
mod resource_editor;
mod extension_installer;
pub(crate) use extension_installer::Live as LiveExtensions;
mod resources;
mod pi_tools;
pub(crate) use pi_tools::LivePiSettings;
mod skills;
mod skill_transfer;
mod prompt_sources;
mod shell;
mod prompt_inventory;
use crate::{app::App, ui::attempt};
use eframe::egui::{self, Ui};
use serde_json::json;

pub(crate) fn settings_group(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    let palette = crate::theme::current(ui.ctx());
    egui::Frame::new()
        .fill(palette.surface)
        .stroke(egui::Stroke::new(1.0_f32, palette.border))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            draw(ui);
        });
}

pub(crate) fn settings_row(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    if ui.available_width() < 340. {
        ui.label(label);
        ui.horizontal_wrapped(control);
    } else {
        ui.columns(2, |cols| {
            cols[0].allocate_ui_with_layout(egui::vec2(cols[0].available_width(), 28.),
                egui::Layout::left_to_right(egui::Align::Center), |ui| { ui.label(label); });
            cols[1].horizontal_wrapped(control);
        });
    }
}

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    General,
    Appearance,
    RightPanels,
    Models,
    Routing,
    Voice,
    Runtime,
    Tools,
    Skills,
    Prompts,
    Extensions,
    Usage,
    Adapters,
    Mcp,
    Notifications,
    Mobile,
}
#[derive(Default)]
pub struct Preferences {
    pub adapter: Option<crate::adapters::panel::ConfigPanel>,
    installer: extension_installer::Panel,
    pub usage: crate::usage_ui::UsageView,
    pub mcp: crate::mcp_ui::Panel,
    pub section: Section,
    pub(crate) panels: right_panels::State,
    pub(crate) worker_draft: Option<workers::Draft>,
    pub(crate) runtime: crate::wsl::Panel,
    pub(crate) pi_tools: pi_tools::Panel,
    pub(crate) mobile: crate::mobile::Page,
    pub(crate) voice: crate::voice::Voice,
    pub models: crate::model_settings::Panel,
    pub(crate) routing: crate::model_routing::Panel,
    skills: skills::State,
    skill_save: Option<skills::Pending>,
    document: Option<resource_editor::Document>,
    system_preview: Option<String>,
    resource_scope: Option<(Section, PathBuf)>,
    prompt_inventory: prompt_inventory::Inventory,
    pub(crate) search: String,
    feedback: String,
}
impl App {
    pub(crate) fn invalidate_extension_inventory(&mut self) {
        self.preferences.installer.refresh();
    }

    pub(crate) fn poll_extension_install(&mut self) {
        let Some((id, installed)) = self.preferences.installer.poll() else { return };
        let mut reloads = Vec::new();
        for chat in &mut self.chats {
            if chat.worker.is_some() && installed.covers(&self.paths.agent, Some(&chat.root)) {
                if chat.busy || chat.adapter_reload.is_some() {
                    chat.reload_models_when_idle = true;
                } else {
                    match chat.request_adapter_reload() {
                        Ok(reply) => reloads.push(reply),
                        Err(err) => chat.notice = err.to_string(),
                    }
                }
            }
        }
        self.preferences.installer.wait_for_sessions(id, reloads);
        if installed.covers(&self.paths.agent, self.project.as_deref()) {
            self.reload_adapters();
        }
    }

    fn choose_settings_section(&mut self, s: Section, ctx: &egui::Context) {
        if s != Section::Adapters {
            self.preferences.adapter = None;
        }
        if s != Section::Appearance && self.themes.close() {
            self.apply_style(ctx);
        }
        if s == Section::Runtime {
            self.preferences.pi_tools.revisit();
            if let Some(chat) = self.selected.and_then(|i| self.chats.get_mut(i)) {
                chat.pi_settings = Default::default();
            }
        }
        self.preferences.section = s;
        self.preferences.feedback.clear();
        let cmd = match s {
            Section::Mobile | Section::Models | Section::Routing | Section::Voice | Section::Runtime | Section::RightPanels => "",
            Section::Tools => "desktop_tools",
            Section::Skills | Section::Prompts => {
                if self.selected.is_some() {
                    attempt!(self, self.load_resource_settings(s, ctx));
                }
                ""
            }
            Section::Usage => {
                self.refresh_usage(ctx);
                ""
            }
            Section::Adapters | Section::Extensions => {
                self.reload_adapters();
                if s == Section::Extensions && let Some(worker) = self.selected.and_then(|i| self.chats.get_mut(i)).and_then(|chat| chat.worker.as_mut()) {
                    worker.invalidate_extension_state();
                }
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

    pub fn preferences_contents(&mut self, ui: &mut Ui, ctx: &egui::Context) -> bool {
        let l = self.lang;
        match self.preferences.section {
            Section::General => return true,
            Section::RightPanels => self.panel_preferences(ui),
            Section::Appearance => self.theme_settings(ui, ctx),
            Section::Runtime => {
                if self.preferences.pi_tools.loading_document(ctx, &self.paths) {
                    ui.weak(self.lang.t("Loading…", "正在加载…", "Загрузка…"));
                    return false;
                }
                let chat = self.selected.and_then(|i| self.chats.get(i));
                self.preferences.pi_tools.environment(
                    ui, self.lang, &self.paths,
                    chat.map(|chat| chat.root.as_path()).or(self.project.as_deref()),
                    chat.map(|chat| &chat.pi_settings),
                );
                self.worker_settings(ui);
                ui.separator();
                let (active, models) = self.selected.and_then(|i| self.chats.get_mut(i)).map(|chat| {
                    let active = chat.worker.as_mut().map(|worker| {
                        chat.pi_settings.request(worker);
                        &mut chat.pi_settings
                    });
                    (active, chat.models.as_slice())
                }).unwrap_or((None, &[]));
                self.preferences.pi_tools.show(ui, self.lang, &self.paths, active, models);
                if crate::wsl::enabled_platform() {
                    self.runtime_settings(ui, ctx);
                }
            }
            Section::Mobile => self.mobile_settings(ui, ctx),
            Section::Voice => self.voice_settings(ui, ctx),
            Section::Models => self.model_preferences(ui, ctx),
            Section::Routing => self.preferences.routing.show(ui, self.lang, &self.paths),
            Section::Mcp => self.mcp_ui(ui, ctx),
            Section::Notifications => self.notification_settings(ui, ctx),
            Section::Tools => self.tool_preferences(ui, ctx),
            Section::Skills | Section::Prompts => self.resource_preferences(ui, ctx),
            Section::Usage => self.usage_ui(ui, ctx),
            Section::Extensions => {
                let live = self.selected.and_then(|i| self.chats.get_mut(i))
                    .filter(|chat| Some(&chat.root) == self.project.as_ref())
                    .and_then(|chat| chat.worker.as_mut()).and_then(|w| w.extension_state());
                if let Some(adapter) = self.preferences.installer.show(
                    ui, l, &self.paths, self.project.as_deref(), &self.adapters, live,
                ) {
                    self.preferences.section = Section::Adapters;
                    self.open_adapter_configuration(adapter);
                }
            }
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
                let refresh = ui.small_button(l.t("Reload adapters", "重载适配器", "Обновить адаптеры"));
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(ui, &refresh, "Reload adapters");
                if refresh.clicked() {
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
                    self.open_adapter_configuration(adapter);
                }
            }
        }
        if !self.preferences.feedback.is_empty() {
            let feedback = ui.label(&self.preferences.feedback);
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &feedback, &format!("Settings feedback {}", self.preferences.feedback));
            let _ = feedback;
        }
        false
    }
    fn open_adapter_configuration(&mut self, adapter: crate::adapters::Adapter) {
        let workspace = self.project.as_deref().unwrap_or_else(|| Path::new(""));
        self.preferences.adapter = Some(crate::adapters::panel::ConfigPanel::open(adapter, &self.paths, workspace));
    }
    fn model_preferences(&mut self, ui: &mut Ui, _ctx: &egui::Context) {
        self.preferences
            .models
            .show(ui, &self.paths, self.lang);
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
}
