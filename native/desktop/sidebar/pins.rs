use crate::{conversation::file_label, storage};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Pin {
    pub session_file: PathBuf,
    pub session_id: String,
    pub workspace_path: PathBuf,
    pub title: String,
    pub kind: String,
    pub pinned_at: i64,
}
impl Default for Pin {
    fn default() -> Self {
        Self {
            session_file: PathBuf::new(),
            session_id: String::new(),
            workspace_path: PathBuf::new(),
            title: String::new(),
            kind: "project".into(),
            pinned_at: 0,
        }
    }
}
impl Pin {
    pub fn new(file: &Path, root: &Path, title: &str, id: &str) -> Self {
        Self {
            session_file: file.into(),
            workspace_path: root.into(),
            title: title.into(),
            session_id: id.into(),
            kind: if root
                .components()
                .any(|c| c.as_os_str() == "sandbox-workspaces")
            {
                "sandbox"
            } else {
                "project"
            }
            .into(),
            pinned_at: chrono::Utc::now().timestamp_millis(),
        }
    }
}
pub fn read(conf: &Map<String, Value>) -> Vec<Pin> {
    let meta = conf.get("pinnedSessionMeta").and_then(Value::as_object);
    conf.get("pinnedSessions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .map(|path| {
            let file = Path::new(path);
            let key = super::path_key(file);
            let record = meta.and_then(|m| {
                m.get(path).or_else(|| {
                    m.iter()
                        .find(|(k, _)| super::path_key(Path::new(k)) == key)
                        .map(|(_, v)| v)
                })
            });
            let mut pin = record
                .and_then(|v| serde_json::from_value::<Pin>(v.clone()).ok())
                .unwrap_or_default();
            pin.session_file = file.into();
            if pin.title.is_empty() {
                pin.title = file_label(file);
            }
            pin
        })
        .collect()
}
pub fn toggle(config: &Path, pin: Pin) -> Result<Map<String, Value>> {
    storage::edit_object(config, |m| {
        let key = super::path_key(&pin.session_file);
        let mut items = m
            .remove("pinnedSessions")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let previous = items.len();
        items.retain(|item| {
            item.as_str()
                .is_none_or(|path| super::path_key(Path::new(path)) != key)
        });
        let unpinned = items.len() != previous;
        let mut meta = m
            .remove("pinnedSessionMeta")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        meta.retain(|name, _| super::path_key(Path::new(name)) != key);
        if !unpinned {
            items.insert(0, json!(pin.session_file));
            meta.insert(
                pin.session_file.to_string_lossy().replace('\\', "/"),
                json!(pin),
            );
        }
        m.insert("pinnedSessions".into(), Value::Array(items));
        m.insert("pinnedSessionMeta".into(), Value::Object(meta));
    })
}

pub fn forget(config: &Path, file: &Path) -> Result<Map<String, Value>> {
    storage::edit_object(config, |m| {
        let key = super::path_key(file);
        if let Some(items) = m.get_mut("pinnedSessions").and_then(Value::as_array_mut) {
            items.retain(|v| {
                v.as_str()
                    .is_none_or(|p| super::path_key(Path::new(p)) != key)
            });
        }
        if let Some(meta) = m
            .get_mut("pinnedSessionMeta")
            .and_then(Value::as_object_mut)
        {
            meta.retain(|p, _| super::path_key(Path::new(p)) != key);
        }
    })
}

pub(super) fn sync(config: &Path, updated: &[Pin]) -> Result<Map<String, Value>> {
    storage::edit_object(config, |m| {
        let still_pinned: Vec<_> = read(m)
            .into_iter()
            .map(|p| super::path_key(&p.session_file))
            .collect();
        let meta = m.entry("pinnedSessionMeta").or_insert_with(|| json!({}));
        if let Some(meta) = meta.as_object_mut() {
            for pin in updated {
                let key = super::path_key(&pin.session_file);
                if !still_pinned.contains(&key) {
                    continue;
                }
                let existing = meta
                    .keys()
                    .find(|k| super::path_key(Path::new(k)) == key)
                    .cloned()
                    .unwrap_or_else(|| pin.session_file.to_string_lossy().replace('\\', "/"));
                let val = meta.entry(existing).or_insert_with(|| json!(pin));
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("title".into(), json!(pin.title));
                    obj.insert("workspacePath".into(), json!(pin.workspace_path));
                    obj.insert("sessionId".into(), json!(pin.session_id));
                }
            }
        }
    })
}
