use super::{
    Browser, Lang,
    address::{search_icon, short_url, text_line},
    target,
};
use crate::browser::history::Change;
use eframe::egui::{self, Key, Ui};

struct Link<'a> {
    title: &'a str,
    url: &'a str,
}
enum Choice {
    Open(String),
    Remove(String),
}

fn tiles(ui: &mut Ui, links: &[Link<'_>], recent: bool, l: Lang) -> Option<Choice> {
    let mut choice = None;
    let columns = if ui.available_width() > 495. {
        3
    } else if ui.available_width() > 265. {
        2
    } else {
        1
    };
    let gap = 6.;
    let width = ((ui.available_width() - gap * (columns - 1) as f32) / columns as f32).floor();
    for row in links.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for link in row {
                let host = short_url(link.url).split('/').next().unwrap_or(link.url);
                let name = if link.title.is_empty() {
                    host
                } else {
                    link.title
                };
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, 45.), egui::Sense::hover());
                let id = ui.make_persistent_id(("browser-site", recent, link.url));
                let remove = egui::Rect::from_min_max(
                    egui::pos2(rect.right() - 22., rect.top()),
                    rect.right_bottom(),
                );
                let mut open = rect;
                if recent {
                    open.max.x = remove.left();
                }
                let r = ui.interact(open, id, egui::Sense::click());
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
                target(ui, &r, name);
                let v = ui.visuals();
                let border = if r.has_focus() {
                    v.selection.stroke
                } else {
                    v.widgets.noninteractive.bg_stroke
                };
                let fill = if r.hovered() {
                    v.widgets.hovered.weak_bg_fill
                } else {
                    v.faint_bg_color
                };
                ui.painter()
                    .rect(rect, 6., fill, border, egui::StrokeKind::Inside);
                let w = open.width() - 17.;
                let top = text_line(ui, name, 12.5, v.text_color(), w);
                let sub = text_line(ui, host, 10.5, v.weak_text_color(), w);
                ui.painter()
                    .galley(rect.min + egui::vec2(8., 5.), top, v.text_color());
                ui.painter()
                    .galley(rect.min + egui::vec2(8., 24.), sub, v.weak_text_color());
                if r.on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(link.url)
                    .clicked()
                {
                    choice = Some(Choice::Open(link.url.into()));
                }
                if recent {
                    let remove_label = format!(
                        "{} {name}",
                        l.t("Remove from history", "从历史记录移除", "Убрать из истории")
                    );
                    let r = ui.interact(remove, id.with("remove"), egui::Sense::click());
                    r.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &remove_label)
                    });
                    target(ui, &r, &remove_label);
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(
                        ui,
                        &r,
                        &format!("Remove history URL {}", link.url),
                    );
                    if ui.rect_contains_pointer(rect) || r.has_focus() {
                        let color = if r.hovered() {
                            ui.visuals().text_color()
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        ui.painter().text(
                            remove.center(),
                            egui::Align2::CENTER_CENTER,
                            "×",
                            egui::FontId::proportional(15.),
                            color,
                        );
                    }
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(remove_label)
                        .clicked()
                    {
                        choice = Some(Choice::Remove(link.url.into()));
                    }
                }
            }
        });
    }
    choice
}

impl Browser {
    pub(super) fn new_tab_ui(&mut self, ui: &mut Ui, l: Lang, engine: Option<&str>) {
        let mut choice = None;
        let mut reopen = false;
        let width = (ui.available_width() - 28.).clamp(90., 540.);
        let margin = ((ui.available_width() - width) / 2.).max(0.);
        egui::ScrollArea::vertical()
            .id_salt("browser-start")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(18.);
                ui.horizontal_top(|ui| {
                    ui.add_space(margin);
                    ui.vertical(|ui| {
                        ui.set_width((width - 6.).max(60.));
                        let hint = l.t(
                            "Search or enter an address",
                            "搜索或输入网址",
                            "Поиск или адрес сайта",
                        );
                        let r = ui.add_sized(
                            [ui.available_width(), 38.],
                            egui::TextEdit::singleline(&mut self.address_box.new_tab_input)
                                .id_salt("browser-start-search")
                                .hint_text(hint)
                                .frame(false)
                                .margin(egui::Margin {
                                    left: 32,
                                    right: 10,
                                    top: 9,
                                    bottom: 9,
                                }),
                        );
                        target(ui, &r, hint);
                        let visuals = ui.visuals();
                        let outline = if ui.memory(|m| m.has_focus(r.id)) {
                            visuals.selection.stroke
                        } else {
                            egui::Stroke::new(1.0_f32, visuals.window_stroke.color)
                        };
                        ui.painter()
                            .rect_stroke(r.rect, 7., outline, egui::StrokeKind::Inside);
                        search_icon(
                            ui,
                            r.rect.left_center() + egui::vec2(16., 0.),
                            visuals.weak_text_color(),
                        );
                        if r.lost_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter))
                            && !self.address_box.new_tab_input.trim().is_empty()
                        {
                            choice = Some(Choice::Open(self.address_box.new_tab_input.clone()));
                        }
                        if !self.address_box.servers.is_empty() {
                            ui.add_space(12.);
                            ui.strong(l.t(
                                "Local dev servers",
                                "本地开发服务",
                                "Локальные серверы",
                            ));
                            ui.horizontal_wrapped(|ui| {
                                for server in &self.address_box.servers {
                                    let r = ui.button(&server.title);
                                    target(ui, &r, &server.title);
                                    if r.on_hover_text(&server.url).clicked() {
                                        choice = Some(Choice::Open(server.url.clone()));
                                    }
                                }
                            });
                        }
                        let recent: Vec<_> = self
                            .history
                            .entries
                            .iter()
                            .take(6)
                            .map(|v| Link {
                                title: &v.title,
                                url: &v.url,
                            })
                            .collect();
                        if !recent.is_empty() {
                            ui.add_space(12.);
                            ui.strong(l.t("Recently visited", "最近访问", "Недавние сайты"));
                            if let Some(action) = tiles(ui, &recent, true, l) {
                                choice = Some(action);
                            }
                        }
                        ui.add_space(12.);
                        ui.strong(l.t("Bookmarks", "书签", "Закладки"));
                        let bookmarks: Vec<_> = self
                            .bookmarks
                            .iter()
                            .flatten()
                            .filter_map(|b| {
                                Some(Link {
                                    title: b["title"].as_str().unwrap_or(""),
                                    url: b["url"].as_str()?,
                                })
                            })
                            .take(12)
                            .collect();
                        if bookmarks.is_empty() {
                            ui.weak(l.t(
                                "Bookmark a page with ☆ in the toolbar.",
                                "点击工具栏的 ☆ 收藏网页。",
                                "Добавляйте страницы в закладки кнопкой ☆.",
                            ));
                        } else if let Some(action) = tiles(ui, &bookmarks, false, l) {
                            choice = Some(action);
                        }
                        ui.add_space(12.);
                        let label = l.t(
                            "Reopen closed tab",
                            "恢复刚关闭的标签页",
                            "Восстановить закрытую вкладку",
                        );
                        let r = ui.add_enabled(self.can_reopen(), egui::Button::new(label));
                        target(ui, &r, label);
                        reopen = r.clicked();
                    });
                });
            });
        match choice {
            Some(Choice::Open(url)) => {
                if let Err(e) = self.navigate_address(&url, engine) {
                    self.error = e.to_string();
                }
                self.address_box.dismiss();
            }
            Some(Choice::Remove(url)) => {
                self.history.change(Change::Remove(url));
                self.address_box.dirty = true;
            }
            None if reopen => {
                if let Err(e) = self.reopen_closed() {
                    self.error = e.to_string();
                }
            }
            None => return,
        }
        ui.ctx().request_repaint();
    }
}
