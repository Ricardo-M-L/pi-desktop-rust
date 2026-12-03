use super::*;
use eframe::egui::Ui;

macro_rules! mark {
    ($ui:expr, $response:expr, $label:expr) => {{
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget($ui, $response, $label);
        #[cfg(not(feature = "qa-input"))]
        let _ = $response;
    }};
}
enum Click {
    Enter(PathBuf, bool),
    Terminal(PathBuf),
    Folder(PathBuf),
    Session(usize),
    Remove(PathBuf),
    PullRequest(u32),
}

impl App {
    pub(crate) fn worktrees_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let l = self.lang;
        let Some(root) = self.project.clone() else {
            ui.weak(l.t(
                "Open a Git project to view worktrees",
                "打开 Git 项目以查看工作树",
                "Откройте репозиторий Git",
            ));
            return;
        };
        let panel = &mut self.worktrees;
        panel.read(&root, self.config.get("hiddenWorktrees"), ctx);
        let mut action = None;
        let mut change = None;
        let mut running: HashMap<&Path, Vec<usize>> = HashMap::new();
        for (id, chat) in self.chats.iter().enumerate().filter(|(_, c)| c.busy) {
            running.entry(&chat.root).or_default().push(id);
        }
        let busy = panel.pending.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.strong(l.t("Worktrees", "工作树", "Рабочие деревья"));
            let new = ui.add_enabled(!busy, egui::Button::new(l.t("New", "新建", "Создать")));
            mark!(ui, &new, "Worktrees New");
            if new.clicked() {
                panel.create = !panel.create;
                panel.focus_branch = panel.create;
            }
            if ui
                .small_button(l.t("Refresh", "刷新", "Обновить"))
                .clicked()
            {
                panel.next = None;
                ctx.request_repaint();
            }
            if panel.loading || busy {
                ui.spinner();
            }
        });
        if !panel.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &panel.error);
        }
        egui::ScrollArea::vertical()
            .id_salt("worktrees-scroll")
            .show(ui, |ui| {
                if panel.create {
                    ui.separator();
                    let label = ui.label(l.t("Branch name", "分支名", "Имя ветки"));
                    let r = ui
                        .text_edit_singleline(&mut panel.branch)
                        .labelled_by(label.id);
                    if std::mem::take(&mut panel.focus_branch) {
                        r.request_focus();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    mark!(ui, &r, "Worktree branch name");
                    ui.label(l.t("Base branch", "起始分支", "Базовая ветка"));
                    egui::ComboBox::from_id_salt("worktree-base")
                        .selected_text(if panel.base.is_empty() {
                            "HEAD"
                        } else {
                            &panel.base
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut panel.base, String::new(), "HEAD");
                            let Some(data) = &panel.data else { return };
                            egui::ScrollArea::vertical().max_height(220.).show_rows(
                                ui,
                                ui.spacing().interact_size.y,
                                data.repo.branches.len(),
                                |ui, rows| {
                                    for b in &data.repo.branches[rows] {
                                        if ui
                                            .selectable_label(panel.base == b.name, &b.name)
                                            .clicked()
                                        {
                                            panel.base = b.name.clone();
                                            ui.close();
                                        }
                                    }
                                },
                            );
                        });
                    ui.checkbox(
                        &mut panel.origin,
                        l.t("Start from origin", "从 origin 开始", "Начать с origin"),
                    );
                    let label = ui.label(l.t(
                        "Task prompt (optional)",
                        "任务提示（可选）",
                        "Задача (необязательно)",
                    ));
                    let prompt_id = ui.make_persistent_id("worktree-task-prompt");
                    let launch = ui.memory(|m| m.has_focus(prompt_id))
                        && ui.input_mut(|i| {
                            i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
                                || i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter)
                        });
                    let r = ui
                        .add(
                            egui::TextEdit::multiline(&mut panel.prompt)
                                .id(prompt_id)
                                .desired_rows(2),
                        )
                        .labelled_by(label.id);
                    mark!(ui, &r, "Worktree task prompt");
                    let create = ui.add_enabled(
                        !busy,
                        egui::Button::new(if panel.prompt.trim().is_empty() {
                            l.t("Create worktree", "创建工作树", "Создать рабочее дерево")
                        } else {
                            l.t(
                                "Launch background task",
                                "启动后台任务",
                                "Запустить фоновую задачу",
                            )
                        }),
                    );
                    mark!(ui, &create, "Worktrees Create");
                    if ui.button(l.t("Cancel", "取消", "Отмена")).clicked() {
                        panel.create = false;
                    }
                    if create.clicked() || ((enter || launch) && create.enabled()) {
                        change = Some(Change::Create {
                            branch: if panel.branch.trim().is_empty() {
                                branch_from_prompt(&panel.prompt)
                            } else {
                                panel.branch.trim().to_owned()
                            },
                            base: panel.base.clone(),
                            origin: panel.origin,
                            prompt: panel.prompt.trim().to_owned(),
                        });
                    }
                }
                let Some(data) = &panel.data else { return };
                let idle = |t: &Tree| {
                    !t.main
                        && !t.locked
                        && t.path != root
                        && !running.contains_key(t.path.as_path())
                        && data
                            .statuses
                            .get(&t.path)
                            .is_some_and(|s| s.dirty == 0 && s.ahead == 0)
                };
                let active_count = data.repo.trees.iter().filter(|t| idle(t)).count();
                if active_count > 0 {
                    let r = ui.add_enabled(
                        !busy,
                        egui::Button::new(format!(
                            "{} ({active_count})",
                            l.t(
                                "Clean idle worktrees",
                                "清理空闲工作树",
                                "Очистить свободные деревья"
                            )
                        )),
                    );
                    mark!(ui, &r, "Worktrees Clean idle");
                    if r.clicked() {
                        panel.confirm = Some(
                            data.repo
                                .trees
                                .iter()
                                .filter(|t| idle(t))
                                .map(|t| t.path.clone())
                                .collect(),
                        );
                        panel.bulk = true;
                    }
                }
                if let Some(paths) = &panel.confirm {
                    ui.separator();
                    if panel.bulk {
                        ui.label(format!(
                            "{} ({})",
                            l.t(
                                "Remove these clean, idle worktrees?",
                                "删除这些干净、空闲的工作树？",
                                "Удалить эти свободные деревья?"
                            ),
                            paths.len()
                        ));
                    } else {
                        ui.label(l.t(
                            "Remove this worktree and its local changes?",
                            "删除此工作树及其中的本地更改？",
                            "Удалить рабочее дерево и локальные изменения?",
                        ));
                        ui.monospace(paths[0].display().to_string());
                    }
                    if std::mem::take(&mut panel.reveal_confirmation) {
                        ui.scroll_to_cursor(Some(egui::Align::Center));
                    }
                    let mut cancelled = false;
                    ui.horizontal(|ui| {
                        let cancel = ui.button(l.t("Cancel", "取消", "Отмена"));
                        mark!(ui, &cancel, "Worktrees Cancel removal");
                        cancelled = cancel.clicked();
                        let r = ui.add_enabled(
                            !busy,
                            egui::Button::new(l.t(
                                "Confirm removal",
                                "确认删除",
                                "Подтвердить удаление",
                            )),
                        );
                        mark!(ui, &r, "Worktrees Confirm removal");
                        if r.clicked() {
                            let targets = paths
                                .iter()
                                .filter(|p| {
                                    !running.contains_key(p.as_path())
                                        && (!panel.bulk || **p != root)
                                })
                                .cloned()
                                .collect::<Vec<_>>();
                            if !targets.is_empty() {
                                change = Some(Change::Remove {
                                    paths: targets,
                                    bulk: panel.bulk,
                                });
                            } else {
                                panel.error = l
                                    .t(
                                        "Worktree has a running session",
                                        "工作树中有运行的会话",
                                        "В дереве есть активный сеанс",
                                    )
                                    .into();
                            }
                            cancelled = true;
                        }
                    });
                    if cancelled {
                        panel.confirm = None;
                    }
                }
                for t in &data.repo.trees {
                    ui.separator();
                    let name = if t.branch.is_empty() {
                        "HEAD"
                    } else {
                        &t.branch
                    };
                    ui.push_id(&t.path, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let r = ui.selectable_label(
                                t.path == root,
                                egui::RichText::new(name).strong(),
                            );
                            ui.ctx().accesskit_node_builder(r.id, |node| {
                                node.set_label(format!(
                                    "{} {name}",
                                    l.t("Open worktree", "打开工作树", "Открыть рабочее дерево")
                                ));
                            });
                            mark!(ui, &r, &format!("Worktree row {name}"));
                            if r.clicked() {
                                action = Some(Click::Enter(t.path.clone(), false));
                            }
                            if t.main {
                                ui.weak(l.t("Main", "主工作树", "Основное"));
                            }
                            if idle(t) {
                                ui.weak(l.t("Clean and idle", "干净且空闲", "Без изменений"));
                            }
                            if t.locked {
                                ui.weak(l.t("Locked", "已锁定", "Заблокировано"));
                            }
                            if let Some((number, title)) = panel.links.links.get(&t.branch) {
                                if ui.link(format!("#{number}")).on_hover_text(title).clicked() {
                                    action = Some(Click::PullRequest(*number));
                                }
                            }
                            if let Some(s) = data.statuses.get(&t.path) {
                                if s.dirty > 0 {
                                    ui.weak(format!(
                                        "{} {}",
                                        s.dirty,
                                        l.t("changed", "项改动", "изменено")
                                    ));
                                }
                                if s.ahead > 0 || s.behind > 0 {
                                    ui.weak(format!("↑{} ↓{}", s.ahead, s.behind));
                                }
                            }
                        });
                        ui.weak(t.path.display().to_string());
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .small_button(l.t("New chat", "新会话", "Новый чат"))
                                .clicked()
                            {
                                action = Some(Click::Enter(t.path.clone(), true));
                            }
                            let terminal = ui.small_button(l.t("Terminal", "终端", "Терминал"));
                            mark!(ui, &terminal, &format!("Worktree terminal {name}"));
                            if terminal.clicked() {
                                action = Some(Click::Terminal(t.path.clone()));
                            }
                            if ui
                                .small_button(l.t("Show folder", "显示文件夹", "Показать папку"))
                                .clicked()
                            {
                                action = Some(Click::Folder(t.path.clone()));
                            }
                            if ui
                                .small_button(l.t("Copy path", "复制路径", "Копировать путь"))
                                .clicked()
                            {
                                ctx.copy_text(t.path.display().to_string());
                            }
                            if !t.main && !t.locked {
                                let r = ui.add_enabled(
                                    !busy,
                                    egui::Button::new(l.t("Remove", "删除", "Удалить")).small(),
                                );
                                mark!(ui, &r, &format!("Worktree remove {name}"));
                                if r.clicked() {
                                    action = Some(Click::Remove(t.path.clone()));
                                }
                            }
                        });
                        if let Some(ids) = running.get(t.path.as_path()) {
                            for &id in ids {
                                let r = ui.link(format!(
                                    "{} · {}",
                                    l.t("Running", "运行中", "Работает"),
                                    self.chats[id].display_title(l)
                                ));
                                mark!(ui, &r, &format!("Worktree running {name}"));
                                if r.clicked() {
                                    action = Some(Click::Session(id));
                                }
                            }
                        }
                    });
                }
            });
        if let Some(change) = change {
            panel.start(&root, change, ctx);
        }
        let result = (|| -> Result<()> {
            match action {
                Some(Click::Enter(path, true)) => {
                    self.activate_project(&path, true)?;
                    self.new_chat()?;
                }
                Some(Click::Enter(path, false)) => self.open_project(&path, true)?,
                Some(Click::Terminal(path)) => self.terminal_at(ctx, false, &path)?,
                Some(Click::PullRequest(number)) => self.show_github_pr(number)?,
                Some(Click::Folder(path)) => crate::files::open_in_system(&path, true)?,
                Some(Click::Session(id)) => {
                    let root = self.chats[id].root.clone();
                    self.activate_project(&root, true)?;
                    self.select_chat(id);
                }
                Some(Click::Remove(path)) => {
                    self.worktrees.confirm = Some(vec![path]);
                    self.worktrees.bulk = false;
                    self.worktrees.reveal_confirmation = true;
                    ctx.request_repaint();
                }
                None => (),
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.worktrees.error = e.to_string();
        }
    }
}
