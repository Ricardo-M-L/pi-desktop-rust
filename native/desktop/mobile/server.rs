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
}
struct State {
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
    state: Arc<Mutex<State>>,
    wake: Waker,
    _profile_lock: std::fs::File,
    thread: Option<thread::JoinHandle<()>>,
}
pub(super) fn lock_profile(file: &std::path::Path) -> Result<std::fs::File> {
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
    Ok(profile_lock)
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
        let state = Arc::new(Mutex::new(State {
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
            state,
            wake,
            _profile_lock: profile_lock,
            thread: Some(thread),
        })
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
            role: "viewer",
        };
        let result = crypto::finish(&hello, &identity, eph).map_err(|_| "bad")?;
        Ok((result, permit))
    })();
    let ((response, mut channel), permit) = match reply {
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
    ws.send(Message::Text(response.to_string().into()))?;
    loop {
        let raw = match ws.read()? {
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
        let mut policy = None;
        let reply = {
            let mut s = shared.lock().unwrap();
            if let Some(permit) = pending.take() {
                ensure!(!s.stopped, "Mobile access stopped");
                s.auth.confirm(permit)?;
                s.peers.get_mut(&id).context("Client disconnected")?.device =
                    Some(device_id.clone());
                s.changed();
                ws.get_ref()
                    .set_read_timeout(Some(Duration::from_secs(75)))?;
            }
            ensure!(
                !s.stopped
                    && s.auth
                        .devices
                        .iter()
                        .any(|d| d.id == device_id && d.revoked_at.is_none()),
                "Device revoked"
            );
            let method = frame["m"].as_str().unwrap_or("");
            if frame["v"] == 1 && frame["k"] == "req" && super::library::Library::handles(method) {
                let request_id = frame["id"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                    .context("Invalid request ID")?;
                let library = s.library.clone();
                let epoch = s.epoch.clone();
                let ctx = s.ctx.clone();
                drop(s);
                let (revision, result) = library.query(method, &frame["p"], &epoch, &ctx);
                policy = Some((library.clone(), revision));
                let s = shared.lock().unwrap();
                ensure!(
                    !s.stopped
                        && s.auth
                            .devices
                            .iter()
                            .any(|d| d.id == device_id && d.revoked_at.is_none()),
                    "Device revoked"
                );
                let result = if library.current(revision) {
                    result
                } else {
                    Err(super::library::Failure(
                        "forbidden",
                        "Sharing permissions changed",
                    ))
                };
                match result {
                    Ok(p) => json!({"v":1,"k":"res","id":request_id,"ok":true,"p":p}),
                    Err(super::library::Failure(code, message)) => {
                        json!({"v":1,"k":"res","id":request_id,"ok":false,"err":{"code":code,"message":message,"retryable":code=="busy"}})
                    }
                }
            } else {
                dispatch(&s, &device_id, &frame)?
            }
        };
        let encrypted = channel.encrypt(&reply)?;
        if policy.is_some_and(|(library, revision)| !library.current(revision)) {
            return Ok(());
        }
        ws.send(Message::Binary(encrypted.into()))?;
    }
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
            json!({"hostId":s.auth.host_id,"hostName":s.auth.host_name,"version":env!("CARGO_PKG_VERSION"),"epoch":s.epoch,"deviceId":device,"role":"viewer","features":[],"assets":[],"endpoints":[s.endpoint]})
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
    assert!(lock_profile(&profile).is_err());
    drop(owner);
    assert!(lock_profile(&profile).is_ok());
}
