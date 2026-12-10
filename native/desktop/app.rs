use crate::{
    conversation::{Chat, file_label},
    git::Change,
    sessions::{SessionIndex, Summary, Transcript},
    storage::{self, Paths},
    terminal::Terminal,
};
use anyhow::{Context, Result, bail};
use eframe::egui;
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dock {
    Canvas,
    Browser,
    Review,
    Files,
    Tree,
    Run,
    Context,
    Worktrees,
    Github,
    #[serde(untagged)]
    Adapter(String),
}
pub struct Review {
    pub(crate) profile: crate::review::profile::Profile,
    pub(crate) live: crate::review::live::Live,
    pub project: Option<PathBuf>,
    pub rows: Vec<Change>,
    pub(crate) conflicts: Vec<usize>,
    pub(crate) expanded: crate::review::expanded::Expanded,
    pub branch: String,
    pub git_notice: String,
    pub scope: crate::review::Scope,
    pub touched: Option<crate::review::TouchedCache>,
    pub comments: Vec<crate::review::Comment>,
    pub split: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Zh,
}
impl Lang {
    pub fn t<'a>(self, en: &'a str, zh: &'a str, _legacy: &'a str) -> &'a str {
        match self {
            Self::En => en,
            Self::Zh => zh,
        }
    }
    pub(crate) const SUPPORTED: [(Self, &'static str); 2] =
        [(Self::En, "English"), (Self::Zh, "简体中文")];
    pub(crate) fn from_preference(code: &str) -> Self {
        if code.split(['-', '_', '.']).next().is_some_and(|c| c.eq_ignore_ascii_case("zh")) {
            Self::Zh
        } else {
            Self::En
        }
    }
    pub fn code(self) -> &'static str {
        self.t("en", "zh", "ru")
    }
}
enum Job {
    RuntimePaths(Paths),
    BranchStatus(PathBuf),
    Git(PathBuf, crate::branches::Action),
    Index(PathBuf),
    ProjectAlias(PathBuf, PathBuf),
    SidebarGroups(u64, Vec<PathBuf>),
    Read(usize, u64, PathBuf, PathBuf, std::sync::Arc<crate::adapters::widgets::Catalog>),
}
enum Reply {
    BranchStatus(PathBuf, Option<crate::branches::Status>),
    Git(
        PathBuf,
        anyhow::Result<(crate::branches::Outcome, crate::branches::Repository)>,
    ),
    Index(PathBuf, PathBuf, Result<Vec<(PathBuf, Summary)>>),
    SidebarGroups(u64, Vec<crate::sidebar::Group>, Vec<crate::sidebar::temporary::Saved>),
    Read(usize, u64, std::sync::Arc<crate::adapters::widgets::Catalog>, Result<Transcript>),
}

pub struct App {
    #[cfg(feature = "qa-input")]
    pub qa_input: Option<crate::qa_input::Driver>,
    pub paths: Paths,
    pub config: Map<String, Value>,
    pub lang: Lang,
    pub adapters: std::sync::Arc<crate::adapters::Catalog>,
    pub(crate) project_adapters: std::collections::HashMap<PathBuf, std::sync::Arc<crate::adapters::Catalog>>,
    pub(crate) adapter_panels: crate::adapter_panels::Panels,
    pub(crate) background_panel: crate::background_jobs::Panel,
    pub project: Option<PathBuf>,
    pub recent: Vec<PathBuf>,
    pub chats: Vec<Chat>,
    pub selected: Option<usize>,
    pub workspace: crate::split_ui::Workspace,
    pub sidebar_data: crate::sidebar::Sidebar,
    pub(crate) home_state: crate::home_state::HomeState,
    pub(crate) dock: crate::right_dock::RightDock,
    pub sidebar: bool,
    pub(crate) sidebar_width: f32,
    pub(crate) divider: Option<crate::shell_dividers::Drag>,
    pub worktrees: crate::worktrees::Panel,
    pub github: crate::github::Panel,
    pub branch_panel: crate::branch_ui::BranchPanel,
    pub settings: bool,
    pub preferences: crate::preferences::Preferences,
    pub browser: crate::browser::Browser,
    pub(crate) context_view: crate::context_view::Inspector,
    pub themes: crate::theme_ui::Studio,
    #[cfg(target_os = "linux")]
    pub(crate) system_appearance: Option<crate::linux_appearance::Appearance>,
    #[cfg(target_os = "linux")]
    pub(crate) software_frames: Option<crate::linux_software_frames::Buffers>,
    pub window_material: crate::window_material::Host,
    pub notifications: crate::notification_ui::Panel,
    pub md: egui_commonmark::CommonMarkCache,
    pub media: crate::media::Gallery,
    pub completions: crate::completions::Completions,
    pub label_edit: Option<(String, String)>,
    pub(crate) navigation: crate::navigation::Navigation,
    pub error: String,
    pub(crate) canvas: crate::canvas::Canvas,
    pub files: crate::file_view::Files,
    pub review: Review,
    pub terminals: Vec<Vec<Terminal>>,
    pub term_tab: usize,
    pub term_pane: usize,
    pub term_show: bool,
    pub(crate) terminal_font_used: bool,
    pub(crate) terminal_height: crate::terminal_ui::DrawerHeight,
    pub term_focus: bool,
    pub(crate) term_profiles: crate::terminal_ui::ProfileMenu,
    pub rename: Option<String>,
    pub jump: Option<String>,
    pub editor_focus: bool,
    last_selected: Option<usize>,
    pub ready: bool,
    pub(crate) window_bounds: Option<crate::window_bounds::WindowBounds>,
    pub snapshot_frame: u8,
    pub snapshot: Option<PathBuf>,
    jobs: Sender<Job>,
    replies: Receiver<Reply>,
}
impl App {
    pub fn create(
        ctx: &egui::Context,
        paths: Paths,
        project: Option<PathBuf>,
        session: Option<PathBuf>,
        snapshot: Option<PathBuf>,
    ) -> Result<Self> {
        let conf = storage::read_object(&paths.config())?;
        let mut paths = paths;
        let host_agent = paths.agent.clone();
        let mut runtime_warning = String::new();
        let runtime = crate::wsl::Runtime::configured(&conf);
        crate::git::configure(runtime.as_ref().ok().and_then(Option::as_ref));
        match runtime.and_then(|r| r.map(|r| r.agent()).transpose()) {
            Ok(Some(agent)) => paths.agent = agent,
            Ok(None) => (),
            Err(e) => runtime_warning = e.to_string(),
        }
        let recent = conf
            .get("recentProjects")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(PathBuf::from))
            .collect::<Vec<_>>();
        let native_layout = storage::read_object(&paths.desktop.join("native-pane-layout.json"))
            .unwrap_or_else(|error| {
                runtime_warning = error.to_string();
                Map::new()
            });
        let imported = if ["rightDock", "homePreferences", "terminalHeight", "sidebarWidth", "sidebarCollapsed"].iter().all(|key| native_layout.contains_key(*key)) {
            None
        } else {
            crate::right_dock::legacy::import(&paths.desktop).unwrap_or_else(|error| {
                eprintln!("Could not read Electron workspace layout: {error}");
                None
            })
        };
        let saved = if conf.get("autoOpenLastProject") == Some(&Value::Bool(false)) {
            None
        } else if let Some(active) = native_layout.get("activeProject") {
            active.as_str().map(PathBuf::from)
        } else if let Some(source) = &imported && !native_layout.contains_key("rightDock") {
            source.project.clone()
        } else if native_layout.contains_key("workspace") || native_layout.contains_key("rightDock") {
            // Older native profiles recorded their active project in the main-process settings.
            conf.get("currentProject").and_then(Value::as_str).map(PathBuf::from)
        } else {
            None
        }.filter(|p| p.is_dir() && !p.components().any(|c| c.as_os_str() == "sandbox-workspaces"));
        let default_lang = std::env::var("LANG").unwrap_or_default();
        let lang = Lang::from_preference(conf
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or(&default_lang)
        );
        let (jobs, req) = mpsc::channel();
        let (tx, replies) = mpsc::channel();
        let wake = ctx.clone();
        let mut worker_paths = paths.clone();
        thread::spawn(move || {
            crate::clipboard::prune(&worker_paths.desktop, std::time::SystemTime::now());
            let cache_file = worker_paths.desktop.join("native-session-index-v2.json");
            let mut index = SessionIndex::load(&cache_file);
            for job in req {
                let reply = match job {
                    Job::RuntimePaths(paths) => {
                        worker_paths = paths;
                        index = SessionIndex::default();
                        continue;
                    }
                    Job::BranchStatus(root) => {
                        let status = crate::branches::Status::read(&root).ok();
                        Reply::BranchStatus(root, status)
                    }
                    Job::Git(root, action) => {
                        let result = crate::branches::run(&root, action).and_then(|result| {
                            Ok((result, crate::branches::Repository::read(&root)?))
                        });
                        Reply::Git(root, result)
                    }
                    Job::SidebarGroups(generation, recent) => {
                        Reply::SidebarGroups(generation, crate::sidebar::discover(&recent),
                            crate::sidebar::temporary::list(&worker_paths.desktop.join("sandbox-workspaces"), &recent))
                    }
                    Job::ProjectAlias(root, alias) => {
                        if index.remember_alias(&root, &alias) {
                            let _ = index.save(&cache_file);
                        }
                        continue;
                    }
                    Job::Index(root) => {
                        let result = index.list_project(&worker_paths, &root).map(
                            |(list, dirty)| {
                                if dirty {
                                    let _ = index.save(&cache_file);
                                }
                                list
                            },
                        );
                        Reply::Index(worker_paths.agent.clone(), root, result)
                    }
                    Job::Read(id, epoch, file, root, widgets) => {
                        let result = Transcript::load_with_widgets(&file, &root, &widgets);
                        Reply::Read(id, epoch, widgets, result)
                    }
                };
                if tx.send(reply).is_err() {
                    break;
                }
                wake.request_repaint();
            }
        });
        crate::theme_fonts::initial(ctx);
        let canvas = crate::canvas::Canvas::new(&paths.desktop);
        let imported = imported.unwrap_or_default();
        let terminal_height = crate::terminal_ui::DrawerHeight::restore(
            native_layout.get("terminalHeight").and_then(Value::as_f64), imported.terminal_height,
        );
        let sidebar_width = native_layout.get("sidebarWidth").and_then(Value::as_f64)
            .or_else(|| conf.get("panelWidths").and_then(|widths| widths["sidebar"].as_f64()))
            // Native profiles created before renderer layout migration support 165–450 points.
            .map(|n| n.clamp(165., 450.))
            .or_else(|| imported.sidebar_width.map(|n| n.clamp(200., 360.)))
            .unwrap_or(260.) as f32;
        let sidebar = !native_layout.get("sidebarCollapsed").and_then(Value::as_bool)
            .or(imported.sidebar_collapsed).unwrap_or(false);
        let imported_dock = imported.dock;
        let imported_home = imported.home;
        let mut home_state: crate::home_state::HomeState = native_layout.get("homePreferences")
            .and_then(|value| serde_json::from_value(value.clone()).ok()).unwrap_or(imported_home);
        home_state.reload(&paths.settings());
        let navigation = crate::navigation::Navigation::load(&paths.desktop);
        let mut app = Self {
            #[cfg(feature = "qa-input")]
            qa_input: crate::qa_input::Driver::start(ctx),
            sidebar_data: crate::sidebar::Sidebar::config(&conf, &paths.desktop),
            sidebar_width,
            paths,
            config: conf,
            adapters: Default::default(),
            project_adapters: Default::default(),
            adapter_panels: Default::default(),
            background_panel: Default::default(),
            lang,
            project: None,
            recent,
            chats: vec![],
            selected: None,
            workspace: Default::default(),
            dock: imported_dock,
            home_state,
            sidebar,
            divider: None,
            worktrees: Default::default(),
            github: Default::default(),
            branch_panel: Default::default(),
            settings: false,
            preferences: Default::default(),
            browser: Default::default(),
            context_view: Default::default(),
            window_material: Default::default(),
            #[cfg(target_os = "linux")]
            system_appearance: None,
            #[cfg(target_os = "linux")]
            software_frames: None,
            themes: crate::theme_ui::Studio::new(
                std::env::args_os().any(|arg| arg == "--disable-custom-theme"),
            ),
            notifications: Default::default(),
            md: Default::default(),
            media: Default::default(),
            completions: Default::default(),
            label_edit: None,
            navigation,
            error: String::new(),
            canvas,
            files: Default::default(),
            review: Review {
                profile: Default::default(),
                live: Default::default(),
                project: None,
                rows: vec![],
                conflicts: vec![],
                expanded: Default::default(),
                branch: String::new(),
                git_notice: String::new(),
                scope: Default::default(),
                touched: None,
                comments: vec![],
                split: false,
            },
            terminals: vec![],
            term_tab: 0,
            term_pane: 0,
            term_show: false,
            terminal_font_used: false,
            terminal_height,
            term_focus: false,
            term_profiles: Default::default(),
            rename: None,
            jump: None,
            editor_focus: false,
            last_selected: None,
            ready: false,
            snapshot,
            window_bounds: None,
            snapshot_frame: 0,
            jobs,
            replies,
        };
        if !app.themes.disabled { app.themes.snippets.hydrate(ctx, &app.paths.desktop.join("snippets")); }
        app.preferences.runtime.host_agent=host_agent;
        if !runtime_warning.is_empty(){app.error=runtime_warning;}
        app.preferences.mobile.init(&app.paths.desktop,ctx);
        app.apply_style(ctx);
        let explicit = match (project, session.as_deref()) {
            (Some(root), _) => Some(root),
            (None, Some(file)) => Some(crate::sessions::session_workspace(file)?),
            (None, None) => None,
        };
        if let Some(root) = explicit.or(saved) {
            app.open_project(&root, false)?;
            if let Some(file) = &session {
                app.open_session(file.clone(), None)?;
            }
        } else {
            app.temp_chat()?;
            app.refresh_project_groups();
            app.reload_adapters();
        }
        if let Err(error) = app.restore_workspace(&native_layout, session.is_none()) {
            app.error = error.to_string();
        }
        Ok(app)
    }
    pub fn reload_adapters(&mut self) {
        self.invalidate_extension_inventory();
        let base = self
            .paths
            .agent
            .parent()
            .unwrap_or(&self.paths.agent)
            .join("desktop/adapters");
        let previous = self.project.as_ref().and_then(|root| self.project_adapters.get(root)).unwrap_or(&self.adapters);
        self.adapters = crate::adapters::Catalog::refresh(previous, &base, self.project.as_deref());
        for chat in &mut self.chats {
            if self.project.as_ref() == Some(&chat.root) && let Some(worker) = &mut chat.worker {
                worker.retry_adapter_sync();
            }
        }
        if let Some(root) = &self.project {
            self.project_adapters.insert(root.clone(), self.adapters.clone());
        }
        self.adapter_panels.reload(&self.adapters, &self.paths, self.project.as_deref());
        self.preferences.panels.reload(&self.adapters, &self.adapter_panels, &self.config);
        if let Some(root) = &self.project {
            self.sidebar_data.catalog(root, &self.adapters);
        }
    }
    pub fn apply_style(&mut self, ctx: &egui::Context) {
        let (mode, variants, css) = self.themes.appearance(&self.config);
        let (mode, variants, css) = (mode.to_owned(), variants.clone(), css.clone());
        let snippets = (!self.themes.disabled).then_some(&self.themes.snippets.active);
        crate::theme::install(ctx, &mode, &variants, &css, snippets, &mut self.themes.fonts);
    }
    pub fn setting(&mut self, key: &str, v: Value) -> Result<()> {
        self.config = storage::edit_object(&self.paths.config(), |obj| {
            obj.insert(key.to_owned(), v);
        })?;
        Ok(())
    }
    pub fn open_project(&mut self, p: &Path, persist: bool) -> Result<()> {
        self.activate_project(p, persist)?;
        if self
            .selected
            .is_none_or(|id| Some(&self.chats[id].root) != self.project.as_ref())
        {
            if let Some(id) = self
                .chats
                .iter()
                .rposition(|c| Some(&c.root) == self.project.as_ref())
            {
                self.select_chat(id);
            } else {
                self.new_chat()?;
                if let Some(i) = self.selected {
                    self.chats[i].home = Some(crate::conversation::Welcome::Project);
                }
            }
        }
        Ok(())
    }
    fn clear_project_views(&mut self) {
        self.github = Default::default();
        self.preferences.adapter = None;
        self.branch_panel = Default::default();
        self.terminals.clear();
        self.term_tab = 0;
        self.term_pane = 0;
        self.term_show = false;
        self.term_focus = false;
        self.review.expanded = Default::default();
        self.review.live = Default::default();
        self.review.project = None;
        self.review.set_changes(Vec::new());
        self.review.comments.clear();
        self.review.touched = None;
        self.files = Default::default();
    }

    pub(crate) fn leave_project(&mut self) -> Result<()> {
        if self.project.is_some() {
            self.save_workspace()?;
            self.setting("currentProject", Value::Null)?;
            self.project = None;
            self.clear_project_views();
            self.reload_adapters();
        }
        Ok(())
    }

    pub(crate) fn activate_project(&mut self, p: &Path, persist: bool) -> Result<()> {
        let root = fs::canonicalize(p).with_context(|| format!("Cannot open {}", p.display()))?;
        if !root.is_dir() {
            bail!("Choose a project directory");
        }
        let opened = std::path::absolute(p)?;
        let review_alias_changed = self.review.profile.opened_as != opened;
        self.review.profile.opened_as = opened.clone();
        if opened != root {
            let _ = self.jobs.send(Job::ProjectAlias(root.clone(), opened));
        }
        let changed = self.project.as_ref() != Some(&root);
        if changed {
            self.clear_project_views();
            let _ = self.jobs.send(Job::BranchStatus(root.clone()));
            self.dock.switch_workspace(self.project.as_deref(), &root);
        }
        self.project = Some(root.clone());
        if (changed || review_alias_changed) && let Err(error) = self.read_review_profile(&root) {
            self.review.comments.clear();
            self.error = error.to_string();
        }
        if changed {
            self.review.touched = None;
            self.reload_adapters();
        }
        let fixed = self
            .config
            .get("recentProjectsFixedOrder")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let recent = storage::recent_after_open(&self.recent, &root, fixed);
        if self.recent != recent || self.sidebar_data.generation == 0 {
            self.recent = recent;
            self.refresh_project_groups();
        }
        if changed {
            self.sidebar_data.activate(&root);
        }
        if persist {
            self.config = storage::edit_object(&self.paths.config(), |o| {
                if let Some(hidden) = o.get_mut("hiddenWorktrees").and_then(Value::as_array_mut) {
                    hidden.retain(|v| {
                        v.as_str().is_none_or(|p| {
                            crate::sidebar::path_key(Path::new(p))
                                != crate::sidebar::path_key(&root)
                        })
                    });
                }
                o.insert("currentProject".into(), json!(root));
                o.insert("recentProjects".into(), json!(self.recent));
            })?;
        }
        self.refresh_sessions();
        if changed {
            for d in self.dock.visible_panels().into_iter().flatten() {
                self.refresh_dock(d)?;
            }
        }
        Ok(())
    }
    pub(crate) fn apply_runtime(&mut self, runtime: crate::wsl::Runtime) -> Result<()> {
        // A removed or renamed distribution must still allow recovery to the host.
        if crate::wsl::Runtime::configured(&self.config)
            .is_ok_and(|previous| previous.unwrap_or_else(crate::wsl::Runtime::host) == runtime)
        {
            return self.setting("agentRuntime", json!(runtime));
        }
        anyhow::ensure!(
            !self.chats.iter().any(|c| c.busy || !c.queued.is_empty()),
            "Finish active turns before changing the runtime"
        );
        let agent = if runtime.mode == "wsl" {
            runtime.agent()?
        } else {
            self.preferences.runtime.host_agent.clone()
        };
        for chat in &mut self.chats {
            chat.stop_for_runtime_change()?;
        }
        self.setting("agentRuntime", json!(runtime))?;
        crate::git::configure(Some(&runtime));
        self.review.live = Default::default();
        self.review.project = None;
        self.paths.agent = agent;
        self.home_state.reload(&self.paths.settings());
        self.jobs.send(Job::RuntimePaths(self.paths.clone()))?;
        self.preferences.models = Default::default();
        self.preferences.mcp = Default::default();
        self.sidebar_data.reset_runtime_sessions();
        self.reload_adapters();
        self.refresh_sidebar();
        Ok(())
    }
    pub(crate) fn refresh_project_groups(&mut self) {
        let generation = self.sidebar_data.reset(&self.recent);
        self.sync_mobile_projects();
        let _ = self
            .jobs
            .send(Job::SidebarGroups(generation, self.recent.clone()));
    }
    pub(crate) fn refresh_sidebar(&mut self) {
        self.worktrees.refresh();
        self.refresh_project_groups();
        for root in self.sidebar_data.loaded_paths() {
            self.request_index(root);
        }
        self.refresh_sessions();
    }
    pub(crate) fn request_index(&mut self, root: PathBuf) {
        if self.sidebar_data.requested.insert(root.clone()) {
            let _ = self.jobs.send(Job::Index(root));
        }
    }
    pub(crate) fn session_index_changed(&self, root: &Path) {
        let _ = self.jobs.send(Job::Index(root.into()));
    }
    pub fn refresh_sessions(&mut self) {
        if let Some(p) = self.project.clone() {
            self.request_index(p);
        }
    }
    pub fn new_chat(&mut self) -> Result<()> {
        let root = self
            .project
            .as_ref()
            .context("Open a project first")?
            .clone();
        self.chats.push(Chat::project_draft(root));
        self.select_chat(self.chats.len() - 1);
        self.editor_focus = true;
        Ok(())
    }
    pub fn temp_chat(&mut self) -> Result<()> {
        self.leave_project()?;
        if let Some(index) = self.chats.iter().position(|chat| {
            chat.home == Some(crate::conversation::Welcome::Temporary) && chat.file.is_none() && chat.worker.is_none()
        }) {
            self.select_chat(index);
            return Ok(());
        }
        let root = self
            .paths
            .desktop
            .join("sandbox-workspaces")
            .join(format!("chat-{}", chrono::Utc::now().timestamp_micros()));
        let mut chat = Chat::new(root, None, "New chat".into());
        chat.home = Some(crate::conversation::Welcome::Temporary);
        self.chats.push(chat);
        self.select_chat(self.chats.len() - 1);
        Ok(())
    }
    pub fn open_session(&mut self, file: PathBuf, title: Option<String>) -> Result<()> {
        let root = self
            .project
            .as_ref()
            .context("Open a project first")?
            .clone();
        if let Some(id) = self
            .chats
            .iter()
            .position(|c| c.file.as_ref() == Some(&file) && c.root == root)
        {
            self.select_chat(id);
            if self.chats[id].worker.is_none() {
                self.read(id);
            }
        } else {
            let label = title.unwrap_or_else(|| file_label(&file));
            let id = if let Some(id) = self.selected.filter(|&id| {
                let c = &self.chats[id];
                c.root == root
                    && c.file.is_none()
                    && c.worker.is_none()
                    && c.draft.is_empty()
                    && c.attachments.is_empty()
                    && c.browser_shares.is_empty()
            }) {
                self.review.touched = None;
                self.chats[id] = Chat::new(root, Some(file), label);
                id
            } else {
                self.chats.push(Chat::new(root, Some(file), label));
                self.chats.len() - 1
            };
            self.select_chat(id);
            self.read(id);
        }
        Ok(())
    }
    pub(crate) fn read(&self, id: usize) {
        let chat = &self.chats[id];
        if let Some(file) = &chat.file {
            if file.is_file() {
                let _ = self.jobs.send(Job::Read(
                    id,
                    chat.generation,
                    file.clone(),
                    chat.root.clone(),
                    chat.todos.catalog.clone(),
                ));
            }
        }
    }
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.poll_extension_install();
        if let Err(error) = self.home_state.poll_models(&mut self.chats) { self.error = error.to_string(); }
        self.poll_github_handoff();
        let skills_saved = self.poll_skill_settings(ctx);
        let pi_settings_saved = self.preferences.pi_tools.poll(self.lang);
        if pi_settings_saved { self.preferences.mobile.settings_changed("cacheWarming"); }
        let models_saved = self.preferences.models.poll(self.lang);
        if models_saved { self.home_state.reload(&self.paths.settings()); }
        let routing_saved = self.preferences.routing.poll(self.lang);
        let mut display_changed = false;
        let mut fork_origins = Vec::new();
        let mut review_changed = false;
        for i in 0..self.chats.len() {
            let c = &mut self.chats[i];
            if c.accept_browser_shares(self.lang) && self.selected == Some(i) {
                self.browser.expanded = false;
                self.editor_focus = true;
            }
            let catalog = self.project_adapters.get(&c.root).unwrap_or(&self.adapters);
            let specs = &catalog.background_jobs;
            if !std::sync::Arc::ptr_eq(&c.background_jobs.specs, specs) {
                c.background_jobs.specs = specs.clone();
                c.background_jobs.restore(&c.history, c.worker.is_some(), true);
            }
            let ready = match &mut c.worker {
                Some(worker) => worker.sync_adapters(&catalog.worker_bindings, c.busy).unwrap_or_else(|e| {
                    c.notice = e.to_string();
                    false
                }),
                None => true,
            };
            if (!c.todos.initialized() || (ready && !c.busy)) && c.todos.set_catalog(&catalog.composer_widgets) {
                c.history.widget_records.clear();
                c.load_file |= c.file.is_some();
                c.widget.retain(|key, text| {
                    if !c.todos.claims(key) { return true; }
                    c.todos.observe(&json!({"type":"extension_ui_request","method":"setWidget",
                                          "widgetKey":key,"widgetLines":text.lines().collect::<Vec<_>>()}));
                    false
                });
            }
            let canvas = c.pump(self.sidebar_data.tool_names(&c.root), |chat, event| {
                self.preferences.mobile.capture(chat, event);
            });
            c.background_jobs.tick(c.worker.as_mut(), ctx);
            let accepted_review = c.finish_review_send();
            if self.selected == Some(i) && c.worker.is_some() && !c.draft_choice.is_pending()
                && self.home_state.remember(&c.provider, &c.model) {
                display_changed = true;
            }
            if routing_saved && let Some(worker) = &mut c.worker
                && let Err(error) = worker.send(json!({"type":"desktop_reload_routers"})) {
                c.notice = error.to_string();
            }
            if (models_saved || skills_saved || pi_settings_saved) && c.worker.is_some() {
                c.reload_models_when_idle = true;
            }
            if c.reload_models_when_idle && !c.busy {
                c.reload_models_when_idle = false;
                if let Some(worker) = &mut c.worker
                    && let Err(error) = worker.send(json!({"type":"desktop_reload"}))
                {
                    c.notice = error.to_string();
                }
            }
            if std::mem::take(&mut c.review_changed) && Some(&c.root) == self.project.as_ref() {
                review_changed = true;
            }
            self.sidebar_data.sync_live(c);
            if let Some(origin) = c.fork_origin.take() {
                fork_origins.push(*origin);
            }
            if std::mem::take(&mut c.refresh) {
                let _ = self.jobs.send(Job::Index(c.root.clone()));
            }
            if !c.busy && c.load_file && c.file.as_ref().is_some_and(|f| f.is_file()) {
                c.load_file = false;
                self.read(i);
            }
            if let Some(submission) = accepted_review {
                self.finish_review_submission(submission);
            }
            self.adopt_draft_capabilities(i);
            for request in canvas {
                self.dispatch_canvas(i, request, ctx);
            }
        }
        if display_changed { self.layout_dirty(); }
        self.chats.extend(fork_origins);
        if review_changed {
            self.worktrees.refresh();
        }
        self.update_live_review(review_changed, ctx);
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::BranchStatus(root, status) => {
                    if self.project.as_ref() == Some(&root) {
                        self.branch_panel.status = status;
                    }
                }
                Reply::Git(root, result) => {
                    if result.is_ok() {
                        self.worktrees.refresh();
                        self.refresh_project_groups();
                    }
                    self.branch_response(&root, result);
                }
                Reply::SidebarGroups(generation, groups, sandboxes) => {
                    if generation == self.sidebar_data.generation {
                        self.sidebar_data.indexed_sandboxes(sandboxes);
                        self.sidebar_data.groups = crate::sidebar::visible_groups(
                            groups,
                            self.config.get("hiddenWorktrees"),
                        );
                        self.sync_mobile_projects();
                    }
                }
                Reply::Index(agent, _, _) if agent != self.paths.agent => (),
                Reply::Index(_, root, Ok(list)) => {
                    self.preferences.mobile.catalog_changed(&root, &list);
                    match self.sidebar_data.indexed(
                        root,
                        list,
                        &mut self.chats,
                        &self.paths.config(),
                    ) {
                        Ok(Some(config)) => self.config = config,
                        Ok(None) => {}
                        Err(e) => self.error = e.to_string(),
                    }
                }
                Reply::Index(_, root, Err(e)) => {
                    self.sidebar_data.index_failed(root, e.to_string())
                }
                Reply::Read(id, epoch, rules, res) => {
                    if let Some(c) = self.chats.get_mut(id) {
                        if c.generation == epoch && !c.busy {
                            if !std::sync::Arc::ptr_eq(&c.todos.catalog, &rules) && !c.todos.catalog.same_history_rules(&rules) {
                                c.load_file = true;
                                continue;
                            }
                            match res {
                                Ok(v) => {
                                    c.history = v;
                                    c.revision += 1;
                                    if let Some(leaf) = &c.leaf {
                                        match leaf {
                                            Some(id) => c.history.select_leaf(Some(id)),
                                            None => c.history.clear_active(),
                                        }
                                    }
                                    c.tail.clear();
                                    c.background_jobs.restore(&c.history, c.worker.is_some(), true);
                                    c.todos.restore(&c.history, true);
                                }
                                Err(e) => c.error = e.to_string(),
                            }
                        }
                    }
                }
            }
        }
        self.mobile_commands(ctx);
        self.sync_job_terminals(ctx);
        self.preferences.mobile.supply_live(&self.chats);
        self.notification_tick(ctx);
        self.reclaim_workers(ctx);
        self.persist_pending_layout(ctx);
        self.media.poll(ctx);
        if !self.ready {
            self.ready = true;
            ctx.request_repaint();
        }
    }
    fn evict_idle_to_fit(&mut self, limit: usize) -> bool {
        let mut occupied = self.chats.iter().filter(|c| c.worker.is_some()).count();
        while occupied > limit {
            let oldest = self.chats.iter().enumerate()
                .filter(|(id, chat)| Some(*id) != self.selected && chat.can_evict())
                .min_by_key(|(_, chat)| chat.last_foreground)
                .map(|(id, _)| id);
            let Some(victim) = oldest else { return false };
            self.chats[victim].evict();
            occupied -= 1;
        }
        true
    }
    pub(crate) fn make_room(&mut self, id: usize) -> Result<()> {
        if self.chats[id].worker.is_some() {
            return Ok(());
        }
        let limit = crate::preferences::workers::Limits::read(&self.config).capacity();
        if !self.evict_idle_to_fit(limit - 1) {
            bail!("All {limit} session workers are in use");
        }
        Ok(())
    }
    fn reclaim_workers(&mut self, ctx: &egui::Context) {
        use std::time::Instant;
        let limits = crate::preferences::workers::Limits::read(&self.config);
        let now = Instant::now();
        if self.selected != self.last_selected {
            if let Some(id) = self.selected {
                self.chats[id].last_foreground = now;
            }
            self.last_selected = self.selected;
        }
        self.evict_idle_to_fit(limits.capacity());
        let Some(limit) = limits.idle_delay() else {
            return;
        };
        for (id, c) in self.chats.iter_mut().enumerate() {
            if Some(id) == self.selected || !c.can_evict() {
                continue;
            }
            let wait = limit.saturating_sub(now.saturating_duration_since(c.last_idle));
            if wait.is_zero() {
                c.evict();
            } else {
                ctx.request_repaint_after(wait);
            }
        }
    }
    pub fn send(&mut self, ctx: &egui::Context, follow_up: bool) -> Result<()> {
        let i = self.selected.context("Open a project first")?;
        anyhow::ensure!(
            self.chats[i].preview_parent.is_none(),
            "Subagent session previews are read-only"
        );
        if self.chats[i].home == Some(crate::conversation::Welcome::Temporary)
            && (!self.chats[i].draft.trim().is_empty() || !self.chats[i].attachments.is_empty())
            && self.project.as_ref() != Some(&self.chats[i].root)
        {
            let root = self.chats[i].root.clone();
            fs::create_dir_all(&root)?;
            crate::sidebar::temporary::materialize(&root, &self.chats[i].draft)?;
            self.activate_project(&root, true)?;
        }
        if self.chats[i].draft.trim_start().starts_with('/') {
            let command = self.chats[i].draft.trim().to_owned();
            let handled = if self.chats[i].attachments.is_empty() {
                self.builtin(i, &command, ctx)?
            } else {
                self.adapter_slash(i, &command, ctx)?
            };
            if handled {
                self.chats[i].draft.clear();
                self.chats[i].attachments.clear();
                self.chats[i].inline.reset();
                self.chats[i].error.clear();
                self.completions.dismiss();
                return Ok(());
            }
        }
        if self.chats[i].draft.trim().is_empty() && self.chats[i].attachments.is_empty() {
            return Ok(());
        }
        let capabilities = self.prepare_prompt(i)?;
        self.chats[i].prompt(&self.paths, ctx, follow_up, capabilities)?;
        self.chats[i].timeline.reset_page();
        Ok(())
    }
    pub(crate) fn prepare_prompt(&mut self, i: usize) -> Result<crate::capabilities::Active> {
        self.make_room(i)?;
        if self.chats[i].worker.is_none() && self.chats[i].file.is_none() && self.chats[i].model.is_empty()
            && let Some((provider, id)) = self.home_state.remembered_for_new_turn() {
            self.chats[i].provider = provider.to_owned();
            self.chats[i].model = id.to_owned();
            self.chats[i].draft_choice.model = Some((provider.into(), id.into()));
        }
        Ok(self.active_capabilities(i))
    }
    pub fn command(&mut self, v: Value, ctx: &egui::Context) -> Result<()> {
        let i = self.selected.context("Open a project first")?;
        let chat = &mut self.chats[i];
        if (chat.worker.is_none() && chat.file.is_none()) || chat.draft_choice.is_pending() {
            match v["type"].as_str() {
                Some("desktop_models") if v["scope"] == "available" => {
                    return self.home_state.request_models(i, &self.paths, ctx);
                }
                Some("set_model") => {
                    let provider = v["provider"].as_str().context("Missing model provider")?;
                    let id = v["modelId"].as_str().context("Missing model id")?;
                    chat.provider = provider.into();
                    chat.model = id.into();
                    chat.draft_choice.model = Some((provider.into(), id.into()));
                    if let Some(level) = self.home_state.bound_thinking(provider,id) {
                        chat.thinking = level.into();
                        chat.draft_choice.thinking = Some(level.into());
                    }
                    if self.home_state.remember(provider, id) { self.layout_dirty(); }
                    return Ok(());
                }
                Some("set_thinking_level") => {
                    chat.thinking = v["level"].as_str().context("Missing thinking level")?.into();
                    chat.draft_choice.thinking = Some(chat.thinking.clone());
                    return Ok(());
                }
                _ => (),
            }
        }
        self.make_room(i)?;
        self.chats[i].command(v, &self.paths, ctx)
    }
    pub fn git_action(&mut self, action: crate::branches::Action) {
        if let Some(root) = &self.project {
            self.branch_panel.loading = true;
            if self.jobs.send(Job::Git(root.clone(), action)).is_err() {
                self.branch_panel.loading = false;
                self.error = "Workspace worker has stopped".into();
            }
        }
    }
    pub fn open_dock(&mut self, d: Dock) -> Result<()> {
        if self.dock.open(d.clone()) {
            self.refresh_dock(d)?;
        } else {
            self.prepare_visible_docks()?;
        }
        self.layout_dirty();
        Ok(())
    }
    pub(crate) fn prepare_visible_docks(&mut self) -> Result<()> {
        for d in self.dock.visible_panels().into_iter().flatten() {
            let needs_load = match d {
                Dock::Files => self.project.as_ref().is_some_and(|p| !self.files.is_for(p)),
                Dock::Review => self.review.project.as_ref() != self.project.as_ref(),
                _ => false,
            };
            if needs_load { self.refresh_dock(d)?; }
        }
        Ok(())
    }
    pub(crate) fn refresh_dock(&mut self, d: Dock) -> Result<()> {
        self.error.clear();
        let Some(p) = &self.project else {
            return Ok(());
        };
        if self.adapter_panels.has(d.id()) {
            self.adapter_panels.refresh(d.id());
            return Ok(());
        }
        match d {
            Dock::Worktrees => self.worktrees.refresh(),
            Dock::Review => {
                self.review.live = Default::default();
                self.review.project = Some(p.clone());
                self.review.git_notice.clear();
                self.review.branch.clear();
                match crate::git::changes(p) {
                    Ok(rows) => {
                        self.review.set_changes(rows);
                        self.review.branch = crate::git::output(p, &["branch", "--show-current"])
                            .unwrap_or_default()
                            .trim()
                            .into();
                    }
                    Err(error) => {
                        self.review.set_changes(Vec::new());
                        self.review.git_notice = error.to_string();
                    }
                }
            }
            Dock::Files => {
                self.files.refresh(p)?;
            }
            _ => {}
        }
        Ok(())
    }
    pub fn edit_comments(
        &mut self,
        edit: impl FnOnce(&mut Vec<crate::review::Comment>),
    ) -> Result<()> {
        let root = self.project.as_deref().context("Open a project first")?;
        self.review.comments = crate::review::actions::edit_comments(&self.paths.desktop, root, edit)?;
        Ok(())
    }
    pub fn terminal(&mut self, ctx: &egui::Context, split: bool) -> Result<()> {
        let root = crate::terminal::working_directory(self.project.as_deref())?;
        self.terminal_at(ctx, split, &root)
    }
    pub(crate) fn terminal_at(
        &mut self,
        ctx: &egui::Context,
        split: bool,
        root: &Path,
    ) -> Result<()> {
        let profile = crate::terminal::profiles::default_profile(&self.paths.agent)?;
        self.terminal_profile(ctx, split, root, profile)
    }
    pub(crate) fn terminal_profile(
        &mut self,
        ctx: &egui::Context,
        split: bool,
        root: &Path,
        profile: crate::terminal::profiles::ShellProfile,
    ) -> Result<()> {
        if split
            && self
                .terminals
                .get(self.term_tab)
                .is_some_and(|p| p.len() >= 4)
        {
            bail!("Up to four terminal panes per tab");
        }
        let t = Terminal::launch(root, &self.preferences.runtime.host_agent, profile, ctx)?;
        if split && !self.terminals.is_empty() {
            let tab = &mut self.terminals[self.term_tab];
            self.term_pane = (self.term_pane + 1).min(tab.len());
            tab.insert(self.term_pane, t);
            let share = 1.0 / tab.len() as f32;
            for (i, pane) in tab.iter_mut().enumerate() {
                pane.weight = share;
                pane.active_in_tab = i == self.term_pane;
            }
        } else {
            self.terminals.push(vec![t]);
            self.term_tab = self.terminals.len() - 1;
            self.term_pane = 0;
        }
        self.term_show = true;
        self.focus_terminal(ctx);
        Ok(())
    }
    pub(crate) fn focus_terminal(&mut self, ctx: &egui::Context) {
        self.editor_focus = false;
        self.term_focus = true;
        ctx.memory_mut(|mem| {
            if let Some(id) = mem.focused() {
                mem.surrender_focus(id)
            }
        });
    }
    pub fn toggle_terminal(&mut self, ctx: &egui::Context) -> Result<()> {
        if self.terminals.is_empty() {
            return self.terminal(ctx, false);
        }
        self.term_show = !self.term_show;
        if self.term_show {
            self.focus_terminal(ctx);
        } else {
            self.term_focus = false;
            self.editor_focus = true;
        }
        Ok(())
    }
    pub(crate) fn close_terminal_pane(&mut self, ctx: &egui::Context, index: usize) {
        let Some(tab) = self.terminals.get_mut(self.term_tab) else { return };
        if index >= tab.len() { return; }
        if tab.len() == 1 {
            self.close_terminal_tab(ctx, self.term_tab);
            return;
        }
        tab.remove(index);
        self.term_pane = if index < self.term_pane { self.term_pane - 1 } else { self.term_pane.min(tab.len() - 1) };
        let remaining: f32 = tab.iter().map(|pane| pane.weight).sum();
        for (i, pane) in tab.iter_mut().enumerate() {
            pane.weight /= remaining;
            pane.active_in_tab = i == self.term_pane;
        }
        if self.term_focus { self.focus_terminal(ctx); }
    }
    pub(crate) fn close_terminal_tab(&mut self, ctx: &egui::Context, index: usize) {
        if index >= self.terminals.len() { return; }
        self.terminals.remove(index);
        if self.terminals.is_empty() {
            self.term_tab = 0;
            self.term_pane = 0;
            self.term_show = false;
            self.editor_focus |= self.term_focus;
            self.term_focus = false;
            return;
        }
        if index == self.term_tab {
            self.term_tab = self.terminals.len() - 1;
            self.term_pane = self.terminals[self.term_tab].iter().position(|pane| pane.active_in_tab).unwrap_or(0);
        } else if index < self.term_tab {
            self.term_tab -= 1;
        }
        if self.term_focus { self.focus_terminal(ctx); }
    }
}

#[cfg(test)]
mod supported_language_tests {
    use super::Lang;
    #[test]
    fn desktop_preferences_only_offer_english_and_chinese() {
        assert_eq!(Lang::SUPPORTED.map(|(l,_)| l.code()), ["en", "zh"]);
        for old in ["ru","ru_RU.UTF-8","fr-FR",""] { assert_eq!(Lang::from_preference(old).code(),"en"); }
        for code in ["zh","zh-CN","ZH_CN.UTF-8"] { assert_eq!(Lang::from_preference(code).code(),"zh"); }
    }
}
