use crate::{
    app::App,
    conversation::Chat,
    split::{Axis, Layout, MAX_PANES, PaneId, Preset, Side},
    storage,
    ui::attempt,
};
use anyhow::{Context, Result};
use eframe::egui::{
    self, Align, Align2, CursorIcon, Key, Rect, Sense, Stroke, Ui, UiBuilder, Vec2,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Workspace {
    pub layout: Layout,
    pub size: Vec2,
    save_after: Option<Instant>,
}
#[derive(Clone)]
pub enum Drag {
    Pane(PaneId),
    Session(PathBuf, PathBuf, String),
}
#[derive(Serialize, Deserialize)]
struct SavedChat {
    project: PathBuf,
    file: Option<PathBuf>,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    home: Option<crate::conversation::Welcome>,
}
#[derive(Serialize, Deserialize)]
struct SavedLayout {
    layout: Layout,
    chats: BTreeMap<PaneId, SavedChat>,
}

impl App {
    pub(crate) fn layout_dirty(&mut self) {
        self.workspace.save_after = Some(Instant::now() + Duration::from_millis(550));
    }
    pub(crate) fn save_workspace(&self) -> Result<()> {
        let layout = &self.workspace.layout;
        let chats = layout
            .panes()
            .into_iter()
            .filter_map(|p| {
                let c = self.chats.get(p.chat?)?;
                Some((
                    p.id,
                    SavedChat {
                        project: c.root.clone(),
                        file: c.file.clone(),
                        title: c.title.clone(),
                        home: c.welcome(),
                    },
                ))
            })
            .collect();
        let value = serde_json::to_value(SavedLayout {
            layout: layout.clone(),
            chats,
        })?;
        let dock = serde_json::to_value(&self.dock)?;
        storage::edit_object(&self.paths.desktop.join("native-pane-layout.json"), |m| {
            self.terminal_height.store_in_layout(m);
            m.entry("sidebarWidth").or_insert_with(|| serde_json::json!(self.sidebar_width));
            m.entry("sidebarCollapsed").or_insert_with(|| serde_json::json!(!self.sidebar));
            m.insert("rightDock".into(), dock);
            m.insert("homePreferences".into(), serde_json::json!(self.home_state));
            m.insert("activeProject".into(), serde_json::json!(self.project));
            if self.project.is_some() {
                m.insert("workspace".into(), value);
            }
        })?;
        Ok(())
    }
    pub(crate) fn restore_workspace(
        &mut self,
        state: &serde_json::Map<String, serde_json::Value>,
        restore_panes: bool,
    ) -> Result<()> {
        if let Some(value) = state.get("rightDock") {
            self.dock = serde_json::from_value(value.clone()).unwrap_or_default();
            self.dock.normalize();
            if let Some(root) = self.project.as_deref() { self.dock.switch_workspace(None, root); }
            for d in self.dock.visible_panels().into_iter().flatten() { self.refresh_dock(d)?; }
        }
        if !restore_panes || self.project.is_none() {
            return Ok(());
        }
        let Some(value) = state.get("workspace") else {
            return Ok(());
        };
        let saved: SavedLayout = serde_json::from_value(value.clone())?;
        if !saved.layout.valid()
            || saved.chats.get(&saved.layout.active).map(|c| &c.project) != self.project.as_ref()
        {
            return Ok(());
        }
        let mut layout = saved.layout;
        let mut used = Vec::with_capacity(MAX_PANES);
        for pane in layout.panes() {
            let source = saved.chats.get(&pane.id);
            let root = source
                .map(|s| &s.project)
                .filter(|p| p.is_dir())
                .or(self.project.as_ref())
                .context("No open project")?;
            let file = source
                .and_then(|s| s.file.as_ref())
                .filter(|f| f.is_file())
                .cloned();
            let title = source
                .filter(|_| file.is_some())
                .map(|s| s.title.as_str())
                .unwrap_or_default();
            let existing = self
                .chats
                .iter()
                .enumerate()
                .position(|(id, c)| c.root == *root && c.file == file && !used.contains(&id));
            let id = existing.unwrap_or_else(|| {
                if let Some(id) = self.selected.filter(|id| !used.contains(id)) {
                    let c = &self.chats[id];
                    if c.root == *root
                        && c.file.is_none()
                        && c.worker.is_none()
                        && c.draft.is_empty()
                        && c.attachments.is_empty()
                    {
                        self.chats[id] = Chat::new(root.clone(), file, title.to_owned());
                        return id;
                    }
                }
                self.chats
                    .push(Chat::new(root.clone(), file, title.to_owned()));
                self.chats.len() - 1
            });
            if self.chats[id].file.is_none() {
                self.chats[id].home = source.and_then(|s| s.home);
            }
            used.push(id);
            layout.bind(pane.id, id);
            self.read(id);
        }
        self.selected = layout.chat(layout.active);
        self.workspace.layout = layout;
        self.workspace.save_after = None;
        Ok(())
    }
    pub(crate) fn persist_pending_layout(&mut self, ctx: &egui::Context) {
        let Some(at) = self.workspace.save_after else {
            return;
        };
        let now = Instant::now();
        if now < at {
            ctx.request_repaint_after(at - now);
            return;
        }
        self.workspace.save_after = None;
        attempt!(self, self.save_workspace());
    }
    pub(crate) fn select_chat(&mut self, id: usize) {
        self.workspace.layout.assign(id);
        if self.selected != Some(id) {
            self.chats[id].timeline.reset_page();
            self.jump = None;
            self.review.expanded.remount_scope();
            self.editor_focus = true;
        }
        self.selected = Some(id);
        self.layout_dirty();
    }
    fn adopt_pane(&mut self, pane: PaneId) -> Result<()> {
        let Some(id) = self.workspace.layout.chat(pane) else {
            return Ok(());
        };
        let root = self.chats[id].root.clone();
        if self.chats[id].home == Some(crate::conversation::Welcome::Temporary) {
            self.leave_project()?;
        } else if self.project.as_ref() != Some(&root) {
            self.activate_project(&root, true)?
        }
        self.workspace.layout.active = pane;
        self.select_chat(id);
        Ok(())
    }
    pub(crate) fn open_pane(
        &mut self,
        anchor: PaneId,
        side: Side,
        chat: Option<usize>,
    ) -> Result<()> {
        if self.project.is_none() {
            return Ok(());
        }
        if !self
            .workspace
            .layout
            .open(anchor, side, chat, self.workspace.size)
        {
            return Ok(());
        }
        if chat.is_some() {
            self.adopt_pane(self.workspace.layout.active)?;
        } else {
            self.new_chat()?;
        }
        Ok(())
    }
    pub(crate) fn open_pane_file(
        &mut self,
        root: &std::path::Path,
        file: PathBuf,
        title: String,
        anchor: PaneId,
        side: Option<Side>,
    ) -> Result<()> {
        anyhow::ensure!(
            file.is_file(),
            "Session file is unavailable: {}",
            file.display()
        );
        anyhow::ensure!(root.is_dir(), "Project is unavailable: {}", root.display());
        let existing = self
            .chats
            .iter()
            .position(|c| c.file.as_ref() == Some(&file) && c.root == root);
        if let Some(pane) = existing.and_then(|id| self.workspace.layout.pane_for(id)) {
            return self.adopt_pane(pane);
        }
        if let Some(side) = side {
            if !self
                .workspace
                .layout
                .open(anchor, side, existing, self.workspace.size)
            {
                return Ok(());
            }
            self.selected = None;
        } else {
            self.workspace.layout.active = anchor;
            self.selected = self.workspace.layout.chat(anchor);
        }
        if self.project.as_deref() != Some(root) {
            self.activate_project(root, true)?;
        }
        self.open_session(file, Some(title))
    }
    fn close_workspace_pane(&mut self, pane: PaneId) -> Result<()> {
        self.workspace.layout.close(pane);
        self.adopt_pane(self.workspace.layout.active)
    }
    pub(crate) fn pane_shortcuts(&mut self, ctx: &egui::Context) {
        if self.project.is_none() || self.settings || self.navigation.open() {
            return;
        }
        let (split, dir) = ctx.input(|i| {
            let m = i.modifiers;
            if !m.command {
                return (None, None);
            }
            let split = (!m.alt && (i.key_pressed(Key::Backslash) || i.key_pressed(Key::Pipe)))
                .then_some(if m.shift { Side::Bottom } else { Side::Right });
            let dir = if m.alt {
                [
                    (Key::ArrowLeft, Side::Left),
                    (Key::ArrowRight, Side::Right),
                    (Key::ArrowUp, Side::Top),
                    (Key::ArrowDown, Side::Bottom),
                ]
                .into_iter()
                .find(|(k, _)| i.key_pressed(*k))
                .map(|(_, d)| d)
            } else {
                None
            };
            (split, dir)
        });
        if let Some(side) = split {
            attempt!(
                self,
                self.open_pane(self.workspace.layout.active, side, None)
            );
        }
        if let Some(next) = dir.and_then(|side| self.workspace.layout.neighbour(side)) {
            attempt!(self, self.adopt_pane(next));
        }
    }
    pub(crate) fn pane_card(&self, ui: &mut Ui, chat: usize) {
        let c = &self.chats[chat];
        let l = self.lang;
        ui.weak(if c.busy {
            l.t("Running", "运行中", "Выполняется")
        } else {
            l.t("Ready", "就绪", "Готово")
        });
        let last = c
            .tail
            .iter()
            .rev()
            .chain(c.history.active.iter().rev().map(|&n| &c.history.rows[n]))
            .find(|r| matches!(r.role.as_str(), "assistant" | "user") && !r.text.is_empty());
        let text = if c.partial.is_empty() {
            last.map(|r| r.text.as_str()).unwrap_or_default()
        } else {
            &c.partial
        };
        if !text.is_empty() {
            ui.add(egui::Label::new(text).truncate())
                .on_hover_text(text.chars().take(500).collect::<String>());
        }
    }
    pub(crate) fn pane_header(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        pane: PaneId,
        chat: usize,
        active: bool,
    ) {
        let l = self.lang;
        let count = self.workspace.layout.count();
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if active {
                    self.session_menu(ui, ctx, chat)
                }
                if count > 1
                    && ui
                        .small_button("×")
                        .on_hover_text(l.t("Close pane", "关闭窗格", "Закрыть панель"))
                        .clicked()
                {
                    attempt!(self, self.close_workspace_pane(pane));
                }
                ui.menu_button("◫", |ui| {
                    for (side, title) in [
                        (
                            Side::Right,
                            l.t("Split right", "向右分屏", "Разделить справа"),
                        ),
                        (
                            Side::Bottom,
                            l.t("Split down", "向下分屏", "Разделить снизу"),
                        ),
                    ] {
                        if ui
                            .add_enabled(count < MAX_PANES, egui::Button::new(title))
                            .clicked()
                        {
                            if self.workspace.layout.active != pane {
                                attempt!(self, self.adopt_pane(pane));
                            }
                            attempt!(self, self.open_pane(pane, side, None));
                            ui.close();
                        }
                    }
                    if count > 1 {
                        ui.separator();
                        for (preset, min, title) in [
                            (Preset::Columns, 2, l.t("Columns", "并列", "Столбцы")),
                            (Preset::Rows, 2, l.t("Rows", "平铺行", "Строки")),
                            (
                                Preset::MainLeft,
                                3,
                                l.t("Main left", "主窗格靠左", "Главная слева"),
                            ),
                            (
                                Preset::MainTop,
                                3,
                                l.t("Main top", "主窗格靠上", "Главная сверху"),
                            ),
                            (Preset::Grid, 4, l.t("Grid", "网格", "Сетка")),
                        ] {
                            if count >= min && ui.button(title).clicked() {
                                self.workspace.layout.preset(preset);
                                self.layout_dirty();
                                ui.close();
                            }
                        }
                        if ui
                            .button(l.t("Equalize sizes", "均分尺寸", "Равные размеры"))
                            .clicked()
                        {
                            self.workspace.layout.equalize();
                            self.layout_dirty();
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text(l.t("Pane layout", "窗格布局", "Панели"));
                let label = egui::RichText::new(self.chats[chat].display_title(l));
                let title = ui.add_sized(
                    [ui.available_width(), 24.],
                    egui::Label::new(if active { label.strong() } else { label })
                        .halign(Align::Min)
                        .truncate()
                        .sense(Sense::click_and_drag()),
                );
                if title.clicked() && !active {
                    attempt!(self, self.adopt_pane(pane));
                }
                if count > 1 && title.drag_started() {
                    egui::DragAndDrop::set_payload(ctx, Drag::Pane(pane));
                }
            });
        });
    }
    fn pane_drop(&mut self, ui: &Ui, area: Rect, pane: PaneId) {
        let ctx = ui.ctx();
        let Some(payload) = egui::DragAndDrop::payload::<Drag>(ctx) else {
            return;
        };
        let Some(pointer) = ctx.pointer_hover_pos().filter(|p| area.contains(*p)) else {
            return;
        };
        let zone = Side::at(area, pointer);
        let highlight = zone.map_or(area, |side| side.highlight(area)).shrink(2.);
        let color = ui.visuals().selection.stroke.color;
        ui.painter()
            .rect_filled(highlight, 4, color.gamma_multiply(0.13));
        ui.painter().rect_stroke(
            highlight,
            4,
            Stroke::new(2_f32, color),
            egui::StrokeKind::Inside,
        );
        if ctx.input(|i| i.pointer.any_released()) {
            egui::DragAndDrop::clear_payload(ctx);
            match &*payload {
                Drag::Pane(moving) => {
                    self.workspace.layout.relocate(*moving, pane, zone);
                    attempt!(self, self.adopt_pane(*moving));
                }
                Drag::Session(root, file, title) => {
                    let side = if self.workspace.layout.count() == 1 {
                        Some(zone.unwrap_or(Side::Right))
                    } else {
                        zone
                    };
                    attempt!(
                        self,
                        self.open_pane_file(root, file.clone(), title.clone(), pane, side)
                    );
                }
            }
        }
    }
    pub(crate) fn workspace_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let area = ui.available_rect_before_wrap();
        self.workspace.size = area.size();
        if self.workspace.layout.count() == 1 {
            let pane = self.workspace.layout.active;
            self.conversation_pane(ui, ctx, pane, self.selected, true);
            self.pane_drop(ui, area, pane);
            return;
        }
        let mut geometry = self.workspace.layout.geometry(area);
        if self.workspace.layout.focus_mode(area.size()) {
            ui.horizontal(|ui| {
                for (pane, _) in &geometry.panes {
                    let title = pane
                        .chat
                        .map(|id| self.chats[id].display_title(self.lang))
                        .unwrap_or("—");
                    if ui
                        .selectable_label(pane.id == self.workspace.layout.active, title)
                        .clicked()
                    {
                        attempt!(self, self.adopt_pane(pane.id));
                    }
                }
            });
            geometry
                .panes
                .retain(|(p, _)| p.id == self.workspace.layout.active);
            geometry.handles.clear();
            if let Some((_, r)) = geometry.panes.first_mut() {
                *r = ui.available_rect_before_wrap();
            }
        }
        let clicked = ctx
            .input(|i| {
                i.pointer
                    .primary_pressed()
                    .then(|| i.pointer.interact_pos())
                    .flatten()
            })
            .filter(|p| ctx.layer_id_at(*p) == Some(ui.layer_id()));
        if let Some(pos) = clicked
            && let Some((pane, _)) = geometry.panes.iter().find(|(_, rect)| rect.contains(pos))
            && pane.id != self.workspace.layout.active
        {
            attempt!(self, self.adopt_pane(pane.id));
        }
        let focused = self.workspace.layout.active;
        for (pane, rect) in geometry.panes {
            let active = pane.id == focused;
            let mut child = ui.new_child(
                UiBuilder::new()
                    .id_salt(("chat-pane", pane.id))
                    .max_rect(rect.shrink(3.))
                    .layout(egui::Layout::top_down(Align::Min)),
            );
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            self.conversation_pane(&mut child, ctx, pane.id, pane.chat, active);
            ui.painter().rect_stroke(
                rect,
                4,
                Stroke::new(
                    1_f32,
                    if active {
                        ui.visuals().selection.stroke.color
                    } else {
                        ui.visuals().widgets.noninteractive.bg_stroke.color
                    },
                ),
                egui::StrokeKind::Inside,
            );
            self.pane_drop(ui, rect, pane.id);
        }
        for h in geometry.handles {
            let cursor = match h.axis {
                Axis::Horizontal => CursorIcon::ResizeHorizontal,
                Axis::Vertical => CursorIcon::ResizeVertical,
            };
            let handle = ui
                .interact(
                    h.rect,
                    ui.id().with(("pane-divider", h.path)),
                    Sense::drag(),
                )
                .on_hover_cursor(cursor);
            if handle.dragged() {
                if let Some(p) = handle.interact_pointer_pos() {
                    if let Some(snap) = self.workspace.layout.resize(h, p) {
                        ui.painter().text(
                            p + egui::vec2(5., -18.),
                            Align2::LEFT_CENTER,
                            snap,
                            egui::FontId::proportional(13.),
                            ui.visuals().text_color(),
                        );
                    }
                    self.layout_dirty();
                    ctx.request_repaint();
                }
            }
        }
        ui.advance_cursor_after_rect(area);
    }
}
