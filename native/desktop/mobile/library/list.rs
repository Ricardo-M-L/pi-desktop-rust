//! Wake subscribed peers on desktop changes. Cache the disk catalog separately
//! from transient worker state so streaming does not repeatedly enumerate files.
use super::{Library, path_key};
use crate::conversation::Chat;
use eframe::egui;
use polling::{Event, Events, Poller};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    io,
    net::TcpStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

pub(super) fn status(chat: &Chat) -> &'static str {
    if !chat.dialog.is_empty() {
        "needsInput"
    } else if chat.busy {
        "running"
    } else if chat.notifications.last_turn_failed() {
        "failed"
    } else {
        "idle"
    }
}

pub(super) fn question(chat: &Chat) -> Option<&str> {
    chat.dialog.front()?.req["title"].as_str()
}
#[derive(Default)]
struct Signals {
    version: u64,
    catalog: u64,
    projects: HashMap<PathBuf, (u64, u64)>,
    peers: HashMap<u64, (Arc<Poller>, Option<PathBuf>)>,
    chats: Vec<(PathBuf, PathBuf, &'static str, Option<String>)>,
    states: Arc<HashMap<(PathBuf, PathBuf), &'static str>>,
}
impl Signals {
    fn wake(&mut self) {
        self.version = self.version.wrapping_add(1);
        for (peer, _) in self.peers.values() {
            let _ = peer.notify();
        }
    }
}

#[derive(Clone)]
struct Catalog {
    generation: u64,
    policy: u64,
    roots: HashSet<PathBuf>,
    rows: Arc<[Arc<Value>]>,
}

#[derive(Default)]
pub(in crate::mobile) struct Feed {
    active: AtomicUsize,
    signals: Mutex<Signals>,
    cache: Mutex<HashMap<Option<PathBuf>, Catalog>>,
}
impl Feed {
    pub(super) fn has_watchers(&self) -> bool {
        self.active.load(Ordering::Acquire) != 0
    }
    pub(super) fn invalidate(&self) {
        if self.has_watchers() {
            let mut s = self.signals.lock().unwrap();
            if !s.peers.is_empty() {
                s.wake();
            }
        }
    }

    pub(super) fn changed(&self, root: &Path) {
        let mut signals = self.signals.lock().unwrap();
        signals.catalog = signals.catalog.wrapping_add(1);
        let generation = signals.catalog;
        signals.projects.entry(path_key(root)).or_default().0 = generation;
        signals.wake();
    }

    pub(super) fn indexed(&self, root: &Path, rows: &[(PathBuf, crate::sessions::Summary)]) {
        // The sidebar may finish indexing the same catalog twice. Its rows determine
        // change detection only; mobile authorization still independently opens files.
        let mut hash = DefaultHasher::new();
        for (file, row) in rows {
            (
                file,
                &row.id,
                &row.cwd,
                &row.name,
                &row.first,
                &row.parent,
                row.forked,
                row.messages,
                row.activity,
            )
                .hash(&mut hash);
        }
        let stamp = hash.finish();
        let root = path_key(root);
        let mut s = self.signals.lock().unwrap();
        if s.peers.is_empty()
            || s.projects
                .get(&root)
                .is_some_and(|(_, previous)| *previous == stamp)
        {
            return;
        }
        s.catalog = s.catalog.wrapping_add(1);
        let generation = s.catalog;
        s.projects.insert(root, (generation, stamp));
        s.wake();
    }
    pub(super) fn observe(&self, chats: &[Chat]) {
        if !self.has_watchers() {
            return;
        }
        let current = || {
            chats.iter().filter_map(|c| {
                Some((c.root.as_path(), c.file.as_deref()?, status(c), question(c)))
            })
        };
        let mut s = self.signals.lock().unwrap();
        if s.peers.is_empty() {
            return;
        }
        let unchanged = {
            let mut prior = s.chats.iter();
            current().all(|(p, f, k, q)| {
                prior.next().is_some_and(|(pp, pf, pk, pq)| {
                    pp.as_path() == p && pf.as_path() == f && *pk == k && pq.as_deref() == q
                })
            }) && prior.next().is_none()
        };
        if unchanged {
            return;
        }
        // Restore the saved preview when a request is closed; only that project's catalog changes.
        let old: std::collections::HashMap<_, _> = s
            .chats
            .iter()
            .filter_map(|(p, f, _, q)| Some(((p.as_path(), f.as_path()), q.as_deref()?)))
            .collect();
        let new: std::collections::HashMap<_, _> = current()
            .filter_map(|(p, f, _, q)| Some(((p, f), q?)))
            .collect();
        let changed: HashSet<PathBuf> = old
            .keys()
            .chain(new.keys())
            .filter(|k| old.get(k) != new.get(k))
            .map(|k| path_key(k.0))
            .collect();
        if !changed.is_empty() {
            s.catalog = s.catalog.wrapping_add(1);
            let generation = s.catalog;
            for root in changed {
                s.projects.entry(root).or_default().0 = generation;
            }
        }
        s.chats = current()
            .map(|(p, f, k, q)| (p.to_owned(), f.to_owned(), k, q.map(str::to_owned)))
            .collect();
        s.states = Arc::new(
            current()
                .map(|(p, f, k, _)| ((path_key(p), path_key(f)), k))
                .collect(),
        );
        s.wake();
    }
}

type RowKey = (PathBuf, PathBuf);
fn row_key(row: &Value) -> Option<RowKey> {
    Some((
        path_key(Path::new(row["projectId"].as_str()?)),
        path_key(Path::new(row["sessionKey"].as_str()?)),
    ))
}

pub(in crate::mobile) struct SocketWait {
    socket: TcpStream,
    pub(in crate::mobile) poller: Arc<Poller>,
    events: Events,
}
impl SocketWait {
    pub(in crate::mobile) fn new(stream: &TcpStream) -> io::Result<Self> {
        let socket = stream.try_clone()?;
        let poller = Arc::new(Poller::new()?);
        // The duplicate outlives the registration and Drop unregisters it before close.
        unsafe { poller.add(&socket, Event::readable(1))? };
        Ok(Self {
            socket,
            poller,
            events: Events::new(),
        })
    }
    pub(in crate::mobile) fn wait(&mut self, deadline: Instant) -> io::Result<()> {
        let timeout = deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Mobile client is idle",
            ));
        }
        self.poller.modify(&self.socket, Event::readable(1))?;
        self.events.clear();
        match self.poller.wait(&mut self.events, Some(timeout)) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
            result => result.map(|_| ()),
        }
    }
}
impl Drop for SocketWait {
    fn drop(&mut self) {
        let _ = self.poller.delete(&self.socket);
    }
}

pub(in crate::mobile) struct Subscription {
    id: u64,
    library: Arc<Library>,
    filter: Option<PathBuf>,
    previous: BTreeMap<RowKey, Arc<Value>>,
    previously_live: Arc<HashMap<RowKey, &'static str>>,
    last: Option<(u64, u64, u64)>,
    allowed: HashSet<PathBuf>,
}
impl Subscription {
    pub(in crate::mobile) fn register(id: u64, library: Arc<Library>, poller: Arc<Poller>) -> Self {
        {
            let mut s = library.feed.signals.lock().unwrap();
            s.peers.insert(id, (poller, None));
            library.feed.active.store(s.peers.len(), Ordering::Release);
        }
        Self {
            id,
            library,
            filter: None,
            previous: BTreeMap::new(),
            previously_live: Default::default(),
            last: None,
            allowed: HashSet::new(),
        }
    }
    fn clock_for(&self, filter: Option<&Path>) -> (u64, u64, u64) {
        let policy = self.library.scope.read().unwrap().revision;
        let s = self.library.feed.signals.lock().unwrap();
        let generation = filter.map_or(s.catalog, |p| {
            s.projects.get(p).map_or(0, |(generation, _)| *generation)
        });
        (s.version, generation, policy)
    }
    pub(in crate::mobile) fn version(&self, args: &Value) -> (u64, u64, u64) {
        self.clock_for(
            args["projectId"]
                .as_str()
                .map(|p| path_key(Path::new(p)))
                .as_deref(),
        )
    }

    fn roots(&self) -> HashSet<PathBuf> {
        let scope = self.library.scope.read().unwrap();
        scope
            .projects
            .iter()
            .filter(|p| {
                self.filter.as_ref().is_none_or(|f| *f == path_key(&p.path))
                    && scope.grants.iter().any(|g| g.matches(&p.path) && g.valid())
            })
            .map(|p| path_key(&p.path))
            .collect()
    }

    pub(in crate::mobile) fn reset(
        &mut self,
        params: &Value,
        response: &Value,
        start: (u64, u64, u64),
    ) {
        self.filter = params["projectId"].as_str().map(|s| path_key(Path::new(s)));
        self.allowed = self.roots();
        self.previous = response["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| Some((row_key(row)?, Arc::new(row.clone()))))
            .collect();
        self.previously_live = Arc::new(
            self.previous
                .iter()
                .filter_map(|(key, row)| (row["status"] != "idle").then(|| (key.clone(), "")))
                .collect(),
        );
        self.last = Some(start);
        // A successful explicit watch always reads current files, including CLI changes.
        // It can also seed the next coalesced refresh if its policy and generation still match.
        let end = self.clock_for(self.filter.as_deref());
        let interests: HashSet<_> = {
            let mut s = self.library.feed.signals.lock().unwrap();
            if let Some((_, filter)) = s.peers.get_mut(&self.id) {
                *filter = self.filter.clone();
            }
            s.peers.values().map(|(_, f)| f.clone()).collect()
        };
        let mut cache = self.library.feed.cache.lock().unwrap();
        cache.retain(|filter, c| interests.contains(filter) && c.policy == end.2);
        if (start.1, start.2) == (end.1, end.2) {
            cache.insert(
                self.filter.clone(),
                Catalog {
                    generation: start.1,
                    policy: start.2,
                    roots: self.allowed.clone(),
                    rows: self.previous.values().cloned().collect(),
                },
            );
        }
    }

    pub(in crate::mobile) fn dirty(&self) -> bool {
        self.last != Some(self.clock_for(self.filter.as_deref()))
    }

    fn catalog(
        &self,
        generation: u64,
        policy: u64,
        roots: &HashSet<PathBuf>,
        ctx: &egui::Context,
    ) -> Result<Arc<[Arc<Value>]>, super::Failure> {
        if roots.is_empty() {
            return Ok(Arc::from([]));
        }
        let mut cache = self.library.feed.cache.lock().unwrap();
        if let Some(c) = cache.get(&self.filter)
            && c.generation == generation
            && c.policy == policy
            && c.roots == *roots
        {
            return Ok(c.rows.clone());
        }
        let params = self
            .filter
            .as_ref()
            .map_or_else(|| json!({}), |id| json!({"projectId":id}));
        let (revision, data) = self.library.query("session.watchList", &params, "", ctx);
        if revision != policy {
            return Err(super::DENIED);
        }
        let mut data = data?;
        let rows: Arc<[Arc<Value>]> =
            std::mem::take(data["sessions"].as_array_mut().expect("session list"))
                .into_iter()
                .map(Arc::new)
                .collect();
        cache.insert(
            self.filter.clone(),
            Catalog {
                generation,
                policy,
                roots: roots.clone(),
                rows: rows.clone(),
            },
        );
        Ok(rows)
    }

    pub(in crate::mobile) fn changes(
        &mut self,
        ctx: &egui::Context,
    ) -> Result<Option<(u64, Value)>, super::Failure> {
        let clock = self.clock_for(self.filter.as_deref());
        if self.last == Some(clock) {
            return Ok(None);
        }
        let roots = self.roots();
        let reload =
            self.last.is_none_or(|s| (s.1, s.2) != (clock.1, clock.2)) || self.allowed != roots;
        let states = self.library.feed.signals.lock().unwrap().states.clone();
        let mut updated = Vec::new();
        let mut removed = Vec::new();
        if reload {
            let rows = match self.catalog(clock.1, clock.2, &roots, ctx) {
                Ok(rows) => rows,
                Err(_) if !self.library.current(clock.2) => return Ok(None),
                Err(e) => return Err(e),
            };
            let mut next = BTreeMap::new();
            for row in rows.iter() {
                let Some(key) = row_key(row) else { continue };
                if !roots.contains(&key.0) {
                    continue;
                }
                let mut value = row.clone();
                let state = states.get(&key).copied().unwrap_or("idle");
                if value["status"] != state {
                    Arc::make_mut(&mut value)["status"] = state.into();
                }
                if self.previous.get(&key) != Some(&value) {
                    updated.push((*value).clone());
                }
                next.insert(key, value);
            }
            removed.extend(self.previous.iter().filter_map(|(key, row)| {
                if next.contains_key(key) {
                    return None;
                }
                Some(row["sessionKey"].as_str()?.to_owned())
            }));
            self.previous = next;
        } else {
            // Only open or previously open sessions can change on a worker-state wakeup.
            for key in self.previously_live.keys().chain(states.keys()) {
                let Some(row) = self.previous.get_mut(key) else {
                    continue;
                };
                let state = states.get(key).copied().unwrap_or("idle");
                if row["status"] != state {
                    Arc::make_mut(row)["status"] = state.into();
                    updated.push((**row).clone());
                }
            }
        }
        self.previously_live = states;
        self.last = Some(clock);
        self.allowed = roots;
        if updated.is_empty() && removed.is_empty() {
            return Ok(None);
        }
        let mut payload = json!({"sessions":updated});
        if !removed.is_empty() {
            payload["removed"] = json!(removed);
        }
        Ok(Some((
            clock.2,
            json!({"v":1,"k":"evt","m":"sessions.update","p":payload}),
        )))
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        let feed = &self.library.feed;
        let mut signals = feed.signals.lock().unwrap();
        signals.peers.remove(&self.id);
        feed.active.store(signals.peers.len(), Ordering::Release);
        if signals.peers.is_empty() {
            signals.chats.clear();
            signals.projects.clear();
            signals.states = Default::default();
            signals.catalog = signals.catalog.wrapping_add(1);
            drop(signals);
            feed.cache.lock().unwrap().clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        conversation::Dialog,
        mobile::library::{Grant, Project},
        storage::Paths,
    };
    use std::net::TcpListener;

    #[test]
    fn stopped_unwatched_or_unrelated_subscriptions_do_not_request_gui_or_catalog_reads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("chosen");
        let other = dir.path().join("other");
        let library = Arc::new(Library::default());
        for path in [&root, &other] {
            std::fs::create_dir(path).unwrap();
        }
        let paths = Paths {
            desktop: dir.path().join("data"),
            agent: dir.path().join("agent"),
        };
        library.set_projects(
            &paths,
            [&root, &other]
                .map(|path| Project {
                    path: path.clone(),
                    name: "Fixture".into(),
                    branch: String::new(),
                    repo: None,
                    temporary: false,
                })
                .into(),
        );
        library.grants(&[
            Grant::for_root(&root).unwrap(),
            Grant::for_root(&other).unwrap(),
        ]);
        let file = root.join("session.jsonl");
        let mut chat = Chat::new(root.clone(), Some(file.clone()), "Fixture".into());
        let ctx = egui::Context::default();
        ctx.set_request_repaint_callback(|_| {
            panic!("A cached status transition or idle period woke the GUI")
        });
        let observe = |chat: &Chat| library.supply(std::slice::from_ref(chat));
        observe(&chat);
        library.catalog_changed(&root, &[]);
        assert_eq!(library.feed.signals.lock().unwrap().version, 0);
        assert!(!library.feed.has_watchers());

        let ln = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let stream = TcpStream::connect(ln.local_addr().unwrap()).unwrap();
        let _remote = ln.accept().unwrap();
        let socket = SocketWait::new(&stream).unwrap();
        let mut watch = Subscription::register(11, library.clone(), socket.poller.clone());
        let args = json!({"projectId":root});
        let snapshot = json!({"sessions":[{"sessionKey":file,"projectId":root,"title":"Fixture","status":"idle","updatedAt":1}]});
        watch.reset(&args, &snapshot, watch.version(&args));
        let initial = watch.version(&args);
        library.catalog_changed(&other, &[]);
        let notified = watch.version(&args);
        library.catalog_changed(&other, &[]);
        assert_eq!(watch.version(&args), notified);
        assert_eq!(watch.version(&args).1, initial.1);
        assert!(watch.changes(&ctx).ok().unwrap().is_none());
        observe(&chat);
        assert!(watch.changes(&ctx).ok().unwrap().is_none());
        assert!(!watch.dirty());
        observe(&chat);
        assert!(!watch.dirty());

        for status in ["running", "needsInput", "failed", "idle"] {
            chat.busy = status == "running" || status == "needsInput";
            if status == "needsInput" {
                chat.dialog.push_back(Dialog {
                    req: json!({}),
                    input: String::new(),
                    form: None,
                    review: None,
                    deferred: false,
                });
            } else {
                chat.dialog.clear();
            }
            if status == "failed" {
                chat.notifications.failed("Fixture error");
            }
            if status == "idle" {
                chat.notifications.start();
                chat.notifications.finish(None);
            }
            observe(&chat);
            let (_, event) = watch.changes(&ctx).ok().unwrap().unwrap();
            assert_eq!(event["p"]["sessions"][0]["status"], status);
            assert!(!watch.dirty());
        }
        drop(watch);
        assert!(!library.feed.has_watchers());
        assert!(library.feed.cache.lock().unwrap().is_empty());
        assert!(library.feed.signals.lock().unwrap().states.is_empty());
        let version = library.feed.signals.lock().unwrap().version;
        chat.busy = true;
        library.catalog_changed(&root, &[]);
        observe(&chat);
        assert_eq!(library.feed.signals.lock().unwrap().version, version);
        assert!(!library.live.requested());
    }
}
