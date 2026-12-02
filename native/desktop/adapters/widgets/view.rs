use super::{Item, Priority, Slot, Status, Widgets};
use crate::{app::Lang, theme::Palette};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke, Ui, Vec2};

fn mark(ui: &Ui, center: egui::Pos2, status: Status, ink: Color32) {
    let paint = ui.painter();
    let pen = Stroke::new(1.4_f32, ink);
    let p = |x, y| center + egui::vec2(x, y);
    paint.circle_stroke(center, 5.4, pen);
    match status {
        Status::Pending => {}
        Status::Completed => {
            paint.line_segment([p(-2.8, 0.), p(-0.7, 2.2)], pen);
            paint.line_segment([p(-0.7, 2.2), p(3., -2.)], pen);
        }
        Status::Cancelled => {
            paint.line_segment([p(-2., -2.), p(2., 2.)], pen);
            paint.line_segment([p(-2., 2.), p(2., -2.)], pen);
        }
        Status::Current => {
            let points = (0..=12)
                .map(|i| {
                    let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 12.;
                    p(a.cos() * 3.6, a.sin() * 3.6)
                })
                .collect();
            paint.add(egui::Shape::convex_polygon(points, ink, Stroke::NONE));
        }
    }
}

fn item_row(ui: &mut Ui, item: &Item, lang: Lang, colors: &Palette) {
    let ink = match item.status {
        Status::Current => colors.accent,
        Status::Completed => colors.added,
        _ => colors.muted,
    };
    ui.horizontal_top(|ui| {
        let (icon, _) = ui.allocate_exact_size(egui::vec2(14., 19.), Sense::hover());
        mark(ui, icon.center(), item.status, ink);
        let priority = item.priority.map(|p| match p {
            Priority::High => (lang.t("High", "高", "Высокий"), ui.visuals().warn_fg_color),
            Priority::Medium => (lang.t("Medium", "中", "Средний"), colors.ink),
            Priority::Low => (lang.t("Low", "低", "Низкий"), colors.muted),
        });
        let width = if let Some((s, _)) = priority {
            ui.fonts_mut(|f| f.layout_no_wrap(s.to_owned(), FontId::proportional(11.), ink))
                .size()
                .x
                + 5.
                + 2. * ui.spacing().item_spacing.x
        } else {
            0.
        };
        let box_width = (ui.available_width() - width).max(20.);
        let text = match item.status {
            Status::Completed => RichText::new(&item.text).color(colors.muted),
            Status::Cancelled => RichText::new(&item.text)
                .strikethrough()
                .color(colors.muted),
            Status::Current => RichText::new(&item.text).strong(),
            Status::Pending => RichText::new(&item.text),
        };
        let response = ui
            .allocate_ui_with_layout(
                Vec2::new(box_width, 18.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_width(box_width);
                    ui.add(egui::Label::new(text.size(13.)).wrap())
                },
            )
            .inner;
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(ui, &response, &format!("Adapter task {}", item.id));
        let status = match item.status {
            Status::Pending => lang.t("Pending", "待处理", "Ожидает"),
            Status::Current => lang.t("In progress", "进行中", "В работе"),
            Status::Completed => lang.t("Completed", "已完成", "Готово"),
            Status::Cancelled => lang.t("Cancelled", "已取消", "Отменено"),
        };
        response.on_hover_text(status);
        if let Some((value, color)) = priority {
            let (marker, _) = ui.allocate_exact_size(egui::vec2(5., 16.), Sense::hover());
            ui.painter().circle_filled(marker.center(), 2.2, color);
            ui.label(RichText::new(value).size(11.).color(color));
        }
    });
}

impl Widgets {
    fn visible(&self) -> Option<&Slot> {
        self.slots.iter().find(|s| !s.items.is_empty())
    }
    pub(crate) fn height(&self, available: f32) -> f32 {
        self.visible().map_or(0., |s| {
            28. + if self.expanded.contains(&s.key) {
                (s.items.len() as f32 * 25.).clamp(48., (available * 0.4).max(48.))
            } else {
                0.
            }
        })
    }
    pub(crate) fn show(&mut self, ui: &mut Ui, lang: Lang, height: f32) {
        let Some(s) = self.slots.iter_mut().find(|s| !s.items.is_empty()) else {
            return;
        };
        let colors = crate::theme::current(ui.ctx());
        let expanded = self.expanded.contains(&s.key);
        if expanded {
            let room = (height - 28.).max(1.);
            egui::ScrollArea::vertical()
                .id_salt(("adapter-todo-list", &s.key))
                .max_height(room)
                .min_scrolled_height(room)
                .auto_shrink([false, false])
                .show_viewport(ui, |ui, viewport| {
                    s.rows.show(
                        ui,
                        viewport,
                        &s.items,
                        |_, _, gap| 19. + gap,
                        |ui, _, item| {
                            ui.push_id(&item.id, |ui| item_row(ui, item, lang, &colors));
                        },
                    );
                });
        }
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.), Sense::click());
        let done = s.current.is_none() && s.next.is_none();
        let focus = if done {
            lang.t("All done", "全部完成", "Всё выполнено").to_owned()
        } else if let Some(idx) = s.current {
            format!(
                "{}{}",
                lang.t("Now: ", "正在：", "Сейчас: "),
                s.items[idx].text
            )
        } else if let Some(idx) = s.next {
            format!(
                "{}{}",
                lang.t("Next: ", "下一项：", "Далее: "),
                s.items[idx].text
            )
        } else {
            String::new()
        };
        let count = format!("{}/{}", s.completed, s.items.len());
        let label = format!("{}  {count}  ·  {focus}", s.title);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 4., colors.hover);
        }
        let origin = egui::pos2(rect.left() + 10., rect.center().y);
        if done {
            mark(ui, origin, Status::Completed, colors.added);
        } else {
            ui.painter()
                .circle_stroke(origin, 5.4, Stroke::new(1.5_f32, colors.border));
            if s.completed > 0 {
                let fraction = s.completed as f32 / s.items.len() as f32;
                let points = (0..=24)
                    .map(|i| {
                        let a = -std::f32::consts::FRAC_PI_2
                            + std::f32::consts::TAU * fraction * i as f32 / 24.;
                        origin + egui::vec2(a.cos(), a.sin()) * 5.4
                    })
                    .collect();
                ui.painter().add(egui::Shape::line(
                    points,
                    Stroke::new(1.6_f32, colors.accent),
                ));
            }
        }
        let title = ui.painter().text(
            origin + egui::vec2(12., 0.),
            Align2::LEFT_CENTER,
            &s.title,
            FontId::proportional(13.),
            colors.ink,
        );
        let count_box = ui.painter().text(
            egui::pos2(title.right() + 7., rect.center().y),
            Align2::LEFT_CENTER,
            count,
            FontId::proportional(12.),
            colors.muted,
        );
        let left = count_box.right() + 8.;
        let mut job = egui::text::LayoutJob::simple_singleline(
            format!("·  {focus}"),
            FontId::proportional(12.),
            colors.ink,
        );
        job.wrap.max_width = (rect.right() - 24. - left).max(1.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let text = ui.fonts_mut(|f| f.layout_job(job));
        ui.painter().galley(
            egui::pos2(left, rect.center().y - text.size().y / 2.),
            text,
            colors.ink,
        );
        let tip = egui::pos2(rect.right() - 11., rect.center().y);
        let dir = if expanded { -1. } else { 1. };
        ui.painter().add(egui::Shape::line(
            vec![
                tip + egui::vec2(-3., -dir),
                tip + egui::vec2(0., 2. * dir),
                tip + egui::vec2(3., -dir),
            ],
            Stroke::new(1.3_f32, colors.muted),
        ));
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(ui, &response, &format!("Composer widget {}", s.key));
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label)
            .clicked()
        {
            if expanded {
                self.expanded.remove(&s.key);
            } else {
                self.expanded.insert(s.key.clone());
            }
            ui.ctx().request_repaint();
        }
    }
}
