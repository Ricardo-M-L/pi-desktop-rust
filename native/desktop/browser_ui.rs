mod tab_menu;
mod address;
mod new_tab;
use crate::{
    app::Lang,
    browser::Browser,
    browser_store::{self, BLANK},
};
use eframe::egui::{self, Ui};
use std::path::Path;

fn target(ui: &Ui, r: &egui::Response, label: &str) {
    ui.ctx()
        .accesskit_node_builder(r.id, |node| node.set_label(label));
    #[cfg(feature = "qa-input")]
    crate::qa_input::target(ui.ctx(), label, r.rect.center());
}
fn button(ui: &mut Ui, symbol: &str, label: &str, enabled: bool) -> bool {
    let r = ui.add_enabled(enabled, egui::Button::new(symbol).small());
    target(ui, &r, label);
    r.on_hover_text(label).clicked()
}

fn focus_and_select(ui: &Ui, mut field: egui::text_edit::TextEditOutput) {
    field.response.request_focus();
    field.state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all(&field.galley)));
    field.state.store(ui.ctx(), field.response.id);
}

fn expand_button(ui: &mut Ui, lang: Lang, expanded: bool) -> bool {
    let label = if expanded {
        lang.t("Return to split view", "返回分栏视图", "Вернуться к разделённому виду")
    } else {
        lang.t("Expand browser over chat", "展开浏览器到聊天区", "Развернуть браузер поверх чата")
    };
    let button = ui.add(egui::Button::new("").small().selected(expanded).min_size(egui::vec2(23., 20.)));
    target(ui, &button, label);
    let (tail, head, wing) = if expanded { (6., 1., 4.5) } else { (1., 6., 2.5) };
    let stroke = egui::Stroke::new(1.4_f32, ui.visuals().text_color());
    for direction in [-1.0_f32, 1.] {
        let point = |x: f32, y: f32| button.rect.center() + egui::vec2(direction * x, -direction * y);
        ui.painter().line_segment([point(tail, tail), point(head, head)], stroke);
        ui.painter().line_segment([point(head, head), point(wing, head)], stroke);
        ui.painter().line_segment([point(head, head), point(head, wing)], stroke);
    }
    button.on_hover_text(label).clicked()
}

pub struct BookmarkEditor {
    id: String,
    title: String,
    url: String,
    folder: String,
}

impl Browser {
    fn navigate_address(&mut self, input: &str, engine: Option<&str>) -> anyhow::Result<()> {
        let url = browser_store::address(input, engine)?;
        if url != BLANK {
            self.navigate(&url)?;
        }
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut Ui, l: Lang, profile: &Path, engine: Option<&str>) {
        self.chrome_rect = Some(ui.available_rect_before_wrap().intersect(ui.clip_rect()));
        self.viewport.poll(ui.ctx(), profile);
        self.downloads.load(profile);
        if self.tabs.is_empty() {
            let _ = self.open(BLANK, false);
        }
        self.sync_history(ui.ctx(), profile);
        let mut pick = None;
        let mut close = None;
        let mut tab_action = None;
        let mut reopen = false;
        let mut create = None;
        egui::ScrollArea::horizontal()
            .id_salt("browser-tabs")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for tab in &self.tabs {
                        let fallback = if tab.private {
                            l.t("Private tab", "隐私标签页", "Приватная вкладка")
                        } else {
                            l.t("New tab", "新标签页", "Новая вкладка")
                        };
                        let title = if tab.title.trim().is_empty() {
                            fallback.to_owned()
                        } else {
                            tab.title.chars().take(24).collect()
                        };
                        let r = ui.selectable_label(self.active == Some(tab.id), {
                            let title = if tab.pinned {
                                format!("● {title}")
                            } else {
                                title
                            };
                            if tab.sleeping {
                                egui::RichText::new(format!("☾ {title}")).weak()
                            } else {
                                egui::RichText::new(title)
                            }
                        });
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target(
                            ui.ctx(),
                            &format!("Browser tab {}", tab.id),
                            r.rect.center(),
                        );
                        if r.clicked() {
                            pick = Some(tab.id);
                        }
                        if let Some(action) = tab_menu::show(r, l, tab, self.active == Some(tab.id))
                        {
                            tab_action = Some((tab.id, action));
                        }
                    }
                    if button(
                        ui,
                        "+",
                        l.t(
                            "New browser tab",
                            "新建浏览器标签页",
                            "Новая вкладка браузера",
                        ),
                        true,
                    ) {
                        create = Some(false);
                    }
                    if button(
                        ui,
                        "◈",
                        l.t(
                            "New private tab",
                            "新建隐私标签页",
                            "Новая приватная вкладка",
                        ),
                        true,
                    ) {
                        create = Some(true);
                    }
                    if button(
                        ui,
                        "×",
                        l.t(
                            "Close browser tab",
                            "关闭浏览器标签页",
                            "Закрыть вкладку браузера",
                        ),
                        self.active.is_some(),
                    ) {
                        close = self.active;
                    }
                    let menu = ui.menu_button("⋯", |ui| {
                        let text = l.t(
                            "Reopen closed tab",
                            "恢复刚关闭的标签页",
                            "Открыть закрытую вкладку",
                        );
                        reopen = tab_menu::item(
                            ui,
                            text,
                            "Reopen closed browser tab",
                            self.can_reopen(),
                        );
                    });
                    target(
                        ui,
                        &menu.response,
                        l.t("Browser tab actions", "标签页操作", "Действия с вкладками"),
                    );
                })
            });
        if let Some(id) = pick {
            self.focus(id);
        }
        if let Some((id, action)) = tab_action {
            self.tab_action(id, action);
        }
        if let Some(id) = close {
            self.close(id);
        }
        if let Some(private) = create {
            let _ = self.open(BLANK, private);
        }
        if reopen && let Err(error) = self.reopen_closed() {
            self.error = error.to_string();
        }
        let Some(index) = self.tabs.iter().position(|t| Some(t.id) == self.active) else {
            return;
        };
        let mut go = None;
        let mut nav = None;
        let mut zoom = None;
        let mut toggle_mark = false;
        let mut toggle_find = false;
        let mut annotate = false;
        self.address_box.local_servers(ui.ctx(), self.tabs[index].id, self.tabs[index].url == BLANK);
        let mut pick_address = None;
        ui.horizontal(|ui| {
            let t = &mut self.tabs[index];
            if button(
                ui,
                "←",
                l.t("Browser back", "浏览器后退", "Назад в браузере"),
                t.back,
            ) {
                nav = Some(-1);
            }
            if button(
                ui,
                "→",
                l.t("Browser forward", "浏览器前进", "Вперёд в браузере"),
                t.forward,
            ) {
                nav = Some(1);
            }
            if button(
                ui,
                "↻",
                l.t("Reload page", "重新加载页面", "Обновить страницу"),
                t.url != BLANK,
            ) {
                nav = Some(0);
            }
            pick_address = self.address_field(ui, index, l, engine);
            if button(
                ui,
                "→",
                l.t("Go to address", "打开地址", "Перейти по адресу"),
                true,
            ) {
                go = Some(self.tabs[index].address.clone());
            }
        });
        if let Some(row) = pick_address {
            match row {
                address::Pick::Tab(id) => { self.focus(id); ui.ctx().request_repaint(); return; }
                address::Pick::Url(url) => go = Some(url),
            }
        }
        let mut share = None;
        ui.horizontal_wrapped(|ui| {
            let t = &self.tabs[index];
            let saved = self
                .bookmarks
                .as_ref()
                .is_some_and(|v| v.iter().any(|b| b["url"] == t.url));
            toggle_mark = button(
                ui,
                if saved { "★" } else { "☆" },
                l.t("Bookmark page", "收藏当前页", "Добавить закладку"),
                t.url != BLANK,
            );
            if {
                let r = ui.selectable_label(self.library, l.t("Bookmarks", "书签", "Закладки"));
                target(ui, &r, l.t("Bookmarks", "书签", "Закладки"));
                r.clicked()
            } {
                self.library = !self.library;
            }
            if {
                let r = ui.add_enabled(t.url != BLANK, egui::Button::selectable(self.find_open,
                    l.t("Find on page", "页内查找", "Найти на странице")));
                target(ui, &r, l.t("Find on page", "页内查找", "Найти на странице"));
                r.clicked()
            } {
                toggle_find = true;
            }
            self.downloads.menu(ui, l);
            let name=l.t("Annotate page", "批注网页", "Аннотировать страницу");
            let toggle=ui.add_enabled(t.url != BLANK && !t.loading,egui::Button::new("✎").selected(self.annotation_open())).on_hover_text(format!("{name} (Ctrl/⌘+Shift+A)"));
            target(ui,&toggle,name);
            annotate |= toggle.clicked();
            share = crate::browser::share::menu(ui,l,t.url!=BLANK && !t.loading && !self.annotation_open());
            if expand_button(ui, l, self.expanded) {
                self.expanded = !self.expanded;
                ui.ctx().request_repaint();
            }
            let settings_label = l.t("Browser viewport", "浏览器视口", "Область просмотра");
            let settings = ui.selectable_label(self.viewport.open, settings_label);
            target(ui, &settings, settings_label);
            if settings.clicked() {
                self.viewport.open = !self.viewport.open;
            }
            if button(
                ui,
                "−",
                l.t("Zoom out", "缩小网页", "Уменьшить страницу"),
                t.zoom > 0.5,
            ) {
                zoom = Some(-1);
            }
            if button(
                ui,
                &format!("{:.0}%", t.zoom * 100.),
                l.t("Reset page zoom", "重置网页缩放", "Сбросить масштаб"),
                true,
            ) {
                zoom = Some(0);
            }
            if button(
                ui,
                "+",
                l.t("Zoom in", "放大网页", "Увеличить страницу"),
                t.zoom < 2.,
            ) {
                zoom = Some(1);
            }
        });
        if let Some(kind)=share { self.choose_share(kind); }
        if toggle_find {
            if self.find_open { self.dismiss_find(); }
            else { self.find_open = true; self.focus_find = true; }
        }
        if annotate && let Err(e)=self.toggle_annotation() { self.error=e.to_string(); }
        if self.viewport.open {
            self.viewport_settings(ui, l, profile);
        }
        if self.bookmarks.is_none() || toggle_mark {
            let result = if toggle_mark {
                self.toggle_bookmark(profile)
            } else {
                browser_store::bookmarks(profile).map(|v| self.bookmarks = Some(v))
            };
            if let Err(e) = result {
                self.error = e.to_string();
            }
        }
        if self.library {
            if ui
                .small_button(l.t(
                    "Import bookmark HTML",
                    "导入 HTML 书签",
                    "Импорт закладок HTML",
                ))
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("HTML", &["html", "htm"])
                    .pick_file()
            {
                match browser_store::import_bookmarks(profile, &path) {
                    Ok(v) => self.bookmarks = Some(v),
                    Err(e) => self.error = e.to_string(),
                }
            }
            let mut remove = None;
            egui::ScrollArea::vertical()
                .id_salt("browser-bookmarks")
                .max_height(150.)
                .show(ui, |ui| {
                    for b in self.bookmarks.iter().flatten() {
                        let (Some(id), Some(url)) = (b["id"].as_str(), b["url"].as_str()) else {
                            continue;
                        };
                        let title = b["title"].as_str().unwrap_or(url);
                        let folder = b["folder"].as_str().unwrap_or("");
                        ui.push_id(id, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if !folder.is_empty() {
                                    ui.weak(folder);
                                }
                                if ui.link(title).on_hover_text(url).clicked() {
                                    go = Some(url.into());
                                }
                                if ui.small_button(l.t("Edit", "编辑", "Изменить")).clicked()
                                {
                                    self.bookmark_edit = Some(BookmarkEditor {
                                        id: id.into(),
                                        title: title.into(),
                                        url: url.into(),
                                        folder: folder.into(),
                                    });
                                }
                                if ui.small_button(l.t("Remove", "移除", "Удалить")).clicked()
                                {
                                    remove = Some(id.to_owned());
                                }
                            })
                        });
                    }
                });
            if let Some(id) = remove {
                match browser_store::remove_bookmark(profile, &id) {
                    Ok(v) => self.bookmarks = Some(v),
                    Err(e) => self.error = e.to_string(),
                }
            }
            if let Some(edit) = self.bookmark_edit.as_mut() {
                for (label, text) in [
                    (l.t("Title", "标题", "Название"), &mut edit.title),
                    ("URL", &mut edit.url),
                    (l.t("Folder", "文件夹", "Папка"), &mut edit.folder),
                ] {
                    ui.horizontal(|ui| {
                        let label = ui.label(label);
                        ui.text_edit_singleline(text).labelled_by(label.id);
                    });
                }
                let mut done = false;
                ui.horizontal(|ui| {
                    if ui
                        .button(l.t("Save bookmark", "保存书签", "Сохранить закладку"))
                        .clicked()
                    {
                        match browser_store::edit_bookmark(
                            profile,
                            &edit.id,
                            &edit.title,
                            edit.url.trim(),
                            &edit.folder,
                        ) {
                            Ok(v) => {
                                self.bookmarks = Some(v);
                                done = true;
                            }
                            Err(e) => self.error = e.to_string(),
                        }
                    }
                    done |= ui.button(l.t("Cancel", "取消", "Отмена")).clicked();
                });
                if done {
                    self.bookmark_edit = None;
                }
            }
        }
        if let Some(input) = go
            && let Err(e) = self.navigate_address(&input, engine)
        {
            self.error = e.to_string();
        }
        if let Some(d) = nav
            && let Err(e) = self.nav(d)
        {
            self.error = e.to_string();
        }
        if let Some(d) = zoom
            && let Err(e) = self.zoom(d)
        {
            self.error = e.to_string();
        }
        if self.find_open {
            let mut action = None;
            ui.horizontal(|ui| {
                let label = l.t("Find text", "查找文字", "Текст для поиска");
                let field = egui::TextEdit::singleline(&mut self.find)
                        .id(egui::Id::new("browser-find"))
                        .hint_text(label)
                        .desired_width((ui.available_width() - 148.).max(40.))
                        .show(ui);
                target(ui, &field.response, label);
                if field.response.changed() {
                    action = Some(0);
                }
                if std::mem::take(&mut self.focus_find) {
                    focus_and_select(ui, field);
                    #[cfg(feature = "qa-input")]
                    println!("PI_BROWSER_FIND_OPEN");
                }
                if button(
                    ui,
                    "↑",
                    l.t("Previous match", "上一个匹配", "Предыдущее совпадение"),
                    true,
                ) {
                    action = Some(-1);
                }
                if button(
                    ui,
                    "↓",
                    l.t("Next match", "下一个匹配", "Следующее совпадение"),
                    true,
                ) {
                    action = Some(1);
                }
                if let Some((index, count)) = self.selected().and_then(|t| t.found) {
                    ui.label(format!("{index}/{count}"));
                }
                if button(ui, "×", l.t("Close find", "关闭页内查找", "Закрыть поиск"), true) {
                    self.dismiss_find();
                }
            });
            if let Some(d) = action
                && let Err(e) = self.find_text(d)
            {
                self.error = e.to_string();
            }
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        if let Some(t) = self.selected()
            && t.loading
        {
            ui.weak(l.t("Loading page…", "正在载入页面…", "Загрузка страницы…"));
        }
        let rect = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        if self.selected().is_some_and(|t| t.url == BLANK) {
            self.area = Some(rect);
            self.new_tab_ui(ui, l, engine);
            return;
        }
        if matches!(
            self.viewport.mode,
            crate::browser::viewport::Mode::Fixed { .. }
        ) {
            ui.painter()
                .rect_filled(rect, 0., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        self.area = Some(rect);
        ui.allocate_rect(rect, egui::Sense::hover());
        if self.annotation_open() || self.resizing || self.address_box.covers(rect) || egui::Popup::is_any_open(ui.ctx()) {
            let zoom = ui.ctx().zoom_factor();
            let panel = egui::Rect::from_min_max(rect.min * zoom, rect.max * zoom);
            let (page, _) = self.viewport.mode.fit(panel);
            let area = egui::Rect::from_min_max(page.min / zoom, page.max / zoom);
            if self.annotation_open() { self.annotation_ui(ui, area, l); }
            else { self.paint_popup_preview(ui, area); }
        }
    }
    fn viewport_settings(&mut self, ui: &mut Ui, l: Lang, profile: &Path) {
        use crate::browser::viewport::Mode;
        let mut change = None;
        ui.horizontal_wrapped(|ui| {
            for (label, mode) in [
                (l.t("Fit panel", "适应面板", "По размеру панели"), Mode::Fit),
                (
                    l.t("Fixed viewport", "固定视口", "Фиксированная область"),
                    Mode::fixed(1280., 800.),
                ),
            ] {
                let selected = matches!(
                    (mode, self.viewport.mode),
                    (Mode::Fit, Mode::Fit) | (Mode::Fixed { .. }, Mode::Fixed { .. })
                );
                let response = ui.selectable_label(selected, label);
                target(ui, &response, label);
                if response.clicked() && !selected {
                    change = Some(mode);
                }
            }
        });
        if let Mode::Fixed { width, height } = self.viewport.mode {
            ui.horizontal_wrapped(|ui| {
                for (index, label) in [
                    l.t("Width", "宽度", "Ширина"),
                    l.t("Height", "高度", "Высота"),
                ]
                .into_iter()
                .enumerate()
                {
                    ui.label(label);
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.viewport.dimensions[index])
                            .id_salt(("browser-viewport-dimension", index))
                            .desired_width(48.),
                    );
                    target(ui, &field, label);
                    if field.lost_focus() && change.is_none() {
                        let value = self.viewport.dimensions[index]
                            .trim()
                            .parse::<f64>()
                            .unwrap_or_default();
                        let next = if index == 0 {
                            Mode::fixed(value, height.into())
                        } else {
                            Mode::fixed(width.into(), value)
                        };
                        if next != self.viewport.mode {
                            change = Some(next);
                        } else {
                            self.viewport.dimensions[index] =
                                if index == 0 { width } else { height }.to_string();
                        }
                    }
                }
            });
        }
        if let Some(mode) = change
            && let Err(e) = self.viewport.save(profile, mode)
        {
            self.error = e.to_string();
        }
    }
}
