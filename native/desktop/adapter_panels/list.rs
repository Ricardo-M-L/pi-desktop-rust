use crate::app::Lang;
use eframe::egui::{self, Ui};
use serde_json::Value;

pub(super) struct Rows {
    items: Vec<Item>,
    rows: crate::virtual_rows::VirtualRows,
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
            rows: Default::default(),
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
                self.rows.show(
                    ui,
                    viewport,
                    &self.items,
                    |item, line, gap| {
                        let lines = 1
                            + usize::from(item.description.is_some())
                            + usize::from(item.status.is_some());
                        (line + gap) * lines as f32 + gap + 6.
                    },
                    |ui, i, item| {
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
                    },
                );
            });
    }
}
