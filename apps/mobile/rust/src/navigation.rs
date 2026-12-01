//! Inspect one turn and confirm changes to the active conversation branch.
use eframe::egui::{self, RichText, Ui};
use egui_commonmark::CommonMarkCache;
use std::{borrow::Cow, sync::LazyLock};

pub(crate) enum Dialog {
    Message {
        anchor: String,
        text: String,
        user: bool,
        later: usize,
        confirming: bool,
    },
    Branch {
        leaf: String,
        title: String,
    },
}

pub(crate) enum Action {
    Dismiss,
    Edit(String),
    Rewind(String),
    Fork(String),
    Switch(String),
}

// A restored draft contains the prose. Remote clipboard attachments belong to the desktop.
pub(crate) fn editor_text(text: &str) -> Cow<'_, str> {
    if !text.contains("pi-clipboard-") {
        return Cow::Borrowed(text);
    }
    static ATTACHMENT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#""[^"\n]*pi-clipboard-[^"\n]*"|\S*pi-clipboard-\S+"#).unwrap()
    });
    static LINE_END: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[ \t]+\n").unwrap());
    Cow::Owned(
        LINE_END
            .replace_all(&ATTACHMENT.replace_all(text, ""), "\n")
            .trim()
            .to_owned(),
    )
}

impl Dialog {
    pub(crate) fn message(anchor: &str, text: &str, user: bool, later: usize) -> Self {
        Self::Message {
            anchor: anchor.into(),
            text: text.into(),
            user,
            later,
            confirming: false,
        }
    }

    pub(crate) fn show(
        &mut self,
        ui: &Ui,
        cache: &mut CommonMarkCache,
        zh: bool,
        writable: bool,
        running: bool,
    ) -> Option<Action> {
        let title = match self {
            Self::Message {
                confirming: true, ..
            } => label(zh, "Rewind to this message?", "回退到这条消息？"),
            Self::Message { user: true, .. } => label(zh, "Your message", "你的消息"),
            Self::Message { .. } => label(zh, "Reply", "回复"),
            Self::Branch { .. } => label(zh, "Open this branch?", "打开这个分支？"),
        };
        let id = egui::Id::new("companion-message-navigation");
        let bounds = ui.ctx().content_rect();
        let frame = egui::Frame::new()
            .fill(ui.visuals().window_fill)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(18)
            .inner_margin(16);
        let dialog = egui::Modal::new(id).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width((bounds.width() - 56.).clamp(70., 420.));
            let is_menu = matches!(self, Self::Message { confirming: false, .. });
            if is_menu {
                let mut closed = false;
                ui.horizontal(|ui| {
                    ui.heading(RichText::new(title).size(19.).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        closed = ui.add(egui::Button::new(label(zh, "Close", "关闭"))
                            .frame(false).min_size(egui::vec2(44., 44.))).clicked();
                    });
                });
                if closed { return Some(Action::Dismiss); }
            } else {
                ui.heading(RichText::new(title).size(19.).strong());
            }
            ui.add_space(2.);
            match self {
                Self::Branch { leaf, title } => {
                    ui.add(egui::Label::new(title.as_str()).truncate());
                    ui.weak(label(zh, "All viewers will see this branch. You can reopen the current branch from history.", "所有查看者都会转到这个分支。你可以从历史记录重新打开当前分支。"));
                    confirm(ui, zh, label(zh, "Switch branch", "切换分支"), writable && !running)
                        .map(|accepted| if accepted { Action::Switch(leaf.clone()) } else { Action::Dismiss })
                }
                Self::Message { anchor, text, user, later, confirming } => {
                    let can_navigate = writable && !running && !anchor.is_empty() && !anchor.starts_with("live:");
                    if *confirming {
                        ui.weak(rewind_hint(*later, zh));
                        return confirm(ui, zh, label(zh, "Confirm rewind", "确认回退"), can_navigate)
                            .map(|accepted| if accepted { Action::Rewind(anchor.clone()) } else { Action::Dismiss });
                    }
                    let roomy = bounds.height() >= 420.;
                    egui::Frame::new().fill(ui.visuals().extreme_bg_color)
                        .corner_radius(10).inner_margin(10).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .id_salt(("inspect", anchor.as_str(), *user))
                                .min_scrolled_height(18.)
                                .max_height((bounds.height() - 330.).clamp(18., 220.))
                                .show(ui, |ui| {
                                    if *user {
                                        ui.add(egui::Label::new(text.as_str()).wrap().selectable(true));
                                    } else {
                                        crate::markdown::show(ui, cache, text, zh);
                                    }
                                });
                        });
                    let editable = writable && *user;
                    let utility = ui.horizontal(|ui| {
                        let width = if editable { (ui.available_width() - ui.spacing().item_spacing.x) / 2. }
                                    else { ui.available_width() };
                        if ui.add_sized([width, 44.], egui::Button::new(label(zh, "Copy", "复制"))).clicked() {
                            ui.ctx().copy_text(text.clone());
                            return Some(Action::Dismiss);
                        }
                        if editable && ui.add_sized([width, 44.], egui::Button::new(label(zh, "Edit", "编辑"))).clicked() {
                            return Some(Action::Edit(editor_text(text).into_owned()));
                        }
                        None
                    }).inner;
                    if utility.is_some() { return utility; }
                    if can_navigate {
                        if *user && history_action(ui, label(zh, "Fork session", "派生新会话"),
                            label(zh, "Edit this prompt in a new conversation", "在新会话中编辑这条消息"), roomy, true) {
                            return Some(Action::Fork(anchor.clone()));
                        }
                        if history_action(ui, label(zh, "Rewind", "回退"),
                            label(zh, "Return to this point in this conversation", "让当前会话回到这里"), roomy, false) {
                            *confirming = true;
                        }
                    }
                    None
                }
            }
        });
        if dialog.should_close() {
            Some(Action::Dismiss)
        } else {
            dialog.inner
        }
    }
}

fn history_action(ui: &mut Ui, title: &str, hint: &str, roomy: bool, fork: bool) -> bool {
    let width = ui.available_width();
    let detailed = roomy && width >= 252.;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, if detailed { 58. } else { 44. }),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    let style = ui.style().interact(&response);
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 9., style.weak_bg_fill);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            9.,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    let mid = rect.center().y;
    let origin = egui::pos2(rect.left() + 17., mid);
    let point = |x, y| origin + egui::vec2(x, y);
    let stroke = egui::Stroke::new(
        1.5_f32,
        if fork {
            ui.visuals().hyperlink_color
        } else {
            ui.visuals().text_color()
        },
    );
    let painter = ui.painter();
    if fork {
        painter.line_segment([point(-4., -5.), point(-4., 5.)], stroke);
        painter.line_segment([point(-4., 2.), point(4., -4.)], stroke);
        for p in [point(-4., -6.), point(5., -5.), point(-4., 6.)] {
            painter.circle_filled(p, 2.2, stroke.color);
        }
    } else {
        painter.add(egui::Shape::line(
            vec![point(-2., -7.), point(-7., -2.), point(-2., 3.)],
            stroke,
        ));
        painter.add(egui::Shape::line(
            vec![
                point(-6., -2.),
                point(2., -2.),
                point(5., 0.),
                point(5., 4.),
                point(2., 6.),
                point(-2., 6.),
            ],
            stroke,
        ));
    }
    let left = rect.left() + 36.;
    painter.text(
        egui::pos2(left, if detailed { mid - 9. } else { mid }),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(15.),
        ui.visuals().strong_text_color(),
    );
    if detailed {
        painter.text(
            egui::pos2(left, mid + 11.),
            egui::Align2::LEFT_CENTER,
            hint,
            egui::FontId::proportional(12.),
            ui.visuals().weak_text_color(),
        );
    }
    response.clicked()
}

fn label(zh: bool, en: &'static str, cn: &'static str) -> &'static str {
    if zh { cn } else { en }
}

fn rewind_hint(later: usize, zh: bool) -> String {
    match (later, zh) {
        (0, true) => "这条消息将回到输入框，你可以重新打开原分支。".into(),
        (0, false) => {
            "The prompt returns to your draft. You can reopen the original branch.".into()
        }
        (n, true) => format!("这条消息将回到输入框。后面的 {n} 轮对话会保留在原分支中。"),
        (1, false) => {
            "The prompt returns to your draft. The next turn stays on the original branch.".into()
        }
        (n, false) => format!(
            "The prompt returns to your draft. The {n} later turns stay on the original branch."
        ),
    }
}

fn confirm(ui: &mut Ui, zh: bool, accept: &str, enabled: bool) -> Option<bool> {
    ui.add_space(2.);
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        let cancel = ui.button(label(zh, "Cancel", "取消")).clicked();
        let accepted = crate::appearance::message_action(ui, accept, enabled);
        if accepted {
            Some(true)
        } else if cancel {
            Some(false)
        } else {
            None
        }
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_and_branch_dialogs_fit_narrow_screens_in_both_themes() {
        for (width, height, zh) in [(240., 290., false), (320., 330., true), (400., 620., false)] {
            let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
            for dark in [false, true] {
                let ctx = egui::Context::default();
                crate::appearance::install(&ctx);
                ctx.set_theme(if dark {
                    egui::Theme::Dark
                } else {
                    egui::Theme::Light
                });
                let text = "长消息，包含代码 `cargo test` and a wrapped paragraph. ".repeat(60);
                let mut cache = CommonMarkCache::default();
                let mut rewind = Dialog::message("saved", &text, true, 2);
                if let Dialog::Message { confirming, .. } = &mut rewind {
                    *confirming = true;
                }
                for mut sheet in [
                    Dialog::message("saved", &text, true, 2),
                    Dialog::message("saved", &text, false, 2),
                    rewind,
                    Dialog::Branch {
                        leaf: "saved".into(),
                        title: text.clone(),
                    },
                ] {
                    for _ in 0..3 {
                        let input = egui::RawInput {
                            screen_rect: Some(bounds),
                            ..Default::default()
                        };
                        let _ = ctx.run(input, |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                assert!(sheet.show(ui, &mut cache, zh, true, false).is_none());
                            });
                        });
                    }
                    let panel = ctx
                        .memory(|m| m.area_rect(egui::Id::new("companion-message-navigation")))
                        .unwrap();
                    assert!(
                        bounds.shrink(2.).contains_rect(panel),
                        "{bounds:?} {panel:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn restored_editor_keeps_prose_and_strips_desktop_upload_references() {
        assert_eq!(editor_text("  a draft  "), "  a draft  ");
        assert_eq!(
            editor_text(
                "Inspect \"C:\\pi dir\\pi-clipboard-12345678-报告.pdf\"  \nnow /tmp/pi-clipboard-abcdef12-x.png"
            ),
            "Inspect\nnow"
        );
        assert_eq!(editor_text("\"/tmp/pi dir/pi-clipboard-1234-file\""), "");
    }
}
