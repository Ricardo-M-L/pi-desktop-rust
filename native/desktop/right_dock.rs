pub(crate) mod legacy;

use crate::{
    app::{App, Dock, Lang},
    browser_store,
    ui::{attempt, tab_name},
};
use anyhow::Result;
use eframe::egui::{self, Align, Layout, Rect, Sense, Ui, UiBuilder};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Slot {
    tabs: Vec<Dock>,
    active: Option<Dock>,
}
impl Slot {
    fn open(&mut self, panel: Dock) {
        if !self.tabs.contains(&panel) {
            self.tabs.push(panel.clone());
        }
        self.active = Some(panel);
    }
    fn remove(&mut self, panel: &Dock) {
        if let Some(i) = self.tabs.iter().position(|p| p == panel) {
            self.tabs.remove(i);
            if self.active.as_ref() == Some(panel) {
                self.active = self.tabs.get(i).or(self.tabs.last()).cloned();
            }
        }
    }
    fn restore(&mut self, active: Option<Dock>) {
        if active.as_ref().is_some_and(|p| self.tabs.contains(p)) {
            self.active = active;
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct RightDock {
    slots: [Slot; 2],
    visible: bool,
    ratio: f32,
    workspace: BTreeMap<PathBuf, [Option<Dock>; 2]>,
    #[serde(skip)]
    pub(crate) narrow: bool,
    expanded_on_narrow: bool,
    pub(crate) imported_width: Option<f32>,
    pub(crate) imported_browser_width: Option<f32>,
    #[serde(skip)]
    launcher: bool,
    #[serde(skip)]
    query: String,
}
impl Default for RightDock {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            visible: true,
            narrow: false,
            expanded_on_narrow: false,
            imported_width: None,
            imported_browser_width: None,
            ratio: 0.5,
            workspace: Default::default(),
            launcher: true,
            query: String::new(),
        }
    }
}
impl RightDock {
    pub(crate) fn normalize(&mut self) {
        let mut seen = Vec::new();
        for slot in &mut self.slots {
            slot.tabs.retain(|d| {
                if seen.contains(d) {
                    false
                } else {
                    seen.push(d.clone());
                    true
                }
            });
            if !slot.active.as_ref().is_some_and(|d| slot.tabs.contains(d)) {
                slot.active = slot.tabs.first().cloned();
            }
        }
        if self.slots[0].tabs.is_empty() {
            self.slots.swap(0, 1);
        }
        self.ratio = self.ratio.clamp(0.22, 0.78);
        self.launcher = self.visible && self.slots[0].tabs.is_empty();
    }
    pub(crate) fn shown(&self) -> bool {
        self.visible && (!self.narrow || self.expanded_on_narrow)
    }
    pub(crate) fn visible_panels(&self) -> [Option<Dock>; 2] {
        if self.shown() && !self.launcher {
            [self.slots[0].active.clone(), self.slots[1].active.clone()]
        } else {
            [None, None]
        }
    }
    pub(crate) fn shows(&self, d: Dock) -> bool {
        self.shown() && !self.launcher && self.slots.iter().any(|slot| slot.active.as_ref() == Some(&d))
    }
    pub(crate) fn position(&self, d: &Dock) -> Option<usize> {
        self.slots.iter().position(|s| s.tabs.contains(d))
    }
    pub(crate) fn open(&mut self, d: Dock) -> bool {
        let slot = self.position(&d);
        self.slots[slot.unwrap_or(0)].open(d);
        self.visible = true;
        self.expanded_on_narrow = self.narrow;
        self.launcher = false;
        self.query.clear();
        slot.is_none()
    }
    pub(crate) fn reopen(&mut self) -> bool {
        self.visible = true;
        self.expanded_on_narrow = self.narrow;
        self.slots[0].active.is_some()
    }
    pub(crate) fn collapse(&mut self) {
        self.visible = false;
        self.expanded_on_narrow = false;
        self.launcher = false;
    }
    fn launch(&mut self) {
        self.visible = true;
        self.expanded_on_narrow = self.narrow;
        self.launcher = true;
        self.query.clear();
    }
    fn close_launcher(&mut self) {
        self.launcher = false;
        self.query.clear();
        if self.slots[0].tabs.is_empty() {
            self.collapse();
        }
    }
    pub(crate) fn close(&mut self, d: Dock) {
        if let Some(slot) = self.position(&d) {
            self.slots[slot].remove(&d);
            if self.slots[0].tabs.is_empty() {
                self.slots.swap(0, 1);
            }
            if self.slots[0].tabs.is_empty() && self.visible {
                self.launch();
            }
        }
    }
    fn keep_only(&mut self, d: Dock) {
        self.slots = Default::default();
        self.open(d);
    }
    fn move_tab(&mut self, d: Dock, slot: usize, index: usize) {
        let Some(from) = self.position(&d) else {
            return;
        };
        if from == 0 && slot == 1 && self.slots[0].tabs.len() < 2 {
            return;
        }
        self.slots[from].remove(&d);
        let dest = &mut self.slots[slot];
        dest.tabs.insert(index.min(dest.tabs.len()), d.clone());
        dest.active = Some(d);
    }
    fn merge(&mut self) {
        let bottom = std::mem::take(&mut self.slots[1]);
        self.slots[0].tabs.extend(bottom.tabs);
    }
    pub(crate) fn switch_workspace(
        &mut self,
        from: Option<&std::path::Path>,
        to: &std::path::Path,
    ) {
        if let Some(from) = from {
            self.workspace.insert(
                from.to_owned(),
                [self.slots[0].active.clone(), self.slots[1].active.clone()],
            );
        }
        if let Some(active) = self.workspace.get(to) {
            for (slot, active) in self.slots.iter_mut().zip(active.iter().cloned()) {
                slot.restore(active);
            }
        }
    }
}

enum Action {
    Pick(Dock),
    Close(Dock),
    Keep(Dock),
    Move(Dock, usize, usize),
    New,
    CloseNew,
    Clear,
    Merge,
    Swap,
    Refresh(Dock),
}

impl App {
    pub(crate) fn new_dock_tab(&mut self) {
        self.dock.launch();
        self.layout_dirty();
    }
    pub(crate) fn collapse_dock(&mut self) {
        self.dock.collapse();
        self.layout_dirty();
    }
    fn dock_action(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Pick(d) => {
                self.open_dock(d)?;
            }
            Action::Close(d) => self.dock.close(d),
            Action::Keep(d) => self.dock.keep_only(d),
            Action::Move(d, slot, index) => self.dock.move_tab(d, slot, index),
            Action::New => self.dock.launch(),
            Action::CloseNew => self.dock.close_launcher(),
            Action::Clear => {
                self.dock.slots = Default::default();
                self.dock.collapse();
            }
            Action::Merge => self.dock.merge(),
            Action::Swap => {
                self.dock.slots.swap(0, 1);
                self.dock.ratio = 1. - self.dock.ratio;
            }
            Action::Refresh(d) => {
                self.refresh_dock(d.clone())?;
                if matches!(d, Dock::Run | Dock::Context)
                    && let Some(id) = self.selected
                {
                    self.chats[id].context_requested = false;
                    self.context_view.refresh();
                }
            }
        }
        self.adapter_panels.retain(|id| self.dock.slots.iter().any(|slot| slot.tabs.iter().any(|d| d.id() == id)));
        self.layout_dirty();
        self.prepare_visible_docks()
    }
    pub(crate) fn dock_contents(&mut self, ui: &mut Ui) {
        let available = ui.available_rect_before_wrap();
        if self.dock.launcher || self.dock.slots[0].tabs.is_empty() {
            self.dock_strip(ui, 0, true);
            self.dock_launcher(ui);
        } else if self.dock.slots[1].active.is_some() {
            let split_y = available.top() + available.height() * self.dock.ratio;
            let bar = Rect::from_min_max(
                egui::pos2(available.left(), split_y - 3.),
                egui::pos2(available.right(), split_y + 3.),
            );
            let handle = ui
                .interact(
                    bar,
                    ui.id().with("right-dock-divider"),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeVertical);
            ui.painter().hline(
                available.x_range(),
                split_y,
                ui.visuals().widgets.noninteractive.bg_stroke,
            );
            self.browser.resizing |= handle.is_pointer_button_down_on();
            if handle.double_clicked() {
                self.dock.ratio = 0.5;
                self.layout_dirty();
            }
            if handle.dragged()
                && available.height() > 0.
                && let Some(p) = handle.interact_pointer_pos()
            {
                self.dock.ratio = ((p.y - available.top()) / available.height()).clamp(0.22, 0.78);
            }
            if handle.drag_stopped() {
                self.layout_dirty();
            }
            for (slot, rect) in [
                Rect::from_min_max(available.min, egui::pos2(available.right(), bar.top())),
                Rect::from_min_max(egui::pos2(available.left(), bar.bottom()), available.max),
            ]
            .into_iter()
            .enumerate()
            {
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .id_salt(("dock-pane", slot))
                        .max_rect(rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                child.set_clip_rect(rect.intersect(ui.clip_rect()));
                self.dock_slot(&mut child, slot);
            }
            // Giving each child a maximum rect does not reserve space in its parent.
            // Keep the user's panel width stable when switching from one pane to two.
            ui.advance_cursor_after_rect(available);
        } else {
            self.dock_slot(ui, 0);
        }
    }
    fn dock_slot(&mut self, ui: &mut Ui, slot: usize) {
        self.dock_strip(ui, slot, false);
        if !self.dock.launcher
            && let Some(panel) = self.dock.slots[slot].active.clone()
        {
            self.panel_contents(ui, panel);
        }
    }
    fn dock_strip(&mut self, ui: &mut Ui, slot: usize, launching: bool) {
        let l = self.lang;
        let mut action = None;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let add = ui.small_button("+");
                let label = l.t("New panel tab", "新建面板标签", "Новая вкладка панели");
                ui.ctx()
                    .accesskit_node_builder(add.id, |node| node.set_label(label));
                #[cfg(feature="qa-input")]
                crate::qa_input::target_widget(ui, &add, "New panel tab");
                if add.on_hover_text(label).clicked() {
                    action = Some(Action::New);
                }
                if let Some(d) = self.dock.slots[slot].active.as_ref()
                    && !launching
                    && ui
                        .small_button("↻")
                        .on_hover_text(l.t("Refresh panel", "刷新面板", "Обновить панель"))
                        .clicked()
                {
                    action = Some(Action::Refresh(d.clone()));
                }
                egui::ScrollArea::horizontal()
                    .id_salt(("dock-tab-strip", slot))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            for (index, d) in self.dock.slots[slot].tabs.iter().enumerate() {
                                let tab = ui.add(
                                    egui::Button::selectable(
                                        !launching && self.dock.slots[slot].active.as_ref() == Some(d),
                                        self.adapter_panels.label(d, l),
                                    )
                                    .sense(Sense::click_and_drag()),
                                );
                                #[cfg(feature="qa-input")]
                                crate::qa_input::target_widget(ui, &tab, &format!("Panel tab {}", d.id()));
                                tab.dnd_set_drag_payload(d.clone());
                                if let Some(source) = tab.dnd_release_payload::<Dock>()
                                    && source.as_ref() != d
                                {
                                    action = Some(Action::Move(source.as_ref().clone(), slot, index));
                                }
                                ui.ctx().accesskit_node_builder(tab.id, |node| {
                                    node.set_role(egui::accesskit::Role::Tab);
                                    node.set_label(self.adapter_panels.label(d, l));
                                });
                                if tab.clicked() {
                                    action = Some(Action::Pick(d.clone()));
                                }
                                if tab.middle_clicked() {
                                    action = Some(Action::Close(d.clone()));
                                }
                                tab.context_menu(|ui| {
                                    let move_ok = slot == 1 || self.dock.slots[0].tabs.len() > 1;
                                    if ui
                                        .add_enabled(
                                            move_ok,
                                            egui::Button::new(if slot == 0 {
                                                l.t(
                                                    "Move to bottom pane",
                                                    "移至下方面板",
                                                    "Переместить вниз",
                                                )
                                            } else {
                                                l.t(
                                                    "Move to top pane",
                                                    "移至上方面板",
                                                    "Переместить вверх",
                                                )
                                            }),
                                        )
                                        .clicked()
                                    {
                                        action = Some(Action::Move(d.clone(), 1 - slot, usize::MAX));
                                        ui.close();
                                    }
                                    if self.dock.slots[1].active.is_some() {
                                        if ui
                                            .button(l.t(
                                                "Swap panes",
                                                "交换面板",
                                                "Поменять панели",
                                            ))
                                            .clicked()
                                        {
                                            action = Some(Action::Swap);
                                            ui.close();
                                        }
                                        if ui
                                            .button(l.t(
                                                "Merge panes",
                                                "合并面板",
                                                "Объединить панели",
                                            ))
                                            .clicked()
                                        {
                                            action = Some(Action::Merge);
                                            ui.close();
                                        }
                                    }
                                    for (title, choice) in [
                                        (
                                            l.t("Close tab", "关闭标签", "Закрыть вкладку"),
                                            Action::Close(d.clone()),
                                        ),
                                        (
                                            l.t(
                                                "Close other tabs",
                                                "关闭其他标签",
                                                "Закрыть другие вкладки",
                                            ),
                                            Action::Keep(d.clone()),
                                        ),
                                        (
                                            l.t(
                                                "Close all tabs",
                                                "关闭所有标签",
                                                "Закрыть все вкладки",
                                            ),
                                            Action::Clear,
                                        ),
                                    ] {
                                        if ui.button(title).clicked() {
                                            action = Some(choice);
                                            ui.close();
                                        }
                                    }
                                });
                                if !launching
                                    && self.dock.slots[slot].active.as_ref() == Some(d)
                                    && ui
                                        .small_button("×")
                                        .on_hover_text(l.t(
                                            "Close tab",
                                            "关闭标签",
                                            "Закрыть вкладку",
                                        ))
                                        .clicked()
                                {
                                    action = Some(Action::Close(d.clone()));
                                }
                            }
                            if launching {
                                let new = ui.selectable_label(
                                    true,
                                    l.t("New tab", "新标签页", "Новая вкладка"),
                                );
                                ui.ctx().accesskit_node_builder(new.id, |node| {
                                    node.set_role(egui::accesskit::Role::Tab);
                                    node.set_label(l.t("New tab", "新标签页", "Новая вкладка"));
                                });
                                if new.middle_clicked()
                                    || ui
                                        .small_button("×")
                                        .on_hover_text(l.t(
                                            "Close new tab",
                                            "关闭新标签页",
                                            "Закрыть новую вкладку",
                                        ))
                                        .clicked()
                                {
                                    action = Some(Action::CloseNew);
                                }
                            }
                        })
                    });
            });
        });
        ui.separator();
        if let Some(a) = action {
            attempt!(self, self.dock_action(a));
        }
    }
    fn dock_launcher(&mut self, ui: &mut Ui) {
        let l = self.lang;
        let custom = self.themes.shell(&self.config);
        let show_search = custom
            .and_then(|c| c["shellLaunchpadShowSearch"].as_bool())
            .unwrap_or(true);
        let compact = custom
            .and_then(|c| c["shellLaunchpadCompact"].as_bool())
            .unwrap_or(false);
        ui.add_space(ui.available_height() * if compact { 0.12 } else { 0.18 });
        let width = (ui.available_width() - 16.).clamp(60., 368.);
        let mut chosen = None;
        let mut open_terminal = false;
        let mut open_address = None;
        let mut submit = false;
        ui.vertical_centered(|ui| {
            ui.set_width(width);
            if show_search {
                let search = egui::Frame::new()
                    .corner_radius(22)
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .inner_margin(egui::Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let icon = self.preferences.panels.navigation_icon(ui.ctx(),
                                self.config.get("iconTheme").and_then(|v| v.as_str()), "Search", 16.);
                            ui.add(icon.tint(ui.visuals().weak_text_color()));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.dock.query)
                                    .frame(false)
                                    .hint_text(l.t(
                                        "Search files, panels, or enter URL",
                                        "搜索文件、面板或输入网址",
                                        "Поиск файлов, панелей или URL",
                                    ))
                                    .desired_width(ui.available_width()),
                            )
                        })
                        .inner
                    })
                    .inner;
                submit = search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            let q = self.dock.query.trim();
            if show_search && !q.is_empty() {
                let lower = q.to_lowercase();
                let url = browser_store::looks_like_url(q);
                if url
                    && (ui
                        .button(format!(
                            "{}  {q}",
                            l.t("Open URL", "打开网址", "Открыть URL")
                        ))
                        .clicked()
                        || submit)
                {
                    open_address = Some(browser_store::address(q, None));
                }
                for d in self.preferences.panels.saved.order.iter().filter(|d| {
                    self.adapter_panels.label(d, l).to_lowercase().contains(&lower)
                        || d.id().to_lowercase().contains(&lower)
                        || self.adapter_panels.label(d, Lang::En).to_lowercase().contains(&lower)
                }) {
                    if ui.button(self.adapter_panels.label(d, l)).clicked() || (submit && !url && chosen.is_none()) {
                        chosen = Some(d.clone());
                    }
                }
            }
            ui.add_space(if compact { 12. } else { 22. });
            ui.horizontal(|ui| {
                ui.weak(l.t("Open", "打开", "Открыть"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let _menu = ui.menu_button(
                        l.t("More panels", "更多面板", "Другие панели"),
                        |ui| {
                            for d in self.preferences.panels.saved.order.iter().filter(|d| !matches!(d, Dock::Review | Dock::Canvas | Dock::Browser)) {
                                let button = ui.button(self.adapter_panels.label(d, l));
                                ui.ctx().accesskit_node_builder(button.id, |node| {
                                    node.set_label(format!(
                                        "{} {}",
                                        l.t("Open panel", "打开面板", "Открыть панель"),
                                        self.adapter_panels.label(d, l)
                                    ));
                                });
                                #[cfg(feature="qa-input")]
                                crate::qa_input::target_widget(ui, &button, &format!("Open panel {}", self.adapter_panels.label(d,l)));
                                if button.clicked() {
                                    chosen = Some(d.clone());
                                    ui.close();
                                }
                            }
                        },
                    );
                    #[cfg(feature="qa-input")]
                    crate::qa_input::target_widget(ui, &_menu.response, "More panels");
                });
            });
            let card_width = ((width - ui.spacing().item_spacing.x) * 0.5).max(30.);
            let height = if compact { 40. } else { 52. };
            for row in [
                [None, Some(Dock::Canvas)],
                [Some(Dock::Browser), Some(Dock::Review)],
            ] {
                ui.horizontal(|ui| {
                    for d in row {
                        let (icon_name, label) = match d {
                            None => ("Terminal", l.t("Terminal", "终端", "Терминал")),
                            Some(Dock::Canvas) => ("Layers", tab_name(&Dock::Canvas, l)),
                            Some(Dock::Browser) => ("Globe", tab_name(&Dock::Browser, l)),
                            _ => ("GitBranch", tab_name(&Dock::Review, l)),
                        };
                        let icon = self.preferences.panels.navigation_icon(ui.ctx(),
                            self.config.get("iconTheme").and_then(|v| v.as_str()), icon_name, 18.);
                        let button = ui.add_sized([card_width, height],
                            egui::Button::image_and_text(icon, label)
                                .image_tint_follows_text_color(true)
                                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                                .corner_radius(10));
                        ui.ctx().accesskit_node_builder(button.id, |node| {
                            node.set_label(format!(
                                "{} {label}",
                                l.t("Open panel", "打开面板", "Открыть панель")
                            ));
                        });
                        if button.clicked() {
                            match d {
                                Some(panel) => chosen = Some(panel),
                                None => open_terminal = true,
                            }
                        }
                    }
                });
            }
        });
        if open_terminal && !self.term_show {
            attempt!(self, self.toggle_terminal(ui.ctx()));
        }
        let url_result = open_address;
        if let Some(url_result) = url_result {
            let result = url_result.and_then(|address| {
                self.open_dock(Dock::Browser)?;
                self.browser.open(&address, false)?;
                Ok(())
            });
            attempt!(self, result);
        } else if let Some(d) = chosen {
            attempt!(self, self.open_dock(d));
        } else if submit {
            attempt!(self, self.open_dock(Dock::Files));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{PointerButton, accesskit::Role};
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn dock_restores_each_workspace_and_picks_a_neighbor_after_closing() {
        let mut dock = RightDock::default();
        for d in [Dock::Files, Dock::Context, Dock::Review] {
            dock.open(d);
        }
        dock.move_tab(Dock::Review, 1, usize::MAX);
        assert_eq!(
            dock.visible_panels(),
            [Some(Dock::Context), Some(Dock::Review)]
        );
        let a = std::path::Path::new("project-a");
        let b = std::path::Path::new("project-b");
        dock.switch_workspace(Some(a), b);
        dock.open(Dock::Files);
        dock.switch_workspace(Some(b), a);
        assert!(dock.shows(Dock::Context));
        dock.close(Dock::Context);
        assert_eq!(
            dock.visible_panels(),
            [Some(Dock::Files), Some(Dock::Review)]
        );
        dock.close(Dock::Files);
        assert_eq!(dock.visible_panels(), [Some(Dock::Review), None]);
        dock.close(Dock::Review);
        assert!(dock.shown() && dock.launcher);
        dock.close_launcher();
        assert!(!dock.shown());
    }

    #[test]
    fn native_dock_opens_switches_splits_and_closes_real_panel_tabs() {
        let temp = tempfile::tempdir().unwrap();
        let (paths, project, _server) = crate::tests::gui_fixture(temp.path());
        let (next_paths, next_project) = (paths.clone(), project.clone());
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280., 840.))
            .build_eframe(move |cc| {
                App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap()
            });
        h.run_steps(3);
        h.get_by_role_and_label(Role::Tab, "New tab");
        h.get_by_label("More panels").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Open panel Files")
            .click();
        h.run_steps(2);
        assert!(h.state().dock.shows(Dock::Files));
        h.get_by_label("New panel tab").click();
        h.run_steps(2);
        h.get_by_label("More panels").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Open panel Tree")
            .click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Tab, "Tree")
            .click_button(PointerButton::Secondary);
        h.run_steps(2);
        h.get_by_label("Move to bottom pane").click();
        h.run_steps(2);
        assert_eq!(
            h.state().dock.visible_panels(),
            [Some(Dock::Files), Some(Dock::Tree)]
        );
        h.state().save_workspace().unwrap();
        let ctx = egui::Context::default();
        let restored = App::create(&ctx, next_paths, Some(next_project), None, None).unwrap();
        assert_eq!(
            restored.dock.visible_panels(),
            [Some(Dock::Files), Some(Dock::Tree)]
        );
        let files_tab = h.get_by_role_and_label(Role::Tab, "Files");
        let files_rect = files_tab.rect();
        files_tab.click_button(PointerButton::Middle);
        h.run_steps(2);
        assert_eq!(
            h.state().dock.visible_panels(),
            [Some(Dock::Tree), None],
            "Files tab bounds {files_rect:?}"
        );
        h.get_by_role_and_label(Role::Tab, "Tree")
            .click_button(PointerButton::Middle);
        h.run_steps(2);
        assert!(h.state().dock.shown());
        h.get_by_role_and_label(Role::Tab, "New tab")
            .click_button(PointerButton::Middle);
        h.run_steps(2);
        assert!(!h.state().dock.shown());
    }
}
