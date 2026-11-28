//! Keep an open Review panel synchronized with tool activity without running Git in the UI thread.
use crate::{
    app::{App, Dock},
    git::{self, Change},
    latest::Latest,
};
use eframe::egui;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

struct Snapshot {
    rows: Vec<Change>,
    branch: String,
}
type Request = PathBuf;
#[derive(Default)]
pub(crate) struct Live {
    worker: Option<Latest<Request, Snapshot>>,
    due: Option<Instant>,
}

impl App {
    pub(crate) fn update_live_review(&mut self, changed: bool, ctx: &egui::Context) {
        if !self.dock.shows(Dock::Review) {
            self.review.expanded.suspend();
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
                let worker = self.review.live.worker.get_or_insert_with(|| {
                    Latest::start(ctx, |root: Request, _| {
                        let rows = git::changes(&root)?;
                        let branch = git::output(&root, &["branch", "--show-current"])
                            .unwrap_or_default()
                            .trim()
                            .to_owned();
                        Ok(Snapshot { rows, branch })
                    })
                });
                if let Err(error) = worker.submit(root.clone()) {
                    self.review.git_notice = error.to_string();
                }
            }
        }
        let Some(result) = self.review.live.worker.as_ref().and_then(Latest::take) else {
            return;
        };
        match result {
            Ok(snapshot) => {
                self.review.git_notice.clear();
                self.review.branch = snapshot.branch;
                self.review.set_changes(snapshot.rows);
            }
            Err(error) => {
                self.review.git_notice = error.to_string();
                self.review.branch.clear();
                self.review.set_changes(Vec::new());
            }
        }
    }
}
