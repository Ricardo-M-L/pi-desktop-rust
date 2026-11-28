use crate::{
    app::{App, Dock, Lang},
    conversation::file_label,
};
use eframe::egui::{self, Align, Key, Layout, RichText, Ui, Vec2};
use serde_json::{Value, json};

macro_rules! attempt {
    ($app:expr,$action:expr) => {
        if let Err(e) = $action {
            $app.error = e.to_string();
        }
    };
}
pub(crate) use attempt;
pub fn tab_name(d: Dock, l: Lang) -> &'static str {
    match d {
        Dock::Browser => l.t("Browser", "浏览器", "Браузер"),
        Dock::Review => l.t("Review", "审查", "Обзор"),
        Dock::Files => l.t("Files", "文件", "Файлы"),
        Dock::Tree => l.t("Tree", "会话树", "Дерево"),
        Dock::Run => l.t("Run", "运行", "Запуск"),
        Dock::Context => l.t("Context", "上下文", "Контекст"),
    }
}
fn toolbar_button(ui: &mut Ui, label: &str, tip: &str) -> bool {
    let response = ui.add(
        egui::Button::new(RichText::new(label).size(17.))
            .frame(false)
            .min_size(Vec2::splat(30.)),
    );
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(tip));
    #[cfg(feature = "qa-input")]
    crate::qa_input::target(ui.ctx(), tip, response.rect.center());
    response.on_hover_text(tip).clicked()
}
pub fn chrome_color(ctx: &egui::Context) -> egui::Color32 {
    crate::theme::current(ctx).sidebar
}
pub fn frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::new()
        .fill(ctx.style().visuals.panel_fill)
        .inner_margin(egui::Margin::symmetric(12, 8))
}
impl eframe::App for App {
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Err(error) = self.save_workspace() {
            eprintln!("Cannot save workspace layout: {error}");
        }
    }
    #[cfg(feature = "qa-input")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(driver) = &mut self.qa_input {
            driver.input(ctx, raw);
        }
    }
    fn update(&mut self, ctx: &egui::Context, native_frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.themes.fonts.pending) {
            self.apply_style(ctx);
        }
        self.browser.poll();
        if std::mem::take(&mut self.browser.close_dock) && self.dock == Some(Dock::Browser) {
            self.dock = None;
        }
        self.poll(ctx);
        self.shortcuts(ctx);
        let l = self.lang;
        egui::TopBottomPanel::top("header")
            .exact_height(46.)
            .frame(frame(ctx).fill(crate::theme::current(ctx).frame))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if toolbar_button(ui, "☰", l.t("Toggle sidebar", "切换侧栏", "Боковая панель"))
                    {
                        self.sidebar = !self.sidebar;
                    }
                    ui.strong("π");
                    ui.label("pi");
                    if let Some(root) = &self.project {
                        ui.weak("/");
                        ui.label(file_label(root));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let waiting = self.chats.iter().filter(|c| !c.dialog.is_empty()).count();
                        self.notifications.button(ui, l, waiting);
                        if toolbar_button(ui, "⚙", l.t("Settings", "设置", "Настройки"))
                        {
                            self.settings = true;
                        }
                        if toolbar_button(ui, ">_", l.t("Terminal", "终端", "Терминал")) {
                            attempt!(self, self.toggle_terminal(ctx));
                        }
                        for d in [
                            Dock::Files,
                            Dock::Tree,
                            Dock::Context,
                            Dock::Run,
                            Dock::Review,
                        ] {
                            if ui
                                .selectable_label(self.dock == Some(d), tab_name(d, l))
                                .clicked()
                            {
                                if self.dock == Some(d) {
                                    self.dock = None;
                                } else {
                                    attempt!(self, self.open_dock(d));
                                }
                            }
                        }
                    });
                })
            });
        egui::TopBottomPanel::bottom("status")
            .exact_height(24.)
            .frame(
                egui::Frame::new()
                    .fill(chrome_color(ctx))
                    .inner_margin(egui::Margin::symmetric(12, 2)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let c = self.selected.and_then(|i| self.chats.get(i));
                    ui.small(if c.is_some_and(|c| c.busy) {
                        l.t("●  Running", "●  运行中", "●  Выполняется")
                    } else {
                        l.t("•  Ready", "•  就绪", "•  Готово")
                    });
                    if let Some(c) = c {
                        for text in c.status.values() {
                            ui.small(text);
                        }
                        if let Some(n) = c.stats["tokens"]["total"].as_i64() {
                            ui.weak(format!("  {n} tokens"));
                        }
                    }
                    if let Some(status) = &self.branch_panel.status {
                        let name = if status.branch == "(detached)" {
                            &status.head
                        } else {
                            &status.branch
                        };
                        let label = format!(
                            "⑂ {name}  ·{}  ↑{} ↓{}",
                            status.dirty, status.ahead, status.behind
                        );
                        if ui
                            .small_button(label)
                            .on_hover_text(&status.upstream)
                            .clicked()
                        {
                            self.show_branches();
                        }
                    }
                    if !self.error.is_empty() {
                        ui.colored_label(ui.visuals().error_fg_color, &self.error);
                        if ui.small_button("×").clicked() {
                            self.error.clear();
                        }
                    }
                });
            });
        egui::SidePanel::left("activity")
            .exact_width(48.)
            .resizable(false)
            .frame(egui::Frame::new().fill(chrome_color(ctx)).inner_margin(6))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    if toolbar_button(ui, "+", l.t("New session", "新会话", "Новый сеанс"))
                    {
                        if self.project.is_none() {
                            attempt!(self, self.temp_chat());
                        } else {
                            attempt!(self, self.new_chat());
                        }
                    }
                    if toolbar_button(ui, "⌕", l.t("Search", "搜索", "Поиск")) {
                        self.palette = true;
                        self.palette_filter.clear();
                    }
                    if toolbar_button(ui, "▤", l.t("Workspace files", "项目文件", "Файлы проекта"))
                    {
                        attempt!(self, self.open_dock(Dock::Files));
                    }
                    if toolbar_button(ui, "◎", l.t("Browser", "浏览器", "Браузер")) {
                        if self.dock == Some(Dock::Browser) {
                            self.dock = None;
                        } else {
                            attempt!(self, self.open_dock(Dock::Browser));
                        }
                    }
                    if toolbar_button(ui, "⑂", l.t("Review changes", "审查改动", "Изменения"))
                    {
                        attempt!(self, self.open_dock(Dock::Review));
                    }
                });
            });
        if self.sidebar {
            self.sidebar_ui(ctx);
        }
        if let Some(d) = self.dock {
            self.dock_ui(ctx, d);
        }
        if self.term_show {
            self.terminal_ui(ctx);
        }
        if let Some(c) = self.selected.and_then(|i| self.chats.get(i))
            && !c.widget.is_empty()
        {
            egui::TopBottomPanel::bottom("extension-widgets")
                .max_height(115.)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (key, text) in &c.widget {
                            let label = self
                                .adapters
                                .widget(key)
                                .and_then(|a| a.data["widget"]["title"].as_str())
                                .unwrap_or(key);
                            ui.strong(label);
                            ui.label(text);
                        }
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(frame(ctx))
            .show(ctx, |ui| self.workspace_ui(ui, ctx));
        self.dialogs(ctx);
        self.finish_theme_preview(ctx);
        self.notification_windows(ctx);
        self.media.dialog(ctx, self.lang);
        self.model_picker(ctx);
        self.branch_dialog(ctx);
        let overlay = self.settings
            || self.palette
            || self.branch_panel.open
            || self.notifications.open
            || self.rename.is_some()
            || self.label_edit.is_some()
            || self.completions.picker.is_some()
            || self.media.is_open()
            || egui::Popup::is_any_open(ctx)
            || self
                .selected
                .is_some_and(|id| !self.chats[id].dialog.is_empty());
        if let Err(e) = self
            .browser
            .present(ctx, native_frame, &self.paths.desktop, overlay)
        {
            self.browser.error = e.to_string();
            ctx.request_repaint();
        }
        #[cfg(feature = "qa-input")]
        if self.dock != Some(Dock::Browser) {
            ctx.data_mut(|d| d.remove::<String>(egui::Id::new("qa-browser-state")));
        }
        self.qa_frame(ctx);
    }
}
impl App {
    pub(crate) fn conversation_pane(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        pane: crate::split::PaneId,
        selected: Option<usize>,
        active: bool,
    ) {
        let l = self.lang;
        let Some(i) = selected else {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.31);
                ui.heading("pi Desktop");
                ui.add_space(12.);
                if ui
                    .button(l.t("Open folder", "打开文件夹", "Открыть папку"))
                    .clicked()
                {
                    self.pick_folder();
                }
                if ui
                    .button(l.t("New temp chat", "新建临时对话", "Временный чат"))
                    .clicked()
                {
                    attempt!(self, self.temp_chat());
                }
            });
            return;
        };
        self.pane_header(ui, ctx, pane, i, active);
        if !active {
            if ui.max_rect().width() < 380. || ui.max_rect().height() < 240. {
                self.pane_card(ui, i);
            } else {
                self.timeline_ui(ui, i);
            }
            return;
        }
        ui.separator();
        let lines = self.chats[i].draft.lines().count().clamp(2, 7) as f32;
        let height = 69.
            + lines * 17.
            + if self.chats[i].attachments.is_empty() {
                0.
            } else {
                30.
            };
        egui::TopBottomPanel::bottom(egui::Id::new(("compose", pane)))
            .exact_height(height)
            .resizable(false)
            .frame(egui::Frame::NONE)
            .show_inside(ui, |ui| {
                let width = crate::theme::current(ctx).composer_width.unwrap_or(820.);
                let inset = ((ui.available_width() - width) / 2.).max(0.);
                let mut rect = ui
                    .available_rect_before_wrap()
                    .shrink2(egui::vec2(inset, 0.));
                rect.max.y = rect.max.y.max(rect.min.y);
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(0, 4))
                        .show(ui, |ui| self.composer_ui(ui, ctx, i))
                });
            });
        self.timeline_ui(ui, i);
    }
    pub(crate) fn session_menu(&mut self, ui: &mut Ui, ctx: &egui::Context, i: usize) {
        let l = self.lang;
        ui.menu_button("···", |ui| {
            if ui
                .button(l.t("Rename", "重命名", "Переименовать"))
                .clicked()
            {
                self.rename = Some(self.chats[i].title.clone());
                ui.close();
            }
            if ui
                .button(l.t("Clone session", "复制会话", "Копировать сеанс"))
                .clicked()
            {
                attempt!(self, self.command(json!({"type":"clone"}), ctx));
                ui.close();
            }
            if ui
                .button(l.t("Export HTML", "导出 HTML", "Экспорт HTML"))
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .set_file_name("session.html")
                    .save_file()
                {
                    attempt!(
                        self,
                        self.command(json!({"type":"export_html","outputPath":p}), ctx)
                    );
                }
                ui.close();
            }
        });
    }
    fn pick_folder(&mut self) {
        if let Some(p) = rfd::FileDialog::new().pick_folder() {
            attempt!(self, self.open_project(&p, true));
        }
    }
    fn shortcuts(&mut self, ctx: &egui::Context) {
        self.pane_shortcuts(ctx);
        if !self.settings
            && !self.palette
            && !self.term_focus
            && let Some(id) = self.selected
        {
            let c = &mut self.chats[id];
            if c.queued.is_empty()
                || !ctx.memory(|m| m.has_focus(crate::completions::editor_id(id)))
            {
                c.timeline.global_keys(ctx);
            }
        }
        let (term, search, new, open, settings, abort, close) = ctx.input(|i| {
            let m = i.modifiers;
            (
                (m.ctrl || m.command) && i.key_pressed(Key::Backtick),
                m.command && i.key_pressed(Key::K),
                m.command && !m.shift && i.key_pressed(Key::N),
                m.command && i.key_pressed(Key::O),
                m.command && i.key_pressed(Key::Comma),
                i.key_pressed(Key::Escape),
                (m.mac_cmd || (m.command || m.ctrl) && m.shift) && i.key_pressed(Key::W),
            )
        });
        if ctx.input(|i| {
            (i.modifiers.command || i.modifiers.ctrl)
                && i.modifiers.shift
                && !i.modifiers.alt
                && i.key_pressed(Key::N)
        }) {
            self.notifications.open = true;
        }
        if term {
            attempt!(self, self.toggle_terminal(ctx));
        }
        if close && self.term_show && !self.terminals.is_empty() {
            self.close_pane();
        }
        if search {
            self.palette = !self.palette;
        }
        if new {
            if self.project.is_none() {
                attempt!(self, self.temp_chat());
            } else {
                attempt!(self, self.new_chat());
            }
        }
        if open {
            self.pick_folder();
        }
        if settings {
            self.settings = !self.settings;
        }
        if abort && self.selected.is_some_and(|id| self.completions.open(id)) {
            self.completions.dismiss();
            return;
        }
        if abort && self.completions.picker.is_some() {
            self.completions.picker = None;
            return;
        }
        if abort && !(self.term_show && self.term_focus) {
            if self.notifications.open {
                self.notifications.open = false;
            } else if self.palette {
                self.palette = false;
            } else if self.settings {
                self.settings = false;
            } else if self.rename.is_some() {
                self.rename = None;
            } else if let Some(i) = self.selected {
                if !self.chats[i].dialog.is_empty() {
                    self.chats[i].reply_dialog(json!({"cancelled":true}));
                } else if self.chats[i].busy {
                    attempt!(self, self.command(json!({"type":"abort"}), ctx));
                }
            }
        }
    }
    fn sidebar_ui(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        let width = self
            .config
            .get("panelWidths")
            .and_then(|p| p["sidebar"].as_f64())
            .unwrap_or(222.) as f32;
        egui::SidePanel::left("projects")
            .default_width(width)
            .width_range(165.0..=450.0)
            .resizable(true)
            .frame(egui::Frame::new().fill(chrome_color(ctx)).inner_margin(10))
            .show(ctx, |ui| {
                if ui
                    .button(l.t("Open folder", "打开文件夹", "Открыть папку"))
                    .clicked()
                {
                    self.pick_folder();
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(l.t("Search sessions", "搜索会话", "Поиск сеансов"))
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.weak(l.t("Projects", "项目", "Проекты"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("↻").clicked() {
                            self.refresh_sessions();
                        }
                        if ui
                            .small_button("+")
                            .on_hover_text(l.t("New session", "新会话", "Новый сеанс"))
                            .clicked()
                        {
                            if self.project.is_some() {
                                attempt!(self, self.new_chat());
                            } else {
                                attempt!(self, self.temp_chat());
                            }
                        }
                    });
                });
                let mut pick = None;
                let mut session = None;
                let mut select = None;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for root in &self.recent {
                            let current = self.project.as_ref() == Some(root);
                            if ui
                                .selectable_label(current, RichText::new(file_label(root)).strong())
                                .on_hover_text(root.display().to_string())
                                .clicked()
                            {
                                pick = Some(root.clone());
                            }
                            if !current {
                                continue;
                            }
                            ui.indent(("chats", root), |ui| {
                                let query = self.search.trim().to_lowercase();
                                for (id, c) in self
                                    .chats
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, c)| c.file.is_none() && c.root == *root)
                                {
                                    if c.title.to_lowercase().contains(&query)
                                        && ui
                                            .selectable_label(self.selected == Some(id), &c.title)
                                            .clicked()
                                    {
                                        select = Some(id);
                                    }
                                }
                                if let Some(list) = self.index.get(root) {
                                    for (file, info) in list {
                                        let title = info.title();
                                        if !query.is_empty()
                                            && !title.to_lowercase().contains(&query)
                                            && !info.first.to_lowercase().contains(&query)
                                        {
                                            continue;
                                        }
                                        let selected = self
                                            .selected
                                            .and_then(|id| self.chats[id].file.as_ref())
                                            == Some(file);
                                        let resp = ui
                                            .add(
                                                egui::Button::selectable(
                                                    selected,
                                                    egui::WidgetText::from(title),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click_and_drag()),
                                            )
                                            .on_hover_text(title);
                                        #[cfg(feature = "qa-input")]
                                        if title == "PI_HISTORY_0001"
                                            && let Some(driver) = &mut self.qa_input
                                        {
                                            driver.history_session = Some(resp.rect.center());
                                        }
                                        if resp.drag_started() {
                                            egui::DragAndDrop::set_payload(
                                                ctx,
                                                crate::split_ui::Drag::Session(
                                                    file.clone(),
                                                    title.to_owned(),
                                                ),
                                            );
                                        }
                                        if resp.clicked() {
                                            session = Some((file.to_owned(), title.to_owned()));
                                        }
                                    }
                                }
                            });
                        }
                    });
                if let Some(root) = pick {
                    attempt!(self, self.open_project(&root, true));
                }
                if let Some((f, t)) = session {
                    let beside = ctx.input(|i| i.modifiers.command);
                    attempt!(
                        self,
                        self.open_pane_file(
                            f,
                            t,
                            self.workspace.layout.active,
                            beside.then_some(crate::split::Side::Right)
                        )
                    );
                }
                if let Some(id) = select {
                    if ctx.input(|i| i.modifiers.command) {
                        attempt!(
                            self,
                            self.open_pane(
                                self.workspace.layout.active,
                                crate::split::Side::Right,
                                Some(id)
                            )
                        );
                    } else {
                        self.select_chat(id);
                    }
                }
            });
    }
    fn timeline_ui(&mut self, ui: &mut Ui, id: usize) {
        let palette = crate::theme::current(ui.ctx());
        let c = &mut self.chats[id];
        let l = self.lang;
        let size = self
            .config
            .get("timelineVisibleTurns")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .unwrap_or(10)
            .clamp(1, 200) as usize;
        let total = c.history.active.len() + c.tail.len();
        let tree_jump = if self.selected == Some(id) && c.history.loaded {
            self.jump.take().and_then(|target| {
                c.history
                    .active
                    .iter()
                    .position(|&i| c.history.rows[i].id == target)
            })
        } else {
            None
        };
        if tree_jump.is_some() {
            c.timeline_start = 0;
        }
        c.timeline
            .index(&c.history, &c.tail, c.revision, c.timeline_start);
        if c.timeline.count() >= 2 {
            egui::SidePanel::right(egui::Id::new(("scrubber-panel", id)))
                .resizable(false)
                .exact_width(20.)
                .show_separator_line(false)
                .frame(egui::Frame::NONE)
                .show_inside(ui, |ui| {
                    #[cfg(feature = "qa-input")]
                    if let Some(driver) = &mut self.qa_input {
                        driver.history_rail =
                            Some(ui.available_rect_before_wrap().shrink2(egui::vec2(1., 2.)));
                    }
                    c.timeline.rail(ui, id, l, &c.history, &c.tail);
                });
        }
        let jump = tree_jump.or_else(|| c.timeline.pending.take());
        if let Some(row) = jump {
            c.timeline.seek(row, size, c.timeline_start, total);
        }
        let page = c.timeline.rows(size, c.timeline_start, total);
        let scroll_input = ui.rect_contains_pointer(ui.available_rect_before_wrap())
            && ui.input(|i| {
                i.raw_scroll_delta.y != 0.
                    || i.pointer.primary_pressed()
                    || i.pointer.is_decidedly_dragging()
            });
        if jump.is_none() && scroll_input {
            c.timeline.pinned = false;
        }
        let mut reading_row = None;
        let mut pull_older = false;
        let mut pull_newer = false;
        let out = egui::ScrollArea::vertical()
            .id_salt(("timeline", id, c.timeline.epoch))
            .stick_to_bottom(jump.is_none() && !c.timeline.pinned && page.end == total)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let available = ui.available_rect_before_wrap();
                let width = palette
                    .width
                    .unwrap_or(available.width())
                    .min(available.width());
                let rect = available.shrink2(egui::vec2((available.width() - width) * 0.5, 0.));
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(Layout::top_down(Align::Min)),
                    |ui| {
                        ui.set_width(width);
                        if c.history.active.is_empty()
                            && c.tail.is_empty()
                            && c.partial.is_empty()
                            && !c.busy
                        {
                            ui.add_space(24.);
                            ui.weak(l.t("New conversation", "新对话", "Новый диалог"));
                        }
                        if page.start > c.timeline_start {
                            pull_older = ui
                                .button(l.t(
                                    "Show older turns",
                                    "显示更早的对话",
                                    "Показать предыдущие сообщения",
                                ))
                                .clicked();
                        }
                        let reading_line = ui.clip_rect().top() + ui.clip_rect().height() * 0.4;
                        for ordinal in page.clone() {
                            let Some(row) = crate::timeline::row_at(&c.history, &c.tail, ordinal)
                            else {
                                break;
                            };
                            let r = match row.role.as_str() {
                                "user" => palette.user_message(
                                    ui,
                                    &row.text,
                                    row.parts
                                        .iter()
                                        .any(|p| matches!(p, crate::sessions::Part::Image(_))),
                                    |ui| {
                                        for part in &row.parts {
                                            if let crate::sessions::Part::Image(im) = part {
                                                self.media.thumbnail(
                                                    ui,
                                                    c.file.as_deref(),
                                                    &row.id,
                                                    im,
                                                );
                                            }
                                        }
                                    },
                                ),
                                "toolResult" | "bashExecution" => {
                                    egui::CollapsingHeader::new(if row.role == "toolResult" {
                                        if row.tool_name.is_empty() {
                                            "Tool result"
                                        } else {
                                            row.tool_name.as_str()
                                        }
                                    } else {
                                        "Shell"
                                    })
                                    .id_salt(("tool", id, ordinal))
                                    .show(ui, |ui| {
                                        if !row.text.is_empty() {
                                            ui.monospace(&row.text);
                                        }
                                        for part in &row.parts {
                                            if let crate::sessions::Part::Image(im) = part {
                                                self.media.thumbnail(
                                                    ui,
                                                    c.file.as_deref(),
                                                    &row.id,
                                                    im,
                                                );
                                            }
                                        }
                                    })
                                    .header_response
                                }
                                "assistant" | "custom_message" => {
                                    ui.push_id(("message", id, ordinal), |ui| {
                                        palette.prose_style(ui);
                                        for (k, part) in row.parts.iter().enumerate() {
                                            ui.push_id(k, |ui| match part {
                                                crate::sessions::Part::Text(span) => {
                                                    egui_commonmark::CommonMarkViewer::new().show(
                                                        ui,
                                                        &mut self.md,
                                                        &row.text[span.clone()],
                                                    );
                                                }
                                                crate::sessions::Part::Thinking(v) => {
                                                    ui.collapsing(
                                                        l.t("Thinking", "思考过程", "Рассуждение"),
                                                        |ui| ui.label(v),
                                                    );
                                                }
                                                crate::sessions::Part::Tool {
                                                    id: tool_id,
                                                    name,
                                                    args,
                                                } => {
                                                    crate::adapters::tool_card(
                                                        ui,
                                                        &self.adapters,
                                                        l,
                                                        name,
                                                        args,
                                                        c.tool_result(tool_id),
                                                    );
                                                }
                                                crate::sessions::Part::Image(im) => {
                                                    self.media.thumbnail(
                                                        ui,
                                                        c.file.as_deref(),
                                                        &row.id,
                                                        im,
                                                    );
                                                }
                                            });
                                        }
                                    })
                                    .response
                                }
                                _ => ui.label(&row.text),
                            };
                            #[cfg(feature = "qa-input")]
                            if row.role == "user"
                                && r.rect.intersects(ui.clip_rect())
                                && let Some(driver) = &mut self.qa_input
                            {
                                driver.history_visible(&row.text, c.timeline.active, ui.ctx());
                            }
                            if row.role == "user" && r.rect.top() <= reading_line {
                                reading_row = Some(ordinal);
                            }
                            if jump == Some(ordinal) {
                                r.scroll_to_me_animation(
                                    Some(Align::Min),
                                    egui::style::ScrollAnimation::none(),
                                );
                            }
                            ui.add_space(8.);
                        }
                        if page.end < total {
                            pull_newer = ui
                                .button(l.t(
                                    "Show newer turns",
                                    "显示更新的对话",
                                    "Показать следующие сообщения",
                                ))
                                .clicked();
                            return;
                        }
                        if !c.thought.is_empty() {
                            ui.collapsing(
                                l.t("Thinking", "思考过程", "Рассуждение"),
                                |ui| ui.label(&c.thought),
                            );
                        }
                        for name in c.executing.values() {
                            ui.weak(format!(
                                "{} · {}",
                                name,
                                l.t("Running", "运行中", "Выполняется")
                            ));
                        }
                        if !c.partial.is_empty() {
                            ui.scope(|ui| {
                                palette.prose_style(ui);
                                ui.label(&c.partial);
                            });
                        }
                        if !c.notice.is_empty() {
                            ui.weak(&c.notice);
                        }
                        if !c.error.is_empty() {
                            ui.colored_label(ui.visuals().error_fg_color, &c.error);
                        }
                    },
                );
            });
        let bottom = out.state.offset.y + out.inner_rect.height() >= out.content_size.y - 8.;
        c.timeline
            .observed(reading_row.or(Some(page.start)), bottom);
        if page.start > c.timeline_start
            && scroll_input
            && out.state.offset.y <= 2.
            && ui.input(|i| i.raw_scroll_delta.y > 0.)
        {
            pull_older = true;
        }
        if pull_older {
            c.timeline.older(size, page.start);
        }
        if pull_newer {
            c.timeline.newer(size);
        }
        if c.timeline.pending.is_some() {
            ui.ctx().request_repaint();
        }
    }
    fn composer_ui(&mut self, ui: &mut Ui, ctx: &egui::Context, i: usize) {
        let l = self.lang;
        let mut send = false;
        let mut follow_up = false;
        let mut pull = false;
        let mut act = None;
        let mut attach = false;
        egui::Frame::group(ui.style()).corner_radius(12).inner_margin(10).show(ui,|ui|{
            ui.with_layout(Layout::top_down(Align::Min),|ui|{
                ui.set_width(ui.available_width());
                if !self.chats[i].attachments.is_empty(){
                    let mut remove=None;ui.horizontal_wrapped(|ui|for (k,p) in self.chats[i].attachments.iter().enumerate(){
                        if ui.small_button(format!("{} ×",file_label(p))).clicked(){remove=Some(k);}
                    });if let Some(k)=remove{self.chats[i].attachments.remove(k);}
                }
                let resp=self.editor(ui,ctx,i);
                if self.selected!=Some(i){return}
                #[cfg(feature="qa-input")]
                if let Some(driver)=&mut self.qa_input{driver.composer=Some(resp.rect.center());}
                if std::mem::take(&mut self.editor_focus){resp.request_focus();self.term_focus=false;}
                if resp.clicked(){self.term_focus=false;}
                if resp.has_focus()&&!self.term_focus{
                    send=ctx.input(|inp|inp.key_pressed(Key::Enter)&&!inp.modifiers.shift&&!inp.modifiers.command);
                    follow_up=ctx.input(|inp|inp.modifiers.alt);
                    if follow_up&&ctx.input(|inp|inp.key_pressed(Key::ArrowUp)){pull=true;}
                    else if self.chats[i].history_input.is_some()||self.chats[i].draft.is_empty(){
                        if ctx.input(|inp|inp.key_pressed(Key::ArrowUp)){self.chats[i].history_step(true);}
                        if ctx.input(|inp|inp.key_pressed(Key::ArrowDown)){self.chats[i].history_step(false);}
                    }
                    if resp.changed(){self.chats[i].history_input=None;}

                }
                ui.horizontal(|ui|{
                    if ui.small_button("+").on_hover_text(l.t("Attach files","添加文件","Вложить файлы")).clicked(){attach=true;}
                    let model=if self.chats[i].model.is_empty(){l.t("Model","模型","Модель")}else{&self.chats[i].model};
                    let model_resp=ui.menu_button(model,|ui|{
                        egui::ScrollArea::vertical().max_height(320.).show(ui,|ui|{
                            for (p,m) in &self.chats[i].models{
                                if ui.button(format!("{p} / {m}")).clicked(){act=Some(json!({"type":"set_model","provider":p,"modelId":m}));ui.close();}
                            }
                        });
                    });if model_resp.response.clicked()&&self.chats[i].worker.is_none(){act=Some(json!({"type":"get_available_models"}));}
                    let thinking=if self.chats[i].thinking.is_empty(){l.t("Thinking","思考","Мышление")}else{&self.chats[i].thinking};
                    ui.menu_button(thinking,|ui|{
                        let levels=&self.chats[i].levels;
                        for lv in ["off","minimal","low","medium","high","xhigh"]{
                            if !levels.is_empty()&&!levels.iter().any(|s|s==lv){continue;}
                            if ui.button(lv).clicked(){act=Some(json!({"type":"set_thinking_level","level":lv}));ui.close();}
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                        if ui.button(if self.chats[i].busy{l.t("Steer","引导","Уточнить")}else{l.t("Send","发送","Отправить")}).clicked(){send=true;follow_up=false;}
                        if self.chats[i].busy&&ui.small_button(l.t("Queue","排队","В очередь")).clicked(){send=true;follow_up=true;}
                        if self.chats[i].busy&&ui.button(l.t("Stop","停止","Стоп")).clicked(){act=Some(json!({"type":"abort"}));}
                    });
                });
            });
        });
        if attach {
            if let Some(paths) = rfd::FileDialog::new().pick_files() {
                self.chats[i].attachments.extend(paths);
            }
        }
        for f in ctx.input(|v| v.raw.dropped_files.clone()) {
            if let Some(p) = f.path {
                self.chats[i].attachments.push(p);
            }
        }
        if let Some(cmd) = act {
            attempt!(self, self.command(cmd, ctx));
        }
        if pull {
            attempt!(self, self.chats[i].pull_last_queued(&self.paths, ctx));
        }
        if send {
            attempt!(self, self.send(ctx, follow_up));
        }
    }
    fn dialogs(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        if self.settings {
            let mut open = true;
            egui::Window::new(l.t("Settings", "设置", "Настройки"))
                .open(&mut open)
                .collapsible(false)
                .min_width(350.)
                .show(ctx, |ui| {
                    if !self.preferences_contents(ui, ctx) {
                        return;
                    }
                    ui.label(l.t("Language", "界面语言", "Язык"));
                    ui.horizontal(|ui| {
                        for (lang, title) in [
                            (Lang::En, "English"),
                            (Lang::Zh, "简体中文"),
                            (Lang::Ru, "Русский"),
                        ] {
                            if ui.selectable_label(self.lang == lang, title).clicked() {
                                self.lang = lang;
                                attempt!(self, self.setting("language", json!(lang.code())));
                            }
                        }
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(l.t(
                            "Visible conversation turns",
                            "显示的对话轮数",
                            "Видимые ходы",
                        ));
                        let mut count = self
                            .config
                            .get("timelineVisibleTurns")
                            .and_then(Value::as_u64)
                            .unwrap_or(10)
                            .clamp(1, 200);
                        if ui
                            .add(egui::DragValue::new(&mut count).range(1..=200))
                            .changed()
                        {
                            attempt!(self, self.setting("timelineVisibleTurns", json!(count)));
                        }
                    });
                    let mut fixed = self
                        .config
                        .get("recentProjectsFixedOrder")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if ui
                        .checkbox(
                            &mut fixed,
                            l.t(
                                "Keep project order fixed",
                                "固定项目顺序",
                                "Фиксировать порядок проектов",
                            ),
                        )
                        .changed()
                    {
                        attempt!(self, self.setting("recentProjectsFixedOrder", json!(fixed)));
                    }
                    ui.separator();
                    for (key, label, default, min) in [
                        (
                            "maxSessionWorkers",
                            l.t(
                                "Maximum session workers",
                                "会话进程上限",
                                "Максимум процессов",
                            ),
                            4u64,
                            1u64,
                        ),
                        (
                            "sessionWorkerIdleTimeoutMinutes",
                            l.t(
                                "Idle timeout in minutes (0 = keep)",
                                "后台空闲回收分钟数（0 为保留）",
                                "Таймаут простоя в минутах (0 = бессрочно)",
                            ),
                            15,
                            0,
                        ),
                    ] {
                        let mut value = self
                            .config
                            .get(key)
                            .and_then(Value::as_u64)
                            .unwrap_or(default);
                        ui.horizontal(|ui| {
                            ui.label(label);
                            if ui
                                .add(egui::DragValue::new(&mut value).range(min..=9007199254740991))
                                .changed()
                            {
                                attempt!(self, self.setting(key, json!(value)));
                            }
                        });
                    }
                    ui.weak(self.paths.agent.display().to_string());
                });
            self.settings &= open;
        }
        if let Some((_, text)) = &mut self.label_edit {
            let mut open = true;
            let mut save = false;
            egui::Window::new(l.t("Message label", "消息标签", "Метка сообщения"))
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(text);
                    save = ui.button(l.t("Save", "保存", "Сохранить")).clicked();
                });
            if save {
                if let Some((entry, text)) = self.label_edit.take() {
                    let label = (!text.trim().is_empty()).then_some(text.trim());
                    attempt!(
                        self,
                        self.command(
                            json!({"type":"desktop_label","entryId":entry,"label":label}),
                            ctx
                        )
                    );
                }
            } else if !open {
                self.label_edit = None;
            }
        }
        if self.palette {
            let mut open = true;
            let mut pick = None;
            egui::Window::new(l.t("Command palette", "命令面板", "Команды"))
                .open(&mut open)
                .show(ctx, |ui| {
                    let resp = ui.text_edit_singleline(&mut self.palette_filter);
                    if self.branch_panel.status.is_some() {
                        let label = l.t(
                            "Switch branch or worktree",
                            "切换分支或工作树",
                            "Ветки и рабочие деревья",
                        );
                        if label
                            .to_lowercase()
                            .contains(&self.palette_filter.to_lowercase())
                            && ui.button(label).clicked()
                        {
                            self.show_branches();
                            self.palette = false;
                        }
                    }
                    if resp.gained_focus() {
                        self.term_focus = false;
                    }
                    for d in [
                        Dock::Browser,
                        Dock::Review,
                        Dock::Files,
                        Dock::Tree,
                        Dock::Run,
                        Dock::Context,
                    ] {
                        let label = tab_name(d, l);
                        if label
                            .to_lowercase()
                            .contains(&self.palette_filter.to_lowercase())
                            && ui.button(label).clicked()
                        {
                            pick = Some(d);
                        }
                    }
                });
            self.palette = open;
            if let Some(d) = pick {
                attempt!(self, self.open_dock(d));
                self.palette = false;
            }
        }
        if let Some(name) = &mut self.rename {
            let mut accept = false;
            let mut open = true;
            egui::Window::new(l.t("Rename session", "重命名会话", "Переименовать сеанс"))
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(name);
                    accept = ui.button(l.t("Save", "保存", "Сохранить")).clicked();
                });
            if accept {
                let name = self.rename.take().unwrap();
                attempt!(
                    self,
                    self.command(json!({"type":"set_session_name","name":name}), ctx)
                );
            } else if !open {
                self.rename = None;
            }
        }
        let Some(i) = self.selected else { return };
        let Some(d) = self.chats[i].dialog.front_mut() else {
            return;
        };
        let mut answer = None;
        egui::Window::new(d.req["title"].as_str().unwrap_or("Pi"))
            .id("extension-dialog".into())
            .collapsible(false)
            .show(ctx, |ui| {
                if let Some(msg) = d.req["message"].as_str() {
                    ui.label(msg);
                }
                match d.req["method"].as_str() {
                    Some("confirm") => {
                        ui.horizontal(|ui| {
                            for (v, label) in [
                                (true, l.t("Yes", "是", "Да")),
                                (false, l.t("No", "否", "Нет")),
                            ] {
                                if ui.button(label).clicked() {
                                    answer = Some(json!({"confirmed":v}));
                                }
                            }
                        });
                    }
                    Some("select") => {
                        for item in d.req["options"].as_array().into_iter().flatten() {
                            if let Some(s) = item.as_str() {
                                if ui.button(s).clicked() {
                                    answer = Some(json!({"value":s}));
                                }
                            }
                        }
                    }
                    _ => {
                        ui.text_edit_multiline(&mut d.input);
                        if ui.button(l.t("Submit", "提交", "Отправить")).clicked() {
                            answer = Some(json!({"value":d.input}));
                        }
                    }
                }
                if ui.button(l.t("Cancel", "取消", "Отмена")).clicked() {
                    answer = Some(json!({"cancelled":true}));
                }
            });
        if let Some(a) = answer {
            self.chats[i].reply_dialog(a);
        }
    }
}
