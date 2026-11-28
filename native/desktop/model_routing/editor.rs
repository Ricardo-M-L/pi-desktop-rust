use super::{Catalog, Choice, Router, Target, label};
use crate::{app::Lang, model_settings::target as mark};
use eframe::egui::{self, Ui};

pub(super) fn button(ui: &mut Ui, title: &str, id: &str) -> bool {
    let r = ui.button(title);
    mark(ui, &r, id);
    r.clicked()
}

fn field(ui: &mut Ui, title: &str, value: &mut String, id: &str) -> bool {
    ui.label(title);
    let r = ui.text_edit_singleline(value);
    mark(ui, &r, id);
    r.changed()
}

pub(super) fn select_model(
    ui: &mut Ui,
    l: Lang,
    rows: &[Choice],
    selected: &mut String,
    id: &str,
    classifier: bool,
    width: f32,
) {
    let empty = label(
        l,
        if classifier {
            "noClassifier"
        } else {
            "pickModel"
        },
    );
    let known = selected.is_empty() || rows.iter().any(|r| r.key == *selected);
    let shown = if selected.is_empty() {
        empty.to_string()
    } else if known {
        selected.clone()
    } else {
        label(l, "notInCatalog").replace("{{model}}", selected)
    };
    let combo = egui::ComboBox::from_id_salt(id)
        .width(width)
        .truncate()
        .selected_text(&shown)
        .show_ui(ui, |ui| {
            let clear = ui.selectable_value(selected, String::new(), empty);
            if classifier {
                mark(ui, &clear, "Router no classifier");
            }
            if !known && ui.selectable_label(true, &shown).clicked() {
                ui.close();
            }
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(260.)
                .show_rows(ui, ui.spacing().interact_size.y, rows.len(), |ui, range| {
                    for row in &rows[range] {
                        let text = if classifier && !row.available {
                            format!("{} · {} ({})", row.key, row.name, label(l, "noCredentials"))
                        } else {
                            format!("{} · {}", row.key, row.name)
                        };
                        let r = ui.selectable_label(*selected == row.key, text);
                        mark(ui, &r, &format!("{id} {}", row.key));
                        if r.clicked() {
                            selected.clone_from(&row.key);
                            ui.close();
                        }
                    }
                });
        });
    mark(ui, &combo.response, id);
}

pub(super) fn target(ui: &mut Ui, l: Lang, c: &Catalog, value: &mut Target, id: &str) {
    let level = |v: &str| {
        if v == "inherit" {
            label(l, "inherit").to_owned()
        } else {
            v.to_owned()
        }
    };
    ui.horizontal(|ui| {
        let level_width = ui.available_width().min(112.);
        let model_width =
            (ui.available_width() - level_width - ui.spacing().item_spacing.x).max(60.);
        select_model(
            ui,
            l,
            &c.models,
            &mut value.model,
            &format!("Router {id} model"),
            false,
            model_width,
        );
        let thinking = egui::ComboBox::from_id_salt((id, "thinking"))
            .width(level_width)
            .truncate()
            .selected_text(level(&value.thinking))
            .show_ui(ui, |ui| {
                for v in [
                    "inherit", "off", "minimal", "low", "medium", "high", "xhigh", "max",
                ] {
                    ui.selectable_value(&mut value.thinking, v.to_owned(), level(v));
                }
            });
        mark(ui, &thinking.response, &format!("Router {id} thinking"));
    });
    if value.model.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, label(l, "needModel"));
    }
}

pub(super) fn extra(
    ui: &mut Ui,
    l: Lang,
    c: &Catalog,
    value: &mut Option<Target>,
    id: &str,
    hint: &str,
) {
    ui.push_id(id, |ui| {
        ui.group(|ui| {
            let mut enabled = value.is_some();
            let r = ui.checkbox(&mut enabled, label(l, id));
            mark(ui, &r, &format!("Router {id} enabled"));
            if r.changed() {
                *value = enabled.then(|| Target::new("", "inherit"));
            }
            ui.weak(label(l, hint));
            if let Some(t) = value {
                target(ui, l, c, t, id);
            }
        })
    });
}

fn summary(l: Lang, r: &Router) -> String {
    let short = |key: &str| {
        key.split_once('/')
            .map(|(_, id)| id)
            .unwrap_or(key)
            .to_owned()
    };
    let describe = |t: &Target| {
        if t.model.is_empty() {
            return label(l, "unset").into();
        }
        label(l, "sumTarget")
            .replace("{{model}}", &short(&t.model))
            .replace(
                "{{level}}",
                if t.thinking == "inherit" {
                    label(l, "inheritShort")
                } else {
                    &t.thinking
                },
            )
    };
    let mut parts = Vec::new();
    if !r.classifier.is_empty() {
        let first = label(
            l,
            if r.classify_each_message {
                "sumEach"
            } else {
                "sumFirst"
            },
        )
        .replace("{{classifier}}", &short(&r.classifier));
        parts.push(
            first
                + &r.branches
                    .iter()
                    .map(|b| format!("{} → {}", b.label, describe(&b.target)))
                    .collect::<Vec<_>>()
                    .join(label(l, "sumSep")),
        );
    }
    parts.push(
        label(
            l,
            if r.classifier.is_empty() {
                "sumAlways"
            } else {
                "sumFallback"
            },
        )
        .replace("{{target}}", &describe(&r.fallback)),
    );
    for (t, k) in [(&r.after_edit, "sumAfterEdit"), (&r.retry_on, "sumRetry")] {
        if let Some(t) = t {
            parts.push(label(l, k).replace("{{target}}", &describe(t)));
        }
    }
    parts.join(label(l, "sumEnd")) + label(l, "sumEnd").trim()
}

pub(super) fn show(ui: &mut Ui, l: Lang, r: &mut Router, c: &Catalog) {
    ui.horizontal_wrapped(|ui| {
        ui.vertical(|ui| {
            field(ui, label(l, "name"), &mut r.name, "Router name");
        });
        ui.vertical(|ui| {
            ui.label(label(l, "id"));
            ui.horizontal(|ui| {
                ui.monospace("router/");
                let response = ui.add(egui::TextEdit::singleline(&mut r.id).desired_width(130.));
                mark(ui, &response, "Router id");
                if response.changed() {
                    r.id =
                        r.id.to_lowercase()
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                            .collect();
                }
            });
        });
        ui.checkbox(&mut r.enabled, label(l, "enabled"));
    });
    ui.label(summary(l, r));
    super::graph::show(ui, l, r, c);
}
