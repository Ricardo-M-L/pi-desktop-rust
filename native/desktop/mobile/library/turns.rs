use super::{ABSENT, Failure};
use crate::sessions::{Part, Row, Transcript};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn page(
    t: &Transcript,
    before: Option<&str>,
    limit: usize,
    cards: &super::nodes::Cards,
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
        turns.push(project(t, &t.active[offsets], anchor(starts[i]), cards));
    }
    Ok((turns, start > 0))
}
pub(super) fn review_turn(
    t: &Transcript,
    id: Option<&str>,
    cards: &super::nodes::Cards,
) -> Option<Value> {
    let start = match id {
        Some("t-orphan-0") => None,
        Some(id) => {
            let key = id.strip_prefix("t-")?;
            Some(
                t.turns
                    .iter()
                    .copied()
                    .find(|&i| t.rows[t.active[i]].id == key)?,
            )
        }
        None => t.turns.last().copied(),
    };
    if let Some(start) = start {
        let end = t
            .turns
            .iter()
            .copied()
            .find(|&i| i > start)
            .unwrap_or(t.active.len());
        return Some(project(
            t,
            &t.active[start..end],
            &t.rows[t.active[start]].id,
            cards,
        ));
    }
    let prefix = &t.active[..t.turns.first().copied().unwrap_or(t.active.len())];
    let first = prefix
        .iter()
        .position(|&i| matches!(t.rows[i].role.as_str(), "assistant" | "toolResult"))?;
    Some(project(t, &prefix[first..], "orphan-0", cards))
}
fn time(row: &Row) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(&row.time)
        .ok()
        .map(|d| d.timestamp_millis())
}
pub(super) fn detail(
    t: &Transcript,
    cards: &super::nodes::Cards,
    id: &str,
) -> Result<Value, Failure> {
    for &index in t.active.iter().rev() {
        let row = &t.rows[index];
        if row.role != "assistant" {
            continue;
        }
        for part in &row.parts {
            if let Part::Tool {
                id: call,
                name,
                args,
            } = part
                && call == id
            {
                let result = t.results.get(call).map(|index| &t.rows[*index]);
                let (_, node) = cards.node(name, args, result);
                let mut detail = json!({});
                if let Some(output) = node.get("preview") {
                    detail["output"] = output.clone();
                }
                detail["node"] = node;
                return Ok(detail);
            }
        }
    }
    Err(Failure("not_found", "Tool call not found"))
}

fn project(t: &Transcript, rows: &[usize], anchor: &str, cards: &super::nodes::Cards) -> Value {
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
                    let result = t.results.get(call).map(|i| &t.rows[*i]);
                    let (class, node) = cards.node(name, args, result);
                    add(&mut counts, class);
                    let status = node["status"].as_str().unwrap_or("ok");
                    if status == "error" {
                        failed += 1;
                    }
                    if status == "ok"
                        && matches!(class, "edit" | "write")
                        && let Some(path) =
                            node["fields"]["path"].as_str().filter(|s| !s.is_empty())
                    {
                        let f = files.entry(path.to_owned()).or_default();
                        f.0 += node["fields"]["add"].as_u64().unwrap_or(0) as usize;
                        f.1 += node["fields"]["del"].as_u64().unwrap_or(0) as usize;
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
