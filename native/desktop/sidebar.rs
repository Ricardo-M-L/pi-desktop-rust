//! Session navigation. Disk and git discovery run on the index worker. Filtering the
//! session tree is cached per query, selection and expansion, independent of frame rate.
mod groups;
pub(crate) mod live;
mod menu;
mod pins;
mod project_menu;
mod tree;
pub(crate) mod temporary;
use crate::{
    app::{App, Lang},
    conversation::{Chat, file_label},
    sessions::Summary,
    split_ui::Drag,
    ui::{attempt, chrome_color},
};
use eframe::egui::{self, Align, Layout, RichText, Ui};
pub(crate) use groups::{Group, discover, visible_groups};
use pins::Pin;
use serde_json::{Map, Value};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use tree::Tree;

pub(crate) fn path_key(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s.as_bytes().get(1) == Some(&b':') || s.starts_with(r"\\") || s.starts_with("//") {
        let s = s.replace('\\', "/").to_lowercase();
        let key = if let Some(rest) = s.strip_prefix("//?/unc/") {
            format!("//{rest}")
        } else {
            s.strip_prefix("//?/").unwrap_or(&s).to_owned()
        };
        PathBuf::from(key.trim_end_matches('/'))
    } else {
        path.to_owned()
    }
}

#[derive(Default)]
pub struct Sidebar {
    menu: menu::State,
    temporary: temporary::Section,
    sandbox_base: PathBuf,
    sandbox_alias: PathBuf,
    project_menu: project_menu::State,
    pub(crate) groups: Vec<Group>,
    pub(crate) generation: u64,
    projects: HashMap<PathBuf, Tree>,
    expanded: HashSet<PathBuf>,
    tree_tools: HashMap<PathBuf, HashSet<String>>,
    live: HashMap<PathBuf, HashMap<PathBuf, Vec<live::Child>>>,
    group_open: HashMap<PathBuf, bool>,
    pub(crate) requested: HashSet<PathBuf>,
    errors: HashMap<PathBuf, String>,
    pins: Vec<Pin>,
    pins_closed: bool,
    pub search: String,
    query: String,
    last_input: String,
    all_projects: bool,
}

impl Sidebar {
    pub fn dialog_open(&self) -> bool {
        self.menu.modal.is_some() || self.project_menu.prompt.is_some()
    }
    pub fn config(conf: &Map<String, Value>, desktop: &Path) -> Self {
        Self {
            sandbox_base: desktop.join("sandbox-workspaces"),
            sandbox_alias: desktop.canonicalize().unwrap_or_else(|_| desktop.to_owned()).join("sandbox-workspaces"),
            pins: pins::read(conf),
            ..Default::default()
        }
    }
    pub(crate) fn indexed_sandboxes(&mut self, saved: Vec<temporary::Saved>) {
        self.temporary.roots = saved;
    }
    fn is_sandbox(&self, root: &Path) -> bool {
        root.parent().is_some_and(|parent| parent == self.sandbox_base || parent == self.sandbox_alias)
    }
    pub fn reset(&mut self, recent: &[PathBuf]) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        if self.groups.is_empty() {
            self.groups = recent.iter().map(|p| Group::ungrouped(p)).collect();
        }
        self.generation
    }
    pub(crate) fn reset_runtime_sessions(&mut self) {
        self.projects.clear();
        self.requested.clear();
        self.errors.clear();
        self.live.clear();
    }
    pub fn loaded_paths(&self) -> Vec<PathBuf> {
        self.projects.keys().cloned().collect()
    }
    pub fn activate(&mut self, root: &Path) {
        self.expanded.insert(root.to_owned());
        for group in &self.groups {
            if group.projects.iter().any(|t| t.path == root)
                && let Some(repo) = &group.repository
            {
                self.group_open.insert(repo.clone(), true);
            }
        }
    }
    pub fn tool_names(&self, root: &Path) -> Option<&HashSet<String>> {
        self.tree_tools.get(root)
    }
    pub fn catalog(&mut self, root: &Path, catalog: &crate::adapters::Catalog) {
        let names = catalog
            .items
            .iter()
            .filter(|a| a.data["toolCard"]["template"] == "tree")
            .flat_map(|a| {
                a.data["match"]["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
            })
            .filter(|name| {
                catalog
                    .tool(name)
                    .is_some_and(|a| a.data["toolCard"]["template"] == "tree")
            })
            .map(str::to_owned)
            .collect();
        self.tree_tools.insert(root.into(), names);
    }
    pub fn sync_live(&mut self, c: &mut Chat) {
        if !c.subagents.changed {
            return;
        }
        let Some(file) = &c.file else { return };
        c.subagents.changed = false;
        let children = c.subagents.children();
        if !children.is_empty()
            && !self
                .projects
                .get(&c.root)
                .is_some_and(|t| t.lookup(file).is_some())
        {
            c.refresh = true;
        }
        let groups = self.live.entry(c.root.clone()).or_default();
        if children.is_empty() {
            groups.remove(file);
        } else {
            groups.insert(file.clone(), children);
        }
        if groups.is_empty() {
            self.live.remove(&c.root);
        }
        if let Some(tree) = self.projects.get_mut(&c.root) {
            tree.sync_live(self.live.get(&c.root));
        }
    }
    pub fn indexed(
        &mut self,
        root: PathBuf,
        items: Vec<(PathBuf, Summary)>,
        chats: &mut [Chat],
        config_file: &Path,
    ) -> anyhow::Result<Option<Map<String, Value>>> {
        self.requested.remove(&root);
        self.errors.remove(&root);
        let mut tree = Tree::new(items);
        if let Some(groups) = self.live.get(&root) {
            tree.sync_live(Some(groups));
        }
        if let Some(old) = self.projects.remove(&root) {
            tree.inherit(old);
        }
        for c in chats.iter_mut().filter(|c| c.root == root) {
            if let Some(s) = c.file.as_deref().and_then(|p| tree.lookup(p)) {
                c.title = s.title().into();
            }
        }
        let mut updated = Vec::new();
        for pin in &mut self.pins {
            if let Some(s) = tree.lookup(&pin.session_file)
                && (pin.title != s.title() || pin.workspace_path != root || pin.session_id != s.id)
            {
                pin.title = s.title().into();
                pin.workspace_path = root.clone();
                pin.session_id = s.id.clone();
                updated.push(pin.clone());
            }
        }
        self.projects.insert(root, tree);
        if updated.is_empty() {
            Ok(None)
        } else {
            pins::sync(config_file, &updated).map(Some)
        }
    }
    pub fn index_failed(&mut self, root: PathBuf, error: String) {
        self.requested.remove(&root);
        self.errors.insert(root, error);
    }
}

enum Action {
    Menu(menu::Command),
    Folder,
    Project(PathBuf),
    New,
    Draft(usize),
    Temporary,
    RememberTemporary(bool),
    Open(PathBuf, PathBuf, String),
    Preview(PathBuf, PathBuf, String, PathBuf),
    Pin(Pin),
    Refresh,
    Index(PathBuf),
}

impl App {
    pub(crate) fn sidebar_ui(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        let pane = egui::SidePanel::left("projects")
            .default_width(self.sidebar_width)
            .width_range(self.sidebar_width.min(200.)..=self.sidebar_width.max(360.))
            .resizable(true)
            .frame(egui::Frame::new().fill(chrome_color(ctx)).inner_margin(10));
        let mut actions = Vec::new();
        let panel = pane.show(ctx, |ui| {
            if ui
                .button(l.t("Open folder", "打开文件夹", "Открыть папку"))
                .clicked()
            {
                actions.push(Action::Folder);
            }
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let all = &mut self.sidebar_data.all_projects;
                    let scope = if *all {
                        l.t("All", "全部", "Все")
                    } else {
                        l.t("Project", "项目", "Проект")
                    };
                    if ui
                        .button(scope)
                        .on_hover_text(l.t(
                            "Toggle search in all projects",
                            "切换搜索全部项目",
                            "Искать во всех проектах",
                        ))
                        .clicked()
                    {
                        *all = !*all;
                    }
                    let label = l.t("Search sessions", "搜索会话", "Поиск сеансов");
                    let search = ui.add(
                        egui::TextEdit::singleline(&mut self.sidebar_data.search)
                            .hint_text(label)
                            .desired_width(f32::INFINITY),
                    );
                    ui.ctx().accesskit_node_builder(search.id, |node| node.set_label(label));
                },
            );
            let state = &mut self.sidebar_data;
            if state.last_input != state.search {
                state.last_input.clone_from(&state.search);
                state.query = state.search.trim().to_lowercase();
            }
            let searching = !state.query.is_empty();
            ui.horizontal(|ui| {
                ui.weak(l.t("Projects", "项目", "Проекты"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button("↻")
                        .on_hover_text(l.t("Refresh projects", "刷新项目", "Обновить проекты"))
                        .clicked()
                    {
                        actions.push(Action::Refresh);
                    }
                    if ui
                        .small_button("+")
                        .on_hover_text(l.t("New session", "新会话", "Новый сеанс"))
                        .clicked()
                    {
                        actions.push(Action::New);
                    }
                });
            });
            let selected = self.selected.and_then(|i| self.chats[i].file.as_deref());
            let mut any = false;
            egui::ScrollArea::vertical()
                .id_salt("sidebar-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if !searching && !state.pins.is_empty() {
                        if ui
                            .selectable_label(
                                !state.pins_closed,
                                l.t("Pinned", "已置顶", "Закрепленные"),
                            )
                            .clicked()
                        {
                            state.pins_closed = !state.pins_closed;
                        }
                        if !state.pins_closed {
                            for pin in &state.pins {
                                ui.push_id(("pin", &pin.session_file), |ui| {
                                    let resp = ui
                                        .add(
                                            egui::Button::selectable(
                                                selected == Some(pin.session_file.as_path()),
                                                &pin.title,
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(pin.workspace_path.display().to_string());
                                    if resp.clicked() {
                                        actions.push(Action::Open(
                                            pin.workspace_path.clone(),
                                            pin.session_file.clone(),
                                            pin.title.clone(),
                                        ));
                                    }
                                    if resp.secondary_clicked() {
                                        state.menu.reset_points();
                                    }
                                    resp.context_menu(|ui| {
                                        let tree = state.projects.get(&pin.workspace_path);
                                        let readonly = tree.is_some_and(|t| {
                                            t.preview_parent(&pin.session_file).is_some()
                                        }) || self.chats.iter().any(|c| {
                                            c.file.as_ref() == Some(&pin.session_file)
                                                && c.preview_parent.is_some()
                                        });
                                        menu::session(
                                            ui,
                                            pin,
                                            true,
                                            readonly,
                                            tree,
                                            &mut state.menu,
                                            &self.chats,
                                            l,
                                            &mut actions,
                                        );
                                    });
                                });
                            }
                        }
                    }
                    for group in &state.groups {
                        let mut projects = Vec::new();
                        for t in &group.projects {
                            let root = &t.path;
                            if state.is_sandbox(root) { continue; }
                            let current = self.project.as_ref() == Some(root);
                            if searching && !state.all_projects && !current {
                                continue;
                            }
                            let open = searching || state.expanded.contains(root);
                            if open
                                && !state.projects.contains_key(root)
                                && !state.errors.contains_key(root)
                                && !state.requested.contains(root)
                            {
                                actions.push(Action::Index(root.clone()));
                            }
                            let draft_match = searching
                                && self.chats.iter().any(|c| {
                                    c.root == *root
                                        && c.file.is_none()
                                        && c.title.to_lowercase().contains(&state.query)
                                });
                            if let Some(tree) = state.projects.get_mut(root) {
                                if open {
                                    tree.update(
                                        &state.query,
                                        if current { selected } else { None },
                                    );
                                }
                                if searching && tree.visible.is_empty() && !draft_match {
                                    continue;
                                }
                            }
                            projects.push((t, current, open));
                        }
                        if projects.is_empty() {
                            continue;
                        }
                        any = true;
                        if let Some(repo) = &group.repository {
                            let closed = !searching
                                && !state.group_open.get(repo).copied().unwrap_or_else(|| {
                                    group
                                        .projects
                                        .iter()
                                        .any(|t| self.project.as_ref() == Some(&t.path))
                                });
                            let name = project_name(&self.config, repo, Some("repo:"), None, true);
                            let response = ui.horizontal(|ui| {
                                let response = ui.selectable_label(!closed, RichText::new(name.as_ref()).strong())
                                    .on_hover_text(repo.display().to_string());
                                let create = ui.small_button("+").on_hover_text(l.t("New worktree", "新建工作树", "Новое рабочее дерево"));
                                #[cfg(feature="qa-input")]
                                crate::qa_input::target_widget(ui, &create, &format!("New worktree {}", repo.display()));
                                if create.clicked() { state.project_menu.create_at = Some(repo.clone()); }
                                response
                            }).inner;
                            response.context_menu(|ui| {
                                project_menu::show(
                                    ui,
                                    repo,
                                    name.as_ref(),
                                    group,
                                    true,
                                    &mut state.project_menu,
                                    l,
                                )
                            });
                            if response.clicked() {
                                state.group_open.insert(repo.clone(), closed);
                            }
                            if closed {
                                continue;
                            }
                        }
                        for (t, current, open) in projects {
                            let root = &t.path;
                            ui.push_id(root, |ui| {
                                let name = project_name(
                                    &self.config,
                                    root,
                                    None,
                                    if group.repository.is_some() && t.main {
                                        Some(l.t("Main worktree", "主工作树", "Основное дерево"))
                                    } else {
                                        None
                                    },
                                    group.repository.is_some(),
                                );
                                ui.horizontal(|ui| {
                                    if ui
                                        .small_button(if open { "▾" } else { "▸" })
                                        .on_hover_text(l.t(
                                            "Toggle sessions",
                                            "展开或收起会话",
                                            "Показать сеансы",
                                        ))
                                        .clicked()
                                        && !searching
                                    {
                                        if open {
                                            state.expanded.remove(root);
                                        } else {
                                            state.expanded.insert(root.clone());
                                        }
                                    }
                                    let resp = ui.add(
                                        egui::Button::selectable(
                                            current,
                                            RichText::new(name.as_ref()).strong(),
                                        )
                                        .truncate(),
                                    );
                                    resp.context_menu(|ui| {
                                        project_menu::show(
                                            ui,
                                            root,
                                            name.as_ref(),
                                            group,
                                            false,
                                            &mut state.project_menu,
                                            l,
                                        )
                                    });
                                    if resp.on_hover_text(root.display().to_string()).clicked() {
                                        if open && !searching {
                                            state.expanded.remove(root);
                                        } else {
                                            state.expanded.insert(root.clone());
                                            if !current {
                                                actions.push(Action::Project(root.clone()));
                                            }
                                        }
                                    }
                                    if group.repository.is_some() && !t.branch.is_empty() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&t.branch).small().weak(),
                                            )
                                            .truncate(),
                                        );
                                    }
                                });
                                if !open {
                                    return;
                                }
                                for (id, c) in self
                                    .chats
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, c)| c.root == *root && c.file.is_none())
                                {
                                    if (!searching || c.title.to_lowercase().contains(&state.query))
                                        && ui
                                            .selectable_label(self.selected == Some(id), &c.title)
                                            .clicked()
                                    {
                                        actions.push(Action::Draft(id));
                                    }
                                }
                                if let Some(error) = state.errors.get(root) {
                                    if ui
                                        .button(l.t(
                                            "Retry loading sessions",
                                            "重新加载会话",
                                            "Повторить загрузку сеансов",
                                        ))
                                        .on_hover_text(error)
                                        .clicked()
                                    {
                                        actions.push(Action::Index(root.clone()));
                                    }
                                }
                                if let Some(tree) = state.projects.get_mut(root) {
                                    let target = draw_tree(
                                        ui,
                                        tree,
                                        root,
                                        selected,
                                        l,
                                        searching,
                                        &state.pins,
                                        &mut actions,
                                        &mut state.menu,
                                        &self.chats,
                                    );
                                    #[cfg(feature = "qa-input")]
                                    if let Some(pos) = target
                                        && let Some(driver) = &mut self.qa_input
                                    {
                                        driver.history_session = Some(pos);
                                    }
                                    #[cfg(not(feature = "qa-input"))]
                                    let _ = target;
                                }
                            });
                        }
                    }
                    any |= temporary::show(ui, state, &self.chats, self.selected, self.project.as_deref(),
                        self.home_state.temp_chats_open, l, &mut actions);
                    if searching && !any {
                        ui.weak(l.t("No results", "无搜索结果", "Нет результатов"));
                    }
                });
        });
        // The panel retains drag intermediates in egui. Persist the finished divider once.
        let observed = panel.response.rect.width().round();
        if (observed - self.sidebar_width).abs() >= 0.5 && !ctx.input(|i| i.pointer.primary_down()) {
            let width = observed.clamp(200., 360.);
            self.sidebar_width = width;
            if let Err(error) = crate::storage::edit_object(&self.paths.desktop.join("native-pane-layout.json"), |layout| {
                layout.insert("sidebarWidth".into(), serde_json::json!(width));
            }) { self.error = error.to_string(); }
        }
        for action in actions {
            match action {
                Action::Menu(cmd) => {
                    attempt!(self, self.sidebar_menu_command(cmd, ctx));
                }
                Action::Folder => self.pick_folder(),
                Action::Project(root) => {
                    attempt!(self, self.open_project(&root, true));
                }
                Action::Index(root) => self.request_index(root),
                Action::New => {
                    if self.project.is_some() {
                        attempt!(self, self.new_chat());
                    } else {
                        attempt!(self, self.temp_chat());
                    }
                }
                Action::Refresh => self.refresh_sidebar(),
                Action::Temporary => { attempt!(self, self.temp_chat()); }
                Action::RememberTemporary(open) => {
                    self.home_state.temp_chats_open = open;
                    self.layout_dirty();
                }
                Action::Preview(root, file, title, parent) => {
                    match self.open_pane_file(
                        &root,
                        file,
                        title,
                        self.workspace.layout.active,
                        None,
                    ) {
                        Ok(()) => {
                            if let Some(i) = self.selected
                                && self.chats[i].worker.is_none()
                            {
                                self.chats[i].preview_parent = Some(parent);
                            }
                        }
                        Err(e) => self.error = e.to_string(),
                    }
                }
                Action::Open(root, file, title) => {
                    let result = (|| {
                        let root = if root.as_os_str().is_empty() {
                            crate::sessions::session_workspace(&file)?
                        } else {
                            root
                        };
                        self.open_pane_file(
                            &root,
                            file.clone(),
                            title,
                            self.workspace.layout.active,
                            ctx.input(|i| i.modifiers.command || i.modifiers.ctrl)
                                .then_some(crate::split::Side::Right),
                        )?;
                        if let Some(i) = self.selected
                            && self.chats[i].file.as_ref() == Some(&file)
                            && self.chats[i].worker.is_none()
                        {
                            self.chats[i].preview_parent = self
                                .sidebar_data
                                .projects
                                .get(&root)
                                .and_then(|t| t.preview_parent(&file))
                                .map(Path::to_owned);
                        }
                        Ok::<(), anyhow::Error>(())
                    })();
                    attempt!(self, result);
                }
                Action::Draft(id) => {
                    if ctx.input(|i| i.modifiers.command || i.modifiers.ctrl) {
                        attempt!(
                            self,
                            self.open_pane(
                                self.workspace.layout.active,
                                crate::split::Side::Right,
                                Some(id)
                            )
                        );
                    } else {
                        let root = self.chats[id].root.clone();
                        if self.project.as_ref() != Some(&root) {
                            if let Err(e) = self.activate_project(&root, true) {
                                self.error = e.to_string();
                                continue;
                            }
                        }
                        self.select_chat(id);
                    }
                }
                Action::Pin(pin) => match pins::toggle(&self.paths.config(), pin) {
                    Ok(conf) => {
                        self.sidebar_data.pins = pins::read(&conf);
                        self.config = conf;
                    }
                    Err(e) => self.error = e.to_string(),
                },
            }
        }
    }
}

fn project_name<'a>(
    conf: &'a Map<String, Value>,
    path: &Path,
    prefix: Option<&str>,
    fallback: Option<&'a str>,
    grouped: bool,
) -> Cow<'a, str> {
    if let Some(names) = conf.get("projectDisplayNames").and_then(Value::as_object) {
        let key = format!(
            "{}{}",
            prefix.unwrap_or(""),
            path_key(path).to_string_lossy()
        );
        if let Some(name) = names
            .get(&key)
            .or_else(|| {
                if !grouped {
                    names.get(&format!("repo:{key}"))
                } else {
                    None
                }
            })
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Cow::Borrowed(name);
        }
    }
    fallback
        .map(Cow::Borrowed)
        .unwrap_or_else(|| Cow::Owned(file_label(path)))
}

fn draw_tree(
    ui: &mut Ui,
    tree: &mut Tree,
    root: &Path,
    selected: Option<&Path>,
    l: Lang,
    searching: bool,
    pins: &[Pin],
    actions: &mut Vec<Action>,
    menu: &mut menu::State,
    chats: &[Chat],
) -> Option<egui::Pos2> {
    let mut toggle = None;
    let mut qa = None;
    let row_height =
        ui.spacing().interact_size.y.max(24.) + if tree.has_forks() { 15. } else { 0. };
    egui::ScrollArea::vertical()
        .id_salt(("session-rows", root))
        .max_height(304.)
        .auto_shrink([false, true])
        .show_rows(ui, row_height, tree.visible.len(), |ui, range| {
            for row in range {
                let (i, depth) = tree.visible[row];
                let (file, s) = &tree.items[i];
                let title = s.title();
                ui.push_id(file, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(row_height);
                        ui.add_space(4. + depth.min(6) as f32 * 9.);
                        if tree.has_children(i) {
                            let button = ui
                                .small_button(if tree.is_open(i) { "▾" } else { "▸" })
                                .on_hover_text(l.t("Child sessions", "子会话", "Дочерние сеансы"));
                            if button.clicked() && !searching {
                                toggle = Some(i);
                            }
                        }
                        let active = tree.live.get(&i);
                        let row_title = active.map_or_else(
                            || Cow::Borrowed(title),
                            |c| {
                                Cow::Owned(format!(
                                    "{} {} · {}",
                                    if c.running { "●" } else { "○" },
                                    c.agent,
                                    c.task
                                ))
                            },
                        );
                        let source = if s.forked {
                            s.parent.as_ref().map(|p| {
                                tree.lookup(p)
                                    .map(|a| a.title())
                                    .unwrap_or_else(|| p.to_str().unwrap_or(""))
                            })
                        } else {
                            None
                        };
                        // Reserve the pin's actual width before allocating the flexible title.
                        let has_pin = pins.iter().any(|p| p.session_file == *file);
                        let pin_action = if has_pin {
                            l.t("Unpin session", "取消置顶", "Открепить сеанс")
                        } else {
                            l.t("Pin session", "置顶会话", "Закрепить сеанс")
                        };
                        let right_edge = ui.available_rect_before_wrap().right();
                        let pin = if depth == 0 && active.is_none() {
                            let mut buttons = ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt("row-pin")
                                    .max_rect(ui.available_rect_before_wrap())
                                    .layout(Layout::right_to_left(Align::Center)),
                            );
                            let response =
                                buttons.small_button(if has_pin { "★" } else { "☆" });
                            ui.ctx().accesskit_node_builder(response.id, |node| {
                                node.set_label(pin_action)
                            });
                            Some(response.on_hover_text(pin_action))
                        } else {
                            None
                        };
                        let title_right = pin
                            .as_ref()
                            .map_or(right_edge, |p| p.rect.left() - ui.spacing().item_spacing.x);
                        let width = (title_right - ui.available_rect_before_wrap().left()).max(1.);
                        let mut response = ui
                            .vertical(|ui| {
                                ui.set_width(width);
                                let response = ui.add_sized(
                                    [
                                        width,
                                        if source.is_some() {
                                            row_height - 15.
                                        } else {
                                            row_height
                                        },
                                    ],
                                    egui::Button::selectable(
                                        selected == Some(file),
                                        row_title.as_ref(),
                                    )
                                    .truncate()
                                    .sense(egui::Sense::click_and_drag()),
                                );
                                if let Some(name) = source {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "{} {name}",
                                                l.t("Forked from:", "派生自：", "Источник:")
                                            ))
                                            .small()
                                            .weak(),
                                        )
                                        .truncate(),
                                    );
                                }
                                response
                            })
                            .inner;
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &response, &format!("Session row {row_title}"));
                        if response.secondary_clicked() {
                            menu.reset_points();
                        }
                        if active.is_some_and(|c| c.file.is_some()) {
                            response.context_menu(|ui| {
                                menu::session(
                                    ui,
                                    &Pin::new(file, root, title, &s.id),
                                    pins.iter().any(|p| p.session_file == *file),
                                    true,
                                    Some(tree),
                                    menu,
                                    chats,
                                    l,
                                    actions,
                                )
                            });
                        }
                        if let Some(child) = active {
                            let label = if child.running {
                                l.t("Running", "运行中", "Выполняется")
                            } else {
                                l.t("Pending", "等待中", "Ожидание")
                            };
                            let clicked = response
                                .on_hover_text(format!(
                                    "{label} · {} · {}",
                                    child.agent, child.task
                                ))
                                .clicked();
                            if clicked
                                && child.file.is_some()
                                && let Some(parent) = tree.owner(i)
                            {
                                actions.push(Action::Preview(
                                    root.into(),
                                    file.clone(),
                                    title.to_owned(),
                                    parent.into(),
                                ));
                            }
                            return;
                        }
                        if s.forked
                            && let Some(parent) = &s.parent
                        {
                            let source = tree
                                .lookup(parent)
                                .map(|p| p.title())
                                .unwrap_or_else(|| parent.to_str().unwrap_or(""));
                            response = response.on_hover_text(format!(
                                "{} · {source}",
                                l.t("Forked from", "派生自", "Ответвлено от")
                            ));
                        } else {
                            response = response.on_hover_text(title);
                        }
                        if response.drag_started() {
                            egui::DragAndDrop::set_payload(
                                ui.ctx(),
                                Drag::Session(root.into(), file.clone(), title.into()),
                            );
                        }
                        if response.clicked() {
                            actions.push(Action::Open(root.into(), file.clone(), title.into()));
                        }
                        if cfg!(feature = "qa-input") && title == "PI_HISTORY_0001" {
                            qa = Some(response.rect.center());
                        }
                        if pin.is_some_and(|response| response.clicked()) {
                            actions.push(Action::Pin(Pin::new(file, root, title, &s.id)));
                        }
                        response.context_menu(|ui| {
                            let readonly = chats.iter().any(|c| {
                                c.file.as_ref() == Some(file) && c.preview_parent.is_some()
                            });
                            menu::session(
                                ui,
                                &Pin::new(file, root, title, &s.id),
                                has_pin,
                                readonly,
                                Some(tree),
                                menu,
                                chats,
                                l,
                                actions,
                            );
                        });
                    })
                });
            }
        });
    if let Some(i) = toggle {
        tree.toggle(i);
    }
    if !searching && (tree.hidden > 0 || tree.all) {
        let label = if tree.all {
            l.t("Show less", "收起", "Свернуть").into()
        } else {
            match l {
                Lang::En => format!("Show more ({})", tree.hidden),
                Lang::Zh => format!("显示更多（{}）", tree.hidden),
                Lang::Ru => format!("Показать ещё ({})", tree.hidden),
            }
        };
        ui.push_id("session-limit", |ui| {
            let toggle = ui.button(label);
            ui.ctx()
                .accesskit_node_builder(toggle.id, |n| n.set_expanded(tree.all));
            if toggle.clicked() {
                tree.show_all();
                toggle.request_focus();
            }
        });
    }
    qa
}

#[cfg(test)]
mod tests;

impl App {
    pub(crate) fn subagent_preview_composer(&mut self, ui: &mut Ui, i: usize) {
        let l = self.lang;
        ui.small(l.t(
            "Read-only subagent preview",
            "子代理会话只读预览",
            "Предпросмотр сеанса агента",
        ));
        if ui
            .button(l.t(
                "Return to parent session",
                "返回父会话",
                "Вернуться к родительскому сеансу",
            ))
            .clicked()
            && let Some(file) = self.chats[i].preview_parent.clone()
        {
            let root = self.chats[i].root.clone();
            let title = self
                .sidebar_data
                .projects
                .get(&root)
                .and_then(|t| t.lookup(&file))
                .map(|s| s.title().to_owned())
                .unwrap_or_else(|| file_label(&file));
            attempt!(
                self,
                self.open_pane_file(&root, file, title, self.workspace.layout.active, None)
            );
        }
    }
}
