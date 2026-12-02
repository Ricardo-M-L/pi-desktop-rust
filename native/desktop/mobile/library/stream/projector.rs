//! Project worker events once for every viewer of the same shared session.
use super::super::nodes::Cards;
use crate::{
    rpc::Event,
    sessions::{Row, message_text},
};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub(super) struct Projector {
    pub turn: Option<Value>,
    pub state: Value,
    pub outputs: VecDeque<(String, String)>,
    tools: HashMap<String, (usize, Value)>,
    thinking_since: Option<i64>,
    error: Option<Value>,
    next: u64,
}

impl Projector {
    /// Sharing may be enabled after the worker has already emitted part of its answer.
    /// Reuse the desktop's current turn once, then resume from individual worker events.
    pub(super) fn seed(
        &mut self,
        chat: &crate::conversation::Chat,
        cards: &Cards<'_>,
        now: i64,
    ) -> Vec<Value> {
        if self.turn.is_some() || !chat.busy {
            return Vec::new();
        }
        let Some(start) = chat.tail.iter().rposition(|row| row.role == "user") else {
            return Vec::new();
        };
        if chat.partial.is_empty()
            && chat.thought.is_empty()
            && chat.executing.is_empty()
            && chat.tail.last().is_some_and(|r| r.role != "user")
        {
            return Vec::new();
        }
        let mut transcript = crate::sessions::Transcript {
            rows: chat.tail[start..].to_vec(),
            turns: vec![0],
            ..Default::default()
        };
        transcript.active = (0..transcript.rows.len()).collect();
        for (index, row) in transcript.rows.iter().enumerate() {
            if !row.tool_id.is_empty() {
                transcript.results.insert(row.tool_id.clone(), index);
            }
        }
        if transcript.rows[0].id.is_empty() {
            self.next += 1;
            transcript.rows[0].id = format!("live:{}-{now:x}", self.next);
        }
        let Ok((mut turns, _)) = super::super::turns::page(&transcript, None, 1, cards) else {
            return Vec::new();
        };
        let Some(mut turn) = turns.pop() else {
            return Vec::new();
        };
        turn["status"] = "running".into();
        let obj = turn.as_object_mut().unwrap();
        obj.remove("durationMs");
        obj.remove("error");
        if !obj.contains_key("startedAt") {
            obj.insert("startedAt".into(), now.into());
        }
        let args = transcript
            .rows
            .iter()
            .flat_map(|r| r.parts.iter())
            .filter_map(|p| match p {
                crate::sessions::Part::Tool { id, args, .. } => Some((id.as_str(), args)),
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        for (index, step) in turn["steps"].as_array().unwrap().iter().enumerate() {
            if let Some(id) = step["toolCallId"].as_str() {
                self.tools.insert(
                    id.into(),
                    (index, args.get(id).copied().cloned().unwrap_or_default()),
                );
            }
        }
        self.turn = Some(turn);
        let mut discarded = Vec::new();
        self.append(true, &chat.thought, now, &mut discarded);
        self.append(false, &chat.partial, now, &mut discarded);
        for (call, name) in &chat.executing {
            self.tool(
                &json!({"type":"tool_execution_start","toolCallId":call,"toolName":name}),
                cards,
                now,
                &mut discarded,
            );
        }
        if self.state.is_null() {
            self.state = json!({});
        }
        self.state["running"] = true.into();
        vec![
            json!({"op":"turn.upsert","turn":self.turn}),
            json!({"op":"session.state","state":self.state}),
        ]
    }

    fn start(&mut self, user: &str, now: i64, out: &mut Vec<Value>) {
        self.settle("done", now, out);
        self.tools.clear();
        self.thinking_since = None;
        self.error = None;
        self.next += 1;
        let id = format!("live:{}-{now:x}", self.next);
        let turn = json!({"id":id,"anchor":id,"status":"running","startedAt":now,
            "user":{"text":user},"activity":{"counts":{"read":0,"edit":0,"write":0,"run":0,"search":0,"think":0,"other":0},"failed":0},
            "steps":[],"answer":"","files":[]});
        out.push(json!({"op":"turn.upsert","turn":turn}));
        self.turn = Some(turn);
    }

    fn running(&mut self, now: i64, out: &mut Vec<Value>) -> &mut Value {
        if !self.turn.as_ref().is_some_and(|t| t["status"] == "running") {
            self.start("", now, out);
        }
        self.turn.as_mut().unwrap()
    }

    fn step(turn: &Value, item: &Value) -> Value {
        let activity = &turn["activity"];
        let mut patch = json!({"op":"step.upsert","turnId":turn["id"],"step":item,"counts":activity["counts"],"failed":activity["failed"]});
        if let Some(live) = activity.get("live") {
            patch["live"] = live.clone();
        }
        patch
    }

    fn promote(turn: &mut Value, out: &mut Vec<Value>) {
        let text = std::mem::replace(&mut turn["answer"], Value::String(String::new()));
        if text.as_str().is_none_or(|t| t.trim().is_empty()) {
            return;
        }
        let n = turn["steps"].as_array().unwrap().len() + 1;
        let step = json!({"id":format!("{}:s{n}",turn["id"].as_str().unwrap()),"kind":"prose","text":text});
        out.push(json!({"op":"turn.promote","turnId":turn["id"],"step":step}));
        turn["steps"].as_array_mut().unwrap().push(step);
    }

    fn end_thinking(&mut self, now: i64, out: &mut Vec<Value>) {
        let Some(start) = self.thinking_since.take() else {
            return;
        };
        let Some(t) = self.turn.as_mut() else { return };
        let steps = t["steps"].as_array_mut().unwrap();
        let Some(last) = steps.last_mut().filter(|s| s["kind"] == "thinking") else {
            return;
        };
        let ms = (now - start).max(0);
        last["ms"] = ms.into();
        t["activity"]["thinkingMs"] =
            (t["activity"]["thinkingMs"].as_i64().unwrap_or(0) + ms).into();
        out.push(Self::step(
            t,
            t["steps"].as_array().unwrap().last().unwrap(),
        ));
    }

    fn append(&mut self, thought: bool, text: &str, now: i64, out: &mut Vec<Value>) {
        if text.is_empty() {
            return;
        }
        if !thought {
            self.end_thinking(now, out);
        }
        let t = self.running(now, out);
        if thought {
            Self::promote(t, out);
            let prior = t["steps"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .filter(|s| s["kind"] == "thinking");
            if let Some(step) = prior {
                if let Value::String(s) = &mut step["text"] {
                    s.push_str(text);
                }
                let id = step["id"].clone();
                out.push(json!({"op":"text.append","turnId":t["id"],"ref":id,"delta":text}));
            } else {
                let id = format!(
                    "{}:s{}",
                    t["id"].as_str().unwrap(),
                    t["steps"].as_array().unwrap().len() + 1
                );
                let step = json!({"id":id,"kind":"thinking","text":text});
                let counts = &mut t["activity"]["counts"];
                counts["think"] = (counts["think"].as_u64().unwrap_or_default() + 1).into();
                t["activity"]["live"] = id.into();
                out.push(Self::step(t, &step));
                t["steps"].as_array_mut().unwrap().push(step);
                self.thinking_since = Some(now);
            }
        } else {
            if let Value::String(s) = &mut t["answer"] {
                s.push_str(text);
            }
            out.push(json!({"op":"text.append","turnId":t["id"],"ref":"answer","delta":text}));
        }
    }

    fn tool(&mut self, v: &Value, cards: &Cards<'_>, now: i64, out: &mut Vec<Value>) {
        let call = v["toolCallId"].as_str().unwrap_or("");
        let name = v["toolName"].as_str().unwrap_or("tool");
        let ended = v["type"] == "tool_execution_end";
        self.running(now, out);
        self.end_thinking(now, out);
        let t = self.turn.as_mut().unwrap();
        let known = self.tools.get(call);
        let pos = known.map(|p| p.0);
        if pos.is_none() {
            Self::promote(t, out);
        }
        let args = v
            .get("args")
            .or_else(|| known.map(|p| &p.1))
            .unwrap_or(&Value::Null);
        let result = if ended {
            &v["result"]
        } else {
            &v["partialResult"]
        };
        let mut row = Row::message(result);
        row.failed = v["isError"] == true;
        row.details = result["details"].clone();
        if let Some(text) = result.as_str() {
            row.text = text.into();
        }
        let (category, node) = cards.render(name, args, Some(&row), !ended);
        let index = pos.unwrap_or(t["steps"].as_array().unwrap().len());
        let id = pos
            .map(|i| t["steps"][i]["id"].clone())
            .unwrap_or_else(|| format!("{}:s{}", t["id"].as_str().unwrap(), index + 1).into());
        let status = node["status"].clone();
        let step = json!({"id":id,"kind":"tool","toolCallId":if call.is_empty(){format!("anon-{}",index+1)}else{call.into()},"toolName":name,"category":category,"node":node,"status":status});
        if ended {
            t["activity"].as_object_mut().unwrap().remove("live");
        } else {
            t["activity"]["live"] = id;
        }
        if let Some(i) = pos {
            let old = &t["steps"][i];
            let old_category = old["category"].as_str().unwrap_or("other").to_owned();
            let was_error = old["status"] == "error";
            let counts = &mut t["activity"]["counts"];
            counts[&old_category] = counts[&old_category]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(1)
                .into();
            if was_error {
                t["activity"]["failed"] = t["activity"]["failed"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_sub(1)
                    .into();
            }
        }
        let counts = &mut t["activity"]["counts"];
        counts[category] = (counts[category].as_u64().unwrap_or(0) + 1).into();
        if row.failed {
            t["activity"]["failed"] = (t["activity"]["failed"].as_u64().unwrap_or(0) + 1).into();
        }
        out.push(Self::step(t, &step));
        if pos.is_some() {
            t["steps"][index] = step;
        } else {
            t["steps"].as_array_mut().unwrap().push(step);
        }
        if ended
            && !row.failed
            && matches!(category, "edit" | "write")
            && let Some(path) = args["path"].as_str().filter(|p| !p.is_empty())
        {
            let files = t["files"].as_array_mut().unwrap();
            let i = files
                .iter()
                .position(|f| f["path"] == path)
                .unwrap_or_else(|| {
                    files.push(json!({"path":path,"add":0,"del":0}));
                    files.len() - 1
                });
            for field in ["add", "del"] {
                files[i][field] = (files[i][field].as_u64().unwrap_or(0)
                    + node["fields"][field].as_u64().unwrap_or(0))
                .into();
            }
        }
        if !call.is_empty() {
            if pos.is_none() || v.get("args").is_some() {
                self.tools.insert(call.into(), (index, args.clone()));
            }
            if ended && !row.text.is_empty() {
                self.outputs.retain(|(k, _)| k != call);
                self.outputs.push_back((
                    call.into(),
                    super::super::nodes::clip(&row.text, 256 * 1024, true)
                        .0
                        .into(),
                ));
                if self.outputs.len() > 50 {
                    self.outputs.pop_front();
                }
            }
        }
    }

    fn settle(&mut self, status: &str, now: i64, out: &mut Vec<Value>) {
        if !self.turn.as_ref().is_some_and(|t| t["status"] == "running") {
            return;
        }
        self.end_thinking(now, out);
        let t = self.turn.as_mut().unwrap();
        t["status"] = status.into();
        t["durationMs"] = (now - t["startedAt"].as_i64().unwrap_or(now)).max(0).into();
        t["activity"].as_object_mut().unwrap().remove("live");
        let mut failed = t["activity"]["failed"].as_u64().unwrap_or(0);
        for step in t["steps"].as_array_mut().unwrap() {
            if step["kind"] == "tool" && step["status"] == "running" {
                step["status"] = "error".into();
                step["node"]["status"] = "error".into();
                failed += 1;
            }
        }
        t["activity"]["failed"] = failed.into();
        let mut p = json!({"op":"turn.settle","turnId":t["id"],"status":status,"durationMs":t["durationMs"],"files":t["files"]});
        if status != "done" {
            let error = self.error.take().unwrap_or_else(
                || json!({"kind":if status=="aborted" {"aborted"} else {"error"},"text":status}),
            );
            t["error"] = error.clone();
            p["error"] = error;
        }
        out.push(p);
    }

    pub(super) fn apply(&mut self, event: &Event, cards: &Cards<'_>, now: i64) -> Vec<Value> {
        let mut out = Vec::new();
        if self.state.is_null() {
            self.state = json!({"running":false});
        }
        let mut state_dirty = false;
        match event {
            Event::Delta { thinking, text } => self.append(*thinking, text, now, &mut out),
            Event::Closed(reason) => {
                if self.state["running"] == true {
                    self.error = Some(json!({"kind":"error","text":reason}));
                    self.settle("failed", now, &mut out);
                    self.state["running"] = false.into();
                    state_dirty = true;
                }
            }
            Event::Record(v) => match v["type"].as_str().unwrap_or("") {
                "message_start" if v["message"]["role"] == "user" => {
                    self.start(&message_text(&v["message"]), now, &mut out)
                }
                "message_end"
                    if v["message"]["role"] == "user"
                        && self.turn.as_ref().is_none_or(|t| t["status"] != "running") =>
                {
                    self.start(&message_text(&v["message"]), now, &mut out)
                }
                "desktop_message_stored" if v["role"] == "user" => {
                    if let (Some(t), Some(anchor)) = (&mut self.turn, v["entryId"].as_str())
                        && t["anchor"] != anchor
                    {
                        t["anchor"] = anchor.into();
                        out.push(json!({"op":"turn.upsert","turn":t}));
                    }
                }
                "message_end"
                    if v["message"]["role"] == "assistant"
                        && matches!(
                            v["message"]["stopReason"].as_str(),
                            Some("error" | "aborted")
                        ) =>
                {
                    let kind = if v["message"]["stopReason"] == "aborted" {
                        "aborted"
                    } else {
                        "error"
                    };
                    self.error = Some(
                        json!({"kind":kind,"text":v["message"]["errorMessage"].as_str().unwrap_or(kind)}),
                    );
                }
                "agent_start" => {
                    if self.state["running"] != true {
                        self.state["running"] = true.into();
                        state_dirty = true;
                    }
                }
                "agent_end" | "agent_settled" if v["willRetry"] != true => {
                    let status = if v["aborted"] == true
                        || self.error.as_ref().is_some_and(|e| e["kind"] == "aborted")
                    {
                        "aborted"
                    } else if self.error.is_some() {
                        "failed"
                    } else {
                        "done"
                    };
                    self.settle(status, now, &mut out);
                    self.error = None;
                    if self.state["running"] == true {
                        self.state["running"] = false.into();
                        state_dirty = true;
                    }
                }
                "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
                    self.tool(v, cards, now, &mut out)
                }
                "queue_update" => {
                    self.state["queue"] = json!({"steering":v["steering"].as_array().cloned().unwrap_or_default(),"followUp":v["followUp"].as_array().cloned().unwrap_or_default()});
                    state_dirty = true;
                }
                "response" if v["success"] == true => match v["command"].as_str() {
                    Some("get_state") => {
                        if let Some(id) = v["data"]["model"]["id"].as_str() {
                            let provider = v["data"]["model"]["provider"].as_str().unwrap_or("");
                            let model = super::super::models::qualified(provider, id);
                            if self.state["model"] != model {
                                self.state["model"] = model.into();
                                state_dirty = true;
                            }
                        }
                        if let Some(m) = v["data"]["thinkingLevel"].as_str()
                            && self.state["thinking"] != m
                        {
                            self.state["thinking"] = m.into();
                            state_dirty = true;
                        }
                    }
                    Some("get_available_thinking_levels")
                        if v["data"]["levels"].is_array()
                            && self.state["availableThinking"] != v["data"]["levels"] =>
                    {
                        self.state["availableThinking"] = v["data"]["levels"].clone();
                        state_dirty = true;
                    }
                    Some("navigate_tree" | "desktop_navigate")
                        if !["cancelled", "aborted"]
                            .iter()
                            .any(|k| v["data"][k] == true) =>
                    {
                        self.turn = None;
                        self.tools.clear();
                        self.outputs.clear();
                        self.thinking_since = None;
                        self.error = None;
                        out.push(json!({"op":"timeline.reset"}));
                    }
                    _ => {}
                },
                _ => {}
            },
        }
        if state_dirty {
            out.push(json!({"op":"session.state","state":self.state}));
        }
        out
    }
}
