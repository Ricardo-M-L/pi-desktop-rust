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
    visible: bool,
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

    pub fn suspend(&mut self) {
        if !std::mem::take(&mut self.visible) {
            return;
        }
        self.worker = None;
        self.pending = false;
        for group in &mut self.groups {
            for file in group.values_mut() {
                file.patch = None;
                file.anchor = None;
                file.fresh = false;
                file.error.clear();
            }
        }
    }

    pub fn poll(&mut self) {
        self.visible = true;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        process::Command,
        time::{Duration, Instant},
    };

    #[test]
    fn refresh_matches_each_patch_and_comment_to_its_git_side_and_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let git = |args: &[&str]| {
            let result = Command::new("git")
                .current_dir(root)
                .args([
                    "-c",
                    "user.name=Review",
                    "-c",
                    "user.email=review@example.invalid",
                    "-c",
                    "commit.gpgSign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["init", "--quiet"]);
        let path = Path::new("both.txt");
        fs::write(root.join(path), "base\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        fs::write(root.join(path), "index\n").unwrap();
        git(&["add", "."]);
        fs::write(root.join(path), "worktree\n").unwrap();
        let mut rows = git::changes(root).unwrap();
        let mut expanded = Expanded::default();
        let ctx = egui::Context::default();
        let load = |expanded: &mut Expanded, rows: &[Change], staged| {
            let row = rows.iter().find(|r| r.path == path).unwrap();
            expanded.request(root, row, staged, &ctx);
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                expanded.poll();
                if expanded.get(path, staged).fresh {
                    break;
                }
                assert!(Instant::now() < until, "background diff timed out");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        expanded.toggle_all();
        for (side, text) in [(true, "+index\n"), (false, "+worktree\n")] {
            load(&mut expanded, &rows, side);
            let view = expanded.get(path, side);
            assert!(view.patch.as_ref().unwrap().text.contains(text));
            view.anchor = Some((1, false, Some(0)));
            view.note = text.into();
        }
        fs::write(root.join("aaa.txt"), "new first row\n").unwrap();
        git(&["add", "--", "aaa.txt"]);
        fs::write(root.join(path), "edited\n").unwrap();
        rows = git::changes(root).unwrap();
        assert_eq!(rows[1].path, path);
        expanded.invalidate(&rows);
        for side in [true, false] {
            load(&mut expanded, &rows, side);
        }
        let index = expanded.get(path, true);
        assert_eq!(index.anchor, Some((1, false, Some(0))));
        assert_eq!(index.note, "+index\n");
        let worktree = expanded.get(path, false);
        assert_eq!(worktree.anchor, None);
        assert_eq!(worktree.note, "+worktree\n");
        assert!(worktree.patch.as_ref().unwrap().text.contains("+edited\n"));
        expanded.toggle(path, false);
        assert!(!expanded.is_open(path, false));
        assert!(expanded.is_open(path, true));
        assert!(expanded.get(path, false).patch.is_none());
        git(&["add", "--", "both.txt"]);
        expanded.invalidate(&git::changes(root).unwrap());
        assert!(!expanded.groups[0].contains_key(path));
        assert_eq!(expanded.get(path, true).note, "+index\n");
        expanded.suspend();
        let reopened = expanded.get(path, true);
        assert!(reopened.open && reopened.patch.is_none() && !reopened.fresh);
        assert_eq!(reopened.note, "+index\n");
        load(&mut expanded, &git::changes(root).unwrap(), true);
        assert!(
            expanded
                .get(path, true)
                .patch
                .as_ref()
                .unwrap()
                .text
                .contains("+edited\n")
        );
        expanded.toggle_all();
        assert!(!expanded.is_open(path, true));
        assert!(expanded.get(path, true).patch.is_none());
    }
}
