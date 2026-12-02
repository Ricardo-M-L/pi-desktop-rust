pub(crate) mod collation;
mod composer_drop;
mod extension_dialog;
mod welcome;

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
pub fn tab_name(d: &Dock, l: Lang) -> &str {
    match d {
        Dock::Adapter(id) => id,
        Dock::Github => "GitHub",
        Dock::Canvas => l.t("Canvas", "画布", "Холст"),
        Dock::Browser => l.t("Browser", "浏览器", "Браузер"),
        Dock::Review => l.t("Review", "审查", "Обзор"),
        Dock::Files => l.t("Files", "文件", "Файлы"),
        Dock::Tree => l.t("Tree", "会话树", "Дерево"),
        Dock::Run => l.t("Run", "运行", "Запуск"),
        Dock::Context => l.t("Context", "上下文", "Контекст"),
        Dock::Worktrees => l.t("Worktrees", "工作树", "Рабочие деревья"),
    }
}
fn has_material(ctx: &egui::Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<bool>(egui::Id::new("pi-window-material"))
            .unwrap_or(false)
    })
}
fn chrome_fill(ctx: &egui::Context, color: egui::Color32) -> egui::Color32 {
    if has_material(ctx) {
        egui::Color32::TRANSPARENT
    } else {
        crate::background::surface(ctx, color)
    }
}
pub fn chrome_color(ctx: &egui::Context) -> egui::Color32 {
    chrome_fill(ctx, crate::theme::current(ctx).sidebar)
}
fn material_content(ctx: &egui::Context, color: egui::Color32) -> egui::Color32 {
    if has_material(ctx) {
        color.gamma_multiply(0.88)
    } else {
        color
    }
}
pub fn frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::new()
        .fill(crate::background::surface(
            ctx,
            material_content(ctx, ctx.style().visuals.panel_fill),
        ))
        .inner_margin(egui::Margin::symmetric(12, 8))
}
impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.window_material.effective() == crate::window_material::Material::None {
            visuals.panel_fill.to_opaque().to_normalized_gamma_f32()
        } else {
            [0.; 4]
        }
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.flush_window_bounds();
        if let Err(error) = self.save_workspace() {
            eprintln!("Cannot save workspace layout: {error}");
        }
    }
    #[cfg(any(target_os = "linux", feature = "qa-input"))]
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(target_os = "linux")]
        if let Some(watch) = &self.system_appearance {
            watch.apply(raw);
        }
        #[cfg(feature = "qa-input")]
        if let Some(driver) = &mut self.qa_input {
            driver.input(_ctx, raw);
        }
    }
    fn update(&mut self, ctx: &egui::Context, native_frame: &mut eframe::Frame) {
        self.track_window_bounds(ctx);
        self.dock.narrow = ctx.content_rect().width() < 1100.;
        self.canvas.rects.clear();
        if self.themes.snippets.poll() | std::mem::take(&mut self.themes.fonts.pending) {
            self.apply_style(ctx);
        }
        self.browser.poll();
        if std::mem::take(&mut self.browser.close_dock) && self.dock.shows(Dock::Browser) {
            self.dock.close(Dock::Browser);
            self.layout_dirty();
        }
        self.poll(ctx);
        self.poll_worktree_actions(ctx);
        self.poll_voice(ctx);
        self.shortcuts(ctx);
        let previous = self.window_material.effective();
        let effective = self
            .window_material
            .sync(native_frame, crate::theme::current(ctx).window_material);
        if previous != effective {
            ctx.data_mut(|d| {
                d.insert_temp(
                    egui::Id::new("pi-window-material"),
                    effective != crate::window_material::Material::None,
                )
            });
            ctx.request_repaint();
        }
        self.themes.paint_background(ctx, &self.config, &self.paths.desktop);
        if self.settings {
            self.settings_page(ctx);
        } else {
            self.workspace_frame(ctx);
        }
        self.dialogs(ctx);
        #[cfg(feature = "qa-input")]
        self.report_panel_layout(ctx);
        if !self.settings {
            self.preferences.search.clear();
            self.close_resource_settings();
            self.preferences.panels.draft = None;
            self.preferences.worker_draft = None;
            self.preferences.adapter = None;
        }
        self.sidebar_dialogs(ctx);
        self.sidebar_project_dialog(ctx);
        self.live_theme_studio(ctx);
        self.finish_theme_preview(ctx);
        #[cfg(feature = "qa-input")]
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-theme-status")))
            .unwrap_or(false)
        {
            let palette = crate::theme::current(ctx);
            println!("PI_THEME {}", json!({
                "studio": self.themes.live_open,
                "mode": crate::theme::key(ctx.theme()),
                "material": format!("{:?}", self.window_material.effective()),
                "clearAlpha": self.clear_color(&ctx.style().visuals)[3],
                "chromeAlpha": chrome_color(ctx).a(),
                "contentAlpha": frame(ctx).fill.a(),
                "draftLength": self.selected.map(|i| self.chats[i].draft.len()),
                "safeMode": self.themes.disabled,
                "messageStyle": palette.message,
            }));
        }
        #[cfg(feature = "qa-input")]
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-adapter-status")))
            .unwrap_or(false)
        {
            let c = self.selected.map(|i| &self.chats[i]);
            println!("PI_ADAPTER {}", json!({
                "config": self.preferences.adapter.as_ref().filter(|_| self.settings).map(|p| p.adapter.id()),
                "context": self.dock.shows(Dock::Context),
                "notice": c.map(|c| &c.notice),
                "error": c.map(|c| &c.error),
                "draft": c.map(|c| &c.draft),
            }));
        }
        self.notification_windows(ctx);
        self.media.finish_frame(
            ctx, self.lang, self.selected.map(|id| (id, self.chats[id].file.as_deref())),
        );
        self.model_picker(ctx);
        self.branch_dialog(ctx);
        let overlay = self.window_overlay(ctx);
        if let Err(e) = self
            .browser
            .present(ctx, native_frame, &self.paths.desktop, overlay)
        {
            self.browser.error = e.to_string();
            ctx.request_repaint();
        }
        if !overlay && !self.browser.resizing {
            let result = self.browser.start_share(ctx, &self.paths.desktop, self.lang)
                .and_then(|pending| -> anyhow::Result<()> {
                    if let Some(job) = pending {
                        if self.selected.is_none() {
                            if self.project.is_some() { self.new_chat()?; } else { self.temp_chat()?; }
                        }
                        if let Some(i) = self.selected { self.chats[i].browser_shares.push_back(job); }
                    }
                    Ok(())
                });
            if let Err(error) = result { self.browser.error = error.to_string(); }
        }
        self.present_file_preview(ctx, native_frame, overlay);
        self.canvas.finish(ctx, native_frame, overlay, self.dock.shows(Dock::Canvas));
        self.finish_canvas_captures(ctx, overlay);
        if !self.terminals.is_empty() {
            let keyboard = ctx.memory(|m| m.focused());
            let visible = !overlay && self.term_show && ctx.input(|i| i.focused);
            for (tab_index, tab) in self.terminals.iter_mut().enumerate() {
                for (k, terminal) in tab.iter_mut().enumerate() {
                    let tab_visible = visible && tab_index == self.term_tab;
                    if !tab_visible && let Err(error) = terminal.hide_pointer() {
                        self.error = error.to_string();
                    }
                    let focused = tab_visible && self.term_focus && k == self.term_pane
                        && keyboard.is_some() && terminal.viewport_id == keyboard;
                    if let Err(error) = terminal.sync_focus(focused) {
                        self.error = error.to_string();
                    }
                }
            }
        }
        self.qa_frame(ctx);
    }
}
impl App {
    fn toolbar_button(&mut self, ui: &mut Ui, name: &str, tip: &str) -> bool {
        let icon = self.preferences.panels.navigation_icon(ui.ctx(),
            self.config.get("iconTheme").and_then(Value::as_str), name, 17.);
        let response = ui.add(egui::Button::image(icon).image_tint_follows_text_color(true)
            .frame_when_inactive(false).min_size(Vec2::splat(30.)));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(tip));
        #[cfg(feature = "qa-input")]
        crate::qa_input::target(ui.ctx(), tip, response.rect.center());
        response.on_hover_text(tip).clicked()
    }

    fn workspace_frame(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        egui::TopBottomPanel::top("header")
            .exact_height(46.)
            .frame(frame(ctx).fill(chrome_fill(ctx, crate::theme::current(ctx).frame)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.toolbar_button(ui, "PanelLeft", l.t("Toggle sidebar", "切换侧栏", "Боковая панель"))
                    {
                        self.sidebar = !self.sidebar;
                        attempt!(self, self.save_sidebar_size(false));
                    }
                    let palette = crate::theme::current(ctx);
                    crate::brand::mark(ui, 21., palette.ink, palette.chat);
                    ui.label(RichText::new("pi").strong().color(palette.ink));
                    if let Some(root) = &self.project {
                        ui.weak("/");
                        ui.label(file_label(root));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let waiting = self.chats.iter().filter(|c| !c.dialog.is_empty()).count();
                        self.notifications.button(ui, l, waiting);
                        if self.toolbar_button(ui, "Settings", l.t("Settings", "设置", "Настройки"))
                        {
                            self.preferences.section = crate::preferences::Section::General;
                            self.settings = true;
                        }
                        if self.toolbar_button(ui, "Terminal", l.t("Terminal", "终端", "Терминал")) {
                            attempt!(self, self.toggle_terminal(ctx));
                        }
                        if self.toolbar_button(ui, "PanelRight", l.t("Toggle right panel", "切换右侧面板", "Правая панель")) {
                            if self.dock.shown() { self.collapse_dock(); } else if self.dock.reopen() { attempt!(self, self.prepare_visible_docks()); } else { self.new_dock_tab(); }
                            self.layout_dirty();
                        }
                        for d in [
                            Dock::Canvas,
                            Dock::Files,
                            Dock::Tree,
                            Dock::Context,
                            Dock::Run,
                            Dock::Review,
                        ] {
                            let tab = ui.selectable_label(self.dock.shows(d.clone()), tab_name(&d, l));
                            #[cfg(feature = "qa-input")]
                            if d == Dock::Canvas {
                                crate::qa_input::target(ui.ctx(), "Open Canvas", tab.rect.center());
                            }
                            if tab.clicked() {
                                if self.dock.shows(d.clone()) {
                                    self.collapse_dock();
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
                        if let Some(n) = c.stats["tokens"]["total"].as_i64() {
                            ui.weak(format!("  {n} tokens"));
                        }
                    }
                    self.adapter_status_bar(ui);
                    self.background_button(ui);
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
                    if self.toolbar_button(ui, "Plus", l.t("New session", "新会话", "Новый сеанс"))
                    {
                        if self.project.is_none() {
                            attempt!(self, self.temp_chat());
                        } else {
                            attempt!(self, self.new_chat());
                        }
                    }
                    if self.toolbar_button(ui, "Search", l.t("Search", "搜索", "Поиск")) {
                        self.palette = true;
                        self.palette_filter.clear();
                    }
                    if self.toolbar_button(ui, "FolderTree", l.t("Workspace files", "项目文件", "Файлы проекта"))
                    {
                        attempt!(self, self.open_dock(Dock::Files));
                    }
                    if self.toolbar_button(ui, "Globe", l.t("Browser", "浏览器", "Браузер")) {
                        if self.dock.shows(Dock::Browser) {
                            self.collapse_dock();
                        } else {
                            attempt!(self, self.open_dock(Dock::Browser));
                        }
                    }
                    if self.toolbar_button(ui, "GitBranch", l.t("Review changes", "审查改动", "Изменения"))
                    {
                        attempt!(self, self.open_dock(Dock::Review));
                    }
                });
            });
        self.poll_divider(ctx, ctx.available_rect());
        if self.sidebar {
            self.sidebar_ui(ctx);
        }
        // The terminal spans the chat and the right dock; the project sidebar remains full height.
        if self.term_show {
            self.terminal_ui(ctx);
        }
        self.poll_panel_rail(ctx);
        if !self.dock.shows(Dock::Browser) {
            self.browser.expanded = false;
        }
        // Choose one container per frame so the native page stays mounted only once.
        let expanded_browser = self.browser.expanded;
        if self.dock.shown() {
            if !expanded_browser {
                self.dock_ui(ctx);
            }
        } else if self.config.get("rightPanelRailIcons").and_then(Value::as_bool) == Some(true) {
            self.collapsed_panel_rail(ctx);
        }
        if !expanded_browser
            && let Some(c) = self.selected.and_then(|i| self.chats.get(i))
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
            .show(ctx, |ui| {
                crate::background::content(ui);
                if expanded_browser {
                    self.dock_contents(ui);
                } else if self.dock.shows(Dock::Canvas) && self.canvas.expanded {
                    self.canvas_panel(ui, true);
                } else if self.dock.shows(Dock::Files) && self.files.expanded {
                    self.expanded_file_preview(ui);
                } else {
                    self.workspace_ui(ui, ctx);
                }
            });
    }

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
        if active && self.chats[i].welcome().is_some() {
            self.welcome_ui(ui, ctx, i);
            return;
        }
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
            + crate::queue_ui::height(&self.chats[i], ui)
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
        let height = self.chats[i].todos.height(ui.max_rect().height());
        if height > 0. {
            egui::TopBottomPanel::bottom(egui::Id::new(("composer-widgets",pane))).exact_height(height).resizable(false)
                .frame(egui::Frame::NONE).show_inside(ui,|ui|{
                    let width = crate::theme::current(ctx).composer_width.unwrap_or(820.);
                    let inset = ((ui.available_width() - width) / 2.).max(0.);
                    let rect = ui.available_rect_before_wrap().shrink2(egui::vec2(inset,0.));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect),|ui|self.chats[i].todos.show(ui,self.lang,height));
                });
        }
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
    pub(crate) fn pick_folder(&mut self) {
        if let Some(p) = rfd::FileDialog::new().pick_folder() {
            attempt!(self, self.open_project(&p, true));
        }
    }
    fn window_overlay(&self, ctx: &egui::Context) -> bool {
        self.sidebar_data.dialog_open()
            || self.settings
            || self.themes.live_open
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
                .is_some_and(|id| self.chats[id].dialog.front().is_some_and(|d| !d.deferred))
    }
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.dock.shows(Dock::Browser) && !self.window_overlay(ctx) {
            self.browser.host_shortcuts(ctx);
        } else {
            self.browser.chrome_rect = None;
        }
        if self.sidebar_data.dialog_open() { return; }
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
            self.close_terminal_pane(ctx, self.term_pane);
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
            if !self.settings {
                self.preferences.section = crate::preferences::Section::General;
            }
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
            } else if self.themes.live_open {
                self.themes.live_open = false;
            } else if self.rename.is_some() {
                self.rename = None;
            } else if let Some(i) = self.selected {
                if let Some(dialog) = self.chats[i].dialog.front_mut() && !dialog.deferred {
                    if dialog.review.is_some() {
                        dialog.deferred = true;
                    } else {
                        self.answer_front_dialog(i, json!({"cancelled":true}));
                    }
                } else if self.chats[i].busy {
                    attempt!(self, self.command(json!({"type":"abort"}), ctx));
                }
            }
        }
    }
    fn timeline_ui(&mut self, ui: &mut Ui, id: usize) {
        let mut message_action = None;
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
                            if row.interrupted.is_some()
                                && c.timeline.reply_superseded(&c.history, &c.tail, ordinal)
                            {
                                continue;
                            }
                            let r = match row.role.as_str() {
                                "user" => self.media.user_message(
                                    ui, &palette, row, &c.root, &self.paths.desktop, c.file.as_deref(),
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
                                        if let Some(banner) = row.interrupted.as_deref().and_then(|s| s.banner(l, row)) {
                                            ui.colored_label(ui.visuals().warn_fg_color, banner);
                                        }
                                        for (k, part) in row.parts.iter().enumerate() {
                                            ui.push_id(k, |ui| match part {
                                                crate::sessions::Part::Text(span) => {
                                                    crate::file_view::chat_markdown(
                                                        ui, &mut self.md, &row.text[span.clone()], &c.root, l,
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
                            if let Some(action) = crate::message_actions::controls(
                                ui, &r, row, c.busy, c.navigating(), l,
                            ) {
                                message_action = Some(match action {
                                    crate::message_actions::Action::Rewind(_) if row.interrupted.is_some() => {
                                        crate::message_actions::Action::Rewind(
                                            crate::reply_status::rewind_target(c, ordinal, row).to_owned(),
                                        )
                                    }
                                    other => other,
                                });
                            }
                            #[cfg(feature = "qa-input")]
                            if row.role == "assistant"
                                && row.text == "PI_PASTE_IMAGE_OK"
                                && r.rect.intersects(ui.clip_rect())
                            {
                                crate::qa_input::target(ui.ctx(), "Pasted image reply", r.rect.center());
                            }
                            #[cfg(feature = "qa-input")]
                            if row.role == "assistant"
                                && row.text == "PI_REVIEW_LINE_RECEIPT"
                                && self.qa_input.is_some()
                            {
                                crate::qa_input::target_widget(ui, &r, "Review line receipt");
                            }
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
                        if let Some(retry) = &c.retry {
                            ui.colored_label(ui.visuals().warn_fg_color, retry.label(l));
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
        if let Some(action) = message_action
            && let Err(error) = self.apply_message_action(id, action, ui.ctx())
        {
            self.chats[id].error = error.to_string();
        }
    }
    fn composer_ui(&mut self, ui: &mut Ui, ctx: &egui::Context, i: usize) {
        if self.chats[i].preview_parent.is_some() {
            self.subagent_preview_composer(ui, i);
            return;
        }
        let l = self.lang;
        let mut send = false;
        let mut follow_up = false;
        let mut pull = false;
        let mut act = None;
        let mut attach = false;
        let chrome = &crate::theme::current(ctx).composer_style;
        chrome.frame(egui::Frame::group(ui.style()).corner_radius(12).inner_margin(10)).show(ui,|ui|{
            ui.with_layout(Layout::top_down(Align::Min),|ui|{
                ui.set_width(ui.available_width());
                if !self.chats[i].attachments.is_empty(){
                    let mut remove=None;ui.horizontal_wrapped(|ui|for (k,p) in self.chats[i].attachments.iter().enumerate(){
                        let response = if let Some((label, title)) = self.chats[i].inline.line_chip(k) {
                            let button = ui.small_button(format!("{label} ×"));
                            #[cfg(feature="qa-input")]
                            crate::qa_input::target_widget(ui, &button, &format!("Remove line reference {}", title.lines().next().unwrap_or_default()));
                            button.on_hover_text(title)
                        } else {
                            let name = file_label(p);
                            let label = crate::browser::share::file_label(&name, l).unwrap_or(&name);
                            ui.add(egui::Button::new(format!("{label} ×")).small().truncate()).on_hover_text(p.display().to_string())
                        };
                        if response.clicked() { remove = Some(k); }
                    });if let Some(k)=remove{self.chats[i].remove_attachment(k);}
                }
                crate::queue_ui::show(ui, &self.chats[i], l);
                let recording = self.voice_busy(i);
                let edit_height = self.chats[i].draft.lines().count().clamp(2, 7) as f32 * 17.;
                let resp = egui::ScrollArea::vertical().id_salt(("composer-text", i))
                    .max_height(edit_height).min_scrolled_height(0.).auto_shrink([false, true])
                    .show(ui, |ui| {
                        if recording {
                            ui.add_enabled_ui(false, |ui| {
                                self.chats[i].show_draft(ui, crate::completions::editor_id(i), "").0.response
                            }).inner
                        } else {
                            self.editor(ui,ctx,i)
                        }
                    }).inner;
                if self.selected!=Some(i){return}
                #[cfg(feature="qa-input")]
                if let Some(driver)=&mut self.qa_input{driver.composer=Some(resp.rect.intersect(resp.interact_rect).center());}
                if std::mem::take(&mut self.editor_focus){resp.request_focus();self.term_focus=false;}
                if resp.clicked(){self.term_focus=false;}
                if resp.has_focus()&&!self.term_focus&&!recording{
                    send=ctx.input(|inp|inp.key_pressed(Key::Enter)&&!inp.modifiers.shift&&!inp.modifiers.command);
                    follow_up=ctx.input(|inp|inp.modifiers.alt);
                    if follow_up&&ctx.input(|inp|inp.key_pressed(Key::ArrowUp)){pull=true;}
                    else if self.chats[i].history_input.is_some()||(self.chats[i].draft.is_empty()&&self.chats[i].inline.count()==0){
                        if ctx.input(|inp|inp.key_pressed(Key::ArrowUp)){self.chats[i].history_step(true);}
                        if ctx.input(|inp|inp.key_pressed(Key::ArrowDown)){self.chats[i].history_step(false);}
                    }
                    if resp.changed(){self.chats[i].history_input=None;}

                }
                ui.horizontal(|ui|{
                    if self.branch_panel.status.is_some() {
                        let worktrees = ui.small_button("⑂").on_hover_text(l.t("Worktrees", "工作树", "Рабочие деревья"));
                        #[cfg(feature="qa-input")]
                        crate::qa_input::target_widget(ui, &worktrees, "Composer Worktrees");
                        if worktrees.clicked() { attempt!(self, self.open_dock(Dock::Worktrees)); }
                    }
                    if ui.small_button("+").on_hover_text(l.t("Attach files","添加文件","Вложить файлы")).clicked(){attach=true;}
                    self.composer_tools(ui,i);
                    let current_model=self.chats[i].draft_choice.model.as_ref().map(|(_,id)| id.as_str()).unwrap_or(&self.chats[i].model);
                    let model=self.home_state.model_label(current_model, self.chats[i].worker.is_some(), l.t("Select model","选择模型","Выбор модели"));
                    let model_resp=ui.menu_button(model,|ui|{
                        egui::ScrollArea::vertical().max_height(320.).show(ui,|ui|{
                            for (p,m) in &self.chats[i].models{
                                if ui.button(format!("{p} / {m}")).clicked(){act=Some(json!({"type":"set_model","provider":p,"modelId":m}));ui.close();}
                            }
                        });
                    });if act.is_none() && model_resp.response.clicked() && self.chats[i].worker.is_none() {act=Some(crate::rpc::available_models());}
                    let thinking=if self.chats[i].thinking.is_empty(){l.t("Thinking","思考","Мышление")}else{&self.chats[i].thinking};
                    ui.menu_button(thinking,|ui|{
                        let levels=&self.chats[i].levels;
                        for lv in ["off","minimal","low","medium","high","xhigh"]{
                            if !levels.is_empty()&&!levels.iter().any(|s|s==lv){continue;}
                            if ui.button(lv).clicked(){act=Some(json!({"type":"set_thinking_level","level":lv}));ui.close();}
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                        if self.voice_primary(i) {
                            self.voice_button(ui, i);
                        } else {
                            let submit = ui.button(if self.chats[i].busy {
                                l.t("Steer", "引导", "Уточнить")
                            } else {
                                l.t("Send", "发送", "Отправить")
                            });
                            #[cfg(feature = "qa-input")]
                            crate::qa_input::target_widget(ui, &submit, "Submit composer");
                            if submit.clicked() {
                                send = true;
                                follow_up = false;
                            }
                        }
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
        self.chats[i].attachments.extend(composer_drop::files(ui));
        if let Some(cmd) = act {
            attempt!(self, self.command(cmd, ctx));
        }
        if pull {
            attempt!(self, self.chats[i].restore_queue());
        }
        if send {
            attempt!(self, self.send(ctx, follow_up));
        }
    }
    pub(crate) fn general_settings(&mut self, ui: &mut Ui) {
        let l = self.lang;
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
            .unwrap_or(true);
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
        self.worker_settings(ui);
        ui.weak(self.paths.agent.display().to_string());
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let l = self.lang;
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
                        Dock::Canvas,
                        Dock::Files,
                        Dock::Tree,
                        Dock::Run,
                        Dock::Context,
                    ] {
                        let label = tab_name(&d, l);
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
        let chat = &mut self.chats[i];
        let Some(d) = chat.dialog.front_mut() else {
            return;
        };
        if d.deferred {
            egui::Area::new(egui::Id::new("pending-image-review"))
                .anchor(egui::Align2::CENTER_TOP, egui::vec2(0., 52.)).show(ctx, |ui| {
                    let resume = ui.button(l.t("Resume image review", "继续图片审阅", "Продолжить просмотр"));
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &resume, "Resume image review");
                    if resume.clicked() {
                        d.deferred = false;
                    }
                });
            return;
        }
        if let Some(a) = extension_dialog::show(ctx, d, l, &chat.root) {
            self.answer_front_dialog(i, a);
        }
    }
}
