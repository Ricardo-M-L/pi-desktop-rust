//! Android session catalog. The client can select only rows which the
//! desktop's own catalog returned for an individually approved workspace.
use crate::{
    sessions::{SessionIndex, Summary, Transcript},
    storage::Paths,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};
mod branches;
mod codemode;
mod commands;
pub(super) mod fork;
pub(super) mod list;
mod live;
mod models;
pub(super) use models::THINKING_LEVELS;
mod nodes;
mod provisional;
pub(super) mod rename;
mod review;
pub(super) mod stream;
mod turns;
mod workspace_files;
use crate::sidebar::path_key;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Grant {
    root: PathBuf,
    physical: PathBuf,
}
impl Grant {
    pub(super) fn for_root(root: &Path) -> anyhow::Result<Self> {
        anyhow::ensure!(root.is_dir(), "Workspace is unavailable");
        Ok(Self {
            root: root.into(),
            physical: root.canonicalize()?,
        })
    }
    pub fn matches(&self, path: &Path) -> bool {
        path_key(path) == path_key(&self.root)
    }
    fn valid(&self) -> bool {
        self.root.canonicalize().is_ok_and(|p| p == self.physical)
    }
}
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Project {
    pub path: PathBuf,
    pub name: String,
    pub branch: String,
    pub repo: Option<PathBuf>,
    pub temporary: bool,
}
#[derive(Default)]
struct Scope {
    paths: Option<Paths>,
    projects: Arc<[Project]>,
    grants: Arc<[Grant]>,
    revision: u64,
    index: Arc<Mutex<Option<SessionIndex>>>,
}
#[derive(Default)]
pub(super) struct Library {
    scope: RwLock<Scope>,
    live: live::Lookup,
    pub(super) sandbox_name_changed: std::sync::atomic::AtomicBool,
    drafts: Mutex<std::collections::HashMap<PathBuf, provisional::Draft>>,
    pub(super) feed: list::Feed,
    pub(super) streams: stream::Streams,
}
#[derive(Clone, Copy)]
pub(super) struct Failure(pub &'static str, pub &'static str);
const DENIED: Failure = Failure("forbidden", "This session or workspace is not shared");
const BAD: Failure = Failure("bad_request", "Invalid method parameters");
const ABSENT: Failure = Failure("not_found", "Session history is unavailable");
type Answer = Result<Value, Failure>;

impl Library {
    pub(super) fn set_projects(&self, paths: &Paths, projects: Vec<Project>) {
        let mut s = self.scope.write().unwrap();
        let changed_profile = s
            .paths
            .as_ref()
            .is_none_or(|p| p.agent != paths.agent || p.desktop != paths.desktop);
        if !changed_profile && projects.as_slice() == &*s.projects {
            return;
        }
        // A sandbox title can change while its rename reply is still in flight.
        // The same roots and repository metadata continue to authorize that request.
        if !changed_profile
            && projects.len() == s.projects.len()
            && projects.iter().zip(s.projects.iter()).all(|(a, b)| {
                a.path == b.path
                    && a.repo == b.repo
                    && a.branch == b.branch
                    && a.temporary == b.temporary
            })
        {
            for (new, old) in projects.iter().zip(s.projects.iter()) {
                if new.name != old.name {
                    self.feed.changed(&new.path);
                }
            }
            s.projects = projects.into();
            return;
        }

        if changed_profile {
            self.drafts.lock().unwrap().clear();
            self.streams.reset();
        }
        s.paths = Some(paths.clone());
        s.projects = projects.into();
        s.revision = s.revision.wrapping_add(1);
        s.index = Default::default();
        self.restrict_drafts(&s);
        self.streams.restrict(&s.projects, &s.grants);
        drop(s);
        self.feed.invalidate();
    }
    pub(super) fn grants(&self, grants: &[Grant]) {
        let mut s = self.scope.write().unwrap();
        if grants != &*s.grants {
            s.grants = Arc::from(grants);
            s.revision = s.revision.wrapping_add(1);
            s.index = Default::default();
            self.restrict_drafts(&s);
            self.streams.restrict(&s.projects, &s.grants);
            drop(s);
            self.feed.invalidate();
        }
    }
    pub(super) fn projects(&self) -> Arc<[Project]> {
        self.scope.read().unwrap().projects.clone()
    }
    pub fn clear_index(&self) {
        self.streams.reset();
        self.scope.write().unwrap().index = Default::default();
    }
    pub fn catalog_changed(&self, root: &Path, rows: &[(PathBuf, Summary)]) {
        if self.feed.has_watchers()
            && self
                .scope
                .read()
                .unwrap()
                .grants
                .iter()
                .any(|g| g.matches(root))
        {
            self.feed.indexed(root, rows);
        }
    }
    pub fn supply(&self, chats: &[crate::conversation::Chat]) {
        self.streams.prune_questions(chats);
        self.feed.observe(chats);
        self.live.supply(chats, |chat| self.capture(chat, None));
    }
    pub fn with_policy<T>(&self, revision: Option<u64>, send: impl FnOnce() -> T) -> Option<T> {
        let scope = self.scope.read().unwrap();
        revision.is_none_or(|r| r == scope.revision).then(send)
    }
    pub fn current(&self, revision: u64) -> bool {
        self.scope.read().unwrap().revision == revision
    }
    pub(super) fn authorize_control(
        &self,
        key: &Path,
        load_history: bool,
        ctx: &eframe::egui::Context,
    ) -> Result<super::control::Target, Failure> {
        let (paths, projects, grants, revision, index) = {
            let s = self.scope.read().unwrap();
            (
                s.paths.clone().ok_or(DENIED)?,
                s.projects.clone(),
                s.grants.clone(),
                s.revision,
                s.index.clone(),
            )
        };
        let mut cache = index.lock().unwrap();
        let catalog = cache.get_or_insert_with(|| {
            SessionIndex::verified_project_index(
                &paths.desktop.join("native-session-index-v2.json"),
            )
        });
        let key = path_key(key);
        for p in projects
            .iter()
            .filter(|p| grants.iter().any(|g| g.matches(&p.path) && g.valid()))
        {
            let files = self.files(catalog, &paths, &p.path)?;
            if let Some((file, summary)) = files.into_iter().find(|(f, _)| path_key(f) == key) {
                drop(cache);
                let mut target = super::control::Target {
                    file,
                    root: p.path.clone(),
                    title: summary.title().to_owned(),
                    revision,
                    history: None,
                };
                self.check_target(&target)?;
                if load_history {
                    let active = self.live.read(HashSet::from([path_key(&p.path)]), ctx)?;
                    if !active.contains_key(&key) {
                        let handle = self.open_session(&target.file, &target.root)?;
                        target.history =
                            Some(Box::new(Self::transcript(handle, &target.root, false)?));
                    }
                }
                return Ok(target);
            }
        }
        Err(DENIED)
    }
    pub(super) fn check_target(&self, target: &super::control::Target) -> Result<(), Failure> {
        let scope = self.scope.read().unwrap();
        if scope.revision != target.revision
            || !scope
                .grants
                .iter()
                .any(|g| g.matches(&target.root) && g.valid())
        {
            return Err(DENIED);
        }
        if let Some(mut file) = self.open_session(&target.file, &target.root)? {
            crate::sessions::verify_workspace(&mut file, &target.root).map_err(|_| DENIED)?;
        }
        Ok(())
    }
    pub fn handles(method: &str) -> bool {
        matches!(
            method,
            "project.list"
                | "session.watchList"
                | "capability.list"
                | "settings.cacheWarming.get"
                | "command.list"
                | "model.list"
                | "session.branches"
                | "session.open"
                | "turn.page"
                | "turn.toolDetail"
                | "file.list"
                | "file.search"
                | "file.read"
                | "review.diff"
                | "session.close"
                | "session.unwatchList"
        )
    }
    pub fn query(
        &self,
        method: &str,
        args: &Value,
        epoch: &str,
        ctx: &eframe::egui::Context,
    ) -> (u64, Answer) {
        let (paths, projects, grants, revision, index) = {
            let s = self.scope.read().unwrap();
            (
                s.paths.clone(),
                s.projects.clone(),
                s.grants.clone(),
                s.revision,
                s.index.clone(),
            )
        };
        let result = (|| {
            let params = args.as_object().ok_or(BAD)?;
            let expected: &[&str] = match method {
                "project.list" | "session.unwatchList" | "settings.cacheWarming.get" => &[],
                "session.watchList" => &["projectId"],
                "session.open" => &["sessionKey", "cursor"],
                "session.close" | "session.branches" | "model.list" | "capability.list"
                | "command.list" => &["sessionKey"],
                "turn.page" => &["sessionKey", "before", "limit"],
                "turn.toolDetail" => &["sessionKey", "toolCallId"],
                "file.list" => &["sessionKey", "path", "dotfiles"],
                "file.search" => &["sessionKey", "query"],
                "file.read" => &["sessionKey", "path"],
                "review.diff" => &["sessionKey", "scope", "path", "turnId"],
                _ => return Err(BAD),
            };
            if !params.keys().all(|k| expected.contains(&k.as_str())) {
                return Err(BAD);
            }
            if method == "settings.cacheWarming.get" {
                let paths = paths.as_ref().ok_or(DENIED)?;
                let settings = crate::storage::read_object(&paths.settings())
                    .map_err(|_| Failure("internal", "Could not read Pi settings"))?;
                let mode = settings
                    .get("cacheWarming")
                    .and_then(Value::as_str)
                    .filter(|s| matches!(*s, "streaming" | "idle" | "off"))
                    .unwrap_or("streaming");
                return Ok(json!({"mode":mode}));
            }
            if method == "capability.list" {
                let file = args["sessionKey"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(BAD)?;
                let target = self.authorize_control(Path::new(file), false, ctx)?;
                let config =
                    crate::storage::read_object(&paths.as_ref().ok_or(DENIED)?.config())
                        .map_err(|_| Failure("internal", "Could not read session capabilities"))?;
                self.check_target(&target)?;
                return Ok(crate::capabilities::catalog(&config, &target.file));
            }
            if method == "session.unwatchList" {
                return Ok(json!({}));
            }
            let review = (method == "review.diff")
                .then(|| review::Request::parse(args))
                .transpose()?;
            let file = method
                .starts_with("file.")
                .then(|| workspace_files::Request::parse(method, args))
                .transpose()?;
            if method == "command.list" || file.is_some() || review.as_ref().is_some_and(|r| r.git)
            {
                let key = args["sessionKey"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(BAD)?;
                let target = self.authorize_control(Path::new(key), false, ctx)?;
                let grant = grants
                    .iter()
                    .find(|g| g.matches(&target.root) && g.valid())
                    .ok_or(DENIED)?;
                let reply = if method == "command.list" {
                    commands::list(paths.as_ref().ok_or(DENIED)?, grant, &|| {
                        !self.current(revision)
                    })?
                } else if let Some(file) = file {
                    file.run(grant)?
                } else {
                    review::working_tree(&grant.physical, review.as_ref().and_then(|r| r.path))?
                };
                return if grant.valid() {
                    Ok(reply)
                } else {
                    Err(DENIED)
                };
            }
            let permitted: Vec<_> = projects
                .iter()
                .filter(|p| grants.iter().any(|g| g.matches(&p.path) && g.valid()))
                .collect();
            if method == "project.list" {
                let list = permitted
                    .iter()
                    .map(|p| {
                        let mut item = json!({"id":p.path,"name":p.name});
                        if !p.branch.is_empty() {
                            item["branch"] = json!(p.branch);
                        }
                        if let Some(repo) = &p.repo {
                            item["repo"] = json!(repo);
                        }
                        if p.temporary {
                            item["temporary"] = true.into();
                        }
                        item
                    })
                    .collect::<Vec<_>>();
                return Ok(json!({"projects":list,"allowAllProjects":false}));
            }
            let project_id = params
                .get("projectId")
                .map(|p| p.as_str().ok_or(BAD))
                .transpose()?;
            let selected: Vec<_> = match project_id {
                Some(id) => vec![
                    permitted
                        .into_iter()
                        .find(|p| path_key(&p.path) == path_key(Path::new(id)))
                        .ok_or(DENIED)?,
                ],
                None => permitted,
            };
            let key = if method == "session.watchList" {
                None
            } else {
                Some(
                    params
                        .get("sessionKey")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or(BAD)?,
                )
            };
            if selected.is_empty() {
                return if key.is_none() {
                    Ok(json!({"sessions":[]}))
                } else {
                    Err(DENIED)
                };
            }
            let paths = paths.ok_or(DENIED)?;
            let live = self
                .live
                .read(selected.iter().map(|p| path_key(&p.path)).collect(), ctx)?;
            let mut cache = index.lock().unwrap();
            let catalog = cache.get_or_insert_with(|| {
                SessionIndex::verified_project_index(
                    &paths.desktop.join("native-session-index-v2.json"),
                )
            });
            let mut rows = Vec::new();
            for p in selected {
                let files = self.files(catalog, &paths, &p.path)?;
                rows.extend(files.into_iter().map(|(f, s)| (p, f, s)));
            }
            drop(cache);
            if let Some(key) = key {
                let (p, file, summary) = rows
                    .iter()
                    .find(|(_, f, _)| path_key(f) == path_key(Path::new(key)))
                    .ok_or(DENIED)?;
                if method == "session.close" {
                    return Ok(json!({}));
                }
                let mut file_handle = self.open_session(file, &p.path)?;
                let status = live.get(&path_key(file));
                if method == "model.list" {
                    if let Some(handle) = &mut file_handle {
                        crate::sessions::verify_workspace(handle, &p.path).map_err(|_| DENIED)?;
                    }
                    return models::list(&paths, status, &|| !self.current(revision));
                }
                let cursor = params.get("cursor");
                if let Some(c) = cursor {
                    if c.as_object().is_none_or(|o| o.len() != 2)
                        || !c["epoch"].is_string()
                        || c["seq"].as_u64().is_none()
                    {
                        return Err(BAD);
                    }
                    if let Some(handle) = &mut file_handle {
                        crate::sessions::verify_workspace(handle, &p.path).map_err(|_| DENIED)?;
                    }
                    if let Some((seq, patches, live_state, questions)) =
                        self.streams.replay(&p.path, file, c, epoch)
                    {
                        let mut state = session_state(status);
                        if let Some(fields) = live_state.as_object() {
                            for (k, v) in fields {
                                state[k] = v.clone();
                            }
                        }
                        return Ok(
                            json!({"sessionKey":file,"title":summary.title(),"epoch":epoch,"seq":seq,"kind":"replay","patches":patches,"state":state,"pendingUi":questions}),
                        );
                    }
                }
                let mut transcript = Self::transcript(file_handle, &p.path, true)?;
                if method == "session.branches" {
                    return Ok(branches::list(
                        &transcript,
                        status.and_then(|s| s.leaf.as_ref()),
                    ));
                }
                if let Some(leaf) = status.and_then(|s| s.leaf.as_ref()) {
                    match leaf {
                        Some(id) => transcript.select_leaf(Some(id)),
                        None => transcript.clear_active(),
                    }
                }
                let cards = nodes::Cards::new(&paths, &p.path);
                if let Some(request) = review {
                    let live = self.streams.review_turn(file, &p.path, request.turn);
                    let turn = match live {
                        Some(turn) => turn,
                        None => turns::review_turn(&transcript, request.turn, &cards)
                            .ok_or(review::MISSING_TURN)?,
                    };
                    return review::turn(&turn, request.path);
                }
                if method == "turn.toolDetail" {
                    let id = args["toolCallId"].as_str().ok_or(BAD)?;
                    let (node, output) = self.streams.tool(file, &p.path, id);
                    let mut detail = match node {
                        Some(node) => {
                            let mut d = json!({"node":node});
                            if let Some(preview) = node.get("preview") {
                                d["output"] = preview.clone();
                            }
                            d
                        }
                        None => turns::detail(&transcript, &cards, id)?,
                    };
                    if let Some(text) = output {
                        detail["output"] = text.into();
                    }
                    return Ok(detail);
                }
                let want_page = method == "turn.page";
                let before = if want_page {
                    Some(args["before"].as_str().ok_or(BAD)?)
                } else {
                    None
                };
                let limit = if want_page {
                    args["limit"]
                        .as_u64()
                        .filter(|v| (1..=50).contains(v))
                        .ok_or(BAD)? as usize
                } else {
                    20
                };
                let (turns, older) = turns::page(&transcript, before, limit, &cards)?;
                if want_page {
                    return Ok(json!({"turns":turns,"hasOlder":older}));
                }
                let mut out = json!({"sessionKey":file,"title":summary.title(),"epoch":epoch,"seq":0,"kind":"snapshot","turns":turns,"hasOlder":older,"state":session_state(status),"pendingUi":[]});
                let scope = self.scope.read().unwrap();
                if scope.revision != revision {
                    return Err(DENIED);
                }
                self.streams.open(&p.path, file, cursor, &mut out);
                Ok(out)
            } else {
                rows.sort_by(|a, b| b.2.activity.cmp(&a.2.activity).then_with(|| b.1.cmp(&a.1)));
                let approved: HashSet<_> = rows.iter().map(|(_, f, _)| path_key(f)).collect();
                let list = rows
                    .iter()
                    .map(|(project, file, s)| {
                        summary_row(
                            project,
                            file,
                            s,
                            &approved,
                            live.get(&path_key(file)),
                        )
                    })
                    .collect::<Vec<_>>();
                Ok(json!({"sessions":list}))
            }
        })();
        (
            revision,
            if self.current(revision) {
                result
            } else {
                Err(DENIED)
            },
        )
    }
}
fn session_state(status: Option<&live::Status>) -> Value {
    let mut state = json!({"running":status.is_some_and(|s|s.running)});
    if let Some(s) = status {
        if !s.model.is_empty() {
            state["model"] = json!(s.model);
        }
        if !s.levels.is_empty() {
            state["availableThinking"] = json!(s.levels);
        }
        if !s.thinking.is_empty() {
            state["thinking"] = json!(s.thinking);
        }
    }
    state
}
pub(super) fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    open_regular_mode(path, false)
}
fn open_regular_mode(path: &Path, append: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).append(append);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("Expected a session file"));
    }
    Ok(file)
}
fn summary_row(
    p: &Project,
    file: &Path,
    s: &Summary,
    visible: &HashSet<PathBuf>,
    live: Option<&live::Status>,
) -> Value {
    let status=live.map_or("idle", |s|s.status);
    let mut item = json!({"projectId":p.path,"sessionKey":file,"title":s.title(),"status":status,"updatedAt":s.activity});
    let preview=live.and_then(|v|v.question.as_deref()).unwrap_or(&s.first);
    if !preview.is_empty() {
        item["preview"] = preview
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(200)
            .collect::<String>()
            .into();
    }
    if let Some(parent) = &s.parent
        && visible.contains(&path_key(parent))
    {
        item[if s.forked {
            "forkedFromSessionKey"
        } else {
            "parentSessionKey"
        }] = json!(parent);
    }
    item
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    #[test]
    fn withdrawing_a_project_invalidates_an_in_flight_session_listing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let paths = Paths {
            desktop: dir.path().join("data"),
            agent: dir.path().join("agent"),
        };
        let library = Library::default();
        library.set_projects(
            &paths,
            vec![Project {
                path: root.clone(),
                name: "Fixture".into(),
                branch: String::new(),
                repo: None,
                temporary: false,
            }],
        );
        library.grants(&[Grant::for_root(&root).unwrap()]);
        let ctx = eframe::egui::Context::default();
        let (ready, rx) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = ready.send(());
        });
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                library.query(
                    "session.watchList",
                    &json!({"projectId":root}),
                    "test",
                    &ctx,
                )
            });
            let deadline = Instant::now() + Duration::from_secs(1);
            while !library.live.requested() && Instant::now() < deadline {
                let _ = rx.recv_timeout(Duration::from_millis(10));
            }
            assert!(library.live.requested());
            library.grants(&[]);
            library.supply(&[]);
            let (revision, result) = handle.join().unwrap();
            assert!(matches!(result, Err(Failure("forbidden", _))));
            assert!(!library.current(revision));
        });
    }
    #[cfg(unix)]
    #[test]
    fn sharing_a_workspace_alias_stays_bound_to_the_chosen_directory() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("A");
        let second = dir.path().join("B");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let alias = dir.path().join("alias");
        symlink(&first, &alias).unwrap();
        let grant = Grant::for_root(&alias).unwrap();
        assert!(grant.valid());
        std::fs::remove_file(&alias).unwrap();
        symlink(&second, &alias).unwrap();
        assert!(!grant.valid());
        assert!(!grant.matches(&second));
    }
}
