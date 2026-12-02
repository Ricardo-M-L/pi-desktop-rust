//! Dispatch mobile writes on the owning desktop UI thread and acknowledge the worker's reply.
use super::library::Failure;
use crate::{app::App, conversation::Chat, sidebar::path_key};
use eframe::egui;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};

pub(super) const BUSY: Failure = Failure("busy", "The desktop is busy. Retry this message.");
pub(super) const READ_ONLY: Failure = Failure("forbidden", "This device is read-only");
pub(super) type Answer = Result<Value, Failure>;
type Sender = mpsc::Sender<Answer>;

pub(super) struct Target {
    pub root: PathBuf,
    pub file: PathBuf,
    pub title: String,
    pub revision: u64,
    pub history: Option<Box<crate::sessions::Transcript>>,
}

pub(super) struct Send {
    id: String,
    text: String,
    mode: &'static str,
}
impl Send {
    pub(super) fn parse(v: &Value) -> Result<Self, Failure> {
        let bad = Failure("bad_request", "Invalid message parameters");
        let o = v.as_object().ok_or(bad)?;
        if o.keys().any(|k| {
            ![
                "sessionKey",
                "clientMessageId",
                "mode",
                "text",
                "agentPurge",
            ]
            .contains(&k.as_str())
        }) {
            return Err(bad);
        }
        let field = |s: &str| v[s].as_str().filter(|s| !s.is_empty()).ok_or(bad);
        field("sessionKey")?;
        let id = field("clientMessageId")?;
        let text = field("text")?;
        if !(8..=80).contains(&id.encode_utf16().count()) || text.encode_utf16().count() > 100_000 {
            return Err(bad);
        }
        let mode = match field("mode")? {
            "prompt" => "prompt",
            "steer" => "steer",
            "followUp" => "follow_up",
            _ => return Err(bad),
        };
        if let Some(purge) = o.get("agentPurge") {
            let fields = purge.as_object().ok_or(bad)?;
            if fields
                .keys()
                .any(|k| !matches!(k.as_str(), "enabled" | "mode" | "personaId"))
                || !purge["enabled"].is_boolean()
                || fields.get("personaId").is_some_and(|v| !v.is_string())
                || fields
                    .get("mode")
                    .is_some_and(|v| !matches!(v.as_str(), Some("replace" | "append" | "strict")))
            {
                return Err(bad);
            }
            if purge["enabled"] == true {
                return Err(Failure(
                    "not_supported",
                    "Agent Purge is unavailable on this desktop",
                ));
            }
        }
        Ok(Self {
            id: id.into(),
            text: text.into(),
            mode,
        })
    }
}

#[derive(Default)]
struct Waiters {
    result: Option<Answer>,
    waiting: Vec<(Sender, bool, Option<std::sync::Weak<polling::Poller>>)>,
}

impl Waiters {
    fn respond(
        tx: Sender,
        mut result: Answer,
        duplicate: bool,
        wake: Option<std::sync::Weak<polling::Poller>>,
    ) {
        if duplicate && let Ok(v) = &mut result {
            v["duplicate"] = true.into();
        }
        let _ = tx.send(result);
        if let Some(wake) = wake.and_then(|w| w.upgrade()) {
            let _ = wake.notify();
        }
    }
    fn listen(
        &mut self,
        tx: Sender,
        duplicate: bool,
        wake: Option<std::sync::Weak<polling::Poller>>,
    ) {
        if let Some(r) = &self.result {
            Self::respond(tx, r.clone(), duplicate, wake);
        } else {
            self.waiting
                .retain(|(_, _, w)| w.as_ref().is_none_or(|w| w.strong_count() > 0));
            self.waiting.push((tx, duplicate, wake));
        }
    }
    fn finish(&mut self, r: Answer) {
        if self.result.is_some() {
            return;
        }
        for (tx, dup, wake) in self.waiting.drain(..) {
            Self::respond(tx, r.clone(), dup, wake);
        }
        self.result = Some(r);
    }
}

// If a chat is closed, a queued command is discarded, or its worker dies, release all callers.
pub(crate) struct Receipt(Arc<Mutex<Waiters>>);
impl Receipt {
    pub(crate) fn worker(self, response: &Value) {
        let result = if response["success"] == true {
            Ok(json!({"accepted":true}))
        } else {
            Err(Failure("internal", "Pi rejected the message"))
        };
        self.0.lock().unwrap().finish(result);
    }
    pub(crate) fn aborted(self, restored: Vec<String>) {
        self.0
            .lock()
            .unwrap()
            .finish(Ok(json!({"aborted":true,"restored":restored})));
    }
    pub(crate) fn dequeued(self, restored: Value) {
        let result = if restored
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string))
        {
            Ok(json!({"restored":restored}))
        } else {
            Err(Failure("internal", "Pi could not edit the message queue"))
        };
        self.0.lock().unwrap().finish(result);
    }
    pub(crate) fn renamed(self, title: &str, success: bool) {
        let result = if success {
            Ok(json!({"title":title}))
        } else {
            Err(Failure("internal", "Could not rename the session"))
        };
        self.0.lock().unwrap().finish(result);
    }
    pub(crate) fn navigated(self, navigation: Navigation, response: &Value) {
        let data = &response["data"];
        let result = if response["success"] != true {
            match response["error"].as_str().unwrap_or("") {
                e if e.contains("Stop the active turn") => Err(BUSY),
                e if e.contains("entry was not found") => {
                    Err(Failure("not_found", "Session entry not found"))
                }
                _ => Err(Failure("internal", "Pi could not change branches")),
            }
        } else if data["cancelled"] == true || data["aborted"] == true {
            Err(Failure("conflict", "Branch navigation was cancelled"))
        } else {
            let mut value = json!({});
            if matches!(navigation, Navigation::Rewind)
                && let Some(text) = data["editorText"].as_str().filter(|text| !text.is_empty())
            {
                value["editorText"] = text.into();
            }
            Ok(value)
        };
        self.0.lock().unwrap().finish(result);
    }
    pub(crate) fn configured(self, result: Value) {
        self.0.lock().unwrap().finish(Ok(result));
    }
    pub(crate) fn invalid_setting(self) {
        self.fail(Failure(
            "bad_request",
            "Pi did not apply the session setting",
        ));
    }
    fn fail(self, error: Failure) {
        self.0.lock().unwrap().finish(Err(error));
    }
}
impl Drop for Receipt {
    fn drop(&mut self) {
        self.0.lock().unwrap().finish(Err(BUSY));
    }
}

pub(crate) enum Selection {
    Model { provider: String, id: String },
    Thinking(String),
}

impl Selection {
    pub(crate) fn command(&self) -> Value {
        match self {
            Self::Model { provider, id } => {
                json!({"type":"set_model","provider":provider,"modelId":id})
            }
            Self::Thinking(level) => json!({"type":"set_thinking_level","level":level}),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Navigation {
    Rewind,
    Switch,
}

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        "turn.send"
            | "turn.dequeue"
            | "turn.abort"
            | "turn.rewind"
            | "session.switchBranch"
            | "session.create"
            | "session.fork"
            | "session.rename"
            | "ui.respond"
            | "ui.cancel"
            | "capability.set"
            | "settings.cacheWarming.set"
            | "model.set"
            | "thinking.set"
    )
}

pub(super) enum Operation {
    Send(Send),
    Capability(String, bool),
    Dialog(String, Value),
    Configure(Selection),
    Abort,
    Dequeue(Option<u64>),
    Navigate(Navigation, String),
    Fork(Box<super::library::fork::Prepared>),
    Rename(super::library::rename::Rename),
}
impl Operation {
    pub(super) fn dialog(method: &str, params: &Value) -> Result<(String, Value), Failure> {
        let bad = Failure("bad_request", "Invalid dialog response");
        let obj = params.as_object().ok_or(bad)?;
        let id = params["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(bad)?
            .to_owned();
        if method == "ui.cancel" {
            return if obj.len() == 1 {
                Ok((id, json!({"cancelled":true})))
            } else {
                Err(bad)
            };
        }
        if obj.len() != 2 {
            return Err(bad);
        }
        if let Some(text) = params["value"].as_str() {
            return Ok((id, json!({"value":text})));
        }
        if let Some(on) = params["confirmed"].as_bool() {
            return Ok((id, json!({"confirmed":on})));
        }
        if params["cancelled"] == true {
            return Ok((id, json!({"cancelled":true})));
        }
        if let Some(result) = obj.get("result") {
            return Ok((id, json!({"result":result})));
        }
        Err(bad)
    }
    pub(super) fn parse(method: &str, params: &Value) -> Result<(PathBuf, Self), Failure> {
        let bad = Failure("bad_request", "Invalid method parameters");
        let key = params["sessionKey"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(bad)?;
        let op = match method {
            "turn.send" => Self::Send(Send::parse(params)?),
            "capability.set" if params.as_object().is_some_and(|o| o.len() == 3) => {
                let id = params["id"]
                    .as_str()
                    .filter(|s| crate::capabilities::IDS.contains(s))
                    .ok_or(bad)?;
                Self::Capability(id.into(), params["on"].as_bool().ok_or(bad)?)
            }
            "model.set" if params.as_object().is_some_and(|o| o.len() == 2) => {
                let model = params["modelId"].as_str().ok_or(bad)?;
                let (provider, id) = model.split_once('/').unwrap_or(("anthropic", model));
                if provider.trim().is_empty() || id.trim().is_empty() {
                    return Err(bad);
                }
                Self::Configure(Selection::Model {
                    provider: provider.into(),
                    id: id.into(),
                })
            }
            "thinking.set" if params.as_object().is_some_and(|o| o.len() == 2) => {
                let level = params["level"].as_str().ok_or(bad)?;
                if !super::library::THINKING_LEVELS.contains(&level) {
                    return Err(bad);
                }
                Self::Configure(Selection::Thinking(level.into()))
            }
            "turn.rewind" | "session.switchBranch"
                if params.as_object().is_some_and(|o| o.len() == 2) =>
            {
                let (kind, field) = if method == "turn.rewind" {
                    (Navigation::Rewind, "anchor")
                } else {
                    (Navigation::Switch, "leafId")
                };
                let entry = params[field]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(bad)?;
                Self::Navigate(kind, entry.into())
            }
            "turn.dequeue"
                if params.as_object().is_some_and(|o| {
                    o.keys()
                        .all(|k| matches!(k.as_str(), "sessionKey" | "index"))
                }) =>
            {
                let index = params
                    .get("index")
                    .map(|v| {
                        v.as_u64()
                            .or_else(|| {
                                v.as_f64()
                                    .filter(|n| *n >= 0. && n.fract() == 0.)
                                    .map(|n| n as u64)
                            })
                            .ok_or(bad)
                    })
                    .transpose()?;
                Self::Dequeue(index)
            }
            "turn.abort" if params.as_object().is_some_and(|o| o.len() == 1) => Self::Abort,
            _ => return Err(bad),
        };
        Ok((key.into(), op))
    }
}
pub(super) enum Command {
    Turn {
        device: String,
        target: Target,
        operation: Operation,
        receipt: Receipt,
    },
    Cache {
        device: String,
        mode: String,
        reply: Sender,
    },
    Create {
        device: String,
        params: Value,
        revision: u64,
        reply: Sender,
    },
}
type Key = (String, PathBuf, String);
pub(super) struct Dispatcher {
    queue: mpsc::SyncSender<Command>,
    recent: VecDeque<(Key, Arc<Mutex<Waiters>>)>,
}
impl Dispatcher {
    pub fn new() -> (Self, mpsc::Receiver<Command>) {
        let (queue, rx) = mpsc::sync_channel(16);
        (
            Self {
                queue,
                recent: Default::default(),
            },
            rx,
        )
    }
    pub fn cache(&self, device: &str, args: &Value) -> Result<mpsc::Receiver<Answer>, Failure> {
        let bad = Failure("bad_request", "Invalid cache warming mode");
        if !args.as_object().is_some_and(|o| o.len() == 1) {
            return Err(bad);
        }
        let mode = args["mode"]
            .as_str()
            .filter(|s| matches!(*s, "off" | "streaming" | "idle"))
            .ok_or(bad)?;
        let (reply, rx) = mpsc::channel();
        self.queue
            .try_send(Command::Cache {
                device: device.into(),
                mode: mode.into(),
                reply,
            })
            .map_err(|_| BUSY)?;
        Ok(rx)
    }
    pub fn create(
        &self,
        device: &str,
        params: Value,
        revision: u64,
    ) -> Result<mpsc::Receiver<Answer>, Failure> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .try_send(Command::Create {
                device: device.into(),
                params,
                revision,
                reply,
            })
            .map_err(|_| BUSY)?;
        Ok(rx)
    }
    pub fn post(
        &mut self,
        device: &str,
        target: Target,
        operation: Operation,
        wake: Option<std::sync::Weak<polling::Poller>>,
    ) -> Result<mpsc::Receiver<Answer>, Failure> {
        let key = match &operation {
            Operation::Send(message) => Some((
                device.to_owned(),
                path_key(&target.file),
                message.id.clone(),
            )),
            Operation::Abort
            | Operation::Dialog(..)
            | Operation::Capability(..)
            | Operation::Configure(_)
            | Operation::Dequeue(_)
            | Operation::Navigate(..)
            | Operation::Fork(_)
            | Operation::Rename(_) => None,
        };
        let (tx, rx) = mpsc::channel();
        if let Some(i) = key
            .as_ref()
            .and_then(|key| self.recent.iter().position(|(k, _)| k == key))
        {
            let mut prior = self.recent[i].1.lock().unwrap();
            if !matches!(prior.result, Some(Err(_))) {
                prior.listen(tx, true, wake);
                return Ok(rx);
            }
            drop(prior);
            self.recent.remove(i);
        }
        if key.is_some() && self.recent.len() >= 500 {
            let i = self
                .recent
                .iter()
                .position(|(_, w)| w.lock().unwrap().result.is_some())
                .ok_or(BUSY)?;
            self.recent.remove(i);
        }
        let entry = Arc::new(Mutex::new(Waiters::default()));
        entry.lock().unwrap().listen(tx, false, wake);
        self.queue
            .try_send(Command::Turn {
                device: device.into(),
                target,
                operation,
                receipt: Receipt(entry.clone()),
            })
            .map_err(|_| BUSY)?;
        if let Some(key) = key {
            self.recent.push_back((key, entry));
        }
        Ok(rx)
    }
}

impl App {
    pub(crate) fn mobile_commands(&mut self, ctx: &egui::Context) {
        if self
            .preferences
            .mobile
            .library
            .sandbox_name_changed
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            self.refresh_project_groups();
        }
        while let Some(command) = self
            .preferences
            .mobile
            .server
            .as_ref()
            .and_then(|s| s.commands.try_recv().ok())
        {
            let page = &self.preferences.mobile;
            let (device, mut target, operation, receipt) = match command {
                Command::Cache {
                    device,
                    mode,
                    reply,
                } => {
                    let result = if page.server.as_ref().is_some_and(|s| s.operator(&device)) {
                        crate::storage::pi_settings::edit(&self.paths.settings(), |settings| {
                            settings.insert("cacheWarming".into(), mode.clone().into());
                            Ok(())
                        })
                        .map(|_| {
                            for chat in &mut self.chats {
                                if chat.worker.is_some() {
                                    chat.reload_models_when_idle = true;
                                }
                            }
                            self.preferences.pi_tools.invalidate_global();
                            json!({"mode":mode})
                        })
                        .map_err(|_| Failure("internal", "Could not save Pi settings"))
                    } else {
                        Err(READ_ONLY)
                    };
                    let _ = reply.send(result);
                    continue;
                }
                Command::Create {
                    device,
                    params,
                    revision,
                    reply,
                } => {
                    let result = if page
                        .server
                        .as_ref()
                        .is_some_and(|server| server.operator(&device))
                    {
                        page.library
                            .create_session(&params, revision, &mut self.config)
                    } else {
                        Err(READ_ONLY)
                    };
                    let _ = reply.send(result);
                    continue;
                }
                Command::Turn {
                    device,
                    target,
                    operation,
                    receipt,
                } => (device, target, operation, receipt),
            };
            if !page
                .server
                .as_ref()
                .is_some_and(|server| server.operator(&device))
            {
                receipt.fail(READ_ONLY);
                continue;
            }
            if let Err(e) = page.library.check_target(&target) {
                receipt.fail(e);
                continue;
            }
            let file = path_key(&target.file);
            let root = path_key(&target.root);
            let existing = self.chats.iter().position(|c| {
                c.file.as_deref().is_some_and(|p| path_key(p) == file)
                    && path_key(&c.root) == root
                    && c.preview_parent.is_none()
            });
            if let Operation::Dialog(id, reply) = operation {
                let result = if let Some(i) = existing
                    && let Some(d) = self.chats[i].dialog.iter().find(|d| d.req["id"] == id)
                {
                    let valid = reply["cancelled"] == true
                        || match d.req["method"].as_str() {
                            Some("confirm") => reply["confirmed"].is_boolean(),
                            Some("input" | "editor") => reply["value"].is_string(),
                            Some("select") => {
                                reply["value"].is_string()
                                    && d.req["options"]
                                        .as_array()
                                        .is_some_and(|rows| rows.contains(&reply["value"]))
                            }
                            Some("custom") => pi_remote_protocol::questionnaire::accepts(&d.req, &reply["result"])
                                || pi_remote_protocol::image_review::accepts(&d.req, &reply["result"]),
                            _ => false,
                        };
                    if valid {
                        self.answer_extension_dialog(i, &id, reply, "remote")
                            .map_err(|_| Failure("busy", "Could not deliver the response"))
                    } else {
                        Err(Failure(
                            "bad_request",
                            "Response does not match the question",
                        ))
                    }
                } else {
                    Ok(false)
                };
                receipt
                    .0
                    .lock()
                    .unwrap()
                    .finish(result.map(|accepted| json!({"accepted":accepted})));
                continue;
            }
            if let Operation::Capability(id, on) = operation {
                let result = self
                    .set_capability(existing, Some(&target.file), &id, on)
                    .map_err(|_| Failure("internal", "Could not apply session capability"));
                receipt.0.lock().unwrap().finish(result);
                continue;
            }
            if let Operation::Rename(rename) = operation {
                if let Some(i) = existing
                    && self.chats[i].worker.is_some()
                {
                    if self.chats[i].navigating() {
                        receipt.fail(BUSY);
                    } else {
                        self.chats[i].mobile_rename(rename.title, receipt);
                    }
                } else {
                    let result = page.library.rename_without_worker(&target, &rename);
                    if result.is_ok() {
                        if let Some(i) = existing {
                            self.chats[i].title = rename.title;
                        }
                        self.session_index_changed(&target.root);
                    }
                    receipt.0.lock().unwrap().finish(result);
                }
                continue;
            }
            if let Operation::Fork(fork) = operation {
                let answer =
                    if existing.is_some_and(|i| self.chats[i].busy || self.chats[i].navigating()) {
                        Err(BUSY)
                    } else {
                        page.library.publish_fork(&target, *fork, &mut self.config)
                    };
                receipt.0.lock().unwrap().finish(answer);
                continue;
            }
            match &operation {
                Operation::Fork(_)
                | Operation::Dialog(..)
                | Operation::Capability(..)
                | Operation::Rename(_) => {
                    unreachable!()
                }
                Operation::Dequeue(index) => {
                    if let Some(chat) = existing {
                        self.chats[chat].mobile_dequeue(*index, receipt);
                    } else {
                        receipt.dequeued(json!([]));
                    }
                    continue;
                }
                Operation::Abort => {
                    if let Some(index) = existing {
                        self.chats[index].mobile_abort(receipt);
                    } else {
                        receipt.aborted(Vec::new());
                    }
                    continue;
                }
                Operation::Navigate(kind, entry) => {
                    if existing.is_some_and(|i| self.chats[i].busy || self.chats[i].navigating()) {
                        receipt.fail(BUSY);
                        continue;
                    }
                    if matches!(kind, Navigation::Rewind) && entry.starts_with("live:") {
                        receipt.fail(Failure("conflict", "Message has not been saved yet"));
                        continue;
                    }
                    if !target.file.is_file() {
                        receipt.fail(Failure("not_found", "Session entry not found"));
                        continue;
                    }
                }
                Operation::Send(_) | Operation::Configure(_) => {
                    if let Err(error) = page.library.materialize(&target) {
                        receipt.fail(error);
                        continue;
                    }
                }
            }
            let index = if let Some(index) = existing {
                index
            } else {
                let Some(history) = target.history.take() else {
                    // The user closed this chat after the network thread checked it.
                    receipt.fail(BUSY);
                    continue;
                };
                let mut chat = Chat::new(target.root, Some(target.file), target.title);
                chat.history = *history;
                self.chats.push(chat);
                self.chats.len() - 1
            };
            let result = match operation {
                Operation::Configure(selection) => self.make_room(index).and_then(|_| {
                    self.chats[index].mobile_configure(&self.paths, ctx, selection, receipt)
                }),
                Operation::Send(message) => self.prepare_prompt(index).and_then(|canvas| {
                    self.chats[index].mobile_send(
                        &self.paths,
                        ctx,
                        message.mode,
                        message.text,
                        canvas,
                        receipt,
                    )
                }),
                Operation::Navigate(kind, entry) => self.make_room(index).and_then(|_| {
                    self.chats[index].mobile_navigate(&self.paths, ctx, kind, entry, receipt)
                }),
                Operation::Abort
                | Operation::Dequeue(_)
                | Operation::Fork(_)
                | Operation::Dialog(..)
                | Operation::Capability(..)
                | Operation::Rename(_) => unreachable!(),
            };
            if result.is_err() && existing.is_none() && self.chats[index].worker.is_none() {
                self.chats.pop();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Value {
        json!({"sessionKey":"/history/a", "clientMessageId":"repeat-123","mode":"prompt","text":"hello"})
    }
    fn post(dispatch: &mut Dispatcher, device: &str, file: &str) -> mpsc::Receiver<Answer> {
        let target = Target {
            root: "/project".into(),
            file: file.into(),
            revision: 0,
            title: String::new(),
            history: None,
        };
        dispatch
            .post(
                device,
                target,
                Operation::Send(Send::parse(&payload()).ok().unwrap()),
                None,
            )
            .ok()
            .unwrap()
    }
    #[test]
    fn selection_validates_session_keys_parameters_and_nested_model_ids() {
        let parse = |m, p| Operation::parse(m, &p);
        for (raw, expected_provider, expected_id) in [
            ("vendor/family/model", "vendor", "family/model"),
            ("solo", "anthropic", "solo"),
        ] {
            let Ok((_, Operation::Configure(selection))) =
                parse("model.set", json!({"sessionKey":"session","modelId":raw}))
            else {
                panic!("valid model rejected")
            };
            assert_eq!(
                selection.command(),
                json!({"type":"set_model","provider":expected_provider,"modelId":expected_id})
            );
        }
        for args in [
            json!({"sessionKey":"","modelId":"id"}),
            json!({"sessionKey":"key","modelId":"/model"}),
            json!({"sessionKey":"key","modelId":"vendor/"}),
            json!({"sessionKey":"key","modelId":"id","other":1}),
        ] {
            assert!(parse("model.set", args).is_err());
        }
        assert!(parse("thinking.set", json!({"sessionKey":"key","level":"turbo"})).is_err());
    }
    #[test]
    fn a_retry_waits_for_the_worker_and_keeps_session_and_device_scope() {
        let (mut dispatch, commands) = Dispatcher::new();
        let first = post(&mut dispatch, "phone", "/history/a");
        let duplicate = post(&mut dispatch, "phone", "/history/a");
        let other_device = post(&mut dispatch, "tablet", "/history/a");
        let other_session = post(&mut dispatch, "phone", "/history/b");
        assert!(matches!(
            duplicate.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        let batch: Vec<_> = commands.try_iter().collect();
        assert_eq!(batch.len(), 3);
        for c in batch {
            let Command::Turn { receipt, .. } = c else {
                panic!("expected turn")
            };
            receipt.worker(&json!({"success":true}));
        }
        for rx in [first, other_device, other_session] {
            assert_eq!(rx.recv().unwrap().ok().unwrap(), json!({"accepted":true}));
        }
        assert_eq!(duplicate.recv().unwrap().ok().unwrap()["duplicate"], true);
        let repeat = post(&mut dispatch, "phone", "/history/a");
        assert_eq!(repeat.recv().unwrap().ok().unwrap()["duplicate"], true);
        assert!(commands.try_recv().is_err());
    }
    #[test]
    fn a_closed_worker_releases_all_waiters_and_allows_an_identical_retry() {
        let (mut dispatch, commands) = Dispatcher::new();
        let first = post(&mut dispatch, "phone", "/history/a");
        let duplicate = post(&mut dispatch, "phone", "/history/a");
        drop(commands.recv().unwrap());
        for rx in [first, duplicate] {
            assert_eq!(rx.recv().unwrap().err().unwrap().0, "busy");
        }
        let retry = post(&mut dispatch, "phone", "/history/a");
        let Command::Turn { receipt, .. } = commands.recv().unwrap() else {
            panic!("expected turn")
        };
        receipt.worker(&json!({"success":true}));
        assert_eq!(
            retry.recv().unwrap().ok().unwrap(),
            json!({"accepted":true})
        );
    }
    #[test]
    fn dequeue_accepts_an_optional_whole_index_and_rejects_malformed_requests() {
        let parse = |params: Value| Operation::parse("turn.dequeue", &params).map(|(_, op)| op);
        assert!(matches!(
            parse(json!({"sessionKey":"chat"})),
            Ok(Operation::Dequeue(None))
        ));
        for index in [json!(0), json!(1.0), json!(u64::MAX)] {
            assert!(matches!(
                parse(json!({"sessionKey":"chat", "index":index})),
                Ok(Operation::Dequeue(Some(_)))
            ));
        }
        for params in [
            json!({"sessionKey":""}),
            json!({"index":1}),
            json!({"sessionKey":"chat","index":null}),
            json!({"sessionKey":"chat","index":-1}),
            json!({"sessionKey":"chat","index":0.25}),
            json!({"sessionKey":"chat","index":"1"}),
            json!({"sessionKey":"chat","extra":true}),
        ] {
            assert_eq!(parse(params).err().unwrap().0, "bad_request");
        }
    }

    #[test]
    fn text_limits_follow_utf16_and_disabled_purge_accepts_valid_settings() {
        let mut p = payload();
        p["agentPurge"] = json!({"enabled":false,"mode":"strict","personaId":"test"});
        p["text"] = "🚀".repeat(50_000).into();
        assert!(Send::parse(&p).is_ok());
        p["text"] = "🚀".repeat(50_001).into();
        assert!(Send::parse(&p).is_err());
        p["text"] = "hello".into();
        p["agentPurge"]["mode"] = "unknown".into();
        assert_eq!(Send::parse(&p).err().unwrap().0, "bad_request");
        p["agentPurge"] = json!({"enabled":true});
        assert_eq!(Send::parse(&p).err().unwrap().0, "not_supported");
    }
}
