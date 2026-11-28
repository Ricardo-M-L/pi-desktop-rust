use super::{Branch, Catalog, Choice, Router, Target, label};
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

fn select_model(
    ui: &mut Ui,
    l: Lang,
    rows: &[Choice],
    selected: &mut String,
    id: &str,
    classifier: bool,
) {
    let empty = label(
        l,
        if classifier {
            "noClassifier"
        } else {
            "pickModel"
        },
    );
    let shown = if selected.is_empty() {
        empty
    } else {
        selected.as_str()
    };
    let combo = egui::ComboBox::from_id_salt(id)
        .width(ui.available_width().min(320.0))
        .selected_text(shown)
        .show_ui(ui, |ui| {
            if classifier {
                let r = ui.selectable_value(selected, String::new(), empty);
                mark(ui, &r, "Router no classifier");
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
                        let r = ui.selectable_label(&*selected == &row.key, text);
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

fn target(ui: &mut Ui, l: Lang, c: &Catalog, value: &mut Target, id: &str) {
    select_model(
        ui,
        l,
        &c.models,
        &mut value.model,
        &format!("Router {id} model"),
        false,
    );
    let level = |v: &str| {
        if v == "inherit" {
            label(l, "inherit").to_owned()
        } else {
            v.to_owned()
        }
    };
    egui::ComboBox::from_id_salt((id, "thinking"))
        .selected_text(level(&value.thinking))
        .show_ui(ui, |ui| {
            for v in [
                "inherit", "off", "minimal", "low", "medium", "high", "xhigh", "max",
            ] {
                ui.selectable_value(&mut value.thinking, v.to_string(), level(v));
            }
        });
    if value.model.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, label(l, "needModel"));
    }
}

fn extra(ui: &mut Ui, l: Lang, c: &Catalog, value: &mut Option<Target>, id: &str, hint: &str) {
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
    ui.label(summary(l, r));
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut r.enabled, label(l, "enabled"));
        field(ui, label(l, "name"), &mut r.name, "Router name");
        if field(ui, label(l, "id"), &mut r.id, "Router id") {
            r.id =
                r.id.to_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect();
        }
    });
    ui.group(|ui| {
        ui.strong(label(l, "classifier"));
        ui.weak(label(l, "classifierHint"));
        select_model(
            ui,
            l,
            &c.classifiers,
            &mut r.classifier,
            "Router classifier",
            true,
        );
        if !r.classifier.is_empty() {
            if let Some(unavailable) = c
                .classifiers
                .iter()
                .find(|ch| ch.key == r.classifier && !ch.available)
            {
                ui.weak(label(l, "classifierNoKey").replace("{{provider}}", &unavailable.provider));
            }
            ui.label(label(l, "question"));
            let question = ui.add(egui::TextEdit::multiline(&mut r.question).desired_rows(2));
            mark(ui, &question, "Router question");
            ui.checkbox(&mut r.classify_each_message, label(l, "eachMessage"));
            let mut remove = None;
            let can_remove = r.branches.len() > 2;
            for (i, b) in r.branches.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            let text = ui.text_edit_singleline(&mut b.label);
                            mark(ui, &text, &format!("Router branch {i} label"));
                            if text.changed() {
                                b.label.retain(|c| {
                                    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
                                });
                            }
                            if ui
                                .add_enabled(can_remove, egui::Button::new("×").small())
                                .clicked()
                            {
                                remove = Some(i);
                            }
                        });
                        field(
                            ui,
                            label(l, "criteria"),
                            &mut b.criteria,
                            &format!("Router branch {i} criteria"),
                        );
                        target(ui, l, c, &mut b.target, &format!("branch {i}"));
                    })
                });
            }
            if let Some(i) = remove {
                r.branches.remove(i);
            }
            if button(ui, label(l, "addBranch"), "Router add branch") {
                r.branches.push(Branch {
                    label: format!("branch{}", r.branches.len() + 1),
                    criteria: String::new(),
                    target: Target::new("", "inherit"),
                });
            }
        }
    });
    ui.group(|ui| {
        ui.strong(label(l, "fallback"));
        ui.weak(label(
            l,
            if r.classifier.is_empty() {
                "fallbackOnly"
            } else {
                "fallbackHint"
            },
        ));
        target(ui, l, c, &mut r.fallback, "fallback");
    });
    extra(ui, l, c, &mut r.after_edit, "afterEdit", "afterEditHint");
    extra(ui, l, c, &mut r.retry_on, "retryOn", "retryOnHint");
}
