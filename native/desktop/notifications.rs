use crate::app::Lang;
use regex::Regex;
use serde_json::{Map, Value};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::LazyLock,
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;

pub const GRACE: Duration = Duration::from_secs(2);
const HISTORY: usize = 200;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    Done,
    Failed,
    Cancelled,
}
impl Outcome {
    pub fn label(self, l: Lang) -> &'static str {
        match self {
            Self::Done => l.t("Done", "已完成", "Готово"),
            Self::Failed => l.t("Failed", "失败", "Ошибка"),
            Self::Cancelled => l.t("Cancelled", "已取消", "Отменено"),
        }
    }
}
pub fn preview(input: &str, limit: usize) -> String {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:sk-[a-z0-9]{10,}|ghp_[a-z0-9]{20,}|github_pat_[a-z0-9_]{20,}|AKIA[0-9a-z]{16}|Bearer\s+[a-z0-9._+/=-]+)\b").unwrap()
    });
    static QUERY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)([?&](?:token|key|password|secret|access_token|api_key)=)[^&\s]+").unwrap()
    });
    static PATH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:[a-zA-Z]:\\|\\\\|/(?:home|Users|var|tmp|opt)/)[^\s]+").unwrap()
    });
    let clean: String = input
        .chars()
        .take(16384)
        .filter(|c| !c.is_control() || c.is_whitespace())
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = SECRET.replace_all(&clean, "[redacted]");
    let clean = QUERY.replace_all(&clean, "$1[redacted]");
    let clean = PATH.replace_all(&clean, "[path]");
    let mut pieces = clean.graphemes(true);
    let mut s: String = pieces.by_ref().take(limit).collect();
    if pieces.next().is_some() {
        s.push('…');
    }
    s
}

#[derive(Default)]
pub struct Tracker {
    since: Option<Instant>,
    title: String,
    body: String,
    outcome: Outcome,
    pub signals: Vec<Signal>,
}
pub enum Signal {
    Started,
    Settled {
        title: String,
        body: String,
        outcome: Outcome,
        elapsed: Duration,
    },
}
impl Tracker {
    pub(crate) fn last_turn_failed(&self) -> bool {
        self.outcome == Outcome::Failed
    }
    pub fn start(&mut self) {
        if self.since.is_some() {
            return;
        }
        self.since = Some(Instant::now());
        self.title.clear();
        self.body.clear();
        self.outcome = Outcome::Done;
        self.signals.push(Signal::Started);
    }
    pub fn message(&mut self, role: &str, stop: &Value, text: &str, error: &Value) {
        if self.since.is_none() {
            return;
        }
        if role == "user" && self.title.is_empty() {
            self.title = preview(text, 40);
        }
        if role == "assistant" {
            self.outcome = match stop.as_str() {
                Some("aborted") => Outcome::Cancelled,
                Some("error") => Outcome::Failed,
                _ => Outcome::Done,
            };
            let body = if self.outcome == Outcome::Failed {
                error.as_str().unwrap_or(text)
            } else {
                text
            };
            if !body.is_empty() {
                self.body = preview(body, 140);
            }
        }
    }
    pub fn finish(&mut self, force: Option<Outcome>) {
        if let Some(since) = self.since.take() {
            self.outcome = force.unwrap_or(self.outcome);
            self.signals.push(Signal::Settled {
                title: std::mem::take(&mut self.title),
                body: std::mem::take(&mut self.body),
                outcome: self.outcome,
                elapsed: since.elapsed(),
            });
        }
    }
    pub fn failed(&mut self, text: &str) {
        if self.since.is_none() {
            self.start();
        }
        self.body = preview(text, 140);
        self.finish(Some(Outcome::Failed));
    }
}

#[derive(Clone)]
pub struct Card {
    pub id: u64,
    pub chat: Option<usize>,
    pub root: PathBuf,
    pub file: Option<PathBuf>,
    pub title: String,
    pub body: String,
    pub outcome: Outcome,
    pub elapsed: Duration,
    pub created: i64,
    pub unread: bool,
}

pub struct Settings {
    pub sound: bool,
    pub popup: bool,
    pub idle: bool,
    pub failed: bool,
    pub background: bool,
    pub unfocused: bool,
    pub fixed: bool,
    pub system: bool,
    pub timeout: Duration,
    pub dnd: i64,
}
impl Settings {
    pub fn read(data: &Map<String, Value>) -> Self {
        let flag = |key, default| data.get(key).and_then(Value::as_bool).unwrap_or(default);
        Self {
            sound: flag("alertSoundEnabled", true),
            popup: flag("alertNotificationEnabled", true),
            idle: flag("alertOnRunIdle", true),
            failed: flag("alertOnRunFailed", true),
            background: flag("alertOnBackgroundRunIdle", false),
            unfocused: flag("completionNotificationOnlyWhenUnfocused", true),
            fixed: data
                .get("completionNotificationPreview")
                .and_then(Value::as_str)
                == Some("fixed"),
            system: data
                .get("completionNotificationDelivery")
                .and_then(Value::as_str)
                == Some("system"),
            timeout: Duration::from_secs(
                data.get("completionNotificationTimeoutSeconds")
                    .and_then(Value::as_u64)
                    .unwrap_or(15)
                    .clamp(5, 60),
            ),
            dnd: data
                .get("completionNotificationDndUntil")
                .and_then(Value::as_i64)
                .unwrap_or(0),
        }
    }
    fn tracks(&self, outcome: Outcome) -> bool {
        match outcome {
            Outcome::Done => self.idle,
            Outcome::Failed => self.failed,
            Outcome::Cancelled => false,
        }
    }
}

#[derive(Default)]
pub struct Inbox {
    pending: Vec<(Instant, Card)>,
    pub cards: VecDeque<Card>,
    next: u64,
    view: Option<(Option<usize>, bool)>,
}
impl Inbox {
    pub fn event(
        &mut self,
        id: usize,
        root: &std::path::Path,
        file: Option<&std::path::Path>,
        event: Signal,
        now: Instant,
        settings: &Settings,
    ) {
        let (title, body, outcome, elapsed) = match event {
            Signal::Started => {
                self.pending.retain(|(_, card)| card.chat != Some(id));
                return;
            }
            Signal::Settled {
                title,
                body,
                outcome,
                elapsed,
            } if settings.tracks(outcome) => (title, body, outcome, elapsed),
            _ => return,
        };
        self.next = self.next.wrapping_add(1);
        self.pending.push((
            now + GRACE,
            Card {
                id: self.next,
                chat: Some(id),
                root: root.to_owned(),
                file: file.map(ToOwned::to_owned),
                title,
                body,
                outcome,
                elapsed,
                created: 0,
                unread: false,
            },
        ));
    }
    pub fn next_deadline(&self) -> Option<Instant> {
        self.pending.iter().map(|(t, _)| *t).min()
    }
    pub fn unread(&self) -> usize {
        self.cards.iter().filter(|c| c.unread).count()
    }
    pub fn advance(
        &mut self,
        now: Instant,
        wall: i64,
        visible: Option<usize>,
        foreground: bool,
        settings: &Settings,
        lang: Lang,
    ) -> Vec<Card> {
        let changed = self.view != Some((visible, foreground));
        self.view = Some((visible, foreground));
        if changed && foreground {
            for c in &mut self.cards {
                if c.chat == visible {
                    c.unread = false;
                }
            }
        }
        let mut deliver = Vec::new();
        let mut i = 0;
        while i < self.pending.len() {
            let (at, c) = &self.pending[i];
            let in_session = c.chat == visible;
            let observed = changed && foreground && in_session;
            if *at > now && !observed {
                i += 1;
                continue;
            }
            let (_, mut c) = self.pending.remove(i);
            c.created = wall;
            c.unread = !(foreground && in_session);
            if c.title.is_empty() {
                c.title = lang
                    .t("Task finished", "任务已完成", "Задача завершена")
                    .into();
            }
            if c.body.is_empty() || settings.fixed {
                c.body = lang
                    .t(
                        "Task finished. You can return to the session.",
                        "任务完成，可以返回查看",
                        "Задача завершена, можно вернуться в сессию.",
                    )
                    .into();
            }
            if !observed
                && settings.tracks(c.outcome)
                && (settings.popup || settings.sound)
                && wall >= settings.dnd
                && (in_session || settings.background)
                && (!settings.unfocused || c.unread)
            {
                deliver.push(c.clone());
            }
            self.cards.push_front(c);
            self.cards.truncate(HISTORY);
        }
        deliver
    }
    pub fn test_card(&mut self, l: Lang) -> Card {
        self.next = self.next.wrapping_add(1);
        Card {
            id: self.next,
            chat: None,
            root: PathBuf::new(),
            file: None,
            title: l
                .t("Test notification", "测试提醒", "Тестовое уведомление")
                .into(),
            body: l
                .t(
                    "Task finished. You can return to the session.",
                    "任务完成，可以返回查看",
                    "Задача завершена, можно вернуться в сессию.",
                )
                .into(),
            outcome: Outcome::Done,
            elapsed: Duration::ZERO,
            created: chrono::Utc::now().timestamp_millis(),
            unread: false,
        }
    }
}
