use super::{Operation, Spec, Status, Task, log};
use crate::{
    app::{App, Lang},
    conversation::Chat,
    terminal::{Terminal, profiles::ShellProfile},
};
use eframe::egui::{self, RichText, Ui};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

type Key = (u64, String);
const INTERVAL: Duration = Duration::from_millis(2500);

#[derive(Default)]
pub(crate) struct Panel {
    pub(crate) catalogs: HashMap<PathBuf, Arc<[Spec]>>,
    expanded: Option<Key>,
    preview: Option<String>,
    reading: Option<mpsc::Receiver<String>>,
    next: Option<Instant>,
    next_logs: Option<Instant>,
}

impl Panel {
    fn inspect_log(&mut self, path: Option<PathBuf>, ctx: &egui::Context) {
        let Some(path) = path else { return };
        if self.reading.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.reading = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Ok(text) = log::preview(&path) {
                let _ = tx.send(text);
            }
            drop(tx);
            ctx.request_repaint();
        });
    }

    fn collect(&mut self) {
        if let Some(rx) = &self.reading {
            match rx.try_recv() {
                Ok(text) => {
                    self.preview = Some(text);
                    self.reading = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.reading = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
}

impl Task {
    pub(crate) fn profile(&self) -> ShellProfile {
        let command = self
            .command
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let name = if command.chars().count() > 26 {
            format!("{}…", command.chars().take(26).collect::<String>())
        } else {
            command
        };
        ShellProfile {
            id: format!("bg:{}", self.id),
            name,
            path: self.path.clone().unwrap_or_default(),
            args: vec![],
            kind: "background-task",
            pi_default: false,
        }
    }

    pub(super) fn label(&self, lang: Lang) -> String {
        match self.status {
            Status::Running => lang.t("Running", "运行中", "Выполняется"),
            Status::Killed => lang.t("Stopped", "已停止", "Остановлена"),
            Status::Failed => lang.t("Failed", "失败", "Ошибка"),
            Status::TimedOut => lang.t("Timed out", "已超时", "Время истекло"),
            Status::Exited => {
                let label = lang.t("Exited", "已退出", "Завершена");
                return self
                    .exit
                    .map_or_else(|| label.to_owned(), |code| format!("{label} ({code})"));
            }
        }
        .into()
    }
}

fn active(chat: &Chat) -> bool {
    let jobs = &chat.background_jobs;
    !jobs.items.is_empty()
        || chat.status.keys().any(|key| jobs.status_key(key))
        || jobs.specs.iter().any(|s| {
            s.commands.iter().any(|name| {
                chat.commands
                    .iter()
                    .any(|c| c.trim_start_matches('/') == name.trim_start_matches('/'))
            }) || chat.tools["all"].as_array().is_some_and(|tools| {
                tools
                    .iter()
                    .any(|tool| s.tools.iter().any(|t| tool["name"].as_str() == Some(t)))
            })
        })
}

fn mark(_ui: &Ui, _response: &egui::Response, _label: &str) {
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(_ui, _response, _label);
}

enum Action {
    Expand,
    Terminal,
    Stop,
    File,
    Session,
}

fn row(
    ui: &mut Ui,
    lang: Lang,
    task: &Task,
    chat: &Chat,
    other: bool,
    expanded: bool,
    preview: Option<&str>,
) -> Option<Action> {
    let colors = crate::theme::current(ui.ctx());
    let status_color = match task.status {
        Status::Running => colors.accent,
        Status::Failed | Status::TimedOut => ui.visuals().error_fg_color,
        _ => colors.muted,
    };
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(task.label(lang))
                .size(12.)
                .color(crate::theme::mix(status_color, colors.ink, 0.25)),
        );
        let arrow = if expanded { "▾" } else { "▸" };
        let response = ui
            .add(
                egui::Button::new(RichText::new(format!("{arrow}  {}", task.command)).monospace())
                    .frame(false)
                    .truncate(),
            )
            .on_hover_text(&task.command);
        mark(ui, &response, &format!("Background job {}", task.id));
        if response.clicked() {
            action = Some(Action::Expand);
        }
    });
    let elapsed_ms = if task.running() {
        chrono::Utc::now().timestamp_millis()
    } else {
        task.updated
    };
    let elapsed = (elapsed_ms.saturating_sub(task.created) / 1000).max(0);
    let mut detail = format!("{}  ·  {}s", task.id, elapsed);
    if let Some(cap) = task.timeout {
        detail.push_str(&format!(" / {cap}s"));
    }
    if task.lines > 0 {
        detail.push_str(&format!(
            "  ·  {} {}",
            task.lines,
            lang.t(if task.lines == 1 { "line" } else { "lines" }, "行", "стр.")
        ));
    }
    ui.add(egui::Label::new(RichText::new(detail).size(12.).color(colors.muted)).truncate());
    if other && ui.link(&chat.title).clicked() {
        action = Some(Action::Session);
    }
    ui.horizontal_wrapped(|ui| {
        let response = ui.add(
            egui::Button::new(lang.t("Open in terminal", "在终端查看", "В терминале"))
                .small()
                .fill(colors.active),
        );
        mark(
            ui,
            &response,
            &format!("Open background terminal {}", task.id),
        );
        if response.clicked() {
            action = Some(Action::Terminal);
        }
        if expanded
            && ui
                .small_button(lang.t("Copy command", "复制命令", "Копировать команду"))
                .clicked()
        {
            ui.ctx().copy_text(task.command.clone());
        }
        if expanded
            && task.path.is_some()
            && ui
                .small_button(lang.t("Open log file", "打开日志文件", "Открыть лог"))
                .clicked()
        {
            action = Some(Action::File);
        }
        if task.running()
            && chat.worker.is_some()
            && chat
                .background_jobs
                .specs
                .iter()
                .any(|s| s.id == task.adapter && s.kill.is_some())
        {
            let waiting = chat
                .background_jobs
                .pending
                .values()
                .any(|(id, op)| *id == task.id && *op == Operation::Stop);
            let text = if waiting {
                lang.t("Stopping…", "正在停止…", "Остановка…")
            } else {
                lang.t("Stop", "停止", "Остановить")
            };
            let response = ui.add_enabled(
                !waiting,
                egui::Button::new(RichText::new(text).color(crate::theme::mix(
                    ui.visuals().error_fg_color,
                    colors.ink,
                    0.28,
                )))
                .small(),
            );
            mark(ui, &response, &format!("Stop background job {}", task.id));
            if response.clicked() {
                action = Some(Action::Stop);
            }
        }
    });
    if expanded {
        if !task.cwd.is_empty() {
            ui.add(egui::Label::new(RichText::new(&task.cwd).small().weak()).truncate())
                .on_hover_text(&task.cwd);
        }
        if !task.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &task.error);
        }
        let tail = preview
            .filter(|s| !s.is_empty())
            .unwrap_or(&task.tail)
            .trim_end();
        egui::Frame::new()
            .inner_margin(8)
            .corner_radius(4)
            .fill(colors.code)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if tail.is_empty() {
                    ui.weak(lang.t("No output yet", "暂无输出", "Вывода пока нет"));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("job-output", &task.id))
                        .max_height(110.)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(tail).monospace().small()).wrap(),
                            );
                        });
                }
            });
    }
    action
}

impl App {
    fn job_log_path(&self, path: Option<&Path>) -> Option<PathBuf> {
        let path = path?;
        let runtime = crate::wsl::Runtime::configured(&self.config).ok().flatten();
        Some(runtime.map_or_else(|| path.to_owned(), |w| w.local_log(path)))
    }

    pub(crate) fn background_button(&mut self, ui: &mut Ui) {
        let selected = self.selected;
        let count = self
            .chats
            .iter()
            .flat_map(|c| c.background_jobs.items.values())
            .filter(|t| t.running())
            .count();
        if count == 0 && !selected.is_some_and(|i| active(&self.chats[i])) {
            return;
        }
        let lang = self.lang;
        let title = lang.t("Background commands", "后台命令", "Фоновые команды");
        let button = ui.small_button(if count > 0 {
            format!("{title}  {count}")
        } else {
            title.into()
        });
        mark(ui, &button, "Background commands");
        let mut picked = None;
        let popup = egui::Popup::from_toggle_button_response(&button)
            .align(egui::RectAlign::TOP_START)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .gap(4.)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(440_f32.min((ui.ctx().content_rect().width() - 36.).max(180.)));
                self.background_panel.collect();
                ui.label(RichText::new(title).size(15.).strong());
                ui.separator();
                let mut rows: Vec<_> = self
                    .chats
                    .iter()
                    .enumerate()
                    .flat_map(|(i, c)| {
                        c.background_jobs
                            .items
                            .values()
                            .filter(move |t| Some(i) == selected || t.running())
                            .map(move |task| (i, c, task))
                    })
                    .collect();
                rows.sort_by(|(i, _, a), (j, _, b)| {
                    (
                        Some(*i) != selected,
                        !a.running(),
                        std::cmp::Reverse(a.created),
                        &a.id,
                    )
                        .cmp(&(
                            Some(*j) != selected,
                            !b.running(),
                            std::cmp::Reverse(b.created),
                            &b.id,
                        ))
                });
                if rows.is_empty() {
                    ui.weak(lang.t(
                        "No background commands in this session",
                        "此会话还没有后台命令",
                        "В этом сеансе пока нет фоновых команд",
                    ));
                }
                let expanded_visible = rows.iter().any(|(_, c, t)| {
                    self.background_panel
                        .expanded
                        .as_ref()
                        .is_some_and(|(o, id)| *o == c.background_jobs.owner.0 && *id == t.id)
                });
                let room = (ui.ctx().content_rect().height() - 88.).clamp(90., 380.);
                let height =
                    (rows.len() as f32 * 90. + if expanded_visible { 125. } else { 0. }).min(room);
                egui::ScrollArea::vertical()
                    .max_height(room)
                    .min_scrolled_height(height)
                    .show(ui, |ui| {
                        let mut first_other = true;
                        for (i, chat, task) in rows {
                            let other = Some(i) != selected;
                            if other && first_other {
                                ui.small(lang.t(
                                    "Running in other sessions",
                                    "其他会话正在运行",
                                    "В других сеансах",
                                ));
                                first_other = false;
                            }
                            let expanded = self.background_panel.expanded.as_ref().is_some_and(
                                |(owner, id)| {
                                    *owner == chat.background_jobs.owner.0 && *id == task.id
                                },
                            );
                            ui.push_id((chat.background_jobs.owner.0, &task.id), |ui| {
                                if let Some(action) = row(
                                    ui,
                                    lang,
                                    task,
                                    chat,
                                    other,
                                    expanded,
                                    self.background_panel.preview.as_deref(),
                                ) {
                                    if matches!(action, Action::Terminal | Action::Session) {
                                        ui.close();
                                    }
                                    picked = Some((i, task.id.clone(), action));
                                }
                            });
                            ui.separator();
                        }
                    });
                for chat in &self.chats {
                    if let Some(error) = &chat.background_jobs.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                }
            });
        if popup.is_none() {
            self.background_panel.next = None;
            return;
        }
        let ctx = ui.ctx();
        if let Some((i, id, action)) = picked {
            let chat = &self.chats[i];
            let task = &chat.background_jobs.items[&id];
            let path = self.job_log_path(task.path.as_deref());
            let owner = chat.background_jobs.owner.0;
            match action {
                Action::Session => {
                    let root = chat.root.clone();
                    if self.project.as_ref() != Some(&root)
                        && let Err(e) = self.activate_project(&root, true)
                    {
                        self.error = e.to_string();
                        return;
                    }
                    self.select_chat(i);
                }
                Action::Expand => {
                    let key = (owner, id.clone());
                    let panel = &mut self.background_panel;
                    panel.preview = None;
                    panel.reading = None;
                    if panel.expanded.as_ref() == Some(&key) {
                        panel.expanded = None;
                    } else {
                        panel.expanded = Some(key);
                        panel.inspect_log(path, ctx);
                        let c = &mut self.chats[i];
                        c.background_jobs
                            .request(c.worker.as_mut(), &id, Operation::Inspect);
                    }
                }
                Action::Stop => {
                    let c = &mut self.chats[i];
                    c.background_jobs.error = None;
                    c.background_jobs
                        .request(c.worker.as_mut(), &id, Operation::Stop);
                }
                Action::File => {
                    if let Some(path) = path
                        && let Err(e) = log::open_in_system(&path)
                    {
                        self.chats[i].background_jobs.error = Some(e.to_string());
                    }
                }
                Action::Terminal => {
                    let existing = self.terminals.iter().enumerate().find_map(|(t, panes)| {
                        panes
                            .iter()
                            .position(|pane| {
                                pane.follower
                                    .as_ref()
                                    .is_some_and(|f| f.owner == owner && f.id == id)
                            })
                            .map(|p| (t, p))
                    });
                    if let Some((t, p)) = existing {
                        self.term_tab = t;
                        self.term_pane = p;
                        for (n, pane) in self.terminals[t].iter_mut().enumerate() {
                            pane.active_in_tab = n == p;
                        }
                    } else {
                        match Terminal::job_log(owner, task, path, lang, ctx) {
                            Ok(pane) => {
                                self.terminals.push(vec![pane]);
                                self.term_tab = self.terminals.len() - 1;
                                self.term_pane = 0;
                            }
                            Err(e) => {
                                self.chats[i].background_jobs.error = Some(e.to_string());
                                return;
                            }
                        }
                    }
                    self.term_show = true;
                    self.focus_terminal(ctx);
                }
            }
        }
        if count > 0 {
            let now = Instant::now();
            let deadline = self.background_panel.next.get_or_insert(now);
            if now >= *deadline {
                *deadline = now + INTERVAL;
                for c in &mut self.chats {
                    if c.background_jobs.running() {
                        c.background_jobs.schedule();
                    }
                }
                let path = self
                    .background_panel
                    .expanded
                    .as_ref()
                    .and_then(|(owner, id)| {
                        self.chats
                            .iter()
                            .find(|c| c.background_jobs.owner.0 == *owner)?
                            .background_jobs
                            .items
                            .get(id)?
                            .path
                            .as_deref()
                    });
                self.background_panel
                    .inspect_log(self.job_log_path(path), ctx);
            }
            ctx.request_repaint_after(
                self.background_panel
                    .next
                    .unwrap()
                    .saturating_duration_since(now),
            );
        }
    }

    pub(crate) fn sync_job_terminals(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let poll = self.background_panel.next_logs.is_none_or(|due| due <= now);
        let mut running = false;
        for follower in self
            .terminals
            .iter_mut()
            .flatten()
            .filter_map(|t| t.follower.as_mut())
        {
            let chat = self
                .chats
                .iter_mut()
                .find(|c| c.background_jobs.owner.0 == follower.owner);
            let Some(chat) = chat else {
                follower.sync(None);
                continue;
            };
            let current = chat.background_jobs.items.get(&follower.id);
            let active = current.is_some_and(Task::running);
            follower.sync(current);
            running |= active;
            if active && poll {
                chat.background_jobs.request(
                    chat.worker.as_mut(),
                    &follower.id,
                    Operation::Inspect,
                );
            }
        }
        if running {
            if poll {
                self.background_panel.next_logs = Some(now + INTERVAL);
            }
            ctx.request_repaint_after(
                self.background_panel
                    .next_logs
                    .unwrap()
                    .saturating_duration_since(now),
            );
        } else {
            self.background_panel.next_logs = None;
        }
    }
}
