mod attachment_photos;
pub(crate) mod attachment_preview;
mod attachments;
#[cfg(any(target_os = "android", test))]
mod incoming;
use crate::{
    PairOffer, SavedHost, appearance,
    timeline::{Sync, Timeline, take_rows},
};
use anyhow::Result;
use eframe::egui;
use polling::{Event, Events, Poller};
use serde_json::{Value, json};
use std::{
    net::TcpStream,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use x25519_dalek::StaticSecret;

struct Action {
    method: &'static str,
    args: Value,
    discard_restored: bool,
    tools_generation: Option<u64>,
    upload: Option<((String, String), u64)>,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NavigationReply {
    editor_text: Option<String>,
    session_key: Option<String>,
}
enum Update {
    Downloaded(String, Result<Value, String>),
    Connected(SavedHost, bool, bool),
    Sent(String, String, Option<String>),
    Uploaded((String, String), u64, Result<String, String>),
    Answered(String, Result<bool, String>),
    QueueChanged(String, Result<Vec<String>, String>),
    Moved(String, Result<NavigationReply, String>),
    Renamed(String, Result<String, String>),
    Files(
        &'static str,
        Value,
        Result<crate::workspace_files::Reply, String>,
    ),
    Review(Value, Result<crate::review::Diff, String>),
    Tools(&'static str, u64, Result<Value, String>),
    Commands(String, Result<crate::slash::Reply, String>),
    Models(&'static str, String, Result<Value, String>),
    Data(&'static str, Value),
    Event(String, Value),
    Error(String),
    Closed(String),
}

impl Action {
    fn complete(self, result: Result<Value>, report: impl Fn(Update)) {
        if self.method == "attachment.get" {
            let path = self.args["path"].as_str().unwrap_or_default().to_owned();
            report(Update::Downloaded(path, result.map_err(|e| e.to_string())));
            return;
        }
        if let Some((key, id)) = self.upload {
            report(Update::Uploaded(key, id, attachments::uploaded(result)));
            return;
        }
        let question = matches!(self.method, "ui.respond" | "ui.cancel")
            .then(|| self.args["id"].as_str().unwrap().to_owned());
        let message = (self.method == "turn.send").then(|| {
            (
                self.args["sessionKey"].as_str().unwrap().to_owned(),
                self.args["clientMessageId"].as_str().unwrap().to_owned(),
            )
        });
        let queue_change = matches!(self.method, "turn.abort" | "turn.dequeue")
            .then(|| self.args["sessionKey"].as_str().unwrap().to_owned());
        let move_key = matches!(
            self.method,
            "turn.rewind" | "session.switchBranch" | "session.fork"
        )
        .then(|| self.args["sessionKey"].as_str().unwrap().to_owned());
        let created_in = (self.method == "session.create").then(|| self.args["projectId"].clone());
        let rename_key = (self.method == "session.rename")
            .then(|| self.args["sessionKey"].as_str().unwrap().to_owned());
        let command_key = (self.method == "command.list")
            .then(|| self.args["sessionKey"].as_str().unwrap().to_owned());
        let model_key = matches!(self.method, "model.list" | "model.set" | "thinking.set")
            .then(|| self.args["sessionKey"].as_str().unwrap().to_owned());
        let review_args = (self.method == "review.diff").then(|| self.args.clone());
        let file_args = self.method.starts_with("file.").then(|| self.args.clone());
        if let Some((key, id)) = message {
            report(Update::Sent(key, id, result.err().map(|e| e.to_string())));
        } else if let Some(id) = question {
            let result = result.and_then(|data| {
                data["accepted"]
                    .as_bool()
                    .ok_or_else(|| anyhow::anyhow!("Invalid dialog acknowledgement"))
            });
            report(Update::Answered(
                id,
                result.map_err(|error| error.to_string()),
            ));
        } else if let Some(generation) = self.tools_generation {
            report(Update::Tools(
                self.method,
                generation,
                result.map_err(|e| e.to_string()),
            ));
        } else if let Some(key) = command_key {
            let reply = result.and_then(|v| Ok(serde_json::from_value(v)?));
            report(Update::Commands(key, reply.map_err(|e| e.to_string())));
        } else if let Some(key) = model_key {
            report(Update::Models(
                self.method,
                key,
                result.map_err(|e| e.to_string()),
            ));
        } else if let Some(args) = file_args {
            let parsed = result
                .and_then(|v| crate::workspace_files::Reply::parse(self.method, v))
                .map_err(|e| e.to_string());
            report(Update::Files(self.method, args, parsed));
        } else if let Some(args) = review_args {
            report(Update::Review(
                args,
                result
                    .and_then(|v| Ok(serde_json::from_value(v)?))
                    .map_err(|e| e.to_string()),
            ));
        } else if let Some(key) = rename_key {
            let title = result.and_then(|p| {
                p["title"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow::anyhow!("Missing session title"))
            });
            report(Update::Renamed(key, title.map_err(|e| e.to_string())));
        } else if let Some(key) = move_key {
            report(Update::Moved(
                key,
                result
                    .and_then(|p| {
                        let reply: NavigationReply = serde_json::from_value(p)?;
                        anyhow::ensure!(
                            self.method != "session.fork"
                                || reply.session_key.as_deref().is_some_and(|s| !s.is_empty()),
                            "Missing fork session"
                        );
                        Ok(reply)
                    })
                    .map_err(|e| e.to_string()),
            ));
        } else if let Some(key) = queue_change {
            report(Update::QueueChanged(
                key,
                result
                    .and_then(|p| {
                        let mut texts: Vec<String> = serde_json::from_value(p["restored"].clone())?;
                        if self.discard_restored {
                            texts.clear();
                        }
                        Ok(texts)
                    })
                    .map_err(|e| e.to_string()),
            ));
        } else {
            match result {
                Ok(mut result) => {
                    if let Some(project) = created_in {
                        result["projectId"] = project;
                    }
                    report(Update::Data(self.method, result))
                }
                Err(e) => report(Update::Error(e.to_string())),
            }
        }
    }
}

enum Destination {
    Pair(PairOffer),
    Known(SavedHost),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Language {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh")]
    Chinese,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostList {
    hosts: Vec<SavedHost>,
    active_host_id: Option<String>,
    #[serde(default)]
    language: Language,
    #[serde(default)]
    theme: Appearance,
}

struct Registration {
    socket: TcpStream,
    poller: Arc<Poller>,
}
impl Drop for Registration {
    fn drop(&mut self) {
        let _ = self.poller.delete(&self.socket);
    }
}

struct Network {
    commands: mpsc::Sender<Action>,
    updates: mpsc::Receiver<Update>,
    wake: Arc<Poller>,
}
impl Network {
    fn start(
        ctx: &egui::Context,
        destination: Destination,
        identity: Arc<StaticSecret>,
    ) -> Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let (updates, output) = mpsc::channel();
        let wake = Arc::new(Poller::new()?);
        let poller = wake.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("pi-companion".into())
            .spawn(move || {
                let report = |update| {
                    let _ = updates.send(update);
                    ctx.request_repaint();
                };
                let result = (|| -> Result<()> {
                    let mut link = match destination {
                        Destination::Pair(offer) => offer.connect(&identity, "Pi Mobile")?,
                        Destination::Known(host) => host.reconnect(&identity, "Pi Mobile")?,
                    };
                    report(Update::Connected(
                        link.host.clone(),
                        link.peer.role == "operator",
                        link.session_create,
                    ));
                    let socket = link.socket().try_clone()?;
                    // Registration owns the duplicate handle and removes it before close.
                    unsafe {
                        poller.add(&socket, Event::readable(1))?;
                    }
                    let guard = Registration { socket, poller };
                    let mut events = Events::new();
                    let mut pending = std::collections::HashMap::new();
                    let mut ping: Option<String> = None;
                    let mut heartbeat = Instant::now() + Duration::from_secs(15);
                    loop {
                        loop {
                            let mut action: Action = match receiver.try_recv() {
                                Ok(a) => a,
                                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                                Err(mpsc::TryRecvError::Empty) => break,
                            };
                            let id = link.begin(action.method, &action.args)?;
                            if action.upload.is_some() {
                                action.args = Value::Null;
                            }
                            pending.insert(id, action);
                        }
                        while let Some(mut frame) = link.pending_frame()? {
                            match frame["k"].as_str() {
                                Some("res") => {
                                    let id = frame["id"].as_str().unwrap_or("");
                                    let action = pending.remove(id).ok_or_else(|| {
                                        anyhow::anyhow!("Unknown desktop response")
                                    })?;
                                    action.complete(crate::connection::payload(frame), &report);
                                }
                                Some("evt") => {
                                    let payload = frame["p"].take();
                                    if let Some(method) = frame["m"].as_str() {
                                        report(Update::Event(method.into(), payload));
                                    }
                                }
                                Some("pong")
                                    if ping.as_deref().is_some_and(|id| frame["id"] == id) =>
                                {
                                    ping = None;
                                }
                                _ => {}
                            }
                        }
                        if Instant::now() >= heartbeat {
                            anyhow::ensure!(ping.is_none(), "Desktop heartbeat timed out");
                            ping = Some(link.ping()?);
                            heartbeat = Instant::now() + Duration::from_secs(15);
                        }
                        guard.poller.modify(&guard.socket, Event::readable(1))?;
                        events.clear();
                        guard.poller.wait(
                            &mut events,
                            Some(heartbeat.saturating_duration_since(Instant::now())),
                        )?;
                    }
                })();
                if let Err(e) = result {
                    report(Update::Closed(e.to_string()));
                }
            })?;
        Ok(Self {
            commands,
            updates: output,
            wake,
        })
    }
    fn request(&self, method: &'static str, args: Value) {
        self.dispatch(Action {
            method,
            args,
            discard_restored: false,
            tools_generation: None,
            upload: None,
        });
    }

    fn dispatch(&self, action: Action) {
        let _ = self.commands.send(action);
        let _ = self.wake.notify();
    }
}
impl Drop for Network {
    fn drop(&mut self) {
        // Disconnect the receiver before waking its idle wait.
        let (unused, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.commands, unused));
        let _ = self.wake.notify();
    }
}

#[derive(Default)]
struct Draft {
    attachments: Vec<attachments::Item>,
    text: String,
    attempt: Option<(String, String, &'static str)>,
    sending: bool,
    editing_queue: bool,
}

pub struct Companion {
    identity: Option<Arc<StaticSecret>>,
    saved: HostList,
    resume: Option<SavedHost>,
    #[cfg(target_os = "android")]
    activity: Option<android_activity::AndroidApp>,
    #[cfg(target_os = "android")]
    bar_mode: Option<(bool, bool, i32)>,
    chinese: bool,
    system_chinese: bool,
    invite: String,
    link: Option<Network>,
    host: String,
    projects: Vec<Value>,
    project: Option<(String, String)>,
    sessions: Vec<Value>,
    session: Option<String>,
    title: String,
    timeline: Timeline,
    markdown: egui_commonmark::CommonMarkCache,
    resync: Sync,
    operator: bool,
    session_create: bool,
    queue_open: bool,
    navigation: Option<crate::navigation::Dialog>,
    rename: Option<crate::rename::Rename>,
    search: Option<crate::inbox_search::Search>,
    reader: Option<crate::reader::Reader>,
    tools: Option<crate::tools_panel::Panel>,
    tools_generation: u64,
    questions: crate::questions::Questions,
    attachment_preview: Option<attachment_preview::Preview>,
    decoder: attachment_preview::Decoder,
    photos: attachment_photos::Photos,
    #[cfg(target_os = "android")]
    scanner: Option<crate::scanner::Scan>,
    #[cfg(target_os = "android")]
    picker: attachments::Picker,
    #[cfg(target_os = "android")]
    inbox: incoming::Inbox,
    #[cfg(target_os = "android")]
    attach_sheet: bool,
    commands: crate::slash::Menu,
    command_caret: Option<std::ops::Range<usize>>,
    models: Option<crate::model_picker::Picker>,
    files: Option<crate::workspace_files::Browser>,
    review: Option<crate::review::Review>,
    review_comments: Vec<crate::review::Comment>,
    moving: bool,
    drafts: std::collections::HashMap<(String, String), Draft>,
    watching: bool,
    refresh_projects: bool,
    detail: Option<Value>,
    branches: Option<Vec<Value>>,
    error: String,
    loading: bool,
}

impl Companion {
    pub fn new(ctx: &egui::Context) -> Result<Self> {
        appearance::install(ctx);
        Ok(Self {
            identity: Some(Arc::new(StaticSecret::from(pi_remote_protocol::random::<
                32,
            >()?))),
            saved: HostList::default(),
            resume: None,
            #[cfg(target_os = "android")]
            activity: None,
            #[cfg(target_os = "android")]
            bar_mode: None,
            chinese: false,
            system_chinese: false,
            invite: String::new(),
            link: None,
            host: String::new(),
            projects: vec![],
            project: None,
            sessions: vec![],
            session: None,
            title: String::new(),
            timeline: Timeline::default(),
            markdown: Default::default(),
            resync: Sync::Current,
            operator: false,
            session_create: false,
            queue_open: false,
            navigation: None,
            rename: None,
            search: None,
            reader: None,
            tools: None,
            tools_generation: 0,
            questions: Default::default(),
            attachment_preview: None,
            decoder: Default::default(),
            photos: Default::default(),
            #[cfg(target_os = "android")]
            scanner: None,
            #[cfg(target_os = "android")]
            picker: Default::default(),
            #[cfg(target_os = "android")]
            inbox: Default::default(),
            #[cfg(target_os = "android")]
            attach_sheet: false,
            commands: Default::default(),
            command_caret: None,
            models: None,
            files: None,
            review: None,
            review_comments: Vec::new(),
            moving: false,
            drafts: Default::default(),
            watching: false,
            refresh_projects: false,
            detail: None,
            branches: None,
            error: String::new(),
            loading: false,
        })
    }
    #[cfg(target_os = "android")]
    pub fn on_android(app: android_activity::AndroidApp, ctx: &egui::Context) -> Result<Self> {
        let mut companion = Self::new(ctx)?;
        companion.system_chinese = app.config().language().as_deref() == Some("zh");
        companion.activity = Some(app);
        companion.inbox.listen(ctx);
        if let Err(e) = companion.load_android() {
            companion.identity = None;
            companion.error = format!("Could not open device storage: {e}");
        }
        ctx.set_theme(companion.saved.theme.preference());
        Ok(companion)
    }

    #[cfg(target_os = "android")]
    fn load_android(&mut self) -> Result<()> {
        use anyhow::Context;
        let app = self
            .activity
            .as_ref()
            .context("Android activity is unavailable")?;
        let dir = app
            .internal_data_path()
            .context("Android app storage is unavailable")?;
        std::fs::create_dir_all(&dir)?;
        self.identity = Some(Arc::new(crate::android::identity(&dir)?));
        self.saved = match std::fs::read(dir.join("hosts.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HostList::default(),
            Err(e) => return Err(e.into()),
        };
        self.invite = crate::android::pairing_text(app, false)?.unwrap_or_default();
        if self.invite.is_empty() {
            self.resume = self
                .saved
                .hosts
                .iter()
                .find(|h| Some(&h.host_id) == self.saved.active_host_id.as_ref())
                .cloned();
        }
        Ok(())
    }

    fn save_hosts(&mut self) {
        #[cfg(target_os = "android")]
        if let Some(dir) = self.activity.as_ref().and_then(|a| a.internal_data_path()) {
            let result = serde_json::to_vec(&self.saved)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| crate::android::write_file(&dir.join("hosts.json"), &bytes));
            if let Err(e) = result {
                self.error = format!("Could not save paired desktops: {e}");
            }
        }
    }

    fn connect(&mut self, ctx: &egui::Context, destination: Destination) {
        #[cfg(target_os = "android")]
        self.scanner.take();
        let Some(identity) = self.identity.clone() else {
            return;
        };
        match Network::start(ctx, destination, identity) {
            Ok(link) => {
                self.link = Some(link);
                self.loading = true;
                self.error.clear();
            }
            Err(e) => self.error = e.to_string(),
        }
    }

    fn clear_session(&mut self) {
        #[cfg(target_os = "android")]
        self.inbox.left();
        self.tools = None;
        self.commands = Default::default();
        self.command_caret = None;
        self.models = None;
        self.files = None;
        self.review = None;
        self.review_comments.clear();
        self.reader = None;
        self.navigation = None;
        self.moving = false;
        self.queue_open = false;
        self.session = None;
        self.title.clear();
        self.questions = Default::default();
        self.attachment_preview = None;
        self.photos = Default::default();
        #[cfg(target_os = "android")]
        {
            self.attach_sheet = false;
        }
        self.timeline = Timeline::default();
        self.markdown = Default::default();
        self.resync = Sync::Current;
        self.detail = None;
        self.branches = None;
    }

    fn request(&mut self, method: &'static str, args: Value) {
        self.loading = true;
        self.error.clear();
        if let Some(link) = &self.link {
            link.request(method, args);
        }
    }
    fn receive(&mut self) {
        while let Some(update) = self.link.as_ref().and_then(|l| l.updates.try_recv().ok()) {
            if let Some(search) = &mut self.search
                && matches!(
                    &update,
                    Update::Data("project.list" | "session.watchList", _) | Update::Renamed(..)
                )
            {
                search.invalidate();
            }
            match update {
                Update::Connected(host, operator, session_create) => {
                    self.session_create = session_create;
                    self.operator = operator;
                    self.host = host.host_name.clone();
                    self.saved.hosts.retain(|h| h.host_id != host.host_id);
                    self.saved.active_host_id = Some(host.host_id.clone());
                    self.saved.hosts.insert(0, host);
                    self.invite.clear();
                    self.request("project.list", json!({}));
                    self.save_hosts();
                }
                Update::Downloaded(path, result) => {
                    let result = result.map(Arc::new);
                    self.photos.receive(&path, &result);
                    if let Some(preview) =
                        self.attachment_preview.as_mut().filter(|p| p.path == path)
                    {
                        preview.receive(result);
                    }
                }
                Update::Uploaded(key, id, result) => {
                    if let Some(item) = self
                        .drafts
                        .get_mut(&key)
                        .and_then(|d| d.attachments.iter_mut().find(|a| a.id == id))
                    {
                        item.phase = match result {
                            Ok(path) => attachments::Phase::Ready(path),
                            Err(e) => attachments::Phase::Failed(e),
                        };
                    }
                }
                Update::Answered(id, result) => self.questions.received(&id, result),
                Update::Tools(method, generation, result) => {
                    if let Some(panel) = self
                        .tools
                        .as_mut()
                        .filter(|_| generation == self.tools_generation)
                    {
                        panel.receive(method, result);
                    }
                }
                Update::Commands(key, result) => {
                    if self.session.as_ref() == Some(&key) {
                        self.commands
                            .receive(result, self.chinese, self.session_create);
                    }
                }
                Update::Models(method, key, result) => {
                    if let Some(picker) = self.models.as_mut().filter(|p| p.key == key) {
                        let action = picker.receive(method, result);
                        self.model_action(action);
                    }
                }
                Update::Files(method, args, value) => {
                    if let Some(files) = &mut self.files {
                        files.receive(method, &args, value)
                    }
                }
                Update::Review(args, result) => {
                    if let Some(review) = &mut self.review {
                        review.receive(&args, result)
                    }
                }
                Update::Renamed(key, result) => {
                    self.loading = false;
                    match result {
                        Ok(title) => {
                            if let Some(row) =
                                self.sessions.iter_mut().find(|s| s["sessionKey"] == key)
                            {
                                row["title"] = json!(title);
                            }
                            if self.session.as_ref() == Some(&key) {
                                self.title = title;
                            }
                            if self.rename.as_ref().is_some_and(|r| r.key == key) {
                                self.rename = None;
                            }
                        }
                        Err(error) => {
                            if let Some(rename) = self.rename.as_mut().filter(|r| r.key == key) {
                                rename.error = error;
                                rename.saving = false;
                            }
                        }
                    }
                }
                Update::Moved(key, result) => {
                    let visible = self.session.as_deref() == Some(&key);
                    if visible {
                        self.loading = false;
                        self.moving = false;
                    }
                    match result {
                        Ok(reply) => {
                            let destination = reply.session_key.as_ref().unwrap_or(&key).clone();
                            if let Some(host) = &self.saved.active_host_id
                                && let Some(text) = reply
                                    .editor_text
                                    .as_deref()
                                    .map(crate::navigation::editor_text)
                                && !text.trim().is_empty()
                            {
                                let draft = self
                                    .drafts
                                    .entry((host.clone(), destination.clone()))
                                    .or_default();
                                draft.text = text.into_owned();
                                draft.attempt = None;
                            }
                            if visible {
                                if reply.session_key.is_some() {
                                    self.request("session.close", json!({"sessionKey":key}));
                                    self.clear_session();
                                    self.session = Some(destination.clone());
                                    self.title = self.label("New session", "新会话").into();
                                    self.request("session.open", json!({"sessionKey":destination}));
                                } else {
                                    self.branches = None;
                                    self.resync = Sync::Snapshot;
                                }
                            }
                        }
                        Err(e) if visible => self.error = e,
                        Err(_) => {}
                    }
                }
                Update::QueueChanged(key, result) => {
                    if let Some(host) = &self.saved.active_host_id {
                        let draft = self.drafts.entry((host.clone(), key)).or_default();
                        draft.editing_queue = false;
                        match result {
                            Ok(mut restored) if !restored.is_empty() => {
                                if !draft.text.trim().is_empty() {
                                    restored.push(draft.text.trim().to_owned());
                                }
                                draft.text = restored.join("\n");
                                draft.attempt = None;
                            }
                            Err(e) => self.error = e,
                            _ => {}
                        }
                    }
                }
                Update::Sent(key, id, error) if id.starts_with("review-commit-") => {
                    if self.session.as_ref() == Some(&key)
                        && let Some(e) = error
                    {
                        self.error = e
                    }
                }
                Update::Sent(key, id, error) => {
                    if let Some(host) = &self.saved.active_host_id
                        && let Some(draft) = self.drafts.get_mut(&(host.clone(), key.clone()))
                        && draft
                            .attempt
                            .as_ref()
                            .is_some_and(|(sent, _, _)| sent == &id)
                    {
                        draft.sending = false;
                        if let Some(e) = error {
                            if self.session.as_ref() == Some(&key) {
                                self.error = e;
                            }
                            if let Some(link) = &self.link {
                                link.request("host.hello", crate::connection::hello_params());
                            }
                        } else if let Some((_, text, _)) = draft.attempt.take() {
                            if text == draft.message() {
                                draft.text.clear();
                            }
                            draft.attachments.clear();
                        }
                    }
                }
                Update::Data(method, mut p) => {
                    if method != "host.hello" {
                        self.loading = false;
                    }
                    match method {
                        "host.hello" => {
                            self.operator = p["role"] == "operator";
                            #[cfg(target_os = "android")]
                            if !self.operator {
                                self.inbox.left();
                            }
                            self.session_create = crate::connection::supports_session_create(&p);
                        }
                        "project.list" => {
                            self.projects = take_rows(&mut p, "projects");
                            if let Some((id, _)) = &self.project
                                && !self.projects.iter().any(|row| row["id"] == *id)
                            {
                                self.clear_session();
                                self.project = None;
                            }
                            if !self.watching {
                                self.request("session.watchList", json!({}));
                            }
                        }
                        "session.create"
                            if self
                                .project
                                .as_ref()
                                .is_some_and(|(id, _)| p["projectId"] == *id) =>
                        {
                            if let Some(key) = p["sessionKey"].as_str() {
                                self.clear_session();
                                self.session = Some(key.into());
                                self.title = self.label("New session", "新会话").into();
                                self.request("session.open", json!({"sessionKey":key}));
                            }
                        }
                        "session.watchList" => {
                            self.sessions = take_rows(&mut p, "sessions");
                            self.watching = true;
                        }
                        "session.open"
                            if self.session.is_some()
                                && self.session.as_deref() == p["sessionKey"].as_str() =>
                        {
                            self.title = match p["title"].as_str() {
                                Some("New session") => self.label("New session", "新会话"),
                                Some(title) => title,
                                None => self.label("Session", "会话"),
                            }
                            .into();
                            self.questions.open(take_rows(&mut p, "pendingUi"));
                            self.resync = self.resync.max(self.timeline.open(p));
                            #[cfg(target_os = "android")]
                            if self.operator {
                                self.inbox.opened(
                                    self.saved.active_host_id.as_ref(),
                                    self.session.as_ref(),
                                );
                            }
                        }
                        "session.branches" if self.session.is_some() => {
                            self.branches = Some(take_rows(&mut p, "branches"));
                        }
                        "turn.page" if self.session.is_some() => self.timeline.prepend(p),
                        "turn.toolDetail" if self.session.is_some() => self.detail = Some(p),
                        _ => {}
                    }
                }
                Update::Event(m, mut p) => match m.as_str() {
                    "ui.request"
                        if self.session.is_some()
                            && self.session.as_deref() == p["sessionKey"].as_str() =>
                    {
                        self.questions.add(p)
                    }
                    "ui.dismiss"
                        if self.session.is_some()
                            && self.session.as_deref() == p["sessionKey"].as_str() =>
                    {
                        if let Some(id) = p["id"].as_str() {
                            self.questions.dismiss(id);
                        }
                    }
                    "sessions.update" => {
                        if let Some(search) = &mut self.search {
                            search.invalidate();
                        }
                        for key in take_rows(&mut p, "removed") {
                            if self.session.as_deref().is_some_and(|s| key == s) {
                                self.clear_session();
                            }
                            if self.rename.as_ref().is_some_and(|r| r.key == key) {
                                self.rename = None;
                            }
                            self.sessions.retain(|s| s["sessionKey"] != key);
                            self.refresh_projects = true;
                        }
                        for s in take_rows(&mut p, "sessions") {
                            if self.session.is_some()
                                && self.session.as_deref() == s["sessionKey"].as_str()
                                && let Some(title) = s["title"].as_str()
                            {
                                self.title = if title == "New session" {
                                    self.label("New session", "新会话")
                                } else {
                                    title
                                }
                                .into();
                            }
                            if !self.projects.iter().any(|row| row["id"] == s["projectId"]) {
                                self.refresh_projects = true;
                            }
                            self.sessions
                                .retain(|old| old["sessionKey"] != s["sessionKey"]);
                            self.sessions.push(s);
                        }
                        self.sessions.sort_by_key(|s| {
                            std::cmp::Reverse(s["updatedAt"].as_i64().unwrap_or(0))
                        });
                    }
                    "turn.patch"
                        if self.session.is_some()
                            && self.session.as_deref() == p["sessionKey"].as_str() =>
                    {
                        let patches = take_rows(&mut p, "patches");
                        let has_state = self.models.is_some()
                            && patches.iter().any(|p| p["op"] == "session.state");
                        let sync = self.timeline.apply(patches);
                        if has_state
                            && sync == Sync::Current
                            && let Some(picker) = &mut self.models
                        {
                            picker.session_state(&self.timeline.state);
                        }
                        self.resync = self.resync.max(sync);
                    }
                    "settings.changed"
                        if p["key"] == "capabilities" || p["key"] == "cacheWarming" =>
                    {
                        if let Some(panel) = self
                            .tools
                            .as_ref()
                            .filter(|t| p["sessionKey"].is_null() || p["sessionKey"] == t.key)
                        {
                            let requests = if p["key"] == "capabilities" {
                                vec![("capability.list", json!({"sessionKey":panel.key}))]
                            } else {
                                vec![("settings.cacheWarming.get", json!({}))]
                            };
                            self.tool_requests(requests);
                        }
                        if p["key"] == "capabilities"
                            && p["sessionKey"].is_null()
                            && let Some(link) = &self.link
                        {
                            link.request("host.hello", crate::connection::hello_params());
                        }
                    }
                    "settings.changed" if p["key"] == "models" => {
                        if let Some(picker) = self
                            .models
                            .as_mut()
                            .filter(|m| p["sessionKey"].is_null() || p["sessionKey"] == m.key)
                        {
                            let action = picker.invalidate();
                            self.model_action(action);
                        }
                    }
                    "settings.changed" if p["key"] == "projects" => self.refresh_projects = true,
                    "settings.changed"
                        if p["key"] == "rewound"
                            && self.session.is_some()
                            && self.session.as_deref() == p["sessionKey"].as_str() =>
                    {
                        self.resync = Sync::Snapshot
                    }
                    _ => {}
                },
                Update::Error(e) => {
                    self.loading = false;
                    self.error = e;
                }
                Update::Closed(e) => {
                    self.disconnect();
                    self.error = e;
                }
            }
        }
        if !self.loading && self.link.is_some() {
            if self.refresh_projects {
                self.refresh_projects = false;
                self.request("project.list", json!({}));
            } else if self.resync != Sync::Current
                && let Some(key) = &self.session
            {
                let mut args = json!({"sessionKey":key});
                if self.resync == Sync::Replay
                    && let Some(cursor) = self.timeline.cursor()
                {
                    args["cursor"] = cursor;
                }
                self.resync = Sync::Current;
                self.request("session.open", args);
            }
        }
    }

    fn disconnect(&mut self) {
        self.rename = None;
        self.search = None;
        self.operator = false;
        for draft in self.drafts.values_mut() {
            for a in &mut draft.attachments {
                if matches!(
                    a.phase,
                    attachments::Phase::Preparing | attachments::Phase::Uploading
                ) {
                    a.phase = attachments::Phase::Failed("Disconnected".into());
                }
            }
            draft.sending = false;
            draft.editing_queue = false;
        }
        self.link = None;
        self.host.clear();
        self.loading = false;
        self.watching = false;
        self.refresh_projects = false;
        self.projects.clear();
        self.project = None;
        self.sessions.clear();
        self.clear_session();
    }

    fn load_commands(&mut self, force: bool) {
        if let (Some(key), Some(link)) = (&self.session, &self.link)
            && self.commands.should_fetch(force)
        {
            link.request("command.list", json!({"sessionKey":key}));
        }
    }

    fn pick_command(&mut self, ui: &egui::Ui, name: String, typed: bool) {
        self.commands.open = false;
        let (Some(host), Some(key)) = (&self.saved.active_host_id, &self.session) else {
            return;
        };
        if !self.operator {
            return;
        }
        let draft = self.drafts.entry((host.clone(), key.clone())).or_default();
        if draft.sending || draft.editing_queue {
            return;
        }
        let id = egui::Id::new(("compose", host, key)).with("input");
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let caret = self
            .command_caret
            .take()
            .unwrap_or_else(|| crate::slash::caret(&state, &draft.text));
        let run = crate::slash::builtin(&name);
        let cursor = if typed && run {
            draft.text.clear();
            0
        } else {
            crate::slash::edit(&mut draft.text, caret, &name, run)
        };
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(cursor),
            )));
        egui::TextEdit::store_state(ui.ctx(), id, state);
        ui.data_mut(|data| data.insert_temp(id.with("reveal"), cursor));
        draft.attempt = None;
        match name.as_str() {
            "/tools" => self.open_tools(),
            "/model" | "/thinking" => {
                let mut picker = crate::model_picker::Picker::new(key.clone());
                if name == "/thinking" {
                    picker.open_thinking();
                }
                let action = picker.refresh();
                self.models = Some(picker);
                self.model_action(action);
            }
            "/new" if self.session_create => {
                if let Some((id, _)) = &self.project {
                    self.request("session.create", json!({"projectId":id}));
                }
            }
            _ => {}
        }
    }

    fn open_tools(&mut self) {
        if let Some(key) = self.session.clone() {
            self.tools_generation = self.tools_generation.wrapping_add(1);
            let panel = crate::tools_panel::Panel::new(key);
            let requests = panel.requests();
            self.tools = Some(panel);
            self.tool_requests(requests);
        }
    }
    fn tool_requests(&mut self, requests: Vec<crate::tools_panel::Request>) {
        if let (Some(link), Some(panel)) = (&self.link, &mut self.tools) {
            panel.start(requests.len());
            for (method, args) in requests {
                link.dispatch(Action {
                    method,
                    args,
                    discard_restored: false,
                    tools_generation: Some(self.tools_generation),
                    upload: None,
                });
            }
        }
    }
    fn model_action(&mut self, action: Option<crate::model_picker::Action>) {
        match action {
            Some(crate::model_picker::Action::Close) => self.models = None,
            Some(crate::model_picker::Action::Request(method, args)) => {
                if let Some(link) = &self.link {
                    link.request(method, args);
                }
            }
            None => {}
        }
    }
    fn back(&mut self) {
        if self.detail.take().is_some() || self.branches.take().is_some() {
            return;
        }
        if let Some(key) = self.session.take() {
            self.clear_session();
            self.request("session.close", json!({"sessionKey":key}));
        } else if self.project.take().is_none() {
            self.saved.active_host_id = None;
            self.save_hosts();
            self.disconnect();
        }
    }

    fn apply_language(&mut self) {
        self.chinese = match self.saved.language {
            Language::System => self.system_chinese,
            Language::English => false,
            Language::Chinese => true,
        };
    }

    fn appearance_menu(&mut self, ui: &mut egui::Ui) {
        let mut choice = self.saved.theme;
        ui.menu_button(self.label("Theme", "主题"), |ui| {
            for (theme, label) in [
                (Appearance::System, self.label("Follow system", "跟随系统")),
                (Appearance::Light, self.label("Light", "浅色")),
                (Appearance::Dark, self.label("Dark", "深色")),
            ] {
                if ui.selectable_value(&mut choice, theme, label).clicked() {
                    ui.close();
                }
            }
        });
        if self.saved.theme != choice {
            self.saved.theme = choice;
            ui.ctx().set_theme(choice.preference());
            ui.ctx().request_repaint();
            self.save_hosts();
        }
    }

    fn language_menu(&mut self, ui: &mut egui::Ui) {
        let current = self.saved.language;
        let mut choice = current;
        ui.menu_button(self.label("English", "简体中文"), |ui| {
            for (language, name) in [
                (Language::System, self.label("System", "跟随系统")),
                (Language::English, "English"),
                (Language::Chinese, "简体中文"),
            ] {
                if ui.selectable_label(current == language, name).clicked() {
                    choice = language;
                    ui.close();
                }
            }
        });
        if choice != current {
            self.saved.language = choice;
            self.apply_language();
            self.save_hosts();
        }
    }

    fn label(&self, en: &'static str, zh: &'static str) -> &'static str {
        if self.chinese { zh } else { en }
    }

    fn pairing(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            appearance::masthead(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.language_menu(ui);
                self.appearance_menu(ui);
            });
        });
        #[cfg(target_os = "android")]
        self.incoming_banner(ui);
        ui.add_space(30.);
        ui.heading(self.label("Connect to Pi Desktop", "连接 Pi 桌面端"));
        ui.label(
            egui::RichText::new(self.label(
                "Open Settings › Mobile on your desktop to find the pairing code and link.",
                "在桌面端打开「设置 › 移动端」，即可看到配对二维码和链接。",
            ))
            .color(ui.visuals().weak_text_color()),
        );
        ui.add_space(14.);
        #[cfg(target_os = "android")]
        if self.identity.is_none() {
            if ui
                .button(self.label("Retry device storage", "重试设备存储"))
                .clicked()
            {
                match self.load_android() {
                    Ok(()) => self.error.clear(),
                    Err(e) => {
                        self.identity = None;
                        self.error = e.to_string();
                    }
                }
            }
            return;
        }
        #[cfg(target_os = "android")]
        {
            if appearance::primary(ui, self.label("Scan to connect", "扫码连接"), true)
                && let Some(app) = &self.activity
            {
                match crate::scanner::Scan::open(app, ui.ctx()) {
                    Ok(scan) => {
                        self.error.clear();
                        self.scanner = Some(scan);
                    }
                    Err(_) => {
                        self.error = self
                            .label(
                                "Could not open the camera. You can paste a pairing link below.",
                                "无法打开相机，可在下方粘贴配对链接。",
                            )
                            .into()
                    }
                }
            }
            ui.add_space(14.);
        }
        ui.label(egui::RichText::new(self.label("Pairing link", "配对链接")).strong());
        ui.add(
            egui::TextEdit::singleline(&mut self.invite)
                .password(true)
                .hint_text("pidesk://pair#…")
                .margin(egui::Margin::symmetric(12, 12))
                .desired_width(f32::INFINITY),
        );
        if appearance::primary(
            ui,
            self.label("Pair desktop", "配对桌面端"),
            !self.invite.trim().is_empty(),
        ) {
            match PairOffer::decode(&self.invite) {
                Ok(offer) => self.connect(ui.ctx(), Destination::Pair(offer)),
                Err(e) => self.error = e.to_string(),
            }
        }
        #[cfg(target_os = "android")]
        if ui
            .add(
                egui::Button::new(self.label("Paste pairing link", "粘贴配对链接"))
                    .frame(false)
                    .min_size(egui::vec2(ui.available_width(), 44.)),
            )
            .clicked()
            && let Some(app) = &self.activity
        {
            match crate::android::pairing_text(app, true) {
                Ok(Some(link)) => {
                    self.invite = link;
                    self.error.clear();
                }
                Ok(None) => self.error = "The clipboard has no Pi pairing link.".into(),
                Err(e) => self.error = e.to_string(),
            }
        }
        if !self.saved.hosts.is_empty() {
            ui.add_space(20.);
            ui.label(egui::RichText::new(self.label("Saved computers", "已配对的电脑")).strong());
            ui.separator();
        }
        let mut reconnect = None;
        let mut forget = None;
        for host in &self.saved.hosts {
            ui.horizontal(|ui| {
                if ui.button(&host.host_name).clicked() {
                    reconnect = Some(host.clone());
                }
                if ui
                    .add(
                        egui::Button::new(self.label("Forget", "移除"))
                            .frame(false)
                            .min_size(egui::vec2(48., 44.)),
                    )
                    .clicked()
                {
                    forget = Some(host.host_id.clone());
                }
            });
        }
        if let Some(id) = forget {
            self.saved.hosts.retain(|host| host.host_id != id);
            self.drafts.retain(|(host, _), _| host != &id);
            if self.saved.active_host_id.as_ref() == Some(&id) {
                self.saved.active_host_id = None;
            }
            self.save_hosts();
        }
        if let Some(host) = reconnect {
            self.connect(ui.ctx(), Destination::Known(host));
        }
    }

    fn open_files(&mut self, target: Option<crate::workspace_files::Target>) {
        let (Some(key), Some(link)) = (&self.session, &self.link) else {
            return;
        };
        let mut files = crate::workspace_files::Browser::new(key, target);
        if let crate::workspace_files::Action::Load(method, args) = files.request() {
            link.request(method, args);
        }
        self.files = Some(files);
    }

    fn file_screen(&mut self, ui: &mut egui::Ui) {
        use crate::workspace_files::{Action, insert_paths};
        let Some(browser) = &mut self.files else {
            return;
        };
        match browser.show(ui, self.operator, self.chinese) {
            Some(Action::Close) => self.files = None,
            Some(Action::Load(method, args)) => {
                if let Some(link) = &self.link {
                    link.request(method, args)
                }
            }
            Some(action @ (Action::Append(_) | Action::Insert(_))) => {
                self.files = None;
                let (Some(host), Some(key)) = (&self.saved.active_host_id, &self.session) else {
                    return;
                };
                let id = egui::Id::new(("compose", host, key)).with("input");
                let draft = self.drafts.entry((host.clone(), key.clone())).or_default();
                let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                let cursor = match action {
                    Action::Insert(paths) => {
                        let cursor = state
                            .cursor
                            .char_range()
                            .map_or_else(|| draft.text.chars().count(), |r| r.primary.index);
                        insert_paths(&mut draft.text, cursor, &paths)
                    }
                    Action::Append(s) => {
                        let end = draft.text.trim_end().len();
                        draft.text.truncate(end);
                        if !draft.text.is_empty() {
                            draft
                                .text
                                .push_str(if s.starts_with('@') { " " } else { "\n\n" });
                        }
                        draft.text.push_str(&s);
                        draft.text.chars().count()
                    }
                    _ => unreachable!(),
                };
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(cursor),
                    )));
                egui::TextEdit::store_state(ui.ctx(), id, state);
                ui.data_mut(|data| data.insert_temp(id.with("reveal"), cursor));
                draft.attempt = None;
            }
            None => {}
        }
    }

    fn review_screen(&mut self, ui: &mut egui::Ui) {
        use crate::review::Action;
        let Some(review) = &mut self.review else {
            return;
        };
        match review.show(ui, &mut self.review_comments, self.operator, self.chinese) {
            Some(Action::Close) => self.review = None,
            Some(Action::Load(args)) => {
                if let Some(link) = &self.link {
                    link.request("review.diff", args);
                }
            }
            Some(Action::Insert(text)) => {
                if let (Some(host), Some(key)) = (&self.saved.active_host_id, &self.session) {
                    let draft = self.drafts.entry((host.clone(), key.clone())).or_default();
                    let base = draft.text.trim_end();
                    draft.text = if base.is_empty() {
                        text
                    } else {
                        format!("{base}\n\n{text}")
                    };
                    draft.attempt = None;
                }
                self.review = None;
            }
            Some(Action::Commit) => {
                self.review = None;
                let (Some(link), Some(key)) = (&self.link, &self.session) else {
                    return;
                };
                let bytes = match pi_remote_protocol::random::<16>() {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        self.error = e.to_string();
                        return;
                    }
                };
                let prompt = self.label(
                    "Please inspect the current git working tree (git status and git diff), draft a concise commit message matching this repo's conventions, and create the commit.",
                    "请检查当前 Git 工作区改动（git status 与 git diff），按仓库提交规范拟定简明准确的 Commit 信息并完成提交。",
                );
                let mode = if self.timeline.state["running"] == true {
                    "followUp"
                } else {
                    "prompt"
                };
                link.request("turn.send", json!({
                    "sessionKey":key, "text":prompt, "mode":mode,
                    "clientMessageId":format!("review-commit-{}",pi_remote_protocol::encode(bytes)),
                }));
            }
            None => {}
        }
    }

    fn navigation(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let label = if self.project.is_some() {
                self.label("Back", "返回")
            } else {
                self.label("Disconnect", "断开连接")
            };
            if ui
                .add_enabled(!self.loading, egui::Button::new(label).frame(false))
                .clicked()
            {
                self.back();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.project.is_none() && self.session.is_none() {
                    self.appearance_menu(ui);
                }
                if let Some(key) = self.session.as_deref()
                    && self.detail.is_none()
                    && self.branches.is_none()
                {
                    if ui
                        .add_enabled(
                            !self.loading,
                            egui::Button::new(self.label("Review", "审查")).frame(false),
                        )
                        .clicked()
                    {
                        let turn = self.timeline.turns.last().and_then(|t| t["id"].as_str());
                        let mut review = crate::review::Review::new(key, turn, None, "git");
                        if let Some(link) = &self.link {
                            link.request("review.diff", review.request());
                        }
                        self.review = Some(review);
                    }
                } else if self.session.is_none() && !self.host.is_empty() {
                    let label = self.label("Search sessions", "搜索会话");
                    if appearance::search_button(ui, label).clicked() {
                        self.search = Some(crate::inbox_search::Search::new(self.project.clone()));
                    }
                }
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&self.host)
                            .size(13.)
                            .color(ui.visuals().weak_text_color()),
                    )
                    .truncate(),
                );
            });
        });
        ui.separator();
        ui.add_space(7.);
        let title = if self.detail.is_some() {
            self.label("Tool details", "工具详情")
        } else if self.branches.is_some() {
            self.label("Branches", "会话分支")
        } else if self.session.is_some() {
            &self.title
        } else if let Some((_, title)) = &self.project {
            title
        } else if self.host.is_empty() {
            self.label("Connecting…", "正在连接…")
        } else {
            self.label("Projects", "项目")
        };
        if let Some(key) = self
            .session
            .as_ref()
            .filter(|_| self.detail.is_none() && self.branches.is_none())
        {
            let open = ui
                .horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let branch = ui.add_enabled(
                            !self.loading,
                            egui::Button::new(
                                egui::RichText::new(self.label("Branches", "会话分支")).size(13.),
                            )
                            .frame(false),
                        );
                        let model = ui.add_enabled(
                            !self.loading,
                            egui::Button::new(
                                egui::RichText::new(self.label("Model", "模型")).size(13.),
                            )
                            .frame(false),
                        );
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(title).heading()).truncate(),
                            );
                        });
                        (branch.clicked(), model.clicked())
                    })
                    .inner
                })
                .inner;
            if open.1 {
                let mut picker = crate::model_picker::Picker::new(key.clone());
                let action = picker.refresh();
                self.models = Some(picker);
                self.model_action(action);
            } else if open.0 {
                self.request("session.branches", json!({"sessionKey":key}));
            }
        } else if let Some((id, _)) = &self.project
            && self.operator
            && self.session_create
            && self.session.is_none()
        {
            let create = ui
                .horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let create = appearance::message_action(
                            ui,
                            self.label("New session", "新建会话"),
                            !self.loading,
                        );
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(title).heading()).wrap());
                        });
                        create
                    })
                    .inner
                })
                .inner;
            if create {
                self.request("session.create", json!({"projectId":id}));
            }
        } else {
            ui.heading(title);
        }
        if self.loading {
            ui.spinner();
        }
    }

    fn projects(&mut self, ui: &mut egui::Ui) {
        if !self.host.is_empty()
            && ui
                .add_enabled(
                    !self.loading,
                    egui::Button::new(self.label("Refresh projects", "刷新项目")),
                )
                .clicked()
        {
            self.request("project.list", json!({}));
        }
        for p in &self.projects {
            let Some(id) = p["id"].as_str() else { continue };
            let name = p["name"].as_str().unwrap_or(id);
            if appearance::row(
                ui,
                name,
                p["branch"].as_str().unwrap_or(""),
                true,
                None,
                None,
            )
            .clicked()
            {
                self.project = Some((id.into(), name.into()));
            }
        }
        if !self.loading && self.projects.is_empty() {
            ui.label(self.label(
                "Share a project in the desktop Mobile access settings.",
                "在桌面端的移动访问设置中共享项目。",
            ));
        }
    }

    fn sessions(&mut self, ui: &mut egui::Ui) {
        let Some((project, _)) = &self.project else {
            return;
        };
        let mut rows = self
            .sessions
            .iter()
            .filter(|s| s["projectId"] == *project)
            .peekable();
        if !self.loading && rows.peek().is_none() {
            ui.label(self.label("No sessions in this project.", "此项目暂无会话。"));
        }
        let now = chrono::Local::now();
        for s in rows {
            let original = s["title"].as_str().unwrap_or("");
            let title = match original {
                "New session" => self.label("New session", "新会话"),
                "" => self.label("Session", "会话"),
                value => value,
            };
            let preview = s["preview"]
                .as_str()
                .filter(|p| *p != original)
                .unwrap_or("");
            let visuals = ui.visuals();
            let (subtitle, color) = match s["status"].as_str() {
                Some("running") => (
                    self.label("Running", "运行中"),
                    Some(visuals.hyperlink_color),
                ),
                Some("needsInput") => (
                    self.label("Waiting for input", "等待输入"),
                    Some(visuals.warn_fg_color),
                ),
                Some("failed") => (
                    self.label("Failed", "运行失败"),
                    Some(visuals.error_fg_color),
                ),
                _ => (preview, None),
            };
            let age = appearance::updated_at(s, now, self.chinese);
            let Some(key) = s["sessionKey"].as_str() else {
                continue;
            };
            let row = |ui: &mut egui::Ui| {
                appearance::row(ui, title, subtitle, !self.loading, age.as_deref(), color)
            };
            let (response, manage) = if self.operator {
                ui.allocate_ui_with_layout(
                    egui::vec2(
                        ui.available_width(),
                        if subtitle.is_empty() { 48. } else { 66. },
                    ),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let menu = appearance::rename_button(
                            ui,
                            !self.loading,
                            self.label("Rename session", "重命名会话"),
                        );
                        let body = row(ui);
                        ui.painter().hline(
                            body.rect.right()..=menu.rect.right(),
                            body.rect.bottom(),
                            ui.visuals().widgets.noninteractive.bg_stroke,
                        );
                        (body, menu.clicked())
                    },
                )
                .inner
            } else {
                (row(ui), false)
            };
            if self.operator && (manage || response.secondary_clicked()) {
                self.rename = Some(crate::rename::Rename::new(key, title));
                break;
            }
            if response.clicked() {
                self.session = Some(key.into());
                self.title = title.into();
                self.request("session.open", json!({"sessionKey":key}));
                break;
            }
        }
    }

    fn composer(&mut self, ui: &mut egui::Ui) {
        let (Some(host), Some(key)) = (&self.saved.active_host_id, &self.session) else {
            return;
        };
        ui.add_space(6.);
        if !self.operator {
            self.queue_open = false;
            let (files, tools) = ui
                .horizontal(|ui| {
                    ui.weak(self.label("Read-only access", "只读访问"));
                    (
                        ui.button(self.label("Files", "文件")).clicked(),
                        ui.button(self.label("Tools", "工具")).clicked(),
                    )
                })
                .inner;
            if files {
                self.open_files(None);
            }
            if tools {
                self.open_tools();
            }
            return;
        }
        let zh = self.chinese;
        let running = self.timeline.state["running"] == true;
        let draft = self.drafts.entry((host.clone(), key.clone())).or_default();
        let hint = if zh { "输入消息…" } else { "Message…" };
        let action = match (running, zh) {
            (true, true) => "立即引导",
            (true, false) => "Steer",
            (false, true) => "发送",
            (false, false) => "Send",
        };
        let mut choice = None;
        let mut stop = false;
        let session = egui::Id::new(("compose", host, key));
        let mut browse = false;
        let mut browse_commands = false;
        #[cfg(target_os = "android")]
        let mut open_attach = false;
        // Keep room for a readable draft beside the three attachment/command controls and Send.
        let width = ui.available_width();
        let stacked = width < 267.
            || (width < 376. && (!draft.attachments.is_empty() || draft.text.contains('\n')));
        let queue = &self.timeline.state["queue"];
        {
            let queued = crate::queue::messages(queue, "steering")
                .chain(crate::queue::messages(queue, "followUp"));
            let mut queued = queued.peekable();
            if let Some(&first) = queued.peek() {
                let count = queued.count();
                let title = if zh {
                    format!("排队中 · {count}")
                } else {
                    format!("Queued · {count}")
                };
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !draft.editing_queue && !draft.sending,
                            egui::Button::new(title),
                        )
                        .clicked()
                    {
                        self.queue_open = true;
                    }
                    ui.add(egui::Label::new(egui::RichText::new(first).small().weak()).truncate());
                });
            } else {
                self.queue_open = false;
            }
        }
        if let Some(pick) =
            crate::queue::picker(ui, session.with("queue"), queue, zh, &mut self.queue_open)
            && let Some(link) = &self.link
        {
            let (index, discard_restored) = match pick {
                crate::queue::Pick::Edit(i) => (Some(i), false),
                crate::queue::Pick::Remove(i) => (Some(i), true),
                crate::queue::Pick::RestoreAll => (None, false),
            };
            draft.editing_queue = true;
            let mut args = json!({"sessionKey":key});
            if let Some(i) = index {
                args["index"] = i.into();
            }
            link.dispatch(Action {
                method: "turn.dequeue",
                args,
                discard_restored,
                tools_generation: None,
                upload: None,
            });
        }
        egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(16)
            .inner_margin(6)
            .show(ui, |ui| {
                let mut thumb_request = None;
                draft.chips(ui, zh, |ui, path| {
                    if self.photos.tile(ui, path, 42., &mut thumb_request) {
                        self.attachment_preview = Some(self.photos.open(path, self.link.as_ref()));
                    }
                });
                if let (Some(path), Some(link)) = (thumb_request, &self.link) {
                    link.request("attachment.get", json!({"path":path}));
                }
                let can_send = Draft::can_send;
                if stacked {
                    appearance::message_field(ui, &mut draft.text, hint, session, running);
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 44.),
                    egui::Layout::right_to_left(egui::Align::Min),
                    |ui| {
                        if appearance::message_action(ui, action, can_send(draft)) {
                            choice = Some(if running { "steer" } else { "prompt" });
                        }
                        let files = ui.add_enabled(
                            !draft.sending && !draft.editing_queue,
                            egui::Button::new("@")
                                .min_size(egui::vec2(44., 44.))
                                .frame(false),
                        );
                        files.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                if zh { "项目文件" } else { "Project files" },
                            )
                        });
                        browse = files.clicked();
                        let commands = ui.add_enabled(
                            !draft.sending && !draft.editing_queue,
                            egui::Button::new("/")
                                .min_size(egui::vec2(44., 44.))
                                .frame(false),
                        );
                        commands.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                if zh { "命令" } else { "Commands" },
                            )
                        });
                        browse_commands = commands.clicked();
                        #[cfg(target_os = "android")]
                        {
                            let button = ui.add_enabled(
                                !draft.sending && !draft.editing_queue,
                                egui::Button::new("+").min_size(egui::vec2(44., 44.)),
                            );
                            let label = if zh {
                                "添加附件"
                            } else {
                                "Add attachments"
                            };
                            button.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    button.enabled(),
                                    label,
                                )
                            });
                            open_attach = button.on_hover_text(label).clicked();
                        }
                        if !stacked {
                            ui.vertical(|ui| {
                                appearance::message_field(ui, &mut draft.text, hint, session, false)
                            });
                        }
                    },
                );
                if running {
                    ui.horizontal(|ui| {
                        stop = ui
                            .add_enabled(
                                !draft.editing_queue,
                                egui::Button::new(if zh { "停止" } else { "Stop" }).frame(false),
                            )
                            .clicked();
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), 44.),
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if ui
                                    .add_enabled(
                                        can_send(draft),
                                        egui::Button::new(if zh {
                                            "加入队列"
                                        } else {
                                            "Queue"
                                        })
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    choice = Some("followUp");
                                }
                            },
                        );
                    });
                }
            });
        let id = session.with("input");
        if browse_commands {
            let state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            self.command_caret = Some(crate::slash::caret(&state, &draft.text));
            self.commands.open();
            self.load_commands(false);
            return;
        }
        if choice.is_some() && crate::slash::builtin(draft.text.trim()) {
            let name = draft.text.trim().to_owned();
            self.pick_command(ui, name, true);
            return;
        }
        if !browse
            && choice.is_none()
            && !draft.sending
            && !draft.editing_queue
            && draft.text.contains('/')
            && let Some(state) = egui::TextEdit::load_state(ui.ctx(), id)
            && let Some(range) =
                crate::slash::token(&draft.text, crate::slash::caret(&state, &draft.text))
        {
            if self.commands.needs_initial()
                && let Some(link) = &self.link
                && self.commands.should_fetch(false)
            {
                link.request("command.list", json!({"sessionKey":key}));
            }
            if let Some(name) = self.commands.inline(ui, &draft.text[range], zh) {
                self.pick_command(ui, name, false);
                return;
            }
        }
        #[cfg(target_os = "android")]
        {
            self.attach_sheet |= open_attach;
            if self.attach_sheet {
                let mut choice = None;
                let modal =
                    egui::Modal::new(egui::Id::new("attachment-picker")).show(ui.ctx(), |ui| {
                        ui.set_width((ui.ctx().content_rect().width() - 68.).clamp(150., 320.));
                        ui.heading(if zh {
                            "添加附件"
                        } else {
                            "Add attachments"
                        });
                        for (kind, en, cn) in [
                            ("photo", "Photos", "照片"),
                            ("camera", "Camera", "相机"),
                            ("file", "Attach file", "添加文件"),
                        ] {
                            if ui
                                .add_sized(
                                    [ui.available_width(), 44.],
                                    egui::Button::new(if zh { cn } else { en }),
                                )
                                .clicked()
                            {
                                choice = Some(kind);
                            }
                        }
                        if ui.button(if zh { "取消" } else { "Cancel" }).clicked() {
                            self.attach_sheet = false;
                        }
                    });
                if modal.should_close() {
                    self.attach_sheet = false;
                }
                if let Some(kind) = choice {
                    self.attach_sheet = false;
                    self.choose_attachment(kind);
                }
                return;
            }
        }
        if browse {
            self.open_files(None);
            return;
        }
        if stop && let Some(link) = &self.link {
            draft.editing_queue = true;
            link.request("turn.abort", json!({"sessionKey":key}));
        }
        if let Some(mode) = choice
            && let Some(link) = &self.link
        {
            let message = draft.message();
            let prior = draft
                .attempt
                .as_ref()
                .filter(|(_, text, _)| text == &message);
            let (id, mode) = if let Some((id, _, mode)) = prior {
                (id.clone(), *mode)
            } else {
                let Ok(random) = pi_remote_protocol::random::<16>() else {
                    self.error = self
                        .label("Could not prepare the message", "无法准备消息")
                        .into();
                    return;
                };
                (pi_remote_protocol::encode(random), mode)
            };
            draft.attempt = Some((id.clone(), message.clone(), mode));
            draft.sending = true;
            self.error.clear();
            link.request(
                "turn.send",
                json!({"sessionKey":key,"text":message,"mode":mode,"clientMessageId":id}),
            );
        }
    }

    fn history(&mut self, ui: &mut egui::Ui) {
        let Some(key) = self.session.as_deref() else {
            return;
        };
        ui.set_min_width(ui.available_width());
        let mut action = None;
        if !self.loading
            && self.timeline.turns.is_empty()
            && let Some((folder, name)) = &self.project
        {
            ui.add_space(16.);
            ui.weak(self.label("Working directory", "工作目录"));
            egui::CollapsingHeader::new(egui::RichText::new(name).strong())
                .id_salt(("working-directory", key))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(folder).monospace().small()).wrap(),
                    );
                });
        }
        if self.timeline.older
            && ui
                .add_enabled(
                    !self.loading,
                    egui::Button::new(self.label("Earlier turns", "加载更早的对话")),
                )
                .clicked()
            && let Some(anchor) = self
                .timeline
                .turns
                .first()
                .and_then(|t| t["anchor"].as_str())
        {
            action = Some((
                "turn.page",
                json!({"sessionKey":key, "before":anchor, "limit":20}),
            ));
        }
        for (index, turn) in self.timeline.turns.iter().enumerate() {
            let later = self.timeline.turns.len() - index - 1;
            ui.add_space(12.);
            if let Some(prompt) = turn["user"]["text"].as_str().filter(|s| !s.is_empty()) {
                let (text, paths) = attachment_preview::split(prompt);
                let mut request = None;
                let mut open = None;
                let photos: Vec<_> = paths
                    .iter()
                    .copied()
                    .filter(|p| attachment_photos::is_photo(p))
                    .collect();
                if !photos.is_empty() {
                    let edge = if photos.len() == 1 {
                        120.
                    } else {
                        ((ui.available_width() - 24.) / 4.).clamp(38., 68.)
                    };
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), edge),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            egui::ScrollArea::horizontal()
                                .id_salt(("photos", index))
                                .auto_shrink([true, true])
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        for path in photos {
                                            if self.photos.tile(ui, path, edge, &mut request) {
                                                open = Some(path);
                                            }
                                        }
                                    });
                                });
                        },
                    );
                }
                for path in paths
                    .into_iter()
                    .filter(|p| !attachment_photos::is_photo(p))
                {
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 44.),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let name = attachment_preview::label(path);
                            if ui
                                .add(
                                    egui::Button::new(name.as_ref())
                                        .truncate()
                                        .corner_radius(10)
                                        .min_size(egui::vec2(0., 44.)),
                                )
                                .on_hover_text(name.as_ref())
                                .clicked()
                            {
                                open = Some(path);
                            }
                        },
                    );
                }
                if let Some(path) = open {
                    self.attachment_preview = Some(self.photos.open(path, self.link.as_ref()));
                }
                if let (Some(path), Some(link)) = (request, &self.link) {
                    link.request("attachment.get", json!({"path":path}));
                }
                if !text.is_empty() {
                    let response = appearance::user_message(ui, &text);
                    if response.secondary_clicked() {
                        self.navigation =
                            Some(crate::reader::Reader::new(turn, true).menu(turn, later));
                    } else if response.clicked() {
                        self.reader = Some(crate::reader::Reader::new(turn, true));
                    }
                }
            }
            for step in turn["steps"].as_array().into_iter().flatten() {
                match step["kind"].as_str() {
                    Some("tool") => {
                        let node = &step["node"];
                        let title = node["title"].as_str().unwrap_or("Tool");
                        let name = if node["template"] == "read"
                            && title
                                .rsplit(['/', '\\'])
                                .next()
                                .is_some_and(|s| s.starts_with("pi-clipboard-"))
                        {
                            let verb = if self.chinese { "读取" } else { "Read" };
                            std::borrow::Cow::Owned(format!(
                                "{verb} · {}",
                                attachment_preview::label(title)
                            ))
                        } else {
                            std::borrow::Cow::Borrowed(title)
                        };
                        if ui
                            .add_enabled(!self.loading, egui::Button::new(name.as_ref()).truncate())
                            .on_hover_text(title)
                            .clicked()
                        {
                            action = Some((
                                "turn.toolDetail",
                                json!({"sessionKey":key,"toolCallId":step["toolCallId"]}),
                            ));
                        }
                    }
                    Some("prose") => {
                        crate::markdown::show(
                            ui,
                            &mut self.markdown,
                            step["text"].as_str().unwrap_or(""),
                            self.chinese,
                        );
                    }
                    Some("thinking") => {
                        ui.push_id((&turn["anchor"], &step["id"]), |ui| {
                            ui.collapsing(self.label("Thinking", "思考过程"), |ui| {
                                ui.label(step["text"].as_str().unwrap_or(""));
                            });
                        });
                    }
                    _ => {}
                }
            }
            if let Some(answer) = turn["answer"].as_str().filter(|s| !s.is_empty()) {
                let response = ui
                    .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                        // Links and code-block buttons keep their own input. Plain prose opens the reader.
                        ui.style_mut().interaction.selectable_labels = false;
                        crate::markdown::show(ui, &mut self.markdown, answer, self.chinese);
                    })
                    .response;
                if response.secondary_clicked() {
                    self.navigation =
                        Some(crate::reader::Reader::new(turn, false).menu(turn, later));
                } else if response.clicked() {
                    self.reader = Some(crate::reader::Reader::new(turn, false));
                }
            }
            for file in turn["files"].as_array().into_iter().flatten() {
                if let Some(path) = file["path"].as_str()
                    && ui
                        .button(format!(
                            "{path}   +{}  −{}",
                            file["add"].as_u64().unwrap_or(0),
                            file["del"].as_u64().unwrap_or(0)
                        ))
                        .clicked()
                {
                    let mut review =
                        crate::review::Review::new(key, turn["id"].as_str(), Some(path), "turn");
                    if let Some(link) = &self.link {
                        link.request("review.diff", review.request());
                    }
                    self.review = Some(review);
                }
            }
            if turn["status"] == "aborted" || turn["error"]["kind"] == "aborted" {
                ui.weak(self.label("Stopped", "已停止"));
            } else if let Some(error) = turn["error"]["text"].as_str() {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        }
        if self.timeline.state["running"] == true {
            appearance::generation_status(ui, self.label("Generating reply…", "正在生成回复…"));
        }
        if let Some((method, args)) = action {
            self.request(method, args);
        }
    }
}

impl eframe::App for Companion {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    #[cfg(target_os = "android")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let Some(app) = self.activity.as_ref() else {
            return;
        };
        use android_activity::ndk::configuration::UiModeNight;
        let (system_dark, visible_bottom) = crate::android::window_state(app)
            .unwrap_or_else(|_| (app.config().ui_mode_night() == UiModeNight::Yes, i32::MAX));
        input.system_theme = Some(if system_dark { egui::Theme::Dark } else { egui::Theme::Light });
        let dark = match self.saved.theme {
            Appearance::System => system_dark,
            Appearance::Dark => true,
            Appearance::Light => false,
        };
        let Some(window) = app.native_window() else {
            return;
        };
        let mode = (system_dark, dark, window.width());
        if self.bar_mode != Some(mode) {
            self.bar_mode = Some(mode);
            crate::android::update_system_bars(app, dark, ctx);
            ctx.request_repaint();
        }
        self.system_chinese = app.config().language().as_deref() == Some("zh");
        let rect = app.content_rect();
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return;
        }
        let scale = input.viewport().native_pixels_per_point.unwrap_or(1.) * ctx.zoom_factor();
        input.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
            left: rect.left.max(0) as f32 / scale,
            top: rect.top.max(crate::android::status_bar_inset()) as f32 / scale,
            right: (window.width() - rect.right).max(0) as f32 / scale,
            bottom: (window.height() - rect.bottom.min(visible_bottom.max(0))).max(0) as f32 / scale,
        }));
        self.apply_language();
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        #[cfg(target_os = "android")]
        {
            // The status bar is transparent. Paint the inset with the same palette
            // as the page while keeping the interactive layout inside the safe area.
            let mut inset = ctx.viewport_rect();
            inset.max.y = ctx.content_rect().top();
            if inset.height() > 0. {
                egui::Painter::new(ctx.clone(), egui::LayerId::background(), inset)
                    .rect_filled(inset, 0., ctx.style().visuals.panel_fill);
            }
        }
        if let Some(host) = self.resume.take() {
            self.connect(ctx, Destination::Known(host));
        }
        self.receive();
        self.photos.advance(ctx, &mut self.decoder);
        #[cfg(target_os = "android")]
        {
            self.update_incoming(ctx);
            self.update_attachments(ctx);
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(ctx.style().visuals.panel_fill)
                    .inner_margin(egui::Margin::symmetric(20, 14)),
            )
            .show(ctx, |ui| {
                #[cfg(target_os = "android")]
                if let Some(scan) = &mut self.scanner {
                    use crate::scanner::Outcome;
                    if let Some(outcome) = scan.show(ui, self.chinese) {
                        self.scanner.take();
                        match outcome {
                            Outcome::Pair(offer) => self.connect(ctx, Destination::Pair(offer)),
                            Outcome::Cancelled => (),
                            Outcome::Denied => {
                                self.error = self.label(
                                    "Camera access is required to scan. You can also paste the pairing link.",
                                    "扫码需要相机权限，也可在下方粘贴配对链接。",
                                ).into();
                            }
                            Outcome::Invalid => {
                                self.error = self.label(
                                    "This QR code is not a Pi Desktop pairing code.",
                                    "这个二维码不是 Pi 桌面端的配对码。",
                                ).into();
                            }
                            Outcome::Unavailable => {
                                self.error = self.label(
                                    "Camera unavailable. Try again or paste the pairing link.",
                                    "相机不可用，请重试或粘贴配对链接。",
                                ).into();
                            }
                        }
                        ctx.request_repaint();
                    }
                    return;
                }
                if let Some(panel) = &mut self.tools {
                    use crate::tools_panel::Action;
                    match panel.show(ui, self.chinese, self.operator) {
                        Some(Action::Back) => self.tools = None,
                        Some(Action::Apply(req)) => self.tool_requests(req),
                        Some(Action::Reload) => {
                            let req = panel.requests();
                            self.tool_requests(req);
                        }
                        None => {}
                    }
                    return;
                }
                if self.commands.open {
                    match self.commands.screen(ui, self.chinese, self.operator) {
                        Some(crate::slash::Action::Close) => {
                            self.commands.open = false;
                            self.command_caret = None;
                        }
                        Some(crate::slash::Action::Retry) => self.load_commands(true),
                        Some(crate::slash::Action::Pick(name)) => {
                            self.pick_command(ui, name, false)
                        }
                        None => {}
                    }
                    return;
                }
                if let Some(picker) = &mut self.models {
                    let action = picker.show(ui, self.operator, self.chinese);
                    self.model_action(action);
                } else if let Some(preview) = &mut self.attachment_preview {
                    preview.advance(ctx, &mut self.decoder);
                    if preview.show(ui, self.chinese) {
                        let closed = self.attachment_preview.take().unwrap();
                        self.photos.remember(closed);
                    }
                } else if self.files.is_some() {
                    self.file_screen(ui);
                } else if self.review.is_some() {
                    self.review_screen(ui);
                } else if let Some(reader) = &self.reader {
                    use crate::reader::Action;
                    match reader.show(ui, &mut self.markdown, &self.timeline.turns, self.chinese) {
                        Some(Action::Close) => self.reader = None,
                        Some(Action::Menu(dialog)) => {
                            self.reader = None;
                            self.navigation = Some(dialog);
                        }
                        #[cfg(target_os = "android")]
                        Some(Action::Share(text)) => {
                            if let Some(app) = &self.activity
                                && let Err(error) = crate::android::share_text(app, &text)
                            {
                                self.error = error.to_string();
                            }
                        }
                        None => {}
                    }
                } else if self.link.is_none() {
                    egui::ScrollArea::vertical()
                        .id_salt("pairing")
                        .show(ui, |ui| {
                            self.pairing(ui);
                        });
                } else if self.session.is_none()
                    && let Some(search) = &mut self.search
                {
                    match search.show(
                        ui,
                        &self.projects,
                        &self.sessions,
                        self.chinese,
                        !self.loading,
                    ) {
                        Some(crate::inbox_search::Action::Close) => {
                            let origin = self.search.take().and_then(|s| s.origin);
                            self.project = origin
                                .filter(|(id, _)| self.projects.iter().any(|p| p["id"] == *id));
                        }
                        Some(crate::inbox_search::Action::Open { project, session }) => {
                            let row = &self.sessions[session];
                            let key = row["sessionKey"].as_str().unwrap().to_owned();
                            let p = &self.projects[project];
                            let id = p["id"].as_str().unwrap();
                            self.project =
                                Some((id.into(), p["name"].as_str().unwrap_or(id).into()));
                            self.title = row["title"].as_str().unwrap_or_default().into();
                            self.session = Some(key.clone());
                            self.request("session.open", json!({"sessionKey":key}));
                        }
                        None => {}
                    }
                } else {
                    self.navigation(ui);
                    #[cfg(target_os = "android")]
                    self.incoming_banner(ui);
                    if self.session.is_some() && self.branches.is_none() && self.detail.is_none() {
                        let available_height = ui.available_height();
                        egui::TopBottomPanel::bottom("session-composer")
                            .resizable(false)
                            .show_separator_line(false)
                            .frame(egui::Frame::new().fill(ui.visuals().panel_fill))
                            .show_inside(ui, |ui| {
                                ui.add_enabled_ui(!self.moving, |ui| {
                                    match self.questions.show(
                                        ui,
                                        self.chinese,
                                        self.operator,
                                        available_height,
                                    ) {
                                        Some(crate::questions::Action::Composer) => {
                                            self.composer(ui)
                                        }
                                        Some(crate::questions::Action::Answer(method, args)) => {
                                            if let Some(link) = &self.link {
                                                link.request(method, args)
                                            }
                                        }
                                        None => {}
                                    }
                                })
                            });
                    }
                    let scroll_id = egui::Id::new((
                        &self.project,
                        &self.session,
                        self.detail.is_some(),
                        self.branches.is_some(),
                    ));
                    let viewport = ui.available_rect_before_wrap();
                    ui.scope(|ui| {
                        ui.shrink_clip_rect(viewport);
                        egui::ScrollArea::vertical()
                            .id_salt(scroll_id)
                            .min_scrolled_height(0.)
                            .max_height(viewport.height().max(0.))
                            .stick_to_bottom(
                                self.session.is_some()
                                    && self.detail.is_none()
                                    && self.branches.is_none(),
                            )
                            .show(ui, |ui| {
                                if let Some(detail) = &self.detail {
                                    appearance::tool_detail(ui, detail, self.chinese);
                                } else if let Some(branches) = &self.branches {
                                    if let Some(dialog) = appearance::branches(
                                        ui,
                                        branches,
                                        self.chinese,
                                        self.operator
                                            && !self.loading
                                            && self.timeline.state["running"] != true,
                                    ) {
                                        self.navigation = Some(dialog);
                                    }
                                } else if self.session.is_some() {
                                    self.history(ui);
                                } else if self.project.is_some() {
                                    self.sessions(ui);
                                } else {
                                    self.projects(ui);
                                }
                            });
                    });
                }
                if !self.operator {
                    self.rename = None;
                }
                if let Some(rename) = &mut self.rename
                    && let Some(action) = rename.show(ui, self.chinese)
                {
                    match action {
                        crate::rename::Action::Cancel => self.rename = None,
                        crate::rename::Action::Save(title) => {
                            let args = json!({"sessionKey":rename.key,"title":title});
                            self.request("session.rename", args);
                        }
                    }
                }
                if let Some(dialog) = &mut self.navigation
                    && let Some(key) = self.session.clone()
                    && let Some(action) = dialog.show(
                        ui,
                        &mut self.markdown,
                        self.chinese,
                        self.operator && !self.loading,
                        self.timeline.state["running"] == true,
                    )
                {
                    use crate::navigation::Action;
                    self.navigation = None;
                    match action {
                        Action::Dismiss => {}
                        Action::Edit(text) => {
                            if let Some(host) = &self.saved.active_host_id {
                                let draft = self.drafts.entry((host.clone(), key)).or_default();
                                draft.text = text;
                                draft.attempt = None;
                            }
                        }
                        Action::Fork(anchor) => {
                            self.moving = true;
                            self.request(
                                "session.fork",
                                json!({"sessionKey": key, "anchor": anchor}),
                            );
                        }
                        Action::Rewind(anchor) => {
                            self.moving = true;
                            self.request("turn.rewind", json!({"sessionKey":key,"anchor":anchor}));
                        }
                        Action::Switch(leaf) => {
                            self.moving = true;
                            self.request(
                                "session.switchBranch",
                                json!({"sessionKey":key,"leafId":leaf}),
                            );
                        }
                    }
                }
                if let Some(raw) = crate::markdown::take_file_link(ui.ctx()) {
                    let root = self.project.as_ref().map_or("", |(p, _)| p.as_str());
                    if let Some(target) = crate::workspace_files::Target::link(&raw, root) {
                        self.open_files(Some(target));
                    }
                }
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.error);
                }
            });
        #[cfg(target_os = "android")]
        if let Some(app) = &self.activity {
            ctx.output_mut(|out| {
                out.commands.retain(|command| {
                    if let egui::OutputCommand::CopyText(text) = command {
                        if let Err(e) = crate::android::copy_text(app, text) {
                            self.error = e.to_string();
                        }
                        false
                    } else {
                        true
                    }
                })
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_device_settings_follow_the_system_until_an_override_is_saved() {
        let mut saved: HostList = serde_json::from_value(json!({"hosts":[], "language":"zh"})).unwrap();
        assert_eq!(saved.theme, Appearance::System);
        for choice in [Appearance::Dark, Appearance::Light, Appearance::System] {
            saved.theme = choice;
            let restored: HostList = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
            assert_eq!(restored.theme, choice);
            assert!(restored.language == Language::Chinese);
        }
    }

    #[test]
    fn composer_stays_inside_the_phone_and_leaves_space_for_history_above_the_keyboard() {
        for width in [240., 320., 400.] {
            for chinese in [false, true] {
                let ctx = egui::Context::default();
                let mut phone = Companion::new(&ctx).unwrap();
                phone.saved.active_host_id = Some("desktop".into());
                phone.session = Some("chat".into());
                phone.operator = true;
                phone.chinese = chinese;
                let input = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 360.));
                for (running, long) in [(false, false), (false, true), (true, true)] {
                    phone.timeline.state = json!({"running":running});
                    phone
                        .drafts
                        .entry(("desktop".into(), "chat".into()))
                        .or_default()
                        .text = if long {
                        "这个文件改好了吗？ Check the test results.\n".repeat(50)
                    } else {
                        "Hi".into()
                    };
                    let mut size = egui::Vec2::ZERO;
                    // egui retains panel sizes across frames, including when a run changes state.
                    for _ in 0..3 {
                        let _ = ctx.run(
                            egui::RawInput {
                                screen_rect: Some(input),
                                ..Default::default()
                            },
                            |ctx| {
                                egui::CentralPanel::default()
                                    .frame(
                                        egui::Frame::new()
                                            .inner_margin(egui::Margin::symmetric(20, 14)),
                                    )
                                    .show(ctx, |ui| {
                                        let panel = egui::TopBottomPanel::bottom("composer-test")
                                            .resizable(false)
                                            .show_separator_line(false)
                                            .frame(egui::Frame::NONE)
                                            .show_inside(ui, |ui| phone.composer(ui));
                                        size = panel.response.rect.size();
                                    });
                            },
                        );
                    }
                    assert!(
                        size.x <= width + 1.,
                        "composer overflow at {width}: {size:?}"
                    );
                    assert!(
                        size.y < 190.,
                        "composer covered history at {width}: {size:?}"
                    );
                    if width >= 300. && !long && !running {
                        assert!(
                            size.y < 82.,
                            "single-line draft occupied two rows at {width}: {size:?}"
                        );
                    }
                }
            }
        }
    }
}
