use super::{ABSENT, Failure};
use crate::sessions::{Part, Row, Transcript};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn page(
    t: &Transcript,
    before: Option<&str>,
    limit: usize,
) -> Result<(Vec<Value>, bool), Failure> {
    let mut starts = t.turns.clone();
    let first = starts.first().copied().unwrap_or(t.active.len());
    if let Some(pos) = t.active[..first]
        .iter()
        .position(|i| matches!(t.rows[*i].role.as_str(), "assistant" | "toolResult"))
    {
        starts.insert(0, pos);
    }
    let anchor = |offset: usize| {
        let r = &t.rows[t.active[offset]];
        if r.role == "user" {
            r.id.as_str()
        } else {
            "orphan-0"
        }
    };
    let end = match before {
        Some(a) => starts.iter().position(|i| anchor(*i) == a).ok_or(ABSENT)?,
        None => starts.len(),
    };
    let start = end.saturating_sub(limit);
    let mut turns = Vec::with_capacity(end - start);
    for i in start..end {
        let offsets = starts[i]..starts.get(i + 1).copied().unwrap_or(t.active.len());
        turns.push(project(t, &t.active[offsets], anchor(starts[i])));
    }
    Ok((turns, start > 0))
}
fn time(row: &Row) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(&row.time)
        .ok()
        .map(|d| d.timestamp_millis())
}
fn category(name: &str) -> &'static str {
    match name.to_ascii_lowercase().as_str() {
        "bash" | "codemode" => "run",
        "read" => "read",
        "edit" => "edit",
        "write" => "write",
        "grep" | "find" | "ls" => "search",
        _ => "other",
    }
}
fn project(t: &Transcript, rows: &[usize], anchor: &str) -> Value {
    let user = &t.rows[rows[0]];
    let id = format!("t-{anchor}");
    let mut steps = Vec::new();
    let mut answer = String::new();
    let mut counts = json!({"read":0,"edit":0,"write":0,"run":0,"search":0,"think":0,"other":0});
    let mut files: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut failed = 0;
    let mut error = None;
    let mut last = None;
    let next = |steps: &[Value]| format!("{id}:s{}", steps.len() + 1);
    let promote = |steps: &mut Vec<Value>, answer: &mut String| {
        if !answer.trim().is_empty() {
            steps.push(json!({"id":next(steps),"kind":"prose","text":std::mem::take(answer)}));
        }
    };
    let add =
        |counts: &mut Value, k: &str| counts[k] = json!(counts[k].as_u64().unwrap_or_default() + 1);
    for &offset in rows {
        let row = &t.rows[offset];
        if !matches!(row.role.as_str(), "user" | "assistant" | "toolResult") {
            continue;
        }
        last = time(row).or(last);
        if row.role != "assistant" {
            continue;
        }
        error = row.interrupted.as_deref().map(|e| match e {
            crate::reply_status::Interrupted::Provider(detail) => detail.clone(),
            _ => "interrupted".to_owned(),
        });
        for part in &row.parts {
            match part {
                Part::Text(range) => {
                    let text = &row.text[range.clone()];
                    if !text.trim().is_empty() {
                        if !answer.is_empty() {
                            answer.push_str("\n\n");
                        }
                        answer.push_str(text);
                    }
                }
                Part::Thinking(text) => {
                    promote(&mut steps, &mut answer);
                    add(&mut counts, "think");
                    steps.push(json!({"id":next(&steps),"kind":"thinking","text":text}));
                }
                Part::Tool {
                    id: call,
                    name,
                    args,
                } => {
                    promote(&mut steps, &mut answer);
                    let class = category(name);
                    add(&mut counts, class);
                    let result = t.results.get(call).map(|i| &t.rows[*i]);
                    let status = if result.is_some_and(|r| r.failed) {
                        failed += 1;
                        "error"
                    } else {
                        "ok"
                    };
                    let path = args["path"]
                        .as_str()
                        .or_else(|| args["file_path"].as_str())
                        .unwrap_or("");
                    let template = match class {
                        "run" if name.eq_ignore_ascii_case("bash") => "bash",
                        "read" => "read",
                        "edit" => "edit",
                        "write" => "write",
                        "search" => "search",
                        _ => "default",
                    };
                    let mut fields = serde_json::Map::new();
                    for key in ["path", "command", "pattern", "query", "offset", "limit"] {
                        if let Some(v) = args.get(key).filter(|v| v.is_string() || v.is_number()) {
                            fields.insert(key.into(), v.clone());
                        }
                    }
                    let label = if path.is_empty() {
                        name.clone()
                    } else {
                        format!("{name} {path}")
                    };
                    let mut node = json!({"template":template,"title":label,"status":status,"fields":fields,"fallbackText":label});
                    if let Some(r) = result.filter(|r| !r.text.is_empty()) {
                        node["preview"] = json!(r.text.chars().take(4000).collect::<String>());
                    }
                    if status == "ok" && !path.is_empty() && matches!(class, "edit" | "write") {
                        let f = files.entry(path.to_owned()).or_default();
                        let diff = result.and_then(|r| r.details["diff"].as_str());
                        if let Some(diff) = diff {
                            for line in diff.lines() {
                                if line.starts_with('+') && !line.starts_with("+++") {
                                    f.0 += 1;
                                }
                                if line.starts_with('-') && !line.starts_with("---") {
                                    f.1 += 1;
                                }
                            }
                        } else if class == "write" {
                            f.0 += args["content"].as_str().map_or(0, |s| s.lines().count());
                        }
                    }
                    steps.push(json!({"id":next(&steps),"kind":"tool","toolCallId":call,"toolName":name,"category":class,"node":node,"status":status}));
                }
                Part::Image(_) => {}
            }
        }
    }
    let mut user_payload = json!({"text":if user.role=="user"{user.text.as_str()}else{""}});
    let images = user
        .parts
        .iter()
        .filter(|p| matches!(p, Part::Image(_)))
        .count();
    if images > 0 {
        user_payload["images"] = json!(images);
    }
    let mut turn = json!({"id":id,"anchor":anchor,"user":user_payload,"status":if error.is_some(){"failed"}else{"done"},"steps":steps,"answer":answer,"activity":{"counts":counts,"failed":failed},"files":files.into_iter().map(|(path,(add,del))|json!({"path":path,"add":add,"del":del})).collect::<Vec<_>>()});
    if let Some(start) = time(user) {
        turn["startedAt"] = json!(start);
        if let Some(end) = last {
            turn["durationMs"] = json!((end - start).max(0));
        }
    }
    if let Some(text) = error {
        turn["error"] = json!({"kind":"error","text":text});
    }
    turn
}
