use crate::{
    app::{App, Lang},
    terminal::Terminal,
};
use eframe::egui::{
    self, Align2, Color32, FontId, Id, Pos2, Rect, Response, Sense, Stroke, Ui, WidgetInfo,
    WidgetType, pos2, vec2,
};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Terminal,
    Close,
    New,
    Split,
    Hide,
    Find,
    Copy,
    Quote,
}

impl Icon {
    fn paint(self, ui: &Ui, center: Pos2, color: Color32) {
        let painter = ui.painter();
        let stroke = Stroke::new(1.3_f32, color);
        let point = |x, y| center + vec2(x, y);
        let line = |x, y, x2, y2| {
            painter.line_segment([point(x, y), point(x2, y2)], stroke);
        };
        let outline = |x, y, x2, y2| {
            painter.rect_stroke(
                Rect::from_min_max(point(x, y), point(x2, y2)),
                1.5,
                stroke,
                egui::StrokeKind::Inside,
            );
        };
        match self {
            Self::Terminal => {
                line(-5., -4., -1., 0.);
                line(-1., 0., -5., 4.);
                line(0., 4., 5., 4.);
            }
            Self::Close => {
                line(-3., -3., 3., 3.);
                line(3., -3., -3., 3.);
            }
            Self::New => {
                line(-5., 0., 5., 0.);
                line(0., -5., 0., 5.);
            }
            Self::Split => {
                outline(-6., -5., 6., 5.);
                line(0., -4., 0., 4.);
            }
            Self::Hide => {
                line(-5., -2., 0., 3.);
                line(0., 3., 5., -2.);
            }
            Self::Find => {
                painter.circle_stroke(point(-1.5, -1.5), 3.8, stroke);
                line(1.2, 1.2, 5.4, 5.4);
            }
            Self::Copy => {
                outline(-2.5, -2.5, 5.5, 5.5);
                line(-5., 2., -5., -5.);
                line(-5., -5., 2., -5.);
            }
            Self::Quote => {
                for (a, b) in [
                    ((-5., -5.), (5., -5.)),
                    ((5., -5.), (5., 3.)),
                    ((5., 3.), (-1., 3.)),
                    ((-1., 3.), (-5., 6.)),
                    ((-5., 6.), (-5., -5.)),
                    ((-2., -1.), (2., -1.)),
                    ((0., -3.), (0., 1.)),
                ] {
                    line(a.0, a.1, b.0, b.1);
                }
            }
        }
    }
}

fn hit(ui: &Ui, rect: Rect, id: Id, label: &str) -> Response {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    response.on_hover_text(label)
}

fn paint_button(ui: &Ui, response: &Response, icon: Icon, visible: bool) {
    let hot = response.hovered() || response.has_focus();
    if visible || hot {
        if hot {
            ui.painter()
                .rect_filled(response.rect, 4, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        icon.paint(
            ui,
            response.rect.center(),
            if hot {
                ui.visuals().text_color()
            } else {
                ui.visuals().weak_text_color()
            },
        );
    }
}

pub(super) fn button(ui: &mut Ui, icon: Icon, label: &str, name: &str) -> Response {
    let (_, rect) = ui.allocate_space(vec2(24., 24.));
    let response = hit(ui, rect, ui.id().with(name), label);
    paint_button(ui, &response, icon, true);
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, &response, name);
    response
}

#[derive(Clone, Copy)]
pub(super) enum TabAction {
    Select(usize, usize),
    Close(usize),
}

impl App {
    pub(super) fn terminal_toolbar(&mut self, ui: &mut Ui, quoted: &mut Option<String>) -> bool {
        use egui::{Align, Layout, ScrollArea, UiBuilder, scroll_area::ScrollBarVisibility};
        let lang = self.lang;
        let (_, row) = ui.allocate_space(vec2(ui.available_width(), 32.));
        ui.painter().hline(
            row.x_range(),
            row.bottom() - 0.5,
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
        let bounds = row.shrink2(vec2(8., 0.));
        let mut right = ui.new_child(
            UiBuilder::new()
                .id_salt("terminal-actions")
                .max_rect(bounds)
                .layout(Layout::right_to_left(Align::Center)),
        );
        right.spacing_mut().item_spacing.x = 4.;
        if button(
            &mut right,
            Icon::Hide,
            lang.t("Hide terminal", "隐藏终端", "Скрыть терминал"),
            "Hide terminal drawer",
        )
        .clicked()
        {
            self.term_show = false;
            self.term_focus = false;
            self.editor_focus = true;
        }
        let mut requested = None;
        let mut menu_open = false;
        if self
            .terminals
            .get(self.term_tab)
            .is_some_and(|panes| panes.len() < 4)
        {
            let (open, profile) =
                self.term_profiles
                    .button(&mut right, lang, &self.paths.agent, true);
            menu_open |= open;
            requested = profile.map(|profile| (true, profile));
        }
        if let Some(pane) = self
            .terminals
            .get_mut(self.term_tab)
            .and_then(|tab| tab.get_mut(self.term_pane))
        {
            if pane.selected().is_some() {
                if button(
                    &mut right,
                    Icon::Quote,
                    lang.t("Add to chat", "添加到对话", "Добавить в чат"),
                    "Add terminal selection to chat",
                )
                .clicked()
                {
                    *quoted = Some(pane.selected_text());
                }
                if button(
                    &mut right,
                    Icon::Copy,
                    lang.t("Copy", "复制", "Копировать"),
                    "Copy terminal selection",
                )
                .clicked()
                {
                    ui.ctx().copy_text(pane.selected_text());
                }
            }
            if button(
                &mut right,
                Icon::Find,
                lang.t("Find in terminal", "在终端中查找", "Найти в терминале"),
                "Find in terminal",
            )
            .clicked()
            {
                pane.finding = !pane.finding;
                pane.focus_find = pane.finding;
            }
        }
        let mut left = ui.new_child(
            UiBuilder::new()
                .id_salt("terminal-tabs")
                .max_rect(right.available_rect_before_wrap())
                .layout(Layout::top_down(Align::Min)),
        );
        left.spacing_mut().item_spacing.x = 4.;
        let active = self
            .terminals
            .get(self.term_tab)
            .and_then(|panes| panes.first())
            .map(|pane| pane.ui_id);
        let remembered = left.id().with("last-selected");
        let reveal = left.data_mut(|data| {
            let previous = data.get_temp::<Id>(remembered);
            if let Some(id) = active {
                data.insert_temp(remembered, id);
            }
            previous != active
        });
        let mut action = None;
        ScrollArea::horizontal()
            .id_salt("strip")
            .auto_shrink([false, false])
            .min_scrolled_width(0.)
            .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
            .show(&mut left, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(0., 32.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        for (i, panes) in self.terminals.iter().enumerate() {
                            let selected = i == self.term_tab;
                            let current = if selected {
                                self.term_pane
                            } else {
                                panes.iter().position(|p| p.active_in_tab).unwrap_or(0)
                            };
                            if let Some(clicked) =
                                tab(ui, lang, panes, i, current, selected, reveal)
                            {
                                action = Some(clicked);
                            }
                        }
                        let (open, profile) =
                            self.term_profiles
                                .button(ui, lang, &self.paths.agent, false);
                        menu_open |= open;
                        if let Some(profile) = profile {
                            requested = Some((false, profile));
                        }
                    },
                );
            });
        let ctx = ui.ctx();
        match action {
            Some(TabAction::Select(tab, pane)) => {
                self.term_tab = tab;
                self.term_pane = pane;
                self.focus_terminal(ctx);
            }
            Some(TabAction::Close(tab)) => self.close_terminal_tab(ctx, tab),
            None => {}
        }
        if let Some((split, profile)) = requested {
            let launched = crate::terminal::working_directory(self.project.as_deref())
                .and_then(|root| self.terminal_profile(ctx, split, &root, profile));
            if let Err(error) = launched {
                self.error = error.to_string();
            }
        }
        menu_open
    }
}

pub(super) fn tab(
    ui: &mut Ui,
    lang: Lang,
    panes: &[Terminal],
    index: usize,
    active: usize,
    selected: bool,
    reveal: bool,
) -> Option<TabAction> {
    let pane = &panes[active];
    let title = if panes.len() > 1 {
        format!("{} +{}", pane.profile.name, panes.len() - 1)
    } else {
        pane.profile.name.clone()
    };
    let exited = panes.iter().all(Terminal::exited);
    let color = if !exited && selected {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let font = FontId::proportional(12.);
    let mut job = egui::text::LayoutJob::simple_singleline(title.clone(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(192.);
    let text = ui.painter().layout_job(job);
    let (_, rect) = ui.allocate_space(vec2(8. + 12. + 6. + text.size().x + 4. + 16. + 4., 24.));
    let group = panes[0].ui_id.with("tab");
    let close_rect =
        Rect::from_center_size(pos2(rect.right() - 12., rect.center().y), vec2(16., 16.));
    let select_rect = Rect::from_min_max(rect.min, pos2(close_rect.left(), rect.bottom()));
    // The two controls have disjoint hit areas. A close never selects a different shell first.
    let body = ui
        .interact(select_rect, group, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    body.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            &title,
        )
    });
    let close = hit(
        ui,
        Rect::from_min_max(pos2(close_rect.left(), rect.top()), rect.max),
        group.with("close"),
        lang.t("Close tab", "关闭标签页", "Закрыть вкладку"),
    );
    let hovered = ui.rect_contains_pointer(rect);
    if selected || hovered || body.has_focus() {
        let muted = ui.visuals().faint_bg_color;
        let fill = if selected {
            muted
        } else {
            muted.gamma_multiply(0.6)
        };
        ui.painter().rect_filled(rect, 5, fill);
    }
    Icon::Terminal.paint(ui, pos2(rect.left() + 14., rect.center().y), color);
    ui.painter().galley(
        pos2(rect.left() + 26., rect.center().y - text.size().y * 0.5),
        text,
        color,
    );
    let mut close_affordance = close.clone();
    close_affordance.rect = close_rect;
    paint_button(
        ui,
        &close_affordance,
        Icon::Close,
        hovered || body.has_focus(),
    );
    if selected && reveal && !ui.clip_rect().contains_rect(rect) {
        ui.scroll_to_rect(rect, None);
    }
    #[cfg(feature = "qa-input")]
    {
        crate::qa_input::target_widget(ui, &body, &format!("Terminal tab {}", index + 1));
        crate::qa_input::target_widget(
            ui,
            &close_affordance,
            &format!("Close terminal tab {}", index + 1),
        );
        if selected && panes.len() == 1 {
            crate::qa_input::target_widget(ui, &close_affordance, "Close terminal pane");
        }
    }
    if close.clicked() || close.middle_clicked() || body.middle_clicked() {
        Some(TabAction::Close(index))
    } else if body.clicked() {
        Some(TabAction::Select(index, active))
    } else {
        None
    }
}

pub(super) fn pane_header(
    ui: &Ui,
    lang: Lang,
    pane: &Terminal,
    header: Rect,
    active: bool,
    index: usize,
) -> (bool, bool) {
    let center_y = header.center().y;
    let close_rect = Rect::from_center_size(pos2(header.right() - 12., center_y), vec2(16., 16.));
    let body_rect = Rect::from_min_max(header.min, pos2(close_rect.left() - 1., header.bottom()));
    let body = ui
        .interact(body_rect, pane.ui_id.with("header"), Sense::click())
        .on_hover_text(pane.profile.path.to_string_lossy());
    body.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            &pane.profile.name,
        )
    });
    let close = hit(
        ui,
        close_rect,
        pane.ui_id.with("close"),
        lang.t("Close pane", "关闭分屏", "Закрыть панель"),
    );
    let color = if active {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let painter = ui.painter_at(header);
    painter.rect_filled(header, 0, ui.visuals().window_fill);
    painter.with_clip_rect(body_rect).text(
        pos2(header.left() + 10., center_y),
        Align2::LEFT_CENTER,
        &pane.profile.name,
        FontId::proportional(11.5),
        color,
    );
    paint_button(
        ui,
        &close,
        Icon::Close,
        active || ui.rect_contains_pointer(header),
    );
    #[cfg(feature = "qa-input")]
    {
        crate::qa_input::target_widget(ui, &body, &format!("Terminal pane header {}", index + 1));
        crate::qa_input::target_widget(ui, &close, &format!("Close terminal pane {}", index + 1));
        if active {
            crate::qa_input::target_widget(ui, &close, "Close terminal pane");
        }
    }
    #[cfg(not(feature = "qa-input"))]
    let _ = index;
    (body.clicked(), close.clicked())
}
