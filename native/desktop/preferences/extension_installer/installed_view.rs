use super::{Catalog, Lang, Live, Operation, Panel, inventory::Installed, label};
use crate::storage::Paths;
use eframe::egui::{
    self, Align, Frame, Layout, Response, RichText, Sense, Ui, WidgetInfo, WidgetType,
};
use std::path::Path;

fn switch(ui: &mut Ui, on: bool, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(34., 20.), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, name));
    if ui.is_rect_visible(rect) {
        let style = ui.style().interact(&response);
        let rail = if on {
            ui.visuals().hyperlink_color
        } else {
            style.weak_bg_fill
        };
        let outline = if response.has_focus() {
            ui.visuals().selection.stroke
        } else {
            style.bg_stroke
        };
        ui.painter()
            .rect(rect, 10., rail, outline, egui::StrokeKind::Inside);
        let x = if on {
            rect.right() - 10.
        } else {
            rect.left() + 10.
        };
        let knob = if on {
            if rail.intensity() > 0.55 {
                egui::Color32::from_gray(22)
            } else {
                egui::Color32::WHITE
            }
        } else {
            style.fg_stroke.color
        };
        ui.painter()
            .circle_filled(egui::pos2(x, rect.center().y), 6., knob);
    }
    response.on_hover_text(name)
}

impl Panel {
    pub(super) fn overview(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        paths: &Paths,
        project: Option<&Path>,
        catalog: &Catalog,
        live: Option<&Result<Live, String>>,
    ) {
        for error in &catalog.errors {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(error) = self
            .probe_error
            .as_ref()
            .or_else(|| live.and_then(|l| l.as_ref().err()))
        {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if !self.inventory.missing.is_empty() {
            Frame::group(ui.style()).show(ui, |ui| {
                ui.strong(label(lang, "missingRuntime"));
                ui.weak(label(lang, "missingRuntimeDesc"));
                for source in &self.inventory.missing {
                    ui.monospace(source);
                }
                let sync = ui.add_enabled(
                    self.pending.is_none() && self.reloading.is_none(),
                    egui::Button::new(label(lang, "writePackages")),
                );
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(ui, &sync, "Sync extension clones");
                if sync.clicked() {
                    self.start(Operation::Sync, paths, project, ui.ctx());
                }
                if let Some(error) = self.errors.get("sync-git-packages") {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            });
        }
        let tools = live.and_then(|v| v.as_ref().ok()).map(|v| &v.tools);
        let count = tools.map_or_else(
            || label(lang, "workerToolsEmpty").to_owned(),
            |v| format!("({})", v.len()),
        );
        ui.weak(format!("{} {count}", label(lang, "workerTools")));
        ui.horizontal_wrapped(|ui| {
            for name in [
                "fast_context_search",
                "search",
                "search_sources",
                "ffgrep",
                "fffind",
            ] {
                let active = tools.is_some_and(|set| set.contains(name));
                let caption = RichText::new(format!("{} {name}", if active { "✓" } else { "·" }))
                    .monospace()
                    .small();
                ui.label(if active {
                    caption.strong()
                } else {
                    caption.weak()
                });
            }
        });
        ui.add_space(5.);
    }

    pub(super) fn show_installed(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        paths: &Paths,
        project: Option<&Path>,
        catalog: &Catalog,
        live: Option<&Live>,
    ) {
        if self.inventory.installed.is_empty() {
            if !self.loading && self.probe_error.is_none() {
                ui.weak(label(lang, "empty"));
            }
            return;
        }
        let mut action = None;
        let writable = self.pending.is_none()
            && self.reloading.is_none()
            && !self.loading
            && self.probe_error.is_none();
        for row in &self.inventory.installed {
            let operation = row.key.operation_id();
            let error = self.errors.get(&operation);
            let pending = self.pending.as_ref().is_some_and(|p| p.id == operation)
                || self
                    .reloading
                    .as_ref()
                    .is_some_and(|(key, _)| key == &operation);
            let scope = if row.key.scope == paths.agent {
                "sourceGlobal"
            } else {
                "sourceProject"
            };
            let clicked = ui
                .push_id(&operation, |ui| {
                    Frame::group(ui.style())
                        .corner_radius(7)
                        .inner_margin(9)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let clicked = ui
                                .horizontal(|ui| {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let state = if !row.configured {
                                            "notSynced"
                                        } else if row.enabled {
                                            "piEnabled"
                                        } else {
                                            "piDisabled"
                                        };
                                        let text = label(lang, state);
                                        let toggle = ui
                                            .add_enabled_ui(writable && row.configured, |ui| {
                                                switch(
                                                    ui,
                                                    row.enabled,
                                                    &format!("{} · {text}", row.name),
                                                )
                                            })
                                            .inner;
                                        #[cfg(feature = "qa-input")]
                                        {
                                            crate::qa_input::target_widget(
                                                ui,
                                                &toggle,
                                                &format!("Toggle extension {scope} {}", row.name),
                                            );
                                            crate::qa_input::target_widget(
                                                ui,
                                                &toggle,
                                                &format!(
                                                    "Extension state {scope} {} {}",
                                                    row.name,
                                                    if row.enabled { "on" } else { "off" }
                                                ),
                                            );
                                        }
                                        if pending {
                                            ui.spinner();
                                        } else {
                                            ui.small(text);
                                        }
                                        ui.with_layout(
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&row.name).strong(),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(row.key.group.display().to_string());
                                            },
                                        );
                                        toggle.clicked()
                                    })
                                    .inner
                                })
                                .inner;
                            card_details(ui, lang, scope, row, catalog, live);
                            if let Some(error) = error {
                                let message = ui.colored_label(ui.visuals().error_fg_color, error);
                                #[cfg(feature = "qa-input")]
                                crate::qa_input::target_widget(
                                    ui,
                                    &message,
                                    &format!("Extension toggle error {scope} {}", row.name),
                                );
                                let _ = message;
                            }
                            clicked
                        })
                        .inner
                })
                .inner;
            if clicked {
                action = Some(Operation::SetEnabled(row.key.clone(), !row.enabled));
            }
            ui.add_space(3.);
        }
        if let Some(action) = action {
            self.start(action, paths, project, ui.ctx());
        }
    }
}

fn card_details(
    ui: &mut Ui,
    lang: Lang,
    scope: &str,
    row: &Installed,
    catalog: &Catalog,
    live: Option<&Live>,
) {
    let adapter = catalog.for_extension(&row.name, row.key.source.as_deref());
    let compat = match adapter.and_then(|a| a.data["tier"].as_str()) {
        Some("none") => "compatBlocked",
        Some("native") => "compatNative",
        Some("partial") => "compatBasic",
        None if row.declared.ui => "compatBasic",
        _ => "compatHeadless",
    };
    let source = label(lang, scope);
    let tier = label(lang, compat);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        let fill = ui.visuals().faint_bg_color;
        let accent = ui.visuals().hyperlink_color;
        for (text, tint) in [(source, None), (tier, Some(accent))] {
            Frame::new()
                .fill(fill)
                .corner_radius(4)
                .inner_margin(egui::Margin::symmetric(5, 1))
                .show(ui, |ui| {
                    let caption = RichText::new(text).small();
                    ui.label(if let Some(color) = tint {
                        caption.color(color)
                    } else {
                        caption
                    });
                });
        }
        if let Some(package) = &row.key.source {
            ui.add(egui::Label::new(RichText::new(package).monospace().small().weak()).truncate())
                .on_hover_text(format!("{} · {package}", label(lang, "sourcePackage")));
        }
    });
    if !row.description.is_empty() {
        ui.add(egui::Label::new(&row.description).truncate())
            .on_hover_text(&row.description);
    }
    let runtime = live.map(|v| v.capabilities(row));
    let state = match &runtime {
        Some((true, _, _)) => "runtimeConfirmed",
        Some(_) => "runtimeNotLoaded",
        None => "staticEstimate",
    };
    let status = ui.weak(label(lang, state));
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(
        ui,
        &status,
        &format!("Extension evidence {scope} {} {state}", row.name),
    );
    let _ = status;
    let (tools, commands) = match &runtime {
        Some((true, caps, _)) => (&caps.tools, &caps.commands),
        _ => (&row.declared.tools, &row.declared.commands),
    };
    if !tools.is_empty() || !commands.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for tool in tools {
                ui.label(RichText::new(tool).small().monospace());
            }
            for command in commands {
                let response = ui.label(RichText::new(format!("/{command}")).small().monospace());
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(
                    ui,
                    &response,
                    &format!("Extension command {} {command}", row.name),
                );
                let _ = response;
            }
        });
    }
    match adapter {
        Some(a) if compat != "compatBlocked" => {
            ui.small(format!("{}{}", label(lang, "adapterLinked"), a.id()));
        }
        _ => {
            ui.weak(label(
                lang,
                if compat == "compatBlocked" {
                    "tuiOnly"
                } else {
                    "noAdapter"
                },
            ));
        }
    }
    if !row.configured {
        ui.weak(label(lang, "workerLoadHint"));
    }
    if let Some((_, _, errors)) = runtime {
        for error in errors {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
}
