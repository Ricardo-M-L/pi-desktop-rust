//! Desktop pool limits shared by General, Pi Settings and session admission.
use crate::{app::App, model_settings::target, storage};
use eframe::egui::{self, Ui};
use serde_json::{Map, Value};
use std::time::Duration;

const MAXIMUM: &str = "maxSessionWorkers";
const IDLE: &str = "sessionWorkerIdleTimeoutMinutes";
const MAX_SAFE: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    maximum: u64,
    idle_minutes: u64,
}

impl Limits {
    pub(crate) fn read(config: &Map<String, Value>) -> Self {
        Self {
            maximum: normalized(config.get(MAXIMUM), 1, 4),
            idle_minutes: normalized(config.get(IDLE), 0, 15),
        }
    }

    pub(crate) fn capacity(self) -> usize {
        usize::try_from(self.maximum).unwrap_or(usize::MAX)
    }

    pub(crate) fn idle_delay(self) -> Option<Duration> {
        // Match the largest whole-minute delay accepted by the original JS timer.
        (self.idle_minutes != 0)
            .then(|| Duration::from_secs(self.idle_minutes.min(i32::MAX as u64 / 60_000) * 60))
    }
}

fn number_string(text: &str) -> Option<f64> {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if text.is_empty() {
        return Some(0.);
    }
    for (prefix, base) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = text
            .get(2..)
            .filter(|_| text[..2].eq_ignore_ascii_case(prefix))
        {
            if digits.is_empty() {
                return None;
            }
            return digits.chars().try_fold(0., |n, c| {
                Some(n * f64::from(base) + f64::from(c.to_digit(base)?))
            });
        }
    }
    text.parse().ok()
}

// electron-store values historically pass through JS Number(), including numeric strings.
fn numeric(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => number_string(s),
        Value::Bool(b) => Some(if *b { 1. } else { 0. }),
        Value::Null => Some(0.),
        Value::Array(items) => match items.as_slice() {
            [] => Some(0.),
            [Value::Bool(_)] => None, // Number([true]) parses the string "true".
            [item] => numeric(item),
            _ => None,
        },
        Value::Object(_) => None,
    }
}

fn normalized(raw: Option<&Value>, min: u64, default: u64) -> u64 {
    match raw.and_then(numeric) {
        Some(n) if n.is_finite() && n.fract() == 0. && n >= min as f64 => (n as u64).min(MAX_SAFE),
        _ => default,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Draft {
    original: Limits,
    edited: Limits,
}

impl App {
    pub(crate) fn worker_settings(&mut self, ui: &mut Ui) {
        ui.push_id("session-worker-controls", |ui| self.worker_fields(ui));
    }

    fn worker_fields(&mut self, ui: &mut Ui) {
        let l = self.lang;
        let original = self
            .preferences
            .worker_draft
            .map(|d| d.original)
            .unwrap_or_else(|| Limits::read(&self.config));
        let mut edited = self
            .preferences
            .worker_draft
            .map(|d| d.edited)
            .unwrap_or(original);
        ui.strong(l.t(
            "Concurrent tasks & session workers",
            "并发任务与会话进程",
            "Worker-сессии (дополнительно)",
        ));
        ui.weak(l.t(
            "Control how many conversations can run concurrently and when idle workers are reclaimed.",
            "控制多会话同时运行的最大并发任务数与空闲 Worker 回收策略。",
            "Сколько диалогов может работать одновременно и когда выгружать простаивающие worker'ы.",
        ));
        ui.add_space(6.);
        let title = l.t(
            "Max concurrent tasks",
            "并发任务上限",
            "Максимум worker-сессий",
        );
        ui.label(title);
        ui.horizontal_wrapped(|ui| {
            for (n, mark) in [
                (4, "Workers preset 4"),
                (8, "Workers preset 8"),
                (12, "Workers preset 12"),
                (16, "Workers preset 16"),
            ] {
                let preset = ui.selectable_value(&mut edited.maximum, n, n.to_string());
                target(ui, &preset, mark);
            }
            let field = ui.add(egui::DragValue::new(&mut edited.maximum).range(1..=MAX_SAFE));
            target(ui, &field, "Workers maximum");
        });
        ui.weak(l.t(
            "Maximum sessions that may run at once (default 4). Running tasks keep their workers.",
            "允许同时运行的会话任务数上限（默认 4），运行中的任务不会被回收。",
            "Сколько сессий может работать одновременно. Работающие сессии сохраняют свои процессы.",
        ));
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            ui.label(l.t(
                "Idle reclaim (minutes)",
                "空闲进程回收（分钟）",
                "Простой до выгрузки (минуты)",
            ));
            let field = ui.add(egui::DragValue::new(&mut edited.idle_minutes).range(0..=MAX_SAFE));
            target(ui, &field, "Workers idle minutes");
        });
        ui.weak(l.t(
            "Idle time before a session process is stopped, 0 to keep.",
            "空闲多久后回收，0 为不回收。",
            "Простой, после которого процесс сессии останавливается. Введите 0, чтобы оставить процесс.",
        ));
        self.preferences.worker_draft = (edited != original).then_some(Draft { original, edited });
    }

    pub(super) fn worker_settings_footer(&mut self, ctx: &egui::Context) {
        let Some(draft) = self.preferences.worker_draft else {
            return;
        };
        let l = self.lang;
        egui::TopBottomPanel::bottom("worker-settings-actions")
            .frame(crate::ui::frame(ctx).inner_margin(8))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(l.t(
                        "Unsaved session worker settings",
                        "会话进程设置尚未保存",
                        "Настройки процессов не сохранены",
                    ));
                    let save = ui.button(l.t("Save changes", "保存更改", "Сохранить изменения"));
                    target(ui, &save, "Workers Save");
                    let discard = ui.button(l.t("Discard", "放弃更改", "Отменить изменения"));
                    target(ui, &discard, "Workers Discard");
                    let result = if save.clicked() {
                        storage::edit_object(&self.paths.config(), |object| {
                            if draft.edited.maximum != draft.original.maximum {
                                object.insert(MAXIMUM.into(), draft.edited.maximum.into());
                            }
                            if draft.edited.idle_minutes != draft.original.idle_minutes {
                                object.insert(IDLE.into(), draft.edited.idle_minutes.into());
                            }
                        })
                    } else if discard.clicked() {
                        storage::read_object(&self.paths.config())
                    } else {
                        return;
                    };
                    match result {
                        Ok(config) => {
                            self.config = config;
                            self.preferences.worker_draft = None;
                            ctx.request_repaint();
                        }
                        Err(e) => self.error = e.to_string(),
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests;
