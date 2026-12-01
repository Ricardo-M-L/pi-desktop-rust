//! Read one live turn at full width, with the same text used for copying and sharing.
use crate::{markdown, navigation::Dialog};
use eframe::egui::{self, Response, RichText, Ui};
use egui_commonmark::CommonMarkCache;
use serde_json::Value;

pub(crate) struct Reader {
    id: String,
    anchor: String,
    user: bool,
}

pub(crate) enum Action {
    Close,
    Menu(Dialog),
    #[cfg(target_os = "android")]
    Share(String),
}

impl Reader {
    pub(crate) fn new(turn: &Value, user: bool) -> Self {
        Self {
            id: turn["id"].as_str().unwrap_or_default().into(),
            anchor: turn["anchor"].as_str().unwrap_or_default().into(),
            user,
        }
    }

    fn selected<'t>(&self, turns: &'t [Value]) -> Option<(usize, &'t Value)> {
        turns.iter().enumerate().find(|(_, turn)| {
            (!self.id.is_empty() && turn["id"] == self.id)
                || (!self.anchor.is_empty() && turn["anchor"] == self.anchor)
        })
    }

    pub(crate) fn menu(&self, turn: &Value, later: usize) -> Dialog {
        Dialog::message(
            turn["anchor"].as_str().unwrap_or_default(),
            self.text(turn),
            self.user,
            later,
        )
    }

    fn text<'t>(&self, turn: &'t Value) -> &'t str {
        if self.user {
            &turn["user"]["text"]
        } else {
            &turn["answer"]
        }
        .as_str()
        .unwrap_or_default()
    }

    pub(crate) fn show(
        &self,
        ui: &mut Ui,
        cache: &mut CommonMarkCache,
        turns: &[Value],
        zh: bool,
    ) -> Option<Action> {
        let Some((index, turn)) = self.selected(turns) else {
            return Some(Action::Close);
        };
        let text = self.text(turn);
        let label = |en, cn| if zh { cn } else { en };
        let mut action = ui
            .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            .then_some(Action::Close);
        ui.horizontal_wrapped(|ui| {
            if toolbar_button(ui, label("Back", "返回")).clicked() {
                action = Some(Action::Close);
            }
            if toolbar_button(ui, label("Copy all", "复制全文")).clicked() {
                ui.ctx().copy_text(text.to_owned());
            }
            #[cfg(target_os = "android")]
            if toolbar_button(ui, label("Share", "分享")).clicked() {
                action = Some(Action::Share(text.to_owned()));
            }
            if toolbar_button(ui, label("Actions", "操作")).clicked() {
                action = Some(Action::Menu(self.menu(turn, turns.len() - index - 1)));
            }
        });
        ui.separator();
        ui.add_space(8.);
        ui.heading(
            RichText::new(if self.user {
                label("Your message", "你的消息")
            } else {
                label("Reply", "回复")
            })
            .size(21.),
        );
        ui.add_space(6.);
        egui::ScrollArea::vertical()
            .id_salt(("reader", &self.id, self.user))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if self.user {
                    ui.add(egui::Label::new(text).wrap().selectable(true));
                } else {
                    markdown::show(ui, cache, text, zh);
                }
            });
        action
    }
}

fn toolbar_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(egui::Button::new(label).frame_when_inactive(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn open_reply_follows_updates_by_turn_and_closes_when_removed() {
        let mut turns = vec![json!({"id":"turn-1","anchor":"live:1","answer":"First"})];
        let reader = Reader::new(&turns[0], false);
        turns[0]["answer"] = "First and second".into();
        turns[0]["anchor"] = "saved".into();
        let (_, turn) = reader.selected(&turns).unwrap();
        assert_eq!(reader.text(turn), "First and second");
        assert!(
            matches!(reader.menu(turn, 0), Dialog::Message { anchor, .. } if anchor == "saved")
        );
        turns.clear();
        assert!(reader.selected(&turns).is_none());
    }
}
