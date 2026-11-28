//! Row identity is the repository-relative path and the index/worktree side.
//! A single worker loads visible file bodies. Closing a body releases its patch.
use crate::{
    git::{self, Change, Patch},
    latest::Latest,
};
use eframe::egui;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct FileView {
    pub open: bool,
    pub patch: Option<Patch>,
    pub anchor: Option<(u32, bool, Option<usize>)>,
    pub note: String,
    pub error: String,
    pub fresh: bool,
}

impl FileView {
    fn close(&mut self) {
        self.open = false;
        self.patch = None;
        self.anchor = None;
        self.fresh = false;
        self.error.clear();
    }

    fn receive(&mut self, result: anyhow::Result<Patch>) {
        self.fresh = true;
        match result {
            Ok(patch) => {
                self.error.clear();
                if self.patch.as_ref().is_none_or(|old| old.text != patch.text) {
                    self.anchor = None;
                    self.patch = Some(patch);
                }
            }
            Err(error) => {
                self.error = error.to_string();
                self.patch = None;
                self.anchor = None;
            }
        }
    }
}

type Request = (PathBuf, Change, bool);
type Loaded = (PathBuf, bool, anyhow::Result<Patch>);

#[derive(Default)]
pub(crate) struct Expanded {
    groups: [HashMap<PathBuf, FileView>; 2],
    pub bulk: bool,
    worker: Option<Latest<Request, Loaded>>,
    pending: bool,
}

impl Expanded {
    pub fn is_open(&self, path: &Path, staged: bool) -> bool {
        self.groups[usize::from(staged)]
            .get(path)
            .map_or(self.bulk, |f| f.open)
    }

    pub fn get(&mut self, path: &Path, staged: bool) -> &mut FileView {
        let group = &mut self.groups[usize::from(staged)];
        if !group.contains_key(path) {
            group.insert(
                path.to_owned(),
                FileView {
                    open: self.bulk,
                    ..Default::default()
                },
            );
        }
        group.get_mut(path).unwrap()
    }

    pub fn toggle(&mut self, path: &Path, staged: bool) {
        let file = self.get(path, staged);
        if file.open {
            file.close();
        } else {
            file.open = true;
        }
    }

    pub fn remount_scope(&mut self) {
        *self = Self {
            bulk: self.bulk,
            ..Default::default()
        };
    }

    pub fn toggle_all(&mut self) {
        self.bulk = !self.bulk;
        for group in &mut self.groups {
            group.retain(|_, file| {
                file.open = self.bulk;
                if !file.open {
                    file.close();
                }
                file.open || !file.note.is_empty()
            });
        }
    }

    pub fn invalidate(&mut self, rows: &[Change]) {
        self.worker = None;
        self.pending = false;
        for (side, group) in self.groups.iter_mut().enumerate() {
            if group.is_empty() {
                continue;
            }
            let current: HashSet<_> = rows
                .iter()
                .filter(|r| if side == 1 { r.staged() } else { r.unstaged() })
                .map(|r| r.path.as_path())
                .collect();
            group.retain(|path, file| {
                file.fresh = false;
                current.contains(path.as_path())
            });
        }
    }

    pub fn request(&mut self, root: &Path, row: &Change, staged: bool, ctx: &egui::Context) {
        if self.pending || self.get(&row.path, staged).fresh {
            return;
        }
        let worker = self.worker.get_or_insert_with(|| {
            Latest::start(ctx, |(root, row, staged): Request, _| {
                let patch = git::diff(&root, &row, staged);
                Ok((row.path, staged, patch))
            })
        });
        match worker.submit((root.to_owned(), row.clone(), staged)) {
            Ok(()) => self.pending = true,
            Err(error) => self.get(&row.path, staged).receive(Err(error)),
        }
    }

    pub fn poll(&mut self) {
        if let Some(Ok((path, staged, patch))) = self.worker.as_ref().and_then(Latest::take) {
            self.pending = false;
            if let Some(file) = self.groups[usize::from(staged)].get_mut(&path)
                && file.open
            {
                file.receive(patch);
            }
        }
    }
}
