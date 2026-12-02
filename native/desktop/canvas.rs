//! Persistent surfaces presented by the Pi worker or mounted in the desktop.
mod assets;
pub(crate) mod blocks;
mod device;
mod legacy;
mod prototype;
mod screenshot;
mod store;
mod surfaces;

pub(crate) mod table_export {
    use eframe::egui::Ui;
    pub(crate) const LABEL: &str = "Export CSV";
    pub(crate) fn write(ui: &mut Ui, name: &str, csv: impl FnOnce() -> String) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{name}.csv"))
            .save_file()
            && let Err(error) = std::fs::write(path, csv())
        {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        }
    }
}

use crate::app::{App, Dock};
use crate::storage;
use anyhow::{Context, Result};
use eframe::egui::{self, Ui};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};
use store::Store;

#[derive(Default)]
pub(crate) struct Canvas {
    model: Option<Store>,
    import: Option<std::sync::mpsc::Receiver<Result<()>>>,
    import_warning: Option<String>,
    view: surfaces::View,
    pub(crate) rects: HashMap<String, (egui::Rect, i64)>,
    captures: screenshot::Captures,
    pub(crate) expanded: bool,
    show_all: bool,
    protocol: bool,
}

impl Canvas {
    pub(crate) fn new(desktop: &Path) -> Self {
        Self {
            import: legacy::start(desktop),
            ..Default::default()
        }
    }
    pub(crate) fn has_visible(&self, session: Option<&Path>) -> bool {
        self.model
            .as_ref()
            .is_some_and(|s| s.surfaces.iter().any(|surface| surface.visible(session)))
    }
    fn load(&mut self, path: &Path) -> Result<&mut Store> {
        if self.model.is_none() {
            if let Some(import) = self.import.take() {
                if let Err(error) = import
                    .recv()
                    .context("Canvas profile import stopped")
                    .and_then(|r| r)
                {
                    self.import_warning = Some(error.to_string());
                }
            }
            self.model = Some(storage::read_json(path)?);
        }
        Ok(self.model.as_mut().unwrap())
    }
    pub(crate) fn finish(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        overlay: bool,
        shown: bool,
    ) {
        if let Some(model) = &self.model {
            self.view.devices.retain(model);
        }
        self.view.finish(ctx, frame, overlay, shown);
    }
}

enum Change {
    Select(String),
    Close(String),
    Clear,
    Pin(String),
    Layout(bool),
    Tree,
    Device(device::Device),
    Interact(String, Value),
    Quote(String, Option<std::path::PathBuf>),
    Enable(bool),
}

impl App {
    pub(crate) fn canvas_tool(&mut self, chat: usize, tool: &str, args: &Value) -> Result<Value> {
        let session = self
            .chats
            .get(chat)
            .context("Session is unavailable")?
            .file
            .as_deref();
        let path = store::file(&self.paths.desktop);
        let (reply, focus) = self.canvas.load(&path)?.tool(
            &path,
            tool,
            args,
            session,
            self.selected == Some(chat),
        )?;
        if focus {
            self.open_dock(Dock::Canvas)?;
        }
        Ok(reply)
    }

    pub(crate) fn canvas_panel(&mut self, ui: &mut Ui, stage: bool) {
        if let Err(error) = self.canvas_panel_inner(ui, stage) {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        }
    }

    fn canvas_panel_inner(&mut self, ui: &mut Ui, stage: bool) -> Result<()> {
        let l = self.lang;
        if self.canvas.expanded && !stage {
            if ui
                .button(l.t("Return to panel", "返回面板", "Вернуть в панель"))
                .clicked()
            {
                self.canvas.expanded = false;
            }
            return Ok(());
        }
        let path = store::file(&self.paths.desktop);
        self.canvas.load(&path)?;
        if let Some(message) = &self.canvas.import_warning {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
        let mut changes = Vec::new();
        let selected = self.selected.and_then(|i| self.chats.get(i));
        let session = selected.and_then(|c| c.file.as_deref());
        let enabled = self.selected.is_some_and(|chat| self.canvas_enabled(chat));
        let canvas = &mut self.canvas;
        canvas.view.devices.scope(self.selected, session);
        let state = canvas.model.as_ref().unwrap();
        ui.horizontal_wrapped(|ui| {
            ui.strong(l.t("Canvas", "画布", "Холст"));
            if ui
                .selectable_label(state.grid, l.t("Grid", "网格", "Сетка"))
                .clicked()
            {
                changes.push(Change::Layout(!state.grid));
            }
            if ui
                .button(if stage {
                    l.t("Collapse", "收起", "Свернуть")
                } else {
                    l.t("Expand", "展开", "Развернуть")
                })
                .clicked()
            {
                canvas.expanded = !stage;
                if canvas.expanded {
                    self.browser.expanded = false;
                    self.files.expanded = false;
                }
            }
            ui.menu_button(l.t("Options", "选项", "Настройки"), |ui| {
                let mut cap = enabled;
                if ui
                    .add_enabled(
                        selected.is_some(),
                        egui::Checkbox::new(
                            &mut cap,
                            l.t(
                                "Agent canvas tools",
                                "允许会话使用画布",
                                "Инструменты холста",
                            ),
                        ),
                    )
                    .changed()
                {
                    changes.push(Change::Enable(cap));
                }
                ui.checkbox(
                    &mut canvas.show_all,
                    l.t("Show all sessions", "显示所有会话", "Все сеансы"),
                );
                ui.checkbox(
                    &mut canvas.protocol,
                    l.t("Tool protocol", "工具协议", "Протокол"),
                );
                if canvas.view.devices.choose_button(ui, l) {
                    ui.close();
                }
                if ui
                    .button(l.t(
                        "Mount live delegation tree",
                        "挂载实时委派树",
                        "Дерево делегирования",
                    ))
                    .clicked()
                {
                    changes.push(Change::Tree);
                    ui.close();
                }
                if ui
                    .button(l.t(
                        "Clear unpinned surfaces",
                        "清除未固定的画布",
                        "Очистить незакреплённые",
                    ))
                    .clicked()
                {
                    changes.push(Change::Clear);
                    ui.close();
                }
            });
        });
        if let Some(chosen) = canvas.view.devices.picker(ui, l) {
            changes.push(Change::Device(chosen));
        }
        if canvas.protocol {
            ui.monospace("canvas_present · canvas_update · canvas_read · canvas_close");
        }
        let visible: Vec<_> = state
            .surfaces
            .iter()
            .filter(|s| canvas.show_all || s.visible(session))
            .collect();
        let active = visible
            .iter()
            .copied()
            .find(|s| Some(&s.id) == state.active_surface_id.as_ref())
            .or_else(|| visible.last().copied());
        if visible.is_empty() {
            ui.label(l.t(
                "No surfaces in this session.",
                "此会话还没有画布。",
                "В этом сеансе нет поверхностей.",
            ));
            if ui
                .button(l.t(
                    "Mount live delegation tree",
                    "挂载实时委派树",
                    "Дерево делегирования",
                ))
                .clicked()
            {
                changes.push(Change::Tree);
            }
            canvas.view.devices.choose_button(ui, l);
            let mut cap = enabled;
            if ui
                .add_enabled(
                    selected.is_some(),
                    egui::Checkbox::new(
                        &mut cap,
                        l.t(
                            "Agent canvas tools",
                            "允许会话使用画布",
                            "Инструменты холста",
                        ),
                    ),
                )
                .changed()
            {
                changes.push(Change::Enable(cap));
            }
        } else {
            if visible.len() > 1 && !state.grid {
                ui.horizontal_wrapped(|ui| {
                    for s in &visible {
                        if ui
                            .selectable_label(active.is_some_and(|a| a.id == s.id), &s.title)
                            .clicked()
                        {
                            changes.push(Change::Select(s.id.clone()));
                        }
                    }
                });
            }
            let cols = if state.grid && ui.available_width() > 660. && visible.len() > 1 {
                2
            } else {
                1
            };
            let draw = |ui: &mut Ui,
                        s: &store::Surface,
                        changes: &mut Vec<Change>,
                        canvas: &mut surfaces::View,
                        rects: &mut HashMap<String, (egui::Rect, i64)>| {
                let origin = s
                    .session_file
                    .as_ref()
                    .and_then(|file| self.chats.iter().find(|c| c.file.as_ref() == Some(file)))
                    .or(selected);
                let root = origin
                    .map(|c| c.root.as_path())
                    .or(self.project.as_deref())
                    .unwrap_or(self.paths.agent.as_path());
                ui.push_id(&s.id, |ui| {
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&s.title);
                        if ui
                            .selectable_label(s.pinned, l.t("Pin", "固定", "Закрепить"))
                            .clicked()
                        {
                            changes.push(Change::Pin(s.id.clone()));
                        }
                        if ui.small_button(l.t("Close", "关闭", "Закрыть")).clicked() {
                            changes.push(Change::Close(s.id.clone()));
                        }
                    });
                    if let Some(subtitle) = &s.subtitle {
                        ui.weak(subtitle);
                    }
                    let r = ui
                        .scope(|ui| {
                            let action = canvas.show(ui, s, root, origin, &mut self.md, l);
                            if let Some(a) = action {
                                changes.push(match a {
                                    surfaces::Reply::Interaction(patch) => {
                                        Change::Interact(s.id.clone(), patch)
                                    }
                                    surfaces::Reply::Quote(text) => Change::Quote(text, None),
                                    surfaces::Reply::QuoteFile(text, file) => {
                                        Change::Quote(text, Some(file))
                                    }
                                });
                            }
                        })
                        .response
                        .rect
                        .intersect(ui.clip_rect());
                    if r.is_positive() && !canvas.loading && canvas.devices.agent_capture_allowed(s)
                    {
                        rects.insert(s.id.clone(), (r, s.updated_at));
                    }
                });
            };
            let mut draw = draw;
            egui::ScrollArea::vertical()
                .id_salt(("canvas-surfaces", stage))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if state.grid && visible.len() > 1 {
                        for row in visible.chunks(cols) {
                            ui.columns(cols, |columns| {
                                for (s, col) in row.iter().zip(columns) {
                                    col.set_min_width(0.);
                                    draw(col, s, &mut changes, &mut canvas.view, &mut canvas.rects);
                                }
                            });
                        }
                    } else if let Some(s) = active {
                        draw(ui, s, &mut changes, &mut canvas.view, &mut canvas.rects);
                    }
                });
        }
        for change in changes {
            let state = self.canvas.model.as_mut().unwrap();
            match change {
                Change::Select(id) => state.select(&path, &id)?,
                Change::Pin(id) => state.pin(&path, &id)?,
                Change::Close(id) => {
                    state.close(
                        &path,
                        &json!({"id":id}),
                        self.selected.and_then(|i| self.chats[i].file.as_deref()),
                    )?;
                }
                Change::Clear => {
                    state.close(
                        &path,
                        &json!({"all":true}),
                        self.selected.and_then(|i| self.chats[i].file.as_deref()),
                    )?;
                }
                Change::Layout(grid) => state.layout(&path, grid)?,
                Change::Device(device) => {
                    let session = self.selected.and_then(|i| self.chats[i].file.as_deref());
                    state.mount_device(&path, &device, session)?;
                    self.canvas
                        .view
                        .devices
                        .select(device, self.selected, session);
                }
                Change::Tree => state.mount_tree(
                    &path,
                    self.selected.and_then(|i| self.chats[i].file.as_deref()),
                )?,
                Change::Enable(on) => {
                    if let Some(i) = self.selected {
                        self.set_canvas_enabled(i, on)?;
                    }
                }
                Change::Interact(id, patch) => {
                    if let Some(s) = state.surfaces.iter_mut().find(|s| s.id == id) {
                        let data = s.interaction.get_or_insert_with(|| json!({}));
                        if let (Some(dst), Value::Object(values)) = (data.as_object_mut(), patch) {
                            dst.extend(values);
                        }
                    }
                }
                Change::Quote(text, file) => {
                    if let Some(i) = self.selected {
                        if let Some(file) = file {
                            self.chats[i].attachments.push(file);
                        }
                        let draft = &mut self.chats[i].draft;
                        if !draft.is_empty() {
                            draft.push_str("\n\n");
                        }
                        draft.push_str(&text);
                        self.editor_focus = true;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
