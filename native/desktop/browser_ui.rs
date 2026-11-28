use crate::{
    app::Lang,
    browser::Browser,
    browser_store::{self, BLANK},
};
use eframe::egui::{self, Key, Ui};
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

pub struct BookmarkEditor {
    id: String,
    title: String,
    url: String,
    folder: String,
}

impl Browser {
    pub fn ui(&mut self, ui: &mut Ui, l: Lang, profile: &Path, engine: Option<&str>) {
        self.viewport.poll(ui.ctx(), profile);
        if self.tabs.is_empty() {
            let _ = self.open(BLANK, false);
        }
        let mut pick = None;
        let mut close = None;
        let mut pin = None;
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
                        let r = ui.selectable_label(
                            self.active == Some(tab.id),
                            if tab.pinned {
                                format!("● {title}")
                            } else {
                                title
                            },
                        );
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target(
                            ui.ctx(),
                            &format!("Browser tab {}", tab.id),
                            r.rect.center(),
                        );
                        if r.clicked() {
                            pick = Some(tab.id);
                        }
                        r.on_hover_text(&tab.url).context_menu(|ui| {
                            let label = if tab.pinned {
                                l.t("Unpin tab", "取消固定", "Открепить вкладку")
                            } else {
                                l.t("Pin tab", "固定标签页", "Закрепить вкладку")
                            };
                            if ui.button(label).clicked() {
                                pin = Some(tab.id);
                                ui.close();
                            }
                            if ui
                                .button(l.t("Close tab", "关闭标签页", "Закрыть вкладку"))
                                .clicked()
                            {
                                close = Some(tab.id);
                                ui.close();
                            }
                        });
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
                })
            });
        if let Some(id) = pick {
            self.focus(id);
        }
        if let Some(id) = pin
            && let Some(t) = self.tabs.iter_mut().find(|t| t.id == id)
        {
            t.pinned = !t.pinned;
        }
        if let Some(id) = close {
            self.close(id);
        }
        if let Some(private) = create {
            let _ = self.open(BLANK, private);
        }
        let shortcuts = ui.input_mut(|i| {
            let mut command = None;
            for key in [Key::L, Key::F, Key::T, Key::W] {
                if i.consume_key(egui::Modifiers::COMMAND, key) {
                    command = Some(key);
                }
            }
            command
        });
        match shortcuts {
            Some(Key::L) => self.edit_address = true,
            Some(Key::F) => self.find_open = true,
            Some(Key::T) => {
                let _ = self.open(BLANK, false);
            }
            Some(Key::W) => {
                if let Some(id) = self.active {
                    self.close(id);
                }
            }
            _ => {}
        }
        let Some(index) = self.tabs.iter().position(|t| Some(t.id) == self.active) else {
            return;
        };
        let mut go = None;
        let mut nav = None;
        let mut zoom = None;
        let mut toggle_mark = false;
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
            let label = l.t("Address or search", "地址或搜索", "Адрес или поиск");
            let r = ui.add(
                egui::TextEdit::singleline(&mut t.address)
                    .id_salt(("browser-address", t.id))
                    .hint_text(label)
                    .desired_width((ui.available_width() - 35.).max(70.)),
            );
            target(ui, &r, label);
            if std::mem::take(&mut self.edit_address) {
                r.request_focus();
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                go = Some(t.address.clone());
            }
            if button(
                ui,
                "→",
                l.t("Go to address", "打开地址", "Перейти по адресу"),
                true,
            ) {
                go = Some(t.address.clone());
            }
        });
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
                let r = ui.selectable_label(
                    self.find_open,
                    l.t("Find on page", "页内查找", "Найти на странице"),
                );
                target(ui, &r, l.t("Find on page", "页内查找", "Найти на странице"));
                r.clicked()
            } {
                self.find_open = !self.find_open;
            }
            if {
                let r =
                    ui.selectable_label(self.downloads.open, l.t("Downloads", "下载", "Загрузки"));
                target(ui, &r, l.t("Downloads", "下载", "Загрузки"));
                r.clicked()
            } {
                self.downloads.open = !self.downloads.open;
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
        if self.downloads.open {
            egui::ScrollArea::vertical()
                .id_salt("browser-downloads")
                .max_height(130.)
                .show(ui, |ui| {
                    if !self.downloads.error.is_empty() {
                        ui.colored_label(ui.visuals().error_fg_color, &self.downloads.error);
                    }
                    for item in self.downloads.items.iter().rev() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(&item.name).on_hover_text(&item.url);
                            match &item.result {
                                Some(Ok(path)) => {
                                    ui.weak(path.display().to_string());
                                    if ui
                                        .small_button(l.t(
                                            "Show in folder",
                                            "在文件夹中显示",
                                            "Показать в папке",
                                        ))
                                        .clicked()
                                        && let Some(dir) = path.parent()
                                        && let Err(e) = crate::files::system_open(dir, path, true)
                                    {
                                        self.error = e.to_string();
                                    }
                                }
                                Some(Err(e)) => {
                                    ui.colored_label(ui.visuals().error_fg_color, e);
                                }
                                None => {
                                    if let Some(cancel) = &item.cancel {
                                        ui.weak("aria2");
                                        if ui.small_button(l.t("Cancel", "取消", "Отменить")).clicked() {
                                            cancel.cancel();
                                        }
                                    }
                                    ui.weak(l.t("Downloading", "下载中", "Загрузка"));
                                }
                            }
                        });
                    }
                });
        }
        if let Some(input) = go
            && let Err(e) = browser_store::address(&input, engine).and_then(|u| self.navigate(&u))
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
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.find)
                        .hint_text(label)
                        .desired_width((ui.available_width() - 125.).max(40.)),
                );
                target(ui, &r, label);
                if r.changed() {
                    action = Some(0);
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    action = Some(1);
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
        #[cfg(feature = "qa-input")]
        if let Some(t) = self.selected() {
            let state = serde_json::json!({"title":t.title,"url":t.url,"back":t.back,"forward":t.forward,"zoom":t.zoom,"matches":t.found,"id":t.id,
                "viewport":self.viewport.mode,"tabs":self.tabs.len(),"loaded":!t.loading,"bookmarks":self.bookmarks.as_ref().map(Vec::len),"error":self.error,"downloads":self.downloads.items.iter().map(|i|i.result.as_ref().map(|r|r.as_ref().map(|p|p.display().to_string()).map_err(String::as_str))).collect::<Vec<_>>()});
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new("qa-browser-state"), state.to_string()));
        }
        let rect = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        if matches!(
            self.viewport.mode,
            crate::browser::viewport::Mode::Fixed { .. }
        ) {
            ui.painter()
                .rect_filled(rect, 0., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        self.area = Some(rect);
        ui.allocate_rect(rect, egui::Sense::hover());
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
