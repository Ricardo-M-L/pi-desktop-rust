use crate::{
    app::App,
    files::{self, FileRow, Mode, Page, Source},
    latest::Latest,
    ui::attempt,
};
use anyhow::Result;
use eframe::egui::{self, RichText, Sense, Ui};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

mod links;
pub(crate) use links::{chat_markdown, markdown, markdown_at};
use links::FileLink;

#[derive(Default)]
pub struct FileSearch {
    key: Option<(PathBuf, String)>,
    loader: Option<Latest<(PathBuf, String), Vec<FileRow>>>,
    pub rows: Vec<FileRow>,
    pub error: String,
}
impl FileSearch {
    pub fn refresh(&mut self, ctx: &egui::Context, root: &Path, query: &str) {
        let changed = self
            .key
            .as_ref()
            .is_none_or(|(p, q)| p != root || q != query);
        if changed {
            self.rows.clear();
            self.error.clear();
            let request = (root.to_owned(), query.to_owned());
            self.key = Some(request.clone());
            let worker = self.loader.get_or_insert_with(|| {
                Latest::start(ctx, |(root, q): (PathBuf, String), cancelled| {
                    files::search(&root, &q, cancelled)
                })
            });
            if let Err(e) = worker.submit(request) {
                self.error = e.to_string()
            }
        }
        if let Some(result) = self.loader.as_ref().and_then(Latest::take) {
            match result {
                Ok(rows) => self.rows = rows,
                Err(e) => self.error = e.to_string(),
            }
        }
    }
}

enum Document {
    Loading,
    Source(Source),
    Image(egui::TextureHandle),
    External(u64),
    Error(String),
}
#[derive(Clone, Copy)]
enum Edit {
    NewFile,
    NewFolder,
    Rename,
}
enum Action {
    Tree(PathBuf),
    Open(PathBuf, bool),
    Attach(PathBuf),
    Edit(Edit, PathBuf),
    Reveal(PathBuf),
    Search(PathBuf),
}
#[derive(Default)]
pub struct Files {
    root: PathBuf,
    dirs: HashMap<PathBuf, Vec<FileRow>>,
    visible: Vec<(usize, FileRow)>,
    show_hidden: bool,
    tree_hidden: bool,
    query: String,
    scope: Option<PathBuf>,
    searching: bool,
    finder: FileSearch,
    pub tabs: Vec<PathBuf>,
    pub active: Option<usize>,
    limit: usize,
    loader: Option<Latest<(PathBuf, PathBuf, usize), Page>>,
    doc: Option<Document>,
    source_mode: bool,
    pub expanded: bool,
    html: crate::html_preview::Preview,
    selection: Option<(usize, usize)>,
    jump: Option<usize>,
    edit: Option<(Edit, PathBuf, String)>,
}
impl Files {
    pub(crate) fn is_for(&self, root: &Path) -> bool { self.root == root }
    pub fn refresh(&mut self, root: &Path) -> Result<()> {
        if self.root != root {
            *self = Self {
                root: root.to_owned(),
                ..Default::default()
            };
        }
        let mut keys: Vec<_> = self.dirs.keys().cloned().collect();
        if !keys.contains(&self.root) {
            keys.push(self.root.clone())
        }
        for dir in keys {
            if !dir.exists() {
                self.dirs.remove(&dir);
                continue;
            }
            self.dirs.insert(dir.clone(), files::children(root, &dir)?);
        }
        self.rebuild();
        self.finder = FileSearch::default();
        Ok(())
    }
    fn rebuild(&mut self) {
        fn walk(
            dir: &Path,
            ancestors: &mut Vec<PathBuf>,
            all: &HashMap<PathBuf, Vec<FileRow>>,
            visible: &mut Vec<(usize, FileRow)>,
            hidden: bool,
        ) {
            if ancestors.len() >= 48 || ancestors.iter().any(|p| p.as_path() == dir) {
                return;
            }
            let Some(rows) = all.get(dir) else { return };
            let depth = ancestors.len();
            ancestors.push(dir.to_owned());
            for row in rows
                .iter()
                .filter(|r| hidden || !r.name.starts_with('.'))
                .take(2500)
            {
                visible.push((depth, row.clone()));
                if row.dir {
                    walk(&row.path, ancestors, all, visible, hidden);
                }
            }
            ancestors.pop();
        }
        self.visible.clear();
        walk(
            &self.root,
            &mut Vec::new(),
            &self.dirs,
            &mut self.visible,
            self.show_hidden,
        );
    }
    fn toggle(&mut self, dir: &Path) -> Result<()> {
        if self.dirs.remove(dir).is_none() {
            self.dirs
                .insert(dir.to_owned(), files::children(&self.root, dir)?);
        }
        self.rebuild();
        Ok(())
    }
    pub fn path(&self) -> Option<&Path> {
        self.active
            .and_then(|i| self.tabs.get(i))
            .map(PathBuf::as_path)
    }
    fn load(&mut self, ctx: &egui::Context) -> Result<()> {
        let Some(path) = self.path().map(Path::to_owned) else {
            self.doc = None;
            return Ok(());
        };
        self.doc = Some(Document::Loading);
        let worker = self.loader.get_or_insert_with(|| {
            Latest::start(ctx, |(root, path, limit): (PathBuf, PathBuf, usize), _| {
                files::load(&root, &path, limit)
            })
        });
        worker.submit((self.root.clone(), path, self.limit))
    }
    pub fn open(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        new_tab: bool,
        line: Option<usize>,
    ) -> Result<()> {
        if self.path() == Some(&path)
            && let Some(n) = line
            && self.limit == files::FULL_LIMIT
            && let Some(Document::Source(src)) = &self.doc
        {
            self.jump = (n > 0 && n <= src.offsets.len()).then_some(n);
            self.selection = self.jump.map(|n| (n, n));
            self.source_mode = true;
            return Ok(());
        }
        let i = if new_tab || self.active.is_none() {
            if let Some(i) = self.tabs.iter().position(|p| p == &path) {
                i
            } else {
                self.tabs.push(path);
                self.tabs.len() - 1
            }
        } else {
            let i = self.active.unwrap();
            self.tabs[i] = path;
            i
        };
        self.activate(ctx, i, line)
    }
    fn activate(&mut self, ctx: &egui::Context, id: usize, line: Option<usize>) -> Result<()> {
        self.active = Some(id);
        self.limit = if line.is_some() || files::mode(&self.tabs[id]) == Mode::Html {
            files::FULL_LIMIT
        } else {
            files::INITIAL_LIMIT
        };
        self.selection = line.map(|n| (n, n));
        self.jump = line;
        self.source_mode = line.is_some();
        self.load(ctx)
    }
    fn close(&mut self, ctx: &egui::Context, id: usize) -> Result<()> {
        let current = self.active;
        self.tabs.remove(id);
        if current == Some(id) {
            if self.tabs.is_empty() {
                self.active = None;
                self.expanded = false;
                self.doc = None;
                return Ok(());
            }
            return self.activate(ctx, id.min(self.tabs.len() - 1), None);
        }
        self.active = current.map(|a| if a > id { a - 1 } else { a });
        Ok(())
    }
    fn reorder(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let active = self.active;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = active.map(|i| {
            if i == from {
                to
            } else if from < i && i <= to {
                i - 1
            } else if to <= i && i < from {
                i + 1
            } else {
                i
            }
        });
    }
    fn poll(&mut self, ctx: &egui::Context) {
        let Some(reply) = self.loader.as_ref().and_then(Latest::take) else {
            return;
        };
        if self.active.is_none() {
            return;
        }
        self.doc = Some(match reply {
            Ok(Page::Source(src)) => {
                if self.jump.is_some_and(|n| n == 0 || n > src.offsets.len()) {
                    self.jump = None;
                    self.selection = None;
                }
                Document::Source(src)
            }
            Ok(Page::External(size)) => Document::External(size),
            Ok(Page::Image(pixels)) => Document::Image(ctx.load_texture(
                "workspace-image",
                pixels,
                egui::TextureOptions::LINEAR,
            )),
            Err(e) => Document::Error(e.to_string()),
        });
    }
}
#[derive(Clone)]
struct TabDrag {
    workspace: PathBuf,
    tab: PathBuf,
}
impl App {
    fn follow_file_link(&mut self, ctx: &egui::Context, link: FileLink) -> Result<()> {
        // canonicalize also unifies case and verbatim prefixes on Windows.
        let path = link
            .path
            .canonicalize()
            .unwrap_or_else(|_| link.path.clone());
        if !link.path.starts_with(&link.workspace) && !path.starts_with(&link.workspace) {
            return files::open_in_system(&path.canonicalize()?, false);
        }
        if self.project.as_ref() != Some(&link.workspace) {
            self.open_project(&link.workspace, false)?;
        }
        if !self.dock.shows(crate::app::Dock::Files) {
            self.open_dock(crate::app::Dock::Files)?;
        }
        self.files.open(ctx, link.path, false, link.line)
    }

    pub(crate) fn present_file_preview(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        overlay: bool,
    ) {
        let link =
            ctx.data_mut(|d| d.remove_temp::<FileLink>(egui::Id::new("open-workspace-file-link")));
        if let Some(link) = link {
            attempt!(self, self.follow_file_link(ctx, link));
            ctx.request_repaint();
        }
        let f = &mut self.files;
        if !self.dock.shows(crate::app::Dock::Files) || f.active.is_none() {
            f.expanded = false;
        }
        #[cfg(target_os = "linux")]
        if f.html.standalone_closed() {
            f.source_mode = true;
            f.expanded = false;
            ctx.request_repaint();
        }
        if f.html.collapse_requested() && f.expanded {
            f.expanded = false;
            ctx.request_repaint();
            #[cfg(feature = "qa-input")]
            println!("PI_FILE_PREVIEW_COLLAPSED");
        }
        let source = match &f.doc {
            Some(Document::Source(s)) if !f.source_mode && !s.truncated && s.mode == Mode::Html => {
                Some(&s.text)
            }
            _ => None,
        };
        f.html
            .present(ctx, frame, source, overlay || f.edit.is_some());
    }
    pub(crate) fn expanded_file_preview(&mut self, ui: &mut Ui) {
        if let Some(root) = self.project.clone() {
            self.file_document(ui, &root);
            if self.files.edit.is_none()
                && !egui::Popup::is_any_open(ui.ctx())
                && !self.settings
                && !self.navigation.open()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.files.expanded = false;
            }
        }
    }
    pub(crate) fn file_ui(&mut self, ui: &mut Ui) {
        let Some(root) = self.project.clone() else {
            return;
        };
        let ctx = ui.ctx().clone();
        let l = self.lang;
        self.files.poll(&ctx);
        let mut action = None;
        ui.horizontal(|ui| {
            if ui
                .small_button(if self.files.tree_hidden { "▸" } else { "▾" })
                .on_hover_text(l.t("File tree", "文件树", "Дерево файлов"))
                .clicked()
            {
                self.files.tree_hidden = !self.files.tree_hidden;
            }
            if ui
                .small_button("⌕")
                .on_hover_text(l.t("Search files", "查找文件", "Найти файлы"))
                .clicked()
            {
                self.files.searching = !self.files.searching;
                self.files.scope = None;
                self.files.query.clear();
                self.files.tree_hidden = false;
            }
            if ui
                .selectable_label(
                    self.files.show_hidden,
                    l.t("Dotfiles", "隐藏文件", "Скрытые"),
                )
                .clicked()
            {
                self.files.show_hidden = !self.files.show_hidden;
                self.files.rebuild();
            }
            ui.menu_button("+", |ui| {
                for (op, name) in [
                    (Edit::NewFile, l.t("New file", "新建文件", "Новый файл")),
                    (
                        Edit::NewFolder,
                        l.t("New folder", "新建文件夹", "Новая папка"),
                    ),
                ] {
                    if ui.button(name).clicked() {
                        action = Some(Action::Edit(op, root.clone()));
                        ui.close();
                    }
                }
            });
        });
        if !self.files.tree_hidden {
            if self.files.searching {
                if let Some(scope) = &self.files.scope {
                    ui.weak(
                        scope
                            .strip_prefix(&root)
                            .unwrap_or(scope)
                            .display()
                            .to_string(),
                    );
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.files.query)
                        .hint_text(l.t("Search files", "查找文件", "Найти файлы"))
                        .desired_width(f32::INFINITY),
                );
                self.files.finder.refresh(
                    &ctx,
                    self.files.scope.as_deref().unwrap_or(&root),
                    &self.files.query,
                );
                if !self.files.finder.error.is_empty() {
                    ui.weak(&self.files.finder.error);
                }
            }
            let rows = if self.files.searching {
                self.files.finder.rows.len()
            } else {
                self.files.visible.len()
            };
            let height = if self.files.active.is_some() {
                ui.available_height() * 0.38
            } else {
                ui.available_height()
            };
            let row_h = ui.text_style_height(&egui::TextStyle::Body).max(20.);
            egui::ScrollArea::vertical()
                .id_salt("source-tree")
                .max_height(height)
                .auto_shrink([false, true])
                .show_rows(ui, row_h, rows, |ui, range| {
                    for k in range {
                        let (depth, row) = if self.files.searching {
                            (0, &self.files.finder.rows[k])
                        } else {
                            let (d, r) = &self.files.visible[k];
                            (*d, r)
                        };
                        ui.horizontal(|ui| {
                            ui.add_space((depth as f32 * 10.).min(ui.available_width() * 0.4));
                            let name = if self.files.searching {
                                row.path
                                    .strip_prefix(&root)
                                    .unwrap_or(&row.path)
                                    .display()
                                    .to_string()
                            } else {
                                row.name.clone()
                            };
                            let label = if row.dir {
                                format!(
                                    "{} {name}",
                                    if self.files.dirs.contains_key(&row.path) {
                                        "▾"
                                    } else {
                                        "▸"
                                    }
                                )
                            } else {
                                name
                            };
                            let response = ui
                                .add(
                                    egui::Button::selectable(
                                        self.files.path() == Some(&row.path),
                                        label,
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(row.path.display().to_string());
                            #[cfg(feature = "qa-input")]
                            crate::qa_input::target(
                                ui.ctx(),
                                &format!("File {}", row.name),
                                response.rect.center(),
                            );
                            if response.clicked() || response.middle_clicked() {
                                action = Some(if row.dir {
                                    Action::Tree(row.path.clone())
                                } else {
                                    Action::Open(
                                        row.path.clone(),
                                        response.middle_clicked()
                                            || ctx.input(|i| i.modifiers.command),
                                    )
                                });
                            }
                            response.context_menu(|ui| {
                                if !row.dir {
                                    for (label, a) in [
                                        (
                                            l.t(
                                                "Open in new tab",
                                                "在新标签页打开",
                                                "Открыть во вкладке",
                                            ),
                                            Action::Open(row.path.clone(), true),
                                        ),
                                        (
                                            l.t("Add to chat", "添加到对话", "Добавить в чат"),
                                            Action::Attach(row.path.clone()),
                                        ),
                                    ] {
                                        if ui.button(label).clicked() {
                                            action = Some(a);
                                            ui.close();
                                        }
                                    }
                                } else {
                                    for (op, label) in [
                                        (Edit::NewFile, l.t("New file", "新建文件", "Новый файл")),
                                        (
                                            Edit::NewFolder,
                                            l.t("New folder", "新建文件夹", "Новая папка"),
                                        ),
                                    ] {
                                        if ui.button(label).clicked() {
                                            action = Some(Action::Edit(op, row.path.clone()));
                                            ui.close();
                                        }
                                    }
                                    if ui
                                        .button(l.t(
                                            "Search in folder",
                                            "在文件夹中搜索",
                                            "Поиск в папке",
                                        ))
                                        .clicked()
                                    {
                                        action = Some(Action::Search(row.path.clone()));
                                        ui.close();
                                    }
                                }
                                for (rel, label) in [
                                    (false, l.t("Copy path", "复制路径", "Копировать путь")),
                                    (
                                        true,
                                        l.t(
                                            "Copy relative path",
                                            "复制相对路径",
                                            "Относительный путь",
                                        ),
                                    ),
                                ] {
                                    if ui.button(label).clicked() {
                                        let p = if rel {
                                            row.path.strip_prefix(&root).unwrap_or(&row.path)
                                        } else {
                                            &row.path
                                        };
                                        ctx.copy_text(p.to_string_lossy().into_owned());
                                        ui.close();
                                    }
                                }
                                if ui
                                    .button(l.t("Rename", "重命名", "Переименовать"))
                                    .clicked()
                                {
                                    action = Some(Action::Edit(Edit::Rename, row.path.clone()));
                                    ui.close();
                                }
                                if ui
                                    .button(l.t(
                                        "Reveal in file manager",
                                        "在文件管理器中显示",
                                        "Показать в папке",
                                    ))
                                    .clicked()
                                {
                                    action = Some(Action::Reveal(row.path.clone()));
                                    ui.close();
                                }
                            });
                        });
                    }
                });
        }
        match action {
            Some(Action::Tree(path)) => {
                if self.files.searching {
                    self.files.scope = Some(path);
                    self.files.query.clear()
                } else {
                    attempt!(self, self.files.toggle(&path));
                }
            }
            Some(Action::Open(path, new_tab)) => {
                attempt!(self, self.files.open(&ctx, path, new_tab, None));
            }
            Some(Action::Attach(path)) => {
                if let Some(id) = self.selected {
                    self.chats[id].attachments.push(path);
                    self.editor_focus = true;
                }
            }
            Some(Action::Edit(op, path)) => {
                let name = if matches!(op, Edit::Rename) {
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                } else {
                    String::new()
                };
                self.files.edit = Some((op, path, name));
            }
            Some(Action::Reveal(path)) => {
                attempt!(self, files::system_open(&root, &path, true));
            }
            Some(Action::Search(path)) => {
                self.files.searching = true;
                self.files.scope = Some(path);
                self.files.query.clear();
            }
            None => (),
        }
        if self.files.active.is_some() {
            self.file_tabs(ui);
            let label = if self.files.expanded {
                l.t("Collapse preview", "收起预览", "Свернуть предпросмотр")
            } else {
                l.t("Expand preview", "展开预览", "Развернуть предпросмотр")
            };
            let toggle = ui.selectable_label(self.files.expanded, label);
            #[cfg(feature = "qa-input")]
            crate::qa_input::target(ui.ctx(), label, toggle.rect.center());
            if toggle.clicked() {
                self.files.expanded = !self.files.expanded;
                if self.files.expanded {
                    self.browser.expanded = false;
                    self.canvas.expanded = false;
                }
                #[cfg(feature = "qa-input")]
                println!("PI_FILE_PREVIEW_EXPANDED {}", self.files.expanded);
            }
            if !self.files.expanded {
                self.file_document(ui, &root);
            }
        }
        self.file_edit_dialog(&ctx, &root);
    }
    fn file_edit_dialog(&mut self, ctx: &egui::Context, root: &Path) {
        let l = self.lang;
        let Some((mode, path, input)) = &mut self.files.edit else {
            return;
        };
        let op = *mode;
        let path = path.clone();
        let title = match op {
            Edit::Rename => l.t("Rename", "重命名", "Переименовать"),
            Edit::NewFile => l.t("New file", "新建文件", "Новый файл"),
            Edit::NewFolder => l.t("New folder", "新建文件夹", "Новая папка"),
        };
        let mut save = None;
        let mut open = true;
        egui::Window::new(title)
            .id(egui::Id::new("file-operation"))
            .collapsible(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    path.strip_prefix(root)
                        .unwrap_or(&path)
                        .display()
                        .to_string(),
                );
                let field = ui.text_edit_singleline(input);
                if ui.button(title).clicked()
                    || field.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    save = Some(input.clone());
                }
            });
        if let Some(name) = save {
            let outcome = match op {
                Edit::Rename => files::rename(root, &path, &name),
                Edit::NewFile | Edit::NewFolder => {
                    files::create(root, &path, &name, matches!(op, Edit::NewFolder))
                }
            };
            match outcome {
                Ok(new) => {
                    open = false;
                    if matches!(op, Edit::Rename) {
                        for tab in &mut self.files.tabs {
                            if let Ok(rest) = tab.strip_prefix(&path) {
                                *tab = if rest.as_os_str().is_empty() {
                                    new.clone()
                                } else {
                                    new.join(rest)
                                };
                            }
                        }
                    }
                    if let Some(parent) = new.parent() {
                        self.files.dirs.entry(parent.to_owned()).or_default();
                    }
                    attempt!(self, self.files.refresh(root));
                    if matches!(op, Edit::NewFile) {
                        attempt!(self, self.files.open(ctx, new, false, None));
                    } else if self.files.path().is_some() {
                        attempt!(self, self.files.load(ctx));
                    }
                }
                Err(error) => self.error = error.to_string(),
            }
        }
        if !open {
            self.files.edit = None;
        }
    }
    fn file_tabs(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut activate = None;
        let mut close = None;
        let mut drag = None;
        egui::ScrollArea::horizontal()
            .id_salt("preview-tabs")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (idx, path) in self.files.tabs.iter().enumerate() {
                        let title = path.file_name().unwrap_or_default().to_string_lossy();
                        let res = ui
                            .add(
                                egui::Button::selectable(
                                    self.files.active == Some(idx),
                                    title.as_ref(),
                                )
                                .sense(Sense::click_and_drag()),
                            )
                            .on_hover_text(path.display().to_string());
                        if res.clicked() {
                            activate = Some(idx)
                        }
                        if res.drag_started() {
                            egui::DragAndDrop::set_payload(
                                &ctx,
                                TabDrag {
                                    workspace: self.files.root.clone(),
                                    tab: path.clone(),
                                },
                            );
                        }
                        if let Some(from) = res.dnd_release_payload::<TabDrag>()
                            && self.files.root == from.workspace
                            && let Some(original) =
                                self.files.tabs.iter().position(|tab| tab == &from.tab)
                        {
                            drag = Some((original, idx));
                        }
                        if res.middle_clicked() || ui.small_button("×").clicked() {
                            close = Some(idx);
                        }
                    }
                });
            });
        if let Some(i) = close {
            attempt!(self, self.files.close(&ctx, i));
        } else if let Some((from, to)) = drag {
            self.files.reorder(from, to);
        } else if let Some(i) = activate
            && self.files.active != Some(i)
        {
            attempt!(self, self.files.activate(&ctx, i, None));
        }
    }
    fn file_document(&mut self, ui: &mut Ui, root: &Path) {
        let l = self.lang;
        let Some(path) = self.files.path().map(Path::to_owned) else {
            return;
        };
        let ctx = ui.ctx().clone();
        let mut load_more = false;
        let mut attach = false;
        let mut external = false;
        match self.files.doc.as_ref() {
            Some(Document::Loading) => {
                ui.spinner();
            }
            Some(Document::Image(texture)) => {
                let size = texture.size_vec2();
                let room = ui.available_size();
                let scale = (room.x / size.x).min(room.y / size.y).clamp(0.01, 1.);
                ui.image((texture.id(), size * scale));
            }
            Some(Document::External(bytes)) => {
                ui.weak(format!(
                    "{} · {} KiB",
                    path.extension().unwrap_or_default().to_string_lossy(),
                    bytes.div_ceil(1024)
                ));
                external = ui
                    .button(l.t(
                        "Open in system app",
                        "使用系统应用打开",
                        "Открыть в приложении",
                    ))
                    .clicked();
            }
            Some(Document::Error(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                external = ui
                    .button(l.t(
                        "Open in system app",
                        "使用系统应用打开",
                        "Открыть в приложении",
                    ))
                    .clicked();
            }
            Some(Document::Source(src)) => {
                if src.truncated {
                    ui.horizontal(|ui| {
                        ui.weak(l.t("Partial preview", "文件预览已截断", "Часть файла"));
                        if self.files.limit < files::FULL_LIMIT {
                            load_more = ui
                                .small_button(l.t("Load more", "加载更多", "Загрузить ещё"))
                                .clicked();
                        }
                        external = ui
                            .small_button(l.t(
                                "Open in system app",
                                "使用系统应用打开",
                                "Открыть в приложении",
                            ))
                            .clicked();
                    });
                }
                if src.mode == Mode::Html && !src.truncated {
                    let label = l.t("Source", "源码", "Исходник");
                    let toggle = ui.toggle_value(&mut self.files.source_mode, label);
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target(ui.ctx(), label, toggle.rect.center());
                    if !self.files.source_mode {
                        self.files.html.allocate(ui);
                        return;
                    }
                    let _ = toggle;
                }
                if src.mode == Mode::Markdown
                    && !src.truncated
                    && src.text.len() <= 120000
                    && src.offsets.len() <= 800
                {
                    ui.toggle_value(
                        &mut self.files.source_mode,
                        l.t("Source", "源码", "Исходник"),
                    );
                    if !self.files.source_mode {
                        egui::ScrollArea::vertical()
                            .id_salt(("markdown-file", &path))
                            .show(ui, |ui| {
                                markdown_at(ui, &mut self.md, &src.text, Some(root), path.parent());
                            });
                        return;
                    }
                }
                if let Some((a, b)) = self.files.selection {
                    attach = ui
                        .small_button(format!(
                            "{} {}–{}",
                            l.t(
                                "Add lines to chat",
                                "将行添加到对话",
                                "Добавить строки в чат"
                            ),
                            a.min(b),
                            a.max(b)
                        ))
                        .clicked();
                }
                let row_height = ui.text_style_height(&egui::TextStyle::Monospace).max(18.);
                let mut scroll = egui::ScrollArea::both().id_salt(("source-content", &path));
                if let Some(line) = self.files.jump.take() {
                    scroll = scroll.vertical_scroll_offset(
                        (line.saturating_sub(3)) as f32
                            * (row_height + ui.spacing().item_spacing.y),
                    );
                }
                let theme = egui_extras::syntax_highlighting::CodeTheme::from_style(ui.style());
                let language = path.extension().and_then(|s| s.to_str()).unwrap_or("");
                scroll.show_rows(ui, row_height, src.offsets.len(), |ui, range| {
                    for i in range {
                        let line = i + 1;
                        ui.horizontal(|ui| {
                            let selected = self
                                .files
                                .selection
                                .is_some_and(|(a, b)| line >= a.min(b) && line <= a.max(b));
                            let button = ui.selectable_label(
                                selected,
                                RichText::new(line.to_string()).monospace().weak(),
                            );
                            if button.clicked() {
                                let start = if ctx.input(|state| state.modifiers.shift) {
                                    self.files.selection.map_or(line, |(a, _)| a)
                                } else {
                                    line
                                };
                                self.files.selection = Some((start, line));
                            }
                            let text = src.line(i);
                            if matches!(src.mode, Mode::Code | Mode::Html)
                                && src.text.len() <= 80000
                            {
                                let job = egui_extras::syntax_highlighting::highlight(
                                    &ctx,
                                    ui.style(),
                                    &theme,
                                    text,
                                    language,
                                );
                                ui.add(egui::Label::new(job).extend().selectable(true));
                            } else {
                                ui.add(
                                    egui::Label::new(RichText::new(text).monospace())
                                        .extend()
                                        .selectable(true),
                                );
                            }
                        });
                    }
                });
            }
            None => (),
        }
        if external {
            attempt!(self, files::system_open(root, &path, false));
        }
        if load_more {
            self.files.limit = files::FULL_LIMIT;
            attempt!(self, self.files.load(&ctx));
        }
        if attach && let Some(id) = self.selected {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            let draft = &mut self.chats[id].draft;
            if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
                draft.push(' ')
            }
            draft.push_str(&files::reference(relative, self.files.selection));
            draft.push(' ');
            self.editor_focus = true;
        }
    }
}

#[cfg(test)]
mod html_tests;
