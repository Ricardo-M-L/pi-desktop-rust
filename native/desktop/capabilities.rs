//! Session-local opt-ins shared by desktop composition and the paired phone.
use crate::{app::App, canvas_bridge::key, rpc::Worker, storage};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::{path::Path, sync::LazyLock};

pub(crate) const IDS: [&str; 4] = ["pi-ui", "canvas", "browser", "chrome"];
const PREFERENCES: &str = "sessionCapabilities";
static METADATA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("capabilities.json")).unwrap());

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Active {
    pub canvas: bool,
    pub pi_ui: bool,
}
fn saved<'a>(config: &'a Map<String, Value>, key: &str) -> &'a [Value] {
    config
        .get(PREFERENCES)
        .and_then(|v| v.get(key))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}
pub(crate) fn catalog(config: &Map<String, Value>, file: &Path) -> Value {
    let selected = saved(config, &key(file));
    let mut rows = METADATA["catalog"].clone();
    for row in rows.as_array_mut().unwrap() {
        row["enabled"] = selected.contains(&row["id"]).into();
    }
    json!({"capabilities":rows})
}
pub(crate) fn change(config: &mut Map<String, Value>, file_key: &str, id: &str, on: bool) {
    let caps = config.entry(PREFERENCES).or_insert_with(|| json!({}));
    if !caps.is_object() {
        *caps = json!({})
    }
    let map = caps.as_object_mut().unwrap();
    let mut rows = map
        .remove(file_key)
        .and_then(|v| match v {
            Value::Array(rows) => Some(rows),
            _ => None,
        })
        .unwrap_or_default();
    if on {
        if !rows.iter().any(|v| v == id) {
            rows.push(id.into())
        }
    } else {
        rows.retain(|v| v != id);
    }
    if !rows.is_empty() {
        map.insert(file_key.into(), Value::Array(rows));
    }
}

impl Worker {
    pub(crate) fn sync_capabilities(&mut self, active: Active) -> Result<()> {
        if self.active_caps == active {
            return Ok(());
        }
        if active.canvas != self.active_caps.canvas {
            self.send(json!({"type":"desktop_canvas_enable","enabled":active.canvas}))?;
        }
        let mut sections = Map::new();
        if active.pi_ui {
            let body = include_str!("../../src/main/capabilities/pi-ui.md")
                .split_once("-->")
                .unwrap()
                .1
                .trim();
            sections.insert("desktop_pi_ui".into(), body.into());
        }
        if active.canvas {
            sections.insert("desktop_canvas".into(), METADATA["canvasPrompt"].clone());
        }
        self.send(json!({"type":"desktop_sections","sections":sections}))?;
        self.active_caps = active;
        Ok(())
    }
}
impl App {
    pub(crate) fn active_capabilities(&self, i: usize) -> Active {
        let Some(chat) = self.chats.get(i) else {
            return Active::default();
        };
        let Some(file) = &chat.file else {
            return chat.draft_caps;
        };
        let rows = saved(&self.config, &key(file));
        Active {
            canvas: rows.iter().any(|v| v == "canvas"),
            pi_ui: rows.iter().any(|v| v == "pi-ui"),
        }
    }
    pub(crate) fn set_capability(
        &mut self,
        chat: Option<usize>,
        file: Option<&Path>,
        id: &str,
        on: bool,
    ) -> Result<Value> {
        ensure!(IDS.contains(&id), "Unknown capability");
        if let Some(file) = file {
            let file_key = key(file);
            self.config = storage::edit_object(&self.paths.config(), |config| {
                change(config, &file_key, id, on)
            })?;
        } else {
            let draft = &mut self
                .chats
                .get_mut(chat.context("Missing session")?)
                .context("Missing chat")?
                .draft_caps;
            match id {
                "canvas" => draft.canvas = on,
                "pi-ui" => draft.pi_ui = on,
                _ => anyhow::bail!("Browser tools are unavailable"),
            }
        }
        if let Some(i) = chat {
            let active = self.active_capabilities(i);
            if let Some(worker) = &mut self.chats[i].worker {
                worker.sync_capabilities(active)?;
            }
        }
        if let Some(file) = file {
            let mut enabled = Vec::new();
            for v in saved(&self.config, &key(file)) {
                if let Some(s) = v.as_str()
                    && IDS.contains(&s)
                    && !enabled.contains(&s)
                {
                    enabled.push(s);
                }
            }
            Ok(json!({"enabled":enabled}))
        } else {
            Ok(json!({}))
        }
    }
    pub(crate) fn composer_tools(&mut self, ui: &mut eframe::egui::Ui, i: usize) {
        let l = self.lang;
        let active = self.active_capabilities(i);
        let file = self.chats[i].file.clone();
        let tools = ui.menu_button(l.t("Tools", "工具", "Инструменты"), |ui| {
            for (id, name, mut on) in [
                ("pi-ui", "pi-ui", active.pi_ui),
                ("canvas", l.t("Canvas", "画布", "Холст"), active.canvas),
            ] {
                let row = ui.checkbox(&mut on, name);
                #[cfg(feature = "qa-input")]
                crate::qa_input::target_widget(ui, &row, &format!("Capability {id}"));
                if row.changed() {
                    match self.set_capability(Some(i), file.as_deref(), id, on) {
                        Ok(_) if file.is_some() => {
                            self.preferences.mobile.settings_changed("capabilities")
                        }
                        Err(e) => self.error = e.to_string(),
                        _ => {}
                    }
                }
            }
        });
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(ui, &tools.response, "Composer Tools");
        let _ = tools;
    }
}
