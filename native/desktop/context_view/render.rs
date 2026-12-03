use super::{Inspector, Segment};
use crate::{app::Lang, conversation::Chat};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, RichText, Sense, Stroke, Ui, Vec2,
};

pub(super) fn estimate(chars: u64) -> u64 {
    chars / 4 + u64::from(chars % 4 >= 2)
}
pub(super) fn tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.)
    } else {
        n.to_string()
    }
}
pub(super) fn role_name<'a>(l: Lang, role: &'a str) -> &'a str {
    match role {
        "system" => l.t("System", "系统", "Система"),
        "user" => l.t("User", "用户", "Пользователь"),
        "assistant" => l.t("Assistant", "助手", "Ассистент"),
        "tool" | "toolResult" => l.t("Tool", "工具", "Инструмент"),
        "summary" => l.t("Summary", "摘要", "Сводка"),
        "compactionSummary" => l.t("Compaction", "压缩摘要", "Сжатие"),
        "branchSummary" => l.t("Branch", "分支摘要", "Ветка"),
        "other" => l.t("Other", "其他", "Прочее"),
        "free" => l.t("Free", "剩余", "Свободно"),
        _ => role,
    }
}
pub(super) fn role_color(ui: &Ui, role: &str) -> Color32 {
    match role {
        "user" => Color32::from_rgb(91, 141, 239),
        "tool" | "toolResult" => Color32::from_rgb(196, 146, 58),
        "summary" | "branchSummary" | "compactionSummary" => Color32::from_rgb(139, 126, 200),
        "assistant" => ui.visuals().hyperlink_color,
        "free" => ui.visuals().widgets.inactive.bg_fill,
        "system" => ui.visuals().text_color(),
        _ => ui.visuals().weak_text_color(),
    }
}

fn row(ui: &mut Ui, item: &Segment, open: bool, l: Lang) -> bool {
    let width = ui.available_width().max(1.);
    let fg = ui.visuals().text_color();
    let muted = ui.visuals().weak_text_color();
    let tag = role_name(l, &item.role);
    let name = match &item.label {
        Some(label) => format!("{tag} · {label}"),
        None => tag.to_owned(),
    };
    let count = format!("~{}", tokens(estimate(item.chars)));
    let summary = if open || item.preview.is_empty() {
        None
    } else {
        let mut job = egui::text::LayoutJob::simple(
            item.preview.clone(),
            FontId::proportional(12.),
            muted,
            (width - 35.).max(1.),
        );
        job.wrap.max_rows = 2;
        Some(ui.fonts_mut(|fonts| fonts.layout_job(job)))
    };
    let height = 28. + summary.as_ref().map_or(0., |g| g.size().y + 4.);
    let (rect, r) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    r.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{name} {count}"))
    });
    ui.ctx()
        .accesskit_node_builder(r.id, |n| n.set_expanded(open));
    #[cfg(feature = "qa-input")]
    {
        crate::qa_input::target_widget(ui, &r, &format!("Context segment {}", item.index));
        if open {
            crate::qa_input::target_widget(
                ui,
                &r,
                &format!("Expanded context segment {}", item.index),
            );
        }
    }
    let painter = ui.painter_at(rect);
    if r.hovered() || r.has_focus() {
        painter.rect_filled(rect, 4., ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let p = rect.left_top() + egui::vec2(8., 14.);
    let chevron = if open {
        [(-3., -1.), (0., 2.), (3., -1.)]
    } else {
        [(-1., -3.), (2., 0.), (-1., 3.)]
    };
    painter.add(egui::Shape::line(
        chevron.map(|(x, y)| p + egui::vec2(x, y)).to_vec(),
        Stroke::new(1.4_f32, muted),
    ));
    painter.circle_filled(p + egui::vec2(14., 0.), 3., role_color(ui, &item.role));
    let right = painter.text(
        rect.right_top() + egui::vec2(-6., 14.),
        Align2::RIGHT_CENTER,
        count,
        FontId::proportional(11.),
        muted,
    );
    let label_rect = egui::Rect::from_min_max(
        p + egui::vec2(21., -12.),
        egui::pos2(right.left() - 5., p.y + 12.),
    );
    if label_rect.is_positive() {
        painter
            .with_clip_rect(label_rect.intersect(ui.clip_rect()))
            .text(
                label_rect.left_center(),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(12.),
                fg,
            );
    }
    if let Some(summary) = summary {
        painter.galley(rect.min + egui::vec2(22., 26.), summary, muted);
    }
    if open {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 5))
            .corner_radius(4.)
            .fill(ui.visuals().faint_bg_color)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt(("context-body", item.index))
                    .max_height(160.)
                    .show(ui, |ui| {
                        let body = if item.preview.is_empty() {
                            l.t("No text preview", "没有可预览的文本", "Нет текста")
                        } else {
                            &item.preview
                        };
                        ui.add(
                            egui::Label::new(RichText::new(body).monospace().size(12.))
                                .wrap()
                                .selectable(true),
                        );
                        if item.chars > 280 {
                            ui.weak(format!("… {}", item.chars));
                        }
                    });
            });
    }
    r.clicked()
}

impl Inspector {
    pub(super) fn messages(&mut self, ui: &mut Ui, l: Lang, chat: &Chat) -> Option<&'static str> {
        let mut action = None;
        ui.horizontal(|ui| {
            let label = match &self.preview {
                Some(p) => format!(
                    "{} {} · ~{} tokens",
                    p.message_count,
                    l.t("messages", "条消息", "сообщ."),
                    p.tokens().map(tokens).unwrap_or_else(|| "?".into())
                ),
                None if self.pending.is_some() => l
                    .t("Loading context…", "正在读取上下文…", "Загрузка контекста…")
                    .into(),
                None => l.t("Context", "上下文", "Контекст").into(),
            };
            ui.strong(label);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let refresh = ui.small_button(l.t("Refresh", "刷新", "Обновить"));
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(ui, &refresh, "Refresh context");
                if refresh.clicked() {
                    self.refresh();
                    ui.ctx().request_repaint();
                }
                ui.menu_button("⋯", |ui| {
                    if ui
                        .button(l.t("Compact context", "压缩上下文", "Сжать контекст"))
                        .clicked()
                    {
                        action = Some("compact");
                        ui.close();
                    }
                    if chat.context.is_null() {
                        if ui
                            .button(l.t(
                                "Load session details",
                                "读取会话详情",
                                "Загрузить сведения",
                            ))
                            .clicked()
                        {
                            action = Some("desktop_context");
                            ui.close();
                        }
                    } else {
                        if let Some(prompt) = chat.context["systemPrompt"].as_str() {
                            ui.collapsing(
                                l.t("System prompt", "系统提示词", "Системная инструкция"),
                                |ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(180.)
                                        .show(ui, |ui| ui.monospace(prompt));
                                },
                            );
                        }
                        if let Some(tools) = chat.context["tools"].as_array() {
                            ui.collapsing(
                                l.t("Active tools", "启用的工具", "Инструменты"),
                                |ui| {
                                    for name in tools.iter().filter_map(|v| v.as_str()) {
                                        ui.monospace(name);
                                    }
                                },
                            );
                        }
                    }
                });
            });
        });
        ui.separator();
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, &self.error);
        }
        #[cfg(feature = "qa-input")]
        self.drawn.clear();
        let Some(p) = &self.preview else {
            if self.pending.is_none() && self.error.is_empty() {
                ui.weak(l.t(
                    "Send a message to see the model context.",
                    "发送消息后即可查看模型上下文。",
                    "Отправьте сообщение, чтобы увидеть контекст.",
                ));
            }
            return action;
        };
        if p.segments.is_empty() {
            ui.weak(l.t(
                "No messages in this context.",
                "此上下文中没有消息。",
                "В контексте нет сообщений.",
            ));
            return action;
        }
        egui::ScrollArea::vertical()
            .id_salt((
                "context-list",
                self.selection,
                self.file.as_ref(),
                self.leaf.as_ref(),
            ))
            .show_viewport(ui, |ui, viewport| {
                self.rows.show(
                    ui,
                    viewport,
                    &p.segments,
                    |s, line, gap| {
                        if s.preview.is_empty() {
                            28. + gap
                        } else {
                            32. + 2. * line + gap
                        }
                    },
                    |ui, _, s| {
                        #[cfg(feature = "qa-input")]
                        self.drawn.push(s.index);
                        ui.push_id(s.index, |ui| {
                            let open = self.expanded.contains(&s.index);
                            if row(ui, s, open, l) && !self.expanded.remove(&s.index) {
                                self.expanded.insert(s.index);
                            }
                        });
                    },
                );
            });
        action
    }
}
