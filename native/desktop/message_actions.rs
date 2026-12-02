use crate::{
    app::{App, Lang},
    conversation::Chat,
    sessions::Row,
};
use anyhow::{Result, ensure};
use eframe::egui::{self, Button, Response, Sense, Ui};
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Rewind(String),
    Fork(String),
}

/// A new entry id is available just after its message_end event, even on an active turn.
pub(crate) fn stored(tail: &mut [Row], event: &Value) {
    if let Some(row) = tail.last_mut()
        && let Some(id) = event["entryId"].as_str().filter(|s| !s.is_empty())
        && row.id.is_empty()
        && event["role"].as_str() == Some(row.role.as_str())
    {
        row.id = id.to_owned();
    }
}

pub(crate) fn prefill(draft: &mut String, request: Option<&Value>, text: &str) {
    if text.is_empty() || draft == text {
        return;
    }
    // A delayed navigation result must not overwrite edits made while it was running.
    if request
        .and_then(|r| r["draft"].as_str())
        .is_some_and(|old| old != draft)
    {
        return;
    }
    if draft.is_empty() {
        *draft = text.to_owned();
    } else {
        draft.insert_str(0, "\n\n");
        draft.insert_str(0, text);
    }
}

impl Chat {
    /// A fork reuses the current RPC worker. Keep the original sidebar chat, including its
    /// unsent attachments and selected branch, available when the user switches back.
    pub(crate) fn preserve_fork_source(&mut self) {
        if self.file.is_none() {
            return;
        }
        let mut original = Chat::new(self.root.clone(), self.file.clone(), self.title.clone());
        original.draft = std::mem::take(&mut self.draft);
        original.attachments = std::mem::take(&mut self.attachments);
        original.inline = self.inline.take_for_fork();
        original.pending_images = std::mem::take(&mut self.pending_images);
        original.leaf = self.leaf.clone();
        original.saved_navigation = self.saved_navigation.clone();
        original.sent = std::mem::take(&mut self.sent);
        original.history_input = self.history_input.take();
        original.history = std::mem::take(&mut self.history);
        original.todos = std::mem::take(&mut self.todos);
        original.todos.restore(&original.history, false);
        original.background_jobs = std::mem::take(&mut self.background_jobs);
        original.background_jobs.settle();
        original.tail = std::mem::take(&mut self.tail);
        original.revision = self.revision;
        original.load_file = true;
        self.fork_origin = Some(Box::new(original));
    }
}

impl App {
    pub(crate) fn apply_message_action(
        &mut self,
        chat: usize,
        action: Action,
        ctx: &egui::Context,
    ) -> Result<()> {
        ensure!(
            !self.chats[chat].navigating(),
            "A session change is already in progress"
        );
        let command = match action {
            Action::Rewind(entry) => {
                json!({"type":"desktop_navigate","entryId":entry,"abortIfBusy":true})
            }
            Action::Fork(entry) => {
                ensure!(
                    !self.chats[chat].busy,
                    "Stop the active turn before forking"
                );
                json!({"type":"fork","entryId":entry})
            }
        };
        self.make_room(chat)?;
        self.chats[chat].command(command, &self.paths, ctx)?;
        if self.selected == Some(chat) {
            self.editor_focus = true;
        }
        Ok(())
    }
}

pub(crate) fn controls(
    ui: &mut Ui,
    message: &Response,
    row: &Row,
    busy: bool,
    navigating: bool,
    lang: Lang,
) -> Option<Action> {
    if !matches!(row.role.as_str(), "user" | "assistant") {
        return None;
    }
    let mut action = None;
    let mut buttons = |ui: &mut Ui, menu: bool| {
        let mut button = |enabled, short, full| {
            let label = if menu { full } else { short };
            let clicked = ui
                .add_enabled(enabled, Button::new(label).small().frame(menu))
                .clicked();
            if menu && clicked {
                ui.close();
            }
            clicked
        };
        let copy = button(
            !row.text.is_empty(),
            lang.t("Copy", "复制", "Копировать"),
            lang.t("Copy message", "复制消息", "Копировать сообщение"),
        );
        let ready = !row.id.is_empty() && !navigating;
        if button(
            ready,
            lang.t("Rewind", "回退", "Вернуться"),
            lang.t(
                "Rewind to this message",
                "回退到此消息",
                "Откатиться к этому сообщению",
            ),
        ) {
            action = Some(Action::Rewind(row.id.clone()));
        }
        if row.role == "user"
            && button(
                ready && !busy,
                lang.t("Fork", "新建分支会话", "Ответвить"),
                lang.t(
                    "Fork new session from here",
                    "从此 Fork 新会话",
                    "Форкнуть новую сессию отсюда",
                ),
            )
        {
            action = Some(Action::Fork(row.id.clone()));
        }
        if copy {
            ui.ctx().copy_text(row.text.clone());
        }
    };
    let message = message.interact(Sense::click());
    message.context_menu(|ui| buttons(ui, true));

    // Reserve the same height while hidden, so moving between a message and its actions
    // cannot change scroll position or move the controls away from the pointer.
    let (_, bar) = ui.allocate_space(egui::vec2(
        ui.available_width(),
        ui.spacing().interact_size.y,
    ));
    let layout = if row.role == "user" {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    let mut toolbar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("message-actions", message.id))
            .max_rect(bar)
            .layout(layout),
    );
    // Keep the menu focusable for keyboard-only navigation.
    let more = Button::new(egui::RichText::new("⋯").weak())
        .frame_when_inactive(false)
        .min_size(egui::vec2(28., bar.height()));
    egui::containers::menu::MenuButton::from_button(more)
        .ui(&mut toolbar, |ui| buttons(ui, true))
        .0
        .on_hover_text(lang.t("Message actions", "消息操作", "Действия с сообщением"));
    if ui.rect_contains_pointer(bar.union(message.rect)) {
        buttons(&mut toolbar, false);
    }
    action
}

#[cfg(test)]
#[path = "message_actions_tests.rs"]
mod tests;
