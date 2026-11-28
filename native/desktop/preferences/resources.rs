use super::{Section, prompt_inventory::Catalog, prompt_sources, resource_editor};
use crate::{app::App, ui::attempt};
use eframe::egui::{self, Ui};
use serde_json::json;

impl App {
    pub(crate) fn close_resource_settings(&mut self) {
        if self.preferences.resource_scope.take().is_some() {
            self.preferences.prompt_inventory = Default::default();
            self.preferences.skills = Default::default();
            self.preferences.document = None;
            self.preferences.system_preview = None;
        }
    }
    pub(crate) fn poll_skill_settings(&mut self, ctx: &egui::Context) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(pending) = self.preferences.skill_save.as_ref() else {
            return false;
        };
        let result = match pending.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Skill settings worker stopped"))
            }
        };
        let same_scope = self
            .preferences
            .resource_scope
            .as_ref()
            .is_some_and(|(s, dir)| *s == Section::Skills && dir == &pending.root);
        let pending = self.preferences.skill_save.take().unwrap();
        if let Ok(ref saved) = result {
            if same_scope {
                if pending.changes_runtime {
                    self.preferences.skills.recheck_flags();
                }
                if pending.saves_draft {
                    self.preferences.skills.saved(saved.is_ok());
                }
                if self.selected.is_none() && pending.changes_runtime {
                    self.refresh_settings_resources(ctx);
                }
            }
        }
        let runtime_saved = result.is_ok() && pending.changes_runtime;
        match result.and_then(|saved| saved) {
            Ok(mut config) => {
                for key in ["skillPresentation", "skillOverrides"] {
                    if let Some(value) = config.remove(key) {
                        self.config.insert(key.into(), value);
                    }
                }
                self.preferences.feedback = self.lang.t("Saved", "已保存", "Сохранено").into();
            }
            Err(error) => self.preferences.feedback = error.to_string(),
        }
        runtime_saved
    }
    pub(crate) fn load_resource_settings(
        &mut self,
        section: Section,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        if section == Section::Prompts {
            if let Some(id) = self.selected {
                self.preferences.prompt_inventory.refresh(
                    ctx,
                    &self.paths,
                    &self.chats[id].root,
                    Catalog::SessionPrompts,
                )?;
            }
            self.command(json!({"type":"desktop_context"}), ctx)?;
        }
        self.command(json!({"type":"desktop_resources"}), ctx)
    }
    pub(super) fn resource_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let section = self.preferences.section;
        let root = self
            .selected
            .map(|i| &self.chats[i].root)
            .or(self.project.as_ref())
            .unwrap_or(&self.paths.agent);
        let changed = self
            .preferences
            .resource_scope
            .as_ref()
            .is_none_or(|(old, dir)| *old != section || dir != root);
        if changed {
            self.preferences.skills = Default::default();
            self.preferences.document = None;
            self.preferences.system_preview = None;
            self.preferences.resource_scope = Some((section, root.clone()));
        }
        if section == Section::Skills
            && self
                .config
                .get("skillOverrides")
                .and_then(|v| v.as_object())
                .is_some_and(|map| !map.is_empty())
        {
            if self.preferences.skill_save.is_some() {
                ui.weak(self.lang.t(
                    "Migrating skill settings…",
                    "正在迁移技能设置…",
                    "Перенос настроек навыков…",
                ));
            } else {
                let state = &mut self.preferences.skills;
                if state.migrate_on_open_or_retry(ui, self.lang) {
                    self.preferences.feedback.clear();
                    match state.start_save(
                        &self.paths,
                        root,
                        ctx,
                        super::skills::Operation::MigrateLegacy,
                    ) {
                        Ok(task) => self.preferences.skill_save = Some(task),
                        Err(e) => self.preferences.feedback = e.to_string(),
                    }
                }
            }
            return;
        }
        let inventory = &mut self.preferences.prompt_inventory;
        if let Some(catalog) = Catalog::for_view(section, self.selected.is_none())
            && !inventory.covers(&self.paths.agent, root, catalog)
            && let Err(error) = inventory.refresh(ctx, &self.paths, root, catalog)
        {
            inventory.error = error.to_string();
        }
        inventory.poll();
        let wide = section == Section::Prompts && ctx.content_rect().width() >= 1024.;
        let height = (ctx.content_rect().height() * 0.70).min(560.);
        if wide {
            ui.spacing_mut().item_spacing.x = 16.;
            let width = ui.available_width();
            let catalog = (width * 0.42).clamp(240., 300.);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(catalog, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_max_width(catalog);
                        self.resource_catalog(ui, height);
                    },
                );
                ui.vertical(|ui| {
                    ui.set_width((width - catalog - 16.).max(120.));
                    self.resource_document(ui, ctx, height);
                });
            });
        } else {
            self.resource_catalog(
                ui,
                if section == Section::Prompts {
                    height * 0.54
                } else {
                    460.
                },
            );
            self.resource_document(
                ui,
                ctx,
                if section == Section::Prompts {
                    180.
                } else {
                    0.
                },
            );
        }
        if section == Section::Skills
            && ui
                .button(
                    self.lang
                        .t("Reload resources", "重新加载资源", "Обновить ресурсы"),
                )
                .clicked()
        {
            self.refresh_settings_resources(ctx);
        }
    }

    pub(super) fn refresh_settings_resources(&mut self, ctx: &egui::Context) {
        self.preferences.skills.recheck_flags();
        let section = self.preferences.section;
        if let Some(catalog) = Catalog::for_view(section, self.selected.is_none()) {
            let root = self
                .selected
                .map(|i| &self.chats[i].root)
                .or(self.project.as_ref())
                .unwrap_or(&self.paths.agent);
            attempt!(
                self,
                self.preferences
                    .prompt_inventory
                    .refresh(ctx, &self.paths, root, catalog)
            );
        }
        if self.selected.is_some() {
            attempt!(self, self.command(json!({"type":"desktop_reload"}), ctx));
        }
    }

    fn resource_catalog(&mut self, ui: &mut Ui, height: f32) {
        let l = self.lang;
        let section = self.preferences.section;
        let chat = self.selected.map(|i| &self.chats[i]);
        let inventory = &self.preferences.prompt_inventory;
        let r = chat
            .map(|c| &c.resources)
            .unwrap_or(&inventory.files.detached_resources);
        let context = chat
            .map(|c| &c.context)
            .unwrap_or(&inventory.files.detached_context);
        if context["systemPrompt"].is_string()
            && self
                .preferences
                .system_preview
                .as_ref()
                .is_some_and(String::is_empty)
        {
            self.preferences.system_preview = Some(prompt_sources::preview(context));
        }
        let current = self
            .preferences
            .document
            .as_ref()
            .map(resource_editor::Document::path);
        let mut add = None;
        let mut selection = None;
        let mut operation = None;
        let frame = if section == Section::Prompts {
            egui::Frame::new()
                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                .corner_radius(10)
                .inner_margin(10)
        } else {
            egui::Frame::NONE
        };
        let region = frame.show(ui, |ui| {
            if section == Section::Prompts {
                ui.set_min_width(ui.available_width());
            }
            egui::ScrollArea::vertical()
                .id_salt("resource-list")
                .max_height((height - 22.).max(100.))
                .auto_shrink([false, section != Section::Prompts])
                .show(ui, |ui| {
                    if section == Section::Skills {
                        if chat.is_none() && inventory.loading() {
                            ui.weak(l.t("Loading…", "正在加载…", "Загрузка…"));
                        } else {
                            let actions = ui
                                .add_enabled_ui(self.preferences.skill_save.is_none(), |ui| {
                                    self.preferences.skills.show(
                                        ui,
                                        &r["skills"],
                                        &self.config,
                                        &mut self.preferences.panels,
                                        l,
                                        &self.paths.agent,
                                        self.project.is_some() || chat.is_some(),
                                    )
                                })
                                .inner;
                            selection = actions.edit.map(prompt_sources::Selection::File);
                            add = actions.insert;
                            operation = actions.operation;
                        }
                        for message in [&inventory.error, &inventory.files.context_error] {
                            if !message.is_empty() {
                                ui.colored_label(ui.visuals().error_fg_color, message);
                            }
                        }
                        return;
                    }
                    let loading = chat.map_or_else(
                        || inventory.loading(),
                        |chat| chat.worker.is_some() && chat.error.is_empty(),
                    );
                    if context.is_null() && loading {
                        ui.weak(l.t("Loading…", "正在加载…", "Загрузка…"));
                        return;
                    }
                    selection = prompt_sources::show(
                        ui,
                        l,
                        &self.paths.agent,
                        context,
                        &inventory.files,
                        current,
                        self.preferences.system_preview.is_some(),
                    );
                    if let Some(file) = prompt_sources::files(
                        ui,
                        l,
                        &r["prompts"]["prompts"],
                        &inventory.files,
                        current,
                    ) {
                        selection = Some(prompt_sources::Selection::File(file));
                    }
                    for message in [&inventory.error, &inventory.files.context_error] {
                        if !message.is_empty() {
                            ui.colored_label(ui.visuals().error_fg_color, message);
                        }
                    }
                });
        });
        #[cfg(feature = "qa-input")]
        {
            crate::qa_input::target(
                ui.ctx(),
                "Prompt catalog start",
                region.response.rect.left_top(),
            );
            crate::qa_input::target(
                ui.ctx(),
                "Prompt catalog end",
                region.response.rect.right_bottom(),
            );
        }
        let _ = region;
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
        if let Some(operation) = operation {
            let root = self
                .selected
                .map(|i| &self.chats[i].root)
                .or(self.project.as_ref())
                .unwrap_or(&self.paths.agent);
            match self
                .preferences
                .skills
                .start_save(&self.paths, root, ui.ctx(), operation)
            {
                Ok(pending) => {
                    self.preferences.skill_save = Some(pending);
                    self.preferences.feedback.clear();
                }
                Err(error) => self.preferences.feedback = error.to_string(),
            }
        }
        if let Some(cmd) = add {
            if self.selected.is_none() {
                attempt!(self, self.temp_chat());
            }
            if let Some(i) = self.selected {
                self.chats[i].draft.push_str(&cmd);
                self.settings = false;
                self.editor_focus = true;
            }
        }
    }

    fn resource_document(&mut self, ui: &mut Ui, ctx: &egui::Context, height: f32) {
        let l = self.lang;
        let prompt_page = self.preferences.section == Section::Prompts;
        if prompt_page
            && self.preferences.document.is_none()
            && self.preferences.system_preview.is_none()
        {
            let frame = egui::Frame::new()
                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                .corner_radius(10)
                .inner_margin(10);
            let region = frame.show(ui, |ui| {
                let size = egui::vec2(ui.available_width(), (height - 22.).max(110.));
                ui.allocate_ui_with_layout(
                    size,
                    egui::Layout::centered_and_justified(egui::Direction::TopDown),
                    |ui| {
                        ui.weak(l.t(
                            "Select an item on the left to edit",
                            "选择左侧条目以编辑",
                            "Выберите элемент слева для редактирования",
                        ));
                    },
                );
            });
            #[cfg(feature = "qa-input")]
            crate::qa_input::target(
                ui.ctx(),
                "Prompt editor start",
                region.response.rect.left_top(),
            );
            let _ = region;
            return;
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
                    self.refresh_settings_resources(ctx);
                }
                Ok(false) => {}
                Err(error) => self.preferences.feedback = error.to_string(),
            }
        }
    }
}
