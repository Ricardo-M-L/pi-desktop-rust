use crate::{
    app::{App, Dock},
    git,
    ui::{attempt, frame},
};
use eframe::egui::{self, Ui};
use serde_json::json;

impl App {
    pub fn dock_ui(&mut self, ctx: &egui::Context) {
        let browser = self.dock.shows(Dock::Browser);
        let stored_width = self
            .config
            .get("panelWidths")
            .and_then(|p| p["right"].as_f64())
            .map(|n| n as f32).or(self.dock.imported_width).unwrap_or(460.);
        let width = if browser {
            self.config
                .get("panelWidths")
                .and_then(|p| p["rightBrowser"].as_f64())
                .map(|n| n as f32).or(self.dock.imported_browser_width).unwrap_or(580.)
        } else {
            stored_width
        };
        let available = ctx.available_rect().width();
        // Keep the composer usable beside the browser on ordinary laptop displays.
        let chat_width = if browser { 340. } else { 120. };
        let max_width = (available - chat_width).max(280.).min(available).max(1.);
        egui::SidePanel::right(if browser { "browser-dock" } else { "dock" })
            .width_range(220.0_f32.min(max_width)..=max_width)
            .default_width(width.min(max_width))
            .resizable(true)
            .frame(frame(ctx))
            .show(ctx, |ui| {
                crate::background::content(ui);
                self.dock_contents(ui);
            });
    }
    pub(crate) fn panel_contents(&mut self, ui: &mut Ui, d: Dock) {
        let ctx = ui.ctx().clone();
        let l = self.lang;
        if self.adapter_panels.has(d.id()) || matches!(d, Dock::Adapter(_)) {
            self.adapter_panels.ui(ui, d.id(), l, self.project.as_deref(), &self.paths);
            return;
        }
        match d {
            Dock::Adapter(_) => unreachable!(),
            Dock::Browser => {
                let was_expanded = self.browser.expanded;
                self.browser.ui(ui,l,&self.paths.desktop,self.config.get("browserSearchEngine").and_then(|v|v.as_str()));
                if self.browser.expanded && !was_expanded {
                    self.files.expanded = false;
                    self.canvas.expanded = false;
                }
                if let Some(export) = self.browser.annotation_export.take() {
                    let staged = (|| -> anyhow::Result<()> {
                        if self.selected.is_none() {
                            if self.project.is_some() { self.new_chat()?; } else { self.temp_chat()?; }
                        }
                        let i = self.selected.ok_or_else(||anyhow::anyhow!("Open a chat before attaching annotations"))?;
                        self.chats[i].attach_browser_annotations(export,&self.paths.desktop,&ctx)?;
                        self.browser.expanded = false;
                        ctx.request_repaint();
                        self.editor_focus=true;
                        Ok(())
                    })();
                    if let Err(error)=staged { self.browser.error=error.to_string(); }
                }
            }
            Dock::Canvas => self.canvas_panel(ui, false),
            Dock::Files => self.file_ui(ui),
            Dock::Github => self.github_ui(ui),
            Dock::Worktrees => self.worktrees_ui(ui, &ctx),
            Dock::Tree => self.tree_ui(ui, &ctx),
            Dock::Review => self.review_ui(ui),
            Dock::Context | Dock::Run => self.stats_ui(ui, &ctx, d),
        }
    }
    fn review_ui(&mut self, ui: &mut Ui) {
        use crate::review::{Comment, Scope, body::Action};
        let l = self.lang;
        let Some(root) = self.project.clone() else {
            return;
        };
        self.poll_review_profile(ui.ctx());
        ui.horizontal(|ui| {
            if !self.review.git_notice.is_empty() {
                ui.weak(l.t("Git unavailable", "Git 不可用", "Git недоступен"))
                    .on_hover_text(&self.review.git_notice);
            } else {
                ui.label(format!("⑂  {}", self.review.branch));
            }
            let mut split = self.review.split;
            let toggle = ui.toggle_value(&mut split, l.t("Side by side", "并排对比", "Рядом"));
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &toggle, "Review diff mode");
            if toggle.changed() {
                attempt!(self, self.save_review_mode(split));
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (scope, label) in [
                (Scope::Turn, l.t("Turn", "本轮", "Ход")),
                (Scope::Session, l.t("Session", "会话", "Сеанс")),
                (Scope::Git, "Git"),
            ] {
                let option = ui.selectable_value(&mut self.review.scope, scope, label);
                #[cfg(feature = "qa-input")]
                crate::qa_input::target(
                    ui.ctx(),
                    &format!("Review scope {label}"),
                    option.rect.center(),
                );
                if option.changed() {
                    self.review.expanded.remount_scope();
                }
            }
        });
        let touched = self.selected.and_then(|i| {
            let c = &self.chats[i];
            let scope = self.review.scope;
            if scope == Scope::Git {
                return None;
            }
            if let Some((chat, rev, s, paths)) = &self.review.touched {
                if (*chat, *rev, *s) == (i, c.revision, scope) {
                    return Some(paths.clone());
                }
            }
            let paths = std::sync::Arc::new(crate::review::touched(
                &root,
                c.history
                    .active
                    .iter()
                    .map(|&k| &c.history.rows[k])
                    .chain(&c.tail),
                scope,
            ));
            self.review.touched = Some((i, c.revision, scope, paths.clone()));
            Some(paths)
        });
        let whole_repo = self.review.scope == Scope::Git;
        let allowed = |r: &git::Change| {
            whole_repo
                || touched.as_ref().is_some_and(|set| {
                    set.contains(&r.path) || r.previous.as_ref().is_some_and(|p| set.contains(p))
                })
        };
        if !self.review.comments.is_empty() {
            let mut remove = None;
            ui.collapsing(
                format!(
                    "{} ({})",
                    l.t("Review comments", "审查意见", "Комментарии"),
                    self.review.comments.len()
                ),
                |ui| {
                    for note in &self.review.comments {
                        ui.horizontal(|ui| {
                            ui.label(note.display());
                            if ui.small_button("×").clicked() {
                                remove = Some(note.at);
                            }
                        });
                    }
                    if ui
                        .button(l.t(
                            "Add comments to chat",
                            "将意见添加到对话",
                            "Добавить комментарии в чат",
                        ))
                        .clicked()
                    {
                        if let Some(i) = self.selected {
                            let draft = &mut self.chats[i].draft;
                            for note in &self.review.comments {
                                if !draft.is_empty() {
                                    draft.push('\n');
                                }
                                draft.push_str(&note.display());
                            }
                            self.editor_focus = true;
                        }
                    }
                },
            );
            if let Some(id) = remove {
                attempt!(
                    self,
                    self.edit_comments(|notes| notes.retain(|c| c.at != id))
                );
            }
        }
        self.review_actions(ui);
        #[cfg(feature = "qa-input")]
        let mut visible_review = ui
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-review-status")))
            .filter(|v| *v)
            .map(|_| Vec::<(&str, String)>::new());
        self.review.expanded.poll();
        if self.review.rows.iter().any(allowed) {
            let label = if self.review.expanded.bulk {
                l.t("Collapse all", "全部收起", "Свернуть все")
            } else {
                l.t("Expand all", "全部展开", "Развернуть все")
            };
            let response = ui.small_button(label);
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(
                ui,
                &response,
                if self.review.expanded.bulk {
                    "Review collapse all"
                } else {
                    "Review expand all"
                },
            );
            if response.clicked() {
                self.review.expanded.toggle_all();
            }
        }
        let mut action = None;
        let split = self.review.split;
        egui::ScrollArea::vertical()
            .id_salt(("changed-files", &root, self.review.scope as u8, split))
            .show(ui, |ui| {
                for (staged, title) in [
                    (true, l.t("Staged", "已暂存", "В индексе")),
                    (false, l.t("Unstaged", "未暂存", "Не в индексе")),
                ] {
                    let mut rows = self
                        .review
                        .rows
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| {
                            allowed(r) && if staged { r.staged() } else { r.unstaged() }
                        })
                        .peekable();
                    if rows.peek().is_none() {
                        continue;
                    }
                    ui.weak(title);
                    for (i, row) in rows {
                        #[cfg(feature = "qa-input")]
                        if let Some(rows) = &mut visible_review {
                            rows.push((
                                if staged { "staged" } else { "unstaged" },
                                row.path.to_string_lossy().into_owned(),
                            ));
                        }
                        ui.push_id((staged, &row.path), |ui| {
                            let open = self.review.expanded.is_open(&row.path, staged);
                            ui.horizontal(|ui| {
                                if ui
                                    .small_button(if staged { "−" } else { "+" })
                                    .on_hover_text(if staged {
                                        "Unstage file"
                                    } else {
                                        "Stage file"
                                    })
                                    .clicked()
                                {
                                    action = Some((i, staged, Action::StageFile));
                                }
                                for (icon, title, command) in [
                                    (
                                        "↗",
                                        l.t(
                                            "Open in editor",
                                            "在编辑器中打开",
                                            "Открыть в редакторе",
                                        ),
                                        Action::OpenInEditor,
                                    ),
                                    (
                                        "⌕",
                                        l.t(
                                            "Reveal in folder",
                                            "在文件夹中显示",
                                            "Показать в папке",
                                        ),
                                        Action::RevealInFolder,
                                    ),
                                ] {
                                    let button = ui.small_button(icon).on_hover_text(title);
                                    #[cfg(feature = "qa-input")]
                                    crate::qa_input::target_widget(
                                        ui,
                                        &button,
                                        &format!("Review {title} {}", row.path.display()),
                                    );
                                    if button.clicked() {
                                        action = Some((i, staged, command));
                                    }
                                }
                                let state = if staged { row.index } else { row.work };
                                let changed_file = ui.add(
                                    egui::Button::selectable(
                                        open,
                                        format!(
                                            "{}  {}  {}",
                                            if open { "▾" } else { "▸" },
                                            state as char,
                                            row.path.display()
                                        ),
                                    )
                                    .truncate(),
                                );
                                #[cfg(feature = "qa-input")]
                                crate::qa_input::target_widget(
                                    ui,
                                    &changed_file,
                                    &format!("Review {title} {}", row.path.display()),
                                );
                                if changed_file.clicked() {
                                    self.review.expanded.toggle(&row.path, staged);
                                }
                            });
                            if !self.review.expanded.is_open(&row.path, staged) {
                                return;
                            }
                            let file = self.review.expanded.get(&row.path, staged);
                            // A tall file can fill the viewport even when its header has scrolled off.
                            let lines = file
                                .patch
                                .as_ref()
                                .map_or(0, |p| if split { p.sides.len() } else { p.lines.len() });
                            let line_height = ui
                                .fonts_mut(|f| f.row_height(&egui::FontId::monospace(12.)))
                                + ui.spacing().item_spacing.y;
                            let estimated = 100. + line_height * lines as f32;
                            if !file.fresh
                                && ui.is_rect_visible(egui::Rect::from_min_size(
                                    ui.next_widget_position(),
                                    egui::vec2(ui.available_width(), estimated),
                                ))
                            {
                                self.review.expanded.request(&root, row, staged, ui.ctx());
                            }
                            let file = self.review.expanded.get(&row.path, staged);
                            if let Some(op) =
                                crate::review::body::show(ui, row, staged, file, split, l)
                            {
                                action = Some((i, staged, op));
                            }
                        });
                    }
                }
                if let Some(touched) = &touched {
                    for path in touched.iter().filter(|p| {
                        !self.review.rows.iter().any(|r| {
                            touched.same(&r.path, p)
                                || r.previous
                                    .as_ref()
                                    .is_some_and(|previous| touched.same(previous, p))
                        })
                    }) {
                        #[cfg(feature = "qa-input")]
                        if let Some(rows) = &mut visible_review {
                            rows.push(("clean", path.to_string_lossy().into_owned()));
                        }
                        ui.weak(format!(
                            "{} · {}",
                            path.display(),
                            if self.review.git_notice.is_empty() {
                                l.t("No pending changes", "当前无改动", "Нет изменений")
                            } else {
                                l.t("Touched in chat", "会话中已修改", "Изменён в чате")
                            }
                        ));
                    }
                }
            });
        #[cfg(feature = "qa-input")]
        if let Some(rows) = visible_review {
            println!(
                "PI_REVIEW_STATUS {}",
                serde_json::json!({"scope":match self.review.scope { Scope::Turn=>"turn",Scope::Session=>"session",Scope::Git=>"git" },"rows":rows})
            );
        }
        if !self.review.rows.iter().any(allowed) && touched.as_ref().is_none_or(|s| s.is_empty()) {
            ui.weak(l.t("No changes yet", "尚无改动", "Изменений нет"));
        }
        if let Some((i, staged, operation)) = action {
            let row = &self.review.rows[i];
            match operation {
                Action::AddLine { line, content } => {
                    if let Some(i) = self.selected {
                        self.chats[i].insert_line_ref(
                            ui.ctx(),
                            crate::completions::editor_id(i),
                            &root.join(&row.path),
                            line,
                            None,
                            &content,
                        );
                        self.editor_focus = true;
                    }
                }
                Action::OpenInEditor | Action::RevealInFolder => {
                    let reveal = matches!(operation, Action::RevealInFolder);
                    attempt!(self, crate::files::system_open(&root, &row.path, reveal));
                }
                Action::StageFile | Action::StageHunk(_) => {
                    let file = self.review.expanded.get(&row.path, staged);
                    let result = match operation {
                        Action::StageHunk(k) => file
                            .patch
                            .as_ref()
                            .filter(|_| file.fresh)
                            .ok_or_else(|| anyhow::anyhow!("The diff has changed"))
                            .and_then(|p| git::stage_hunk(&root, p, k, staged)),
                        _ => git::stage_file(&root, row, staged),
                    };
                    match result {
                        Ok(()) => {
                            attempt!(self, self.refresh_dock(Dock::Review));
                        }
                        Err(e) => self.error = e.to_string(),
                    }
                }
                Action::SaveComment | Action::QuoteComment => {
                    let file = self.review.expanded.get(&row.path, staged);
                    let path = row.path.clone();
                    let mark = file.anchor;
                    let comment = Comment {
                        file: path.clone(),
                        line: mark.map(|m| m.0),
                        old: mark.is_some_and(|m| m.1),
                        hunk: mark.and_then(|m| m.2),
                        text: file.note.trim().into(),
                        at: chrono::Utc::now().timestamp_micros(),
                    };
                    if matches!(operation, Action::SaveComment) {
                        match self.edit_comments(|c| c.push(comment)) {
                            Ok(()) => self.review.expanded.get(&path, staged).note.clear(),
                            Err(e) => self.error = e.to_string(),
                        }
                    } else if let Some(i) = self.selected {
                        let draft = &mut self.chats[i].draft;
                        if !draft.is_empty() {
                            draft.push('\n');
                        }
                        draft.push_str(&comment.display());
                        file.note.clear();
                        self.editor_focus = true;
                    }
                }
            }
        }
    }
    fn tree_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let Some(i) = self.selected else { return };
        let c = &mut self.chats[i];
        let l = self.lang;
        ui.add(
            egui::TextEdit::singleline(&mut c.search)
                .hint_text(l.t("Find a message", "查找消息", "Найти сообщение"))
                .desired_width(f32::INFINITY),
        );
        ui.checkbox(
            &mut c.tree_users_only,
            l.t(
                "User messages only",
                "只看用户消息",
                "Только сообщения пользователя",
            ),
        );
        let needle = c.search.to_lowercase();
        let mut command = None;
        let mut preview = None;
        let mut edit_label = None;
        let rows = &c.history.rows;
        let filter: Vec<_>;
        let tree = if needle.is_empty() && !c.tree_users_only {
            &c.history.branches[..]
        } else {
            filter = c
                .history
                .branches
                .iter()
                .copied()
                .filter(|&(k, _)| {
                    let row = &rows[k];
                    (!c.tree_users_only || row.role == "user")
                        && (needle.is_empty()
                            || [&row.text, &row.label, &row.role]
                                .iter()
                                .any(|s| s.to_lowercase().contains(&needle)))
                })
                .collect();
            &filter
        };
        egui::ScrollArea::vertical()
            .id_salt(("tree", i))
            .max_height(if c.tree_preview.is_some() {
                ui.available_height() * 0.60
            } else {
                ui.available_height()
            })
            .show_rows(ui, ui.spacing().interact_size.y, tree.len(), |ui, range| {
                for &(k, depth) in &tree[range] {
                    let row = &rows[k];
                    let summary: String = row
                        .preview()
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(70)
                        .collect();
                    let text = format!(
                        "{} {} {} {}",
                        if row.on_path { "●" } else { "○" },
                        row.role,
                        row.label,
                        summary
                    );
                    ui.horizontal(|ui| {
                        ui.add_space(depth.min(12) as f32 * 10.);
                        let response = ui
                            .add(egui::Button::new(text).truncate().frame(false))
                            .on_hover_text(format!("{}  {}", row.time, row.id));
                        if response.double_clicked() && !c.busy {
                            command = Some(json!({"type":"desktop_navigate","entryId":row.id}));
                        } else if response.clicked() {
                            if row.on_path {
                                self.jump = Some(row.id.clone());
                                c.tree_preview = None;
                            } else {
                                preview = Some(row.id.clone());
                            }
                        }
                        response.context_menu(|ui| {
                            if ui
                                .add_enabled(
                                    !c.busy,
                                    egui::Button::new(l.t(
                                        "Continue from here",
                                        "从这里继续",
                                        "Продолжить отсюда",
                                    )),
                                )
                                .clicked()
                            {
                                command = Some(json!({"type":"desktop_navigate","entryId":row.id}));
                                ui.close();
                            }
                            if row.role == "user"
                                && ui
                                    .add_enabled(
                                        !c.busy,
                                        egui::Button::new(l.t(
                                            "Fork from message",
                                            "从消息分叉",
                                            "Ответвить",
                                        )),
                                    )
                                    .clicked()
                            {
                                command = Some(json!({"type":"fork","entryId":row.id}));
                                ui.close();
                            }
                            if ui
                                .button(l.t("Edit label", "编辑标签", "Изменить метку"))
                                .clicked()
                            {
                                edit_label = Some((row.id.clone(), row.label.clone()));
                                ui.close();
                            }
                        });
                    });
                }
            });
        if let Some(id) = preview {
            c.tree_preview = Some(id);
        }
        if let Some(row) = c
            .tree_preview
            .as_ref()
            .and_then(|id| rows.iter().find(|r| r.id == *id))
        {
            ui.separator();
            ui.strong(&row.role);
            egui::ScrollArea::vertical()
                .id_salt("tree-preview")
                .show(ui, |ui| ui.label(&row.text));
        }
        if edit_label.is_some() {
            self.label_edit = edit_label;
        }
        if let Some(cmd) = command {
            c.tree_preview = None;
            attempt!(self, self.command(cmd, ctx));
        }
    }
    fn stats_ui(&mut self, ui: &mut Ui, ctx: &egui::Context, d: Dock) {
        let Some(i) = self.selected else { return };
        let l = self.lang;
        if !self.chats[i].context_requested {
            self.chats[i].context_requested = true;
            attempt!(self, self.command(json!({"type":"desktop_context"}), ctx));
            attempt!(self, self.command(json!({"type":"get_session_stats"}), ctx));
        }
        let c = &self.chats[i];
        if !c.model.is_empty() {
            ui.label(format!("{} / {}", c.provider, c.model));
        }
        ui.label(format!(
            "{}  {}",
            l.t("Messages", "消息数", "Сообщения"),
            c.history.active.len() + c.tail.len()
        ));
        if let Some(p) = &c.file {
            ui.small(p.display().to_string());
        }
        if let Some(tokens) = c.stats["tokens"].as_object() {
            for (k, v) in tokens {
                ui.label(format!("{k}: {v}"));
            }
        }
        if let Some(v) = c.stats["cost"].as_f64() {
            ui.label(format!("$ {:.5}", v));
        }
        if let Some(usage) = c.context["usage"].as_object() {
            if let Some(total) = usage.get("contextWindow").and_then(|v| v.as_u64()) {
                let used = usage.get("tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                ui.label(format!("{used} / {total} tokens"));
            }
        }
        if d == Dock::Context {
            egui::ScrollArea::vertical()
                .id_salt("worker-context")
                .max_height(ui.available_height() * 0.8)
                .show(ui, |ui| {
                    if let Some(prompt) = c.context["systemPrompt"].as_str() {
                        ui.collapsing(
                            l.t("System prompt", "系统提示词", "Системная инструкция"),
                            |ui| ui.monospace(prompt),
                        );
                    }
                    if let Some(tools) = c.context["tools"].as_array() {
                        ui.collapsing(
                            l.t("Active tools", "启用的工具", "Инструменты"),
                            |ui| {
                                for tool in tools {
                                    if let Some(s) = tool.as_str() {
                                        ui.monospace(s);
                                    }
                                }
                            },
                        );
                    }
                    for &i in &c.history.active {
                        let row = &c.history.rows[i];
                        ui.push_id(&row.id, |ui| {
                            ui.collapsing(
                                format!(
                                    "{} · {}",
                                    row.role,
                                    row.text.chars().take(40).collect::<String>()
                                ),
                                |ui| ui.label(&row.text),
                            )
                        });
                    }
                });
        }
        if d == Dock::Run {
            for (n, p) in c.queued.iter().enumerate() {
                ui.label(format!("{}. {p}", n + 1));
            }
            if !c.queued.is_empty()
                && ui
                    .button(l.t("Clear queue", "清空队列", "Очистить очередь"))
                    .clicked()
            {
                attempt!(self, self.command(json!({"type":"clear_queue"}), ctx));
            }
        } else if ui
            .button(l.t("Compact context", "压缩上下文", "Сжать контекст"))
            .clicked()
        {
            attempt!(self, self.command(json!({"type":"compact"}), ctx));
        }
    }
}
