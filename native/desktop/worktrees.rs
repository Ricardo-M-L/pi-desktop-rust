//! The Worktrees dock only reads Git while visible. Mutations finish independently of its tab.
mod pull_requests;
mod view;

use crate::{
    app::{App, Dock},
    branches::{self, Action, Repository, Status, Tree},
    conversation::Chat,
    latest::Latest,
    storage,
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

struct Snapshot {
    repo: Repository,
    statuses: HashMap<PathBuf, Status>,
}
struct Request {
    root: PathBuf,
    hidden: HashSet<PathBuf>,
}
impl Snapshot {
    fn read(request: Request, cancelled: &dyn Fn() -> bool) -> Result<Self> {
        let root = request.root;
        let mut repo = Repository::read(&root)?;
        repo.branches.retain(|b| !b.remote);
        repo.trees
            .retain(|t| !request.hidden.contains(&crate::sidebar::path_key(&t.path)));
        let mut statuses = HashMap::new();
        for tree in &repo.trees {
            if cancelled() {
                break;
            }
            if tree.path == root {
                statuses.insert(tree.path.clone(), repo.status.clone());
            } else if let Ok(s) = Status::read(&tree.path) {
                statuses.insert(tree.path.clone(), s);
            }
        }
        Ok(Self { repo, statuses })
    }
}

fn branch_from_prompt(prompt: &str) -> String {
    let prompt = if prompt.trim().is_empty() {
        "parallel"
    } else {
        prompt
    };
    let slug: String = prompt
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '/')
        .filter(|word| !word.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join("-")
        .replace('/', "-")
        .trim_matches('-')
        .chars()
        .take(28)
        .collect();
    let slug = if slug.is_empty() { "task" } else { &slug };
    let mut seed = uuid::Uuid::new_v4().as_u128();
    let suffix: String = (0..4)
        .map(|_| {
            let ch = char::from_digit((seed % 36) as u32, 36).unwrap();
            seed /= 36;
            ch
        })
        .collect();
    format!("wt/{slug}-{suffix}")
}

enum Change {
    Create {
        branch: String,
        base: String,
        origin: bool,
        prompt: String,
    },
    Remove {
        paths: Vec<PathBuf>,
        bulk: bool,
    },
}
struct Complete {
    main: PathBuf,
    created: Option<(PathBuf, String)>,
    removed: Vec<PathBuf>,
    failures: Vec<String>,
}
fn mutate(root: &Path, change: Change) -> Result<Complete> {
    let trees = branches::trees(root)?;
    let main = trees
        .iter()
        .find(|t| t.main)
        .context("Missing main worktree")?
        .path
        .clone();
    let mut out = Complete {
        main: main.clone(),
        created: None,
        removed: Vec::new(),
        failures: Vec::new(),
    };
    match change {
        Change::Create {
            branch,
            base,
            origin,
            prompt,
        } => {
            branches::run(
                root,
                Action::Add {
                    branch: branch.clone(),
                    base,
                    origin,
                    pr: None,
                },
            )?;
            let tree = branches::trees(&main)?
                .into_iter()
                .find(|t| t.branch == branch)
                .context("Created worktree not found")?;
            out.created = Some((tree.path, prompt));
        }
        Change::Remove { paths, bulk } => {
            for path in paths {
                let res = (|| -> Result<()> {
                    if bulk {
                        let s = Status::read(&path)?;
                        ensure!(
                            s.dirty == 0 && s.ahead == 0,
                            "Worktree is no longer clean and idle"
                        );
                    }
                    branches::run(
                        &main,
                        Action::Remove {
                            path: path.clone(),
                            force: !bulk,
                        },
                    )?;
                    Ok(())
                })();
                match res {
                    Ok(()) => out.removed.push(path),
                    Err(e) => out.failures.push(format!("{}: {e}", path.display())),
                }
            }
        }
    }
    Ok(out)
}

struct Pending {
    origin: PathBuf,
    result: Receiver<Result<Complete>>,
}
#[derive(Default)]
pub(crate) struct Panel {
    root: Option<PathBuf>,
    loader: Option<Latest<Request, Snapshot>>,
    next: Option<Instant>,
    loading: bool,
    focused: bool,
    reveal_confirmation: bool,
    data: Option<Snapshot>,
    links: pull_requests::PullRequests,
    error: String,
    pending: Option<Pending>,
    create: bool,
    focus_branch: bool,
    branch: String,
    base: String,
    origin: bool,
    prompt: String,
    confirm: Option<Vec<PathBuf>>,
    bulk: bool,
}
impl Panel {
    pub(crate) fn refresh(&mut self) {
        self.next = None;
    }
    fn start(&mut self, root: &Path, action: Change, ctx: &egui::Context) {
        if self.pending.is_some() {
            return;
        }
        let origin = root.to_owned();
        let task = origin.clone();
        let awake = ctx.clone();
        let (tx, result) = mpsc::channel();
        self.pending = Some(Pending { origin, result });
        self.error.clear();
        std::thread::spawn(move || {
            let _ = tx.send(mutate(&task, action));
            awake.request_repaint();
        });
    }
    fn read(&mut self, root: &Path, hidden: Option<&Value>, ctx: &egui::Context) {
        let switched = self.root.as_deref() != Some(root);
        if switched {
            self.root = Some(root.to_owned());
            self.links = Default::default();
            self.data = None;
            self.next = None;
            self.confirm = None;
            self.branch.clear();
            self.base.clear();
            self.origin = false;
            self.prompt.clear();
            self.loading = false;
            self.error.clear();
        }
        let loader = self
            .loader
            .get_or_insert_with(|| Latest::start(ctx, Snapshot::read));
        if !switched && let Some(res) = loader.take() {
            self.loading = false;
            if self.next.is_some() {
                self.next = Some(Instant::now() + Duration::from_secs(15));
            }
            match res {
                Ok(snapshot) => {
                    if self.data.is_none() {
                        self.error.clear();
                    }
                    self.links.update(&snapshot, ctx);
                    self.data = Some(snapshot);
                }
                Err(e) => {
                    self.data = None;
                    self.error = e.to_string();
                }
            }
        }
        self.links.poll();
        let now = Instant::now();
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.next = None;
        }
        self.focused = focused;
        if !self.loading && (self.next.is_none() || focused && self.next.is_some_and(|t| t <= now))
        {
            let hidden = hidden
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|p| crate::sidebar::path_key(Path::new(p)))
                .collect();
            match loader.submit(Request {
                root: root.to_owned(),
                hidden,
            }) {
                Ok(()) => self.loading = true,
                Err(e) => self.error = e.to_string(),
            }
            self.next = Some(now + Duration::from_secs(15));
        }
        if focused
            && !self.loading
            && let Some(next) = self.next
        {
            ctx.request_repaint_after(next.saturating_duration_since(now));
        }
    }
}

impl App {
    pub(crate) fn open_worktree_creator(&mut self, root: &Path) -> Result<()> {
        if self.project.as_deref() != Some(root) {
            self.open_project(root, true)?;
        }
        self.open_dock(Dock::Worktrees)?;
        self.worktrees.create = true;
        self.worktrees.focus_branch = true;
        Ok(())
    }
    fn launch_worktree_chat(
        &mut self,
        path: PathBuf,
        prompt: String,
        ctx: &egui::Context,
    ) -> Result<()> {
        let id = self.chats.len();
        self.chats
            .push(Chat::new(path.clone(), None, "New session".into()));
        self.chats[id].draft = prompt;
        let fixed = self
            .config
            .get("recentProjectsFixedOrder")
            .and_then(|x| x.as_bool())
            .unwrap_or(true);
        self.config = storage::edit_object(&self.paths.config(), |m| {
            let current: Vec<PathBuf> = m
                .get("recentProjects")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            m.insert(
                "recentProjects".into(),
                json!(storage::recent_after_open(&current, &path, fixed)),
            );
        })?;
        self.recent = serde_json::from_value(self.config["recentProjects"].clone())?;
        self.refresh_sidebar();
        self.make_room(id)?;
        let capabilities = self.active_capabilities(id);
        self.chats[id].prompt(&self.paths, ctx, false, capabilities)
    }
    pub(crate) fn poll_worktree_actions(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "qa-input")]
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-worktrees-status")))
            .unwrap_or(false)
        {
            println!(
                "PI_WORKTREES {}",
                json!({
                    "project":self.project, "open":self.dock.shows(Dock::Worktrees), "create":self.worktrees.create,
                    "ready":self.worktrees.root.as_ref()==self.project.as_ref() && self.worktrees.data.is_some(),
                    "branch":self.worktrees.branch, "promptLength":self.worktrees.prompt.len(),
                    "pending":self.worktrees.pending.is_some(), "confirm":self.worktrees.confirm.is_some(),
                    "error":self.worktrees.error, "terminals":self.terminals.len(),
                    "busyRoots":self.chats.iter().filter(|c|c.busy).map(|c|&c.root).collect::<Vec<_>>(),
                })
            );
        }
        if !self.dock.shows(Dock::Worktrees) && self.worktrees.loader.is_some() {
            self.worktrees.data = None;
            self.worktrees.links = Default::default();
            self.worktrees.root = None;
            self.worktrees.confirm = None;
            self.worktrees.create = false;
            self.worktrees.loader = None;
            self.worktrees.loading = false;
            self.worktrees.next = None;
        }
        let Some(pending) = self.worktrees.pending.as_ref() else {
            return;
        };
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("Worktree operation stopped")),
        };
        let origin = self.worktrees.pending.take().unwrap().origin;
        let done = result.and_then(|mut out| {
            let still_here = self.project.as_ref() == Some(&origin);
            for path in out.removed {
                if let Err(e) = self.forget_removed_worktree(&path, &out.main) {
                    out.failures.push(e.to_string());
                }
            }
            if let Some((path, prompt)) = out.created {
                self.worktrees.create = false;
                self.worktrees.branch.clear();
                self.worktrees.prompt.clear();
                if !prompt.is_empty() {
                    self.launch_worktree_chat(path, prompt, ctx)?;
                } else if still_here {
                    self.open_project(&path, true)?;
                }
                self.refresh_sidebar();
            }
            ensure!(out.failures.is_empty(), "{}", out.failures.join("\n"));
            Ok(())
        });
        self.worktrees.refresh();
        if let Err(e) = done {
            self.worktrees.error = e.to_string();
            self.error = e.to_string();
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests;
