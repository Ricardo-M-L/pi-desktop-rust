//! The same paged form runs in the desktop dialog and in the phone's docked composer.
use eframe::egui::{self, Button, RichText, Ui};
use serde_json::{Value, json};

#[derive(Default)]
struct Draft {
    choices: Vec<usize>,
    custom: bool,
    text: String,
}
impl Draft {
    fn ready(&self) -> bool {
        if self.custom {
            !self.text.trim().is_empty()
        } else {
            !self.choices.is_empty()
        }
    }
}

pub(crate) struct Form {
    drafts: Vec<Draft>,
    page: usize,
}
impl Form {
    pub(crate) fn new(request: &Value) -> Option<Self> {
        let rows = pi_remote_protocol::questionnaire::rows(request)?;
        let drafts = rows
            .iter()
            .map(|row| Draft {
                custom: row["options"].as_array().is_some_and(Vec::is_empty),
                ..Default::default()
            })
            .collect();
        Some(Self { drafts, page: 0 })
    }

    fn result(&self, rows: &[Value]) -> Option<Value> {
        if !self.drafts.iter().all(Draft::ready) {
            return None;
        }
        let answers: Vec<_> = rows
            .iter()
            .zip(&self.drafts)
            .enumerate()
            .map(|(i, (row, draft))| {
                let mut a = json!({"questionIndex": i, "question": row["question"]});
                if draft.custom {
                    a["kind"] = "custom".into();
                    a["answer"] = draft.text.trim().into();
                } else if row["multiSelect"] == true {
                    a["kind"] = "multi".into();
                    a["answer"] = Value::Null;
                    let picked: Vec<_> = draft
                        .choices
                        .iter()
                        .map(|&i| &row["options"][i]["label"])
                        .collect();
                    a["selected"] = json!(picked);
                } else {
                    a["kind"] = "option".into();
                    a["answer"] = row["options"][draft.choices[0]]["label"].clone();
                }
                a
            })
            .collect();
        Some(json!({"result":{"cancelled": false, "answers": answers}}))
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        request: &Value,
        language: &str,
        enabled: bool,
        cancel_label: Option<&str>,
        body_height: f32,
    ) -> Option<Value> {
        let rows = request["questions"].as_array()?;
        let t = |en, zh, ru| match language {
            "zh" => zh,
            "ru" => ru,
            _ => en,
        };
        let mut submit = false;
        let mut cancelled = false;
        ui.push_id((&request["id"].as_str(), "form"), |ui| {
            ui.spacing_mut().item_spacing.y = 7.;
            let muted = ui.visuals().weak_text_color();
            let accent = ui.visuals().hyperlink_color;
            let total = rows.len();
            let page = self.page;
            let row = &rows[page];
            let multi = row["multiSelect"] == true;
            let mut advance = false;
            egui::ScrollArea::vertical()
                .id_salt(("question-body", page))
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let editing_compact = self.drafts[page].custom && body_height < 155.;
                    if !editing_compact {
                        let header = row["header"]
                            .as_str()
                            .filter(|h| !h.trim().is_empty())
                            .unwrap_or(t("Questionnaire", "问卷", "Анкета"));
                        ui.horizontal_wrapped(|ui| {
                            if total > 1 {
                                egui::ComboBox::from_id_salt("question-page")
                                    .selected_text(RichText::new(header).color(accent).strong())
                                    .width((ui.available_width() * 0.70).min(260.))
                                    .show_ui(ui, |ui| {
                                        for (i, question) in rows.iter().enumerate() {
                                            let name = question["header"]
                                                .as_str()
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or_else(|| {
                                                    question["question"]
                                                        .as_str()
                                                        .unwrap_or_default()
                                                });
                                            let mark =
                                                if self.drafts[i].ready() { " ✓" } else { "" };
                                            ui.selectable_value(
                                                &mut self.page,
                                                i,
                                                format!("{}. {name}{mark}", i + 1),
                                            );
                                        }
                                    });
                            } else {
                                ui.label(RichText::new(header).color(accent).strong());
                            }
                            if total > 1 {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!("{} / {}", page + 1, total))
                                                .color(muted)
                                                .small(),
                                        );
                                    },
                                );
                            }
                        });
                        if total > 1 {
                            let available = ui.available_width();
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(available, 3.),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                rect,
                                2,
                                ui.visuals().widgets.inactive.bg_fill,
                            );
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(
                                    rect.min,
                                    egui::vec2(available * (page + 1) as f32 / total as f32, 3.),
                                ),
                                2,
                                accent,
                            );
                        }
                        ui.add_space(3.);
                        ui.label(
                            RichText::new(row["question"].as_str().unwrap_or_default())
                                .strong()
                                .size(19.),
                        );
                    }
                    let draft = &mut self.drafts[page];
                    let options = row["options"].as_array().unwrap();
                    if multi && !options.is_empty() {
                        ui.label(
                            RichText::new(t(
                                "Select all that apply",
                                "可选择多项",
                                "Можно выбрать несколько",
                            ))
                            .small()
                            .color(muted),
                        );
                    }
                    ui.push_id(page, |ui| {
                        ui.add_enabled_ui(enabled, |ui| {
                            if !draft.custom {
                                for (index, option) in options.iter().enumerate() {
                                    let label = option["label"].as_str().unwrap_or_default();
                                    let selected = !draft.custom && draft.choices.contains(&index);
                                    if option_row(
                                        ui,
                                        label,
                                        option["description"].as_str(),
                                        selected,
                                        multi,
                                    ) {
                                        draft.custom = false;
                                        if multi {
                                            match draft.choices.binary_search(&index) {
                                                Ok(i) => {
                                                    draft.choices.remove(i);
                                                }
                                                Err(i) => draft.choices.insert(i, index),
                                            }
                                        } else {
                                            draft.choices.clear();
                                            draft.choices.push(index);
                                            advance = true;
                                        }
                                    }
                                    if let Some(preview) =
                                        option["preview"].as_str().filter(|s| !s.is_empty())
                                    {
                                        ui.push_id(("preview", index), |ui| {
                                            egui::CollapsingHeader::new(t(
                                                "Preview",
                                                "预览",
                                                "Просмотр",
                                            ))
                                            .show(
                                                ui,
                                                |ui| {
                                                    ui.label(RichText::new(preview).monospace());
                                                },
                                            );
                                        });
                                    }
                                }
                            }
                            let choose_custom = !draft.custom
                                && !options.is_empty()
                                && ui
                                    .radio(
                                        false,
                                        t("Write my own answer", "填写其他答案", "Свой ответ"),
                                    )
                                    .clicked();
                            if choose_custom {
                                draft.custom = true;
                            }
                            if draft.custom {
                                let edit = ui.add(
                                    egui::TextEdit::multiline(&mut draft.text)
                                        .id(ui.id().with("answer"))
                                        .hint_text(t("Your answer", "你的答案", "Ваш ответ"))
                                        .desired_rows(2)
                                        .desired_width(f32::INFINITY)
                                        .margin(egui::Margin::symmetric(9, 7)),
                                );
                                if choose_custom {
                                    edit.request_focus();
                                }
                                if edit.has_focus() {
                                    // Android applies keyboard insets after the field gains focus.
                                    let height_id = edit.id.with("visible-height");
                                    let height = ui.clip_rect().height().round() as i32;
                                    let resized = ui.data_mut(|d| {
                                        let previous = d.get_temp::<i32>(height_id);
                                        d.insert_temp(height_id, height);
                                        previous != Some(height)
                                    });
                                    if resized || edit.gained_focus() || edit.changed() {
                                        edit.scroll_to_me_animation(
                                            Some(egui::Align::Center),
                                            egui::style::ScrollAnimation::none(),
                                        );
                                    }
                                }
                                if !options.is_empty()
                                    && ui
                                        .link(t("Choose an option", "返回选项", "Выбрать вариант"))
                                        .clicked()
                                {
                                    draft.custom = false;
                                }
                            }
                        })
                    });
                });
            let next = page + 1 < total;
            let ready = self.drafts[page].ready();
            ui.add_space(3.);
            ui.horizontal_wrapped(|ui| {
                if page > 0
                    && ui
                        .add(
                            Button::new(t("Back", "上一题", "Назад"))
                                .min_size(egui::vec2(66., 34.)),
                        )
                        .clicked()
                {
                    self.page -= 1;
                }
                if let Some(label) = cancel_label {
                    cancelled = ui.button(label).clicked();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let caption = if next {
                        t("Next", "下一题", "Далее")
                    } else {
                        t("Submit answers", "提交答案", "Отправить")
                    };
                    let ink = if egui::Rgba::from(accent).intensity() > 0.179 {
                        egui::Color32::BLACK
                    } else {
                        egui::Color32::WHITE
                    };
                    let active = if next {
                        ready || !enabled
                    } else {
                        enabled && self.drafts.iter().all(Draft::ready)
                    };
                    let button = Button::new(RichText::new(caption).strong().color(ink))
                        .fill(accent)
                        .min_size(egui::vec2(90., 34.))
                        .corner_radius(8);
                    if ui.add_enabled(active, button).clicked() {
                        if next {
                            self.page += 1;
                        } else {
                            submit = true;
                        }
                    }
                });
            });
            if advance && next {
                self.page = page + 1;
            }
        });
        if cancelled {
            Some(json!({"cancelled":true}))
        } else if submit {
            self.result(rows)
        } else {
            None
        }
    }
}

fn option_row(ui: &mut Ui, title: &str, detail: Option<&str>, selected: bool, multi: bool) -> bool {
    let accent = ui.visuals().hyperlink_color;
    let surface = ui.visuals().extreme_bg_color;
    let fill = if selected {
        surface.lerp_to_gamma(accent, 0.12)
    } else {
        surface
    };
    let border = if selected {
        accent
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke.color
    };
    let card = egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (mark, _) = ui.allocate_exact_size(egui::vec2(16., 20.), egui::Sense::hover());
                let center = mark.center();
                let stroke = egui::Stroke::new(
                    1.5_f32,
                    if selected {
                        accent
                    } else {
                        ui.visuals().weak_text_color()
                    },
                );
                if multi {
                    let rect = egui::Rect::from_center_size(center, egui::vec2(14., 14.));
                    ui.painter()
                        .rect_stroke(rect, 3, stroke, egui::StrokeKind::Inside);
                    if selected {
                        ui.painter().line_segment(
                            [center + egui::vec2(-4., 0.), center + egui::vec2(-1., 3.)],
                            stroke,
                        );
                        ui.painter().line_segment(
                            [center + egui::vec2(-1., 3.), center + egui::vec2(4., -3.)],
                            stroke,
                        );
                    }
                } else {
                    ui.painter().circle_stroke(center, 6.5, stroke);
                    if selected {
                        ui.painter().circle_filled(center, 3.3, accent);
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.label(RichText::new(title).strong());
                    if let Some(s) = detail.filter(|s| !s.is_empty()) {
                        ui.label(
                            RichText::new(s)
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                });
            });
        });
    let response = card
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            if multi {
                egui::WidgetType::Checkbox
            } else {
                egui::WidgetType::RadioButton
            },
            ui.is_enabled(),
            selected,
            title,
        )
    });
    if response.has_focus() || response.hovered() {
        ui.painter().rect_stroke(
            response.rect,
            9,
            egui::Stroke::new(1.5_f32, accent),
            egui::StrokeKind::Inside,
        );
    }
    response.clicked()
}
