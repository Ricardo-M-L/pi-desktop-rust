use super::{
    Adapter,
    network::{self, Operation, Reply},
};
use crate::{app::App, storage::Paths};
use anyhow::{Result, ensure};
use eframe::egui::Context;
use std::{
    collections::HashMap,
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
};

#[derive(Default)]
pub(super) struct Operations {
    running: HashMap<String, Receiver<Result<Reply>>>,
    pub options: HashMap<String, Vec<String>>,
    pub messages: HashMap<String, Result<String, String>>,
    reload: Option<(String, Vec<Receiver<Result<(), String>>>)>,
}
impl Operations {
    pub fn busy(&self, key: &str) -> bool {
        self.running.contains_key(key) || self.reload.as_ref().is_some_and(|(id, _)| id == key)
    }
    pub fn start(
        &mut self,
        op: Operation,
        key: &str,
        ctx: &Context,
        adapter: &Adapter,
        paths: &Paths,
        workspace: &Path,
    ) {
        let id = match op {
            Operation::Options => format!("options:{key}"),
            Operation::Action => format!("action:{key}"),
        };
        if self.busy(&id) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.running.insert(id.clone(), rx);
        self.messages.remove(&id);
        let key = key.to_owned();
        let ctx = ctx.clone();
        let adapter = adapter.clone();
        let paths = paths.clone();
        let workspace = workspace.to_owned();
        std::thread::spawn(move || {
            let _ = tx.send(network::run(&adapter, &paths, &workspace, &key, op));
            ctx.request_repaint();
        });
    }
    pub fn poll(&mut self) {
        self.running.retain(|key, rx| {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return true,
                Err(_) => Err(anyhow::anyhow!("Adapter operation stopped")),
            };
            match result {
                Ok(Reply::Options(values)) => {
                    self.options.insert(key.clone(), values);
                }
                Ok(Reply::Status(msg)) => {
                    self.messages.insert(key.clone(), Ok(msg));
                }
                Err(e) => {
                    self.messages.insert(key.clone(), Err(e.to_string()));
                }
            }
            false
        });
        let Some((id, inflight)) = &mut self.reload else {
            return;
        };
        let mut error = None;
        inflight.retain(|rx| match rx.try_recv() {
            Err(TryRecvError::Empty) => true,
            Ok(Ok(())) => false,
            Ok(Err(e)) => {
                error = Some(e);
                false
            }
            Err(_) => {
                error = Some("Resource reload interrupted".into());
                false
            }
        });
        if let Some(e) = error {
            self.messages.insert(id.clone(), Err(e));
        }
        if inflight.is_empty() {
            self.messages
                .entry(id.clone())
                .or_insert_with(|| Ok("reloaded".into()));
            self.reload = None;
        }
    }
}
impl crate::conversation::Chat {
    pub(crate) fn request_adapter_reload(&mut self) -> Result<mpsc::Receiver<Result<(), String>>> {
        ensure!(!self.busy && self.adapter_reload.is_none(), "SESSION_BUSY");
        let worker = self.worker.as_mut().ok_or_else(|| anyhow::anyhow!("Worker is not running"))?;
        let request = worker.send(serde_json::json!({"type":"desktop_reload"}))?;
        let (sender, response) = mpsc::channel();
        self.adapter_reload = Some((request, sender));
        Ok(response)
    }
}
impl App {
    pub(crate) fn run_adapter_reload(&mut self, id: String) {
        let result = (|| -> Result<_> {
            let workspace = self
                .project
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Open a project first"))?;
            let mut slots = self
                .chats
                .iter_mut()
                .filter(|c| c.root == workspace && c.worker.is_some())
                .collect::<Vec<_>>();
            ensure!(
                !slots.iter().any(|c| c.busy || c.adapter_reload.is_some()),
                "SESSION_BUSY"
            );
            let mut pending = Vec::new();
            for chat in &mut slots {
                pending.push(chat.request_adapter_reload()?);
            }
            self.reload_adapters();
            Ok(pending)
        })();
        if let Some(panel) = &mut self.preferences.adapter {
            let key = format!("action:{id}");
            match result {
                Ok(pending) => {
                    panel.operations.messages.remove(&key);
                    panel.operations.reload = Some((key, pending));
                    panel.operations.poll();
                }
                Err(error) => {
                    panel
                        .operations
                        .messages
                        .insert(key, Err(error.to_string()));
                }
            }
        }
    }
}
