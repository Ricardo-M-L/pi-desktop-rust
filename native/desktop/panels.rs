use crate::{
    app::{App, Dock},
    files, git,
    ui::{attempt, frame, tab_name},
};
use eframe::egui::{self, Align, Color32, Layout, RichText, Ui};
use serde_json::json;

impl App {
    pub fn dock_ui(&mut self, ctx: &egui::Context, d: Dock) {
        let l = self.lang;
        let width = self
            .config
            .get("panelWidths")
            .and_then(|p| p["right"].as_f64())
            .unwrap_or(335.) as f32;
        egui::SidePanel::right("dock")
            .width_range(220.0..=850.0)
            .default_width(width)
            .resizable(true)
            .frame(frame(ctx))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(tab_name(d, l));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("×").clicked() {
                            self.dock = None;
                        }
                        if ui.small_button("↻").clicked() {
                            attempt!(self, self.open_dock(d));
                            if matches!(d, Dock::Run | Dock::Context) {
                                if let Some(i) = self.selected {
                                    self.chats[i].context_requested = false;
                                }
                            }
                        }
                    });
                });
                ui.separator();
                match d {
                    Dock::Files => self.file_ui(ui),
                    Dock::Tree => self.tree_ui(ui, ctx),
                    Dock::Review => self.review_ui(ui),
                    Dock::Context | Dock::Run => self.stats_ui(ui, ctx, d),
                }
            });
    }
    fn file_ui(&mut self, ui: &mut Ui) {
        let Some(root) = self.project.clone() else {
            return;
        };
        let l = self.lang;
        let mut goto = None;
        let mut pick = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.files.folder != root, egui::Button::new("↑"))
                .clicked()
            {
                goto = self.files.folder.parent().map(|p| p.to_owned());
            }
            ui.label(
                self.files
                    .folder
                    .strip_prefix(&root)
                    .unwrap_or(&root)
                    .display()
                    .to_string(),
            );
        });
        egui::ScrollArea::vertical()
            .id_salt("file-tree")
            .max_height(if self.files.open.is_some() {
                ui.available_height() * 0.4
            } else {
                ui.available_height()
            })
            .show(ui, |ui| {
                for row in &self.files.rows {
                    let resp = ui.selectable_label(
                        self.files.open.as_ref() == Some(&row.path),
                        if row.dir {
                            format!("▸ {}", row.name)
                        } else {
                            row.name.clone()
                        },
                    );
                    if resp.clicked() {
                        if row.dir {
                            goto = Some(row.path.clone());
                        } else {
                            pick = Some(row.path.clone());
                        }
                    }
                    resp.context_menu(|ui| {
                        if !row.dir
                            && ui
                                .button(l.t("Add to chat", "添加到对话", "Добавить в чат"))
                                .clicked()
                        {
                            if let Some(i) = self.selected {
                                self.chats[i].attachments.push(row.path.clone());
                            }
                            ui.close();
                        }
                    });
                }
            });
        if let Some(p) = goto {
            match files::children(&root, &p) {
                Ok(rows) => {
                    self.files.folder = p;
                    self.files.rows = rows;
                }
                Err(e) => self.error = e.to_string(),
            }
        }
        if let Some(p) = pick {
            self.files.text = match files::preview(&root, &p) {
                Ok(s) => s,
                Err(e) => e.to_string(),
            };
            self.files.open = Some(p);
        }
        if let Some(path) = self.files.open.clone() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong(crate::conversation::file_label(&path));
                if ui.small_button("×").clicked() {
                    self.files.open = None;
                }
            });
            egui::ScrollArea::both()
                .id_salt("file-preview")
                .show(ui, |ui| {
                    ui.monospace(&self.files.text);
                });
        }
    }
    fn review_ui(&mut self, ui: &mut Ui) {
        let l = self.lang;
        let Some(root) = self.project.clone() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(format!("⑂  {}", self.review.branch));
            ui.toggle_value(
                &mut self.review.split,
                l.t("Side by side", "并排对比", "Рядом"),
            );
        });
        let mut picked = None;
        let mut whole = None;
        egui::ScrollArea::vertical()
            .max_height(if self.review.selected.is_some() {
                ui.available_height() * 0.32
            } else {
                ui.available_height()
            })
            .id_salt("changed-files")
            .show(ui, |ui| {
                for (staged, title) in [
                    (false, l.t("Unstaged", "未暂存", "Не в индексе")),
                    (true, l.t("Staged", "已暂存", "В индексе")),
                ] {
                    if !self
                        .review
                        .rows
                        .iter()
                        .any(|r| if staged { r.staged() } else { r.unstaged() })
                    {
                        continue;
                    }
                    ui.weak(title);
                    for (i, row) in self.review.rows.iter().enumerate() {
                        if !(if staged { row.staged() } else { row.unstaged() }) {
                            continue;
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .small_button(if staged { "−" } else { "+" })
                                .on_hover_text(if staged { "Unstage file" } else { "Stage file" })
                                .clicked()
                            {
                                whole = Some((i, staged));
                            }
                            let state = if staged { row.index } else { row.work };
                            if ui
                                .add(
                                    egui::Button::selectable(
                                        self.review.selected == Some((i, staged)),
                                        format!("{}  {}", state as char, row.path.display()),
                                    )
                                    .truncate(),
                                )
                                .clicked()
                            {
                                picked = Some((i, staged));
                            }
                        });
                    }
                }
            });
        if self.review.rows.is_empty() {
            ui.weak(l.t("No changes yet", "尚无改动", "Изменений нет"));
        }
        if let Some((i, staged)) = picked {
            attempt!(self, self.select_diff(i, staged));
        }
        if let Some((i, staged)) = whole {
            match git::stage_file(&root, &self.review.rows[i], staged) {
                Ok(()) => {
                    attempt!(self, self.open_dock(Dock::Review));
                }
                Err(e) => self.error = e.to_string(),
            }
        }
        if let Some((index, staged)) = self.review.selected {
            ui.separator();
            let mut hunk = None;
            ui.horizontal_wrapped(|ui| {
                for k in 0..self.review.patch.hunks.len() {
                    let what = if staged {
                        l.t("Unstage hunk", "取消暂存块", "Убрать блок")
                    } else {
                        l.t("Stage hunk", "暂存块", "В индекс")
                    };
                    if ui.small_button(format!("{what} {}", k + 1)).clicked() {
                        hunk = Some(k);
                    }
                }
            });
            ui.add(
                egui::TextEdit::singleline(&mut self.review.note)
                    .hint_text(l.t("Review comment", "审查意见", "Комментарий"))
                    .desired_width(f32::INFINITY),
            );
            if !self.review.note.trim().is_empty()
                && ui
                    .small_button(l.t("Add comment to chat", "将意见添加到对话", "Добавить в чат"))
                    .clicked()
            {
                if let Some(i) = self.selected {
                    let c = &mut self.chats[i];
                    if !c.draft.is_empty() {
                        c.draft.push('\n');
                    }
                    c.draft.push_str(&format!(
                        "{}: {}",
                        self.review.rows[index].path.display(),
                        self.review.note
                    ));
                    self.review.note.clear();
                    self.editor_focus = true;
                }
            }
            egui::ScrollArea::both()
                .id_salt("diff")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if self.review.split {
                        egui::Grid::new("compare").striped(true).show(ui, |ui| {
                            for (old, new) in side_by_side(&self.review.patch.text) {
                                colored_line(ui, old);
                                colored_line(ui, new);
                                ui.end_row();
                            }
                        });
                    } else {
                        ui.spacing_mut().item_spacing.y = 0.;
                        for line in self.review.patch.text.lines() {
                            colored_line(ui, line);
                        }
                    }
                });
            if let Some(k) = hunk {
                match git::stage_hunk(&root, &self.review.patch.hunks[k], staged) {
                    Ok(()) => {
                        attempt!(self, self.open_dock(Dock::Review));
                    }
                    Err(e) => self.error = e.to_string(),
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
                        .text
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
fn colored_line(ui: &mut Ui, s: &str) {
    let mut text = RichText::new(if s.is_empty() { " " } else { s })
        .monospace()
        .size(12.);
    if s.starts_with('+') {
        text = text.color(if ui.visuals().dark_mode {
            Color32::LIGHT_GREEN
        } else {
            Color32::from_rgb(28, 119, 64)
        });
    } else if s.starts_with('-') {
        text = text.color(if ui.visuals().dark_mode {
            Color32::LIGHT_RED
        } else {
            Color32::from_rgb(164, 48, 58)
        });
    }
    ui.label(text);
}
fn side_by_side(s: &str) -> Vec<(&str, &str)> {
    let mut out = vec![];
    let mut minus = vec![];
    let mut plus = vec![];
    fn flush<'a>(out: &mut Vec<(&'a str, &'a str)>, a: &mut Vec<&'a str>, b: &mut Vec<&'a str>) {
        for i in 0..a.len().max(b.len()) {
            out.push((
                a.get(i).copied().unwrap_or(""),
                b.get(i).copied().unwrap_or(""),
            ));
        }
        a.clear();
        b.clear();
    }
    for line in s.lines() {
        if line.starts_with('-') && !line.starts_with("--- ") {
            minus.push(line);
        } else if line.starts_with('+') && !line.starts_with("+++ ") {
            plus.push(line);
        } else {
            flush(&mut out, &mut minus, &mut plus);
            out.push((line, line));
        }
    }
    flush(&mut out, &mut minus, &mut plus);
    out
}
