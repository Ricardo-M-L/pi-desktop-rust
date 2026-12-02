mod log;
mod panel;
#[cfg(test)]
mod tests;

use crate::{adapters::Adapter, rpc::Worker, sessions::Transcript};
use chrono::{DateTime, Utc};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) use log::Follower;
pub(crate) use panel::Panel;

pub(crate) struct Owner(u64);
impl Default for Owner {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Clone)]
pub(crate) struct Spec {
    id: String,
    tools: Vec<String>,
    commands: Vec<String>,
    exits: Vec<String>,
    keys: Vec<String>,
    inspect: Option<String>,
    kill: Option<String>,
    fields: HashMap<String, String>,
    log: Option<(String, Regex)>,
}

impl Spec {
    pub(crate) fn from_adapter(adapter: &Adapter) -> Option<Self> {
        let source = &adapter.data["statusBar"];
        if source["protocol"] != "background-jobs-v1" {
            return None;
        }
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        let rule = &source["logFile"];
        let log = rule["dirName"]
            .as_str()
            .filter(|d| !d.is_empty() && !d.contains(['/', '\\']))
            .zip(
                rule["filePattern"]
                    .as_str()
                    .and_then(|p| RegexBuilder::new(p).case_insensitive(true).build().ok()),
            )
            .map(|(dir, regex)| (dir.to_owned(), regex));
        Some(Self {
            id: adapter.id().into(),
            tools: strings(&source["tools"]),
            commands: strings(&adapter.data["match"]["commands"]),
            exits: strings(&source["exitMessageTypes"]),
            keys: strings(&source["statusKeys"]),
            inspect: source["actions"]["inspectTool"].as_str().map(str::to_owned),
            kill: source["actions"]["killTool"].as_str().map(str::to_owned),
            fields: serde_json::from_value(source["fields"].clone()).unwrap_or_default(),
            log,
        })
    }

    fn log_path(&self, raw: &str) -> Option<PathBuf> {
        let (dir, pattern) = self.log.as_ref()?;
        if raw.is_empty() || raw.contains("..") || raw.contains('\0') {
            return None;
        }
        let mut components = raw.rsplit(['/', '\\']).filter(|p| !p.is_empty());
        let file = components.next()?;
        (components.next() == Some(dir) && pattern.is_match(file)).then(|| PathBuf::from(raw))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Running,
    Exited,
    Killed,
    Failed,
    TimedOut,
}

#[derive(Clone, Debug)]
pub(crate) struct Task {
    adapter: String,
    pub(super) id: String,
    command: String,
    cwd: String,
    status: Status,
    exit: Option<i64>,
    created: i64,
    updated: i64,
    path: Option<PathBuf>,
    lines: u64,
    tail: String,
    timeout: Option<u64>,
    error: String,
}

fn timestamp(raw: &Value) -> Option<i64> {
    raw.as_i64().filter(|n| *n > 0).or_else(|| {
        DateTime::parse_from_rfc3339(raw.as_str()?)
            .ok()
            .map(|t| t.timestamp_millis())
    })
}

fn bounded_tail(raw: &str) -> &str {
    if raw.len() <= 8000 {
        return raw;
    }
    let start = raw.char_indices().rev().nth(7999).map_or(0, |(i, _)| i);
    &raw[start..]
}

impl Task {
    fn parse(raw: &Value, spec: &Spec, fallback: i64) -> Option<Self> {
        let field = |name: &str| {
            spec.fields
                .get(name)
                .and_then(|p| raw.get(p))
                .unwrap_or(&raw[name])
        };
        let string = |name: &str| field(name).as_str().unwrap_or("").trim();
        let id = string("id");
        let command = string("command");
        if id.is_empty() || command.is_empty() {
            return None;
        }
        let status = match string("status") {
            "running" => Status::Running,
            "exited" => Status::Exited,
            "killed" => Status::Killed,
            "failed" => Status::Failed,
            "timed_out" => Status::TimedOut,
            _ => return None,
        };
        let created = timestamp(field("createdAt")).unwrap_or(fallback);
        Some(Self {
            adapter: spec.id.clone(),
            id: id.into(),
            command: command.into(),
            cwd: string("cwd").into(),
            status,
            exit: field("exitCode").as_i64(),
            created,
            updated: timestamp(field("updatedAt")).unwrap_or(created.max(fallback)),
            path: spec.log_path(string("outputPath")),
            lines: field("lineCount").as_u64().unwrap_or_default(),
            tail: bounded_tail(field("tail").as_str().unwrap_or("")).into(),
            timeout: field("timeoutSeconds").as_u64(),
            error: string("error").into(),
        })
    }

    pub(crate) fn running(&self) -> bool {
        self.status == Status::Running
    }

    fn merge(&mut self, mut next: Self) {
        if !self.running() && next.running() && next.updated <= self.updated {
            return;
        }
        next.created = self.created.min(next.created);
        if next.path.is_none() {
            next.path = self.path.take();
        }
        if next.cwd.is_empty() {
            next.cwd = std::mem::take(&mut self.cwd);
        }
        if next.tail.is_empty() {
            next.tail = std::mem::take(&mut self.tail);
        }
        if next.running() {
            next.lines = next.lines.max(self.lines);
        }
        *self = next;
    }
}

fn ingest(items: &mut HashMap<String, Task>, raw: &Value, spec: &Spec, time: i64) {
    let mut raw = raw;
    while let Some(nested) = raw
        .get("details")
        .filter(|_| raw.get("id").is_none() && raw.get("tasks").is_none())
    {
        raw = nested;
    }
    let multiple = raw.as_array().or_else(|| raw["tasks"].as_array());
    let values = multiple.map_or_else(|| std::slice::from_ref(raw), Vec::as_slice);
    for value in values {
        if let Some(task) = Task::parse(value, spec, time) {
            if let Some(previous) = items.get_mut(&task.id) {
                previous.merge(task);
            } else {
                items.insert(task.id.clone(), task);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    Inspect,
    Stop,
}

#[derive(Default)]
pub(crate) struct Jobs {
    owner: Owner,
    pub(crate) specs: Arc<[Spec]>,
    pub(crate) items: HashMap<String, Task>,
    pending: HashMap<String, (String, Operation)>,
    refresh: Option<Instant>,
    pub(crate) error: Option<String>,
}

impl Jobs {
    pub(crate) fn running(&self) -> bool {
        self.items.values().any(Task::running)
    }

    pub(crate) fn status_key(&self, key: &str) -> bool {
        self.specs.iter().any(|s| s.keys.iter().any(|k| k == key))
    }

    pub(crate) fn restore(&mut self, history: &Transcript, live: bool, preserve_live: bool) {
        let mut restored = HashMap::new();
        for row in history.active.iter().map(|i| &history.rows[*i]) {
            let spec = if row.role == "toolResult" {
                self.specs.iter().find(|s| s.tools.contains(&row.tool_name))
            } else if let Some(kind) = row.custom_type.as_deref() {
                self.specs
                    .iter()
                    .find(|s| s.exits.iter().any(|t| t == kind))
            } else {
                None
            };
            if let Some(spec) = spec {
                let time = DateTime::parse_from_rfc3339(&row.time)
                    .ok()
                    .map_or(0, |t| t.timestamp_millis());
                ingest(&mut restored, &row.details, spec, time);
            }
        }
        for (id, task) in self.items.drain() {
            if !self.specs.iter().any(|s| s.id == task.adapter) {
                continue;
            }
            if let Some(previous) = restored.get_mut(&id) {
                if task.updated >= previous.updated || (previous.running() && !task.running()) {
                    previous.merge(task);
                }
            } else if live && preserve_live {
                restored.insert(id, task);
            }
        }
        self.items = restored;
        if !live {
            for task in self.items.values_mut().filter(|t| t.running()) {
                task.status = Status::Exited;
            }
            self.refresh = None;
            self.pending.clear();
        } else if self.running() {
            self.schedule();
        }
    }

    fn schedule(&mut self) {
        self.refresh
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(160));
    }

    pub(crate) fn settle(&mut self) {
        for task in self.items.values_mut().filter(|t| t.running()) {
            task.status = Status::Exited;
            task.updated = task.updated.max(Utc::now().timestamp_millis());
        }
        self.refresh = None;
        self.pending.clear();
    }

    pub(crate) fn observe(&mut self, event: &Value) {
        let kind = event["type"].as_str();
        let time = Utc::now().timestamp_millis();
        if kind == Some("response") && event["command"] == "desktop_background_task" {
            let Some((id, op)) = event["id"].as_str().and_then(|id| self.pending.remove(id)) else {
                return;
            };
            let Some(task) = self.items.get_mut(&id) else {
                return;
            };
            if event["success"] != true {
                let error = event["error"]
                    .as_str()
                    .unwrap_or("Background task unavailable");
                if op == Operation::Inspect
                    && (error.contains("No background task found")
                        || error.contains("not registered"))
                {
                    task.status = Status::Exited;
                } else {
                    self.error = Some(error.to_owned());
                }
                return;
            }
            let raw = &event["data"]["details"];
            if raw.is_null() {
                if op == Operation::Stop {
                    task.status = Status::Killed;
                }
            } else if let Some(spec) = self.specs.iter().find(|s| s.id == task.adapter) {
                ingest(&mut self.items, raw, spec, time);
            }
            if op == Operation::Stop && self.items.get(&id).is_some_and(Task::running) {
                self.schedule();
            }
            return;
        }
        if kind == Some("extension_ui_request")
            && event["method"] == "setStatus"
            && event["statusKey"]
                .as_str()
                .is_some_and(|k| self.status_key(k))
        {
            self.schedule();
            return;
        }
        let msg = &event["message"];
        let (name, raw, custom) = match kind {
            Some("tool_execution_end") => (&event["toolName"], &event["result"]["details"], false),
            Some("message_end") if msg["role"] == "toolResult" => {
                (&msg["toolName"], &msg["details"], false)
            }
            Some("message_end" | "message_start") if msg["role"] == "custom" => {
                (&msg["customType"], &msg["details"], true)
            }
            Some("custom_message") => (&event["customType"], &event["details"], true),
            _ => return,
        };
        if let Some(spec) = name.as_str().and_then(|n| {
            self.specs.iter().find(|s| {
                (if custom { &s.exits } else { &s.tools })
                    .iter()
                    .any(|tool| tool == n)
            })
        }) {
            ingest(&mut self.items, raw, spec, time);
        }
    }

    pub(crate) fn request(&mut self, worker: Option<&mut Worker>, id: &str, op: Operation) {
        let Some(worker) = worker else { return };
        let Some(task) = self.items.get(id) else {
            return;
        };
        if op == Operation::Stop && !task.running() {
            return;
        }
        if self
            .pending
            .values()
            .any(|(other, action)| other == id && (*action == op || *action == Operation::Stop))
        {
            return;
        }
        let Some(spec) = self.specs.iter().find(|s| s.id == task.adapter) else {
            return;
        };
        let Some(tool) = (match op {
            Operation::Inspect => &spec.inspect,
            Operation::Stop => &spec.kill,
        }) else {
            return;
        };
        match worker.send(json!({"type": "desktop_background_task", "tool": tool, "taskId": id})) {
            Ok(call) => {
                self.pending.insert(call, (id.into(), op));
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    pub(crate) fn tick(&mut self, mut worker: Option<&mut Worker>, ctx: &eframe::egui::Context) {
        let Some(due) = self.refresh else { return };
        let delay = due.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        self.refresh = None;
        for id in self
            .items
            .values()
            .filter(|t| t.running())
            .map(|t| t.id.clone())
            .collect::<Vec<_>>()
        {
            self.request(worker.as_deref_mut(), &id, Operation::Inspect);
        }
    }
}
