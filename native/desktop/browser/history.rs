//! Device-local visit history shared by the address field and new tabs.
use crate::{browser_store, storage};
use anyhow::Result;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::mpsc, thread};

const LIMIT: usize = 400;
const KEY: &[u8] = b"_file://\0\x01pi-browser-history-v1";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Visit {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub visits: u64,
    #[serde(default)]
    pub last_at: i64,
}

pub(crate) enum Change {
    Visit(Visit),
    Title(String, String),
    Remove(String),
    Clear,
}

impl Change {
    fn apply(&self, list: &mut Vec<Visit>) {
        match self {
            Self::Visit(next) => {
                let mut entry = next.clone();
                if let Some(i) = list.iter().position(|v| v.url == next.url) {
                    let previous = list.remove(i);
                    entry.visits = previous.visits.saturating_add(1);
                    if entry.title.is_empty() {
                        entry.title = previous.title;
                    }
                }
                list.insert(0, entry);
                list.truncate(LIMIT);
            }
            Self::Title(url, title) => {
                if !title.is_empty()
                    && let Some(entry) = list.iter_mut().find(|v| v.url == *url)
                {
                    entry.title.clone_from(title);
                }
            }
            Self::Remove(url) => list.retain(|v| v.url != *url),
            Self::Clear => list.clear(),
        }
    }
}

fn read(profile: &Path, path: &Path) -> Result<Vec<Visit>> {
    if path.try_exists()? {
        return storage::read_json(path);
    }
    let old = profile.join("Local Storage/leveldb");
    if !old.join("CURRENT").try_exists()? {
        return Ok(Vec::new());
    }
    let history = storage::chromium::read_item(&old, KEY, |bytes| {
        let value: serde_json::Value = serde_json::from_str(&storage::chromium::text(bytes)?)?;
        let list = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| serde_json::from_value::<Visit>(v.clone()).ok())
            .filter(|v| v.url != browser_store::BLANK && browser_store::allowed(&v.url))
            .take(LIMIT)
            .collect();
        Ok(list)
    })?;
    Ok(history.unwrap_or_default())
}

fn load(profile: &Path, path: &Path) -> Result<Vec<Visit>> {
    if path.try_exists()? || !profile.join("Local Storage/leveldb/CURRENT").try_exists()? {
        return read(profile, path);
    }
    storage::edit_json_from(path, |p| read(profile, p), |_| Ok(()))
}

struct Worker {
    tx: mpsc::Sender<(u64, Change)>,
    replies: mpsc::Receiver<(u64, Result<Vec<Visit>, String>)>,
    thread: thread::JoinHandle<()>,
}

#[derive(Default)]
pub(crate) struct History {
    pub entries: Vec<Visit>,
    worker: Option<Worker>,
    sent: u64,
}

impl History {
    pub fn start(&mut self, ctx: &egui::Context, profile: &Path) {
        if self.worker.is_some() {
            return;
        }
        let profile = profile.to_owned();
        let ctx = ctx.clone();
        let (tx, commands) = mpsc::channel::<(u64, Change)>();
        let (reply, replies) = mpsc::channel();
        let thread = thread::spawn(move || {
            let path = profile.join("native-browser/history.json");
            let send = |id, result: Result<Vec<Visit>>| {
                if reply.send((id, result.map_err(|e| e.to_string()))).is_ok() {
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
            };
            send(0, load(&profile, &path));
            for (id, change) in commands {
                let result = storage::edit_json_from(
                    &path,
                    |p| {
                        // Clearing must also work when the old Electron data cannot be imported.
                        if matches!(change, Change::Clear) {
                            Ok(Vec::new())
                        } else {
                            read(&profile, p)
                        }
                    },
                    |list| {
                        change.apply(list);
                        Ok(())
                    },
                );
                send(id, result);
            }
        });
        self.worker = Some(Worker {
            tx,
            replies,
            thread,
        });
    }

    pub fn poll(&mut self) -> Result<bool, String> {
        let Some(worker) = &self.worker else {
            return Ok(false);
        };
        let mut changed = false;
        for (id, result) in worker.replies.try_iter() {
            if id == self.sent {
                let entries = result?;
                if entries != self.entries {
                    self.entries = entries;
                    changed = true;
                }
            }
        }
        Ok(changed)
    }

    pub fn change(&mut self, change: Change) {
        let Some(worker) = &self.worker else { return };
        self.sent += 1;
        change.apply(&mut self.entries);
        let _ = worker.tx.send((self.sent, change));
    }
}

impl Drop for History {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            drop(worker.tx);
            let _ = worker.thread.join();
        }
    }
}

impl super::Browser {
    pub(crate) fn sync_history(&mut self, ctx: &egui::Context, profile: &Path) {
        self.history.start(ctx, profile);
        match self.history.poll() {
            Ok(true) => self.address_box.dirty = true,
            Err(error) => self.error = error,
            _ => {}
        }
        let Some(tab) = self
            .active
            .and_then(|id| self.tabs.iter_mut().find(|t| t.id == id))
        else {
            return;
        };
        if tab.private
            || tab.sleeping
            || !tab.history_ready
            || tab.loading
            || tab.url == browser_store::BLANK
        {
            return;
        }
        if let Some((url, title)) = &tab.recorded
            && url == &tab.url
            && title == &tab.title
        {
            return;
        }
        let change = if tab
            .recorded
            .as_ref()
            .is_some_and(|(url, _)| url == &tab.url)
        {
            Change::Title(tab.url.clone(), tab.title.clone())
        } else {
            Change::Visit(Visit {
                url: tab.url.clone(),
                title: tab.title.clone(),
                visits: 1,
                last_at: chrono::Utc::now().timestamp_millis(),
            })
        };
        tab.recorded = Some((tab.url.clone(), tab.title.clone()));
        self.history.change(change);
        self.address_box.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(url: &str, title: &str, at: i64) -> Change {
        Change::Visit(Visit {
            url: url.into(),
            title: title.into(),
            last_at: at,
            visits: 1,
        })
    }

    #[test]
    fn revisits_keep_titles_and_counts_while_late_titles_cannot_resurrect_removed_urls() {
        let mut list = vec![];
        for i in 0..=LIMIT {
            visit(&format!("https://example.org/{i}"), "", i as i64).apply(&mut list);
        }
        assert_eq!(list.len(), LIMIT);
        assert!(!list.iter().any(|e| e.url == "https://example.org/0"));
        let url = "https://example.org/1";
        Change::Title(url.into(), "标题".into()).apply(&mut list);
        visit(url, "", 912).apply(&mut list);
        assert_eq!(
            (&*list[0].title, list[0].visits, list[0].last_at),
            ("标题", 2, 912)
        );
        Change::Remove(url.into()).apply(&mut list);
        Change::Title(url.into(), "Late".into()).apply(&mut list);
        assert!(!list.iter().any(|e| e.url == url));
    }

    #[test]
    fn separate_browser_windows_merge_writes_and_clearing_is_durable() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("native-browser/history.json");
        let ctx = egui::Context::default();
        let mut first = History::default();
        let mut second = History::default();
        first.start(&ctx, root.path());
        second.start(&ctx, root.path());
        first.change(visit("https://a.example/", "A", 1));
        second.change(visit("https://b.example/", "B", 2));
        drop(first);
        drop(second);
        let entries = load(root.path(), &path).unwrap();
        assert_eq!(entries.len(), 2);
        let mut clear = History::default();
        clear.start(&ctx, root.path());
        clear.change(Change::Clear);
        drop(clear);
        assert!(path.is_file() && load(root.path(), &path).unwrap().is_empty());
    }
}
