use super::{Dock, RightDock};
use crate::storage::chromium;
use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct Workspace {
    pub project: Option<PathBuf>,
    pub dock: RightDock,
    pub home: crate::home_state::HomeState,
    pub terminal_height: Option<f64>,
    pub sidebar_width: Option<f64>,
    pub sidebar_collapsed: Option<bool>,
}

/// Read the renderer's workspace preferences from one read-only profile snapshot.
pub(crate) fn import(profile: &Path) -> Result<Option<Workspace>> {
    let db = profile.join("Local Storage/leveldb");
    if !db.join("CURRENT").is_file() {
        return Ok(None);
    }
    let [shell, tabs, temp_open, terminal_height] = chromium::read_items(
        &db,
        [
            b"_file://\0\x01pi-desktop-ui",
            b"_file://\0\x01pi-right-dock-v2",
            b"_file://\0\x01pi-desktop:sidebar-temp-chats-open",
            b"_file://\0\x01pi-desktop:terminal-height:v1",
        ],
    )?;
    let decode = |raw: Option<Vec<u8>>| -> Result<Value> {
        match raw {
            Some(bytes) => Ok(serde_json::from_str(&chromium::text(&bytes)?)?),
            None => Ok(Value::Null),
        }
    };
    let shell = decode(shell)?;
    let (project, dock) = from_values(&shell, &decode(tabs)?);
    let open = temp_open.as_deref().and_then(|raw| chromium::text(raw).ok()).as_deref() == Some("1");
    let terminal_height = terminal_height.as_deref()
        .and_then(|raw| chromium::text(raw).ok())
        .and_then(|s| s.trim().parse().ok());
    Ok(Some(Workspace {
        project, dock, terminal_height,
        sidebar_width: shell["state"]["sidebarWidth"].as_f64(),
        sidebar_collapsed: shell["state"]["sidebarCollapsed"].as_bool(),
        home: crate::home_state::HomeState::imported(&shell, open),
    }))
}

fn from_values(shell: &Value, tabs: &Value) -> (Option<PathBuf>, RightDock) {
    let mut dock = RightDock::default();
    let version = shell["version"].as_u64().unwrap_or(0);
    let ui = &shell["state"];
    let project = (version >= 3)
        .then(|| ui["currentWorkspace"].as_str())
        .flatten()
        .map(PathBuf::from);
    if version >= 3 {
        dock.imported_width = ui["rightPanelWidth"].as_f64().map(|n| {
            if version < 7 {
                n.max(460.) as f32
            } else {
                n as f32
            }
        });
        dock.imported_browser_width = ui["rightPanelBrowserWidth"].as_f64().map(|n| n as f32);
        dock.expanded_on_narrow = ui["rightPanelExpandedOnNarrow"].as_bool().unwrap_or(false);
    }
    if version >= 7 {
        dock.visible = !ui["rightPanelCollapsed"].as_bool().unwrap_or(false);
    }
    let state = &tabs["state"];
    let lower = state["bottomTabIds"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for id in state["openTabIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let bottom = lower.iter().any(|v| v.as_str() == Some(id));
        dock.slots[usize::from(bottom)]
            .tabs
            .push(Dock::from_panel_id(id));
    }
    for (slot, key) in dock.slots.iter_mut().zip(["topActive", "bottomActive"]) {
        slot.active = state[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Dock::from_panel_id);
    }
    if let Some(ratio) = state["splitRatio"].as_f64() {
        dock.ratio = ratio as f32;
    }
    for (path, v) in state["workspaceMemory"].as_object().into_iter().flatten() {
        let active = ["topActive", "bottomActive"].map(|key| {
            v[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(Dock::from_panel_id)
        });
        dock.workspace.insert(PathBuf::from(path), active);
    }
    dock.normalize();
    (project, dock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_renderer_layout_import_preserves_valid_tabs_and_shell_version_rules() {
        let shell = json!({"version":7,"state":{"currentWorkspace":"/project",
            "rightPanelCollapsed":true,"rightPanelWidth":395,"rightPanelBrowserWidth":711,
            "rightPanelExpandedOnNarrow":true}});
        let tabs = json!({"state":{"openTabIds":["files","review","files"],"bottomTabIds":["review"],
            "topActive":"files","bottomActive":"review","splitRatio":0.62,
            "workspaceMemory":{"/project":{"topActive":"files","bottomActive":"review"}}}});
        let (root, mut dock) = from_values(&shell, &tabs);
        assert_eq!(root.as_deref(), Some(Path::new("/project")));
        assert_eq!(dock.imported_width, Some(395.));
        assert_eq!(dock.imported_browser_width, Some(711.));
        assert!(!dock.shown());
        dock.narrow = true;
        assert!(dock.reopen());
        assert_eq!(
            dock.visible_panels(),
            [Some(Dock::Files), Some(Dock::Review)]
        );
        assert_eq!(dock.slots[0].tabs, [Dock::Files]);
        let mut v6 = shell.clone();
        v6["version"] = json!(6);
        let (_, dock) = from_values(&v6, &json!(null));
        assert!(dock.shown() && dock.launcher);
        assert_eq!(dock.imported_width, Some(460.));
    }
    #[test]
    fn narrow_default_auto_hides_until_user_expands_and_persists_that_choice() {
        let mut dock = RightDock::default();
        assert!(dock.shown() && dock.launcher);
        dock.narrow = true;
        assert!(!dock.shown());
        dock.launch();
        assert!(dock.shown());
        let mut restored: RightDock =
            serde_json::from_value(serde_json::to_value(&dock).unwrap()).unwrap();
        restored.narrow = true;
        restored.normalize();
        assert!(restored.shown() && restored.launcher);
        restored.collapse();
        restored.narrow = false;
        assert!(!restored.shown());
    }
}
