//! Send explicit review requests independently of unsent text and files in the composer.
use super::Comment;
use crate::{
    app::{App, Lang, Review},
    git::Change,
    storage,
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::json;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
enum Request {
    Comments,
    Conflicts,
}

pub(crate) struct Submission {
    pub(crate) accepted: bool,
    workspace: PathBuf,
    comments: HashSet<Comment>,
}

pub(crate) fn edit_comments(
    desktop: &Path,
    root: &Path,
    edit: impl FnOnce(&mut Vec<Comment>),
) -> Result<Vec<Comment>> {
    let root = root.to_string_lossy();
    let mut next = Vec::new();
    storage::try_edit_object(&super::profile::file(desktop), |state| {
        let key = super::profile::existing_key(state, &root);
        if let Some(old) = state.get(key.as_ref()) {
            next = serde_json::from_value(old.clone())?;
        }
        edit(&mut next);
        if next.is_empty() {
            state.remove(key.as_ref());
        } else {
            state.insert(key.into_owned(), serde_json::to_value(&next)?);
        }
        Ok(())
    })?;
    Ok(next)
}

fn conflict(row: &Change) -> bool {
    matches!(
        (row.index, row.work),
        (b'U', b'U' | b'A' | b'D') | (b'A' | b'D', b'U') | (b'A', b'A') | (b'D', b'D')
    )
}

fn comments_prompt(language: Lang, notes: &[Comment]) -> String {
    let mut text = language
        .t(
            "Please address these review comments:",
            "请按这些行评修改：",
            "Разберитесь, пожалуйста, с этими замечаниями из Review:",
        )
        .to_owned();
    for note in notes {
        text.push_str("\n- ");
        text.push_str(&note.file.to_string_lossy());
        if let Some(line) = note.line {
            text.push_str(&format!(":{line}"));
            if note.old {
                text.push_str(" (old)");
            }
        }
        if let Some(hunk) = note.hunk {
            text.push_str(&format!(" hunk {}", hunk.saturating_add(1)));
        }
        text.push_str(": ");
        text.push_str(&note.text);
    }
    text
}

impl Review {
    pub(crate) fn set_changes(&mut self, rows: Vec<Change>) {
        self.expanded.invalidate(&rows);
        self.conflicts.clear();
        self.conflicts.extend(
            rows.iter()
                .enumerate()
                .filter_map(|(i, row)| conflict(row).then_some(i)),
        );
        self.rows = rows;
    }

    fn conflicts_prompt(&self, language: Lang) -> String {
        let mut text = language
            .t(
                "Please resolve these git conflicts:",
                "请解决这些 git 冲突：",
                "Разрешите, пожалуйста, эти конфликты git:",
            )
            .to_owned();
        for &i in &self.conflicts {
            text.push_str("\n- ");
            text.push_str(&self.rows[i].path.to_string_lossy());
        }
        text
    }
}

impl App {
    pub(crate) fn review_actions(&mut self, ui: &mut egui::Ui) {
        if !self.review.git_notice.is_empty() {
            return;
        }
        let conflicts = self.review.conflicts.len();
        let failed = self
            .selected
            .is_some_and(|i| self.chats[i].review_send_failed);
        if conflicts == 0 && self.review.comments.is_empty() && !failed {
            return;
        }
        let language = self.lang;
        if failed {
            let response = ui.colored_label(
                ui.visuals().error_fg_color,
                language.t(
                    "Could not send. Your review comments are still saved.",
                    "发送失败，行评已保留。",
                    "Отправить не удалось. Замечания сохранены.",
                ),
            );
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &response, "Review send failed");
            #[cfg(not(feature = "qa-input"))]
            let _ = response;
        }
        if conflicts > 0 {
            egui::CollapsingHeader::new(format!(
                "{} ({conflicts})",
                language.t("Conflicts", "冲突", "Конфликты")
            ))
            .default_open(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("review-conflicts")
                    .max_height(100.)
                    .show_rows(
                        ui,
                        ui.text_style_height(&egui::TextStyle::Body),
                        conflicts,
                        |ui, range| {
                            for &index in &self.review.conflicts[range] {
                                let path = self.review.rows[index].path.to_string_lossy();
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(path.as_ref())
                                            .color(ui.visuals().error_fg_color),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(path.as_ref());
                            }
                        },
                    );
            });
        }
        let enabled = self
            .selected
            .is_some_and(|i| self.chats[i].preview_parent.is_none())
            && !self.review_submission_pending();
        let mut request = None;
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                if !self.review.comments.is_empty() {
                    let button = ui.small_button(format!(
                        "{} ({})",
                        language.t("Send comments", "发送行评", "Отправить замечания"),
                        self.review.comments.len()
                    ));
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &button, "Review send comments");
                    if button.clicked() {
                        request = Some(Request::Comments);
                    }
                }
                if conflicts > 0 {
                    let button = ui.small_button(language.t(
                        "Send conflicts to this Pi",
                        "请 Pi 处理冲突",
                        "Отправить конфликты этому Pi",
                    ));
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &button, "Review send conflicts");
                    if button.clicked() {
                        request = Some(Request::Conflicts);
                    }
                }
            });
        });
        if let Some(request) = request
            && let Err(error) = self.send_review(ui.ctx(), request)
        {
            self.error = error.to_string();
            if let Some(i) = self.selected {
                self.chats[i].review_send_failed = true;
            }
        }
    }

    fn review_submission_pending(&self) -> bool {
        self.chats
            .iter()
            .filter_map(|c| c.review_send.as_ref())
            .any(|s| Some(&s.workspace) == self.project.as_ref())
    }

    fn send_review(&mut self, ctx: &egui::Context, request: Request) -> Result<()> {
        let workspace = self.project.clone().context("Open a project first")?;
        let index = self.selected.context("Select a conversation first")?;
        ensure!(
            crate::sessions::same_project(&self.chats[index].root, &workspace),
            "Select a conversation in this workspace"
        );
        ensure!(
            self.chats[index].preview_parent.is_none(),
            "Subagent session previews are read-only"
        );
        ensure!(
            !self.review_submission_pending(),
            "Waiting for the previous review request"
        );
        let (text, notes) = match request {
            Request::Comments => {
                ensure!(!self.review.comments.is_empty(), "No review comments");
                (
                    comments_prompt(self.lang, &self.review.comments),
                    self.review.comments.iter().cloned().collect(),
                )
            }
            Request::Conflicts => {
                ensure!(!self.review.conflicts.is_empty(), "No Git conflicts");
                (self.review.conflicts_prompt(self.lang), HashSet::new())
            }
        };
        let canvas_enabled = self.prepare_prompt(index)?;
        let chat = &mut self.chats[index];
        chat.submit_text(
            &self.paths,
            ctx,
            text,
            json!({"review":true}),
            // The original prompt.send queues a follow-up if a turn is already running.
            true,
            canvas_enabled,
        )?;
        chat.review_send_failed = false;
        chat.review_send = Some(Submission {
            workspace,
            comments: notes,
            accepted: false,
        });
        chat.timeline.reset_page();
        Ok(())
    }

    pub(crate) fn finish_review_submission(&mut self, sent: Submission) {
        if sent.comments.is_empty() {
            return;
        }
        // Another window may have edited a comment or added one while the worker was starting.
        match edit_comments(&self.paths.desktop, &sent.workspace, |notes| {
            notes.retain(|note| !sent.comments.contains(note));
        }) {
            Ok(notes) if self.project.as_ref() == Some(&sent.workspace) => {
                self.review.comments = notes
            }
            Ok(_) => {}
            Err(error) => self.error = error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests;
