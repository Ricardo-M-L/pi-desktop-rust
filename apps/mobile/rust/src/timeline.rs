//! Apply the gateway's ordered turn stream in place, including replay overlap.
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Sync {
    #[default]
    Current,
    Replay,
    Snapshot,
}

#[derive(Default)]
pub(crate) struct Timeline {
    pub turns: Vec<Value>,
    pub older: bool,
    pub state: Value,
    epoch: String,
    seq: u64,
}

pub(crate) fn take_rows(payload: &mut Value, key: &str) -> Vec<Value> {
    payload
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default()
}

impl Timeline {
    pub fn cursor(&self) -> Option<Value> {
        (!self.epoch.is_empty()).then(|| json!({"epoch":self.epoch,"seq":self.seq}))
    }

    pub fn open(&mut self, mut result: Value) -> Sync {
        let epoch = result["epoch"].as_str().unwrap_or_default();
        let seq = result["seq"].as_u64().unwrap_or(0);
        if result["kind"] == "replay" {
            if self.epoch != epoch
                || self.apply(take_rows(&mut result, "patches")) != Sync::Current
                || self.seq < seq
            {
                return Sync::Snapshot;
            }
        } else {
            self.epoch = epoch.to_owned();
            self.seq = seq;
            self.older = result["hasOlder"] == true;
            self.turns = take_rows(&mut result, "turns");
        }
        self.state = result["state"].take();
        Sync::Current
    }

    pub fn prepend(&mut self, mut page: Value) {
        self.older = page["hasOlder"] == true;
        let known: HashSet<_> = self
            .turns
            .iter()
            .filter_map(|t| t["anchor"].as_str())
            .collect();
        let mut older = take_rows(&mut page, "turns");
        older.retain(|t| t["anchor"].as_str().is_some_and(|a| !known.contains(a)));
        older.append(&mut self.turns);
        self.turns = older;
    }

    pub fn apply(&mut self, patches: Vec<Value>) -> Sync {
        if patches.iter().any(|p| p["op"] == "timeline.reset") {
            return Sync::Snapshot;
        }
        for mut patch in patches {
            let Some(seq) = patch["seq"].as_u64() else {
                return Sync::Snapshot;
            };
            let last = patch["seqTo"].as_u64().unwrap_or(seq);
            if last < seq {
                return Sync::Snapshot;
            }
            if last <= self.seq {
                continue;
            }
            if self.seq.checked_add(1) != Some(seq) {
                return Sync::Replay;
            }
            match patch["op"].as_str() {
                Some("session.state") => self.state = patch["state"].take(),
                Some("turn.upsert") => {
                    let turn = patch["turn"].take();
                    let index = self
                        .turns
                        .iter()
                        .position(|t| t["id"] == turn["id"])
                        .or_else(|| {
                            self.turns
                                .iter()
                                .position(|t| t["anchor"] == turn["anchor"])
                        });
                    if let Some(i) = index {
                        self.turns[i] = turn;
                    } else {
                        self.turns.push(turn);
                    }
                }
                Some("step.upsert" | "text.append" | "turn.promote" | "turn.settle") => {
                    if let Some(t) = self.turns.iter_mut().find(|t| t["id"] == patch["turnId"]) {
                        apply_to_turn(t, patch);
                    }
                }
                _ => return Sync::Snapshot,
            }
            self.seq = last;
        }
        Sync::Current
    }
}

fn apply_to_turn(turn: &mut Value, mut patch: Value) {
    match patch["op"].as_str() {
        Some("text.append") => {
            let target = if patch["ref"] == "answer" {
                turn.get_mut("answer")
            } else {
                turn["steps"]
                    .as_array_mut()
                    .and_then(|steps| {
                        steps.iter_mut().find(|s| {
                            s["id"] == patch["ref"]
                                && matches!(s["kind"].as_str(), Some("thinking" | "prose"))
                        })
                    })
                    .and_then(|s| s.get_mut("text"))
            };
            if let (Some(Value::String(text)), Some(delta)) = (target, patch["delta"].as_str()) {
                text.push_str(delta);
            }
        }
        Some("step.upsert" | "turn.promote") => {
            if patch["op"] == "turn.promote" {
                turn["answer"] = "".into();
            } else {
                for field in ["counts", "failed", "live"] {
                    replace_optional(&mut turn["activity"], &mut patch, field);
                }
            }
            let step = patch["step"].take();
            if let Some(steps) = turn["steps"].as_array_mut() {
                if let Some(current) = steps.iter_mut().find(|s| s["id"] == step["id"]) {
                    *current = step;
                } else {
                    steps.push(step);
                }
            }
        }
        Some("turn.settle") => {
            if patch["status"] != "running" {
                for step in turn["steps"].as_array_mut().into_iter().flatten() {
                    if step["kind"] == "tool" && step["status"] == "running" {
                        step["status"] = "error".into();
                        step["node"]["status"] = "error".into();
                    }
                }
            }
            for field in ["status", "files", "error"] {
                replace_optional(turn, &mut patch, field);
            }
            if patch.get("durationMs").is_some() {
                replace_optional(turn, &mut patch, "durationMs");
            }
            if let Some(activity) = turn["activity"].as_object_mut() {
                activity.remove("live");
            }
        }
        _ => {}
    }
}

fn replace_optional(target: &mut Value, source: &mut Value, key: &str) {
    if let Some(value) = source.as_object_mut().and_then(|o| o.remove(key)) {
        target[key] = value;
    } else if let Some(o) = target.as_object_mut() {
        o.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OPEN: &str = include_str!(
        "../../../../packages/shared/remote/fixtures/messages/method.session.open.result.json"
    );
    const PATCH: &str = include_str!(
        "../../../../packages/shared/remote/fixtures/messages/event.turn.patch.0.json"
    );
    fn fixture(s: &str) -> Value {
        serde_json::from_str::<Value>(s).unwrap()["value"].take()
    }
    #[test]
    fn upstream_patches_overlap_gaps_resets_and_settled_tools() {
        let mut t = Timeline::default();
        let mut open = fixture(OPEN);
        open["seq"] = 0.into();
        open["turns"].as_array_mut().unwrap().truncate(1);
        assert_eq!(t.open(open), Sync::Current);
        let patches = take_rows(&mut fixture(PATCH), "patches");
        assert_eq!(t.apply(patches[..3].to_vec()), Sync::Current);
        assert_eq!(t.seq, 4);
        assert_eq!(t.apply(patches[4..].to_vec()), Sync::Replay);
        assert_eq!(t.seq, 4);
        assert_eq!(t.apply(patches), Sync::Current);
        let turn = t.turns.last().unwrap();
        assert_eq!(t.seq, 7);
        assert_eq!(turn["answer"], "");
        assert_eq!(turn["steps"][0]["node"]["status"], "error");
        assert_eq!(turn["steps"][1]["text"], "lint passed");
        assert_eq!(turn["steps"][2]["text"], "全部通过。");
        assert_eq!(turn["status"], "failed");
        assert_eq!(t.state["queue"]["followUp"][0], "更新 CHANGELOG");
        assert_eq!(
            t.apply(vec![json!({"op":"timeline.reset","seq":8})]),
            Sync::Snapshot
        );
        let anchor = t.turns[0].clone();
        let old_count = t.turns.len();
        t.prepend(json!({"turns":[{"id":"old","anchor":"old"},anchor],"hasOlder":false}));
        assert_eq!(t.turns.len(), old_count + 1);
        let mut replacement = anchor;
        replacement["id"] = "live:same-anchor".into();
        assert_eq!(
            t.apply(vec![json!({"op":"turn.upsert","seq":8,"turn":replacement})]),
            Sync::Current
        );
        assert_eq!(t.turns.len(), old_count + 1);
        assert_eq!(t.turns[1]["id"], "live:same-anchor");
    }
}
