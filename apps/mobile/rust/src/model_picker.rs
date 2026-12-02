//! Session-scoped model selection. The registry is requested only while this screen is open.
use eframe::egui::{self, Color32, FontId, RichText, Stroke, Ui, vec2};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    models: Vec<Model>,
    current: Option<String>,
    thinking: Option<String>,
    available_thinking: Vec<String>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
    name: Option<String>,
    provider: Option<String>,
    group: Option<String>,
    #[serde(skip)]
    search_terms: String,
}

const LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const LEVEL_NAMES: [&str; 7] = ["Off", "Minimal", "Low", "Medium", "High", "XHigh", "Max"];
const DESCRIPTIONS: [(&str, &str); 7] = [
    ("Answer directly", "直接回答"),
    ("Barely reasons", "极少推理"),
    ("Simple asks", "简单问题"),
    ("Everyday default", "日常默认"),
    ("Complex changes, debugging", "复杂改动、排查"),
    ("Large refactors, hard bugs", "大型重构、疑难"),
    ("Longest reasoning, slow and costly", "最长推理，慢且贵"),
];
const GROUPS: [(&str, &str, &str); 3] = [
    ("custom", "Custom", "自定义"),
    ("apiKey", "API keys", "API Key"),
    ("login", "Signed-in accounts", "登录账号"),
];
enum Row {
    Group(usize),
    Model(usize),
}

pub(super) enum Action {
    Close,
    Request(&'static str, Value),
}
pub(super) struct Picker {
    pub key: String,
    catalog: Option<Catalog>,
    rows: Vec<Row>,
    tops: Vec<f32>,
    query: String,
    thinking_tab: bool,
    preview: Option<usize>,
    fetching: bool,
    invalidated: bool,
    saving: bool,
    error: String,
}

impl Picker {
    pub fn new(key: String) -> Self {
        Self {
            key,
            catalog: None,
            rows: Vec::new(),
            tops: Vec::new(),
            query: String::new(),
            thinking_tab: false,
            preview: None,
            fetching: false,
            invalidated: false,
            saving: false,
            error: String::new(),
        }
    }
    pub fn open_thinking(&mut self) {
        self.thinking_tab = true;
    }

    pub fn invalidate(&mut self) -> Option<Action> {
        self.invalidated = true;
        self.refresh()
    }
    pub fn refresh(&mut self) -> Option<Action> {
        if self.fetching || self.saving {
            return None;
        }
        self.invalidated = false;
        self.fetching = true;
        Some(Action::Request(
            "model.list",
            json!({"sessionKey":self.key}),
        ))
    }
    fn filter(&mut self) {
        self.rows.clear();
        self.tops.clear();
        let Some(catalog) = &self.catalog else { return };
        let query = self.query.trim().to_lowercase();
        for (group_index, (group, ..)) in GROUPS.iter().enumerate() {
            let mut first = true;
            for (index, model) in catalog.models.iter().enumerate() {
                let kind = match model.group.as_deref() {
                    Some("login") => "login",
                    Some("custom") => "custom",
                    _ => "apiKey",
                };
                if kind != *group {
                    continue;
                }
                if !query.is_empty()
                    && !model
                        .search_terms
                        .split('\0')
                        .any(|term| term.contains(&query))
                {
                    continue;
                }
                if first {
                    self.rows.push(Row::Group(group_index));
                    first = false;
                }
                self.rows.push(Row::Model(index));
            }
        }
        let mut top = 0.;
        for row in &self.rows {
            self.tops.push(top);
            top += match row {
                Row::Group(_) => 34.,
                Row::Model(_) => 58.,
            };
        }
        self.tops.push(top);
    }
    pub fn session_state(&mut self, state: &Value) {
        let model = state["model"].as_str();
        let thinking = state["thinking"].as_str();
        let levels = state["availableThinking"].as_array();
        if model.is_none() && thinking.is_none() && levels.is_none() {
            return;
        }
        // A desktop change can arrive after a catalog read began but before its response.
        if self.fetching {
            self.invalidated = true;
        }
        if let Some(catalog) = &mut self.catalog {
            if let Some(model) = model
                && catalog.current.as_deref() != Some(model)
            {
                catalog.current = Some(model.into());
                self.preview = None;
            }
            if let Some(level) = thinking
                && catalog.thinking.as_deref() != Some(level)
            {
                catalog.thinking = Some(level.into());
            }
            if let Some(levels) = levels
                && !catalog
                    .available_thinking
                    .iter()
                    .map(String::as_str)
                    .eq(levels.iter().filter_map(Value::as_str))
            {
                catalog.available_thinking = levels
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                self.preview = None;
            }
        }
    }
    pub fn receive(&mut self, method: &str, result: Result<Value, String>) -> Option<Action> {
        if method == "model.list" {
            self.fetching = false;
            match result
                .and_then(|v| serde_json::from_value::<Catalog>(v).map_err(|e| e.to_string()))
            {
                Ok(mut catalog) => {
                    for model in &mut catalog.models {
                        model.search_terms = [
                            Some(model.id.as_str()),
                            model.name.as_deref(),
                            model.provider.as_deref(),
                        ]
                        .into_iter()
                        .flatten()
                        .map(str::to_lowercase)
                        .collect::<Vec<_>>()
                        .join("\0");
                    }
                    self.catalog = Some(catalog);
                    self.filter();
                    self.error.clear();
                }
                Err(e) => self.error = e,
            }
            if self.invalidated {
                self.refresh()
            } else {
                None
            }
        } else {
            self.saving = false;
            self.preview = None;
            match result {
                Ok(_) => self.refresh(),
                Err(e) => {
                    self.error = e;
                    None
                }
            }
        }
    }
    pub fn show(&mut self, ui: &mut Ui, operator: bool, zh: bool) -> Option<Action> {
        let t = |en, cn| if zh { cn } else { en };
        let back = ui
            .horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let back = ui.add(egui::Button::new(t("Back", "返回")).frame(false));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.heading(t("Session model", "会话模型"));
                        if self.fetching || self.saving {
                            ui.spinner();
                        }
                    });
                    back.clicked()
                })
                .inner
            })
            .inner;
        if back || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Some(Action::Close);
        }
        ui.add_space(4.);
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .corner_radius(10)
            .inner_margin(3)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 2.) * 0.5;
                    for (thinking, label) in [
                        (false, t("Model", "模型")),
                        (true, t("Thinking", "思考级别")),
                    ] {
                        let selected = self.thinking_tab == thinking;
                        let ink = if selected {
                            ui.visuals().strong_text_color()
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        let fill = if selected {
                            ui.visuals().panel_fill
                        } else {
                            Color32::TRANSPARENT
                        };
                        let stroke = if selected {
                            ui.visuals().widgets.noninteractive.bg_stroke
                        } else {
                            Stroke::NONE
                        };
                        let button = egui::Button::new(RichText::new(label).color(ink))
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(8)
                            .min_size(vec2(width, 44.));
                        let response = ui.add(button);
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::SelectableLabel,
                                true,
                                selected,
                                label,
                            )
                        });
                        if response.clicked() {
                            self.thinking_tab = thinking;
                        }
                    }
                });
            });
        ui.add_space(4.);
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
            if ui.button(t("Retry", "重试")).clicked() {
                return self.refresh();
            }
        }
        let catalog = self.catalog.as_ref()?;
        if !operator {
            ui.weak(t("Read-only access", "当前设备仅可查看"));
        }
        let enabled = operator && !self.saving && !self.fetching;
        if self.thinking_tab {
            let allow: Vec<_> = LEVELS
                .iter()
                .enumerate()
                .filter_map(|(i, l)| {
                    (catalog.available_thinking.is_empty()
                        || catalog.available_thinking.iter().any(|s| s == l))
                    .then_some(i)
                })
                .collect();
            if allow.is_empty() {
                ui.weak(t("Not supported by this model", "当前模型不支持"));
                return None;
            }
            let selected = LEVELS
                .iter()
                .position(|s| Some(*s) == catalog.thinking.as_deref());
            let index = self.preview.or(selected).unwrap_or(allow[0]);
            ui.add_space(12.);
            let mut pick = None;
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .corner_radius(12)
                .inner_margin(16)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(LEVEL_NAMES[index]).size(24.).strong());
                    let (en, cn) = DESCRIPTIONS[index];
                    ui.weak(t(en, cn));
                    ui.add_space(8.);
                    let (preview, commit) = scale(ui, &allow, index, enabled, zh);
                    ui.horizontal(|ui| {
                        ui.weak(LEVEL_NAMES[0]);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.weak(LEVEL_NAMES[6]);
                        });
                    });
                    if let Some(i) = preview {
                        self.preview = Some(i);
                    }
                    if commit {
                        pick = self.preview.take();
                    }
                });
            if let Some(i) = pick
                && selected != Some(i)
            {
                self.saving = true;
                return Some(Action::Request(
                    "thinking.set",
                    json!({"sessionKey":self.key,"level":LEVELS[i]}),
                ));
            }
            return None;
        }
        if catalog.models.len() > 8 {
            let search = egui::TextEdit::singleline(&mut self.query)
                .hint_text(t("Search models", "搜索模型"))
                .vertical_align(egui::Align::Center)
                .margin(egui::Margin::symmetric(12, 0))
                .desired_width(f32::INFINITY);
            // Keep the filter caret visible without waking the renderer to blink an otherwise idle list.
            let field = ui
                .scope(|ui| {
                    ui.visuals_mut().text_cursor.blink = false;
                    ui.add_sized([ui.available_width(), 44.], search)
                })
                .inner;
            if field.changed() {
                self.filter();
            }
        }
        let catalog = self.catalog.as_ref()?;
        if self.rows.is_empty() {
            ui.add_space(12.);
            ui.weak(if self.query.trim().is_empty() {
                t("No available models", "没有可用模型")
            } else {
                t("No matching models", "没有找到匹配的模型")
            });
        }
        let mut choice = None;
        egui::ScrollArea::vertical()
            .id_salt("model-catalog")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let total = self.tops.last().copied().unwrap_or_default();
                let (content, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), total), egui::Sense::hover());
                let first = self
                    .tops
                    .partition_point(|&y| y <= viewport.top())
                    .saturating_sub(1);
                let last = self
                    .tops
                    .partition_point(|&y| y < viewport.bottom())
                    .min(self.rows.len());
                for n in first.min(last)..last {
                    let rect = egui::Rect::from_min_max(
                        content.min + vec2(0., self.tops[n]),
                        egui::pos2(content.right(), content.top() + self.tops[n + 1]),
                    );
                    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(n).max_rect(rect));
                    let ui = &mut child;
                    match self.rows[n] {
                        Row::Group(n) => {
                            let (_, en, cn) = GROUPS[n];
                            ui.painter().text(
                                rect.left_center() + vec2(4., 0.),
                                egui::Align2::LEFT_CENTER,
                                t(en, cn),
                                FontId::proportional(13.),
                                ui.visuals().weak_text_color(),
                            );
                        }
                        Row::Model(n) => {
                            let model = &catalog.models[n];
                            let selected = Some(&model.id) == catalog.current.as_ref();
                            let name = model.name.as_deref().unwrap_or(&model.id);
                            if model_row(
                                ui,
                                name,
                                &model.id,
                                selected,
                                enabled,
                                t("Selected", "已选"),
                            )
                            .clicked()
                                && enabled
                                && !selected
                            {
                                choice = Some(model.id.clone());
                            }
                        }
                    }
                }
            });
        if let Some(id) = choice {
            self.saving = true;
            return Some(Action::Request(
                "model.set",
                json!({"sessionKey":self.key,"modelId":id}),
            ));
        }
        None
    }
}

fn model_row(
    ui: &mut Ui,
    name: &str,
    id: &str,
    selected: bool,
    enabled: bool,
    selected_label: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 54.),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, selected, name)
    });
    let v = ui.visuals();
    if selected || response.has_focus() || (enabled && response.hovered()) {
        ui.painter().rect_filled(
            rect,
            9,
            if selected {
                v.hyperlink_color.gamma_multiply(0.12)
            } else {
                v.extreme_bg_color
            },
        );
    }
    let pad = 10.;
    let end = if selected {
        let badge = ui.painter().layout_no_wrap(
            selected_label.into(),
            FontId::proportional(12.),
            v.hyperlink_color,
        );
        let w = badge.size().x;
        ui.painter().galley(
            egui::pos2(
                rect.right() - w - pad,
                rect.center().y - badge.size().y / 2.,
            ),
            badge,
            v.hyperlink_color,
        );
        rect.right() - w - 2. * pad
    } else {
        rect.right() - pad
    };
    for (line, size, color, y) in [
        (name, 16., v.strong_text_color(), rect.top() + 6.),
        (id, 12., v.weak_text_color(), rect.top() + 31.),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(
            line.into(),
            FontId::proportional(size),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((end - rect.left() - pad).max(1.));
        let galley = ui.painter().layout_job(job);
        ui.painter()
            .galley(egui::pos2(rect.left() + pad, y), galley, color);
    }
    response
}

fn nearest(allow: &[usize], position: f32) -> usize {
    *allow
        .iter()
        .min_by(|a, b| ((**a as f32 - position).abs()).total_cmp(&(**b as f32 - position).abs()))
        .unwrap()
}

fn scale(
    ui: &mut Ui,
    allow: &[usize],
    index: usize,
    enabled: bool,
    zh: bool,
) -> (Option<usize>, bool) {
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 48.),
        if enabled {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::slider(
            enabled,
            index as f64,
            if zh { "思考级别" } else { "Thinking level" },
        )
    });
    let left = rect.left() + 10.;
    let step = ((rect.width() - 20.) / 6.).max(1.);
    let point = |i: usize| egui::pos2(left + i as f32 * step, rect.center().y);
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let accent = ui.visuals().hyperlink_color;
    let p = ui.painter();
    p.line_segment([point(0), point(6)], Stroke::new(3.0_f32, stroke));
    p.line_segment([point(0), point(index)], Stroke::new(3.0_f32, accent));
    for i in 0..7 {
        p.circle_filled(
            point(i),
            if allow.contains(&i) { 3.5 } else { 2. },
            if allow.contains(&i) && i <= index {
                accent
            } else {
                stroke
            },
        );
    }
    p.circle_filled(point(index), 8., accent);
    p.circle_filled(
        point(index),
        3.,
        if ui.visuals().dark_mode {
            Color32::BLACK
        } else {
            Color32::WHITE
        },
    );
    if response.has_focus() {
        p.rect_stroke(
            rect,
            8,
            Stroke::new(1.0_f32, accent),
            egui::StrokeKind::Inside,
        );
    }
    if !enabled {
        return (None, false);
    }
    if response.has_focus() {
        if ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            return (allow.iter().copied().find(|n| *n > index), true);
        }
        if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            return (allow.iter().copied().rev().find(|n| *n < index), true);
        }
    }
    let value = response
        .interact_pointer_pos()
        .map(|pos| nearest(allow, (pos.x - left) / step));
    (value, response.clicked() || response.drag_stopped())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picker_search_grouping_and_supported_stops() {
        let mut picker = Picker::new("session".into());
        picker.receive("model.list",Ok(json!({"models":[{"id":"api/Z","provider":"API"},{"id":"other/Foo","name":"Second","group":"custom"}],"availableThinking":["off","high"]})));
        assert!(matches!(
            picker.rows.as_slice(),
            [Row::Group(0), Row::Model(1), Row::Group(1), Row::Model(0)]
        ));
        picker.query = "sECo".into();
        picker.filter();
        assert!(matches!(
            picker.rows.as_slice(),
            [Row::Group(0), Row::Model(1)]
        ));
        assert_eq!(nearest(&[0, 4, 6], 2.1), 4);
        assert_eq!(nearest(&[0, 4, 6], -20.), 0);
        assert_eq!(nearest(&[0, 4, 6], 20.), 6);
        assert!(picker.refresh().is_some());
        assert!(picker.refresh().is_none());
    }
}
