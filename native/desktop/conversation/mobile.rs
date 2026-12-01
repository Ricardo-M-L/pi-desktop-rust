use super::{Chat, Paths};
use crate::mobile::control::{Navigation, Receipt};
use anyhow::Result;
use eframe::egui;
use serde_json::{Value, json};
use std::time::Instant;

pub(super) enum Pending {
    Send(Receipt),
    Rename(Receipt, String),
    Drain(Receipt),
    Dequeue(Receipt),
    Navigate(Receipt, Navigation),
    Abort(Receipt, Vec<String>),
}

impl Chat {
    pub(crate) fn mobile_send(
        &mut self,
        paths: &Paths,
        ctx: &egui::Context,
        mode: &str,
        text: String,
        canvas_enabled: bool,
        receipt: crate::mobile::control::Receipt,
    ) -> Result<()> {
        anyhow::ensure!(
            !self.navigating() && self.first_turn.is_none(),
            "Session is changing"
        );
        self.bind(paths, ctx)?;
        let worker = self.worker.as_mut().unwrap();
        worker.sync_canvas(canvas_enabled)?;
        let id = worker.send(json!({"type":mode, "message":text}))?;
        self.mobile_sends.insert(id, Pending::Send(receipt));
        self.sent.push(text);
        self.last_idle = Instant::now();
        self.home = None;
        self.generation += 1;
        Ok(())
    }

    pub(crate) fn mobile_navigate(
        &mut self,
        paths: &Paths,
        ctx: &egui::Context,
        kind: Navigation,
        entry: String,
        receipt: Receipt,
    ) -> Result<()> {
        anyhow::ensure!(
            !self.busy && !self.navigating() && self.first_turn.is_none(),
            "Session is busy"
        );
        self.bind(paths, ctx)?;
        let id = self
            .worker
            .as_mut()
            .unwrap()
            .send(json!({"type":"desktop_navigate","entryId":entry,"abortIfBusy":false}))?;
        self.pending
            .insert(id.clone(), json!({"navigation":true,"entryId":entry}));
        self.mobile_sends
            .insert(id, Pending::Navigate(receipt, kind));
        self.last_idle = Instant::now();
        Ok(())
    }

    pub(crate) fn mobile_rename(&mut self, title: String, receipt: Receipt) {
        if let Some(worker) = &mut self.worker
            && let Ok(id) = worker.send(json!({"type":"set_session_name","name":title}))
        {
            self.mobile_sends
                .insert(id, Pending::Rename(receipt, title));
        }
    }
    pub(crate) fn mobile_dequeue(&mut self, index: Option<u64>, receipt: Receipt) {
        let Some(worker) = &mut self.worker else {
            receipt.dequeued(json!([]));
            return;
        };
        if let Ok(id) = worker.send(json!({"type":"desktop_dequeue","index":index})) {
            self.mobile_sends.insert(id, Pending::Dequeue(receipt));
        }
    }
    pub(crate) fn mobile_abort(&mut self, receipt: Receipt) {
        let Some(worker) = &mut self.worker else {
            receipt.aborted(Vec::new());
            return;
        };
        if let Ok(id) = worker.send(json!({"type":"clear_queue"})) {
            self.mobile_sends.insert(id, Pending::Drain(receipt));
        }
    }
    pub(super) fn mobile_closed(&mut self) {
        for (_, pending) in self.mobile_sends.drain() {
            if let Pending::Abort(receipt, restored) = pending {
                receipt.aborted(restored);
            }
        }
    }
    pub(super) fn mobile_reply(&mut self, response: &Value) -> bool {
        let Some(request) = response["id"]
            .as_str()
            .and_then(|id| self.mobile_sends.remove(id))
        else {
            return false;
        };
        match request {
            Pending::Rename(receipt, title) => {
                let success = response["success"] == true;
                if success {
                    self.title.clone_from(&title);
                    self.refresh = true;
                }
                receipt.renamed(&title, success);
            }
            Pending::Send(receipt) => receipt.worker(response),
            Pending::Navigate(receipt, kind) => receipt.navigated(kind, response),
            Pending::Dequeue(receipt) => {
                let restored =
                    (response["success"] == true).then(|| response["data"]["restored"].clone());
                receipt.dequeued(restored.unwrap_or(Value::Null));
            }
            Pending::Drain(receipt) => {
                let restored = super::queue_snapshot(&response["data"]).0;
                if let Some(worker) = &mut self.worker
                    && let Ok(id) = worker.send(json!({"type":"abort"}))
                {
                    self.mobile_sends
                        .insert(id, Pending::Abort(receipt, restored));
                } else {
                    self.prepend_queued(&restored);
                }
            }
            Pending::Abort(receipt, restored) => {
                if response["success"] == true {
                    receipt.aborted(restored);
                } else {
                    self.prepend_queued(&restored);
                    receipt.worker(response);
                }
            }
        }
        true
    }
}
