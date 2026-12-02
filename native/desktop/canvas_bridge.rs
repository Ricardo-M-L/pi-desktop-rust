use crate::app::App;
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use std::path::Path;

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

impl App {
    pub(crate) fn canvas_enabled(&self, i: usize) -> bool {
        self.active_capabilities(i).canvas
    }
    pub(crate) fn set_canvas_enabled(&mut self, i: usize, on: bool) -> Result<()> {
        let file = self
            .chats
            .get(i)
            .context("Session is unavailable")?
            .file
            .clone();
        self.set_capability(Some(i), file.as_deref(), "canvas", on)?;
        if file.is_some() {
            self.preferences.mobile.settings_changed("capabilities");
        }
        Ok(())
    }
    pub(crate) fn adopt_draft_capabilities(&mut self, i: usize) {
        let Some(file) = self.chats[i].file.clone() else {
            return;
        };
        let draft = std::mem::take(&mut self.chats[i].draft_caps);
        if draft == Default::default()
            || self
                .config
                .get("sessionCapabilities")
                .and_then(|m| m.get(key(&file)))
                .is_some()
        {
            return;
        }
        let file_key = key(&file);
        let apply = |config: &mut serde_json::Map<String, Value>| {
            for (id, on) in [("pi-ui", draft.pi_ui), ("canvas", draft.canvas)] {
                if on {
                    crate::capabilities::change(config, &file_key, id, true);
                }
            }
        };
        match crate::storage::edit_object(&self.paths.config(), apply) {
            Ok(config) => self.config = config,
            Err(e) => {
                apply(&mut self.config);
                self.chats[i].error = e.to_string();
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
