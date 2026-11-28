//! Repository pull requests and issues, with editable handoffs to the active Pi workspace.
mod api;
mod item;
pub(crate) use api::linked_pr;

use crate::{
    app::{App, Dock, Lang},
    branches,
    latest::Latest,
};
use anyhow::{Context, Result};
use api::Filter;
use eframe::egui::{self, Ui};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

enum Request {
    List(Filter),
    Detail(u32),
}
enum Data {
    List(String, Value),
    Detail(Value),
}
#[derive(Default)]
pub(crate) struct Panel {
    filter: Filter,
    search_input: String,
    search_at: Option<Instant>,
    repo: String,
    rows: Vec<Value>,
    current: Option<Value>,
    focused: Option<u32>,
    loaded: bool,
    error: String,
    loader: Option<Latest<(PathBuf, Request, bool), Data>>,
    pending: Option<Receiver<Result<(PathBuf, String)>>>,
    show_passed: bool,
    hide_comments: bool,
}

fn control(ui: &Ui, response: &egui::Response, label: &str) -> bool {
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, response, label);
    let _ = (ui, label);
    response.clicked()
}
fn button(ui: &mut Ui, caption: &str, id: &str) -> bool {
    let response = ui.button(caption);
    control(ui, &response, id)
}
fn tab<T: PartialEq>(ui: &mut Ui, value: &mut T, choice: T, caption: &str, id: &str) -> bool {
    let response = ui.selectable_value(value, choice, caption);
    control(ui, &response, id);
    response.changed()
}
impl Panel {
    fn load(&mut self, ui: &Ui, root: &Path, query: Request, force: bool) {
        self.error.clear();
        let worker = self.loader.get_or_insert_with(|| {
            Latest::start(
                ui.ctx(),
                |(root, request, force): (PathBuf, Request, bool), _| match request {
                    Request::List(filter) => {
                        api::list(&root, &filter, force).map(|(repo, data)| Data::List(repo, data))
                    }
                    Request::Detail(n) => api::detail(&root, n, force).map(Data::Detail),
                },
            )
        });
        if let Err(e) = worker.submit((root.to_owned(), query, force)) {
            self.error = e.to_string();
        }
        self.loaded = true;
    }
    fn observe(&mut self) {
        let Some(result) = self.loader.as_ref().and_then(Latest::take) else {
            return;
        };
        self.loader = None;
        match result {
            Ok(Data::List(repo, Value::Array(rows))) => {
                self.repo = repo;
                self.rows = rows;
            }
            Ok(Data::Detail(value)) => {
                self.current = Some(value);
            }
            Ok(_) => self.error = "Unexpected GitHub search response".to_owned(),
            Err(e) => self.error = format!("{e:#}"),
        }
    }
    fn back(&mut self) {
        self.current = None;
        self.focused = None;
        self.loader = None;
        self.error.clear();
        self.show_passed = false;
        self.hide_comments = false;
        if self.rows.is_empty() {
            self.loaded = false;
        }
    }
    fn display(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        l: Lang,
        markdown: &mut egui_commonmark::CommonMarkCache,
    ) -> Option<item::Handoff> {
        self.observe();
        if let Some(n) = self.focused.take() {
            self.load(ui, root, Request::Detail(n), false);
        } else if !self.loaded {
            self.load(ui, root, Request::List(self.filter.clone()), false);
        }
        if self.current.is_some() {
            if button(
                ui,
                l.t("Back to list", "返回列表", "К списку"),
                "GitHub back",
            ) || (!ui.ctx().wants_keyboard_input()
                && ui.input(|i| i.key_pressed(egui::Key::Escape)))
            {
                self.back();
                return None;
            }
            if !self.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &self.error);
            }
            if self.loader.is_some() {
                ui.weak(l.t("Loading details…", "正在加载详情…", "Загрузка…"));
            }
            let row = self.current.as_ref().unwrap();
            let action = egui::ScrollArea::vertical()
                .id_salt(("github-detail", &row["number"].as_u64()))
                .show(ui, |ui| {
                    item::detail(
                        ui,
                        markdown,
                        l,
                        row,
                        self.filter.issues,
                        &mut self.show_passed,
                        &mut self.hide_comments,
                        self.pending.is_none(),
                    )
                })
                .inner;
            return action;
        }
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            changed |= tab(
                ui,
                &mut self.filter.issues,
                false,
                l.t("Pull requests", "拉取请求", "Запросы на слияние"),
                "GitHub pull requests",
            );
            changed |= tab(
                ui,
                &mut self.filter.issues,
                true,
                l.t("Issues", "议题", "Задачи"),
                "GitHub issues",
            );
            if button(ui, l.t("Refresh", "刷新", "Обновить"), "GitHub refresh") {
                self.load(ui, root, Request::List(self.filter.clone()), true);
            }
        });
        if !self.repo.is_empty() {
            ui.weak(&self.repo);
        }
        ui.horizontal_wrapped(|ui| {
            for (i, name) in [
                l.t("Open", "开放", "Открытые"),
                l.t("Closed", "已关闭", "Закрытые"),
                l.t("All", "全部", "Все"),
            ]
            .into_iter()
            .enumerate()
            {
                changed |= tab(
                    ui,
                    &mut self.filter.state,
                    i,
                    name,
                    &format!("GitHub state {i}"),
                );
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (i, name) in [
                l.t("Everyone", "所有人", "Все"),
                l.t("Involved", "我参与", "Участвую"),
                l.t("Authored", "我创建", "Автор"),
                l.t("Assigned", "分配给我", "Назначены"),
            ]
            .into_iter()
            .enumerate()
            {
                changed |= tab(
                    ui,
                    &mut self.filter.involvement,
                    i,
                    name,
                    &format!("GitHub involvement {i}"),
                );
            }
        });
        let input = ui.add(
            egui::TextEdit::singleline(&mut self.search_input)
                .desired_width(f32::INFINITY)
                .hint_text(l.t("Search GitHub…", "搜索 GitHub…", "Поиск GitHub…")),
        );
        control(ui, &input, "GitHub search");
        if input.changed() {
            self.search_at = Some(Instant::now() + Duration::from_millis(240));
        }
        if let Some(at) = self.search_at {
            if at <= Instant::now() {
                self.search_at = None;
                self.filter.search = self.search_input.trim().to_owned();
                changed = true;
            } else {
                ui.ctx()
                    .request_repaint_after(at.saturating_duration_since(Instant::now()));
            }
        }
        if changed {
            self.rows.clear();
            self.load(ui, root, Request::List(self.filter.clone()), false);
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        } else if self.loader.is_some() {
            ui.weak(l.t("Loading…", "正在加载…", "Загрузка…"));
        } else if self.rows.is_empty() {
            ui.weak(l.t("No matching items", "没有匹配的条目", "Ничего не найдено"));
        }
        let mut selected = None;
        egui::ScrollArea::vertical()
            .id_salt(("github-list", self.filter.issues))
            .show(ui, |ui| {
                for (index, row) in self.rows.iter().enumerate() {
                    let title = row["title"].as_str().unwrap_or_default();
                    let number = row["number"].as_u64().unwrap_or_default();
                    let r = ui.selectable_label(
                        false,
                        egui::RichText::new(format!("#{number}  {title}")).strong(),
                    );
                    if control(ui, &r, &format!("GitHub item {number}")) {
                        selected = Some(index);
                    }
                    ui.small(item::metadata(row));
                    ui.separator();
                }
            });
        if let Some(index) = selected {
            let row = self.rows[index].clone();
            if !self.filter.issues
                && let Some(n) = row["number"].as_u64()
            {
                self.load(ui, root, Request::Detail(n as u32), false);
            }
            self.current = Some(row);
        }
        None
    }
}

impl App {
    pub(crate) fn show_github_pr(&mut self, number: u32) -> Result<()> {
        self.open_dock(Dock::Github)?;
        self.github.back();
        if self.github.filter.issues {
            self.github.rows.clear();
        }
        self.github.filter.issues = false;
        self.github.focused = Some(number);
        Ok(())
    }
    pub(crate) fn poll_github_handoff(&mut self) {
        let result = self
            .github
            .pending
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(value) => Some(value),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Git worktree worker stopped")))
                }
                Err(_) => None,
            });
        if let Some(result) = result {
            self.github.pending = None;
            if let Err(error) = result.and_then(|(path, prompt)| {
                self.open_project(&path, true)?;
                self.prefill_github(prompt)
            }) {
                self.github.error = error.to_string();
                self.error = error.to_string();
            }
        }
    }
    fn prefill_github(&mut self, prompt: String) -> Result<()> {
        if self.selected.is_none() {
            self.new_chat()?;
        }
        let index = self.selected.context("No active Pi session")?;
        self.chats[index].draft = prompt;
        self.editor_focus = true;
        Ok(())
    }
    pub(crate) fn github_ui(&mut self, ui: &mut Ui) {
        let Some(root) = self.project.clone() else {
            ui.label(
                self.lang
                    .t("Open a Git project", "打开 Git 项目", "Откройте Git-проект"),
            );
            return;
        };
        let Some(action) = self.github.display(ui, &root, self.lang, &mut self.md) else {
            return;
        };
        if action.worktree {
            let wake = ui.ctx().clone();
            let (tx, rx) = mpsc::channel();
            self.github.pending = Some(rx);
            std::thread::spawn(move || {
                let result = (|| {
                    branches::run(
                        &root,
                        branches::Action::Add {
                            branch: action.branch.clone(),
                            base: action.base,
                            origin: true,
                            pr: action.pr,
                        },
                    )?;
                    let tree = branches::trees(&root)?
                        .into_iter()
                        .find(|t| t.branch == action.branch)
                        .context("Cannot locate the new worktree")?;
                    Ok((tree.path, action.prompt))
                })();
                let _ = tx.send(result);
                wake.request_repaint();
            });
        } else if let Err(e) = self.prefill_github(action.prompt) {
            self.error = e.to_string();
        }
    }
}
