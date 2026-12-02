use crate::{app::Lang, conversation::Dialog, theme};
use eframe::egui::{self, Align, Button, Color32, Context, Layout, RichText, Ui, vec2};
use serde_json::{Value, json};

pub(super) fn show(
    ctx: &Context,
    dialog: &mut Dialog,
    lang: Lang,
    root: &std::path::Path,
) -> Option<Value> {
    let colors = theme::current(ctx);
    let request = &dialog.req;
    let id = egui::Id::new(("extension-dialog", request["id"].as_str()));
    let max_width = if dialog.review.is_some() {
        536.
    } else if dialog.form.is_some() {
        496.
    } else {
        432.
    };
    let width = (ctx.content_rect().width() - 68.).clamp(120., max_width);
    let height = (ctx.content_rect().height() * 0.6).max(75.);
    let frame = egui::Frame::window(&ctx.style())
        .fill(colors.surface)
        .stroke(egui::Stroke::new(1.0_f32, colors.border))
        .corner_radius(14)
        .inner_margin(20);
    let mut reply = None;
    let modal = egui::Modal::new(id).frame(frame).show(ctx, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 9.;
        if let Some(review) = &mut dialog.review {
            let root = root.to_owned();
            let height = (ctx.content_rect().height() - 90.).clamp(96., 580.);
            match review.show(
                ui,
                request,
                lang.code(),
                true,
                false,
                height,
                move |source| crate::review_preview::load(&root, &source),
            ) {
                Some(crate::image_review::Action::Submit(value)) => reply = Some(value),
                Some(crate::image_review::Action::Cancel) => {
                    reply = Some(json!({"cancelled":true}))
                }
                Some(crate::image_review::Action::Later) => dialog.deferred = true,
                None => {}
            }
            return;
        }
        if dialog.form.is_none() {
            ui.label(
                RichText::new(request["title"].as_str().unwrap_or("Pi"))
                    .size(19.)
                    .strong(),
            );
        }
        let method = request["method"].as_str();
        if let Some(form) = &mut dialog.form {
            reply = form.show(
                ui,
                request,
                lang.code(),
                true,
                Some(lang.t("Cancel", "取消", "Отмена")),
                height,
            );
            return;
        }
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if let Some(message) = request["message"].as_str() {
                    ui.label(RichText::new(message).color(colors.muted));
                }
                match method {
                    Some("select") => {
                        for option in request["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                        {
                            let response = ui.add_sized([width, 34.], Button::new(option).wrap());
                            if response.clicked() {
                                reply = Some(json!({"value":option}));
                            }
                        }
                    }
                    Some("input" | "editor") => {
                        let field = if method == Some("editor") {
                            egui::TextEdit::multiline(&mut dialog.input).desired_rows(5)
                        } else {
                            egui::TextEdit::singleline(&mut dialog.input)
                        };
                        let response = ui.add(
                            field
                                .id(id.with("text"))
                                .desired_width(f32::INFINITY)
                                .hint_text(request["placeholder"].as_str().unwrap_or(""))
                                .margin(egui::Margin::symmetric(8, 7)),
                        );
                        if method == Some("input")
                            && response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            reply = Some(json!({"value":dialog.input}));
                        }
                    }
                    _ => {}
                }
            });
        ui.add_space(3.);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let confirm = method == Some("confirm");
            if confirm || matches!(method, Some("input" | "editor")) {
                let caption = if confirm {
                    lang.t("Confirm", "确认", "Подтвердить")
                } else {
                    lang.t("Submit", "提交", "Отправить")
                };
                let ink = if egui::Rgba::from(colors.accent).intensity() > 0.179 {
                    Color32::BLACK
                } else {
                    Color32::WHITE
                };
                let action = Button::new(RichText::new(caption).color(ink).strong())
                    .fill(colors.accent)
                    .min_size(vec2(78., 32.))
                    .corner_radius(8);
                if clicked(ui, action, "Extension accept") {
                    reply = Some(if confirm {
                        json!({"confirmed":true})
                    } else {
                        json!({"value":dialog.input})
                    });
                }
            }
            let cancel = Button::new(lang.t("Cancel", "取消", "Отмена"))
                .min_size(vec2(72., 32.))
                .corner_radius(8);
            if clicked(ui, cancel, "Extension cancel") {
                reply = Some(if confirm {
                    json!({"confirmed":false})
                } else {
                    json!({"cancelled":true})
                });
            }
        });
    });
    if modal.backdrop_response.clicked() {
        if dialog.review.is_some() {
            dialog.deferred = true;
        } else {
            reply = Some(json!({"cancelled":true}));
        }
    }
    reply
}

fn clicked(ui: &mut Ui, button: Button<'_>, _target: &str) -> bool {
    let response = ui.add(button);
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, &response, _target);
    response.clicked()
}
