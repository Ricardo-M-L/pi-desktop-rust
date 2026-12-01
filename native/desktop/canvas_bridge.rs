use crate::{app::App, rpc::Worker, storage};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Map, Value, json};
use std::path::Path;

const CAPABILITIES: &str = "sessionCapabilities";
const TOOLS: [&str; 4] = [
    "canvas_present",
    "canvas_update",
    "canvas_read",
    "canvas_close",
];

pub(crate) fn key(file: &Path) -> String {
    let mut path = file.to_string_lossy().trim().replace('\\', "/");
    if let Some(local) = path.strip_prefix("//?/") {
        path = local
            .strip_prefix("UNC/")
            .map_or_else(|| local.to_owned(), |p| format!("//{p}"));
    }
    let unc = path.starts_with("//");
    let mut previous_slash = false;
    path.retain(|c| {
        let duplicate = c == '/' && previous_slash;
        previous_slash = c == '/';
        !duplicate
    });
    if unc {
        path.insert(0, '/');
    }
    if path.as_bytes().get(1..3) == Some(b":/") {
        path[..1].make_ascii_uppercase();
    }
    path
}

fn set_preference(config: &mut Map<String, Value>, key: &str, enabled: bool) {
    let caps = config.entry(CAPABILITIES).or_insert_with(|| json!({}));
    if !caps.is_object() {
        *caps = json!({});
    }
    let by_session = caps.as_object_mut().unwrap();
    let mut list = by_session
        .remove(key)
        .and_then(|v| match v {
            Value::Array(v) => Some(v),
            _ => None,
        })
        .unwrap_or_default();
    list.retain(|cap| cap != "canvas");
    if enabled {
        list.push(json!("canvas"));
    }
    if !list.is_empty() {
        by_session.insert(key.to_owned(), Value::Array(list));
    }
}

impl Worker {
    pub(crate) fn sync_canvas(&mut self, enabled: bool) -> Result<()> {
        if self.canvas_enabled != enabled {
            self.send(json!({"type":"desktop_canvas_enable","enabled":enabled}))?;
            self.canvas_enabled = enabled;
        }
        Ok(())
    }
}

impl App {
    pub(crate) fn canvas_enabled(&self, chat: usize) -> bool {
        let Some(c) = self.chats.get(chat) else {
            return false;
        };
        match c.file.as_deref() {
            None => c.draft_canvas_enabled,
            Some(file) => self
                .config
                .get(CAPABILITIES)
                .and_then(|map| map.get(key(file)))
                .and_then(Value::as_array)
                .is_some_and(|caps| caps.iter().any(|cap| cap == "canvas")),
        }
    }

    pub(crate) fn set_canvas_enabled(&mut self, chat: usize, enabled: bool) -> Result<()> {
        let c = self.chats.get_mut(chat).context("Session is unavailable")?;
        if let Some(file) = &c.file {
            let key = key(file);
            self.config = storage::edit_object(&self.paths.config(), |config| {
                set_preference(config, &key, enabled)
            })?;
        } else {
            c.draft_canvas_enabled = enabled;
        }
        if let Some(w) = &mut c.worker {
            w.sync_canvas(enabled)?;
        }
        Ok(())
    }

    pub(crate) fn adopt_canvas_draft(&mut self, chat: usize) {
        let c = &mut self.chats[chat];
        if c.draft_canvas_enabled
            && let Some(file) = &c.file
        {
            c.draft_canvas_enabled = false;
            let has_settings = self
                .config
                .get(CAPABILITIES)
                .and_then(|m| m.get(key(file)))
                .is_some();
            if !has_settings && let Err(error) = self.set_canvas_enabled(chat, true) {
                let key = key(self.chats[chat].file.as_ref().unwrap());
                set_preference(&mut self.config, &key, true);
                self.chats[chat].error = error.to_string();
            }
        }
    }

    pub(crate) fn dispatch_canvas(&mut self, chat: usize, mut event: Value, ctx: &egui::Context) {
        let Some(id) = event["id"].as_str().map(str::to_owned) else {
            return;
        };
        let Some(worker) = self.chats[chat].worker.as_mut() else {
            return;
        };
        if !worker.canvas_calls.insert(id.clone()) {
            return;
        }
        let args = event["args"].take();
        let tool = event["tool"].as_str().unwrap_or_default();
        let result = (|| {
            ensure!(
                self.canvas_enabled(chat),
                "Canvas is disabled for this session"
            );
            ensure!(
                TOOLS.contains(&tool) && args.is_object(),
                "Invalid Canvas request"
            );
            if let (Some(request), Some(file)) = (
                event["sessionFile"].as_str(),
                self.chats[chat].file.as_ref(),
            ) {
                ensure!(
                    key(Path::new(request)) == key(file),
                    "Canvas session changed"
                );
            }
            self.canvas_tool(chat, tool, &args)
        })();
        if tool == "canvas_read"
            && args["includeScreenshot"] == true
            && let Ok(summary) = &result
            && self.canvas_screenshot(chat, &args, ctx, &id, summary)
        {
            return;
        }
        self.reply_canvas(chat, &id, result);
    }

    pub(crate) fn reply_canvas(&mut self, chat: usize, call_id: &str, result: Result<Value>) {
        let Some(c) = self.chats.get_mut(chat) else {
            return;
        };
        let Some(worker) = &mut c.worker else { return };
        if !worker.canvas_calls.remove(call_id) {
            return;
        }
        let output = match result {
            Ok(v) if v["content"].is_array() => v,
            Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
            Err(error) => {
                json!({"isError":true,"content":[{"type":"text","text":error.to_string()}]})
            }
        };
        if let Err(err) =
            worker.send(json!({"type":"desktop_canvas_response","id":call_id,"result":output}))
        {
            c.error = err.to_string();
        }
    }
}

#[cfg(test)]
mod tests;
