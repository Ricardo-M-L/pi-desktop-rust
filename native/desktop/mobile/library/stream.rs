//! The gateway retains an ordered history per shared session. Readers sleep on
//! the same poller as their encrypted socket, without polling files or the UI.
mod projector;
mod questions;
use super::{Grant, Library, Project, nodes::Cards, path_key};
use crate::{conversation::Chat, rpc::Event, storage::Paths};
use polling::Poller;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const RING_MAX: usize = 2000;
const BATCH: usize = 128;
// Budget long tool results independently of the normal 2,000-event replay window.
const RING_BYTES: usize = 8 * 1024 * 1024;

fn weight(value: &Value) -> usize {
    let payload = match value {
        Value::String(s) => s.len(),
        Value::Array(items) => items.iter().map(weight).sum(),
        Value::Object(items) => items.iter().map(|(k, v)| k.len() + weight(v)).sum(),
        _ => 0,
    };
    std::mem::size_of::<Value>() + payload
}

struct Session {
    root: PathBuf,
    projection: projector::Projector,
    first_seq: u64,
    seq: u64,
    ring: VecDeque<(Value, usize)>,
    bytes: usize,
    evicted: bool,
    questions: questions::Feed,
}
impl Session {
    fn new(root: &Path, seq: u64) -> Self {
        Self {
            root: path_key(root),
            projection: Default::default(),
            first_seq: seq,
            seq,
            ring: VecDeque::new(),
            bytes: 0,
            evicted: false,
            questions: Default::default(),
        }
    }
    fn publish(&mut self, mut patch: Value) {
        self.seq += 1;
        patch["seq"] = self.seq.into();
        let bytes = weight(&patch);
        self.bytes += bytes;
        self.ring.push_back((patch, bytes));
        while self.ring.len() > RING_MAX || self.bytes > RING_BYTES {
            self.bytes -= self.ring.pop_front().unwrap().1;
            self.evicted = true;
        }
    }
    fn after(&self, seq: u64, limit: usize) -> Option<Vec<Value>> {
        let count = usize::try_from(self.seq.checked_sub(seq)?).ok()?;
        let start = self.ring.len().checked_sub(count)?;
        Some(
            self.ring
                .range(start..)
                .take(limit)
                .map(|(p, _)| p.clone())
                .collect(),
        )
    }
}

#[derive(Default)]
struct Store {
    sessions: HashMap<PathBuf, Session>,
    retired: HashMap<PathBuf, u64>,
    asked: std::collections::HashSet<PathBuf>,
    peers: HashMap<u64, (PathBuf, Arc<Poller>)>,
}
impl Store {
    fn session(&mut self, key: &Path, root: &Path) -> &mut Session {
        self.sessions
            .entry(key.to_owned())
            .or_insert_with(|| Session::new(root, self.retired.remove(key).unwrap_or(0)))
    }
}
#[derive(Default)]
pub(in crate::mobile) struct Streams(Mutex<Store>, std::sync::atomic::AtomicBool);

impl Streams {
    pub(super) fn reset(&self) {
        let mut store = self.0.lock().unwrap();
        for (_, w) in store.peers.values() {
            let _ = w.notify();
        }
        *store = Default::default();
        self.1.store(false, std::sync::atomic::Ordering::Release);
    }

    // Forget content and detach viewers as soon as its original workspace grant goes away.
    pub(super) fn restrict(&self, projects: &[Project], grants: &[Grant]) {
        let mut store = self.0.lock().unwrap();
        let Store {
            sessions,
            peers,
            retired,
            asked,
        } = &mut *store;
        sessions.retain(|file, s| {
            let keep = projects.iter().any(|p| path_key(&p.path) == s.root)
                && grants.iter().any(|g| g.matches(&s.root) && g.valid());
            // A cursor from before withdrawal must not match a new, empty history.
            if !keep {
                retired.insert(file.clone(), s.seq + 1);
            }
            keep
        });
        asked.retain(|key| sessions.contains_key(key));
        self.1
            .store(!asked.is_empty(), std::sync::atomic::Ordering::Release);
        peers.retain(|_, (key, wake)| {
            if sessions.contains_key(key) {
                true
            } else {
                let _ = wake.notify();
                false
            }
        });
    }

    pub(in crate::mobile) fn question_file(&self, id: &str) -> Option<PathBuf> {
        let store = self.0.lock().unwrap();
        store
            .asked
            .iter()
            .find(|key| {
                store
                    .sessions
                    .get(*key)
                    .is_some_and(|s| s.questions.ids().any(|q| q == id))
            })
            .cloned()
    }
    pub(in crate::mobile) fn dismiss(&self, file: &Path, id: &str, by: &str) {
        let key = path_key(file);
        let mut store = self.0.lock().unwrap();
        if let Some(s) = store.sessions.get_mut(&key)
            && s.questions.dismiss(id, by)
        {
            if s.questions.ids().next().is_none() {
                store.asked.remove(&key);
            }
            self.1.store(
                !store.asked.is_empty(),
                std::sync::atomic::Ordering::Release,
            );
            for (file, wake) in store.peers.values() {
                if file == &key {
                    let _ = wake.notify();
                }
            }
        }
    }
    pub(super) fn prune_questions(&self, chats: &[Chat]) {
        if !self.1.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let mut store = self.0.lock().unwrap();
        let Store {
            asked,
            sessions,
            peers,
            ..
        } = &mut *store;
        asked.retain(|key| {
            let Some(session) = sessions.get_mut(key) else {
                return false;
            };
            let chat = chats.iter().find(|c| {
                !c.dialog.is_empty()
                    && c.preview_parent.is_none()
                    && c.file.as_deref().is_some_and(|file| path_key(file) == *key)
                    && path_key(&c.root) == session.root
            });
            let removed: Vec<_> = session
                .questions
                .ids()
                .filter(|id| !chat.is_some_and(|c| c.dialog.iter().any(|d| d.req["id"] == *id)))
                .map(str::to_owned)
                .collect();
            if !removed.is_empty() {
                for id in removed {
                    session.questions.dismiss(&id, "system");
                }
                for (file, wake) in peers.values() {
                    if file == key {
                        let _ = wake.notify();
                    }
                }
            }
            session.questions.ids().next().is_some()
        });
        self.1
            .store(!asked.is_empty(), std::sync::atomic::Ordering::Release);
    }

    pub(super) fn capture(&self, chat: &Chat, file: &Path, paths: &Paths, event: Option<&Event>) {
        let root = &chat.root;
        let mut store = self.0.lock().unwrap();
        let key = path_key(file);
        let session = store.session(&key, root);
        if session.root != path_key(root) {
            return;
        }
        let mut ui_changed = false;
        if let Some(Event::Record(raw)) = event {
            if raw["type"] == "extension_ui_request"
                && let Some(q) = questions::request(file, raw)
            {
                ui_changed = session.questions.add(q);
            } else if raw["type"] == "extension_ui_dismiss"
                && let Some(id) = raw["id"].as_str()
            {
                ui_changed = session.questions.dismiss(id, "system");
            }
        } else if event.is_none() {
            for d in &chat.dialog {
                if let Some(q) = questions::request(file, &d.req) {
                    ui_changed |= session.questions.add(q);
                }
            }
        }
        let now = chrono::Utc::now().timestamp_millis();
        let cards = Cards::new(paths, root);
        let starts = matches!(event,Some(Event::Record(v)) if v["type"]=="agent_start" || (v["type"]=="message_start" && v["message"]["role"]=="user"));
        let mut patches = if starts {
            Vec::new()
        } else {
            session.projection.seed(chat, &cards, now)
        };
        if let Some(event) = event {
            patches.extend(session.projection.apply(event, &cards, now));
        }
        if patches.is_empty() && !ui_changed {
            return;
        }
        for patch in patches {
            session.publish(patch);
        }
        if ui_changed {
            if session.questions.ids().next().is_some() {
                store.asked.insert(key.clone());
            } else {
                store.asked.remove(&key);
            }
            self.1.store(
                !store.asked.is_empty(),
                std::sync::atomic::Ordering::Release,
            );
        }
        for (file, wake) in store.peers.values() {
            if file == &key {
                let _ = wake.notify();
            }
        }
    }

    pub(super) fn replay(
        &self,
        root: &Path,
        file: &Path,
        cursor: &Value,
        epoch: &str,
    ) -> Option<(u64, Vec<Value>, Value, Vec<Value>)> {
        if cursor["epoch"] != epoch {
            return None;
        }
        let store = self.0.lock().unwrap();
        let session = store
            .sessions
            .get(&path_key(file))
            .filter(|s| s.root == path_key(root))?;
        Some((
            session.seq,
            session.after(cursor["seq"].as_u64()?, usize::MAX)?,
            session.projection.state.clone(),
            session.questions.snapshot(),
        ))
    }
    pub(super) fn open(
        &self,
        root: &Path,
        file: &Path,
        cursor: Option<&Value>,
        snapshot: &mut Value,
    ) {
        let mut store = self.0.lock().unwrap();
        let key = path_key(file);
        // Only the full snapshot path verifies an on-disk change of ownership.
        // Keep older sequence numbers invalid and detach readers of the former file.
        if let Some(previous) = store
            .sessions
            .get(&key)
            .filter(|s| s.root != path_key(root))
        {
            let next = previous.seq + 1;
            store.sessions.insert(key.clone(), Session::new(root, next));
            store.peers.retain(|_, (file, wake)| {
                if *file == key {
                    let _ = wake.notify();
                    return false;
                }
                true
            });
        }
        let entry = store.session(&key, root);
        snapshot["pendingUi"] = entry.questions.snapshot().into();
        let proj = &entry.projection;
        if let Some(fields) = proj.state.as_object() {
            for (k, v) in fields {
                snapshot["state"][k] = v.clone();
            }
        }
        snapshot["seq"] = entry.seq.into();
        if let Some(c) = cursor {
            if c["epoch"] == snapshot["epoch"] {
                if let Some(patches) = c["seq"].as_u64().and_then(|s| entry.after(s, usize::MAX)) {
                    let object = snapshot.as_object_mut().unwrap();
                    object.remove("turns");
                    object.remove("hasOlder");
                    object.remove("resync");
                    snapshot["kind"] = "replay".into();
                    snapshot["patches"] = patches.into();
                    return;
                }
                snapshot["resync"] = if entry.evicted || entry.ring.len() == RING_MAX {
                    "evicted"
                } else {
                    "gap"
                }
                .into();
            } else {
                snapshot["resync"] = "epoch_changed".into();
            }
        }
        if let Some(t) = &proj.turn {
            let turns = snapshot["turns"].as_array_mut().unwrap();
            if let Some(row) = turns.iter_mut().find(|r| r["anchor"] == t["anchor"]) {
                *row = t.clone();
            } else {
                turns.push(t.clone());
                if turns.len() > 20 {
                    turns.remove(0);
                    snapshot["hasOlder"] = true.into();
                }
            }
        }
    }

    pub(super) fn review_turn(&self, file: &Path, root: &Path, id: Option<&str>) -> Option<Value> {
        let store = self.0.lock().unwrap();
        let session = store.sessions.get(&path_key(file))?;
        if session.root != path_key(root) {
            return None;
        }
        session
            .projection
            .turn
            .as_ref()
            .filter(|t| id.is_none_or(|id| t["id"] == id))
            .cloned()
    }

    pub(super) fn tool(
        &self,
        file: &Path,
        root: &Path,
        call: &str,
    ) -> (Option<Value>, Option<String>) {
        let store = self.0.lock().unwrap();
        let Some(entry) = store
            .sessions
            .get(&path_key(file))
            .filter(|s| s.root == path_key(root))
        else {
            return (None, None);
        };
        let p = &entry.projection;
        let node = p
            .turn
            .as_ref()
            .and_then(|t| t["steps"].as_array())
            .and_then(|steps| steps.iter().find(|s| s["toolCallId"] == call))
            .map(|s| s["node"].clone());
        let output = p
            .outputs
            .iter()
            .rev()
            .find(|(id, _)| id == call)
            .map(|(_, s)| s.clone());
        (node, output)
    }
}

#[cfg(test)]
mod tests;

fn coalesce(patches: Vec<Value>) -> Vec<Value> {
    let mut result: Vec<Value> = Vec::with_capacity(patches.len());
    for patch in patches {
        if patch["op"] == "text.append"
            && let Some(last) = result.last_mut().filter(|l| {
                l["op"] == "text.append"
                    && l["turnId"] == patch["turnId"]
                    && l["ref"] == patch["ref"]
            })
            && let Value::String(text) = &mut last["delta"]
            && let Some(delta) = patch["delta"].as_str()
        {
            text.push_str(delta);
            last["seqTo"] = patch["seq"].clone();
        } else {
            result.push(patch);
        }
    }
    result
}

pub(in crate::mobile) struct Viewer {
    library: Arc<Library>,
    id: u64,
    key: PathBuf,
    wire_key: String,
    seq: u64,
    questions: questions::Cursor,
}
pub(in crate::mobile) enum Next {
    Idle,
    Gone,
    Event(u64, Value),
}
impl Viewer {
    pub(in crate::mobile) fn open(
        library: Arc<Library>,
        id: u64,
        poller: Arc<Poller>,
        response: &Value,
        revision: u64,
    ) -> anyhow::Result<Self> {
        let wire_key = response["sessionKey"].as_str().unwrap().to_owned();
        let key = path_key(Path::new(&wire_key));
        let questions = {
            let scope = library.scope.read().unwrap();
            anyhow::ensure!(scope.revision == revision, "Sharing permissions changed");
            let mut store = library.streams.0.lock().unwrap();
            anyhow::ensure!(
                store.sessions.get(&key).is_some_and(|entry| response["seq"]
                    .as_u64()
                    .is_some_and(|seq| (entry.first_seq..=entry.seq).contains(&seq))),
                "Session is no longer shared"
            );
            store.peers.insert(id, (key.clone(), poller));
            questions::Cursor::new(
                &store.sessions[&key].questions,
                &response["pendingUi"],
                &wire_key,
            )
        };
        Ok(Self {
            library,
            id,
            key,
            wire_key,
            questions,
            seq: response["seq"].as_u64().unwrap(),
        })
    }
    pub(in crate::mobile) fn matches(&self, key: &Value) -> bool {
        key.as_str()
            .is_some_and(|s| path_key(Path::new(s)) == self.key)
    }
    pub(in crate::mobile) fn next(&mut self) -> Next {
        let scope = self.library.scope.read().unwrap();
        let store = self.library.streams.0.lock().unwrap();
        let Some(s) = store.sessions.get(&self.key) else {
            return Next::Gone;
        };
        if !store.peers.contains_key(&self.id) {
            return Next::Gone;
        }
        if s.seq == self.seq && !self.questions.changed(&s.questions) {
            return Next::Idle;
        }
        if !scope.grants.iter().any(|g| g.matches(&s.root) && g.valid()) {
            return Next::Gone;
        }
        if let Some(event) = self.questions.next(&s.questions, &self.wire_key) {
            return Next::Event(scope.revision, event);
        }
        if s.seq == self.seq {
            return Next::Idle;
        }
        let batch = s
            .after(self.seq, BATCH)
            .unwrap_or_else(|| vec![json!({"op":"timeline.reset","seq":s.seq})]);
        self.seq = batch.last().unwrap()["seq"].as_u64().unwrap();
        Next::Event(
            scope.revision,
            json!({"v":1,"k":"evt","m":"turn.patch","p":{"sessionKey":self.wire_key,"patches":coalesce(batch)}}),
        )
    }
}
impl Drop for Viewer {
    fn drop(&mut self) {
        self.library
            .streams
            .0
            .lock()
            .unwrap()
            .peers
            .remove(&self.id);
    }
}

impl Library {
    pub(in crate::mobile) fn capture(&self, chat: &Chat, event: Option<&Event>) {
        let Some(file) = chat.file.as_deref() else {
            return;
        };
        let scope = self.scope.read().unwrap();
        if let Some(paths) = &scope.paths
            && scope.grants.iter().any(|g| g.matches(&chat.root))
            && scope.projects.iter().any(|p| p.path == chat.root)
        {
            self.streams.capture(chat, file, paths, event);
        }
    }
}
