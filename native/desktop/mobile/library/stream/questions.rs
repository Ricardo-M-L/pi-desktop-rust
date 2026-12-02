//! Dialogs are independent of the turn-patch cursor. A reconnect gets the current unanswered set.
use super::weight;
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    path::Path,
    sync::Arc,
};

pub(super) fn request(file: &Path, raw: &Value) -> Option<Value> {
    let id = raw["id"].as_str()?;
    let method = raw["method"].as_str()?;
    let fields: &[&str] = match method {
        "select"
            if raw["title"].is_string()
                && raw["options"].as_array()?.iter().all(Value::is_string) =>
        {
            &["title", "options"]
        }
        "confirm" if raw["title"].is_string() && raw["message"].is_string() => {
            &["title", "message"]
        }
        "editor" if raw["title"].is_string() => &["title", "prefill"],
        "input" if raw["title"].is_string() => &["title", "placeholder"],
        "notify" if raw["message"].is_string() => &["message", "notifyType"],
        "custom" if pi_remote_protocol::image_review::options(raw).is_some() =>
            &["kind","image","title","question","context","options","allowFeedback"],
        "custom" if pi_remote_protocol::questionnaire::rows(raw).is_some() => &["kind", "questions", "toolCallId"],
        _ => return None,
    };
    let mut out = json!({"id":id,"method":method,"sessionKey":file});
    for name in fields {
        if let Some(v) = raw.get(name).filter(|v| !v.is_null()) {
            out[*name] = v.clone();
        }
    }
    if let Some(ms) = raw["timeout"].as_u64().filter(|v| *v > 0) {
        out["timeout"] = ms.into();
    }
    Some(out)
}

#[derive(Clone)]
struct Event {
    method: &'static str,
    body: Arc<Value>,
}
impl Event {
    fn frame(&self) -> Value {
        json!({"v":1,"k":"evt","m":self.method,"p":self.body.as_ref()})
    }
}

#[derive(Default)]
pub(super) struct Feed {
    pending: Vec<Arc<Value>>,
    recent: VecDeque<(Event, usize)>,
    seq: u64,
    bytes: usize,
}
impl Feed {
    fn emit(&mut self, method: &'static str, body: Arc<Value>) {
        let bytes = weight(&body);
        self.seq += 1;
        self.bytes += bytes;
        self.recent.push_back((Event { method, body }, bytes));
        // Keep the most recent event even if a single live dialog exceeds the normal replay budget.
        while self.recent.len() > 1 && (self.recent.len() > 128 || self.bytes > 1024 * 1024) {
            self.bytes -= self.recent.pop_front().unwrap().1;
        }
    }
    pub(super) fn ids(&self) -> impl Iterator<Item = &str> {
        self.pending.iter().filter_map(|p| p["id"].as_str())
    }
    pub(super) fn snapshot(&self) -> Vec<Value> {
        self.pending.iter().map(|p| p.as_ref().clone()).collect()
    }
    pub(super) fn add(&mut self, request: Value) -> bool {
        if self.pending.iter().any(|p| p["id"] == request["id"]) {
            return false;
        }
        let body = Arc::new(request);
        if body["method"] != "notify" {
            self.pending.push(body.clone())
        }
        self.emit("ui.request", body);
        true
    }
    pub(super) fn dismiss(&mut self, id: &str, by: &str) -> bool {
        let Some(i) = self.pending.iter().position(|p| p["id"] == id) else {
            return false;
        };
        let previous = self.pending.remove(i);
        self.emit(
            "ui.dismiss",
            Arc::new(json!({"id":id,"sessionKey":previous["sessionKey"],"by":by})),
        );
        true
    }
}

pub(super) struct Cursor {
    seq: u64,
    known: HashSet<String>,
    recovery: VecDeque<Event>,
}
impl Cursor {
    pub(super) fn new(feed: &Feed, snapshot: &Value, key: &str) -> Self {
        let mut cursor = Self {
            seq: feed.seq,
            known: snapshot
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["id"].as_str().map(str::to_owned))
                .collect(),
            recovery: Default::default(),
        };
        cursor.reconcile(feed, key);
        cursor
    }
    fn reconcile(&mut self, feed: &Feed, key: &str) {
        self.seq = feed.seq;
        for id in &self.known {
            if feed.ids().any(|p| p == id) {
                continue;
            }
            let event = feed
                .recent
                .iter()
                .rev()
                .find(|(e, _)| e.method == "ui.dismiss" && e.body["id"] == *id)
                .map(|(event, _)| event.clone())
                .unwrap_or_else(|| Event {
                    method: "ui.dismiss",
                    body: Arc::new(json!({"id":id,"sessionKey":key,"by":"system"})),
                });
            self.recovery.push_back(event);
        }
        self.recovery.extend(
            feed.pending
                .iter()
                .filter(|p| !self.known.contains(p["id"].as_str().unwrap()))
                .map(|p| Event {
                    method: "ui.request",
                    body: p.clone(),
                }),
        );
    }
    pub(super) fn changed(&self, feed: &Feed) -> bool {
        self.seq != feed.seq || !self.recovery.is_empty()
    }
    pub(super) fn next(&mut self, feed: &Feed, key: &str) -> Option<Value> {
        if self.recovery.is_empty() && feed.seq.saturating_sub(self.seq) > feed.recent.len() as u64
        {
            self.reconcile(feed, key);
        }
        loop {
            let event = if let Some(event) = self.recovery.pop_front() {
                event
            } else {
                let count = feed.seq.checked_sub(self.seq)? as usize;
                if count == 0 {
                    return None;
                }
                let idx = feed.recent.len().checked_sub(count)?;
                self.seq += 1;
                feed.recent.get(idx)?.0.clone()
            };
            let id = event.body["id"].as_str()?;
            if (event.method == "ui.dismiss" && self.known.remove(id))
                || (event.method == "ui.request"
                    && (event.body["method"] == "notify" || self.known.insert(id.into())))
            {
                return Some(event.frame());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(id: &str) -> Value {
        json!({"id":id,"sessionKey":"/session","method":"input","title":"Name"})
    }

    #[test]
    fn resubscribe_closes_an_answered_question_and_includes_new_questions_once() {
        let mut feed = Feed::default();
        assert!(feed.add(ask("first")));
        let snapshot = Value::Array(feed.snapshot());
        assert!(feed.dismiss("first", "desktop"));
        assert!(feed.add(ask("next")));
        assert!(!feed.add(ask("next")));
        let mut viewer = Cursor::new(&feed, &snapshot, "/session");
        let closed = viewer.next(&feed, "/session").unwrap();
        assert_eq!(
            closed["p"],
            json!({"sessionKey":"/session","id":"first","by":"desktop"})
        );
        assert_eq!(viewer.next(&feed, "/session").unwrap()["p"], ask("next"));
        assert!(viewer.next(&feed, "/session").is_none());
    }

    #[test]
    fn lagging_view_recovers_the_active_set_without_replaying_transient_notices() {
        let mut feed = Feed::default();
        feed.add(ask("old"));
        let mut viewer = Cursor::new(&feed, &Value::Array(feed.snapshot()), "/session");
        feed.dismiss("old", "remote");
        for i in 0..150 {
            feed.add(json!({"id":i.to_string(),"sessionKey":"/session","method":"notify","message":"saved"}));
        }
        feed.add(ask("current"));
        assert_eq!(viewer.next(&feed, "/session").unwrap()["p"]["by"], "system");
        assert_eq!(viewer.next(&feed, "/session").unwrap()["p"], ask("current"));
        assert!(!viewer.changed(&feed));
        assert_eq!(feed.snapshot(), vec![ask("current")]);
    }
}
