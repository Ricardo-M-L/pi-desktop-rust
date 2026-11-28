//! Measure translated node contents, then connect their actual edges in the native canvas.
use super::{Branch, Catalog, Router, Target, editor, label};
use crate::{app::Lang, model_settings::target as mark};
use eframe::egui::{self, Align, Color32, Layout, Pos2, Rect, Stroke, Ui, UiBuilder, pos2, vec2};

const GAP: f32 = 10.;
const INPUT: f32 = 138.;
const CLASSIFIER: f32 = 238.;
const OUTPUT: f32 = 286.;
const ARROW: f32 = 28.;
const FAN: f32 = 36.;
const WIDTH: f32 = INPUT + ARROW + CLASSIFIER + FAN + OUTPUT;

#[derive(Clone, Default)]
struct Heights {
    input: f32,
    classifier: f32,
    targets: Vec<f32>,
}

fn box_at(
    ui: &mut Ui,
    area: Rect,
    id: &str,
    invalid: bool,
    contents: impl FnOnce(&mut Ui),
) -> Rect {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(area)
            .layout(Layout::top_down(Align::Min)),
    );
    let mut stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    if invalid {
        stroke.color = ui.visuals().error_fg_color;
    }
    let frame = egui::Frame::group(ui.style())
        .inner_margin(9.)
        .corner_radius(7.)
        .fill(ui.visuals().panel_fill)
        .stroke(stroke);
    let response = frame
        .show(&mut child, |ui| {
            ui.set_width((area.width() - 2. * (9. + stroke.width)).max(1.));
            contents(ui);
        })
        .response;
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, &response, id);
    response.rect
}

fn classifier(ui: &mut Ui, l: Lang, r: &mut Router, c: &Catalog) {
    ui.strong(label(l, "classifier"));
    ui.weak(label(l, "classifierHint"));
    editor::select_model(
        ui,
        l,
        &c.classifiers,
        &mut r.classifier,
        "Router classifier",
        true,
        ui.available_width(),
    );
    if c.classifiers.is_empty() {
        ui.weak(label(l, "noClassifiers"));
    }
    if r.classifier.is_empty() {
        return;
    }
    if let Some(row) = c
        .classifiers
        .iter()
        .find(|choice| choice.key == r.classifier && !choice.available)
    {
        ui.weak(label(l, "classifierNoKey").replace("{{provider}}", &row.provider));
    }
    ui.label(label(l, "question"));
    let field = ui.add(
        egui::TextEdit::multiline(&mut r.question)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    mark(ui, &field, "Router question");
    ui.checkbox(&mut r.classify_each_message, label(l, "eachMessage"));
}

fn branch(ui: &mut Ui, l: Lang, c: &Catalog, b: &mut Branch, i: usize, can_remove: bool) -> bool {
    let mut remove = false;
    ui.set_min_height(75.);
    ui.add_space(3.);
    ui.horizontal(|ui| {
        let label_width = (ui.available_width() * 0.32).max(48.);
        let text = ui.add(egui::TextEdit::singleline(&mut b.label).desired_width(label_width));
        mark(ui, &text, &format!("Router branch {i} label"));
        if text.changed() {
            b.label
                .retain(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        }
        let remaining = (ui.available_width() - 48.).max(30.);
        let criteria = ui.add(
            egui::TextEdit::singleline(&mut b.criteria)
                .hint_text(label(l, "criteria"))
                .desired_width(remaining),
        );
        mark(ui, &criteria, &format!("Router branch {i} criteria"));
        remove = ui
            .add_enabled(can_remove, egui::Button::new("×").small())
            .clicked();
    });
    editor::target(ui, l, c, &mut b.target, &format!("branch {i}"));
    remove
}

fn line(ui: &Ui, start: Pos2, end: Pos2, arrow: bool) {
    let color = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let stroke = Stroke::new(1.25_f32, color);
    let middle = (start.x + end.x) * 0.5;
    let tip = if arrow { end - vec2(2., 0.) } else { end };
    ui.painter()
        .add(egui::epaint::CubicBezierShape::from_points_stroke(
            [start, pos2(middle, start.y), pos2(middle, tip.y), tip],
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    if arrow {
        ui.painter()
            .line_segment([tip - vec2(5., 3.5), tip], stroke);
        ui.painter()
            .line_segment([tip - vec2(5., -3.5), tip], stroke);
    }
}

fn node(x: f32, top: f32, width: f32, height: f32) -> Rect {
    Rect::from_min_size(pos2(x, top), vec2(width, height))
}

fn draw(ui: &mut Ui, l: Lang, r: &mut Router, c: &Catalog, width: f32) {
    let classified = !r.classifier.is_empty();
    let branches = if classified { r.branches.len() } else { 0 };
    let key = ui.id().with(("routing-node-heights", classified));
    let stored = ui.ctx().data(|m| m.get_temp::<Heights>(key));
    let mut heights = stored.unwrap_or_else(|| Heights {
        input: 54.,
        classifier: if classified { 170. } else { 80. },
        targets: Vec::new(),
    });
    let resized = heights.targets.len() != branches + 1;
    heights.targets.resize(branches + 1, 96.);
    let output_height = heights.targets.iter().sum::<f32>() + GAP * (branches as f32);
    let content_height = heights.classifier.max(heights.input).max(output_height);
    let add_height = if classified {
        ui.spacing().interact_size.y + GAP
    } else {
        0.
    };
    let (outer, _) = ui.allocate_exact_size(
        vec2(width, content_height + add_height),
        egui::Sense::hover(),
    );
    let top = outer.top();
    let x = outer.left();
    let center = top + content_height / 2.;
    let source = box_at(
        ui,
        node(x, center - heights.input / 2., INPUT, heights.input),
        "Router graph input",
        false,
        |ui| {
            ui.strong(label(l, "userMessage"));
            ui.weak(label(l, "userMessageHint"));
        },
    );
    let mid = box_at(
        ui,
        node(
            x + INPUT + ARROW,
            center - heights.classifier / 2.,
            CLASSIFIER,
            heights.classifier,
        ),
        "Router graph classifier",
        false,
        |ui| classifier(ui, l, r, c),
    );
    line(ui, source.right_center(), mid.left_center(), true);
    let output_x = mid.left() + CLASSIFIER + FAN;
    let w = (outer.right() - output_x).min(320.);
    let mut y = center - output_height / 2.;
    let mut measured = Heights {
        input: source.height(),
        classifier: mid.height(),
        targets: Vec::with_capacity(branches + 1),
    };
    let mut remove = None;
    for (i, b) in r.branches.iter_mut().take(branches).enumerate() {
        let rect = box_at(
            ui,
            node(output_x, y, w, heights.targets[i]),
            &format!("Router graph branch {i}"),
            b.target.model.is_empty(),
            |ui| {
                if branch(ui, l, c, b, i, branches > 2) {
                    remove = Some(i);
                }
            },
        );
        measured.targets.push(rect.height());
        line(ui, mid.right_center(), rect.left_center(), false);
        y += heights.targets[i] + GAP;
    }
    let fallback = box_at(
        ui,
        node(output_x, y, w, heights.targets[branches]),
        "Router graph fallback",
        r.fallback.model.is_empty(),
        |ui| {
            ui.strong(label(l, "fallback"));
            ui.weak(label(
                l,
                if classified {
                    "fallbackHint"
                } else {
                    "fallbackOnly"
                },
            ));
            editor::target(ui, l, c, &mut r.fallback, "fallback");
        },
    );
    measured.targets.push(fallback.height());
    line(ui, mid.right_center(), fallback.left_center(), !classified);
    if classified {
        let mut add = ui.new_child(
            UiBuilder::new()
                .id_salt("add-branch")
                .max_rect(node(output_x, top + content_height + 3., w, add_height))
                .layout(Layout::top_down(Align::Min)),
        );
        if editor::button(&mut add, label(l, "addBranch"), "Router add branch") {
            r.branches.push(Branch {
                label: format!("branch{}", branches + 1),
                criteria: String::new(),
                target: Target::new("", "inherit"),
            });
        }
    }
    if let Some(i) = remove {
        r.branches.remove(i);
    }
    let changed = (measured.input - heights.input).abs() > 0.5
        || (measured.classifier - heights.classifier).abs() > 0.5
        || measured
            .targets
            .iter()
            .zip(&heights.targets)
            .any(|(a, b)| (a - b).abs() > 0.5);
    if changed || resized {
        ui.ctx().data_mut(|d| d.insert_temp(key, measured));
        ui.ctx().request_repaint();
    }
}

// One repeated GPU texture draws the entire dot pattern, including during horizontal scrolling.
fn paint_grid(
    ui: &Ui,
    background: egui::layers::ShapeIdx,
    dots: egui::layers::ShapeIdx,
    rect: Rect,
) {
    let painter = ui.painter();
    let base = ui
        .visuals()
        .panel_fill
        .lerp_to_gamma(ui.visuals().faint_bg_color, 0.45);
    painter.set(
        background,
        egui::Shape::rect_filled(rect.shrink(1.), 7., base),
    );
    let visible = rect.shrink(2.).intersect(ui.clip_rect());
    if !visible.is_positive() {
        return;
    }
    let key = egui::Id::new("model-router-dot-texture");
    let cached = ui
        .ctx()
        .data(|data| data.get_temp::<egui::TextureHandle>(key));
    let tile = cached.unwrap_or_else(|| {
        let mut image = egui::ColorImage::filled([32, 32], Color32::TRANSPARENT);
        for y in 13..19 {
            for x in 13..19 {
                let distance = (x as f32 - 15.5).hypot(y as f32 - 15.5);
                let opacity = (2.5 - distance).clamp(0., 1.);
                image[(x, y)] = Color32::from_white_alpha((255. * opacity).round() as u8);
            }
        }
        let tile =
            ui.ctx()
                .load_texture("Routing grid", image, egui::TextureOptions::LINEAR_REPEAT);
        ui.ctx()
            .data_mut(|data| data.insert_temp(key, tile.clone()));
        tile
    });
    let uv = Rect::from_min_max(
        ((visible.min - rect.min) / 16.).to_pos2(),
        ((visible.max - rect.min) / 16.).to_pos2(),
    );
    let mut mesh = egui::Mesh::with_texture(tile.id());
    mesh.add_rect_with_uv(
        visible,
        uv,
        ui.visuals().weak_text_color().gamma_multiply(0.16),
    );
    painter.set(dots, egui::Shape::mesh(mesh));
}

pub(super) fn show(ui: &mut Ui, l: Lang, r: &mut Router, c: &Catalog) {
    let width = (ui.available_width() - 34.).clamp(WIDTH, 970.);
    egui::ScrollArea::horizontal()
        .id_salt("router-diagram-scroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let background = ui.painter().add(egui::Shape::Noop);
            let dots = ui.painter().add(egui::Shape::Noop);
            let canvas = egui::Frame::group(ui.style())
                .inner_margin(12.)
                .fill(Color32::TRANSPARENT)
                .show(ui, |ui| {
                    ui.set_width(width);
                    draw(ui, l, r, c, width);
                    ui.add_space(10.);
                    ui.columns(2, |cols| {
                        editor::extra(
                            &mut cols[0],
                            l,
                            c,
                            &mut r.after_edit,
                            "afterEdit",
                            "afterEditHint",
                        );
                        editor::extra(
                            &mut cols[1],
                            l,
                            c,
                            &mut r.retry_on,
                            "retryOn",
                            "retryOnHint",
                        );
                    });
                });
            paint_grid(ui, background, dots, canvas.response.rect);
        });
}
