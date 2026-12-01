//! Ordered panel catalog, editor draft and collapsed rail preferences.
mod icons;
mod rail;
mod settings;
#[cfg(test)]
mod tests;

use crate::{
    adapter_panels::Panels,
    adapters::Catalog,
    app::{App, Dock},
    storage,
};
use anyhow::Result;
use eframe::egui;
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, path::Path, sync::mpsc};

const CORE: &[Dock] = &[
    Dock::Review,
    Dock::Run,
    Dock::Context,
    Dock::Tree,
    Dock::Files,
    Dock::Canvas,
    Dock::Browser,
    Dock::Worktrees,
    Dock::Github,
];

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Layout {
    pub(crate) order: Vec<Dock>,
    prefs: BTreeMap<String, bool>,
}

fn core_default(dock: &Dock) -> bool {
    matches!(dock, Dock::Run | Dock::Files | Dock::Canvas | Dock::Browser)
}
fn catalog(adapters: &Catalog, panels: &Panels) -> Vec<Dock> {
    let mut docks = CORE.to_vec();
    for adapter in &adapters.items {
        if adapter.data["sidePanel"].is_null() {
            continue;
        }
        let id = adapter.data["sidePanel"]["panelId"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("adapter:{}", adapter.id()));
        if panels.has(&id) {
            let dock = Dock::from_panel_id(&id);
            if !docks.contains(&dock) {
                docks.push(dock);
            }
        }
    }
    docks
}
impl Layout {
    fn read(catalog: &[Dock], prefs: Option<&Value>, order: Option<&Value>) -> Self {
        let mut next = Self::default();
        for id in order
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if let Some(dock) = catalog.iter().find(|d| d.id() == id)
                && !next.order.contains(dock)
            {
                next.order.push(dock.clone());
            }
        }
        for dock in catalog {
            if !next.order.contains(dock) {
                next.order.push(dock.clone());
            }
            // v1 of the Electron client used "trellis" for the built-in task panel.
            let enabled = prefs
                .and_then(|p| {
                    p[dock.id()].as_bool().or_else(|| {
                        (dock.id() == "adapter:trellis")
                            .then(|| p["trellis"].as_bool())
                            .flatten()
                    })
                })
                .unwrap_or_else(|| matches!(dock, Dock::Adapter(_)) || core_default(dock));
            next.prefs.insert(dock.id().into(), enabled);
        }
        if !next.prefs.values().any(|v| *v) {
            for id in ["files", "run"] {
                next.prefs.insert(id.into(), true);
            }
        }
        next
    }
    fn enabled(&self, dock: &Dock) -> bool {
        self.prefs.get(dock.id()).copied().unwrap_or(false)
    }
    fn reset(catalog: &[Dock]) -> Self {
        Self {
            order: catalog.to_vec(),
            // The reference settings draft resets to the core defaults. Saving normalizes
            // absent adapter choices against the installed catalog.
            prefs: CORE
                .iter()
                .map(|d| (d.id().into(), core_default(d)))
                .collect(),
        }
    }
    fn reorder(&mut self, from: &Dock, to: usize) {
        if let Some(i) = self.order.iter().position(|d| d == from) {
            let moving = self.order.remove(i);
            self.order.insert(to.min(self.order.len()), moving);
        }
    }
}
#[derive(Default)]
pub(crate) struct State {
    catalog: Vec<Dock>,
    atlas: Option<icons::Atlas>,
    pub(crate) saved: Layout,
    pub(crate) draft: Option<Layout>,
    migration_started: bool,
    migration: Option<mpsc::Receiver<bool>>,
}
impl State {
    pub(crate) fn navigation_icon(&mut self, ctx: &eframe::egui::Context, theme: Option<&str>, name: &str, size: f32) -> eframe::egui::Image<'static> {
        icons::Atlas::for_theme(&mut self.atlas, ctx, theme).image(name, size)
    }

    pub(crate) fn reload(
        &mut self,
        adapters: &Catalog,
        panels: &Panels,
        config: &Map<String, Value>,
    ) {
        self.catalog = catalog(adapters, panels);
        self.saved = Layout::read(
            &self.catalog,
            config.get("rightPanelPrefs"),
            config.get("rightPanelOrder"),
        );
        if let Some(draft) = self.draft.as_mut() {
            *draft = Layout::read(
                &self.catalog,
                Some(&json!(draft.prefs)),
                Some(&json!(draft.order)),
            );
        }
    }
}

const RAIL_KEY: &str = "rightPanelRailIcons";
const CHROMIUM_KEY: &[u8] = b"_file://\0\x01pi-desktop-ui";
fn import_rail(old: &Path, file: &Path) -> Result<bool> {
    let on = storage::chromium::read_item(old, CHROMIUM_KEY, |raw| {
        let value: Value = serde_json::from_str(&storage::chromium::text(raw)?)?;
        Ok(value["version"].as_u64().unwrap_or(0) >= 7
            && value["state"][RAIL_KEY].as_bool() == Some(true))
    })?
    .unwrap_or(false);
    // A local toggle in another window or during import takes precedence.
    let saved = storage::edit_object(file, |map| {
        map.entry(RAIL_KEY).or_insert(json!(on));
    })?;
    Ok(saved[RAIL_KEY].as_bool().unwrap_or(false))
}
impl App {
    pub(crate) fn poll_panel_rail(&mut self, ctx: &egui::Context) {
        let state = &mut self.preferences.panels;
        if !state.migration_started {
            state.migration_started = true;
            if !self.config.contains_key(RAIL_KEY) {
                let old = self.paths.desktop.join("Local Storage/leveldb");
                if old.join("CURRENT").is_file() {
                    let file = self.paths.config();
                    let (tx, rx) = mpsc::channel();
                    state.migration = Some(rx);
                    let ctx = ctx.clone();
                    let _ = std::thread::Builder::new()
                        .name("pi-panel-rail-import".into())
                        .spawn(move || {
                            if let Ok(saved) = import_rail(&old, &file) {
                                let _ = tx.send(saved);
                            }
                            drop(tx);
                            ctx.request_repaint();
                        });
                }
            }
        }
        if let Some(rx) = &state.migration {
            match rx.try_recv() {
                Ok(saved) => {
                    self.config.entry(RAIL_KEY).or_insert(json!(saved));
                    state.migration = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => state.migration = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
    fn save_panel_layout(&mut self) -> Result<()> {
        let state = &mut self.preferences.panels;
        let Some(draft) = &state.draft else {
            return Ok(());
        };
        let next = Layout::read(
            &state.catalog,
            Some(&json!(draft.prefs)),
            Some(&json!(draft.order)),
        );
        self.config = storage::edit_object(&self.paths.config(), |map| {
            map.insert("rightPanelPrefs".into(), json!(next.prefs));
            map.insert("rightPanelOrder".into(), json!(next.order));
        })?;
        state.saved = next;
        state.draft = None;
        Ok(())
    }
}
