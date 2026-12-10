use super::{
    auth::{Auth, Config, Device},
    crypto::{self, Identity},
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use mio::{Events, Interest, Poll, Token, Waker};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, Shutdown, TcpListener, TcpStream},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message,
    handshake::server::{Request, Response},
    protocol::WebSocketConfig,
};
use x25519_dalek::StaticSecret;

pub(super) fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || (v.octets()[0] == 100 && (64..=127).contains(&v.octets()[1]))
        }
        IpAddr::V6(v) => {
            v.is_loopback()
                || (v.segments()[0] & 0xfe00) == 0xfc00
                || (v.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}
struct Peer {
    socket: TcpStream,
    device: Option<String>,
    role_changed: bool,
    settings_changes: VecDeque<(u64, &'static str, Option<String>)>,
    wake: Option<Arc<polling::Poller>>,
}
struct State {
    control: super::control::Dispatcher,
    auth: Auth,
    library: Arc<super::library::Library>,
    peers: HashMap<u64, Peer>,
    next: u64,
    epoch: String,
    endpoint: String,
    stopped: bool,
    failures: VecDeque<(Instant, IpAddr)>,
    revision: u64,
    ctx: egui::Context,
}
impl State {
    fn operator(&self, device: &str) -> bool {
        !self.stopped
            && self.auth.devices.iter().any(|d| {
                d.id == device && d.revoked_at.is_none() && d.role == super::auth::Role::Operator
            })
    }

    fn settings_changed(&mut self, revision: u64, kind: &'static str, key: Option<String>) {
        for peer in self.peers.values_mut().filter(|p| p.device.is_some()) {
            let queue = &mut peer.settings_changes;
            queue.retain(|(r, _, _)| *r == revision);
            if !queue
                .iter()
                .any(|(_, k, v)| *k == kind && (v.is_none() || v == &key))
            {
                if key.is_none() || queue.iter().filter(|(_, k, _)| *k == kind).count() >= 32 {
                    queue.retain(|(_, k, _)| *k != kind);
                    queue.push_back((revision, kind, None));
                } else {
                    queue.push_back((revision, kind, key.clone()));
                }
            }
            if let Some(wake) = &peer.wake {
                let _ = wake.notify();
            }
        }
    }
    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.ctx.request_repaint();
    }
}
pub(super) struct View {
    pub devices: Vec<(Device, bool)>,
    pub ephemeral: bool,
    pub offer_active: bool,
    pub version: u64,
}
pub(super) struct Server {
    pub(super) commands: std::sync::mpsc::Receiver<super::control::Command>,
    state: Arc<Mutex<State>>,
    wake: Waker,
    _profile_lock: ProfileLock,
    thread: Option<thread::JoinHandle<()>>,
}
pub(super) struct ProfileLock(std::fs::File);

impl Drop for ProfileLock {
    fn drop(&mut self) {
        // A child starting concurrently can still hold another descriptor for this file.
        let _ = self.0.unlock();
    }
}

pub(super) fn lock_profile(file: &std::path::Path) -> Result<ProfileLock> {
    std::fs::create_dir_all(file.parent().context("Missing mobile profile directory")?)?;
    let profile_lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(file.with_extension("service.lock"))?;
    profile_lock
        .try_lock()
        .context("Mobile access is already active for this profile")?;
    Ok(ProfileLock(profile_lock))
}
impl Server {
    pub(super) fn start(
        file: PathBuf,
        config: Config,
        library: Arc<super::library::Library>,
        ctx: egui::Context,
    ) -> Result<Self> {
        ensure!(private(config.address), "Choose a private local address");
        let profile_lock = lock_profile(&file)?;
        let saved = crate::storage::read_json::<Config>(&file)?;
        let listener = TcpListener::bind((config.address, config.port))
            .context("Cannot listen on the selected address or port")?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let mut poll = Poll::new()?;
        let mut listener = mio::net::TcpListener::from_std(listener);
        poll.registry()
            .register(&mut listener, Token(0), Interest::READABLE)?;
        let wake = Waker::new(poll.registry(), Token(1))?;
        library.grants(&saved.projects);
        let auth = Auth::new(file, &saved)?;
        let (control, commands) = super::control::Dispatcher::new();
        let state = Arc::new(Mutex::new(State {
            control,
            auth,
            library,
            peers: HashMap::new(),
            next: 0,
            epoch: format!("e_{}", crypto::encode(crypto::random::<9>()?)),
            endpoint: format!("ws://{address}"),
            stopped: false,
            failures: VecDeque::new(),
            revision: 1,
            ctx,
        }));
        let shared = state.clone();
        let thread = thread::Builder::new()
            .name("mobile-listener".into())
            .spawn(move || {
                let mut tasks: Vec<thread::JoinHandle<()>> = vec![];
                let mut events = Events::with_capacity(8);
                'listen: loop {
                    if let Err(error) = poll.poll(&mut events, None) {
                        if error.kind() == std::io::ErrorKind::Interrupted {
                            continue;
                        }
                        break;
                    }
                    if shared.lock().unwrap().stopped {
                        break;
                    }
                    loop {
                        let (stream, peer) = match listener.accept() {
                            Ok(connection) => connection,
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break 'listen,
                        };
                        let stream: TcpStream = stream.into();
                        if stream.set_nonblocking(false).is_err() {
                            continue;
                        }
                        tasks.retain(|t| !t.is_finished());
                        let mut s = shared.lock().unwrap();
                        if s.stopped {
                            break 'listen;
                        }
                        while s
                            .failures
                            .front()
                            .is_some_and(|(when, _)| when.elapsed() > Duration::from_secs(60))
                        {
                            s.failures.pop_front();
                        }
                        if !private(peer.ip())
                            || s.peers.len() >= 16
                            || s.failures.iter().filter(|(_, ip)| *ip == peer.ip()).count() >= 20
                        {
                            continue;
                        }
                        let Ok(copy) = stream.try_clone() else {
                            continue;
                        };
                        s.next = s.next.wrapping_add(1);
                        let id = s.next;
                        s.peers.insert(
                            id,
                            Peer {
                                socket: copy,
                                device: None,
                                role_changed: false,
                                settings_changes: VecDeque::new(),
                                wake: None,
                            },
                        );
                        drop(s);
                        let shared = shared.clone();
                        let cleanup = shared.clone();
                        match thread::Builder::new()
                            .name("mobile-client".into())
                            .spawn(move || {
                                let _ = serve(stream, id, peer.ip(), &shared);
                                let mut s = shared.lock().unwrap();
                                if s.peers.remove(&id).is_some_and(|p| p.device.is_some()) {
                                    s.changed();
                                }
                            }) {
                            Ok(t) => tasks.push(t),
                            Err(_) => {
                                cleanup.lock().unwrap().peers.remove(&id);
                            }
                        }
                    }
                }
                for task in tasks {
                    let _ = task.join();
                }
            })?;
        Ok(Self {
            commands,
            state,
            wake,
            _profile_lock: profile_lock,
            thread: Some(thread),
        })
    }
    pub(super) fn settings_changed(&self, kind: &'static str, revision: u64) {
        self.state
            .lock()
            .unwrap()
            .settings_changed(revision, kind, None);
    }
    pub fn info(&self, version: u64, ctx: &egui::Context) -> Option<View> {
        let Ok(s) = self.state.try_lock() else {
            ctx.request_repaint_after(Duration::from_millis(50));
            return None;
        };
        if version == s.revision {
            return None;
        }
        Some(View {
            devices: s
                .auth
                .devices
                .iter()
                .map(|d| {
                    (
                        d.clone(),
                        s.peers.values().any(|p| p.device.as_ref() == Some(&d.id)),
                    )
                })
                .collect(),
            ephemeral: !s.auth.persistent,
            offer_active: s.auth.offer_active(),
            version: s.revision,
        })
    }
    pub(super) fn operator(&self, device: &str) -> bool {
        self.state.lock().unwrap().operator(device)
    }
    pub(super) fn set_role(&self, id: &str, role: super::auth::Role) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        s.auth.set_role(id, role)?;
        for peer in s
            .peers
            .values_mut()
            .filter(|p| p.device.as_deref() == Some(id))
        {
            peer.role_changed = true;
            if let Some(wake) = &peer.wake {
                let _ = wake.notify();
            }
        }
        s.changed();
        Ok(())
    }
    pub fn offer(&self) -> Result<(String, i64)> {
        let mut s = self.state.lock().unwrap();
        let endpoint = s.endpoint.clone();
        let offer = s.auth.offer(&endpoint)?;
        s.changed();
        Ok(offer)
    }
    pub fn change(&self, id: &str, forget: bool) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        s.auth.change(id, forget)?;
        for p in s.peers.values().filter(|p| p.device.as_deref() == Some(id)) {
            let _ = p.socket.shutdown(Shutdown::Both);
        }
        s.changed();
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        {
            let mut s = self.state.lock().unwrap();
            s.stopped = true;
            for p in s.peers.values() {
                let _ = p.socket.shutdown(Shutdown::Both);
            }
        }
        let _ = self.wake.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
fn serve(stream: TcpStream, id: u64, ip: IpAddr, shared: &Arc<Mutex<State>>) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(8)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    if super::guide::serve(&stream)? { return Ok(()); }
    let config = WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(16 * 1024 * 1024 + 1024)
        .max_message_size(Some(65536))
        .max_frame_size(Some(65536));
    let mut ws = tungstenite::accept_hdr_with_config(
        stream,
        |req: &Request, res: Response| {
            if req.uri().path() != "/ws" {
                let mut e = tungstenite::http::Response::new(None);
                *e.status_mut() = tungstenite::http::StatusCode::NOT_FOUND;
                return Err(e);
            }
            Ok(res)
        },
        Some(config),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    let msg = ws.read()?;
    let reply = (|| -> Result<_, &'static str> {
        let Message::Text(text) = msg else {
            return Err("bad");
        };
        let mut s = shared.lock().unwrap();
        if s.stopped {
            return Err("bad");
        }
        let hello = crypto::handshake(&s.auth.key, &text).map_err(|_| "bad")?;
        let eph = StaticSecret::from(crypto::random::<32>().map_err(|_| "bad")?);
        let had_offer = s.auth.offer_active();
        let permit = s.auth.prepare(&hello.device);
        if had_offer != s.auth.offer_active() {
            s.changed();
        }
        let permit = permit?;
        let identity = Identity {
            device_id: &permit.device.id,
            host_id: &s.auth.host_id,
            host_name: &s.auth.host_name,
            epoch: &s.epoch,
            role: permit.device.role.name(),
        };
        let result = crypto::finish(&hello, &identity, eph).map_err(|_| "bad")?;
        Ok((result, permit))
    })();
    let ((handshake, mut channel), permit) = match reply {
        Ok(r) => r,
        Err(code) => {
            let mut s = shared.lock().unwrap();
            if s.failures.len() >= 1024 {
                s.failures.pop_front();
            }
            s.failures.push_back((Instant::now(), ip));
            drop(s);
            ws.send(Message::Text(
                json!({"t":"hs_err","code":code}).to_string().into(),
            ))?;
            let _ = ws.close(None);
            return Ok(());
        }
    };
    let device_id = permit.device.id.clone();
    let mut pending = Some(permit);
    ws.send(Message::Text(handshake.to_string().into()))?;
    let (library, ctx) = {
        let s = shared.lock().unwrap();
        (s.library.clone(), s.ctx.clone())
    };
    use super::library::{
        list::{SocketWait, Subscription},
        stream::{Next, Viewer},
    };
    let mut watch: Option<Subscription> = None;
    let mut viewer: Option<Viewer> = None;
    let mut waiting: Option<SocketWait> = None;
    let idle = Duration::from_secs(75);
    let mut last_input = Instant::now();
    // Extension hooks may ask the same phone for input before a worker acknowledges a turn.
    let mut outstanding: Vec<(
        String,
        u64,
        std::sync::mpsc::Receiver<super::control::Answer>,
    )> = Vec::new();
    loop {
        let ready =
            outstanding
                .iter()
                .enumerate()
                .find_map(|(i, (_, _, rx))| match rx.try_recv() {
                    Ok(result) => Some((i, result)),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Some((i, Err(super::control::BUSY)))
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                });
        if let Some((i, result)) = ready {
            let (request_id, revision, _) = outstanding.swap_remove(i);
            let ok = result.is_ok();
            let reply = response(&request_id, result);
            if !send_frame(
                &mut ws,
                &mut channel,
                shared,
                &device_id,
                ok.then_some(revision),
                &reply,
            )? {
                let failure = response(
                    &request_id,
                    Err(super::library::Failure(
                        "busy",
                        "Response exceeds the mobile frame limit",
                    )),
                );
                send_frame(&mut ws, &mut channel, shared, &device_id, None, &failure)?;
            }
            continue;
        }
        if pending.is_none()
            && shared
                .lock()
                .unwrap()
                .peers
                .get_mut(&id)
                .is_some_and(|p| std::mem::take(&mut p.role_changed))
        {
            let event = json!({"v":1,"k":"evt","m":"settings.changed","p":{"key":"capabilities"}});
            send_frame(&mut ws, &mut channel, shared, &device_id, None, &event)?;
        }
        let change = shared
            .lock()
            .unwrap()
            .peers
            .get_mut(&id)
            .and_then(|peer| peer.settings_changes.pop_front());
        if let Some((revision, kind, key)) = change {
            if library.current(revision) {
                let mut payload = json!({"key":kind});
                if let Some(key) = key {
                    payload["sessionKey"] = key.into();
                }
                let event = json!({"v":1,"k":"evt","m":"settings.changed","p":payload});
                send_frame(
                    &mut ws,
                    &mut channel,
                    shared,
                    &device_id,
                    Some(revision),
                    &event,
                )?;
            }
            continue;
        }
        let incoming = if waiting.is_some() {
            // First drain the WebSocket decoder, which may already hold a second request.
            // Ready peers can also receive settings changes without an open timeline.
            ws.get_ref().set_nonblocking(true)?;
            let result = ws.read();
            ws.get_ref().set_nonblocking(false)?;
            match result {
                Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if let Some(sub) = watch.as_mut().filter(|s| s.dirty()) {
                        let update = sub.changes(&ctx).map_err(|e| anyhow::anyhow!("{}", e.1))?;
                        if let Some((revision, event)) = update {
                            send_updates(
                                &mut ws,
                                &mut channel,
                                shared,
                                &device_id,
                                revision,
                                event,
                            )?;
                        }
                        continue;
                    }
                    if let Some(active) = &mut viewer {
                        match active.next() {
                            Next::Idle => {}
                            Next::Gone => {
                                viewer.take();
                                let changed = json!({"v":1,"k":"evt","m":"settings.changed","p":{"key":"projects"}});
                                send_frame(
                                    &mut ws,
                                    &mut channel,
                                    shared,
                                    &device_id,
                                    None,
                                    &changed,
                                )?;
                                continue;
                            }
                            Next::Event(revision, event) => {
                                send_updates(
                                    &mut ws,
                                    &mut channel,
                                    shared,
                                    &device_id,
                                    revision,
                                    event,
                                )?;
                                continue;
                            }
                        }
                    }
                    waiting.as_mut().unwrap().wait(last_input + idle)?;
                    continue;
                }
                other => other?,
            }
        } else {
            ws.read()?
        };
        last_input = Instant::now();
        let raw = match incoming {
            Message::Binary(b) => b,
            Message::Ping(_) => {
                ws.flush()?;
                continue;
            }
            Message::Pong(_) => continue,
            Message::Close(_) => return Ok(()),
            _ => anyhow::bail!("Encrypted data required"),
        };
        let frame = channel.decrypt(raw.to_vec())?;
        let mut s = shared.lock().unwrap();
        if let Some(permit) = pending.take() {
            ensure!(!s.stopped, "Mobile access stopped");
            s.auth.confirm(permit)?;
            ws.set_config(|cfg| {
                cfg.max_frame_size = Some(16 * 1024 * 1024 + 64);
                cfg.max_message_size = cfg.max_frame_size;
            });
            s.peers.get_mut(&id).context("Client disconnected")?.device = Some(device_id.clone());
            let socket = SocketWait::new(ws.get_ref())?;
            s.peers.get_mut(&id).expect("authenticated peer").wake = Some(socket.poller.clone());
            waiting = Some(socket);
            s.changed();
            ws.get_ref().set_read_timeout(Some(idle))?;
        }
        ensure!(connected(&s, &device_id), "Device revoked");
        let method = frame["m"].as_str().unwrap_or("");
        if frame["v"] == 1
            && frame["k"] == "req"
            && matches!(method, "attachment.upload" | "attachment.get")
        {
            let request_id = frame["id"]
                .as_str()
                .filter(|v| !v.is_empty() && v.len() <= 256)
                .context("Invalid request ID")?;
            let profile = s
                .auth
                .file
                .parent()
                .context("Missing desktop profile")?
                .to_owned();
            let operator = s.operator(&device_id);
            drop(s);
            let result = if method == "attachment.get" {
                super::attachments::get(&profile, &frame["p"])
            } else if !operator {
                Err(super::control::READ_ONLY)
            } else {
                super::attachments::Upload::prepare(&profile, &frame["p"]).and_then(|upload| {
                    let state = shared.lock().unwrap();
                    if !state.operator(&device_id) {
                        return Err(super::control::READ_ONLY);
                    }
                    upload.publish()
                })
            };
            send_frame(
                &mut ws,
                &mut channel,
                shared,
                &device_id,
                None,
                &response(request_id, result),
            )?;
            continue;
        }
        if frame["v"] != 1
            || frame["k"] != "req"
            || !(super::library::Library::handles(method) || super::control::handles(method))
        {
            let response = dispatch(&s, &device_id, &frame)?;
            drop(s);
            send_frame(&mut ws, &mut channel, shared, &device_id, None, &response)?;
            continue;
        }
        let request_id = frame["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .context("Invalid request ID")?;
        let epoch = s.epoch.clone();
        drop(s);
        let subscribe = method == "session.watchList";
        // Register before the snapshot so an intervening desktop change cannot be lost.
        let mut first = if subscribe && watch.is_none() {
            Some(Subscription::register(
                id,
                library.clone(),
                waiting.as_ref().unwrap().poller.clone(),
            ))
        } else {
            None
        };
        let stamp = if subscribe {
            watch
                .as_ref()
                .or(first.as_ref())
                .map(|sub| sub.version(&frame["p"]))
        } else {
            None
        };
        let mut deferred = false;
        let (revision, result) = if super::control::handles(method) {
            let mut revision = 0;
            let result = (|| {
                use super::library::Failure;
                if !shared.lock().unwrap().operator(&device_id) {
                    return Err(super::control::READ_ONLY);
                }
                let mut renamed = None;
                let rx = if method == "settings.cacheWarming.set" {
                    revision = library.revision();
                    shared
                        .lock()
                        .unwrap()
                        .control
                        .cache(&device_id, &frame["p"])?
                } else if method == "session.create" {
                    revision = library.revision();
                    shared.lock().unwrap().control.create(
                        &device_id,
                        frame["p"].clone(),
                        revision,
                    )?
                } else {
                    let (target, op) = if matches!(method, "ui.respond" | "ui.cancel") {
                        let (id, reply) = super::control::Operation::dialog(method, &frame["p"])?;
                        let Some(file) = library.streams.question_file(&id) else {
                            revision = library.revision();
                            return Ok(json!({"accepted":false}));
                        };
                        (
                            library.authorize_control(&file, false, &ctx)?,
                            super::control::Operation::Dialog(id, reply),
                        )
                    } else if method == "session.fork" {
                        library.prepare_fork(&frame["p"], &ctx)?
                    } else if method == "session.rename" {
                        let (target, rename) = library.prepare_rename(&frame["p"], &ctx)?;
                        renamed = Some((target.root.clone(), target.file.clone()));
                        (target, super::control::Operation::Rename(rename))
                    } else {
                        let (file, op) = super::control::Operation::parse(method, &frame["p"])?;
                        let target = library.authorize_control(
                            &file,
                            matches!(
                                op,
                                super::control::Operation::Send(_)
                                    | super::control::Operation::Navigate(..)
                                    | super::control::Operation::Configure(_)
                            ),
                            &ctx,
                        )?;
                        (target, op)
                    };
                    revision = target.revision;
                    let mut state = shared.lock().unwrap();
                    if !state.operator(&device_id) {
                        return Err(super::control::READ_ONLY);
                    }
                    let interactive = matches!(
                        op,
                        super::control::Operation::Send(_)
                            | super::control::Operation::Navigate(..)
                            | super::control::Operation::Fork(_)
                    );
                    if interactive && outstanding.len() >= 16 {
                        return Err(super::control::BUSY);
                    }
                    let wake = interactive
                        .then(|| Arc::downgrade(&waiting.as_ref().expect("ready peer").poller));
                    let rx = state.control.post(&device_id, target, op, wake)?;
                    if interactive {
                        outstanding.push((request_id.to_owned(), revision, rx));
                        deferred = true;
                        ctx.request_repaint();
                        return Ok(Value::Null);
                    }
                    rx
                };
                ctx.request_repaint();
                loop {
                    match rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(answer) => {
                            let result = answer?;
                            if let Some((root, file)) = renamed {
                                library.renamed(
                                    &root,
                                    &file,
                                    revision,
                                    result["title"]
                                        .as_str()
                                        .ok_or(Failure("internal", "Missing session title"))?,
                                )?;
                                ctx.request_repaint();
                            }
                            let changed = match method {
                                "model.set" | "thinking.set" => Some("models"),
                                "capability.set" => Some("capabilities"),
                                "settings.cacheWarming.set" => Some("cacheWarming"),
                                _ => None,
                            };
                            if let Some(kind) = changed {
                                let key = frame["p"]["sessionKey"].as_str().map(str::to_owned);
                                shared.lock().unwrap().settings_changed(revision, kind, key);
                            }
                            return Ok(result);
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                            if !shared.lock().unwrap().stopped =>
                        {
                            continue;
                        }
                        _ => return Err(Failure("busy", "The desktop closed the request")),
                    }
                }
            })();
            (revision, result)
        } else {
            library.query(method, &frame["p"], &epoch, &ctx)
        };
        let ok = result.is_ok();
        if deferred {
            continue;
        }
        let reply = response(request_id, result);
        if !send_frame(
            &mut ws,
            &mut channel,
            shared,
            &device_id,
            ok.then_some(revision),
            &reply,
        )? {
            let busy = json!({"v":1,"k":"res","id":request_id,"ok":false,"err":{"code":"busy","message":"Page exceeds the mobile frame limit","retryable":false}});
            send_frame(&mut ws, &mut channel, shared, &device_id, None, &busy)?;
            continue;
        }
        if ok {
            if let Some(stamp) = stamp {
                let sub = watch
                    .as_mut()
                    .or(first.as_mut())
                    .expect("registered subscription");
                sub.reset(&frame["p"], &reply["p"], stamp);
                if first.is_some() {
                    watch = first.take();
                }
            } else if method == "session.open" {
                viewer.take();
                viewer = Some(Viewer::open(
                    library.clone(),
                    id,
                    waiting.as_ref().unwrap().poller.clone(),
                    &reply["p"],
                    revision,
                )?);
            } else if method == "session.close"
                && viewer
                    .as_ref()
                    .is_some_and(|v| v.matches(&frame["p"]["sessionKey"]))
            {
                viewer.take();
            } else if method == "session.unwatchList" {
                watch.take();
            }
        }
    }
}

fn response(request_id: &str, result: super::control::Answer) -> Value {
    match result {
        Ok(payload) => json!({"v":1,"k":"res","id":request_id,"ok":true,"p":payload}),
        Err(super::library::Failure(code, message)) => {
            json!({"v":1,"k":"res","id":request_id,"ok":false,"err":{"code":code,"message":message,"retryable":code=="busy"}})
        }
    }
}

fn connected(state: &State, id: &str) -> bool {
    !state.stopped
        && state
            .auth
            .devices
            .iter()
            .any(|d| d.id == id && d.revoked_at.is_none())
}

// The protocol caps each plaintext frame at 16 MiB. A large grant or removal
// can exceed that while each individual summary easily fits. Split only on demand.
fn send_updates(
    ws: &mut tungstenite::WebSocket<TcpStream>,
    channel: &mut crypto::Channel,
    shared: &Mutex<State>,
    device: &str,
    revision: u64,
    event: Value,
) -> Result<()> {
    let mut pending = vec![event];
    while let Some(mut next) = pending.pop() {
        if send_frame(ws, channel, shared, device, Some(revision), &next)? {
            continue;
        }
        pending.push(split_update(&mut next)?);
        pending.push(next);
    }
    Ok(())
}

fn split_update(first: &mut Value) -> Result<Value> {
    if first["m"] == "turn.patch" {
        let key = first["p"]["sessionKey"].clone();
        let patches = first["p"]["patches"]
            .as_array_mut()
            .context("Missing timeline patches")?;
        ensure!(
            patches.len() > 1,
            "A timeline patch exceeds the mobile frame limit"
        );
        let tail = patches.split_off(patches.len().div_ceil(2));
        return Ok(json!({"v":1,"k":"evt","m":"turn.patch","p":{"sessionKey":key,"patches":tail}}));
    }
    let payload = first["p"]
        .as_object_mut()
        .context("Invalid session update")?;
    let mut second = json!({"v":1,"k":"evt","m":"sessions.update","p":{"sessions":[]}});
    let rows = payload
        .get_mut("sessions")
        .and_then(Value::as_array_mut)
        .context("Missing session list")?;
    if rows.len() > 1 {
        second["p"]["sessions"] = rows.split_off(rows.len().div_ceil(2)).into();
    } else if !rows.is_empty() {
        second["p"]["removed"] = payload
            .remove("removed")
            .context("A mobile session row exceeds the frame limit")?;
    } else {
        let removed = payload
            .get_mut("removed")
            .and_then(Value::as_array_mut)
            .context("Missing removed sessions")?;
        ensure!(
            removed.len() > 1,
            "A mobile session key exceeds the frame limit"
        );
        second["p"]["removed"] = removed.split_off(removed.len().div_ceil(2)).into();
    }
    Ok(second)
}

fn send_frame(
    ws: &mut tungstenite::WebSocket<TcpStream>,
    channel: &mut crypto::Channel,
    shared: &Mutex<State>,
    device: &str,
    revision: Option<u64>,
    frame: &Value,
) -> Result<bool> {
    let Some(bytes) = channel.encrypt(frame)? else {
        return Ok(false);
    };
    let result = {
        let s = shared.lock().unwrap();
        ensure!(connected(&s, device), "Device revoked");
        // Serialize the start of transmission with access changes. Large writes must
        // not block the desktop's grant or revoke action on a slow reader.
        ws.get_ref().set_nonblocking(true)?;
        s.library
            .with_policy(revision, || ws.send(Message::Binary(bytes.into())))
            .context("Sharing permissions changed")?
    };
    ws.get_ref().set_nonblocking(false)?;
    match result {
        Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
            let s = shared.lock().unwrap();
            ensure!(
                connected(&s, device) && revision.is_none_or(|r| s.library.current(r)),
                "Access changed"
            );
            drop(s);
            ws.flush()?;
        }
        other => other?,
    }
    Ok(true)
}

fn dispatch(s: &State, device: &str, f: &Value) -> Result<Value> {
    let id = f["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .context("Invalid request ID")?;
    ensure!(f["v"] == 1, "Invalid protocol");
    if f["k"] == "ping" {
        return Ok(json!({"v":1,"k":"pong","id":id}));
    }
    ensure!(f["k"] == "req", "Invalid request");
    let params = &f["p"];
    let keys = |v: &Value, names: &[&str]| {
        v.as_object()
            .is_some_and(|o| o.len() == names.len() && names.iter().all(|k| o.contains_key(*k)))
    };
    let accepted = match f["m"].as_str() {
        Some("host.hello") => {
            keys(params, &["app", "caps"])
                && keys(&params["app"], &["name", "version", "platform"])
                && ["name", "version", "platform"]
                    .iter()
                    .all(|k| params["app"][k].is_string())
                && keys(&params["caps"], &["templates", "piUi", "uiKinds"])
                && ["templates", "piUi", "uiKinds"].iter().all(|k| {
                    params["caps"][k]
                        .as_array()
                        .is_some_and(|a| a.iter().all(Value::is_string))
                })
        }
        _ => true,
    };
    if !accepted {
        return Ok(
            json!({"v":1,"k":"res","id":id,"ok":false,"err":{"code":"bad_request","message":"Invalid method parameters","retryable":false}}),
        );
    }
    let payload = match f["m"].as_str() {
        Some("host.hello") => {
            json!({"hostId":s.auth.host_id,"hostName":s.auth.host_name,"version":env!("CARGO_PKG_VERSION"),"epoch":s.epoch,"deviceId":device,"role":s.auth.devices.iter().find(|d| d.id==device).map(|d| d.role.name()).unwrap_or("viewer"),"features":["sessionCreate"],"assets":[],"endpoints":[s.endpoint]})
        }
        _ => {
            return Ok(
                json!({"v":1,"k":"res","id":id,"ok":false,"err":{"code":"not_supported","message":"Unsupported mobile method","retryable":false}}),
            );
        }
    };
    Ok(json!({"v":1,"k":"res","id":id,"ok":true,"p":payload}))
}

#[test]
fn mobile_binds_only_loopback_and_private_interfaces() {
    for ip in [
        "127.0.0.1",
        "::1",
        "192.168.1.4",
        "10.0.0.12",
        "172.16.3.4",
        "100.64.1.3",
        "fd12::3",
    ] {
        assert!(private(ip.parse().unwrap()), "{ip}");
    }
    for ip in [
        "0.0.0.0",
        "::",
        "203.0.113.12",
        "2001:db8::12",
        "100.128.0.1",
    ] {
        assert!(!private(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn a_second_window_cannot_replace_the_active_hosts_trust_store() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile/native-mobile.json");
    let owner = lock_profile(&profile).unwrap();
    #[cfg(unix)]
    let _second_descriptor = owner.0.try_clone().unwrap();
    assert!(lock_profile(&profile).is_err());
    drop(owner);
    assert!(lock_profile(&profile).is_ok());
}

#[test]
fn split_mobile_updates_preserve_each_session_and_removal() {
    let event = |rows: Vec<Value>, removed: Vec<&str>| {
        json!({
            "v":1,"k":"evt","m":"sessions.update","p":{"sessions":rows,"removed":removed}
        })
    };
    let mut first = event(
        vec![
            json!({"title":"A"}),
            json!({"title":"B"}),
            json!({"title":"C"}),
        ],
        vec!["a", "b", "c"],
    );
    let second = split_update(&mut first).unwrap();
    assert_eq!(first["p"]["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(second["p"]["sessions"][0]["title"], "C");
    let b = split_update(&mut first).unwrap();
    assert_eq!(b["p"]["sessions"][0]["title"], "B");
    let mut removed = split_update(&mut first).unwrap();
    assert_eq!(first["p"]["sessions"], json!([{"title":"A"}]));
    assert!(first["p"].get("removed").is_none());
    assert!(split_update(&mut first).is_err());
    let tail = split_update(&mut removed).unwrap();
    assert_eq!(removed["p"], json!({"sessions":[],"removed":["a","b"]}));
    assert_eq!(tail["p"], json!({"sessions":[],"removed":["c"]}));
}
