use crate::{
    app::App,
    branches::{Action, Outcome, Repository, Status, Switch},
};
use eframe::egui::{self, Context};
use std::path::PathBuf;

#[derive(Default)]
pub struct BranchPanel {
    pub status: Option<Status>,
    pub data: Option<Repository>,
    pub open: bool,
    pub loading: bool,
    filter: String,
    worktree_name: String,
    base: String,
    origin: bool,
    pr: String,
    confirm: Option<Action>,
    message: String,
}
impl App {
    pub fn show_branches(&mut self) {
        if self.project.is_none() {
            return;
        }
        self.branch_panel.open = true;
        self.branch_panel.message.clear();
        self.git_action(Action::Load);
    }
    pub fn branch_response(
        &mut self,
        root: &std::path::Path,
        result: anyhow::Result<(Outcome, Repository)>,
    ) {
        if self.project.as_deref() != Some(root) {
            return;
        }
        self.branch_panel.loading = false;
        match result {
            Ok((out, data)) => {
                self.branch_panel.status = Some(data.status.clone());
                self.branch_panel.data = Some(data);
                if let Outcome::Conflict(mut request, paths) = out {
                    request.stash = true;
                    self.branch_panel.message = format!(
                        "{}\n{}",
                        self.lang.t(
                            "These local files would be overwritten. Stash and switch?",
                            "以下本地文件会被覆盖。要暂存到 stash 再切换吗？",
                            "Сохранить изменения и переключиться?"
                        ),
                        paths.join("\n")
                    );
                    self.branch_panel.confirm = Some(Action::Switch(request));
                } else {
                    self.branch_panel.message.clear();
                    if self.dock.shows(crate::app::Dock::Review) {
                        if let Err(e) = self.refresh_dock(crate::app::Dock::Review) {
                            self.error = e.to_string();
                        }
                    }
                }
            }
            Err(e) => self.branch_panel.message = format!("{e:#}"),
        }
    }
    pub fn branch_dialog(&mut self, ctx: &Context) {
        if !self.branch_panel.open {
            return;
        }
        let l = self.lang;
        let mut open = true;
        let mut request = None;
        let mut project: Option<PathBuf> = None;
        let mut confirmed = false;
        let here = self.project.as_deref();
        let running = self
            .chats
            .iter()
            .any(|c| Some(c.root.as_path()) == here && c.busy);
        let panel = &mut self.branch_panel;
        egui::Window::new(l.t(
            "Branches and worktrees",
            "分支与工作树",
            "Ветки и рабочие деревья",
        ))
        .open(&mut open)
        .min_width(410.)
        .show(ctx, |ui| {
            if !panel.message.is_empty() {
                ui.label(&panel.message);
            }
            if panel.confirm.is_some() {
                if let Some(Action::Remove { force, .. }) = panel.confirm.as_mut() {
                    ui.checkbox(
                        force,
                        l.t(
                            "Also discard uncommitted files",
                            "同时丢弃未提交文件",
                            "Удалить незакоммиченные файлы",
                        ),
                    );
                }
                ui.horizontal(|ui| {
                    if ui.button(l.t("Continue", "继续", "Продолжить")).clicked() {
                        request = panel.confirm.take();
                        confirmed = true;
                    }
                    if ui.button(l.t("Cancel", "取消", "Отмена")).clicked() {
                        panel.confirm = None;
                        panel.message.clear();
                    }
                });
                return;
            }
            if panel.loading {
                ui.spinner();
                return;
            }
            if ui
                .small_button(l.t("Refresh", "刷新", "Обновить"))
                .clicked()
            {
                request = Some(Action::Load);
            }
            let Some(data) = panel.data.as_ref() else {
                return;
            };
            if let Some(stash) = &data.stash {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&stash.message);
                    if ui
                        .small_button(l.t(
                            "Restore local changes",
                            "恢复改动",
                            "Восстановить изменения",
                        ))
                        .clicked()
                    {
                        request = Some(Action::Restore(stash.clone()));
                    }
                });
            }
            ui.separator();
            ui.add(egui::TextEdit::singleline(&mut panel.filter).hint_text(l.t(
                "Find or create a branch",
                "搜索或新建分支",
                "Найти или создать ветку",
            )));
            let query = panel.filter.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .id_salt("branch-list")
                .max_height(175.)
                .show(ui, |ui| {
                    for b in &data.branches {
                        if !b.name.to_lowercase().contains(&query) {
                            continue;
                        }
                        let title = format!(
                            "{} {}",
                            if b.current {
                                "●"
                            } else if b.remote {
                                "↗"
                            } else {
                                "⑂"
                            },
                            b.name
                        );
                        let mut button = ui.add_enabled(
                            !b.current && b.other_tree.is_none(),
                            egui::Button::new(title).frame(false),
                        );
                        if let Some(path) = &b.other_tree {
                            button = button.on_hover_text(path.display().to_string());
                        }
                        if button.clicked() {
                            request = Some(Action::Switch(Switch {
                                name: b.name.clone(),
                                remote: b.remote,
                                create: false,
                                stash: false,
                            }));
                        }
                    }
                });
            let name = panel.filter.trim();
            if !name.is_empty()
                && !data.branches.iter().any(|b| !b.remote && b.name == name)
                && ui
                    .button(format!(
                        "{} {name}",
                        l.t("Create branch", "新建分支", "Создать ветку")
                    ))
                    .clicked()
            {
                request = Some(Action::Switch(Switch {
                    name: name.into(),
                    remote: false,
                    create: true,
                    stash: false,
                }));
            }
            ui.separator();
            ui.strong(l.t("Worktrees", "工作树", "Рабочие деревья"));
            egui::ScrollArea::vertical()
                .id_salt("tree-list")
                .max_height(140.)
                .show(ui, |ui| {
                    for t in &data.trees {
                        let is_here = here.is_some_and(|p| p.starts_with(&t.path));
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !is_here,
                                    egui::Button::new(t.path.display().to_string()).frame(false),
                                )
                                .on_hover_text(&t.branch)
                                .clicked()
                            {
                                project = Some(t.path.clone());
                            }
                            if !is_here && !t.main && !t.locked && ui.small_button("×").clicked() {
                                request = Some(Action::Remove {
                                    path: t.path.clone(),
                                    force: false,
                                });
                            }
                        });
                    }
                });
            ui.collapsing(
                l.t("Create worktree", "创建工作树", "Создать рабочее дерево"),
                |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut panel.worktree_name).hint_text(l.t(
                            "Branch name",
                            "分支名",
                            "Название ветки",
                        )),
                    );
                    ui.add(egui::TextEdit::singleline(&mut panel.base).hint_text(l.t(
                        "Base branch or commit (default HEAD)",
                        "基准分支或提交（默认 HEAD）",
                        "Ветка или коммит (HEAD по умолчанию)",
                    )));
                    ui.checkbox(
                        &mut panel.origin,
                        l.t(
                            "Fetch base from origin",
                            "从 origin 获取基准",
                            "Загрузить из origin",
                        ),
                    );
                    ui.add(egui::TextEdit::singleline(&mut panel.pr).hint_text(l.t(
                        "GitHub pull request number (optional)",
                        "GitHub PR 编号（可选）",
                        "Номер GitHub PR (необязательно)",
                    )));
                    if ui
                        .add_enabled(
                            !panel.worktree_name.trim().is_empty(),
                            egui::Button::new(l.t(
                                "Create worktree",
                                "创建工作树",
                                "Создать рабочее дерево",
                            )),
                        )
                        .clicked()
                    {
                        let pr = if panel.pr.trim().is_empty() {
                            None
                        } else {
                            match panel.pr.trim().parse::<u32>() {
                                Ok(n) if n > 0 => Some(n),
                                _ => {
                                    panel.message = l
                                        .t(
                                            "Enter a positive PR number",
                                            "请输入正整数 PR 编号",
                                            "Введите номер PR",
                                        )
                                        .into();
                                    return;
                                }
                            }
                        };
                        request = Some(Action::Add {
                            branch: panel.worktree_name.clone(),
                            base: panel.base.clone(),
                            origin: panel.origin,
                            pr,
                        });
                    }
                },
            );
        });
        panel.open = open;
        if let Some(target) = project {
            panel.open = false;
            if let Err(e) = self.open_project(&target, true) {
                self.error = e.to_string();
            }
            return;
        }
        if let Some(action) = request {
            if !confirmed
                && (matches!(action, Action::Remove { .. })
                    || running && matches!(action, Action::Switch(_) | Action::Restore(_)))
            {
                panel.message = match &action {
                    Action::Remove { path, .. } => format!(
                        "{} {}",
                        l.t(
                            "Remove this worktree?",
                            "移除此工作树？",
                            "Удалить рабочее дерево?"
                        ),
                        path.display()
                    ),
                    _ => l
                        .t(
                            "A session is working in this project. Change its working tree?",
                            "项目里有运行中的会话。现在更改工作树？",
                            "В проекте работает сеанс. Изменить рабочее дерево?",
                        )
                        .into(),
                };
                panel.confirm = Some(action);
            } else {
                self.git_action(action);
            }
        }
    }
}
