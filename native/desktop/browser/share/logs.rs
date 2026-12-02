use crate::app::Lang;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Console,
    Network,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Level {
    Warning,
    Error,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    kind: Kind,
    level: Level,
    message: String,
    #[serde(default)]
    source: String,
}

#[derive(Default)]
struct History {
    revision: u64,
    entries: VecDeque<Entry>,
}

#[derive(Default)]
pub(crate) struct Document {
    history: Mutex<History>,
    changes: AtomicU64,
}

impl Document {
    pub(in crate::browser) fn begin(&self) {
        let mut state = self.history.lock().unwrap_or_else(|e| e.into_inner());
        state.revision = state.revision.wrapping_add(1);
        state.entries.clear();
    }

    pub(in crate::browser) fn revision(&self) -> u64 {
        self.history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision
    }

    pub(in crate::browser) fn visual_revision(&self) -> u64 {
        self.changes.load(Ordering::Relaxed)
    }
    pub(in crate::browser) fn record(&self, json: &str) {
        if json == "pi-preview-invalidated" {
            self.changes.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if json.len() > 16 * 1024 {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Entry>(json) else {
            return;
        };
        if entry.message.is_empty() {
            return;
        }
        let mut state = self.history.lock().unwrap_or_else(|e| e.into_inner());
        if state.entries.len() == 200 {
            state.entries.pop_front();
        }
        state.entries.push_back(entry);
    }

    pub(super) fn caption(&self, url: &str, lang: Lang) -> String {
        let state = self.history.lock().unwrap_or_else(|e| e.into_inner());
        let mut text = format!(
            "[{}] {url}",
            lang.t("Browser logs", "浏览器日志", "Логи браузера")
        );
        if state.entries.is_empty() {
            text.push_str(": ");
            text.push_str(lang.t(
                "no errors or warnings",
                "没有错误或警告",
                "нет ошибок и предупреждений",
            ));
            return text;
        }
        for item in state
            .entries
            .iter()
            .skip(state.entries.len().saturating_sub(30))
        {
            let kind = match (&item.kind, &item.level) {
                (Kind::Network, _) => "network",
                (_, Level::Warning) => "warning",
                (_, Level::Error) => "error",
            };
            let normalized = item
                .message
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let message = super::utf16_prefix(&normalized, 300);
            text.push_str(&format!("\n- {kind}: {message}"));
            if !item.source.is_empty() {
                text.push_str(" (");
                text.push_str(&item.source.replace(['\r', '\n'], " "));
                text.push(')');
            }
        }
        text
    }
}
