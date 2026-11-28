use super::Group;
use crate::{
    app::{App, Lang},
    branches, storage,
    ui::attempt,
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Ui};
use serde_json::{Map, Value, json};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
};

#[derive(Clone)]
pub(super) struct Target {
    path: PathBuf,
    name: String,
    repository: Option<PathBuf>,
    siblings: Vec<PathBuf>,
    group: bool,
    secondary: bool,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Rename,
    Remove,
    AddWorktree,
    DeleteWorktree,
}
pub(super) struct Prompt {
    target: Target,
    kind: Kind,
    text: String,
    focus: bool,
}
#[derive(Default)]
pub(super) struct State {
    pub prompt: Option<Prompt>,
    pending: Vec<Receiver<Result<Finished>>>,
    reveal_error: Option<String>,
}
enum Finished {
    Created(PathBuf),
    Deleted(Target),
}
impl Target {
    fn new(path: &Path, name: &str, group: &Group, group_header: bool) -> Self {
        Self {
            path: path.into(),
            name: name.into(),
            repository: group.repository.clone(),
            siblings: group
                .projects
                .iter()
                .filter(|t| t.path != path)
                .map(|t| t.path.clone())
                .collect(),
            group: group_header,
            secondary: !group_header
                && group.repository.is_some()
                && group.projects.iter().any(|t| t.path == path && !t.main),
        }
    }
    fn removed(&self, path: &Path) -> bool {
        let key = super::path_key(path);
        super::path_key(&self.path) == key
            || self.group && self.siblings.iter().any(|p| super::path_key(p) == key)
    }
}
pub(super) fn show(
    ui: &mut Ui,
    path: &Path,
    name: &str,
    group: &Group,
    group_header: bool,
    state: &mut State,
    l: Lang,
) {
    if ui
        .button(l.t(
            "Show in file manager",
            "在文件管理器中显示",
            "Показать в проводнике",
        ))
        .clicked()
    {
        if let Err(e) = crate::files::open_in_system(path, true) {
            state.reveal_error = Some(e.to_string());
        }
        ui.close();
    }
    let target = Target::new(path, name, group, group_header);
    for (kind, label) in [
        (
            Kind::AddWorktree,
            l.t("New worktree", "新建工作树", "Новое рабочее дерево"),
        ),
        (Kind::Rename, l.t("Rename", "重命名", "Переименовать")),
        (
            Kind::Remove,
            l.t("Remove from list", "从列表移除", "Удалить из списка"),
        ),
        (
            Kind::DeleteWorktree,
            l.t("Delete worktree", "删除工作树", "Удалить рабочее дерево"),
        ),
    ] {
        if kind == Kind::DeleteWorktree && !target.secondary {
            continue;
        }
        if ui.button(label).clicked() {
            let text = if kind == Kind::Rename {
                name.to_owned()
            } else {
                String::new()
            };
            state.prompt = Some(Prompt {
                target: target.clone(),
                kind,
                text,
                focus: true,
            });
            ui.close();
        }
    }
}
fn paths(conf: &Map<String, Value>, key: &str) -> Vec<PathBuf> {
    conf.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(PathBuf::from))
        .collect()
}
fn remaining(conf: &mut Map<String, Value>, target: &Target, hide: bool) {
    let before = paths(conf, "recentProjects");
    let mut next: Vec<_> = before
        .iter()
        .filter(|p| !target.removed(p))
        .cloned()
        .collect();
    if !target.group
        && let Some(first) = target.siblings.first()
        && !next.iter().any(|p| {
            target
                .siblings
                .iter()
                .any(|s| super::path_key(s) == super::path_key(p))
        })
    {
        let pos = before
            .iter()
            .position(|p| target.removed(p))
            .unwrap_or(next.len())
            .min(next.len());
        next.insert(pos, first.clone());
    }
    if hide && !target.group && !target.siblings.is_empty() {
        let mut hidden = paths(conf, "hiddenWorktrees");
        if !hidden
            .iter()
            .any(|p| super::path_key(p) == super::path_key(&target.path))
        {
            hidden.push(target.path.clone());
        }
        conf.insert("hiddenWorktrees".into(), json!(hidden));
    }
    if conf
        .get("currentProject")
        .and_then(Value::as_str)
        .is_some_and(|p| target.removed(Path::new(p)))
    {
        let fallback = if target.group {
            None
        } else {
            target.siblings.first()
        }
        .or_else(|| next.first());
        conf.insert("currentProject".into(), json!(fallback));
    }
    conf.insert("recentProjects".into(), json!(next));
}
impl App {
    fn forget_sidebar_project(&mut self, target: &Target, hide: bool) -> Result<()> {
        self.config =
            storage::edit_object(&self.paths.config(), |conf| remaining(conf, target, hide))?;
        self.recent = paths(&self.config, "recentProjects");
        if self.project.as_deref().is_some_and(|p| target.removed(p)) {
            let fallback = if target.group {
                None
            } else {
                target.siblings.first()
            }
            .or_else(|| self.recent.first())
            .cloned();
            if let Some(next) = fallback {
                self.open_project(&next, true)?;
            } else {
                self.project = None;
                self.selected = None;
                self.workspace = Default::default();
                self.dock.collapse();
                self.term_show = false;
            }
        }
        self.refresh_sidebar();
        Ok(())
    }
    pub(super) fn last_session_worktree(&self, root: &Path, file: &Path) -> Option<&str> {
        let tree = self.sidebar_data.projects.get(root)?;
        if tree.disk_count() != 1 || tree.lookup(file).is_none() {
            return None;
        }
        self.sidebar_data
            .groups
            .iter()
            .filter(|g| g.repository.is_some())
            .flat_map(|g| &g.projects)
            .find(|w| w.path == root && !w.main)
            .and_then(|w| w.path.file_name()?.to_str())
    }
    pub(super) fn remove_empty_worktree(&mut self, root: &Path, ctx: &egui::Context) -> Result<()> {
        let cache = self.paths.desktop.join("native-session-index-v2.json");
        let remaining = crate::sessions::SessionIndex::load(&cache)
            .list_project(&self.paths, root)?
            .0;
        ensure!(remaining.is_empty(), "New sessions exist in this worktree");
        let group = self
            .sidebar_data
            .groups
            .iter()
            .find(|g| g.projects.iter().any(|w| w.path == root && !w.main))
            .context("Secondary worktree not found")?;
        let target = Target::new(root, "", group, false);
        self.confirm_project(
            Prompt {
                target,
                kind: Kind::DeleteWorktree,
                text: String::new(),
                focus: false,
            },
            ctx,
        )
    }
    fn confirm_project(&mut self, mut action: Prompt, ctx: &egui::Context) -> Result<()> {
        let t = &action.target;
        if action.kind == Kind::Rename {
            let name = action.text.trim();
            ensure!(!name.is_empty(), "Enter a project name");
            let key = format!(
                "{}{}",
                if t.group { "repo:" } else { "" },
                super::path_key(&t.path).to_string_lossy()
            );
            self.config = storage::try_edit_object(&self.paths.config(), |conf| {
                let map = conf
                    .entry("projectDisplayNames")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .context("Invalid project display names")?;
                map.insert(key, json!(name));
                Ok(())
            })?;
            return Ok(());
        }
        if action.kind == Kind::Remove {
            return self.forget_sidebar_project(t, true);
        }
        if action.kind == Kind::DeleteWorktree {
            ensure!(t.secondary, "Only a secondary worktree can be removed");
            ensure!(
                !self.chats.iter().any(|c| c.root == t.path && c.busy),
                "Stop the active turn before deleting this worktree"
            );
        }
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.sidebar_data.project_menu.pending.push(rx);
        thread::spawn(move || {
            let t = action.target;
            let result = (|| {
                let repo = t.repository.as_deref().unwrap_or(&t.path);
                if action.kind == Kind::AddWorktree {
                    let branch = std::mem::take(&mut action.text).trim().to_owned();
                    branches::run(
                        repo,
                        branches::Action::Add {
                            branch: branch.clone(),
                            base: String::new(),
                            origin: false,
                            pr: None,
                        },
                    )?;
                    let tree = branches::trees(repo)?
                        .into_iter()
                        .find(|w| w.branch == branch)
                        .context("Created worktree was not found")?;
                    Ok(Finished::Created(tree.path))
                } else {
                    branches::run(
                        repo,
                        branches::Action::Remove {
                            path: t.path.clone(),
                            force: false,
                        },
                    )?;
                    Ok(Finished::Deleted(t))
                }
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        Ok(())
    }
    pub(crate) fn sidebar_project_dialog(&mut self, ctx: &egui::Context) {
        if let Some(e) = self.sidebar_data.project_menu.reveal_error.take() {
            self.error = e;
        }
        let mut replies = Vec::new();
        self.sidebar_data
            .project_menu
            .pending
            .retain(|rx| match rx.try_recv() {
                Ok(v) => {
                    replies.push(v);
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(_) => false,
            });
        for reply in replies {
            match reply {
                Ok(Finished::Created(p)) => {
                    attempt!(self, self.open_project(&p, true));
                    self.refresh_sidebar();
                }
                Ok(Finished::Deleted(t)) => {
                    attempt!(self, self.forget_sidebar_project(&t, false));
                }
                Err(e) => self.error = e.to_string(),
            }
        }
        let Some(mut action) = self.sidebar_data.project_menu.prompt.take() else {
            return;
        };
        let l = self.lang;
        let title = match action.kind {
            Kind::Rename => l.t("Rename project", "重命名项目", "Переименовать проект"),
            Kind::AddWorktree => l.t("New worktree", "新建工作树", "Новое рабочее дерево"),
            Kind::Remove => l.t("Remove from list", "从列表移除", "Удалить из списка"),
            Kind::DeleteWorktree => l.t("Delete worktree", "删除工作树", "Удалить рабочее дерево"),
        };
        let input = matches!(action.kind, Kind::Rename | Kind::AddWorktree);
        let mut accept = false;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("project-menu-dialog")).show(ctx, |ui| {
            ui.set_min_width(320.);
            ui.heading(title);
            if input {
                let editor = egui::TextEdit::singleline(&mut action.text)
                    .hint_text(l.t(
                        "Branch or display name",
                        "分支或显示名称",
                        "Название ветки или проекта",
                    ))
                    .show(ui);
                if std::mem::take(&mut action.focus) {
                    editor.response.request_focus();
                    let mut state = editor.state;
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::select_all(&editor.galley)));
                    state.store(ctx, editor.response.id);
                }
                accept =
                    ui.input(|i| i.key_pressed(egui::Key::Enter)) && !action.text.trim().is_empty();
            } else {
                ui.label(format!("{title} “{}”?", action.target.name));
            }
            ui.horizontal(|ui| {
                cancel = ui.button(l.t("Cancel", "取消", "Отмена")).clicked();
                accept |= ui
                    .add_enabled(
                        !input || !action.text.trim().is_empty(),
                        egui::Button::new(if input {
                            l.t("Save", "保存", "Сохранить")
                        } else {
                            title
                        }),
                    )
                    .clicked();
            });
        });
        if accept {
            attempt!(self, self.confirm_project(action, ctx));
        } else if !cancel && !response.should_close() {
            self.sidebar_data.project_menu.prompt = Some(action);
        }
    }
}
