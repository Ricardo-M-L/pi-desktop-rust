use crate::{
    PairOffer, SavedHost,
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
}
enum Update {
    Connected(SavedHost),
    Data(&'static str, Value),
    Event(String, Value),
    Error(String),
    Closed(String),
}

enum Destination {
    Pair(PairOffer),
    Known(SavedHost),
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostList {
    hosts: Vec<SavedHost>,
    active_host_id: Option<String>,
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
                    report(Update::Connected(link.host.clone()));
                    let socket = link.socket().try_clone()?;
                    // Registration owns the duplicate handle and removes it before close.
                    unsafe {
                        poller.add(&socket, Event::readable(1))?;
                    }
                    let guard = Registration { socket, poller };
                    let mut events = Events::new();
                    let mut heartbeat = Instant::now() + Duration::from_secs(15);
                    loop {
                        loop {
                            let action: Action = match receiver.try_recv() {
                                Ok(a) => a,
                                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                                Err(mpsc::TryRecvError::Empty) => break,
                            };
                            match link.call(action.method, action.args, |m, p| {
                                report(Update::Event(m.into(), p))
                            }) {
                                Ok(result) => report(Update::Data(action.method, result)),
                                Err(e) => report(Update::Error(e.to_string())),
                            }
                        }
                        while let Some(mut frame) = link.pending_event()? {
                            let payload = frame["p"].take();
                            if let Some(method) = frame["m"].as_str() {
                                report(Update::Event(method.into(), payload));
                            }
                        }
                        if Instant::now() >= heartbeat {
                            link.heartbeat(|m, p| report(Update::Event(m.into(), p)))?;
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
        let _ = self.commands.send(Action { method, args });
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

pub struct Companion {
    identity: Option<Arc<StaticSecret>>,
    saved: HostList,
    resume: Option<SavedHost>,
    #[cfg(target_os = "android")]
    activity: Option<android_activity::AndroidApp>,
    invite: String,
    link: Option<Network>,
    host: String,
    projects: Vec<Value>,
    project: Option<(String, String)>,
    sessions: Vec<Value>,
    session: Option<String>,
    title: String,
    timeline: Timeline,
    resync: Sync,
    watching: bool,
    refresh_projects: bool,
    detail: Option<Value>,
    error: String,
    loading: bool,
}

impl Companion {
    pub fn new() -> Result<Self> {
        Ok(Self {
            identity: Some(Arc::new(StaticSecret::from(pi_remote_protocol::random::<
                32,
            >()?))),
            saved: HostList::default(),
            resume: None,
            #[cfg(target_os = "android")]
            activity: None,
            invite: String::new(),
            link: None,
            host: String::new(),
            projects: vec![],
            project: None,
            sessions: vec![],
            session: None,
            title: String::new(),
            timeline: Timeline::default(),
            resync: Sync::Current,
            watching: false,
            refresh_projects: false,
            detail: None,
            error: String::new(),
            loading: false,
        })
    }
    #[cfg(target_os = "android")]
    pub fn on_android(app: android_activity::AndroidApp) -> Result<Self> {
        let mut companion = Self::new()?;
        companion.activity = Some(app);
        if let Err(e) = companion.load_android() {
            companion.identity = None;
            companion.error = format!("Could not open device storage: {e}");
        }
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
        self.session = None;
        self.title.clear();
        self.timeline = Timeline::default();
        self.resync = Sync::Current;
        self.detail = None;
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
            match update {
                Update::Connected(host) => {
                    self.host = host.host_name.clone();
                    self.saved.hosts.retain(|h| h.host_id != host.host_id);
                    self.saved.active_host_id = Some(host.host_id.clone());
                    self.saved.hosts.insert(0, host);
                    self.invite.clear();
                    self.request("project.list", json!({}));
                    self.save_hosts();
                }
                Update::Data(method, mut p) => {
                    self.loading = false;
                    match method {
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
                        "session.watchList" => {
                            self.sessions = take_rows(&mut p, "sessions");
                            self.watching = true;
                        }
                        "session.open"
                            if self.session.is_some()
                                && self.session.as_deref() == p["sessionKey"].as_str() =>
                        {
                            self.title = p["title"].as_str().unwrap_or("Session").into();
                            self.resync = self.resync.max(self.timeline.open(p));
                        }
                        "turn.page" if self.session.is_some() => self.timeline.prepend(p),
                        "turn.toolDetail" if self.session.is_some() => self.detail = Some(p),
                        _ => {}
                    }
                }
                Update::Event(m, mut p) => match m.as_str() {
                    "sessions.update" => {
                        for key in take_rows(&mut p, "removed") {
                            if self.session.as_deref().is_some_and(|s| key == s) {
                                self.clear_session();
                            }
                            self.sessions.retain(|s| s["sessionKey"] != key);
                            self.refresh_projects = true;
                        }
                        for s in take_rows(&mut p, "sessions") {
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
                        let sync = self.timeline.apply(take_rows(&mut p, "patches"));
                        self.resync = self.resync.max(sync);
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

    fn back(&mut self) {
        if self.detail.take().is_some() {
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

    fn pairing(&mut self, ui: &mut egui::Ui) {
        ui.heading("Connect to Pi Desktop");
        #[cfg(target_os = "android")]
        if self.identity.is_none() {
            if ui.button("Retry device storage").clicked() {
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
        let mut reconnect = None;
        let mut forget = None;
        for host in &self.saved.hosts {
            ui.horizontal(|ui| {
                if ui.button(&host.host_name).clicked() {
                    reconnect = Some(host.clone());
                }
                if ui.small_button("Forget").clicked() {
                    forget = Some(host.host_id.clone());
                }
            });
        }
        if let Some(id) = forget {
            self.saved.hosts.retain(|host| host.host_id != id);
            if self.saved.active_host_id.as_ref() == Some(&id) {
                self.saved.active_host_id = None;
            }
            self.save_hosts();
        }
        if let Some(host) = reconnect {
            self.connect(ui.ctx(), Destination::Known(host));
        }
        ui.label("In desktop settings, open Mobile access and copy the pairing link.");
        ui.add(
            egui::TextEdit::singleline(&mut self.invite)
                .password(true)
                .hint_text("Pairing link")
                .desired_width(f32::INFINITY),
        );
        #[cfg(target_os = "android")]
        if ui.button("Paste pairing link").clicked()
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
        if ui
            .add_enabled(
                !self.invite.trim().is_empty(),
                egui::Button::new("Pair desktop"),
            )
            .clicked()
        {
            match PairOffer::decode(&self.invite) {
                Ok(offer) => self.connect(ui.ctx(), Destination::Pair(offer)),
                Err(e) => self.error = e.to_string(),
            }
        }
    }

    fn navigation(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let label = if self.project.is_some() {
                "Back"
            } else {
                "Disconnect"
            };
            if ui
                .add_enabled(!self.loading, egui::Button::new(label))
                .clicked()
            {
                self.back();
            }
            let title = if self.detail.is_some() {
                "Tool details"
            } else if self.session.is_some() {
                &self.title
            } else if let Some((_, title)) = &self.project {
                title
            } else if self.host.is_empty() {
                "Connecting…"
            } else {
                &self.host
            };
            ui.heading(title);
        });
        if self.loading {
            ui.spinner();
        }
    }

    fn projects(&mut self, ui: &mut egui::Ui) {
        if !self.host.is_empty()
            && ui
                .add_enabled(!self.loading, egui::Button::new("Refresh projects"))
                .clicked()
        {
            self.request("project.list", json!({}));
        }
        for p in &self.projects {
            let Some(id) = p["id"].as_str() else { continue };
            let name = p["name"].as_str().unwrap_or(id);
            if ui
                .add_enabled(!self.loading, egui::Button::new(name))
                .clicked()
            {
                self.project = Some((id.into(), name.into()));
            }
        }
        if !self.loading && self.projects.is_empty() {
            ui.label("Share a project in the desktop Mobile access settings.");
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
            ui.label("No sessions in this project.");
        }
        for s in rows {
            let title = s["title"].as_str().unwrap_or("Session");
            if ui
                .add_enabled(!self.loading, egui::Button::new(title))
                .clicked()
                && let Some(key) = s["sessionKey"].as_str()
            {
                self.session = Some(key.into());
                self.title = title.into();
                self.request("session.open", json!({"sessionKey":key}));
                break;
            }
        }
    }

    fn history(&mut self, ui: &mut egui::Ui) {
        let Some(key) = self.session.as_deref() else {
            return;
        };
        let mut action = None;
        if self.timeline.older
            && ui
                .add_enabled(!self.loading, egui::Button::new("Earlier turns"))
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
        for turn in &self.timeline.turns {
            ui.separator();
            ui.strong(turn["user"]["text"].as_str().unwrap_or(""));
            for step in turn["steps"].as_array().into_iter().flatten() {
                match step["kind"].as_str() {
                    Some("tool") => {
                        let label = step["node"]["title"].as_str().unwrap_or("Tool");
                        if ui
                            .add_enabled(!self.loading, egui::Button::new(label))
                            .clicked()
                        {
                            action = Some((
                                "turn.toolDetail",
                                json!({"sessionKey":key,"toolCallId":step["toolCallId"]}),
                            ));
                        }
                    }
                    Some("prose") => {
                        ui.label(step["text"].as_str().unwrap_or(""));
                    }
                    Some("thinking") => {
                        ui.push_id((&turn["anchor"], &step["id"]), |ui| {
                            ui.collapsing("Thinking", |ui| {
                                ui.label(step["text"].as_str().unwrap_or(""));
                            });
                        });
                    }
                    _ => {}
                }
            }
            if let Some(answer) = turn["answer"].as_str().filter(|s| !s.is_empty()) {
                ui.label(answer);
            }
            if let Some(error) = turn["error"]["text"].as_str() {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        }
        if let Some((method, args)) = action {
            self.request(method, args);
        }
    }
}

impl eframe::App for Companion {
    #[cfg(target_os = "android")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let Some(app) = self.activity.as_ref() else {
            return;
        };
        let Some(window) = app.native_window() else {
            return;
        };
        let rect = app.content_rect();
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return;
        }
        let scale = input.viewport().native_pixels_per_point.unwrap_or(1.) * ctx.zoom_factor();
        input.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
            left: rect.left.max(0) as f32 / scale,
            top: rect.top.max(0) as f32 / scale,
            right: (window.width() - rect.right).max(0) as f32 / scale,
            bottom: (window.height() - rect.bottom).max(0) as f32 / scale,
        }));
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(host) = self.resume.take() {
            self.connect(ctx, Destination::Known(host));
        }
        self.receive();
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.link.is_none() {
                self.pairing(ui);
            } else {
                self.navigation(ui);
                let scroll_id =
                    egui::Id::new((&self.project, &self.session, self.detail.is_some()));
                egui::ScrollArea::vertical()
                    .id_salt(scroll_id)
                    .show(ui, |ui| {
                        if let Some(detail) = &self.detail {
                            ui.strong(detail["node"]["title"].as_str().unwrap_or("Tool"));
                            if let Some(text) = detail["output"].as_str() {
                                ui.monospace(text);
                            }
                        } else if self.session.is_some() {
                            self.history(ui);
                        } else if self.project.is_some() {
                            self.sessions(ui);
                        } else {
                            self.projects(ui);
                        }
                    });
            }
            if !self.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &self.error);
            }
        });
    }
}
