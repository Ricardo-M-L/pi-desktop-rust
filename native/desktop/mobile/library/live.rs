use crate::{conversation::Chat, sidebar::path_key};
use eframe::egui;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
pub(super) struct Status {
    pub running: bool,
    pub status: &'static str,
    pub question: Option<String>,
    pub leaf: Option<Option<String>>,
    pub model: String,
    pub thinking: String,
    pub levels: Vec<String>,
}
type Records = HashMap<PathBuf, Status>;
#[derive(Default)]
pub(super) struct Lookup {
    pending: AtomicBool,
    waiters: Mutex<Vec<(HashSet<PathBuf>, mpsc::Sender<Records>)>>,
}
impl Lookup {
    #[cfg(test)]
    pub fn requested(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }
    pub fn read(
        &self,
        roots: HashSet<PathBuf>,
        ctx: &egui::Context,
    ) -> Result<Records, super::Failure> {
        let (tx, rx) = mpsc::channel();
        self.waiters.lock().unwrap().push((roots, tx));
        self.pending.store(true, Ordering::Release);
        ctx.request_repaint();
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|_| super::Failure("busy", "Desktop is unavailable"))
    }
    pub fn supply(&self, chats: &[Chat], seed: impl Fn(&Chat)) {
        if !self.pending.swap(false, Ordering::AcqRel) {
            return;
        }
        for (roots, tx) in std::mem::take(&mut *self.waiters.lock().unwrap()) {
            let records = chats
                .iter()
                .filter_map(|c| {
                    let path = c.file.as_deref()?;
                    if c.preview_parent.is_some() || !roots.contains(&path_key(&c.root)) {
                        return None;
                    }
                    if c.busy || !c.dialog.is_empty() {
                        seed(c);
                    }
                    Some((
                        path_key(path),
                        Status {
                            running: c.busy,
                            status: super::list::status(c),
                            question: super::list::question(c).map(str::to_owned),
                            leaf: c.leaf.clone(),
                            model: super::models::qualified(&c.provider, &c.model),
                            levels: c.levels.clone(),
                            thinking: c.thinking.clone(),
                        },
                    ))
                })
                .collect();
            let _ = tx.send(records);
        }
    }
}
