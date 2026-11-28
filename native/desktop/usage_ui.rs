use crate::{
    app::{App, Lang},
    usage::{self, Calls, Query, Report},
};
use eframe::egui::{self, Ui};
use std::sync::mpsc::Receiver;
fn metric(ui: &mut Ui, name: &str, value: Option<f64>, unit: &str, decimals: usize) {
    if let Some(n) = value {
        ui.label(format!("{name}  {n:.decimals$} {unit}"));
    }
}
fn performance(ui: &mut Ui, c: &Calls, l: Lang) {
    metric(
        ui,
        l.t(
            "Median request duration",
            "请求耗时中位数",
            "Медиана длительности",
        ),
        c.p50_duration,
        "ms",
        0,
    );
    metric(
        ui,
        l.t(
            "Time to first token P50",
            "首 Token 延迟 P50",
            "Первый токен P50",
        ),
        c.p50_ttft,
        "ms",
        0,
    );
    metric(
        ui,
        l.t(
            "Time to first token P90",
            "首 Token 延迟 P90",
            "Первый токен P90",
        ),
        c.p90_ttft,
        "ms",
        0,
    );
    metric(
        ui,
        l.t("Output throughput", "输出吞吐率", "Скорость вывода"),
        c.total_tps(),
        "tok/s",
        1,
    );
    metric(
        ui,
        l.t("Generation throughput", "生成吞吐率", "Скорость генерации"),
        c.gen_tps(),
        "tok/s",
        1,
    );
    if let Some((hit, write)) = c.cache_rates() {
        metric(
            ui,
            l.t("Cache hit rate", "缓存命中率", "Попадания в кэш"),
            Some(hit * 100.),
            "%",
            1,
        );
        metric(
            ui,
            l.t("Cache write rate", "缓存写入率", "Запись в кэш"),
            Some(write * 100.),
            "%",
            1,
        );
    }
}
#[derive(Default)]
pub struct UsageView {
    pub query: Query,
    pending: Option<Receiver<anyhow::Result<Report>>>,
    data: Option<Report>,
    error: String,
    group: usize,
}
impl App {
    pub fn refresh_usage(&mut self, ctx: &egui::Context) {
        let view = &mut self.preferences.usage;
        let paths = self.paths.clone();
        let projects = self.recent.clone();
        let query = view.query.clone();
        let now = chrono::Local::now();
        let shift = now.offset().local_minus_utc() / 60;
        let wake = ctx.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        view.pending = Some(rx);
        view.error.clear();
        std::thread::spawn(move || {
            let result = usage::report(&paths, &projects, &query, now.timestamp_millis(), shift);
            if tx.send(result).is_ok() {
                wake.request_repaint();
            }
        });
    }
    pub fn usage_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let l = self.lang;
        let view = &mut self.preferences.usage;
        if let Some(result) = view.pending.as_ref().and_then(|r| r.try_recv().ok()) {
            view.pending = None;
            match result {
                Ok(report) => view.data = Some(report),
                Err(e) => view.error = format!("{e:#}"),
            }
        }
        let mut refresh = false;
        let mut open = None;
        ui.horizontal(|ui| {
            for (days, label) in [
                (7, l.t("7 days", "7 天", "7 дней")),
                (30, l.t("30 days", "30 天", "30 дней")),
                (0, l.t("All time", "全部", "За всё время")),
            ] {
                if ui
                    .selectable_value(&mut view.query.days, days, label)
                    .changed()
                {
                    view.query.page = 0;
                    refresh = true;
                }
            }
            if ui.button(l.t("Refresh", "刷新", "Обновить")).clicked() {
                refresh = true;
            }
        });
        if view.pending.is_some() {
            ui.spinner();
        }
        if !view.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &view.error);
        }
        if let Some(report) = &view.data {
            let total = &report.total;
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!(
                    "{} {}",
                    total.count,
                    l.t("calls", "次请求", "запросов")
                ));
                ui.label(format!("{} tokens", total.tokens()));
                ui.label(format!("USD {:.4}", total.cost));
                if total.errors != 0 {
                    ui.label(format!(
                        "{} {}",
                        total.errors,
                        l.t("errors", "次错误", "ошибок")
                    ));
                }
                if total.aborted != 0 {
                    ui.label(format!(
                        "{} {}",
                        total.aborted,
                        l.t("aborted", "次中止", "отменено")
                    ));
                }
            });
            ui.collapsing(
                l.t(
                    "Token and latency details",
                    "Token 与延迟明细",
                    "Токены и задержка",
                ),
                |ui| {
                    ui.label(format!(
                        "{} {}  ·  {} {}  ·  {} {}  ·  {} {}",
                        l.t("Input", "输入", "Вход"),
                        total.input,
                        l.t("Output", "输出", "Выход"),
                        total.output,
                        l.t("Cache read", "缓存读取", "Чтение кэша"),
                        total.read,
                        l.t("Cache write", "缓存写入", "Запись кэша"),
                        total.write
                    ));
                    if total.timed > 0 {
                        ui.label(format!(
                            "{} {:.0} ms",
                            l.t("Mean duration", "平均时长", "Средняя длительность"),
                            total.duration_ms / total.timed as f64
                        ));
                    }
                    if total.first_tokens > 0 {
                        ui.label(format!(
                            "{} {:.0} ms",
                            l.t(
                                "Mean time to first token",
                                "首 Token 平均延迟",
                                "Время до первого токена"
                            ),
                            total.ttft_ms / total.first_tokens as f64
                        ));
                    }
                    performance(ui, total, l);
                    if total.write_hour > 0 {
                        ui.label(format!(
                            "{}  {}",
                            l.t(
                                "One-hour cache writes",
                                "一小时缓存写入",
                                "Часовая запись в кэш"
                            ),
                            total.write_hour
                        ));
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (label, cost) in [
                            (l.t("Input", "输入", "Вход"), total.costs.input),
                            (l.t("Output", "输出", "Выход"), total.costs.output),
                            (
                                l.t("Cache read", "缓存读取", "Чтение кэша"),
                                total.costs.read,
                            ),
                            (
                                l.t("Cache write", "缓存写入", "Запись кэша"),
                                total.costs.write,
                            ),
                        ] {
                            if cost > 0. {
                                ui.label(format!("{label}  USD {cost:.4}"));
                            }
                        }
                    });
                    ui.weak(format!(
                        "{} {} · {} {}",
                        report.scanned,
                        l.t("files updated", "个文件更新", "файлов обновлено"),
                        report.appended,
                        l.t("appended", "个增量读取", "дополнено")
                    ));
                },
            );
            ui.horizontal_wrapped(|ui| {
                for (i, title) in [
                    l.t("Models", "模型", "Модели"),
                    l.t("Projects", "项目", "Проекты"),
                    l.t("Days", "日期", "Дни"),
                    l.t("Sessions", "会话", "Сеансы"),
                    l.t("Hours", "时段", "Часы"),
                    l.t("Request log", "请求日志", "Журнал"),
                ]
                .into_iter()
                .enumerate()
                {
                    ui.selectable_value(&mut view.group, i, title);
                }
            });
            if view.group < 4 {
                let mut groups: Vec<(&String, &Calls)> = match view.group {
                    0 => report.models.iter().collect(),
                    1 => report.projects.iter().collect(),
                    2 => report.days.iter().rev().collect(),
                    _ => report.sessions.iter().map(|(k, v)| (k, v)).collect(),
                };
                if view.group != 2 {
                    groups.sort_by(|a, b| {
                        b.1.cost
                            .total_cmp(&a.1.cost)
                            .then_with(|| b.1.tokens().cmp(&a.1.tokens()))
                    });
                }
                egui::ScrollArea::vertical()
                    .id_salt("usage-groups")
                    .max_height(330.)
                    .show(ui, |ui| {
                        egui::Grid::new("usage-table").striped(true).show(ui, |ui| {
                            ui.strong(l.t("Name", "名称", "Имя"));
                            ui.strong(l.t("Calls", "请求", "Запросы"));
                            ui.strong("Tokens");
                            ui.strong("USD");
                            ui.end_row();
                            for (k, v) in groups {
                                ui.label(k).on_hover_ui(|ui| performance(ui, v, l));
                                ui.monospace(v.count.to_string());
                                ui.monospace(v.tokens().to_string());
                                ui.monospace(format!("{:.4}", v.cost));
                                ui.end_row();
                            }
                        });
                    });
            } else if view.group == 4 {
                let peak = report
                    .heat
                    .iter()
                    .map(|c| c.count)
                    .max()
                    .unwrap_or(1)
                    .max(1);
                for (day, label) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                    .iter()
                    .enumerate()
                {
                    ui.horizontal(|ui| {
                        ui.label(*label);
                        ui.spacing_mut().item_spacing.x = 2.;
                        for h in 0..24 {
                            let c = &report.heat[day * 24 + h];
                            let (r, s) =
                                ui.allocate_exact_size(egui::vec2(10., 12.), egui::Sense::hover());
                            let color = ui.visuals().selection.bg_fill.gamma_multiply(
                                0.15 + 0.85 * (c.count as f32 / peak as f32).sqrt(),
                            );
                            ui.painter().rect_filled(r, 1, color);
                            s.on_hover_text(format!(
                                "{label} {h:02}:00 · {} calls · {} tokens · USD {:.4}",
                                c.count,
                                c.tokens(),
                                c.cost
                            ));
                        }
                    });
                }
            } else {
                ui.horizontal(|ui| {
                    let f = ui.add(
                        egui::TextEdit::singleline(&mut view.query.search).hint_text(l.t(
                            "Find model, project or status",
                            "筛选模型、项目或状态",
                            "Модель, проект или статус",
                        )),
                    );
                    if ui.button(l.t("Search", "搜索", "Поиск")).clicked()
                        || f.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        view.query.page = 0;
                        refresh = true;
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("usage-log")
                    .max_height(240.)
                    .show(ui, |ui| {
                        for line in &report.log {
                            let time =
                                chrono::DateTime::<chrono::Utc>::from_timestamp_millis(line.when)
                                    .map(|dt| {
                                        dt.with_timezone(&chrono::Local)
                                            .format("%m-%d %H:%M:%S")
                                            .to_string()
                                    })
                                    .unwrap_or_default();
                            let label = format!(
                                "{} · {} · {} · USD {:.4}",
                                time, line.record.model, line.record.stop, line.record.cost
                            );
                            if ui
                                .button(label)
                                .on_hover_text(format!(
                                    "{}\n{}\n{}",
                                    line.project.display(),
                                    line.title,
                                    line.entry
                                ))
                                .clicked()
                            {
                                open = Some((
                                    line.project.clone(),
                                    line.file.clone(),
                                    line.title.clone(),
                                    line.entry.clone(),
                                ));
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(view.query.page > 0, egui::Button::new("←"))
                        .clicked()
                    {
                        view.query.page -= 1;
                        refresh = true;
                    }
                    ui.label(format!(
                        "{} / {}",
                        view.query.page + 1,
                        report.matches.div_ceil(usage::PAGE).max(1)
                    ));
                    if ui
                        .add_enabled(
                            (view.query.page + 1) * usage::PAGE < report.matches,
                            egui::Button::new("→"),
                        )
                        .clicked()
                    {
                        view.query.page += 1;
                        refresh = true;
                    }
                });
            }
        }
        if refresh {
            self.refresh_usage(ctx);
        }
        if let Some((project, file, title, entry)) = open {
            match self
                .open_project(&project, true)
                .and_then(|()| self.open_session(file, Some(title)))
            {
                Ok(()) => {
                    self.jump = Some(entry);
                    self.settings = false;
                }
                Err(e) => self.error = e.to_string(),
            }
        }
    }
}
