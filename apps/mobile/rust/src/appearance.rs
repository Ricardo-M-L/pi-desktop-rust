use eframe::egui::{
    self, Button, Color32, FontFamily, FontId, RichText, Stroke, TextStyle, Ui, vec2,
};
use serde_json::Value;

#[path = "../../../../native/desktop/brand.rs"]
mod brand;

#[cfg(any(target_os = "android", test))]
#[path = "../../../../native/desktop/cjk_fonts.rs"]
mod cjk_fonts;

fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

// Values follow the original companion's light and dark Pi palettes.
pub(crate) fn install(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        let dark = v.dark_mode;
        let (bg, surface, ink, muted, line, blue) = if dark {
            (0x1f1f1f, 0x2b2b2b, 0xd9d9d9, 0xababab, 0x393939, 0x4daafc)
        } else {
            (0xffffff, 0xf4f4f5, 0x09090b, 0x52525b, 0xe7e7ea, 0x165dff)
        };
        v.panel_fill = rgb(bg);
        v.window_fill = rgb(bg);
        v.extreme_bg_color = rgb(surface);
        v.code_bg_color = rgb(if dark { 0x262626 } else { 0xf6f6f7 });
        v.weak_text_color = Some(rgb(muted));
        v.hyperlink_color = rgb(blue);
        v.selection.bg_fill = rgb(blue).gamma_multiply(0.3);
        v.selection.stroke = Stroke::new(1.0_f32, rgb(blue));
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.fg_stroke.color = rgb(ink);
            w.bg_stroke = Stroke::new(1.0_f32, rgb(line));
            w.corner_radius = 8.into();
        }
        v.widgets.inactive.weak_bg_fill = rgb(surface);
        v.widgets.hovered.weak_bg_fill = rgb(if dark { 0x353535 } else { 0xeceef2 });
        v.widgets.active.weak_bg_fill = rgb(if dark { 0x404040 } else { 0xdfe3eb });
        v.error_fg_color = rgb(if dark { 0xf85149 } else { 0xd4302f });
        s.spacing.item_spacing = vec2(8., 8.);
        s.spacing.interact_size = vec2(44., 44.);
        s.spacing.button_padding = vec2(12., 8.);
        for (style, size) in [
            (TextStyle::Heading, 25.),
            (TextStyle::Body, 15.),
            (TextStyle::Button, 15.),
            (TextStyle::Small, 12.),
        ] {
            s.text_styles.insert(style, FontId::proportional(size));
        }
        s.text_styles
            .insert(TextStyle::Monospace, FontId::monospace(13.));
    });
    #[cfg(target_os = "android")]
    {
        let mut fonts = egui::FontDefinitions::default();
        if let Ok(bytes) = std::fs::read("/system/fonts/Roboto-Regular.ttf") {
            fonts.font_data.insert(
                "android-ui".into(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "android-ui".into());
        }
        // Android's system partition is read-only. Keep the mapping alive for the font
        // parser, letting the OS page glyphs in without copying the entire collection.
        static CJK: std::sync::OnceLock<Option<memmap2::Mmap>> = std::sync::OnceLock::new();
        if let Some(mapping) = CJK.get_or_init(|| {
            let file = std::fs::File::open("/system/fonts/NotoSansCJK-Regular.ttc").ok()?;
            unsafe { memmap2::Mmap::map(&file).ok() }
        }) {
            let mut face = egui::FontData::from_static(mapping.as_ref());
            face.index = 2; // Noto Sans CJK SC in Android's system collection.
            cjk_fonts::register(&mut fonts, "android-cjk", face);
        }
        ctx.set_fonts(fonts);
    }
}

pub(crate) fn masthead(ui: &mut Ui) {
    ui.horizontal(|ui| {
        brand::mark(
            ui,
            27.,
            ui.visuals().strong_text_color(),
            ui.visuals().panel_fill,
        );
        ui.label(RichText::new("pi Remote").size(16.).strong());
    });
}

pub(crate) fn primary(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let color = if ui.visuals().dark_mode {
        rgb(0x101820)
    } else {
        Color32::WHITE
    };
    let width = ui.available_width();
    ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized(
            [width, 48.],
            Button::new(RichText::new(label).color(color).strong())
                .corner_radius(10)
                .fill(ui.visuals().hyperlink_color),
        )
    })
    .inner
    .clicked()
}

pub(crate) fn message_action(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let v = ui.visuals();
    let (fill, ink) = if enabled {
        (
            v.hyperlink_color,
            if v.dark_mode {
                rgb(0x101820)
            } else {
                Color32::WHITE
            },
        )
    } else {
        (v.widgets.inactive.weak_bg_fill, v.weak_text_color())
    };
    ui.add_enabled(
        enabled,
        Button::new(RichText::new(label).strong().color(ink))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(12)
            .min_size(vec2(68., 44.)),
    )
    .clicked()
}

pub(crate) fn message_field(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    session: egui::Id,
    compact: bool,
) {
    let id = session.with("input");
    let limit = if compact {
        44.
    } else {
        (ui.ctx().content_rect().height() * 0.20).clamp(44., 126.)
    };
    ui.scope(|ui| {
        ui.set_max_height(limit);
        egui::ScrollArea::vertical()
            .id_salt(session.with("scroll"))
            .max_height(limit)
            .min_scrolled_height(40.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let field = egui::TextEdit::multiline(text)
                    .id(id)
                    .desired_rows(1)
                    .desired_width(f32::INFINITY)
                    .min_size(vec2(0., 44.))
                    .frame(false)
                    .margin(egui::Margin::symmetric(6, 10))
                    .hint_text(hint)
                    .show(ui);
                // A file picker inserts at the saved cursor without reopening the IME.
                if let Some(cursor) =
                    ui.data_mut(|data| data.remove_temp::<usize>(id.with("reveal")))
                {
                    let line = field
                        .galley
                        .pos_from_cursor(egui::text::CCursor::new(cursor));
                    ui.scroll_to_rect(line.translate(field.galley_pos.to_vec2()), None);
                }
            });
    });
}

pub(crate) fn row(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    enabled: bool,
    time: Option<&str>,
    subtitle_color: Option<Color32>,
) -> egui::Response {
    let width = ui.available_width();
    let height = if subtitle.is_empty() { 48. } else { 66. };
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, height),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
    let visuals = ui.visuals();
    let ink = visuals.text_color();
    let muted = visuals.weak_text_color();
    if response.is_pointer_button_down_on()
        || response.has_focus()
        || (response.hovered() && enabled)
    {
        ui.painter()
            .rect_filled(rect, 6, visuals.widgets.hovered.weak_bg_fill);
    }
    let left = rect.left() + 4.;
    if ui.is_rect_visible(rect) {
        let title_y = rect.center().y - if subtitle.is_empty() { 10. } else { 21. };
        let timestamp = time.filter(|_| width >= 170.).map(|time| {
            ui.painter()
                .layout_no_wrap(time.to_owned(), FontId::proportional(12.), muted)
        });
        let text = |s: &str, size, color, y, max_width: f32| {
            let mut job = egui::text::LayoutJob::simple_singleline(
                s.to_owned(),
                FontId::proportional(size),
                color,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.max(1.));
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(egui::pos2(left, y), galley, color);
        };
        let end = if let Some(galley) = timestamp {
            let x = rect.right() - 4. - galley.size().x;
            ui.painter()
                .galley(egui::pos2(x, title_y + 3.), galley, muted);
            x - 10.
        } else {
            let point = rect.right_center() - vec2(7., 0.);
            ui.painter().add(egui::Shape::line(
                vec![
                    point + vec2(-3., -4.),
                    point + vec2(1., 0.),
                    point + vec2(-3., 4.),
                ],
                Stroke::new(1.5_f32, muted),
            ));
            point.x - 14.
        };
        text(title, 16., ink, title_y, end - left);
        if !subtitle.is_empty() {
            text(
                subtitle,
                13.,
                subtitle_color.unwrap_or(muted),
                rect.center().y + 3.,
                (rect.right() - left) - if time.is_some() { 4. } else { 24. },
            );
        }
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            visuals.widgets.noninteractive.bg_stroke,
        );
    }
    response
}

pub(crate) fn search_button(ui: &mut Ui, label: &str) -> egui::Response {
    let (rect, response) = icon_button(ui, true, label);
    let center = rect.center() - vec2(1.5, 1.5);
    let ink = Stroke::new(1.6, ui.visuals().text_color());
    ui.painter().circle_stroke(center, 5.5, ink);
    ui.painter()
        .line_segment([center + vec2(4., 4.), center + vec2(9., 9.)], ink);
    response
}

fn icon_button(ui: &mut Ui, enabled: bool, label: &str) -> (egui::Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(
        vec2(44., 44.),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let visuals = ui.style().interact(&response);
    if response.hovered() && enabled || response.has_focus() {
        ui.painter().rect_filled(rect, 8., visuals.weak_bg_fill);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            8.,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    (rect, response.on_hover_text(label))
}

pub(crate) fn rename_button(ui: &mut Ui, enabled: bool, label: &str) -> egui::Response {
    let (rect, response) = icon_button(ui, enabled, label);
    let ink = if enabled {
        ui.visuals().weak_text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.5)
    };
    let stroke = Stroke::new(1.45_f32, ink);
    let p = |x, y| rect.center() + vec2(x, y);
    ui.painter().add(egui::Shape::line(
        vec![
            p(-6., 6.),
            p(-5., 2.),
            p(3., -6.),
            p(6., -3.),
            p(-2., 5.),
            p(-6., 6.),
        ],
        stroke,
    ));
    ui.painter().line_segment([p(1., -4.), p(4., -1.)], stroke);
    response
}

pub(crate) fn user_message(ui: &mut Ui, text: &str) -> egui::Response {
    let available = ui.available_width();
    let wrap = (available.min(420.) * 0.86 - 24.).max(1.);
    let ink = ui.visuals().text_color();
    let galley = ui
        .painter()
        .layout(text.into(), TextStyle::Body.resolve(ui.style()), ink, wrap);
    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
        let bubble = egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .corner_radius(egui::CornerRadius {
                nw: 14,
                ne: 14,
                sw: 14,
                se: 4,
            })
            .inner_margin(egui::Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.add(egui::Label::new(galley).selectable(false));
            })
            .response;
        ui.interact(bubble.rect, bubble.id.with("message"), egui::Sense::click())
    })
    .inner
}

pub(crate) fn generation_status(ui: &mut Ui, label: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(7., 7.), egui::Sense::hover());
        ui.painter()
            .circle_filled(r.center(), 3., ui.visuals().hyperlink_color);
        ui.label(
            RichText::new(label)
                .size(13.)
                .color(ui.visuals().weak_text_color()),
        );
    });
}

pub(crate) fn tool_detail(ui: &mut Ui, detail: &Value, chinese: bool) {
    let label = |en, zh| if chinese { zh } else { en };
    let node = &detail["node"];
    let kind = node["template"].as_str().unwrap_or("Tool");
    let status = node["status"].as_str().unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(kind)
                .monospace()
                .color(ui.visuals().weak_text_color()),
        );
        if !status.is_empty() {
            let (word, color) = match status {
                "ok" => (
                    label("Completed", "已完成"),
                    rgb(if ui.visuals().dark_mode {
                        0x3fb950
                    } else {
                        0x12813a
                    }),
                ),
                "error" => (label("Failed", "失败"), ui.visuals().error_fg_color),
                "running" => (label("Running", "运行中"), ui.visuals().hyperlink_color),
                other => (other, ui.visuals().weak_text_color()),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(word).size(13.).color(color));
            });
        }
    });
    ui.label(
        RichText::new(node["title"].as_str().unwrap_or("Tool"))
            .size(22.)
            .strong(),
    );
    if let Some(fields) = node["fields"].as_object() {
        for (key, value) in fields {
            if key == "path" && value == &node["title"] {
                continue;
            }
            let display = match value {
                Value::String(s) if !s.is_empty() && s.len() <= 240 => s.to_owned(),
                Value::Number(_) | Value::Bool(_) => value.to_string(),
                _ => continue,
            };
            ui.horizontal_wrapped(|ui| {
                ui.weak(key);
                ui.monospace(display);
            });
        }
    }
    if let Some(text) = detail["output"].as_str().filter(|s| !s.is_empty()) {
        ui.add_space(12.);
        ui.label(RichText::new(label("Output", "输出")).strong());
        egui::Frame::new()
            .fill(ui.visuals().code_bg_color)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add(
                    egui::Label::new(
                        RichText::new(text).font(FontId::new(13., FontFamily::Monospace)),
                    )
                    .wrap()
                    .selectable(true),
                );
            });
    }
}

pub(crate) fn updated_at(
    session: &Value,
    now: chrono::DateTime<chrono::Local>,
    chinese: bool,
) -> Option<String> {
    let ms = session["updatedAt"].as_i64().filter(|t| *t > 0)?;
    let then = chrono::DateTime::from_timestamp_millis(ms)?.with_timezone(&chrono::Local);
    let elapsed = now.signed_duration_since(then).num_seconds().max(0);
    Some(if elapsed < 60 {
        if chinese { "刚刚" } else { "now" }.into()
    } else if elapsed < 3600 {
        let minutes = elapsed / 60;
        if chinese {
            format!("{minutes} 分钟")
        } else {
            format!("{minutes}m")
        }
    } else if then.date_naive() == now.date_naive() {
        let hours = elapsed / 3600;
        if chinese {
            format!("{hours} 小时")
        } else {
            format!("{hours}h")
        }
    } else if now.date_naive().pred_opt() == Some(then.date_naive()) {
        if chinese { "昨天" } else { "Yesterday" }.into()
    } else {
        then.format(if chinese { "%-m月%-d日" } else { "%b %-d" })
            .to_string()
    })
}

pub(crate) fn branches(
    ui: &mut Ui,
    branches: &[Value],
    chinese: bool,
    can_switch: bool,
) -> Option<crate::navigation::Dialog> {
    if branches.is_empty() {
        ui.weak(if chinese {
            "暂无会话分支。"
        } else {
            "No branches yet."
        });
    }
    let now = chrono::Local::now();
    for branch in branches {
        ui.add_space(6.);
        let title = branch["title"].as_str().unwrap_or("…");
        let turns = branch["turns"].as_u64().unwrap_or(0);
        let mut meta = if chinese {
            format!("{turns} 轮对话")
        } else if turns == 1 {
            "1 turn".into()
        } else {
            format!("{turns} turns")
        };
        if let Some(age) = updated_at(branch, now, chinese) {
            meta.push_str(" · ");
            meta.push_str(&age);
        }
        ui.horizontal(|ui| {
            if branch["current"] == true {
                let label = if chinese {
                    "当前分支"
                } else {
                    "Current branch"
                };
                ui.label(
                    RichText::new(label)
                        .small()
                        .strong()
                        .color(ui.visuals().hyperlink_color),
                );
            }
            ui.label(
                RichText::new(meta)
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
        });
        ui.label(RichText::new(title).size(17.).strong());
        if let Some(reply) = branch["reply"].as_str() {
            ui.weak(reply);
        }
        if let Some(first) = branch["divergedAt"].as_str() {
            ui.weak(if chinese {
                format!("分支起点 · {first}")
            } else {
                format!("Branched from · {first}")
            });
        }
        if can_switch
            && branch["current"] != true
            && let Some(leaf) = branch["leafId"].as_str()
            && ui
                .button(if chinese {
                    "选择分支"
                } else {
                    "Select branch"
                })
                .clicked()
        {
            return Some(crate::navigation::Dialog::Branch {
                leaf: leaf.into(),
                title: title.into(),
            });
        }
        ui.add_space(6.);
        ui.separator();
    }
    None
}
