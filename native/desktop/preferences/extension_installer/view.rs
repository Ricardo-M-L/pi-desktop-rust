use super::{Adapter, Catalog, Filter, Lang, Operation, Panel, Row, configurable, label, service};
use crate::storage::Paths;
use eframe::egui::{self, Align, Layout, RichText, Ui};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

macro_rules! target {
    ($ui:expr, $response:expr, $($label:tt)*) => {{
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget($ui, $response, &format!($($label)*));
    }};
}

fn cli_command(source: &str, local: bool) -> String {
    let value = if source
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_+@/:=.%,".contains(&b))
    {
        source.to_owned()
    } else if cfg!(windows) {
        format!("'{}'", source.replace('\'', "''"))
    } else {
        format!("'{}'", source.replace('\'', "'\\''"))
    };
    format!("pi install {}{value}", if local { "-l " } else { "" })
}

enum Action {
    Install(String),
    Configure(Adapter),
    Copied(String),
}

impl Panel {
    pub(in crate::preferences) fn show(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        paths: &Paths,
        project: Option<&Path>,
        catalog: &Arc<Catalog>,
        live: Option<&Result<super::Live, String>>,
    ) -> Option<Adapter> {
        self.prepare(ui.ctx(), paths, project, catalog, lang);
        self.overview(ui, lang, paths, project, catalog, live);
        let configure = self.show_installable(ui, lang, paths, project);
        ui.add_space(6.);
        self.show_installed(
            ui,
            lang,
            paths,
            project,
            catalog,
            live.and_then(|v| v.as_ref().ok()),
        );
        configure
    }

    fn show_installable(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        paths: &Paths,
        project: Option<&Path>,
    ) -> Option<Adapter> {
        if self.rows.is_empty() {
            return None;
        }
        if self
            .copied
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(2))
        {
            self.copied = None;
        }
        let installed = self.rows.iter().filter(|r| r.installed).count();
        ui.horizontal_wrapped(|ui| {
            let arrow = if self.open { "▾" } else { "▸" };
            let header = ui.selectable_label(
                self.open,
                RichText::new(format!("{arrow}  {}", label(lang, "curatedTitle"))).strong(),
            );
            target!(ui, &header, "Extension quick install");
            if header.clicked() {
                self.open = !self.open;
            }
            if self.loading {
                ui.spinner();
            } else {
                let available = self.rows.len() - installed;
                if available > 0 {
                    ui.weak(
                        label(lang, "curatedAvailableBadge")
                            .replace("{{count}}", &available.to_string()),
                    );
                }
                let count = label(lang, "curatedInstalledBadge")
                    .replace("{{installed}}", &installed.to_string())
                    .replace("{{total}}", &self.rows.len().to_string());
                ui.weak(count);
            }
        });
        if !self.open {
            return None;
        }
        let search = egui::Frame::new()
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(5)
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .frame(false)
                        .desired_width(f32::INFINITY)
                        .hint_text(label(lang, "curatedSearchPlaceholder")),
                )
            })
            .inner;
        target!(ui, &search, "Extension install search");
        let mut reset_scroll = search.changed();
        ui.horizontal_wrapped(|ui| {
            for (filter, key) in [
                (Filter::All, "filterAll"),
                (Filter::Available, "filterUninstalled"),
                (Filter::Installed, "filterInstalled"),
            ] {
                let chip = ui.selectable_value(&mut self.filter, filter, label(lang, key));
                target!(ui, &chip, "Extension filter {key}");
                reset_scroll |= chip.changed();
            }
            ui.separator();
            let global = ui.selectable_value(
                &mut self.local,
                false,
                lang.t("Global", "全局", "Глобально"),
            );
            target!(ui, &global, "Extension scope global");
            let _ = global;
            let project_option = ui
                .add_enabled_ui(project.is_some(), |ui| {
                    ui.selectable_value(
                        &mut self.local,
                        true,
                        lang.t("This project", "当前项目", "Этот проект"),
                    )
                })
                .inner;
            target!(ui, &project_option, "Extension scope project");
            project_option.on_hover_text(label(lang, "installScopeHint"));
        });
        let needle = self.query.trim().to_lowercase();
        let rows: Vec<_> = self
            .rows
            .iter()
            .filter(|r| {
                (self.filter == Filter::All || (self.filter == Filter::Installed) == r.installed)
                    && r.search.contains(&needle)
            })
            .collect();
        if rows.is_empty() {
            ui.weak(label(lang, "curatedNoMatch"));
            return None;
        }
        let mut action = None;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("extension-quick-install-rows")
            .max_height(340.)
            .auto_shrink([false, true]);
        if reset_scroll {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        let height = ui.text_style_height(&egui::TextStyle::Body).max(17.) * 4. + 15.;
        scroll.show_rows(ui, height, rows.len(), |ui, range| {
            for i in range {
                let row = rows[i];
                ui.push_id(row.adapter.id(), |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            let next = self.row(ui, lang, row, height);
                            if next.is_some() {
                                action = next;
                            }
                        },
                    );
                });
            }
        });
        match action? {
            Action::Install(id) => {
                self.start(Operation::Install(id), paths, project, ui.ctx());
                None
            }
            Action::Configure(adapter) => Some(adapter),
            Action::Copied(id) => {
                self.copied = Some((id, Instant::now()));
                ui.ctx().request_repaint_after(Duration::from_secs(2));
                None
            }
        }
    }

    fn row(&self, ui: &mut Ui, lang: Lang, row: &Row, height: f32) -> Option<Action> {
        let adapter = &row.adapter;
        let id = adapter.id();
        let source = service::source(adapter)?;
        let pending = self.pending.as_ref().is_some_and(|p| p.id == id)
            || self.reloading.as_ref().is_some_and(|(key, _)| key == id);
        let error = self.errors.get(id);
        let mut action = None;
        ui.set_max_height(height);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if row.installed && !pending {
                    let badge = ui.weak(label(lang, "installedBadge"));
                    target!(ui, &badge, "Extension installed {id}");
                    let _ = badge;
                    if configurable(adapter) {
                        let button = ui.small_button(label(lang, "configureShort"));
                        target!(ui, &button, "Configure installed extension {id}");
                        if button.clicked() {
                            action = Some(Action::Configure(adapter.clone()));
                        }
                    }
                } else {
                    let text = if pending {
                        "installingBtn"
                    } else {
                        "installBtn"
                    };
                    let button = ui.add_enabled(
                        self.pending.is_none()
                            && self.reloading.is_none()
                            && !self.loading
                            && self.probe_error.is_none(),
                        egui::Button::new(label(lang, text)),
                    );
                    target!(ui, &button, "Install extension {id}");
                    if button.clicked() {
                        action = Some(Action::Install(id.into()));
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(adapter.label(lang, "displayName")).strong(),
                        )
                        .truncate(),
                    );
                });
            });
        });
        let description = adapter.label(lang, "description");
        if let Some(error) = error {
            let shown = ui
                .add(
                    egui::Label::new(RichText::new(error).color(ui.visuals().error_fg_color))
                        .truncate(),
                )
                .on_hover_text(error);
            target!(ui, &shown, "Extension install error {id}");
            let _ = shown;
        } else {
            ui.add(egui::Label::new(description).truncate())
                .on_hover_text(description);
        }
        ui.horizontal(|ui| {
            let copied = self.copied.as_ref().is_some_and(|(key, _)| key == id);
            let copy = ui.small_button(if copied {
                lang.t("Copied", "已复制", "Скопировано")
            } else {
                label(lang, "copyInstallCmd")
            });
            target!(ui, &copy, "Copy extension command {id}");
            if copy.on_hover_text(source).clicked() {
                ui.ctx().copy_text(cli_command(source, self.local));
                action = Some(Action::Copied(id.into()));
            }
            if let Some(url) = adapter.data["install"]["homepage"]
                .as_str()
                .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
            {
                ui.hyperlink_to(label(lang, "openHomepage"), url);
            }
            ui.add(egui::Label::new(RichText::new(&row.capabilities).small().weak()).truncate());
        });
        ui.separator();
        action
    }
}

#[cfg(test)]
#[test]
fn copied_commands_preserve_scope_and_shell_argument_boundaries() {
    assert_eq!(
        cli_command("npm:@scope/name@1", false),
        "pi install npm:@scope/name@1"
    );
    let escaped = if cfg!(windows) {
        "'./Pat''s tools'"
    } else {
        "'./Pat'\\''s tools'"
    };
    assert_eq!(
        cli_command("./Pat's tools", true),
        format!("pi install -l {escaped}")
    );
}
