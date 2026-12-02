use super::Draft;
use eframe::egui;
use serde_json::Value;

pub(super) struct Item {
    pub id: u64,
    pub name: String,
    #[cfg(target_os = "android")]
    pub(super) source: crate::android::attachments::Source,
    pub phase: Phase,
}
pub(super) enum Phase {
    Queued,
    Preparing,
    Uploading,
    Ready(String),
    Failed(String),
}
impl Draft {
    pub(super) fn message(&self) -> String {
        if self.attachments.is_empty() {
            return self.text.clone();
        }
        let mut message = self.text.trim().to_owned();
        let paths = self
            .attachments
            .iter()
            .filter_map(|a| match &a.phase {
                Phase::Ready(path) if path.chars().any(char::is_whitespace) => {
                    Some(format!("\"{path}\""))
                }
                Phase::Ready(path) => Some(path.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !paths.is_empty() {
            if !message.is_empty() {
                message.push('\n');
            }
            message.push_str(&paths);
        }
        message
    }
    pub(super) fn can_send(&self) -> bool {
        !self.sending
            && !self.editing_queue
            && (!self.text.trim().is_empty() || !self.attachments.is_empty())
            && self
                .attachments
                .iter()
                .all(|a| matches!(a.phase, Phase::Ready(_)))
    }
    pub(super) fn chips(
        &mut self,
        ui: &mut egui::Ui,
        zh: bool,
        mut photo: impl FnMut(&mut egui::Ui, &str),
    ) {
        if self.attachments.is_empty() {
            return;
        }
        let mut removed = None;
        let locked = self.sending || self.editing_queue;
        egui::ScrollArea::vertical()
            .id_salt("draft-attachments")
            .max_height(110.)
            .min_scrolled_height(0.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (index, item) in self.attachments.iter_mut().enumerate() {
                    egui::Frame::new()
                        .fill(ui.visuals().extreme_bg_color)
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), 44.),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let remove_label = if zh {
                                        "移除附件"
                                    } else {
                                        "Remove attachment"
                                    };
                                    let remove = ui.add_enabled(
                                        !locked,
                                        egui::Button::new("×")
                                            .min_size(egui::vec2(44., 44.))
                                            .frame(false),
                                    );
                                    remove.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            !locked,
                                            remove_label,
                                        )
                                    });
                                    if remove.on_hover_text(remove_label).clicked() {
                                        removed = Some(index);
                                    }
                                    if matches!(item.phase, Phase::Failed(_))
                                        && ui
                                            .add_enabled(
                                                !locked,
                                                egui::Button::new(if zh {
                                                    "重试"
                                                } else {
                                                    "Retry"
                                                })
                                                .min_size(egui::vec2(44., 44.)),
                                            )
                                            .clicked()
                                    {
                                        item.phase = Phase::Queued;
                                    }
                                    let caption = match &item.phase {
                                        Phase::Ready(_) => {
                                            if zh {
                                                "已就绪"
                                            } else {
                                                "Ready to send"
                                            }
                                        }
                                        Phase::Queued | Phase::Preparing => {
                                            if zh {
                                                "正在准备"
                                            } else {
                                                "Preparing"
                                            }
                                        }
                                        Phase::Uploading => {
                                            if zh {
                                                "正在上传"
                                            } else {
                                                "Uploading"
                                            }
                                        }
                                        Phase::Failed(e) => e,
                                    };
                                    let color = if matches!(item.phase, Phase::Failed(_)) {
                                        ui.visuals().error_fg_color
                                    } else {
                                        ui.visuals().weak_text_color()
                                    };
                                    ui.allocate_ui_with_layout(
                                        ui.available_size(),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            if let Phase::Ready(path) = &item.phase
                                                && super::attachment_photos::is_photo(path)
                                            {
                                                photo(ui, path);
                                            } else {
                                                document_icon(ui);
                                            }

                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 1.;
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(&item.name).strong(),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(&item.name);
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(caption)
                                                            .small()
                                                            .color(color),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(caption);
                                            });
                                        },
                                    );
                                },
                            );
                        });
                }
            });
        if let Some(i) = removed {
            self.attachments.remove(i);
        }
    }
}

fn document_icon(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(28., 32.), egui::Sense::hover());
    let stroke = egui::Stroke::new(1.35_f32, ui.visuals().hyperlink_color);
    let p = |x, y| r.center() + egui::vec2(x, y);
    ui.painter().add(egui::Shape::line(
        vec![
            p(-7., -10.),
            p(2., -10.),
            p(7., -5.),
            p(7., 10.),
            p(-7., 10.),
            p(-7., -10.),
        ],
        stroke,
    ));
    ui.painter().add(egui::Shape::line(
        vec![p(2., -10.), p(2., -5.), p(7., -5.)],
        stroke,
    ));
    ui.painter().line_segment([p(-4., 2.), p(4., 2.)], stroke);
    ui.painter().line_segment([p(-4., 5.), p(2., 5.)], stroke);
}

pub(super) fn uploaded(result: anyhow::Result<Value>) -> Result<String, String> {
    result
        .and_then(|v| {
            v["path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| anyhow::anyhow!("Missing attachment path"))
        })
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "android")]
mod mobile {
    use super::{Item, Phase};
    use crate::ui::{Action, Companion};
    use eframe::egui;
    use serde_json::{Value, json};
    use std::sync::mpsc;
    type Key = (String, String);
    type Prepared = Result<(String, Value), String>;
    #[derive(Default)]
    pub(in crate::ui) struct Picker {
        choosing: Option<Key>,
        task: Option<(Key, u64, mpsc::Receiver<Prepared>)>,
        pub(in crate::ui) serial: u64,
    }
    impl Companion {
        pub(in crate::ui) fn choose_attachment(&mut self, kind: &str) {
            let (Some(host), Some(session), Some(app)) =
                (&self.saved.active_host_id, &self.session, &self.activity)
            else {
                return;
            };
            if self.picker.choosing.is_some() {
                return;
            }
            match crate::android::attachments::choose(app, kind) {
                Ok(()) => self.picker.choosing = Some((host.clone(), session.clone())),
                Err(e) => self.error = e.to_string(),
            }
        }
        pub(in crate::ui) fn update_attachments(&mut self, ctx: &egui::Context) {
            let Some(app) = self.activity.as_ref() else {
                return;
            };
            if let Some(key) = self.picker.choosing.as_ref() {
                match crate::android::attachments::result(app) {
                    Ok(None) => {}
                    Ok(Some(Value::Array(uris))) => {
                        let draft = self.drafts.entry(key.clone()).or_default();
                        for uri in uris.iter().filter_map(Value::as_str) {
                            self.picker.serial += 1;
                            draft.attachments.push(Item {
                                id: self.picker.serial,
                                name: uri.rsplit('/').next().unwrap_or("File").to_owned(),
                                source: crate::android::attachments::Source::Picked(uri.to_owned()),
                                phase: Phase::Queued,
                            });
                        }
                        self.picker.choosing = None;
                    }
                    error => {
                        self.error = match error {
                            Ok(Some(Value::String(e))) => e,
                            Err(e) => e.to_string(),
                            _ => "Could not choose file".into(),
                        };
                        self.picker.choosing = None;
                    }
                }
            }
            if let Some((_, _, rx)) = &self.picker.task {
                let result = match rx.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Err("Attachment preparation stopped".into())
                    }
                    Err(mpsc::TryRecvError::Empty) => return,
                };
                let (key, id, _) = self.picker.task.take().unwrap();
                if let Some(item) = self.drafts.get_mut(&key).and_then(|d| {
                    d.attachments
                        .iter_mut()
                        .find(|a| a.id == id && matches!(a.phase, Phase::Preparing))
                }) {
                    match result {
                        Ok((name, args))
                            if self.operator
                                && self.saved.active_host_id.as_ref() == Some(&key.0)
                                && self.link.is_some() =>
                        {
                            item.name = name;
                            item.phase = Phase::Uploading;
                            self.link.as_ref().unwrap().dispatch(Action {
                                method: "attachment.upload",
                                args,
                                discard_restored: false,
                                tools_generation: None,
                                upload: Some((key, id)),
                            });
                        }
                        Ok(_) => item.phase = Phase::Failed("Connection changed".into()),
                        Err(e) => item.phase = Phase::Failed(e),
                    }
                }
            }
            if !self.operator
                || self.link.is_none()
                || self.drafts.values().any(|d| {
                    d.attachments
                        .iter()
                        .any(|a| matches!(a.phase, Phase::Uploading))
                })
            {
                return;
            }
            let Some((key, item)) = self
                .drafts
                .iter_mut()
                .filter(|(key, _)| Some(&key.0) == self.saved.active_host_id.as_ref())
                .find_map(|(key, draft)| {
                    draft
                        .attachments
                        .iter_mut()
                        .find(|a| matches!(a.phase, Phase::Queued))
                        .map(|a| (key.clone(), a))
                })
            else {
                return;
            };
            let app = app.clone();
            let source = item.source.clone();
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            match std::thread::Builder::new()
                .name("pi-attachment".into())
                .spawn(move || {
                    let result = source
                        .prepare(&app)
                        .map(|(name, mime, data)| {
                            let args = json!({"name":name,"mime":mime,"data":data});
                            (name, args)
                        })
                        .map_err(|e| e.to_string());
                    let _ = tx.send(result);
                    ctx.request_repaint();
                }) {
                Ok(_) => {
                    item.phase = Phase::Preparing;
                    self.picker.task = Some((key, item.id, rx));
                }
                Err(e) => item.phase = Phase::Failed(e.to_string()),
            }
        }
    }
}
#[cfg(target_os = "android")]
pub(super) use mobile::Picker;

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    fn item(id: u64, name: &str, phase: Phase) -> Item {
        Item {
            id,
            name: name.into(),
            phase,
            #[cfg(target_os = "android")]
            source: crate::android::attachments::Source::Picked(String::new()),
        }
    }
    #[test]
    fn only_ready_attachments_are_sent_and_paths_round_trip() {
        let first = "/d/pi-clipboard-3f2a9c1d-IMG 1.jpg";
        let second = r"C:\u\pi-clipboard-77aa01bc-crash.log";
        let mut d = Draft {
            text: " 看看这个 ".into(),
            ..Default::default()
        };
        d.attachments
            .push(item(1, "IMG 1.jpg", Phase::Ready(first.into())));
        d.attachments
            .push(item(2, "crash.log", Phase::Ready(second.into())));
        assert!(d.can_send());
        let text = d.message();
        let (body, files) = super::super::attachment_preview::split(&text);
        assert_eq!(body, "看看这个");
        assert_eq!(files, [first, second]);
        d.text.clear();
        assert_eq!(d.message(), format!("\"{first}\" {second}"));
        for phase in [
            Phase::Queued,
            Phase::Preparing,
            Phase::Uploading,
            Phase::Failed("error".into()),
        ] {
            d.attachments[0].phase = phase;
            assert!(!d.can_send());
        }
    }
    #[test]
    fn long_names_and_multiple_files_leave_the_controls_within_a_narrow_composer() {
        for zh in [false, true] {
            let mut draft = Draft::default();
            draft.attachments.push(item(
                1,
                &"发布清单".repeat(30),
                Phase::Failed("Upload interrupted".into()),
            ));
            for id in 2..12 {
                draft.attachments.push(item(
                    id,
                    "Release.txt",
                    Phase::Ready("/d/pi-clipboard-example".into()),
                ));
            }
            let mut h = Harness::builder()
                .with_size(egui::vec2(320., 250.))
                .build_ui_state(
                    |ui, state: &mut Draft| {
                        let start = ui.cursor().top();
                        state.chips(ui, zh, |_, _| {});
                        let send = ui.button("Send message");
                        assert!(send.rect.bottom() - start < 185.);
                        assert!(ui.min_rect().width() <= 320.);
                    },
                    draft,
                );
            h.run_steps(3);
            h.get_by_label(if zh { "重试" } else { "Retry" }).click();
            h.run_steps(2);
            assert!(matches!(h.state().attachments[0].phase, Phase::Queued));
        }
    }
}
