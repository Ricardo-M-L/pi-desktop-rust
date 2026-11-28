//! Confirm the draft model before sending a user's first prompt. Each dependent RPC is
//! issued only after the preceding one succeeded, as supported thinking levels depend on the model.
use crate::rpc::Worker;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::VecDeque;

#[derive(Default)]
pub(crate) struct Choice {
    pub(crate) model: Option<(String, String)>,
    pub(crate) thinking: Option<String>,
}
impl Choice {
    pub(crate) fn is_pending(&self) -> bool {
        self.model.is_some() || self.thinking.is_some()
    }
    pub(super) fn controls(&self) -> VecDeque<Value> {
        let mut controls = VecDeque::new();
        if let Some((provider, id)) = &self.model {
            controls.push_back(json!({"type":"set_model","provider":provider,"modelId":id}));
        }
        if let Some(level) = &self.thinking {
            controls.push_back(json!({"type":"set_thinking_level","level":level}));
        }
        controls
    }
}

pub(super) struct FirstTurn {
    pub(super) id: String,
    expected: Value,
    remaining: VecDeque<Value>,
    pub(super) original: Value,
    pub(super) text: String,
}

impl FirstTurn {
    pub(super) fn start(
        worker: &mut Worker,
        mut controls: VecDeque<Value>,
        text: String,
        original: Value,
    ) -> Result<Self> {
        let expected = controls.pop_front().expect("At least one draft control");
        let id = worker.send(expected.clone())?;
        Ok(Self {
            id,
            expected,
            remaining: controls,
            original,
            text,
        })
    }

    pub(super) fn confirm(&mut self, worker: &mut Worker, reply: &Value) -> Result<Option<String>> {
        ensure!(
            reply["success"] == true,
            "{}",
            reply["error"]
                .as_str()
                .unwrap_or("Could not apply draft settings")
        );
        if self.expected["type"] == "set_model" {
            ensure!(
                reply["data"]["provider"] == self.expected["provider"]
                    && reply["data"]["id"] == self.expected["modelId"],
                "The requested model was not confirmed"
            );
        }
        if let Some(next) = self.remaining.pop_front() {
            self.id = worker.send(next.clone())?;
            self.expected = next;
            Ok(None)
        } else {
            worker
                .send(json!({"type":"prompt","message":self.text}))
                .map(Some)
        }
    }
}
