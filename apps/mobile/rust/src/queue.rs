//! Controls for inspecting pending input without leaving the conversation.
use eframe::egui::{self, Button, Color32, FontId, Id, RichText, Sense, Ui, vec2};
use serde_json::Value;

pub(super) enum Pick {
    Edit(usize),
    Remove(usize),
    RestoreAll,
}

pub(super) fn messages<'a>(queue: &'a Value, lane: &str) -> impl Iterator<Item = &'a str> {
    queue[lane]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|message| !message.is_empty())
}

fn message_button(ui: &mut Ui, message: &str) -> bool {
    // Only the preview is bounded. Editing restores the original text from the worker.
    let mut chars = message.chars();
    let mut preview: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    let width = ui.available_width().max(1.);
    let ink = ui.visuals().text_color();
    let mut job = egui::text::LayoutJob::simple(preview, FontId::proportional(15.), ink, width);
    job.wrap.max_rows = 2;
    let text = ui.painter().layout_job(job);
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, (text.size().y + 8.).max(44.)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text.text()));
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, 6, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - text.size().y * 0.5),
        text,
        ink,
    );
    response.clicked()
}

pub(super) fn picker(
    ui: &Ui,
    id: Id,
    queue: &Value,
    chinese: bool,
    open: &mut bool,
) -> Option<Pick> {
    if !*open {
        return None;
    }
    let bounds = ui.ctx().content_rect();
    let padding = if bounds.width() < 240. || bounds.height() < 320. {
        8
    } else {
        18
    };
    let width = (bounds.width() - 2. * f32::from(padding) - 28.).clamp(60., 380.);
    let frame = egui::Frame::new()
        .fill(ui.visuals().window_fill)
        .corner_radius(18)
        .inner_margin(padding);
    let mut pick = None;
    let dialog = egui::Modal::new(id)
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(90))
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            ui.label(
                RichText::new(if chinese {
                    "排队消息"
                } else {
                    "Queued messages"
                })
                .size(19.)
                .strong(),
            );
            ui.label(
                RichText::new(if chinese {
                    "点按消息取回编辑"
                } else {
                    "Tap a message to edit"
                })
                .small()
                .weak(),
            );
            ui.add_space(2.);
            let mut index = 0;
            egui::ScrollArea::vertical()
                .id_salt(id)
                .min_scrolled_height(32.)
                .max_height((bounds.height() - 180.).clamp(32., 340.))
                .show(ui, |ui| {
                    for (lane, label) in [
                        ("steering", if chinese { "立即引导" } else { "Steering" }),
                        (
                            "followUp",
                            if chinese {
                                "后续消息"
                            } else {
                                "Follow-ups"
                            },
                        ),
                    ] {
                        let mut rows = messages(queue, lane).peekable();
                        if rows.peek().is_none() {
                            continue;
                        }
                        ui.label(
                            RichText::new(label)
                                .small()
                                .strong()
                                .color(ui.visuals().weak_text_color()),
                        );
                        for message in rows {
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width(), 44.),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new(if chinese {
                                                    "移除"
                                                } else {
                                                    "Remove"
                                                })
                                                .small()
                                                .weak(),
                                            )
                                            .frame_when_inactive(false)
                                            .min_size(vec2(52., 44.)),
                                        )
                                        .clicked()
                                    {
                                        pick = Some(Pick::Remove(index));
                                    }
                                    if message_button(ui, message) {
                                        pick = Some(Pick::Edit(index));
                                    }
                                },
                            );
                            index += 1;
                        }
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                let restore = RichText::new(if chinese {
                    "全部取回"
                } else {
                    "Restore all"
                })
                .color(ui.visuals().hyperlink_color);
                if ui
                    .add(Button::new(restore).frame_when_inactive(false))
                    .clicked()
                {
                    pick = Some(Pick::RestoreAll);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(if chinese { "关闭" } else { "Close" }).clicked() {
                        ui.close();
                    }
                });
            });
        });
    if dialog.should_close() || pick.is_some() {
        *open = false;
    }
    pick
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn long_bilingual_messages_fit_above_the_keyboard_in_both_themes() {
        let queue = json!({"steering": ["请检查这次变更".repeat(200)], "followUp": ["Keep this draft ".repeat(200)]});
        for (width, height, chinese) in
            [(240., 260., true), (320., 330., false), (400., 620., true)]
        {
            let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, height));
            for dark in [false, true] {
                let ctx = egui::Context::default();
                crate::appearance::install(&ctx);
                ctx.set_theme(if dark {
                    egui::Theme::Dark
                } else {
                    egui::Theme::Light
                });
                let id = Id::new("test-modal");
                let mut open = true;
                for _ in 0..3 {
                    let _ = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(bounds),
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                picker(ui, id, &queue, chinese, &mut open);
                            });
                        },
                    );
                }
                let panel = ctx.memory(|memory| memory.area_rect(id)).unwrap();
                if height > 400. {
                    assert!(
                        panel.height() < 360.,
                        "Two queue entries fit without scrolling: {panel:?}"
                    );
                }
                assert!(
                    open && bounds.shrink(3.).contains_rect(panel),
                    "{bounds:?} {panel:?}"
                );
            }
        }
    }
}
