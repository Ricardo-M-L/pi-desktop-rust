#[cfg(feature = "qa-input")]
use super::RAIL_KEY;
use super::{Layout, icons};
use crate::{
    app::{App, Dock},
    right_dock::RightDock,
    ui::attempt,
};
use eframe::egui::{self, Align, Layout as UiLayout};
#[cfg(feature = "qa-input")]
use serde_json::Value;

fn stage(d: &Dock) -> bool {
    matches!(d, Dock::Canvas | Dock::Browser)
}
pub(super) fn visible<'a>(
    layout: &'a Layout,
    dock: &'a RightDock,
    group: bool,
) -> impl Iterator<Item = &'a Dock> {
    layout
        .order
        .iter()
        .filter(move |d| stage(d) == group && (layout.enabled(d) || dock.position(d).is_some()))
}
impl App {
    pub(crate) fn collapsed_panel_rail(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        let atlas = icons::Atlas::for_theme(
            &mut self.preferences.panels.atlas,
            ctx,
            self.config.get("iconTheme").and_then(|v| v.as_str()),
        );
        let saved = &self.preferences.panels.saved;
        let mut open = None;
        let mut close = None;
        let mut expand = false;
        egui::SidePanel::right("collapsed-right-panel-rail")
            .exact_width(40.)
            .resizable(false)
            .show(ctx, |ui| {
                ui.with_layout(UiLayout::bottom_up(Align::Center), |ui| {
                    let title = l.t(
                        "Expand right panel",
                        "展开右侧面板",
                        "Развернуть правую панель",
                    );
                    let expand_btn = ui
                        .add(
                            egui::Button::image(atlas.image("PanelRightOpen", 14.))
                                .image_tint_follows_text_color(true),
                        )
                        .on_hover_text(title);
                    ui.ctx()
                        .accesskit_node_builder(expand_btn.id, |n| n.set_label(title));
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &expand_btn, "Expand right rail");
                    expand = expand_btn.clicked();
                    ui.with_layout(UiLayout::top_down(Align::Center), |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("panel-rail-scroll")
                            .show(ui, |ui| {
                                let mut had_stage = false;
                                for group in [true, false] {
                                    let mut group_panels =
                                        visible(saved, &self.dock, group).peekable();
                                    if !group && had_stage && group_panels.peek().is_some() {
                                        ui.separator();
                                    }
                                    for panel in group_panels {
                                        had_stage |= group;
                                        let opened = self.dock.position(panel).is_some();
                                        let label = self.adapter_panels.label(panel, l);
                                        let icon = self
                                            .adapter_panels
                                            .definition(panel.id())
                                            .and_then(|a| a.data["sidePanel"]["icon"].as_str());
                                        let button = ui.add_sized(
                                            [28., 28.],
                                            egui::Button::image(atlas.image(
                                                icon.unwrap_or_else(|| icons::core_name(panel)),
                                                15.,
                                            ))
                                            .selected(opened)
                                            .image_tint_follows_text_color(true),
                                        );
                                        ui.ctx().accesskit_node_builder(button.id, |n| {
                                            n.set_label(label)
                                        });
                                        #[cfg(feature = "qa-input")]
                                        crate::qa_input::target_widget(
                                            ui,
                                            &button,
                                            &format!("Rail panel {}", panel.id()),
                                        );
                                        let mark = match panel {
                                            Dock::Browser => !self.browser.tabs.is_empty(),
                                            Dock::Canvas => self.canvas.has_visible(
                                                self.selected
                                                    .and_then(|i| self.chats.get(i))
                                                    .and_then(|c| c.file.as_deref()),
                                            ),
                                            Dock::Run => {
                                                self.chats.iter().any(|c| !c.dialog.is_empty())
                                                    || self
                                                        .notifications
                                                        .inbox
                                                        .cards
                                                        .iter()
                                                        .any(|c| c.unread)
                                            }
                                            _ => false,
                                        };
                                        if mark {
                                            ui.painter().circle_filled(
                                                button.rect.right_top() + egui::vec2(-4., 4.),
                                                2.5,
                                                ui.visuals().hyperlink_color,
                                            );
                                        }
                                        if opened {
                                            ui.painter().vline(
                                                button.rect.right(),
                                                button.rect.y_range().shrink(6.),
                                                ui.visuals().selection.stroke,
                                            );
                                        }
                                        if button.clicked() {
                                            open = Some(panel.clone());
                                        }
                                        if opened && button.middle_clicked() {
                                            close = Some(panel.clone());
                                        }
                                        if opened {
                                            button.on_hover_text(format!(
                                                "{label} · {}",
                                                l.t(
                                                    "Middle-click to close tab",
                                                    "中键关闭标签页",
                                                    "Средняя кнопка закрывает вкладку"
                                                )
                                            ));
                                        } else {
                                            button.on_hover_text(label);
                                        }
                                    }
                                }
                            });
                    });
                });
            });
        if expand && !self.dock.reopen() {
            open = visible(saved, &self.dock, true)
                .next()
                .or_else(|| visible(saved, &self.dock, false).next())
                .cloned();
        }
        let dirty = expand || close.is_some();
        if let Some(panel) = close {
            self.dock.close(panel);
            self.adapter_panels
                .retain(|id| self.dock.position(&Dock::from_panel_id(id)).is_some());
        } else if let Some(panel) = open {
            attempt!(self, self.open_dock(panel));
        } else if expand {
            attempt!(self, self.prepare_visible_docks());
        }
        if dirty {
            self.layout_dirty();
        }
    }

    #[cfg(feature = "qa-input")]
    pub(crate) fn report_panel_layout(&self, ctx: &egui::Context) {
        if !ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-panel-layout-request")))
            .unwrap_or(false)
        {
            return;
        }
        let state = &self.preferences.panels;
        let on = self.config.get(RAIL_KEY).and_then(Value::as_bool) == Some(true);
        let rail: Vec<_> = if on && !self.dock.shown() {
            visible(&state.saved, &self.dock, true)
                .chain(visible(&state.saved, &self.dock, false))
                .map(Dock::id)
                .collect()
        } else {
            Vec::new()
        };
        let rect = |id: &str| egui::containers::panel::PanelState::load(ctx,egui::Id::new(id)).map(|panel| {
            let r=panel.rect;
            [r.left(),r.top(),r.width(),r.height()]
        });
        let stage=self.right_edge()==crate::shell_dividers::Edge::Stage;
        let right=if self.dock.shown() && !self.browser.expanded { rect(if stage {"browser-dock"} else {"dock"}) } else { None };
        let widths=serde_json::json!({"side":self.sidebar.then(||rect("projects")).flatten(),
            "activity":rect("activity"),"right":right,"stage":stage,"windowWidth":ctx.content_rect().width(),
            "preferredSidebar":self.sidebar_width,"dragging":self.divider.is_some()});
        println!(
            "PI_PANEL_LAYOUT {}",
            serde_json::json!({"order":state.saved.order,"prefs":state.saved.prefs,"railIcons":on,"rail":rail,"draft":state.draft.as_ref().map(|d|serde_json::json!({"order":d.order,"prefs":d.prefs})),"dockShown":self.dock.shown(),"widths":widths})
        );
    }
}
