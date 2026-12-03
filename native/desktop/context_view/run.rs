use super::{
    Inspector, Preview,
    render::{role_color, role_name, tokens},
};
use crate::{app::Lang, conversation::Chat};
use eframe::egui::{self, Align, Align2, FontId, Layout, Sense, Stroke, Ui};
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct RunMetrics {
    started: Option<Instant>,
    last_duration: Option<Duration>,
    sample: Option<Instant>,
    chars: usize,
    rate: Option<f64>,
    tools: u32,
    errors: u32,
    active: Option<(String, String)>,
    usage: Option<Value>,
}
impl RunMetrics {
    pub(crate) fn finish(&mut self) {
        if let Some(started) = self.started.take() {
            self.last_duration = Some(started.elapsed());
        }
        self.active = None;
        self.rate = None;
        self.sample = None;
    }
    pub(crate) fn delta(&mut self, text: &str) {
        if self.started.is_none() {
            return;
        }
        let since = self.sample.get_or_insert_with(Instant::now).elapsed();
        self.chars += text.encode_utf16().count();
        if since >= Duration::from_millis(250) && self.chars > 0 {
            let rate = self.chars as f64 / since.as_secs_f64();
            self.rate = Some(self.rate.map_or(rate, |prev| 0.65 * prev + 0.35 * rate));
            self.sample = Some(Instant::now());
            self.chars = 0;
        }
    }
    pub(crate) fn observe(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("agent_start") => {
                *self = Self {
                    started: Some(Instant::now()),
                    last_duration: self.last_duration,
                    usage: self.usage.take(),
                    ..Default::default()
                };
            }
            Some("message_start") if event["message"]["role"] == "assistant" => {
                self.sample = None;
                self.chars = 0;
                self.rate = None;
            }
            Some("message_end")
                if event["message"]["role"] == "assistant"
                    && event["message"]["usage"].is_object() =>
            {
                self.usage = Some(event["message"]["usage"].clone());
            }
            Some("tool_execution_start") => {
                self.active = Some((
                    event["toolName"].as_str().unwrap_or("tool").into(),
                    String::new(),
                ));
            }
            Some("tool_execution_update") => {
                let partial = &event["partialResult"];
                let line = partial["details"]["status"].as_str().or_else(|| {
                    partial["content"]
                        .as_array()?
                        .iter()
                        .filter_map(|b| b["text"].as_str())
                        .flat_map(str::lines)
                        .rfind(|s| !s.trim().is_empty())
                });
                if let Some(line) = line {
                    self.active = Some((
                        event["toolName"].as_str().unwrap_or("tool").into(),
                        line.chars().take(200).collect(),
                    ));
                }
            }
            Some("tool_execution_end") => {
                self.tools += 1;
                self.errors += u32::from(event["isError"] == true);
                self.active = None;
            }
            Some("agent_settled") => self.finish(),
            Some("agent_end") if event["willRetry"] != true => self.finish(),
            _ => {}
        }
    }
}

// The SDK's total takes precedence over per-role character estimates.
fn slices(preview: &Preview) -> Vec<(&str, u64)> {
    let mut roles: Vec<_> = preview
        .role_breakdown
        .iter()
        .map(|r| (r.role.as_str(), r.chars as f64))
        .collect();
    let total: f64 = roles.iter().map(|r| r.1).sum();
    if let Some(used) = preview.tokens() {
        let budget = used as f64 * 4.;
        if budget < total {
            for (_, chars) in &mut roles {
                *chars *= budget / total;
            }
        } else if budget > total {
            if let Some((_, other)) = roles.iter_mut().find(|(r, _)| *r == "other") {
                *other += budget - total;
            } else {
                roles.push(("other", budget - total));
            }
        }
    }
    let mut result: Vec<_> = roles
        .into_iter()
        .map(|(r, c)| (r, (c / 4.).round() as u64))
        .collect();
    if let (Some(window), Some(used)) = (preview.window(), preview.tokens())
        && window > used
    {
        result.push(("free", window - used));
    }
    result
}
fn chart(ui: &mut Ui, p: &Preview, l: Lang) {
    let slices = slices(p);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(88., 88.), Sense::hover());
        let painter = ui.painter_at(rect);
        let center = rect.center();
        let total: u64 = slices.iter().map(|(_, n)| n).sum();
        painter.circle_stroke(center, 34., Stroke::new(14_f32, role_color(ui, "free")));
        let mut angle = -std::f32::consts::FRAC_PI_2;
        for (role, n) in &slices {
            if *n == 0 || total == 0 {
                continue;
            }
            let span = std::f32::consts::TAU * (*n as f32 / total as f32);
            let steps = (span * 12.).ceil().max(2.) as usize;
            let points = (0..=steps)
                .map(|i| center + egui::Vec2::angled(angle + span * i as f32 / steps as f32) * 34.)
                .collect();
            painter.add(egui::Shape::line(
                points,
                Stroke::new(14_f32, role_color(ui, role)),
            ));
            angle += span;
        }
        let used = p.tokens().map(tokens).unwrap_or_else(|| "?".into());
        painter.text(
            center - egui::vec2(0., 6.),
            Align2::CENTER_CENTER,
            used,
            FontId::proportional(14.),
            ui.visuals().text_color(),
        );
        let caption = p
            .percent()
            .map(|v| format!("{v:.0}%"))
            .unwrap_or_else(|| "tokens".into());
        painter.text(
            center + egui::vec2(0., 9.),
            Align2::CENTER_CENTER,
            caption,
            FontId::proportional(10.),
            ui.visuals().weak_text_color(),
        );
        ui.add_space(4.);
        ui.vertical(|ui| {
            for (role, n) in &slices {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(8., 13.), Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 3., role_color(ui, role));
                    ui.small(role_name(l, role));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.weak(tokens(*n))
                    });
                });
            }
        });
    });
}
fn metric(ui: &mut Ui, name: &str, value: impl ToString) {
    ui.horizontal(|ui| {
        ui.weak(name);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(value.to_string())
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn role_chart_preserves_unknown_usage_and_reconciles_known_sdk_totals() {
        let mut p: Preview = serde_json::from_value(json!({
            "sessionFile":null,"messageCount":1,"estimatedChars":40,"segments":[],
            "roleBreakdown":[{"role":"user","chars":40}],"desktopRun":{"contextWindow":100}
        }))
        .unwrap();
        assert_eq!(slices(&p), vec![("user", 10), ("free", 90)]);
        assert_eq!(p.percent(), Some(10.));
        p.context_usage = Some(super::super::Usage {
            tokens: None,
            percent: None,
            context_window: 100,
        });
        assert_eq!(p.tokens(), None);
        assert_eq!(p.percent(), None);
        assert_eq!(slices(&p), vec![("user", 10)]);
        p.context_usage.as_mut().unwrap().tokens = Some(6);
        assert_eq!(slices(&p), vec![("user", 6), ("free", 94)]);
        p.context_usage.as_mut().unwrap().tokens = Some(18);
        assert_eq!(slices(&p), vec![("user", 10), ("other", 8), ("free", 82)]);
    }

    #[test]
    fn tool_counts_survive_retry_and_clear_at_the_next_run() {
        let mut m = RunMetrics::default();
        m.observe(&json!({"type":"agent_start"}));
        m.observe(&json!({"type":"tool_execution_start","toolName":"read"}));
        m.observe(&json!({"type":"tool_execution_update","toolName":"read","partialResult":{"content":[{"text":"Reading\nfile.txt"}]}}));
        assert_eq!(m.active.as_ref().unwrap().1, "file.txt");
        m.observe(&json!({"type":"tool_execution_end","isError":true}));
        m.observe(&json!({"type":"agent_end","willRetry":true}));
        assert!(m.started.is_some());
        m.observe(&json!({"type":"agent_settled"}));
        assert!(m.last_duration.is_some() && m.started.is_none());
        assert_eq!((m.tools, m.errors), (1, 1));
        m.observe(&json!({"type":"agent_start"}));
        assert_eq!((m.tools, m.errors), (0, 0));
    }
}

impl Inspector {
    pub(super) fn run(&self, ui: &mut Ui, l: Lang, chat: &Chat) -> Option<&'static str> {
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("run-inspector")
            .show(ui, |ui| {
                let m = &chat.run_metrics;
                let active = m.active.as_ref().map(|(name, _)| name);
                let status = if !chat.error.is_empty() {
                    l.t("Failed", "失败", "Ошибка")
                } else if active.is_some() {
                    l.t("Using a tool", "调用工具中", "Работает инструмент")
                } else if chat.busy {
                    l.t("Running", "运行中", "В работе")
                } else {
                    l.t("Idle", "空闲", "Готово")
                };
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(9., 14.), Sense::hover());
                    let color = if chat.busy {
                        ui.visuals().hyperlink_color
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    ui.painter().circle_filled(r.center(), 3.5, color);
                    ui.strong(status);
                    if let Some(d) = m.started.map(|t| t.elapsed()).or(m.last_duration) {
                        let secs = d.as_secs();
                        let time = if secs >= 60 {
                            format!("{}m {:02}s", secs / 60, secs % 60)
                        } else {
                            format!("{secs}s")
                        };
                        ui.weak(time);
                    }
                });
                let saved = self.preview.as_ref().map(|p| &p.desktop_run);
                let model = if let Some((provider, id)) = &chat.draft_choice.model {
                    Some((provider.as_str(), id.as_str()))
                } else if !chat.model.is_empty() {
                    Some((chat.provider.as_str(), chat.model.as_str()))
                } else {
                    saved
                        .filter(|s| !s.model.is_empty())
                        .map(|s| (s.provider.as_str(), s.model.as_str()))
                };
                if let Some((provider, id)) = model {
                    let text = if provider.is_empty() {
                        id.to_owned()
                    } else {
                        format!("{provider}/{id}")
                    };
                    ui.add(egui::Label::new(text).truncate());
                } else {
                    ui.weak(l.t("No model selected", "尚未选择模型", "Модель не выбрана"));
                }
                let thinking = if chat.thinking.is_empty() {
                    saved.map_or("", |s| s.thinking.as_str())
                } else {
                    &chat.thinking
                };
                if !thinking.is_empty() {
                    metric(
                        ui,
                        l.t("Thinking", "思考强度", "Режим размышления"),
                        thinking,
                    );
                }
                if let Some((name, line)) = &m.active {
                    ui.monospace(name);
                    if !line.is_empty() {
                        ui.add(egui::Label::new(line).truncate());
                    }
                }
                if m.errors > 0 {
                    metric(
                        ui,
                        l.t("Tool errors", "工具错误", "Ошибки инструментов"),
                        m.errors,
                    );
                }
                ui.separator();
                ui.strong(l.t("Context breakdown", "上下文占用", "Состав контекста"));
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().warn_fg_color, &self.error);
                }
                if let Some(p) = self
                    .preview
                    .as_ref()
                    .filter(|p| p.estimated_chars > 0 || p.tokens().unwrap_or(0) > 0)
                {
                    chart(ui, p, l);
                } else if self.pending.is_some() {
                    ui.weak(l.t("Loading…", "读取中…", "Загрузка…"));
                } else {
                    ui.weak(l.t("No context yet.", "暂无上下文。", "Пока нет контекста."));
                }
                if let Some(rate) = m.rate {
                    metric(
                        ui,
                        l.t("Generation speed", "生成速度", "Скорость вывода"),
                        format!("{:.0} tok/s", rate / 4.),
                    );
                } else if chat.busy {
                    ui.weak(l.t("Waiting for output…", "等待输出…", "Ожидание вывода…"));
                }
                if m.tools > 0 {
                    metric(
                        ui,
                        l.t("Tool calls", "工具调用", "Вызовы инструментов"),
                        m.tools,
                    );
                }
                if let Some(u) = m
                    .usage
                    .as_ref()
                    .or_else(|| saved.and_then(|s| s.usage.as_ref()))
                {
                    ui.separator();
                    ui.strong(l.t("Token usage", "Token 用量", "Расход токенов"));
                    let input = u["input"].as_u64().unwrap_or(0);
                    let read = u["cacheRead"].as_u64().unwrap_or(0);
                    let write = u["cacheWrite"].as_u64().unwrap_or(0);
                    metric(ui, l.t("Input", "输入", "Вход"), input);
                    metric(
                        ui,
                        l.t("Output", "输出", "Выход"),
                        u["output"].as_u64().unwrap_or(0),
                    );
                    let hits = if read + write > 0 {
                        format!(
                            " ({:.1}%)",
                            100. * read as f64 / (input + read + write) as f64
                        )
                    } else {
                        String::new()
                    };
                    metric(
                        ui,
                        l.t("Cache read", "缓存读取", "Чтение кеша"),
                        format!("{read}{hits}"),
                    );
                    metric(ui, l.t("Cache write", "缓存写入", "Запись кеша"), write);
                    if let Some(cost) = u["cost"]["total"].as_f64().or_else(|| u["cost"].as_f64()) {
                        metric(ui, l.t("Cost", "费用", "Стоимость"), format!("$ {cost:.4}"));
                    }
                }
                if !chat.queued.is_empty() {
                    ui.separator();
                    for (n, prompt) in chat.queued.iter().enumerate() {
                        ui.label(format!("{}. {prompt}", n + 1));
                    }
                    if ui
                        .button(l.t("Clear queue", "清空队列", "Очистить очередь"))
                        .clicked()
                    {
                        action = Some("clear_queue");
                    }
                }
            });
        action
    }
}
