//! Session capabilities and the host-wide cache policy from the encrypted v1 protocol.
use eframe::egui::{self, RichText, Ui};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Capability {
    id: String,
    available: bool,
    enabled: bool,
    reason: Option<String>,
    prompt_tokens: usize,
    tools: usize,
    core_tools: Option<usize>,
}
#[derive(Deserialize)]
struct Catalog {
    capabilities: Vec<Capability>,
}
pub(super) type Request = (&'static str, Value);
pub(super) enum Action {
    Back,
    Apply(Vec<Request>),
    Reload,
}
pub(super) struct Panel {
    pub key: String,
    rows: Vec<Capability>,
    cache: Option<String>,
    pending: usize,
    errors: Vec<String>,
}
impl Panel {
    pub fn new(key: String) -> Self {
        Self {
            key,
            rows: vec![],
            cache: None,
            pending: 0,
            errors: vec![],
        }
    }
    pub fn requests(&self) -> Vec<Request> {
        vec![
            ("capability.list", json!({"sessionKey":self.key})),
            ("settings.cacheWarming.get", json!({})),
        ]
    }
    pub fn start(&mut self, n: usize) {
        self.pending += n;
    }
    pub fn receive(&mut self, method: &str, result: Result<Value, String>) {
        self.pending = self.pending.saturating_sub(1);
        let result = result.and_then(|data| match method {
            "capability.list" => serde_json::from_value::<Catalog>(data)
                .map(|r| self.rows = r.capabilities)
                .map_err(|e| e.to_string()),
            "capability.set" => serde_json::from_value::<Vec<String>>(data["enabled"].clone())
                .map(|enabled| {
                    for row in &mut self.rows {
                        row.enabled = enabled.contains(&row.id)
                    }
                })
                .map_err(|e| e.to_string()),
            _ => match data["mode"]
                .as_str()
                .filter(|s| matches!(*s, "streaming" | "idle" | "off"))
            {
                Some(s) => {
                    self.cache = Some(s.into());
                    Ok(())
                }
                None => Err("Invalid cache policy".into()),
            },
        });
        if let Err(e) = result
            && !self.errors.contains(&e)
        {
            self.errors.push(e)
        }
    }
    fn set(&self, id: &str, on: bool) -> Request {
        (
            "capability.set",
            json!({"sessionKey":self.key,"id":id,"on":on}),
        )
    }
    pub fn show(&mut self, ui: &mut Ui, zh: bool, operator: bool) -> Option<Action> {
        let t = |en, cn| if zh { cn } else { en };
        let back = ui
            .horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let back = ui.add(egui::Button::new(t("Back", "返回")).frame(false));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.heading(t("Tools", "工具"));
                        if self.pending > 0 {
                            ui.spinner();
                        }
                    });
                    back.clicked()
                })
                .inner
            })
            .inner;
        if back || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Some(Action::Back);
        }
        let enabled = operator && self.pending == 0;
        let mut action = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !operator {
                    ui.weak(t("Read-only access", "只读访问"));
                }
                for error in &self.errors {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if !self.errors.is_empty() && ui.button(t("Retry", "重试")).clicked() {
                    self.errors.clear();
                    action = Some(Action::Reload);
                }
                group(ui, t("This session", "当前会话"));
                for row in self
                    .rows
                    .iter()
                    .filter(|r| matches!(r.id.as_str(), "pi-ui" | "canvas"))
                {
                    let (title, desc) = if row.id == "canvas" {
                        (
                            t("Canvas", "画布"),
                            t(
                                "Show charts and documents on the desktop canvas.",
                                "在桌面画布上展示图表和文档。",
                            ),
                        )
                    } else {
                        (
                            t("Visual answers", "可视化回复"),
                            t(
                                "Show interactive charts, tables and cards in replies.",
                                "在回复中展示可交互的图表、表格和卡片。",
                            ),
                        )
                    };
                    if capability_row(ui, row, title, desc, zh, enabled && row.available) {
                        action = Some(Action::Apply(vec![self.set(&row.id, !row.enabled)]));
                    }
                }
                let browser = self.rows.iter().find(|r| r.id == "browser");
                let chrome = self.rows.iter().find(|r| r.id == "chrome");
                if browser.is_some() || chrome.is_some() {
                    ui.strong(t("Browser", "浏览器"));
                    let selected = if chrome.is_some_and(|r| r.enabled) {
                        "chrome"
                    } else if browser.is_some_and(|r| r.enabled) {
                        "browser"
                    } else {
                        "off"
                    };
                    ui.horizontal_wrapped(|ui| {
                        for (id, label, cap) in [
                            ("off", t("Off", "关闭"), None),
                            ("browser", t("Built-in", "内置"), browser),
                            ("chrome", "Chrome", chrome),
                        ] {
                            if id != "off" && cap.is_none() {
                                continue;
                            }
                            if ui
                                .add_enabled(
                                    enabled && cap.is_none_or(|r| r.available),
                                    egui::Button::selectable(selected == id, label),
                                )
                                .clicked()
                                && selected != id
                            {
                                let mut requests = Vec::new();
                                for r in [browser, chrome]
                                    .into_iter()
                                    .flatten()
                                    .filter(|r| r.enabled && r.id != id)
                                {
                                    requests.push(self.set(&r.id, false));
                                }
                                if id != "off" {
                                    requests.push(self.set(id, true));
                                }
                                action = Some(Action::Apply(requests));
                            }
                        }
                    });
                    if let Some(row) = if selected == "chrome" {
                        chrome
                    } else {
                        browser.or(chrome)
                    } {
                        meta(ui, row, zh);
                    }
                    if [browser, chrome]
                        .into_iter()
                        .flatten()
                        .all(|r| !r.available)
                    {
                        ui.weak(t(
                            "Browser tools are unavailable on this host.",
                            "此桌面主机的浏览器工具不可用。",
                        ));
                    } else if chrome
                        .is_some_and(|r| r.reason.as_deref() == Some("extension-disconnected"))
                    {
                        ui.weak(t(
                            "Connect the Chrome extension on the host.",
                            "请在桌面主机连接 Chrome 扩展。",
                        ));
                    }
                }
                ui.add_space(8.);
                ui.separator();
                group(ui, t("Desktop settings", "桌面全局设置"));
                ui.strong(t("Cache warming", "缓存预热"));
                ui.horizontal_wrapped(|ui| {
                    for (mode, label) in [
                        ("off", t("Off", "关闭")),
                        ("streaming", t("Streaming", "生成时")),
                        ("idle", t("Idle", "空闲时")),
                    ] {
                        let current = self.cache.as_deref() == Some(mode);
                        if ui
                            .add_enabled(
                                enabled && self.cache.is_some(),
                                egui::Button::selectable(current, label),
                            )
                            .clicked()
                            && !current
                        {
                            action = Some(Action::Apply(vec![(
                                "settings.cacheWarming.set",
                                json!({"mode":mode}),
                            )]));
                        }
                    }
                });
                if let Some(mode) = self.cache.as_deref() {
                    ui.weak(match mode {
                        "off" => t("Skip automatic cache refreshes.", "不自动刷新缓存。"),
                        "idle" => t(
                            "Allow cache refreshes between turns.",
                            "允许在两轮对话之间刷新缓存。",
                        ),
                        _ => t(
                            "Allow cache refreshes during a response.",
                            "允许在生成回复期间刷新缓存。",
                        ),
                    });
                }
            });
        action
    }
}
fn capability_row(
    ui: &mut Ui,
    row: &Capability,
    title: &str,
    desc: &str,
    zh: bool,
    enabled: bool,
) -> bool {
    let visuals = ui.visuals();
    let outline = visuals.widgets.noninteractive.bg_stroke;
    let frame = egui::Frame::new()
        .fill(visuals.faint_bg_color)
        .stroke(outline)
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(12, 9));
    let card = frame
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.;
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).strong().size(16.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(36., 21.), egui::Sense::hover());
                    let track = if row.enabled {
                        ui.visuals().hyperlink_color
                    } else {
                        ui.visuals().widgets.inactive.bg_fill
                    };
                    ui.painter()
                        .rect(rect, 11, track, outline, egui::StrokeKind::Inside);
                    let x = if row.enabled {
                        rect.right() - 10.5
                    } else {
                        rect.left() + 10.5
                    };
                    let knob = if row.enabled {
                        ui.visuals().panel_fill
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.painter()
                        .circle_filled(egui::pos2(x, rect.center().y), 7., knob);
                });
            });
            ui.label(desc);
            meta(ui, row, zh);
        })
        .response;
    let response = ui.interact(
        card.rect,
        ui.id().with(("capability", &row.id)),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, row.enabled, title)
    });
    if response.has_focus() {
        ui.painter().rect_stroke(
            card.rect,
            12,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    enabled && response.clicked()
}
fn group(ui: &mut Ui, name: &str) {
    ui.add_space(12.);
    ui.label(
        RichText::new(name)
            .small()
            .strong()
            .color(ui.visuals().weak_text_color()),
    );
    ui.add_space(4.);
}
fn meta(ui: &mut Ui, row: &Capability, zh: bool) {
    let count = format!("≈ {:.1}k tokens", row.prompt_tokens as f32 / 1000.);
    let text = if let Some(core) = row.core_tools {
        if zh {
            format!("{count} · {core}/{} 个核心工具", row.tools)
        } else {
            format!("{count} · {core}/{} core tools", row.tools)
        }
    } else if row.tools > 0 {
        if zh {
            format!("{count} · {} 个工具", row.tools)
        } else {
            format!("{count} · {} tools", row.tools)
        }
    } else {
        count
    };
    ui.label(RichText::new(text).small().weak());
}
