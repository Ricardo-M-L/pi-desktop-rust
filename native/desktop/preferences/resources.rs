use super::{Section, prompt_sources, resource_editor};
use crate::{app::App, ui::attempt};
use eframe::egui::{self, Ui};
use serde_json::json;
use std::path::PathBuf;

impl App {
    pub(crate) fn load_resource_settings(
        &mut self,
        section: Section,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        if section == Section::Prompts {
            self.command(json!({"type":"desktop_context"}), ctx)?;
        }
        self.command(json!({"type":"desktop_resources"}), ctx)
    }
    pub(super) fn resource_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let Some(i) = self.selected else { return };
        let l = self.lang;
        let section = self.preferences.section;
        let root = &self.chats[i].root;
        let changed = self
            .preferences
            .resource_scope
            .as_ref()
            .is_none_or(|(old, dir)| *old != section || dir != root);
        if changed {
            self.preferences.document = None;
            self.preferences.system_preview = None;
            self.preferences.resource_scope = Some((section, root.clone()));
        }
        let r = &self.chats[i].resources;
        let context = &self.chats[i].context;
        let (key, prefix) = if section == Section::Prompts {
            ("prompts", "/")
        } else {
            ("skills", "/skill:")
        };
        let mut add = None;
        let mut selection = None;
        egui::ScrollArea::vertical()
            .id_salt("resource-list")
            .max_height(260.)
            .show(ui, |ui| {
                if section == Section::Prompts {
                    selection = prompt_sources::show(ui, l, &self.paths.agent, context);
                    if r[key][key].as_array().is_some_and(|rows| !rows.is_empty()) {
                        ui.strong(l.t("Prompt templates", "提示词模板", "Шаблоны промптов"));
                    }
                }
                for entry in r[key][key].as_array().into_iter().flatten() {
                    let Some(name) = entry["name"].as_str() else {
                        continue;
                    };
                    ui.push_id((prefix, name, entry["filePath"].as_str()), |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .button(format!("{prefix}{name}"))
                                .on_hover_text(entry["description"].as_str().unwrap_or(""))
                                .clicked()
                            {
                                add = Some(format!("{prefix}{name} "));
                            }
                            if let Some(file) = entry["filePath"].as_str() {
                                let button = ui.small_button(l.t("Edit", "编辑", "Изменить"));
                                crate::model_settings::target(
                                    ui,
                                    &button,
                                    &format!("Edit resource {prefix}{name}"),
                                );
                                if button.clicked() {
                                    selection =
                                        Some(prompt_sources::Selection::File(PathBuf::from(file)));
                                }
                            }
                        })
                    });
                }
            });
        if let Some(selected) = selection {
            let document = match selected {
                prompt_sources::Selection::File(path) => {
                    Some(resource_editor::Document::open(&self.paths.agent, &path))
                }
                prompt_sources::Selection::Global => {
                    Some(resource_editor::Document::global_system(
                        &self.paths.agent,
                        &prompt_sources::seed(context, l),
                    ))
                }
                prompt_sources::Selection::DefaultPreview => {
                    self.preferences.document = None;
                    self.preferences.system_preview = Some(prompt_sources::preview(context));
                    None
                }
            };
            if let Some(result) = document {
                match result {
                    Ok(doc) => {
                        self.preferences.system_preview = None;
                        self.preferences.document = Some(doc);
                        self.preferences.feedback.clear();
                    }
                    Err(error) => self.preferences.feedback = error.to_string(),
                }
            }
        }
        if let Some(cmd) = add {
            self.chats[i].draft.push_str(&cmd);
            self.settings = false;
            self.editor_focus = true;
        }
        if let Some(preview) = &self.preferences.system_preview {
            let visible = egui::ScrollArea::vertical()
                .id_salt("builtin-system-preview")
                .max_height(260.)
                .show(ui, |ui| {
                    crate::file_view::markdown(ui, &mut self.md, preview, self.project.as_deref());
                });
            #[cfg(feature = "qa-input")]
            {
                let response = ui.interact(
                    visible.inner_rect,
                    ui.id().with("visible-builtin-preview"),
                    egui::Sense::hover(),
                );
                crate::qa_input::target_widget(ui, &response, "Read-only system prompt text");
            }
            let _ = visible;
        }
        if let Some(document) = &mut self.preferences.document {
            match document.show(ui, l, &mut self.md, self.project.as_deref()) {
                Ok(true) => {
                    self.preferences.feedback = l.t("Saved", "已保存", "Сохранено").into();
                    attempt!(self, self.command(json!({"type":"desktop_reload"}), ctx));
                }
                Ok(false) => {}
                Err(error) => self.preferences.feedback = error.to_string(),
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
