//! The phone receives only file summaries until it requests a particular patch.
mod workspace;
use super::{Answer, BAD, Failure, nodes};
use serde::Serialize;
use serde_json::{Value, json};

pub(super) struct Request<'a> {
    pub git: bool,
    pub turn: Option<&'a str>,
    pub path: Option<&'a str>,
}
impl<'a> Request<'a> {
    pub fn parse(params: &'a Value) -> Result<Self, Failure> {
        let optional = |key| params.get(key).map(|v| v.as_str().ok_or(BAD)).transpose();
        let path = optional("path")?;
        if path.is_some_and(|p| p.encode_utf16().count() > 4096) {
            return Err(BAD);
        }
        let git = match params["scope"].as_str() {
            Some("git") => true,
            Some("turn") => false,
            _ => return Err(BAD),
        };
        Ok(Self {
            git,
            path,
            turn: optional("turnId")?.filter(|s| !s.is_empty()),
        })
    }
}
#[derive(Serialize)]
struct Summary {
    path: String,
    add: u64,
    del: u64,
    status: &'static str,
}
#[derive(Default)]
struct Lines {
    rows: Vec<Value>,
    truncated: bool,
}
impl Lines {
    fn push(&mut self, k: &str, old: Option<u64>, new: Option<u64>, s: &str) {
        let (s, clipped) = nodes::clip(s, 2000, false);
        self.insert(k, old, new, s, clipped);
    }
    fn insert(&mut self, k: &str, old: Option<u64>, new: Option<u64>, s: &str, clipped: bool) {
        if self.rows.len() >= 4000 {
            self.truncated = true;
            return;
        }
        let mut line = json!({"k":k,"s":s});
        if clipped {
            line["s"] = format!("{s}…").into()
        }
        if let Some(v) = old.filter(|&n| n > 0) {
            line["o"] = v.into()
        }
        if let Some(v) = new.filter(|&n| n > 0) {
            line["n"] = v.into()
        }
        self.rows.push(line);
    }
}
const MISSING_FILE: Failure = Failure("not_found", "File has no changes");
pub(super) const MISSING_TURN: Failure = Failure("not_found", "Turn not found");

fn response(files: Vec<Summary>, selected: Option<&str>, lines: Lines, branch: &str) -> Answer {
    if selected.is_some_and(|p| !files.iter().any(|f| f.path == p)) {
        return Err(MISSING_FILE);
    }
    let mut result = json!({"isRepo":true,"files":files});
    if !branch.is_empty() {
        result["branch"] = branch.into()
    }
    if let Some(path) = selected {
        result["file"] = json!({"path":path,"lines":lines.rows,"truncated":lines.truncated})
    }
    Ok(result)
}
#[cfg(windows)]
pub(super) use workspace::handle_path;
pub(super) use workspace::working_tree;

pub(super) fn turn(turn: &Value, path: Option<&str>) -> Answer {
    let mut files: Vec<Summary> = Vec::new();
    let mut lines = Lines::default();
    for step in turn["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["kind"] == "tool" && s["status"] != "error")
    {
        let node = &step["node"];
        let write = match node["template"].as_str() {
            Some("write") => true,
            Some("edit") => false,
            _ => continue,
        };
        let fields = &node["fields"];
        let Some(name) = fields["path"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let index = files
            .iter()
            .position(|f| f.path == name)
            .unwrap_or_else(|| {
                files.push(Summary {
                    path: name.into(),
                    add: 0,
                    del: 0,
                    status: if write { "added" } else { "modified" },
                });
                files.len() - 1
            });
        let preview = node["preview"].as_str().unwrap_or_default();
        let selected = path == Some(name);
        let mut gap = selected && !lines.rows.is_empty();
        let (mut additions, mut deletions) = (0, 0);
        for (i, line) in preview.split('\n').enumerate() {
            let (kind, num, s) = if write {
                ("add", Some(i as u64 + 1), line)
            } else {
                let Some((sign, rest)) = line.split_at_checked(1) else {
                    continue;
                };
                let k = match sign {
                    "+" => "add",
                    "-" => "del",
                    " " => "ctx",
                    _ => continue,
                };
                let numbered = rest
                    .trim_start()
                    .split_once(' ')
                    .and_then(|(n, s)| Some((n.parse::<u64>().ok()?, s)));
                match numbered {
                    Some((n, s)) => (k, Some(n), s),
                    None if k == "ctx" && rest.trim_start() == "..." => ("gap", None, ""),
                    None if k != "ctx" => (k, None, rest),
                    _ => continue,
                }
            };
            additions += u64::from(kind == "add");
            deletions += u64::from(kind == "del");
            if selected {
                if std::mem::take(&mut gap) {
                    lines.push("gap", None, None, "")
                }
                if write {
                    lines.insert(kind, None, num, s, false);
                    continue;
                }
                lines.push(
                    kind,
                    if kind == "add" { None } else { num },
                    if kind == "add" { num } else { None },
                    s,
                );
            }
        }
        files[index].add += fields["add"].as_u64().unwrap_or(additions);
        files[index].del += fields["del"].as_u64().unwrap_or(deletions);
        if selected && node["detail"] == true {
            lines.push("gap", None, None, "…")
        }
    }
    response(files, path, lines, "")
}
