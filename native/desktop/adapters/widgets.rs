#[cfg(test)]
mod tests;
mod view;

use super::{Adapter, json_path, status::plain_text, strings};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Pending,
    Current,
    Completed,
    Cancelled,
}

impl Status {
    fn read(raw: &str) -> Option<Self> {
        Some(match raw.trim() {
            "pending" => Self::Pending,
            "in_progress" | "in-progress" | "active" => Self::Current,
            "completed" | "complete" | "done" => Self::Completed,
            "cancelled" | "canceled" | "skipped" => Self::Cancelled,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Priority {
    High,
    Medium,
    Low,
}

#[derive(Debug, PartialEq, Eq)]
struct Item {
    id: String,
    text: String,
    status: Status,
    priority: Option<Priority>,
}

#[derive(Default)]
struct Lines {
    skip: Vec<Regex>,
    strip: Option<Regex>,
    id: Option<Regex>,
    markers: Vec<(String, Status)>,
}
impl Lines {
    fn new(raw: &Value) -> Self {
        let regex = |s: &str| Regex::new(s).ok();
        let mut markers = raw["status"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, status)| Some((key.clone(), Status::read(status.as_str()?)?)))
            .collect::<Vec<_>>();
        markers.sort_by_key(|(s, _)| std::cmp::Reverse(s.chars().count()));
        Self {
            skip: strings(&raw["skip"]).filter_map(regex).collect(),
            strip: raw["strip"].as_str().and_then(regex),
            id: raw["id"].as_str().and_then(regex),
            markers,
        }
    }
    fn item(&self, key: &str, index: usize, raw: &str) -> Option<Item> {
        let plain = plain_text(raw);
        let trimmed = plain.trim();
        let stripped = self
            .strip
            .as_ref()
            .map(|pattern| pattern.replace(trimmed, ""));
        let mut text = stripped.as_deref().unwrap_or(trimmed).trim();
        if text.is_empty() || self.skip.iter().any(|pattern| pattern.is_match(text)) {
            return None;
        }
        let mut status = Status::Pending;
        if let Some((marker, value)) = self
            .markers
            .iter()
            .find(|(marker, _)| text.starts_with(marker))
        {
            text = text[marker.len()..].trim();
            status = *value;
        }
        let mut id = None;
        if let Some(captures) = self.id.as_ref().and_then(|p| p.captures(text))
            && let (Some(full), Some(group)) = (captures.get(0), captures.get(1))
            && full.start() == 0
            && !group.is_empty()
        {
            id = Some(group.as_str().to_owned());
            text = text[full.end()..].trim();
        }
        (!text.is_empty()).then(|| Item {
            id: id.unwrap_or_else(|| format!("{key}-{index}")),
            text: text.into(),
            status,
            priority: None,
        })
    }
}

struct Definition {
    declaration: Arc<Value>,
    title: String,
    first_key: String,
    fields: HashMap<String, String>,
    lines: Lines,
}

impl Definition {
    fn same_projection(&self, other: &Self) -> bool {
        let a = &self.declaration["widget"];
        let b = &other.declaration["widget"];
        self.first_key == other.first_key
            && a["fields"] == b["fields"]
            && a["textLines"] == b["textLines"]
    }

    fn field<'a>(&'a self, key: &'a str) -> &'a str {
        self.fields
            .get(key)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(key)
    }
    fn items(&self, payload: &Value) -> Option<Arc<[Item]>> {
        let path = self
            .fields
            .get("items")
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("todos");
        let items = payload
            .as_array()
            .or_else(|| json_path(path, payload)?.as_array())
            .or_else(|| payload["items"].as_array())?;
        let normalized: Vec<_> = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let raw = item.as_object()?;
                let text = raw
                    .get(self.field("text"))
                    .filter(|v| !v.is_null())
                    .or_else(|| raw.get("content"))
                    .or_else(|| raw.get("title"))?;
                let text = scalar(text)?;
                if text.trim().is_empty() {
                    return None;
                }
                let status = raw
                    .get(self.field("status"))
                    .and_then(Value::as_str)
                    .and_then(Status::read)
                    .or_else(|| {
                        raw.get(self.field("done"))?.as_bool().map(|done| {
                            if done {
                                Status::Completed
                            } else {
                                Status::Pending
                            }
                        })
                    })?;
                let priority = match raw
                    .get(self.field("priority"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                {
                    Some("high") => Some(Priority::High),
                    Some("medium") => Some(Priority::Medium),
                    Some("low") => Some(Priority::Low),
                    _ => None,
                };
                Some(Item {
                    id: raw
                        .get(self.field("id"))
                        .and_then(scalar)
                        .unwrap_or_else(|| format!("todo-{}", index + 1)),
                    text: text.trim().into(),
                    status,
                    priority,
                })
            })
            .collect();
        (items.is_empty() || !normalized.is_empty()).then(|| normalized.into())
    }
}
fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct Catalog {
    definitions: Vec<Definition>,
    keys: HashMap<String, usize>,
    tools: HashMap<String, usize>,
}

impl Catalog {
    pub(super) fn load(adapters: &[Adapter]) -> Self {
        let mut out = Self::default();
        for adapter in adapters {
            let w = &adapter.data["widget"];
            if w["protocol"] != "todo-list-v1" || w["placement"] != "aboveComposer" {
                continue;
            }
            let i = out.definitions.len();
            let key = strings(&w["keys"])
                .next()
                .unwrap_or(adapter.id())
                .to_owned();
            let title = w["title"]
                .as_str()
                .or(adapter.data["displayName"].as_str())
                .unwrap_or("Todo")
                .to_owned();
            out.definitions.push(Definition {
                declaration: adapter.data.clone(),
                title,
                first_key: key,
                fields: serde_json::from_value(w["fields"].clone()).unwrap_or_default(),
                lines: Lines::new(&w["textLines"]),
            });
            for key in strings(&w["keys"]) {
                out.keys.entry(key.into()).or_insert(i);
            }
            let tools = w
                .get("tools")
                .filter(|v| v.is_array())
                .unwrap_or(&adapter.data["match"]["tools"]);
            for tool in strings(tools) {
                out.tools.entry(tool.into()).or_insert(i);
            }
        }
        out
    }
    pub(crate) fn same_history_rules(&self, other: &Self) -> bool {
        self.keys == other.keys
            && self.tools == other.tools
            && self.definitions.len() == other.definitions.len()
            && self
                .definitions
                .iter()
                .zip(&other.definitions)
                .all(|(a, b)| a.same_projection(b))
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &String> {
        self.keys.keys()
    }
    pub(crate) fn history(&self, entry: &Value) -> Option<Record> {
        let kind = entry["type"].as_str()?;
        let (definition, raw) = if let Some(key) = entry["customType"].as_str()
            && let Some(i) = self.keys.get(key)
            && self.definitions[*i].first_key == key
        {
            (&self.definitions[*i], &entry["data"])
        } else {
            let message = &entry["message"];
            let tool = if kind == "message" && message["role"] == "toolResult" {
                message["toolName"].as_str()
            } else {
                entry["toolName"].as_str()
            }?;
            let def = &self.definitions[*self.tools.get(tool)?];
            let raw = if message["role"] == "toolResult" {
                message
                    .get("details")
                    .filter(|v| !v.is_null())
                    .unwrap_or(&message["content"])
            } else {
                entry
                    .get("details")
                    .or_else(|| entry.get("args"))
                    .unwrap_or(entry)
            };
            (def, raw)
        };
        Some(Record {
            key: definition.first_key.clone(),
            items: definition.items(raw),
        })
    }
}

pub(crate) struct Record {
    key: String,
    items: Option<Arc<[Item]>>,
}

struct Slot {
    rows: crate::virtual_rows::VirtualRows,
    key: String,
    title: String,
    items: Arc<[Item]>,
    structured: bool,
    live: bool,
    completed: usize,
    current: Option<usize>,
    next: Option<usize>,
}
impl Slot {
    fn replace(&mut self, items: Arc<[Item]>, structured: bool, live: bool) {
        self.completed = items
            .iter()
            .filter(|i| i.status == Status::Completed)
            .count();
        self.current = items.iter().position(|i| i.status == Status::Current);
        self.next = items.iter().position(|i| i.status == Status::Pending);
        self.rows = Default::default();
        self.items = items;
        self.structured = structured && !self.items.is_empty();
        self.live = live;
    }
}

#[derive(Default)]
pub(crate) struct Widgets {
    initialized: bool,
    pub(crate) catalog: Arc<Catalog>,
    slots: Vec<Slot>,
    expanded: HashSet<String>,
}
impl Widgets {
    pub(crate) fn initialized(&self) -> bool {
        self.initialized
    }

    /// Keep live results and expansion state for compatible projections when settings are revisited.
    /// A changed history mapping requires rereading the source entries on the selected branch.
    pub(crate) fn set_catalog(&mut self, next: &Arc<Catalog>) -> bool {
        self.initialized = true;
        if Arc::ptr_eq(&self.catalog, next) {
            return false;
        }
        let old = std::mem::replace(&mut self.catalog, next.clone());
        let needs_history = !old.same_history_rules(next);
        self.slots.retain_mut(|slot| {
            let Some(i) = next.keys.get(&slot.key) else {
                return false;
            };
            let def = &next.definitions[*i];
            if needs_history
                && !old
                    .keys
                    .get(&slot.key)
                    .is_some_and(|i| old.definitions[*i].same_projection(def))
            {
                return false;
            }
            if slot.title != def.title {
                slot.title.clone_from(&def.title);
            }
            true
        });
        self.expanded.retain(|key| next.keys.contains_key(key));
        needs_history
    }

    pub(crate) fn reset(&mut self) {
        self.slots.clear();
        self.expanded.clear();
    }

    fn publish(
        &mut self,
        key: &str,
        title: &str,
        items: Arc<[Item]>,
        structured: bool,
        live: bool,
    ) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.key == key) {
            if slot.title != title {
                slot.title = title.to_owned();
            }
            slot.replace(items, structured, live);
        } else {
            let mut slot = Slot {
                rows: Default::default(),
                key: key.into(),
                title: title.into(),
                items: Arc::default(),
                structured: false,
                live: false,
                completed: 0,
                current: None,
                next: None,
            };
            slot.replace(items, structured, live);
            self.slots.push(slot);
        }
    }
    pub(crate) fn observe(&mut self, event: &Value) {
        let catalog = &self.catalog;
        match event["type"].as_str() {
            Some("extension_ui_request")
                if event["method"] == "setWidget" || event["method"] == "desktopWidget" =>
            {
                let Some(key) = event["widgetKey"].as_str().map(str::trim) else {
                    return;
                };
                let Some(i) = catalog.keys.get(key) else {
                    return;
                };
                let def = &catalog.definitions[*i];
                let (items, structured) = if event["method"] == "desktopWidget" {
                    let Some(items) = def.items(&event["widgetDetails"]) else {
                        return;
                    };
                    (items, true)
                } else if let Some(lines) = event["widgetLines"].as_array() {
                    if self.slots.iter().any(|s| s.key == key && s.structured) {
                        return;
                    }
                    (
                        lines
                            .iter()
                            .enumerate()
                            .filter_map(|(index, line)| def.lines.item(key, index, line.as_str()?))
                            .collect(),
                        false,
                    )
                } else {
                    (Arc::default(), false)
                };
                let title = def.title.clone();
                self.publish(key, &title, items, structured, true);
            }
            Some(
                kind @ ("tool_execution_start"
                | "tool_execution_update"
                | "tool_execution_end"
                | "message_end"),
            ) => {
                let (tool, payload) = match kind {
                    "tool_execution_start" => (&event["toolName"], &event["args"]),
                    "tool_execution_update" => {
                        (&event["toolName"], &event["partialResult"]["details"])
                    }
                    "tool_execution_end" => (
                        &event["toolName"],
                        event["result"].get("details").unwrap_or(&event["result"]),
                    ),
                    _ if event["message"]["role"] == "toolResult" => {
                        (&event["message"]["toolName"], &event["message"]["details"])
                    }
                    _ => return,
                };
                let Some(i) = tool.as_str().and_then(|t| catalog.tools.get(t)) else {
                    return;
                };
                let def = &catalog.definitions[*i];
                if let Some(items) = def.items(payload) {
                    let key = def.first_key.clone();
                    let title = def.title.clone();
                    self.publish(&key, &title, items, true, true);
                }
            }
            _ => {}
        }
    }
    pub(crate) fn restore(&mut self, history: &crate::sessions::Transcript, preserve_live: bool) {
        // Keep live factory/command updates across a disk refresh. Navigation rebuilds the selected branch.
        self.slots.retain(|s| preserve_live && s.live);
        let mut restored = HashSet::new();
        let mut latest = Vec::new();
        for (idx, record) in history.widget_records.iter().rev() {
            if history.rows[*idx].on_path && restored.insert(record.key.as_str()) {
                latest.push(record);
            }
        }
        for def in &self.catalog.clone().definitions {
            if self.slots.iter().any(|s| s.key == def.first_key) {
                continue;
            }
            if let Some(items) = latest
                .iter()
                .find(|r| r.key == def.first_key)
                .and_then(|r| r.items.as_ref())
            {
                self.publish(&def.first_key, &def.title, items.clone(), true, false);
            }
        }
    }
    pub(crate) fn claims(&self, key: &str) -> bool {
        self.catalog.keys.contains_key(key)
    }
}
