use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Child {
    pub key: String,
    pub agent: String,
    pub task: String,
    pub file: Option<PathBuf>,
    pub running: bool,
}

#[derive(Default)]
pub(crate) struct Activity {
    runs: BTreeMap<String, Vec<Child>>,
    pub changed: bool,
}
fn nonempty(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}
fn rows(v: &Value) -> Option<&Vec<Value>> {
    v.as_array().filter(|a| !a.is_empty())
}

impl Activity {
    pub fn clear(&mut self) {
        if !self.runs.is_empty() {
            self.runs.clear();
            self.changed = true;
        }
    }
    pub fn children(&self) -> Vec<Child> {
        self.runs.values().flatten().cloned().collect()
    }
    pub fn observe(&mut self, v: &Value, tools: Option<&HashSet<String>>) {
        let kind = v["type"].as_str().unwrap_or("");
        if matches!(kind, "agent_end" | "agent_settled") {
            self.clear();
            return;
        }
        let Some(id) = v["toolCallId"].as_str() else {
            return;
        };
        if kind == "tool_execution_end" {
            self.changed |= self.runs.remove(id).is_some();
            return;
        }
        if !matches!(kind, "tool_execution_start" | "tool_execution_update")
            || !tools.is_some_and(|t| v["toolName"].as_str().is_some_and(|n| t.contains(n)))
        {
            return;
        }
        let args = &v["args"];
        let details = &v["partialResult"]["details"];
        if kind == "tool_execution_update" && details.is_null() && self.runs.contains_key(id) {
            return;
        }
        let arguments = rows(&args["tasks"])
            .or_else(|| rows(&args["chain"]))
            .map(Vec::as_slice)
            .unwrap_or_else(|| {
                if args["agent"].is_string() {
                    std::slice::from_ref(args)
                } else {
                    &[]
                }
            });
        let progress = rows(&details["progress"]);
        let source = rows(&details["results"])
            .or(progress)
            .map(Vec::as_slice)
            .unwrap_or_else(|| {
                if !arguments.is_empty() {
                    arguments
                } else if details["agent"].is_string() {
                    std::slice::from_ref(details)
                } else {
                    &[]
                }
            });
        let mut children = vec![];
        for (i, r) in source.iter().enumerate() {
            let status = nonempty(&r["progress"]["status"])
                .or_else(|| {
                    progress
                        .and_then(|p| p.get(i))
                        .and_then(|p| nonempty(&p["status"]))
                })
                .or_else(|| nonempty(&r["status"]))
                .or_else(|| nonempty(&r["state"]))
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(
                status.as_str(),
                "completed"
                    | "complete"
                    | "success"
                    | "succeeded"
                    | "failed"
                    | "error"
                    | "timedout"
                    | "timed_out"
                    | "detached"
                    | "background"
            ) {
                continue;
            }
            let agent = nonempty(&r["agent"])
                .or_else(|| nonempty(&r["name"]))
                .map(str::to_owned)
                .unwrap_or_else(|| format!("agent {}", i + 1));
            let task = nonempty(&r["task"])
                .or_else(|| arguments.get(i).and_then(|a| nonempty(&a["task"])))
                .unwrap_or("")
                .to_owned();
            children.push(Child {
                key: format!("{id}:{i}"),
                agent,
                task,
                file: nonempty(&r["sessionFile"]).map(PathBuf::from),
                running: matches!(status.as_str(), "running" | "working" | "in_progress"),
            });
        }
        if self.runs.get(id) != Some(&children) {
            self.runs.insert(id.to_owned(), children);
            self.changed = true;
        }
    }
}

// Some subagent adapters advertise a derived locator while writing the actual
// transcript beside its parent with the run id and one-based child number in its name.
pub(super) fn derived_suffix(parent: &std::path::Path, child: &std::path::Path) -> Option<String> {
    if child.file_name()? != "session.jsonl" {
        return None;
    }
    let slot = child.parent()?;
    let index = slot
        .file_name()?
        .to_str()?
        .strip_prefix("run-")?
        .parse::<usize>()
        .ok()?;
    let run = slot.parent()?;
    let id = run.file_name()?.to_str()?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return None;
    }
    let parent_directory = run.parent()?;
    if parent_directory.file_name() != parent.file_stem()
        || super::path_key(parent_directory.parent()?) != super::path_key(parent.parent()?)
    {
        return None;
    }
    Some(format!("-{id}-{}", index.checked_add(1)?))
}
