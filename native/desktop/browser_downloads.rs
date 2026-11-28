pub(crate) mod aria;
mod history;
#[cfg(feature = "qa-input")]
mod qa;
mod ui;
use anyhow::{Context, Result, ensure};
pub(crate) use history::State as DownloadState;
use std::{
    cell::RefCell,
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use tempfile::{TempDir, TempPath};
use uuid::Uuid;

pub struct Item {
    pub data: history::Record,
    private: bool,
    pub cancel: Option<Arc<aria::Control>>,
}
pub enum Event {
    Start(Item),
    End(Uuid, Result<PathBuf, String>),
    Replaced(Uuid),
    Error(String),
}
#[derive(Default)]
pub struct Downloads {
    pub items: Vec<Item>,
    history: Option<PathBuf>,
    #[cfg(feature = "qa-input")]
    trace: qa::Trace,
    pub error: String,
}
impl Downloads {
    pub fn load(&mut self, profile: &Path) {
        if self.history.is_some() {
            return;
        }
        #[cfg(feature = "qa-input")]
        {
            self.trace.enabled = std::env::var_os("PI_DESKTOP_QA_DOWNLOAD_MENU").is_some();
        }
        let path = profile.join("browser-downloads.json");
        match history::load(&path) {
            Ok(mut rows) => {
                rows.reverse();
                self.items.extend(rows.into_iter().map(|data| Item {
                    data,
                    private: false,
                    cancel: None,
                }));
            }
            Err(e) => self.error = e.to_string(),
        }
        self.history = Some(path);
    }
    pub fn clear_finished(&mut self) -> Result<()> {
        if let Some(path) = self.history.as_deref() {
            let ids = self
                .items
                .iter()
                .filter(|i| !i.private && i.data.state != DownloadState::Progressing)
                .map(|i| i.data.id.as_str())
                .collect();
            history::clear(path, ids)?;
        }
        self.items
            .retain(|i| i.data.state == DownloadState::Progressing);
        Ok(())
    }
    pub fn event(&mut self, e: Event) {
        match e {
            Event::Start(item) => {
                let pos = self
                    .items
                    .partition_point(|i| i.data.started_at <= item.data.started_at);
                self.items.insert(pos, item);
            }
            Event::Replaced(id) => {
                let id = id.to_string();
                self.items.retain(|i| i.data.id != id);
            }
            Event::End(id, result) => {
                let id = id.to_string();
                if let Some(i) = self.items.iter_mut().find(|i| i.data.id == id) {
                    let cancelled = i.cancel.take().is_some_and(|c| c.is_cancelled());
                    match result {
                        Ok(path) => {
                            let size = fs::metadata(&path).map(|m| m.len()).unwrap_or_default();
                            if let Some(name) = path.file_name() {
                                i.data.file_name = name.to_string_lossy().into_owned();
                            }
                            i.data.save_path = path;
                            i.data.state = DownloadState::Completed;
                            i.data.total = size;
                            i.data.received = size;
                        }
                        Err(message) => {
                            i.data.state = if cancelled {
                                DownloadState::Cancelled
                            } else {
                                DownloadState::Failed
                            };
                            i.data.error = Some(message);
                        }
                    }
                    if !i.private
                        && let Some(path) = self.history.as_deref()
                        && let Err(e) = history::finish(path, &i.data)
                    {
                        self.error = e.to_string();
                    }
                }
            }
            Event::Error(message) => self.error = message,
        }
    }
}
struct Transfer {
    id: Uuid,
    dir: TempDir,
    name: String,
}
impl Transfer {
    fn path(&self) -> PathBuf {
        self.dir.path().join("payload")
    }
    fn publish(self) -> Result<PathBuf> {
        ensure!(
            self.path().is_file(),
            "The browser did not provide a finished file"
        );
        let dir = self
            .dir
            .path()
            .parent()
            .context("Missing downloads directory")?;
        let mut temp = TempPath::try_from_path(self.path())?;
        let basename = Path::new(&self.name);
        let stem = basename
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("download");
        let ext = basename
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| format!(".{s}"))
            .unwrap_or_default();
        for suffix in 0_u64.. {
            let name = if suffix == 0 {
                self.name.clone()
            } else {
                format!("{stem} ({suffix}){ext}")
            };
            let path = dir.join(name);
            match temp.persist_noclobber(&path) {
                Ok(()) => return Ok(path),
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => temp = e.path,
                Err(e) => return Err(e.into()),
            }
        }
        unreachable!()
    }
}
#[derive(Default)]
struct Batch {
    pending: Vec<Transfer>,
    ended: usize,
    successful: usize,
}
struct State {
    batches: HashMap<String, Batch>,
    notify: Box<dyn Fn(Event)>,
    folder: PathBuf,
    private: bool,
}
impl Drop for State {
    fn drop(&mut self) {
        for batch in self.batches.values() {
            for t in &batch.pending {
                (self.notify)(Event::End(t.id, Err("Download interrupted".into())));
            }
        }
    }
}
#[derive(Clone)]
pub struct Handler(Rc<RefCell<State>>);
impl Handler {
    pub(crate) fn folder() -> PathBuf {
        dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir)
            .join("pi-browser")
    }
    pub fn new(private: bool, notify: impl Fn(Event) + 'static) -> Self {
        let handler = Self::at(Self::folder(), notify);
        handler.0.borrow_mut().private = private;
        handler
    }
    pub fn at(dir: PathBuf, notify: impl Fn(Event) + 'static) -> Self {
        Self(Rc::new(RefCell::new(State {
            batches: HashMap::new(),
            notify: Box::new(notify),
            folder: dir,
            private: false,
        })))
    }
    pub(crate) fn is_receiving(&self) -> bool {
        !self.0.borrow().batches.is_empty()
    }
    fn prepare(&self, dest: &Path) -> Result<Transfer> {
        fs::create_dir_all(&self.0.borrow().folder)?;
        let mut name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download")
            .chars()
            .map(|c| {
                if c.is_control()
                    || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                {
                    '_'
                } else {
                    c
                }
            })
            .take(180)
            .collect::<String>();
        name = name
            .trim_matches(|c: char| c.is_whitespace() || c == '.')
            .to_owned();
        if name.is_empty() {
            name = "download".into();
        }
        let dir = tempfile::Builder::new()
            .prefix(".pi-transfer-")
            .tempdir_in(&self.0.borrow().folder)?;
        Ok(Transfer {
            id: Uuid::new_v4(),
            dir,
            name,
        })
    }
    fn started(&self, transfer: &Transfer, url: &str, cancel: Option<Arc<aria::Control>>) {
        let state = self.0.borrow();
        (state.notify)(Event::Start(Item {
            data: history::Record {
                id: transfer.id.to_string(),
                url: url.into(),
                file_name: transfer.name.clone(),
                save_path: state.folder.join(&transfer.name),
                received: 0,
                total: 0,
                speed: 0,
                state: DownloadState::Progressing,
                via: if cancel.is_some() {
                    "aria2"
                } else {
                    "electron"
                }
                .into(),
                started_at: chrono::Utc::now().timestamp_millis(),
                error: None,
                extra: Default::default(),
            },
            private: state.private,
            cancel,
        }));
    }
    pub fn start(&mut self, url: String, dest: &mut PathBuf) -> bool {
        let transfer = match self.prepare(dest) {
            Ok(t) => t,
            Err(e) => {
                (self.0.borrow().notify)(Event::Error(e.to_string()));
                return false;
            }
        };
        *dest = transfer.path();
        self.started(&transfer, &url, None);
        self.0
            .borrow_mut()
            .batches
            .entry(url)
            .or_default()
            .pending
            .push(transfer);
        true
    }
    pub(crate) fn accelerate(
        &self,
        url: String,
        dest: &Path,
        options: aria::Options,
        done: impl FnOnce(Uuid, Result<PathBuf, String>, bool) + Send + 'static,
    ) -> bool {
        let Ok(transfer) = self.prepare(dest) else {
            return false;
        };
        let cancel = Arc::new(aria::Control::default());
        self.started(&transfer, &url, Some(cancel.clone()));
        std::thread::spawn(move || {
            let id = transfer.id;
            let downloaded = options.download(&url, transfer.dir.path(), &cancel);
            let retry = downloaded.is_err()
                && !cancel.is_cancelled()
                && !transfer.path().metadata().is_ok_and(|m| m.len() > 0);
            let result = downloaded
                .and_then(|_| transfer.publish())
                .map_err(|e| e.to_string());
            done(id, result, retry);
        });
        true
    }
    pub fn finish(&self, url: String, path: Option<PathBuf>, success: bool) {
        let mut state = self.0.borrow_mut();
        let Some(batch) = state.batches.get_mut(&url) else {
            return;
        };
        let finished = if let Some(index) =
            path.and_then(|p| batch.pending.iter().position(|t| t.path() == p))
        {
            vec![(batch.pending.remove(index), success)]
        } else {
            // WKDownload supplies only the URL on completion. Concurrent downloads of the
            // same URL get separate staging files. Publish them together once every one ends.
            batch.ended += 1;
            batch.successful += usize::from(success);
            if batch.ended < batch.pending.len() {
                return;
            }
            let ok = batch.successful == batch.ended;
            std::mem::take(&mut batch.pending)
                .into_iter()
                .map(|t| (t, ok))
                .collect()
        };
        if batch.pending.is_empty() {
            state.batches.remove(&url);
        }
        for (transfer, ok) in finished {
            let id = transfer.id;
            let result = if ok {
                transfer.publish().map_err(|e| e.to_string())
            } else {
                Err("Download failed".into())
            };
            (state.notify)(Event::End(id, result));
        }
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }
}
