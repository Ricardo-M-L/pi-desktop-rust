use crate::{
    rpc::{Event, Worker},
    sessions::{Row, Transcript, message_text},
    storage::Paths,
};
use anyhow::{Context, Result, bail};
use base64::Engine;
use eframe::egui;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};

pub struct Dialog {
    pub req: Value,
    pub input: String,
}
pub struct Chat {
    pub root: PathBuf,
    pub file: Option<PathBuf>,
    pub title: String,
    pub history: Transcript,
    pub tail: Vec<Row>,
    pub partial: String,
    pub draft: String,
    pub attachments: Vec<PathBuf>,
    pub busy: bool,
    pub worker: Option<Worker>,
    pub model: String,
    pub provider: String,
    pub thinking: String,
    pub models: Vec<(String, String)>,
    pub levels: Vec<String>,
    pub stats: Value,
    pub context: Value,
    pub resources: Value,
    pub tools: Value,
    pub leaf: Option<Option<String>>,
    pub visible_turns: usize,
    pub tree_preview: Option<String>,
    pub tree_users_only: bool,
    pub context_requested: bool,
    pub dialog: VecDeque<Dialog>,
    pub error: String,
    pub notice: String,
    pub refresh: bool,
    pub load_file: bool,
    pub generation: u64,
    pub commands: Vec<String>,
    pub widget: HashMap<String, String>,
    pub search: String,
    pub sent: Vec<String>,
    pub queued: Vec<String>,
    pub last_prompt: String,
    pending: HashMap<String, Value>,
}
impl Chat {
    pub fn new(root: PathBuf, file: Option<PathBuf>, title: String) -> Self {
        Self {
            root,
            file,
            title,
            history: Transcript::default(),
            tail: vec![],
            partial: String::new(),
            draft: String::new(),
            attachments: vec![],
            busy: false,
            worker: None,
            model: String::new(),
            provider: String::new(),
            thinking: String::new(),
            models: vec![],
            levels: vec![],
            stats: Value::Null,
            context: Value::Null,
            resources: Value::Null,
            tools: Value::Null,
            leaf: None,
            visible_turns: 10,
            tree_preview: None,
            tree_users_only: false,
            context_requested: false,
            dialog: VecDeque::new(),
            error: String::new(),
            notice: String::new(),
            refresh: false,
            load_file: false,
            generation: 0,
            commands: vec![],
            widget: HashMap::new(),
            search: String::new(),
            sent: vec![],
            queued: vec![],
            last_prompt: String::new(),
            pending: HashMap::new(),
        }
    }
    fn bind(&mut self, paths: &Paths, ctx: &egui::Context) -> Result<()> {
        if self.worker.is_none() {
            let mut w = Worker::start(&self.root, &paths.agent, self.file.as_deref(), ctx)?;
            for kind in [
                "get_state",
                "get_commands",
                "get_available_models",
                "get_available_thinking_levels",
            ] {
                w.send(json!({"type":kind}))?;
            }
            self.worker = Some(w);
        }
        Ok(())
    }
    pub fn command(&mut self, v: Value, paths: &Paths, ctx: &egui::Context) -> Result<()> {
        self.bind(paths, ctx)?;
        let rename = (v["type"] == "set_session_name").then(|| v["name"].clone());
        let id = self.worker.as_mut().unwrap().send(v)?;
        if let Some(name) = rename {
            self.pending.insert(id, json!({"name":name}));
        }
        Ok(())
    }
    pub fn prompt(&mut self, paths: &Paths, ctx: &egui::Context) -> Result<()> {
        let mut text = self.draft.trim().to_owned();
        let mut images = vec![];
        if text.is_empty() && self.attachments.is_empty() {
            return Ok(());
        }
        for path in &self.attachments {
            let extension = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let mime = match extension.as_str() {
                "png" => Some("image/png"),
                "jpg" | "jpeg" => Some("image/jpeg"),
                "webp" => Some("image/webp"),
                "gif" => Some("image/gif"),
                _ => None,
            };
            if let Some(mime) = mime {
                let f = fs::File::open(path)
                    .with_context(|| format!("Cannot attach {}", path.display()))?;
                if f.metadata()?.len() > 20 * 1024 * 1024 {
                    bail!("Image exceeds 20 MiB");
                }
                use std::io::Read;
                let mut data = vec![];
                f.take(20 * 1024 * 1024 + 1).read_to_end(&mut data)?;
                if data.len() > 20 * 1024 * 1024 {
                    bail!("Image exceeds 20 MiB");
                }
                images.push(json!({"type":"image","mimeType":mime,"data":base64::engine::general_purpose::STANDARD.encode(data)}));
            } else {
                text.push_str("\n@");
                text.push_str(
                    &path
                        .strip_prefix(&self.root)
                        .unwrap_or(path)
                        .to_string_lossy(),
                );
            }
        }
        let queued = self.busy;
        let mut req = json!({"type":if queued{"follow_up"}else{"prompt"},"message":text});
        if !images.is_empty() {
            req["images"] = json!(images);
        }
        self.command(req, paths, ctx)?;
        self.last_prompt = text.clone();
        self.sent.push(text.clone());
        if queued {
            self.queued.push(text);
        }
        self.draft.clear();
        self.attachments.clear();
        self.error.clear();
        self.busy = true;
        self.generation += 1;
        Ok(())
    }
    pub fn pump(&mut self) {
        let batch: Vec<_> = self
            .worker
            .as_ref()
            .map(|w| w.rx.try_iter().take(128).collect())
            .unwrap_or_default();
        for record in batch {
            match record {
                Event::Delta(delta) => {
                    self.partial.push_str(&delta);
                }
                Event::Closed(e) => {
                    self.worker.take();
                    self.pending.clear();
                    self.busy = false;
                    self.error = e;
                    break;
                }
                Event::Record(v) => self.event(v),
            }
        }
    }
    fn event(&mut self, v: Value) {
        match v["type"].as_str().unwrap_or("") {
            "response" => {
                let cmd = v["command"].as_str().unwrap_or("");
                let req = v["id"].as_str().and_then(|id| self.pending.remove(id));
                if v["success"] == false {
                    self.error = v["error"].as_str().unwrap_or("Pi command failed").into();
                    if cmd == "prompt" {
                        self.busy = false;
                        if self.draft.is_empty() {
                            self.draft = self.last_prompt.clone();
                        }
                    }
                    return;
                }
                let d = &v["data"];
                match cmd {
                    "get_state" => {
                        if let Some(path) = d["sessionFile"].as_str() {
                            if self.file.as_deref() != Some(Path::new(path)) {
                                self.generation += 1;
                                self.file = Some(path.into());
                                self.load_file = true;
                            }
                        }
                        if let Some(name) = d["sessionName"].as_str() {
                            self.title = name.into();
                        }
                        self.model = d["model"]["id"].as_str().unwrap_or_default().into();
                        self.provider = d["model"]["provider"].as_str().unwrap_or_default().into();
                        self.thinking = d["thinkingLevel"].as_str().unwrap_or_default().into();
                    }
                    "get_available_models" => {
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
                    "desktop_reload" => {
                        if let Some(w) = &mut self.worker {
                            for cmd in [
                                "get_available_models",
                                "desktop_resources",
                                "desktop_tools",
                                "get_commands",
                            ] {
                                let _ = w.send(json!({"type":cmd}));
                            }
                        }
                        self.notice = "Resources reloaded".into();
                    }
                    "desktop_label" => self.load_file = true,
                    "desktop_navigate" if d["cancelled"] != true && d["aborted"] != true => {
                        self.generation += 1;
                        self.leaf = Some(d["leafId"].as_str().map(str::to_owned));
                        if let Some(t) = d["editorText"].as_str() {
                            self.draft = t.into();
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
                        self.ask_info(false)
                    }
                    "prompt"
                        if matches!(d["disposition"].as_str(), Some("handled" | "cancelled")) =>
                    {
                        self.busy = false
                    }
                    "clone" | "fork" | "switch_session" | "new_session"
                        if d["cancelled"] != true =>
                    {
                        if let Some(text) = d["text"].as_str() {
                            self.draft = text.into();
                        }
                        self.generation += 1;
                        self.leaf = None;
                        self.file = None;
                        self.history = Transcript::default();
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
                    "clear_queue" => self.queued.clear(),
                    _ => {}
                }
            }
            "agent_start" => {
                self.busy = true;
                self.context_requested = false;
                self.error.clear();
            }
            "message_start" => {
                if v["message"]["role"] == "assistant" {
                    self.partial.clear();
                }
            }
            "message_end" => {
                let msg = &v["message"];
                let role = msg["role"].as_str().unwrap_or_default();
                if role == "user" {
                    self.leaf = None;
                    if !self.queued.is_empty() {
                        self.queued.remove(0);
                    }
                    if self.title == "New session" {
                        self.title = message_text(msg).chars().take(80).collect();
                    }
                }
                if role == "assistant" {
                    self.partial.clear();
                }
                self.tail.push(Row {
                    role: role.into(),
                    text: message_text(msg),
                    kind: "message".into(),
                    ..Default::default()
                });
            }
            "agent_end" | "agent_settled" => {
                self.busy = false;
                self.partial.clear();
                self.refresh = true;
                self.ask_info(true);
                self.load_file = true;
            }
            "extension_ui_request" => match v["method"].as_str().unwrap_or("") {
                "setEditorText" => self.draft = v["text"].as_str().unwrap_or_default().into(),
                "notify" => self.notice = v["message"].as_str().unwrap_or_default().into(),
                "setStatus" | "setWidget" => {
                    let key = v["statusKey"]
                        .as_str()
                        .or(v["widgetKey"].as_str())
                        .unwrap_or("Pi");
                    let text = v["statusText"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| {
                            v["widgetLines"].as_array().map(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                        })
                        .unwrap_or_default();
                    if text.is_empty() {
                        self.widget.remove(key);
                    } else {
                        self.widget.insert(key.into(), text);
                    }
                }
                "select" | "confirm" | "input" | "editor" => {
                    let input = v["prefill"].as_str().unwrap_or_default().into();
                    self.dialog.push_back(Dialog { req: v, input });
                }
                _ => {}
            },
            _ => {}
        }
    }
    pub fn ask_info(&mut self, stats: bool) {
        if let Some(w) = &mut self.worker {
            let _ = w.send(json!({"type":"get_state"}));
            if stats {
                let _ = w.send(json!({"type":"get_session_stats"}));
            }
        }
    }
    pub fn reply_dialog(&mut self, mut reply: Value) {
        if let Some(d) = self.dialog.pop_front() {
            reply["id"] = d.req["id"].clone();
            reply["type"] = json!("extension_ui_response");
            if let Some(w) = &mut self.worker {
                if let Err(e) = w.send(reply) {
                    self.error = e.to_string();
                }
            }
        }
    }
}
pub fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or_else(|| path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
