use crate::app::Lang;
use eframe::egui::{self, Ui};
use serde_json::Value;

pub(super) struct Rows {
    items: Vec<Item>,
    offsets: Vec<f32>,
    layout: (f32, f32, f32),
}
struct Item {
    title: String,
    description: Option<String>,
    status: Option<String>,
}

impl Rows {
    pub fn from_state(mut state: Value) -> Self {
        let array = if state.is_array() {
            state.as_array_mut()
        } else {
            state.get_mut("items").and_then(Value::as_array_mut)
        };
        let items = array
            .into_iter()
            .flatten()
            .map(|value| {
                let field = |key: &str| value.get(key).filter(|v| !v.is_null());
                let title = ["title", "text", "name"]
                    .into_iter()
                    .find_map(field)
                    .unwrap_or(value);
                Item {
                    title: super::display(title).into_owned(),
                    description: field("description").map(|v| super::display(v).into_owned()),
                    status: field("status").map(|v| super::display(v).into_owned()),
                }
            })
            .collect();
        Self {
            items,
            offsets: Vec::new(),
            layout: (0., 0., 0.),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, id: &str, lang: Lang) {
        if self.items.is_empty() {
            ui.weak(lang.t("No items", "暂无项目", "Нет записей"));
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt(("adapter-list", id))
            .show_viewport(ui, |ui, viewport| {
                let line = ui.text_style_height(&egui::TextStyle::Body);
                let gap = ui.spacing().item_spacing.y;
                let layout = (ui.available_width().round(), line, gap);
                if self.layout != layout || self.offsets.is_empty() {
                    self.layout = layout;
                    self.offsets.clear();
                    self.offsets.push(0.);
                    for item in &self.items {
                        let lines = 1
                            + usize::from(item.description.is_some())
                            + usize::from(item.status.is_some());
                        let estimate = (line + gap) * lines as f32 + gap + 6.;
                        self.offsets.push(self.offsets.last().unwrap() + estimate);
                    }
                }
                let last = self.items.len();
                let first = self
                    .offsets
                    .partition_point(|y| *y <= viewport.top())
                    .saturating_sub(1)
                    .min(last - 1);
                ui.set_min_height(self.offsets[last]);
                let top = ui.cursor().top();
                ui.add_space(self.offsets[first]);
                let mut shift = 0.;
                let mut after = first;
                for i in first..last {
                    if ui.cursor().top() - top > viewport.bottom() + line {
                        break;
                    }
                    let old_end = self.offsets[i + 1];
                    let begin = ui.cursor().top();
                    let item = &self.items[i];
                    ui.push_id(i, |ui| {
                        let _title = ui.add(
                            egui::Label::new(egui::RichText::new(&item.title).strong()).wrap(),
                        );
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(
                            ui,
                            &_title,
                            &format!("Adapter item {}", item.title),
                        );
                        for text in [&item.description, &item.status].into_iter().flatten() {
                            ui.add(egui::Label::new(egui::RichText::new(text).weak()).wrap());
                        }
                        ui.separator();
                    });
                    self.offsets[i + 1] = self.offsets[i] + (ui.cursor().top() - begin);
                    shift = self.offsets[i + 1] - old_end;
                    after = i + 1;
                }
                if shift.abs() > f32::EPSILON {
                    for offset in &mut self.offsets[after + 1..] {
                        *offset += shift;
                    }
                    ui.ctx().request_repaint();
                }
            });
    }
}
