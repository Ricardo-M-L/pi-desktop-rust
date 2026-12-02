//! Shared image decision card. A request owns one background decode and one GPU texture.
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, Align2, Button, ColorImage, RichText, Stroke, TextureHandle, Ui, vec2};
use serde_json::{Value, json};
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(crate) const BYTE_LIMIT: usize = 8 << 20;

pub(crate) fn inline_bytes(source: &str) -> anyhow::Result<Vec<u8>> {
    let encoded = if source.starts_with("data:") {
        let (header, body) = source
            .split_once(',')
            .ok_or_else(|| anyhow::anyhow!("Missing image body"))?;
        anyhow::ensure!(
            header.starts_with("data:image/") && header.ends_with(";base64"),
            "Unsupported image encoding"
        );
        body
    } else {
        source
    };
    anyhow::ensure!(
        encoded.len() <= BYTE_LIMIT.div_ceil(3) * 4,
        "Image exceeds 8 MiB"
    );
    let bytes = STANDARD.decode(encoded)?;
    anyhow::ensure!(
        !bytes.is_empty() && bytes.len() <= BYTE_LIMIT,
        "Invalid image size"
    );
    Ok(bytes)
}

#[derive(Default)]
enum Preview {
    #[default]
    New,
    Loading(Receiver<Option<ColorImage>>),
    Ready(TextureHandle),
    Failed,
}

#[derive(Default)]
pub(crate) struct Review {
    preview: Preview,
    selected: Option<usize>,
    feedback: String,
}

pub(crate) enum Action {
    Submit(Value),
    Cancel,
    Later,
}

fn tr<'a>(lang: &str, en: &'a str, zh: &'a str, ru: &'a str) -> &'a str {
    match lang {
        "zh" => zh,
        "ru" => ru,
        _ => en,
    }
}

impl Review {
    pub fn new(request: &Value) -> Option<Self> {
        pi_remote_protocol::image_review::options(request).map(|_| Self::default())
    }

    fn preview(
        &mut self,
        ui: &mut Ui,
        request: &Value,
        lang: &str,
        height: f32,
        load: impl FnOnce(String) -> anyhow::Result<ColorImage> + Send + 'static,
    ) {
        if matches!(self.preview, Preview::New) {
            let source = request["image"].as_str().unwrap_or_default().trim();
            if source.is_empty() || source.len() > BYTE_LIMIT.div_ceil(3) * 4 + 128 {
                self.preview = Preview::Failed;
            } else {
                let source = source.to_owned();
                let ctx = ui.ctx().clone();
                let (tx, rx) = mpsc::sync_channel(1);
                self.preview = Preview::Loading(rx);
                std::thread::spawn(move || {
                    if tx.send(load(source).ok()).is_ok() {
                        ctx.request_repaint();
                    }
                });
            }
        }
        if let Preview::Loading(rx) = &self.preview {
            match rx.try_recv() {
                Ok(Some(image)) => {
                    self.preview = Preview::Ready(ui.ctx().load_texture(
                        format!("review-{}", request["id"].as_str().unwrap_or_default()),
                        image,
                        egui::TextureOptions::LINEAR,
                    ))
                }
                Ok(None) | Err(TryRecvError::Disconnected) => self.preview = Preview::Failed,
                Err(TryRecvError::Empty) => {}
            }
        }
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
        let v = ui.visuals();
        ui.painter().rect(
            rect,
            9,
            v.faint_bg_color,
            v.widgets.noninteractive.bg_stroke,
            egui::StrokeKind::Inside,
        );
        if let Preview::Ready(texture) = &self.preview {
            let size = texture.size_vec2();
            let inner = rect.shrink(4.);
            let scale = (inner.width() / size.x).min(inner.height() / size.y);
            let target = Align2::CENTER_CENTER.align_size_within_rect(size * scale, inner);
            ui.put(
                target,
                egui::Image::new((texture.id(), target.size())).corner_radius(5),
            );
        } else {
            let label = if matches!(self.preview, Preview::Failed) {
                tr(
                    lang,
                    "Preview unavailable",
                    "无法预览这张图片",
                    "Предпросмотр недоступен",
                )
            } else {
                tr(
                    lang,
                    "Loading image…",
                    "正在载入图片…",
                    "Загрузка изображения…",
                )
            };
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(14.),
                v.weak_text_color(),
            );
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        request: &Value,
        lang: &str,
        enabled: bool,
        compact: bool,
        height: f32,
        load: impl FnOnce(String) -> anyhow::Result<ColorImage> + Send + 'static,
    ) -> Option<Action> {
        let t = |en, zh, ru| tr(lang, en, zh, ru);
        let mut action = None;
        let title = request["title"].as_str().unwrap_or_default();
        let bottom = if request["allowFeedback"] == true {
            if compact { 94. } else { 112. }
        } else {
            54.
        };
        egui::ScrollArea::vertical()
            .id_salt(("review-body", &request["id"].as_str()))
            .max_height((height - bottom).max(68.))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                ui.label(
                    RichText::new(title)
                        .size(if compact { 19. } else { 23. })
                        .strong(),
                );
                if let Some(question) = request["question"].as_str().filter(|q| !q.is_empty()) {
                    ui.label(question);
                }
                if let Some(context) = request["context"].as_str().filter(|s| !s.is_empty()) {
                    ui.weak(context);
                }
                let preview_height = if compact {
                    (height - 300.).clamp(56., 145.)
                } else {
                    (height * 0.37).clamp(96., 260.)
                };
                self.preview(ui, request, lang, preview_height, load);
                let labels = request["options"]
                    .as_array()
                    .expect("validated image review");
                for (row, pair) in labels.chunks(2).enumerate() {
                    ui.columns(2, |cols| {
                        for (col, label) in pair.iter().enumerate() {
                            let i = 2 * row + col;
                            let selected = self.selected == Some(i);
                            let col_ui = &mut cols[col];
                            let visuals = col_ui.visuals();
                            let mut button = Button::new(label.as_str().unwrap_or_default())
                                .wrap()
                                .min_size(vec2(
                                    col_ui.available_width(),
                                    if compact { 38. } else { 35. },
                                ))
                                .corner_radius(7);
                            if selected {
                                button = button
                                    .fill(visuals.selection.bg_fill)
                                    .stroke(Stroke::new(1.5_f32, visuals.selection.stroke.color));
                            }
                            let option = col_ui.add_enabled(enabled, button.selected(selected));
                            #[cfg(feature = "qa-input")]
                            crate::qa_input::target_widget(
                                col_ui,
                                &option,
                                &format!("Review option {i}"),
                            );
                            if option.clicked() {
                                self.selected = Some(i);
                            }
                        }
                    });
                }
            });
        if request["allowFeedback"] == true {
            let edit = if compact {
                egui::TextEdit::singleline(&mut self.feedback)
            } else {
                egui::TextEdit::multiline(&mut self.feedback).desired_rows(2)
            };
            ui.add_enabled(
                enabled,
                edit.id_salt(("review-feedback", request["id"].as_str()))
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(9, 7))
                    .hint_text(t(
                        "Add feedback (optional)",
                        "补充反馈（选填）",
                        "Комментарий (необязательно)",
                    )),
            );
        }
        ui.add_space(4.);
        ui.separator();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let accent = ui.visuals().hyperlink_color;
            let ink = if egui::Rgba::from(accent).intensity() > 0.179 {
                egui::Color32::BLACK
            } else {
                egui::Color32::WHITE
            };
            let submit = Button::new(
                RichText::new(t("Submit", "提交", "Отправить"))
                    .color(ink)
                    .strong(),
            )
            .fill(accent)
            .corner_radius(7)
            .min_size(vec2(if compact { 70. } else { 88. }, 36.));
            let submitted = ui.add_enabled(enabled && self.selected.is_some(), submit);
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &submitted, "Review submit");
            if submitted.clicked()
                && let Some(i) = self.selected
            {
                let mut result = json!({
                    "choice": pi_remote_protocol::image_review::CHOICES[i],
                    "label": request["options"][i],
                });
                if request["allowFeedback"] == true
                    && (!compact || !self.feedback.trim().is_empty())
                {
                    result["feedback"] = self.feedback.clone().into();
                }
                action = Some(Action::Submit(json!({"result": result})));
            }
            let cancel = Button::new(t("Cancel", "取消", "Отмена"))
                .corner_radius(7)
                .min_size(vec2(62., 36.));
            if ui.add_enabled(enabled, cancel).clicked() {
                action = Some(Action::Cancel);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let later = ui
                    .add(Button::new(t("Answer later", "稍后回答", "Ответить позже")).frame(false));
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(ui, &later, "Defer image review");
                if later.clicked() {
                    action = Some(Action::Later);
                }
            });
        });
        action
    }
}
