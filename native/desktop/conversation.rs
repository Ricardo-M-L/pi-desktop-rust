mod mobile;
mod draft_turn;
use crate::{
    rpc::{Event, Worker},
    sessions::{Row, Transcript, message_text},
    storage::Paths,
};
use anyhow::{Result, bail};
use eframe::egui;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    time::Instant,
};

pub struct Dialog {
    pub req: Value,
    pub input: String,
    pub form: Option<crate::questionnaire::Form>,
    pub review: Option<crate::image_review::Review>,
    pub deferred: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum Welcome {
    Temporary,
    Project,
}

pub struct Chat {
    pub(crate) home: Option<Welcome>,
    pub root: PathBuf,
    pub file: Option<PathBuf>,
    pub title: String,
    pub history: Transcript,
    pub tail: Vec<Row>,
    pub partial: String,
    pub notifications: crate::notifications::Tracker,
    pub thought: String,
    pub retry: Option<crate::reply_status::Retry>,
    pub subagents: crate::sidebar::live::Activity,
    pub preview_parent: Option<PathBuf>,
    pub executing: HashMap<String, String>,
    pub(crate) background_jobs: crate::background_jobs::Jobs,
    pub(crate) todos: crate::adapters::widgets::Widgets,
    pub draft: String,
    pub attachments: Vec<PathBuf>,
    pub(crate) inline: crate::inline_attachments::Inline,
    pub(crate) pending_images: Vec<crate::clipboard::Pending>,
    pub(crate) browser_shares: VecDeque<crate::browser::share::Pending>,
    pub(crate) draft_caps: crate::capabilities::Active,
    pub busy: bool,
    pub reload_models_when_idle: bool,
    pub(crate) adapter_reload: Option<(String, std::sync::mpsc::Sender<Result<(), String>>)>,
    pub worker: Option<Worker>,
    pub model: String,
    pub provider: String,
    pub thinking: String,
    pub models: Vec<(String, String)>,
    pub levels: Vec<String>,
    pub stats: Value,
    pub context: Value,
    pub(crate) preview_reply: Option<(String, std::sync::mpsc::Sender<Result<crate::context_view::Preview>>)>,
    pub(crate) run_metrics: crate::context_view::RunMetrics,
    pub resources: Value,
    pub(crate) pi_settings: crate::preferences::LivePiSettings,
    pub tools: Value,
    pub leaf: Option<Option<String>>,
    pub timeline: crate::timeline::View,
    pub timeline_start: usize,
    pub tree_preview: Option<String>,
    pub tree_users_only: bool,
    pub context_requested: bool,
    pub dialog: VecDeque<Dialog>,
    pub error: String,
    pub notice: String,
    pub refresh: bool,
    pub review_changed: bool,
    pub(crate) review_send: Option<crate::review::actions::Submission>,
    pub(crate) review_send_failed: bool,
    pub load_file: bool,
    pub generation: u64,
    pub commands: Vec<String>,
    pub widget: HashMap<String, String>,
    pub(crate) status: crate::adapters::status::Messages,
    pub revision: u64,
    pub search: String,
    pub sent: Vec<String>,
    pub queued: Vec<String>,
    pub steering_count: usize,
    pub last_foreground: Instant,
    pub last_idle: Instant,
    pub history_input: Option<(usize, String)>,
    pub(crate) saved_navigation: Option<String>,
    pub(crate) fork_origin: Option<Box<Chat>>,
    pub(crate) draft_choice: draft_turn::Choice,
    first_turn: Option<draft_turn::FirstTurn>,
    pending: HashMap<String, Value>,
    mobile_sends: HashMap<String, mobile::Pending>,
}
impl Chat {
    pub(crate) fn project_draft(root: PathBuf) -> Self {
        Self::new(root, None, String::new())
    }

    pub(crate) fn display_title(&self, lang: crate::app::Lang) -> &str {
        if self.title.is_empty() {
            crate::navigation::tr(lang, "sidebar.newSessionDraft")
        } else {
            &self.title
        }
    }

    pub(crate) fn welcome(&self) -> Option<Welcome> {
        self.home.filter(|_| self.preview_parent.is_none() && !self.busy && self.tail.is_empty()
            && self.history.active.is_empty() && self.error.is_empty())
    }

    pub fn new(root: PathBuf, file: Option<PathBuf>, title: String) -> Self {
        Self {
            home: None,
            root,
            file,
            title,
            history: Transcript::default(),
            tail: vec![],
            partial: String::new(),
            notifications: Default::default(),
            thought: String::new(),
            retry: None,
            executing: HashMap::new(),
            background_jobs: Default::default(),
            todos: Default::default(),
            subagents: Default::default(),
            preview_parent: None,
            draft: String::new(),
            attachments: vec![],
            inline: Default::default(),
            pending_images: vec![],
            browser_shares: VecDeque::new(),
            draft_caps: Default::default(),
            busy: false,
            reload_models_when_idle: false,
            adapter_reload: None,
            worker: None,
            model: String::new(),
            provider: String::new(),
            thinking: String::new(),
            models: vec![],
            levels: vec![],
            stats: Value::Null,
            context: Value::Null,
            preview_reply: None,
            run_metrics: Default::default(),
            resources: Value::Null,
            pi_settings: Default::default(),
            tools: Value::Null,
            leaf: None,
            timeline: Default::default(),
            timeline_start: 0,
            tree_preview: None,
            tree_users_only: false,
            context_requested: false,
            dialog: VecDeque::new(),
            error: String::new(),
            notice: String::new(),
            refresh: false,
            review_changed: false,
            review_send: None,
            review_send_failed: false,
            load_file: false,
            generation: 0,
            commands: vec![],
            widget: HashMap::new(),
            status: Default::default(),
            revision: 0,
            search: String::new(),
            sent: vec![],
            queued: vec![],
            steering_count: 0,
            last_foreground: Instant::now(),
            last_idle: Instant::now(),
            history_input: None,
            saved_navigation: None,
            fork_origin: None,
            draft_choice: Default::default(),
            first_turn: None,
            pending: HashMap::new(),
            mobile_sends: HashMap::new(),
        }
    }
    fn bind(&mut self, paths: &Paths, ctx: &egui::Context) -> Result<()> {
        anyhow::ensure!(
            self.preview_parent.is_none(),
            "Subagent session previews are read-only"
        );
        if self.worker.is_none() {
            if self.home == Some(Welcome::Temporary) {
                std::fs::create_dir_all(&self.root)?;
            }
            let mut w = Worker::start(
                &self.root,
                paths,
                self.file.as_deref().filter(|p| p.is_file()),
                ctx,
            )?;
            for command in [
                json!({"type":"get_state"}),
                json!({"type":"get_commands"}),
                crate::rpc::available_models(),
                json!({"type":"get_available_thinking_levels"}),
            ] {
                let id = w.send(command)?;
                self.pending.insert(id, Value::Null);
            }
            if let Some(entry) = &self.saved_navigation {
                let id = w.send(json!({"type":"desktop_navigate","entryId":entry}))?;
                self.pending
                    .insert(id, json!({"entryId":entry,"restore":true}));
            }
            self.worker = Some(w);
        }
        Ok(())
    }
    pub(crate) fn navigating(&self) -> bool {
        self.pending.values().any(|r| r["navigation"] == true)
    }

    pub fn command(&mut self, v: Value, paths: &Paths, ctx: &egui::Context) -> Result<()> {
        if self.first_turn.is_some() {
            if v["type"] == "abort" {
                let turn = self.first_turn.take().unwrap();
                self.restore_prompt(&turn.original);
                self.busy = false;
            } else {
                bail!("Waiting for the first message’s model selection");
            }
        }
        if self.navigating()
            && matches!(
                v["type"].as_str(),
                Some(
                    "desktop_navigate"
                        | "fork"
                        | "clone"
                        | "switch_session"
                        | "new_session"
                        | "desktop_invoke_extension"
                        | "prompt"
                        | "follow_up"
                        | "steer"
                        | "abort"
                        | "clear_queue"
                )
            )
        {
            bail!("A session change is already in progress");
        }
        if v["type"] == "abort" {
            self.restore_queue()?;
        }
        self.bind(paths, ctx)?;
        self.last_idle = Instant::now();
        let context = match v["type"].as_str() {
            Some("set_session_name") => json!({"name":v["name"]}),
            Some("desktop_navigate" | "fork" | "clone" | "switch_session" | "new_session") => {
                json!({"navigation":true,"entryId":v["entryId"],"draft":self.draft})
            }
            Some("prompt" | "steer" | "follow_up" | "desktop_invoke_extension") => {
                json!({"text":self.draft,"files":self.attachments,"inline":self.inline.positions(&self.draft)})
            }
            _ => Value::Null,
        };
        let id = self.worker.as_mut().unwrap().send(v)?;
        self.pending.insert(id, context);
        Ok(())
    }
    pub fn tool_result(&self, id: &str) -> Option<&Row> {
        if id.is_empty() {
            return None;
        }
        self.tail
            .iter()
            .rev()
            .find(|r| r.tool_id == id)
            .or_else(|| self.history.results.get(id).map(|&i| &self.history.rows[i]))
    }
    pub(crate) fn send_status_command(&mut self, command: &str, caps: crate::capabilities::Active) -> Result<()> {
        anyhow::ensure!(self.file.is_some() && self.preview_parent.is_none() && !self.navigating(), "Session is not ready for commands");
        let Some(worker) = self.worker.as_mut() else { return Ok(()) };
        worker.sync_capabilities(caps)?;
        let id = worker.send(json!({"type":"prompt","message":command,"streamingBehavior":"steer"}))?;
        self.pending.insert(id,json!({"statusAction":true}));
        Ok(())
    }
    pub fn can_evict(&self) -> bool {
        self.worker.is_some()
            && !self.busy
            && self.dialog.is_empty()
            && self.queued.is_empty()
            && self.pending.is_empty()
            && self.mobile_sends.is_empty()
            && !self.background_jobs.running()
    }
    pub(crate) fn stop_for_runtime_change(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.as_mut() {
            worker.stop_and_wait()?;
        }
        self.evict();
        self.models.clear();
        self.commands.clear();
        self.context = Value::Null;
        self.resources = Value::Null;
        self.tools = Value::Null;
        self.dialog.clear();
        self.levels.clear();
        Ok(())
    }
    pub fn evict(&mut self) {
        self.status.clear();
        self.widget.clear();
        self.todos.restore(&self.history, false);
        self.background_jobs.settle();
        if let Some(turn) = self.first_turn.take() { self.restore_prompt(&turn.original); self.busy = false; }
        self.pending.clear();
        self.mobile_sends.clear();
        self.dialog.clear();
        self.adapter_reload.take();
        self.preview_reply = None;
        self.worker.take();
        self.pi_settings = Default::default();
        self.context_requested = false;
    }
    pub fn restore_queue(&mut self) -> Result<()> {
        let Some(worker) = self.worker.as_mut() else {
            return Ok(());
        };
        // Each request drains only messages still queued at that point. A stop must
        // also drain messages submitted after an earlier restore request.
        let id = worker.send(json!({"type":"clear_queue"}))?;
        self.pending.insert(id, Value::Null);
        Ok(())
    }

    fn prepend_queued(&mut self, queued: &[String]) {
        if !queued.is_empty() {
            let draft = self.draft.trim();
            self.draft = queued
                .iter()
                .map(String::as_str)
                .chain((!draft.is_empty()).then_some(draft))
                .collect::<Vec<_>>()
                .join("\n");
            self.history_input = None;
        }
    }
    pub fn history_step(&mut self, older: bool) {
        if self.sent.is_empty() {
            return;
        }
        let (index, scratch) = self
            .history_input
            .take()
            .unwrap_or_else(|| (self.sent.len(), self.draft.clone()));
        let pos = if older {
            index.saturating_sub(1)
        } else {
            (index + 1).min(self.sent.len())
        };
        if pos == self.sent.len() {
            self.draft = scratch;
        } else {
            self.draft = self.sent[pos].clone();
            self.history_input = Some((pos, scratch));
        }
    }
    pub(crate) fn composer_payload(&mut self, paths: &Paths) -> Result<String> {
        self.finish_pastes(true)?;
        let runtime = if self.attachments.is_empty() {
            None
        } else {
            crate::wsl::Runtime::current(paths)?
        };
        let mut text = self.inline.worker_payload(&self.draft, runtime.as_ref())?;
        for (index, path) in self.attachments.iter().enumerate() {
            let staged_clipboard = path.parent()
                == Some(paths.desktop.join("clipboard-images").as_path())
                && path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("pi-clipboard-"));
            if staged_clipboard {
                anyhow::ensure!(
                    path.is_file(),
                    "Clipboard attachment is unavailable: {}",
                    path.display()
                );
            }
            if index < self.inline.count() {
                continue;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            let reference = if staged_clipboard {
                path.as_path()
            } else {
                path.strip_prefix(&self.root).unwrap_or(path)
            };
            let guest = runtime
                .as_ref()
                .map(|r| r.attachment_path(reference))
                .transpose()?;
            let reference = guest.as_deref().unwrap_or(reference);
            if staged_clipboard {
                text.push_str(&reference.to_string_lossy());
            } else {
                text.push_str(&crate::files::reference(
                    reference,
                    None,
                ));
            }
        }
        Ok(text)
    }
    pub fn prompt(
        &mut self,
        paths: &Paths,
        ctx: &egui::Context,
        follow_up: bool,
        caps: crate::capabilities::Active,
    ) -> Result<()> {
        anyhow::ensure!(self.first_turn.is_none(), "Waiting for the first message’s model selection");
        let text = self.composer_payload(paths)?;
        if text.is_empty() && self.attachments.is_empty() {
            return Ok(());
        }
        // The worker reads referenced files itself, including clipboard images.
        let original = json!({
            "text": self.draft,
            "files": self.attachments,
            "inline": self.inline.positions(&self.draft),
        });
        self.submit_text(paths, ctx, text, original, follow_up, caps)?;
        self.draft.clear();
        self.attachments.clear();
        self.inline.reset();
        Ok(())
    }

    pub(crate) fn submit_text(
        &mut self,
        paths: &Paths,
        ctx: &egui::Context,
        text: String,
        original: Value,
        follow_up: bool,
        caps: crate::capabilities::Active,
    ) -> Result<()> {
        anyhow::ensure!(self.first_turn.is_none(), "Waiting for the first message’s model selection");
        anyhow::ensure!(!self.navigating(), "A session change is already in progress");
        let kind = if !self.busy {
            "prompt"
        } else if follow_up {
            "follow_up"
        } else {
            "steer"
        };
        let controls = self.draft_choice.controls();
        self.bind(paths, ctx)?;
        let worker = self.worker.as_mut().unwrap();
        worker.sync_capabilities(caps)?;
        if controls.is_empty() {
            let id = worker.send(json!({"type":kind,"message":text}))?;
            self.pending.insert(id, original);
            self.sent.push(text);
        } else {
            self.first_turn = Some(draft_turn::FirstTurn::start(
                worker, controls, text, original,
            )?);
        }
        self.last_idle = Instant::now();
        self.home = None;
        self.history_input = None;
        self.error.clear();
        self.busy = true;
        self.generation += 1;
        Ok(())
    }

    pub(crate) fn finish_review_send(&mut self) -> Option<crate::review::actions::Submission> {
        let send = self.review_send.as_ref()?;
        if send.accepted {
            return self.review_send.take();
        }
        // First-turn model selection can fail or be cancelled before the prompt gets an ID.
        if !self.first_turn.as_ref().is_some_and(|turn| turn.original["review"] == true)
            && !self.pending.values().any(|request| request["review"] == true)
        {
            self.review_send = None;
            self.review_send_failed = true;
        }
        None
    }
    pub fn pump(
        &mut self,
        tree_tools: Option<&std::collections::HashSet<String>>,
        observe: impl Fn(&Self, &Event),
    ) -> Vec<Value> {
        let mut canvas = Vec::new();
        if let Err(error) = self.finish_pastes(false) {
            self.error = format!("{error:#}");
        }
        let batch: Vec<_> = self
            .worker
            .as_ref()
            .map(|w| w.rx.try_iter().take(128).collect())
            .unwrap_or_default();
        for record in batch {
            observe(self, &record);
            match record {
                Event::Delta { thinking, text } => {
                    if thinking {
                        self.thought.push_str(&text);
                    } else {
                        self.run_metrics.delta(&text);
                        self.partial.push_str(&text);
                    }
                }
                Event::Closed(e) => {
                    self.status.clear();
                    self.widget.clear();
                    self.todos.restore(&self.history, false);
                    self.background_jobs.settle();
                    self.mobile_closed();
                    if let Some((_, sender)) = self.adapter_reload.take() {
                        let _ = sender.send(Err(e.clone()));
                    }
                    canvas.clear();
                    self.subagents.clear();
                    if self.busy {
                        self.notifications.failed(&e);
                    }
                    self.dialog.clear();
                    self.preview_reply = None;
                    self.run_metrics.finish();
                    self.worker.take();
                    self.pi_settings = Default::default();
                    if let Some(turn) = self.first_turn.take() { self.restore_prompt(&turn.original); }
                    let unsent = std::mem::take(&mut self.queued);
                    self.steering_count = 0;
                    self.prepend_queued(&unsent);
                    self.pending.clear();
                    self.busy = false;
                    self.error = e;
                    break;
                }
                Event::Record(v) if v["type"] == "desktop_canvas_request" => canvas.push(v),
                Event::Record(v) if v["type"] == "desktop_canvas_cancel" => {
                    if let Some(id) = v["id"].as_str() {
                        canvas.retain(|call| call["id"] != id);
                        if let Some(worker) = &mut self.worker {
                            worker.canvas_calls.remove(id);
                        }
                    }
                }
                Event::Record(v) => {
                    self.subagents.observe(&v, tree_tools);
                    self.event(v);
                }
            }
        }
        canvas
    }
    fn event(&mut self, v: Value) {
        self.run_metrics.observe(&v);
        self.background_jobs.observe(&v);
        self.todos.observe(&v);
        match v["type"].as_str().unwrap_or("") {
            "response" if v["command"] == "desktop_refresh_adapters" => {
                if let Some(worker) = &mut self.worker
                    && let Err(error) = worker.finish_adapter_sync(&v) {
                    self.notice = error.to_string();
                }
            }
            "response" if v["command"] == "desktop_extension_state" => {
                if let Some(worker) = &mut self.worker { worker.receive_extension_state(&v); }
            }
            "response" if v["command"] == "desktop_background_task" => {}
            "response" if v["command"] == "desktop_pi_settings" => {
                self.pi_settings.receive(v);
            }
            "response" => {
                if self.first_turn.as_ref().is_some_and(|turn| v["id"] == turn.id.as_str()) {
                    let mut turn = self.first_turn.take().unwrap();
                    match turn.confirm(self.worker.as_mut().unwrap(), &v) {
                        Ok(None) => self.first_turn = Some(turn),
                        Ok(Some(id)) => {
                            let applied = std::mem::take(&mut self.draft_choice);
                            if let Some((provider, model)) = applied.model {
                                self.provider = provider;
                                self.model = model;
                            }
                            self.sent.push(turn.text);
                            self.pending.insert(id, turn.original);
                            self.ask_info(false);
                        }
                        Err(error) => {
                            self.restore_prompt(&turn.original);
                            self.busy = false;
                            self.error = error.to_string();
                        }
                    }
                    return;
                }
                if self.adapter_reload.as_ref().is_some_and(|(id, _)| v["id"] == id.as_str()) {
                    let (_, sender) = self.adapter_reload.take().unwrap();
                    let result = if v["success"] == true {
                        Ok(())
                    } else {
                        Err(v["error"].as_str().unwrap_or("Resource reload failed").into())
                    };
                    let _ = sender.send(result);
                }
                if v["command"] == "desktop_context_preview" {
                    if self.preview_reply.as_ref().is_some_and(|(id,_)| v["id"] == id.as_str()) {
                        let (_, reply) = self.preview_reply.take().unwrap();
                        let result = if v["success"] == true {
                            serde::Deserialize::deserialize(&v["data"]).map_err(anyhow::Error::from)
                        } else {
                            Err(anyhow::anyhow!("{}", v["error"].as_str().unwrap_or("Could not read the session context")))
                        };
                        let _ = reply.send(result);
                    }
                    return;
                }
                let from_phone = self.mobile_reply(&v);
                let cmd = v["command"].as_str().unwrap_or("");
                let req = v["id"].as_str().and_then(|id| self.pending.remove(id));
                if v["success"] == true && req.as_ref().is_some_and(|req| req["review"] == true)
                    && let Some(sent) = &mut self.review_send
                {
                    sent.accepted = true;
                }
                if v["success"] == false {
                    self.error = v["error"].as_str().unwrap_or("Pi command failed").into();
                    if cmd == "prompt" && !from_phone && !req.as_ref().is_some_and(|r| r["statusAction"] == true) {
                        self.busy = false;
                    }
                    if matches!(cmd, "prompt" | "steer" | "follow_up" | "desktop_invoke_extension") {
                        if let Some(req) = req.as_ref() {
                            self.restore_prompt(req);
                        }
                    }
                    return;
                }
                let d = &v["data"];
                match cmd {
                    "get_state" => {
                        if let Some(path) = d["sessionFile"].as_str() {
                            if self.file.as_deref() != Some(Path::new(path)) {
                                if self.file.is_some() {
                                    self.background_jobs = Default::default();
                                    self.status.clear();
                                    self.widget.clear();
                                    self.todos.reset();
                                }
                                self.generation += 1;
                                self.file = Some(path.into());
                                self.load_file = true;
                            }
                        }
                        if self
                            .history
                            .rows
                            .first()
                            .is_some_and(|r| r.id.starts_with("desktop-legacy/"))
                        {
                            self.load_file = true;
                        }
                        if let Some(name) = d["sessionName"].as_str() {
                            self.title = name.into();
                        }
                        self.model = d["model"]["id"].as_str().unwrap_or_default().into();
                        self.provider = d["model"]["provider"].as_str().unwrap_or_default().into();
                        self.thinking = d["thinkingLevel"].as_str().unwrap_or_default().into();
                    }
                    "desktop_models" | "get_available_models" => {
                        self.models = d["models"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|m| {
                                Some((m["provider"].as_str()?.into(), m["id"].as_str()?.into()))
                            })
                            .collect()
                    }
                    "get_available_thinking_levels" => {
                        self.levels = d["levels"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    }
                    "get_commands" => {
                        self.commands = d["commands"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|m| m["name"].as_str().map(str::to_owned))
                            .collect()
                    }
                    "get_session_stats" => self.stats = d.clone(),
                    "desktop_tools" => self.tools = d.clone(),
                    "desktop_set_tools" => self.tools["active"] = d["active"].clone(),
                    "desktop_context" => self.context = d.clone(),
                    "desktop_resources" => self.resources = d.clone(),
                    "desktop_defaults" => self.notice = "Default model saved".into(),
                    "desktop_reload_routers" => {
                        if let Some(worker) = &mut self.worker {
                            let _ = worker.send(crate::rpc::available_models());
                        }
                    }
                    "desktop_reload" => {
                        if let Some(worker) = &mut self.worker { worker.invalidate_extension_state(); }
                        self.pi_settings = Default::default();
                        if let Some(w) = &mut self.worker {
                            if !self.context.is_null() {
                                let _ = w.send(json!({"type":"desktop_context"}));
                            }
                            for command in [
                                crate::rpc::available_models(),
                                json!({"type":"desktop_resources"}),
                                json!({"type":"desktop_tools"}),
                                json!({"type":"get_commands"}),
                            ] {
                                let _ = w.send(command);
                            }
                        }
                        self.notice = "Resources reloaded".into();
                    }
                    "desktop_label" => self.load_file = true,
                    "compact" => {
                        self.load_file = true;
                        self.ask_info(true);
                    }
                    "desktop_navigate"
                        if d["cancelled"] != true && d["aborted"] != true && d["noOp"] != true =>
                    {
                        self.generation += 1;
                        self.timeline_start = 0;
                        self.timeline.reset_page();
                        self.retry = None;
                        self.leaf = Some(d["leafId"].as_str().map(str::to_owned));
                        match d["leafId"].as_str() {
                            Some(id) => self.history.select_leaf(Some(id)),
                            None => self.history.clear_active(),
                        }
                        self.background_jobs.restore(&self.history, self.worker.is_some(), false);
                        self.todos.restore(&self.history, false);
                        self.tail.clear();
                        self.partial.clear();
                        self.thought.clear();
                        self.revision += 1;
                        self.saved_navigation = req
                            .as_ref()
                            .and_then(|r| r["entryId"].as_str())
                            .map(str::to_owned);
                        if let Some(t) = d["editorText"]
                            .as_str()
                            .filter(|_| !from_phone && !req.as_ref().is_some_and(|r| r["restore"] == true))
                        {
                            crate::message_actions::prefill(&mut self.draft, req.as_ref(), t);
                        }
                        self.load_file = true;
                    }
                    "set_session_name" => {
                        if let Some(name) = req.as_ref().and_then(|r| r["name"].as_str()) {
                            self.title = name.into();
                        }
                        self.refresh = true;
                    }
                    "set_model" | "set_thinking_level" | "cycle_model" | "cycle_thinking_level" => {
                        if !from_phone {
                            self.ask_info(false);
                            if matches!(cmd, "set_model" | "cycle_model")
                                && let Some(w) = &mut self.worker
                            {
                                let _ = w.send(json!({"type":"get_available_thinking_levels"}));
                            }
                        }
                    }
                    "prompt"
                        if matches!(d["disposition"].as_str(), Some("handled" | "cancelled")) && !req.as_ref().is_some_and(|r| r["statusAction"] == true) =>
                    {
                        self.busy = false
                    }
                    "clone" | "fork" | "switch_session" | "new_session"
                        if d["cancelled"] != true =>
                    {
                        if matches!(cmd, "fork" | "clone") {
                            self.preserve_fork_source();
                        }
                        if let Some(text) = d["text"].as_str() {
                            crate::message_actions::prefill(&mut self.draft, None, text);
                        }
                        self.generation += 1;
                        self.run_metrics = Default::default();
                        self.leaf = None;
                        self.saved_navigation = None;
                        self.file = None;
                        self.draft_caps = Default::default();
                        if let Some(w) = &mut self.worker {
                            w.active_caps = Default::default();
                            w.canvas_calls.clear();
                        }
                        self.timeline_start = 0;
                        self.timeline.reset_page();
                        self.retry = None;
                        self.history = Transcript::default();
                        self.status.clear();
                        self.widget.clear();
                        self.todos.reset();
                        self.background_jobs = Default::default();
                        self.tail.clear();
                        self.ask_info(true);
                        self.refresh = true;
                    }
                    "export_html" => {
                        self.notice = d["path"]
                            .as_str()
                            .or_else(|| d["outputPath"].as_str())
                            .unwrap_or("Exported")
                            .into()
                    }
                    "clear_queue" if !from_phone => {
                        let (queued, _) = queue_snapshot(d);
                        self.prepend_queued(&queued);
                    }
                    _ => {}
                }
            }
            "queue_update" => {
                (self.queued, self.steering_count) = queue_snapshot(&v);
            }
            "tool_execution_start" => {
                if let Some(id) = v["toolCallId"].as_str() {
                    self.executing
                        .insert(id.into(), v["toolName"].as_str().unwrap_or("tool").into());
                }
            }
            "tool_execution_end" => {
                let tool = v["toolName"].as_str().unwrap_or("");
                if v["isError"] != true
                    && (crate::review::codemode::mutation(tool) || matches!(tool, "codemode" | "bash"))
                {
                    self.review_changed = true;
                }
                if let Some(id) = v["toolCallId"].as_str() {
                    self.executing.remove(id);
                }
            }
            "auto_retry_start" => {
                self.retry = Some(crate::reply_status::Retry::Waiting {
                    attempt: v["attempt"].as_u64().unwrap_or(1),
                    maximum: v["maxAttempts"].as_u64().unwrap_or(1),
                });
            }
            "auto_retry_end" => {
                self.retry = (v["success"] == false).then(|| {
                    crate::reply_status::Retry::Failed(
                        v["finalError"].as_str().unwrap_or_default().trim().into(),
                    )
                });
            }
            "agent_start" => {
                self.retry = None;
                self.notifications.start();
                self.busy = true;
                self.context_requested = false;
                self.error.clear();
            }
            "message_start" => {
                if v["message"]["role"] == "assistant" {
                    self.partial.clear();
                    self.thought.clear();
                }
            }
            "desktop_message_stored" => crate::message_actions::stored(&mut self.tail, &v),
            "message_end" => {
                let msg = &v["message"];
                let role = msg["role"].as_str().unwrap_or_default();
                if role == "user" {
                    self.leaf = None;
                    self.saved_navigation = None;
                    if self.title.is_empty() {
                        self.title = crate::sessions::preview_text(&message_text(msg))
                            .chars()
                            .take(80)
                            .collect();
                    }
                }
                if role == "assistant" {
                    self.partial.clear();
                    self.thought.clear();
                }
                let row = Row::message(msg);
                self.notifications.message(
                    role,
                    &msg["stopReason"],
                    &row.text,
                    &msg["errorMessage"],
                );
                self.tail.push(row);
                self.revision += 1;
            }
            "agent_end" if v["willRetry"] == true => {
                self.busy = true;
            }
            "agent_end" | "agent_settled" => {
                self.review_changed = true;
                self.notifications.finish(
                    (v["aborted"] == true).then_some(crate::notifications::Outcome::Cancelled),
                );
                self.busy = false;
                self.executing.clear();
                self.last_idle = Instant::now();
                self.context_requested = false;
                self.partial.clear();
                self.thought.clear();
                self.refresh = true;
                self.ask_info(true);
                self.load_file = true;
            }
            "extension_ui_dismiss" => self.dialog.retain(|d| d.req["id"] != v["id"]),
            "extension_ui_request" => match v["method"].as_str().unwrap_or("") {
                "setEditorText" => self.draft = v["text"].as_str().unwrap_or_default().into(),
                "notify" => self.notice = v["message"].as_str().unwrap_or_default().into(),
                "setStatus" => {
                    if let Some(key) = v["statusKey"].as_str() { self.status.set(key, v["statusText"].as_str()); }
                }
                "desktopWidget" => {}
                "setWidget" => {
                    let key = v["widgetKey"].as_str().unwrap_or("Pi");
                    if self.todos.claims(key) { return; }
                    let text = v["widgetLines"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
                    let target = &mut self.widget;
                    if text.is_empty() {
                        target.remove(key);
                    } else {
                        target.insert(key.into(), text);
                    }
                }
                method if matches!(method, "select" | "confirm" | "input" | "editor")
                    || pi_remote_protocol::questionnaire::rows(&v).is_some()
                    || pi_remote_protocol::image_review::options(&v).is_some() => {
                    let input = v["prefill"].as_str().unwrap_or_default().into();
                    let form = crate::questionnaire::Form::new(&v);
                    let review = crate::image_review::Review::new(&v);
                    self.dialog.push_back(Dialog { req: v, input, form, review, deferred: false });
                }
                _ => {}
            },
            _ => {}
        }
    }
    pub fn ask_info(&mut self, stats: bool) {
        if let Some(w) = &mut self.worker {
            if let Ok(id) = w.send(json!({"type":"get_state"})) {
                self.pending.insert(id, Value::Null);
            }
            if stats {
                if let Ok(id) = w.send(json!({"type":"get_session_stats"})) {
                    self.pending.insert(id, Value::Null);
                }
            }
        }
    }
    pub(crate) fn reply_dialog(&mut self, id: &str, mut reply: Value) -> Result<bool> {
        let Some(i) = self.dialog.iter().position(|d| d.req["id"] == id) else {
            return Ok(false);
        };
        reply["id"] = id.into();
        reply["type"] = "extension_ui_response".into();
        let worker = self
            .worker
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Session worker is closed"))?;
        worker.send(reply)?;
        self.dialog.remove(i);
        Ok(true)
    }
}
pub fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or_else(|| path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

// The runtime consumes steering first. Both its notifications and clear_queue responses
// expose the same two arrays, with duplicates and submission order preserved per kind.
fn queue_snapshot(data: &Value) -> (Vec<String>, usize) {
    let read = |name: &str| {
        data[name]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|text| text.as_str().map(str::to_owned))
    };
    let mut messages: Vec<_> = read("steering").collect();
    let steering_count = messages.len();
    messages.extend(read("followUp"));
    (messages, steering_count)
}

#[cfg(test)]
mod title_tests {
    use super::*;
    use crate::app::Lang;

    #[test]
    fn untitled_project_uses_current_locale_until_the_first_message() {
        let mut chat = Chat::project_draft(PathBuf::new());
        assert_eq!(chat.display_title(Lang::En), "New session");
        assert_eq!(chat.display_title(Lang::Zh), "新会话");
        assert_eq!(chat.display_title(Lang::Ru), "Новая сессия");
        let user_message = |text: &str| json!({"type": "message_end",
            "message": {"role": "user", "content": [{"type": "text", "text": text}]}});
        chat.event(user_message("New session"));
        chat.event(user_message("Another question"));
        assert_eq!(chat.display_title(Lang::Zh), "New session");
        let mut saved = Chat::new(PathBuf::new(), Some("saved.jsonl".into()), "New session".into());
        saved.event(user_message("First message after renaming"));
        assert_eq!(saved.display_title(Lang::Ru), "New session");
    }
}
