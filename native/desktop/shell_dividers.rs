//! The project sidebar and the two independently remembered right-panel widths.
use crate::{app::App, app::Dock, storage};
use anyhow::Result;
use eframe::egui::{self, Context, Rect, Sense, Ui};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Edge {
    Sidebar,
    Stage,
    Inspector,
}

impl Edge {
    fn key(self) -> &'static str {
        match self {
            Self::Sidebar => "sidebar",
            Self::Stage => "rightBrowser",
            Self::Inspector => "right",
        }
    }

    fn label(self, lang: crate::app::Lang) -> &'static str {
        if self == Self::Sidebar {
            lang.t(
                "Resize project sidebar",
                "调整项目侧栏宽度",
                "Изменить ширину боковой панели",
            )
        } else {
            lang.t(
                "Resize right panel",
                "调整右面板宽度",
                "Изменить ширину правой панели",
            )
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Drag {
    edge: Edge,
    press_x: f32,
    start: f32,
    width: f32,
    moved: bool,
}

impl App {
    pub(crate) fn right_edge(&self) -> Edge {
        if self.dock.shows(Dock::Browser) || self.dock.shows(Dock::Canvas) {
            Edge::Stage
        } else {
            Edge::Inspector
        }
    }

    fn preferred_width(&self, edge: Edge) -> f32 {
        if edge == Edge::Sidebar {
            return self.sidebar_width;
        }
        let (imported, fallback) = if edge == Edge::Stage {
            (self.dock.imported_browser_width, 580.)
        } else {
            (self.dock.imported_width, 460.)
        };
        self.config
            .get("panelWidths")
            .and_then(|v| v[edge.key()].as_f64())
            .map(|v| v as f32)
            .or(imported)
            .unwrap_or(fallback)
    }

    pub(crate) fn sidebar_display_width(&self, available: f32) -> f32 {
        self.sidebar_width
            .min((available * 0.4).round().max(200.))
            .min(available)
            .max(1.)
    }

    pub(crate) fn dock_display_width(&self, available: f32, edge: Edge) -> f32 {
        let width = self
            .divider
            .filter(|d| d.edge == edge)
            .map(|d| d.width)
            .unwrap_or_else(|| self.preferred_width(edge));
        width
            .min((available - 120.).max(280.))
            .min(available)
            .max(1.)
    }

    pub(crate) fn divider_handle(&mut self, ui: &mut Ui, edge: Edge) {
        let clip = ui.clip_rect();
        let x = if edge == Edge::Sidebar {
            clip.right() - 3.
        } else {
            clip.left() + 3.
        };
        let grip = Rect::from_x_y_ranges((x - 3.)..=(x + 3.), clip.y_range());
        let response = ui
            .interact(
                grip,
                ui.id().with(("panel-width", edge.key())),
                Sense::drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        let label = edge.label(self.lang);
        ui.ctx().accesskit_node_builder(response.id, |n| {
            n.set_role(egui::accesskit::Role::Splitter);
            n.set_orientation(egui::accesskit::Orientation::Vertical);
            n.set_label(label);
        });
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(ui, &response, label);
        if self.divider.is_none()
            && response.is_pointer_button_down_on()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let width = self.preferred_width(edge);
            self.divider = Some(Drag {
                edge,
                press_x: origin.x,
                start: width,
                width,
                moved: false,
            });
            self.browser.resizing = true;
            ui.ctx().request_repaint();
        }
    }

    // Keep following the pointer after a collapsed sidebar removes its own handle.
    pub(crate) fn poll_divider(&mut self, ctx: &Context, shell: Rect) {
        self.browser.resizing = false;
        let Some(mut drag) = self.divider.take() else {
            return;
        };
        let (pointer, held) = ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_down()
                    && !i
                        .events
                        .iter()
                        .any(|e| matches!(e, egui::Event::WindowFocused(false))),
            )
        });
        if let Some(pos) = pointer {
            drag.moved |= (pos.x - drag.press_x).abs() >= 1.;
            if drag.moved {
                if drag.edge == Edge::Sidebar {
                    let width = pos.x - shell.left();
                    if self.sidebar && width < 64. {
                        self.sidebar = false;
                    } else if !self.sidebar && width >= 100. {
                        self.sidebar = true;
                    }
                    self.sidebar_width = if self.sidebar {
                        width.clamp(200., 360.).round()
                    } else {
                        drag.start
                    };
                } else {
                    let left = if self.sidebar {
                        self.sidebar_display_width(shell.width())
                    } else {
                        0.
                    };
                    let maximum = (shell.width() - left - 120.).max(280.);
                    let minimum = if drag.edge == Edge::Stage { 320. } else { 280. };
                    drag.width = (shell.right() - pos.x)
                        .min(maximum)
                        .clamp(minimum, 9999.)
                        .round();
                }
            }
        }
        if held {
            self.divider = Some(drag);
            self.browser.resizing = true;
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        } else if drag.moved {
            let saved = if drag.edge == Edge::Sidebar {
                self.save_sidebar_size(self.sidebar_width != drag.start)
            } else if drag.width != drag.start {
                self.save_dock_width(drag.edge, drag.width)
            } else {
                Ok(())
            };
            if let Err(e) = saved {
                self.error = e.to_string();
            }
        }
    }

    pub(crate) fn save_sidebar_size(&self, width_changed: bool) -> Result<()> {
        storage::edit_object(
            &self.paths.desktop.join("native-pane-layout.json"),
            |layout| {
                layout.insert("sidebarCollapsed".into(), json!(!self.sidebar));
                if width_changed {
                    layout.insert("sidebarWidth".into(), json!(self.sidebar_width));
                }
            },
        )?;
        Ok(())
    }

    fn save_dock_width(&mut self, edge: Edge, width: f32) -> Result<()> {
        self.config = storage::edit_object(&self.paths.config(), |settings| {
            let widths = settings.entry("panelWidths").or_insert_with(|| json!({}));
            if !widths.is_object() {
                *widths = Value::Object(Default::default());
            }
            widths[edge.key()] = json!(width);
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_widths_survive_window_constraints_and_merge_independent_edits() {
        let temp = tempfile::tempdir().unwrap();
        let (paths, project, _server) = crate::tests::gui_fixture(temp.path());
        let mut app = App::create(
            &Context::default(),
            paths.clone(),
            Some(project),
            None,
            None,
        )
        .unwrap();
        app.save_dock_width(Edge::Stage, 750.).unwrap();
        storage::edit_object(&paths.config(), |cfg| {
            let widths = cfg.get_mut("panelWidths").unwrap();
            widths["right"] = json!(398);
            widths["unrelated"] = json!(32);
        })
        .unwrap();
        app.save_dock_width(Edge::Stage, 710.).unwrap();
        assert_eq!(app.dock_display_width(650., Edge::Stage), 530.);
        assert_eq!(app.dock_display_width(900., Edge::Stage), 710.);
        assert_eq!(app.dock_display_width(900., Edge::Inspector), 398.);
        assert_eq!(app.config["panelWidths"]["unrelated"], 32);
        app.sidebar_width = 420.;
        assert_eq!(app.sidebar_display_width(1200.), 420.);
        assert_eq!(app.sidebar_display_width(700.), 280.);
        assert_eq!(app.sidebar_width, 420.);
    }

    #[test]
    fn toggling_projects_in_one_window_preserves_another_windows_saved_width() {
        let temp = tempfile::tempdir().unwrap();
        let (paths, project, _server) = crate::tests::gui_fixture(temp.path());
        let mut app = App::create(
            &Context::default(),
            paths.clone(),
            Some(project),
            None,
            None,
        )
        .unwrap();
        let layout = paths.desktop.join("native-pane-layout.json");
        storage::edit_object(&layout, |map| {
            map.insert("sidebarWidth".into(), json!(307));
            map.insert("other".into(), json!(true));
        })
        .unwrap();
        app.sidebar = false;
        app.save_sidebar_size(false).unwrap();
        app.save_workspace().unwrap();
        let actual = storage::read_object(&layout).unwrap();
        assert_eq!(actual["sidebarWidth"], 307);
        assert_eq!(actual["sidebarCollapsed"], true);
        assert_eq!(actual["other"], true);
    }
}
