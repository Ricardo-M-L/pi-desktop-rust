use super::{
    Action, Tree,
    pins::{self, Pin},
};
use crate::{
    app::{App, Lang},
    conversation::Chat,
    sessions::Transcript,
    ui::attempt,
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Ui};
use serde::Deserialize;
use serde_json::json;
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
};

type Point = (String, String);
struct ForkPoints {
    file: PathBuf,
    rx: Receiver<Result<Vec<Point>>>,
    data: Option<Result<Vec<Point>>>,
}
#[derive(Default)]
pub(super) struct State {
    pub modal: Option<Modal>,
    points: Option<ForkPoints>,
    renames: Vec<Receiver<(PathBuf, Result<()>)>>,
}
pub(super) enum Modal {
    Rename(Pin, String),
    Delete(Pin, bool),
    Choose(Pin, String),
}
pub(super) enum Command {
    Rename(Pin),
    Delete(Pin),
    Choose(Pin),
    Fork(Pin, Option<String>),
    Reveal(PathBuf),
    Beside(Pin),
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    cwd: Option<PathBuf>,
}
fn verify_header(bytes: &[u8], target: &Pin) -> Result<()> {
    let head: Entry = serde_json::from_slice(bytes)?;
    ensure!(
        head.kind == "session"
            && head
                .cwd
                .as_ref()
                .is_some_and(|p| super::path_key(p) == super::path_key(&target.workspace_path)),
        "Session belongs to another project"
    );
    ensure!(
        target.session_id.is_empty() || head.id.as_deref() == Some(&target.session_id),
        "The selected session file was replaced"
    );
    Ok(())
}
fn check_target(target: &Pin) -> Result<()> {
    ensure!(
        fs::symlink_metadata(&target.session_file)?.is_file(),
        "Select a local session file"
    );
    let mut first = Vec::new();
    BufReader::new(fs::File::open(&target.session_file)?).read_until(b'\n', &mut first)?;
    verify_header(&first, target)
}
pub(super) fn rename_on_disk(target: &Pin, name: &str) -> Result<()> {
    check_target(target)?;
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .open(&target.session_file)?;
    file.lock()?;
    let mut reader = BufReader::new(&file);
    let mut buf = vec![];
    reader.read_until(b'\n', &mut buf)?;
    verify_header(&buf, target)?;
    let mut last = None;
    while {
        buf.clear();
        reader.read_until(b'\n', &mut buf)? > 0
    } {
        ensure!(
            buf.ends_with(b"\n"),
            "Session is being written. Retry in a moment."
        );
        if let Ok(entry) = serde_json::from_slice::<Entry>(&buf)
            && entry.kind != "session"
            && entry.id.is_some()
        {
            last = entry.id;
        }
    }
    let entry = json!({"type":"session_info","id":uuid::Uuid::new_v4().simple().to_string(),"parentId":last,
        "name":name,"timestamp":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true)});
    let mut line = serde_json::to_vec(&entry)?;
    line.push(b'\n');
    file.write_all(&line)?;
    file.sync_data()?;
    Ok(())
}
fn fork_points(target: &Pin, leaf: Option<Option<String>>) -> Result<Vec<Point>> {
    let mut history = Transcript::load(&target.session_file, &target.workspace_path)?;
    match leaf {
        Some(Some(id)) => history.select_leaf(Some(&id)),
        Some(None) => history.clear_active(),
        None => {}
    }
    Ok(history
        .active
        .iter()
        .filter_map(|&i| {
            let row = &history.rows[i];
            (row.role == "user" && !row.text.trim().is_empty())
                .then(|| (row.id.clone(), row.text.trim().into()))
        })
        .collect())
}
impl State {
    pub fn reset_points(&mut self) {
        self.points = None;
    }
    fn points(
        &mut self,
        target: &Pin,
        chats: &[Chat],
        ctx: &egui::Context,
    ) -> Option<&Result<Vec<Point>>> {
        if self
            .points
            .as_ref()
            .is_none_or(|p| p.file != target.session_file)
        {
            let (tx, rx) = mpsc::channel();
            let mut t = target.clone();
            let ctx = ctx.clone();
            let leaf = chats
                .iter()
                .find(|c| c.file.as_ref() == Some(&t.session_file))
                .and_then(|c| c.leaf.clone());
            self.points = Some(ForkPoints {
                file: t.session_file.clone(),
                rx,
                data: None,
            });
            thread::spawn(move || {
                let result = (|| {
                    if t.workspace_path.as_os_str().is_empty() {
                        t.workspace_path = crate::sessions::session_workspace(&t.session_file)?;
                    }
                    fork_points(&t, leaf)
                })();
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        }
        let p = self.points.as_mut()?;
        if p.data.is_none() {
            p.data = p.rx.try_recv().ok();
        }
        p.data.as_ref()
    }
}
pub(super) fn session(
    ui: &mut Ui,
    target: &Pin,
    pinned: bool,
    readonly: bool,
    tree: Option<&Tree>,
    state: &mut State,
    chats: &[Chat],
    l: Lang,
    actions: &mut Vec<Action>,
) {
    let push = |ui: &mut Ui, actions: &mut Vec<Action>, cmd| {
        actions.push(Action::Menu(cmd));
        ui.close();
    };
    if ui
        .button(l.t("Continue", "继续会话", "Продолжить"))
        .clicked()
    {
        actions.push(Action::Open(
            target.workspace_path.clone(),
            target.session_file.clone(),
            target.title.clone(),
        ));
        ui.close();
    }
    if ui
        .button(l.t("Open in split pane", "在分栏打开", "Открыть рядом"))
        .clicked()
    {
        push(ui, actions, Command::Beside(target.clone()));
    }
    let label = if pinned {
        l.t("Unpin session", "取消置顶", "Открепить сеанс")
    } else {
        l.t("Pin session", "置顶会话", "Закрепить сеанс")
    };
    if !readonly && ui.button(label).clicked() {
        actions.push(Action::Pin(target.clone()));
        ui.close();
    }
    if !readonly {
        let sub = ui.menu_button(l.t("Fork", "派生", "Ответвить"), |ui| {
            if ui
                .button(l.t(
                    "Duplicate whole conversation",
                    "复制整个会话",
                    "Дублировать весь сеанс",
                ))
                .clicked()
            {
                push(ui, actions, Command::Fork(target.clone(), None));
            }
            match state.points(target, chats, ui.ctx()) {
                None => {
                    ui.spinner();
                }
                Some(Err(e)) => {
                    ui.weak(e.to_string());
                }
                Some(Ok(points)) => {
                    for (id, text) in points.iter().rev().take(5) {
                        if ui
                            .add(
                                egui::Button::new(text.chars().take(90).collect::<String>())
                                    .truncate(),
                            )
                            .clicked()
                        {
                            push(ui, actions, Command::Fork(target.clone(), Some(id.clone())));
                        }
                    }
                }
            }
            if ui
                .button(l.t(
                    "Choose another message…",
                    "选择其他消息…",
                    "Выбрать другое сообщение…",
                ))
                .clicked()
            {
                push(ui, actions, Command::Choose(target.clone()));
            }
            if let Some(tree) = tree
                && let Some(forks) = tree.forks(&target.session_file)
            {
                ui.separator();
                ui.weak(l.t("Existing forks", "已有派生", "Существующие ответвления"));
                for &i in forks {
                    let (file, summary) = &tree.items[i];
                    if ui.button(summary.title()).clicked() {
                        actions.push(Action::Open(
                            target.workspace_path.clone(),
                            file.clone(),
                            summary.title().into(),
                        ));
                        ui.close();
                    }
                }
            }
        });
        ui.ctx().accesskit_node_builder(sub.response.id, |n| {
            n.set_label(l.t("Fork", "派生", "Ответвить"))
        });
    }
    if ui
        .button(l.t(
            "Copy session path",
            "复制会话路径",
            "Копировать путь сеанса",
        ))
        .clicked()
    {
        ui.ctx()
            .copy_text(target.session_file.to_string_lossy().into_owned());
        ui.close();
    }
    if ui
        .button(l.t(
            "Show in file manager",
            "在文件管理器中显示",
            "Показать в проводнике",
        ))
        .clicked()
    {
        push(ui, actions, Command::Reveal(target.session_file.clone()));
    }
    if !readonly {
        if ui
            .button(l.t("Rename", "重命名", "Переименовать"))
            .clicked()
        {
            push(ui, actions, Command::Rename(target.clone()));
        }
        if ui.button(l.t("Delete", "删除", "Удалить")).clicked() {
            push(ui, actions, Command::Delete(target.clone()));
        }
    }
}
fn ready_target(mut target: Pin) -> Result<Pin> {
    if target.workspace_path.as_os_str().is_empty() {
        target.workspace_path = crate::sessions::session_workspace(&target.session_file)?;
    }
    check_target(&target)?;
    Ok(target)
}
impl App {
    fn can_change_session(&self, target: &Pin) -> Result<()> {
        ensure!(
            !self.chats.iter().any(
                |c| c.file.as_ref() == Some(&target.session_file) && c.preview_parent.is_some()
            ) && self
                .sidebar_data
                .projects
                .get(&target.workspace_path)
                .is_none_or(|t| t.preview_parent(&target.session_file).is_none()),
            "Subagent session previews are read-only"
        );
        Ok(())
    }
    pub(super) fn sidebar_menu_command(&mut self, cmd: Command, ctx: &egui::Context) -> Result<()> {
        match cmd {
            Command::Rename(t) => {
                let t = ready_target(t)?;
                self.can_change_session(&t)?;
                let title = t.title.clone();
                self.sidebar_data.menu.modal = Some(Modal::Rename(t, title));
            }
            Command::Delete(t) => {
                let t = ready_target(t)?;
                self.can_change_session(&t)?;
                self.sidebar_data.menu.modal = Some(Modal::Delete(t, false));
            }
            Command::Choose(t) => {
                self.sidebar_data.menu.modal = Some(Modal::Choose(t, String::new()))
            }
            Command::Reveal(path) => crate::files::open_in_system(&path, true)?,
            Command::Beside(t) => {
                let t = ready_target(t)?;
                self.open_pane_file(
                    &t.workspace_path,
                    t.session_file.clone(),
                    t.title,
                    self.workspace.layout.active,
                    Some(crate::split::Side::Right),
                )?;
                if let Some(i) = self.selected
                    && self.chats[i].file.as_ref() == Some(&t.session_file)
                    && self.chats[i].worker.is_none()
                {
                    self.chats[i].preview_parent = self
                        .sidebar_data
                        .projects
                        .get(&t.workspace_path)
                        .and_then(|tree| tree.preview_parent(&t.session_file))
                        .map(Path::to_owned);
                }
            }
            Command::Fork(t, from) => {
                let t = ready_target(t)?;
                self.can_change_session(&t)?;
                ensure!(
                    !self
                        .chats
                        .iter()
                        .any(|c| c.file.as_ref() == Some(&t.session_file)
                            && (c.busy || c.navigating())),
                    "Stop the active turn before forking"
                );
                self.open_pane_file(
                    &t.workspace_path,
                    t.session_file.clone(),
                    t.title,
                    self.workspace.layout.active,
                    None,
                )?;
                let i = self.selected.context("No selected session")?;
                if let Some(id) = from {
                    self.apply_message_action(i, crate::message_actions::Action::Fork(id), ctx)?;
                } else {
                    self.command(json!({"type":"clone"}), ctx)?;
                }
            }
        }
        Ok(())
    }
    fn rename_sidebar_session(
        &mut self,
        target: &Pin,
        title: &str,
        ctx: &egui::Context,
    ) -> Result<()> {
        let name = title.trim();
        ensure!(!name.is_empty(), "Enter a session name");
        self.can_change_session(target)?;
        check_target(target)?;
        if let Some(c) = self
            .chats
            .iter_mut()
            .find(|c| c.file.as_ref() == Some(&target.session_file) && c.worker.is_some())
        {
            ensure!(!c.navigating(), "A session change is in progress");
            c.command(
                json!({"type":"set_session_name","name":name}),
                &self.paths,
                ctx,
            )?;
        } else {
            let (tx, rx) = mpsc::channel();
            let target = target.clone();
            let name = name.to_owned();
            let wake = ctx.clone();
            self.sidebar_data.menu.renames.push(rx);
            thread::spawn(move || {
                let result = rename_on_disk(&target, &name);
                let _ = tx.send((target.workspace_path, result));
                wake.request_repaint();
            });
        }
        Ok(())
    }
    fn delete_sidebar_session(&mut self, target: &Pin) -> Result<()> {
        self.can_change_session(target)?;
        check_target(target)?;
        let ids: Vec<_> = self
            .chats
            .iter()
            .enumerate()
            .filter(|(_, c)| c.file.as_ref() == Some(&target.session_file))
            .map(|(i, _)| i)
            .collect();
        for &i in &ids {
            if let Some(w) = &mut self.chats[i].worker {
                w.stop_and_wait()?;
            }
        }
        check_target(target)?;
        fs::remove_file(&target.session_file)?;
        for i in ids {
            let generation = self.chats[i].generation.wrapping_add(1);
            self.chats[i] = Chat::new(target.workspace_path.clone(), None, "New session".into());
            self.chats[i].generation = generation;
        }
        if let Some(groups) = self.sidebar_data.live.get_mut(&target.workspace_path) {
            groups.remove(&target.session_file);
        }
        self.session_index_changed(&target.workspace_path);
        self.config = pins::forget(&self.paths.config(), &target.session_file)?;
        self.sidebar_data.pins = pins::read(&self.config);
        Ok(())
    }
    pub(crate) fn sidebar_dialogs(&mut self, ctx: &egui::Context) {
        let mut renamed = Vec::new();
        self.sidebar_data
            .menu
            .renames
            .retain(|rx| match rx.try_recv() {
                Ok(r) => {
                    renamed.push(r);
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(_) => false,
            });
        for (root, result) in renamed {
            match result {
                Ok(()) => self.session_index_changed(&root),
                Err(e) => self.error = e.to_string(),
            }
        }

        let Some(mut modal) = self.sidebar_data.menu.modal.take() else {
            return;
        };
        let l = self.lang;
        let label = match &modal {
            Modal::Rename(_, _) => l.t("Rename session", "重命名会话", "Переименовать сеанс"),
            Modal::Delete(_, _) => l.t("Delete session", "删除会话", "Удалить сеанс"),
            Modal::Choose(_, _) => l.t(
                "Choose a message to fork from",
                "选择派生起点",
                "Выбрать сообщение",
            ),
        };
        let mut accept = false;
        let mut cancel = false;
        let mut fork = None;
        let modal_response = egui::Modal::new(egui::Id::new("sidebar-action")).show(ctx, |ui| {
            ui.set_min_width(320.);
            ui.heading(label);
            match &mut modal {
                Modal::Rename(_, text) => {
                    let response = ui.text_edit_singleline(text);
                    if response.gained_focus() {
                        let mut state =
                            egui::TextEdit::load_state(ctx, response.id).unwrap_or_default();
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(text.chars().count()),
                            )));
                        egui::TextEdit::store_state(ctx, response.id, state);
                    }
                    if !ctx.memory(|m| m.focused().is_some_and(|id| id == response.id))
                        && !response.lost_focus()
                    {
                        response.request_focus();
                    }
                    accept =
                        ui.input(|i| i.key_pressed(egui::Key::Enter)) && !text.trim().is_empty();
                }
                Modal::Delete(t, remove_worktree) => {
                    ui.label(format!(
                        "{} “{}”?",
                        l.t("Delete conversation", "删除会话", "Удалить сеанс"),
                        t.title
                    ));
                    if let Some(name) =
                        self.last_session_worktree(&t.workspace_path, &t.session_file)
                    {
                        ui.checkbox(
                            remove_worktree,
                            format!(
                                "{} {name}",
                                l.t(
                                    "Also remove the empty worktree",
                                    "同时移除空工作树",
                                    "Также удалить пустое рабочее дерево"
                                )
                            ),
                        );
                    }
                }
                Modal::Choose(t, q) => {
                    ui.text_edit_singleline(q);
                    let q = q.trim().to_lowercase();
                    if let Some(Ok(points)) = self.sidebar_data.menu.points(t, &self.chats, ctx) {
                        egui::ScrollArea::vertical()
                            .max_height(330.)
                            .show(ui, |ui| {
                                for (id, text) in points
                                    .iter()
                                    .rev()
                                    .filter(|(_, v)| v.to_lowercase().contains(&q))
                                {
                                    if ui.button(text).clicked() {
                                        fork = Some(Command::Fork(t.clone(), Some(id.clone())));
                                    }
                                }
                            });
                    }
                }
            }
            ui.horizontal(|ui| {
                cancel = ui.button(l.t("Cancel", "取消", "Отмена")).clicked();
                match &modal {
                    Modal::Rename(_, s) => {
                        accept |= ui
                            .add_enabled(
                                !s.trim().is_empty(),
                                egui::Button::new(l.t("Save", "保存", "Сохранить")),
                            )
                            .clicked();
                    }
                    Modal::Delete(_, _) => {
                        accept = ui.button(l.t("Delete", "删除", "Удалить")).clicked();
                    }
                    _ => {}
                }
            });
        });
        if let Some(cmd) = fork {
            attempt!(self, self.sidebar_menu_command(cmd, ctx));
            return;
        }
        if accept {
            let result = match &modal {
                Modal::Rename(t, s) => self.rename_sidebar_session(t, s, ctx),
                Modal::Delete(t, remove_worktree) => self.delete_sidebar_session(t).map(|_| {
                    if *remove_worktree
                        && let Err(e) = self.remove_empty_worktree(&t.workspace_path, ctx)
                    {
                        self.error = e.to_string();
                    }
                }),
                _ => Ok(()),
            };
            if let Err(e) = result {
                self.error = e.to_string();
                self.sidebar_data.menu.modal = Some(modal);
            }
        } else if !cancel && !modal_response.should_close() {
            self.sidebar_data.menu.modal = Some(modal);
        }
    }
}
