//! Keep an open Review panel synchronized with tool activity without running Git in the UI thread.
use crate::{
    app::{App, Dock, Review},
    git::{self, Change, Patch},
    latest::Latest,
};
use eframe::egui;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

type Selected = (PathBuf, bool);
struct Snapshot {
    rows: Vec<Change>,
    branch: String,
    selected: Option<(Selected, anyhow::Result<Patch>)>,
}
type Request = (PathBuf, Option<Selected>);
#[derive(Default)]
pub(crate) struct Live {
    worker: Option<Latest<Request, Snapshot>>,
    due: Option<Instant>,
}

impl Review {
    fn selected_file(&self) -> Option<Selected> {
        let (index, staged) = self.selected?;
        Some((self.rows.get(index)?.path.clone(), staged))
    }
}

impl App {
    pub(crate) fn update_live_review(&mut self, changed: bool, ctx: &egui::Context) {
        if !self.dock.shows(Dock::Review) {
            if changed {
                self.review.project = None;
            }
            self.review.live = Live::default();
            return;
        }
        let Some(root) = self.project.as_ref() else {
            return;
        };
        if changed || self.review.project.as_ref() != Some(root) {
            self.review.project = Some(root.clone());
            // An entire burst of nested tools needs just one snapshot after they finish.
            self.review
                .live
                .due
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(120));
        }
        if let Some(due) = self.review.live.due {
            let now = Instant::now();
            if now < due {
                ctx.request_repaint_after(due - now);
            } else {
                self.review.live.due = None;
                let selected = self.review.selected_file();
                let worker = self.review.live.worker.get_or_insert_with(|| {
                    Latest::start(ctx, |(root, selected): Request, _| {
                        let rows = git::changes(&root)?;
                        let branch = git::output(&root, &["branch", "--show-current"])
                            .unwrap_or_default()
                            .trim()
                            .to_owned();
                        let selected = selected.and_then(|(path, staged)| {
                            let row = rows.iter().find(|r| {
                                r.path == path && if staged { r.staged() } else { r.unstaged() }
                            })?;
                            let diff = git::diff(&root, row, staged);
                            Some(((path, staged), diff))
                        });
                        Ok(Snapshot {
                            rows,
                            branch,
                            selected,
                        })
                    })
                });
                if let Err(error) = worker.submit((root.clone(), selected)) {
                    self.review.git_notice = error.to_string();
                }
            }
        }
        let Some(result) = self.review.live.worker.as_ref().and_then(Latest::take) else {
            return;
        };
        match result {
            Ok(snapshot) => {
                let selected = self.review.selected_file();
                self.review.git_notice.clear();
                self.review.branch = snapshot.branch;
                self.review.set_changes(snapshot.rows);
                self.review.selected = selected.as_ref().and_then(|(path, staged)| {
                    self.review
                        .rows
                        .iter()
                        .position(|r| {
                            &r.path == path && if *staged { r.staged() } else { r.unstaged() }
                        })
                        .map(|index| (index, *staged))
                });
                if self.review.selected.is_none() {
                    self.review.patch = Patch::default();
                    self.review.anchor = None;
                } else if let Some((file, patch)) = snapshot.selected
                    && Some(&file) == selected.as_ref()
                {
                    match patch {
                        Ok(patch) => {
                            if self.review.patch.text != patch.text {
                                self.review.anchor = None;
                            }
                            self.review.patch = patch;
                        }
                        Err(error) => {
                            self.error = error.to_string();
                            self.review.selected = None;
                            self.review.anchor = None;
                            self.review.patch = Patch::default();
                        }
                    }
                }
            }
            Err(error) => {
                self.review.git_notice = error.to_string();
                self.review.branch.clear();
                self.review.set_changes(Vec::new());
                self.review.selected = None;
                self.review.patch = Patch::default();
                self.review.anchor = None;
            }
        }
    }
}
