mod actions;
mod installed_view;
mod inventory;
#[cfg(test)]
mod inventory_tests;
mod live;
mod service;
use actions::Operation;
use inventory::Inventory;
pub(crate) use live::Live;
mod view;

use crate::{
    adapters::{self, Adapter, Catalog},
    app::Lang,
    latest::Latest,
    storage::Paths,
};
use anyhow::Result;
use eframe::egui;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

fn label(lang: Lang, key: &str) -> &str {
    let language = lang.code();
    include!(concat!(env!("OUT_DIR"), "/extension-labels.rs"))
}

fn name_key(raw: &str) -> String {
    let name = adapters::identity(raw);
    name.strip_prefix('@')
        .and_then(|n| n.split_once('/'))
        .map(|(_, n)| n.to_owned())
        .unwrap_or(name)
}

fn configurable(adapter: &Adapter) -> bool {
    let c = &adapter.data["config"];
    c["sections"].as_array().is_some_and(|s| !s.is_empty())
        || ["customRenderer", "configFile", "piSettingsKey"]
            .iter()
            .any(|k| c[k].as_str().is_some_and(|s| !s.is_empty()))
}

struct Row {
    adapter: Adapter,
    capabilities: String,
    search: String,
    installed: bool,
    tier: usize,
}

impl Row {
    fn new(adapter: &Adapter, names: &HashSet<String>, lang: Lang) -> Option<Self> {
        let source = service::source(adapter)?;
        let data = &adapter.data;
        let aliases = data["match"]["names"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str());
        let installed = aliases
            .chain([adapter.id(), source])
            .any(|name| names.contains(&name_key(name)));
        let mut caps: Vec<_> = [
            ("interact", "capInteract"),
            ("statusBar", "capStatusBar"),
            ("widget", "capWidget"),
            ("sidePanel", "capSidePanel"),
            ("toolCard", "capToolCard"),
        ]
        .into_iter()
        .filter(|(field, _)| !data[field].is_null())
        .map(|(_, key)| label(lang, key))
        .collect();
        if configurable(adapter) {
            caps.push(label(lang, "capConfig"));
        }
        let capabilities = caps.join(" · ");
        let search = [
            adapter.label(lang, "displayName"),
            adapter.label(lang, "description"),
            adapter.id(),
            source,
            &capabilities,
        ]
        .into_iter()
        .chain(["tools", "commands"].into_iter().flat_map(|k| {
            data["match"][k]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
        }))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
        let tier = match data["tier"].as_str() {
            Some("native") => 0,
            Some("partial") => 1,
            _ => 2,
        };
        Some(Self {
            adapter: adapter.clone(),
            capabilities,
            search,
            installed,
            tier,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Destination {
    agent: PathBuf,
    project: Option<PathBuf>,
}

impl Destination {
    pub(crate) fn covers(&self, agent: &Path, project: Option<&Path>) -> bool {
        self.agent == agent && (self.project.is_none() || self.project.as_deref() == project)
    }
}

struct Pending {
    id: String,
    origin: Option<PathBuf>,
    destination: Destination,
    result: mpsc::Receiver<Result<()>>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Filter {
    #[default]
    All,
    Available,
    Installed,
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    local: bool,
    filter: Filter,
    query: String,
    workspace: Option<Destination>,
    probe: Option<Latest<(Paths, Option<PathBuf>), Inventory>>,
    stale: bool,
    loading: bool,
    inventory: Inventory,
    catalog: Option<(Arc<Catalog>, Lang)>,
    rows: Vec<Row>,
    pending: Option<Pending>,
    reloading: Option<(String, Vec<mpsc::Receiver<Result<(), String>>>)>,
    errors: HashMap<String, String>,
    copied: Option<(String, std::time::Instant)>,
    probe_error: Option<String>,
}

impl Panel {
    pub(super) fn refresh(&mut self) {
        self.stale = true;
    }

    fn prepare(
        &mut self,
        ctx: &egui::Context,
        paths: &Paths,
        project: Option<&Path>,
        catalog: &Arc<Catalog>,
        lang: Lang,
    ) {
        if !self
            .workspace
            .as_ref()
            .is_some_and(|w| w.agent == paths.agent && w.project.as_deref() == project)
        {
            self.workspace = Some(Destination {
                agent: paths.agent.clone(),
                project: project.map(Path::to_owned),
            });
            self.inventory = Inventory::default();
            self.errors.clear();
            self.copied = None;
            self.catalog = None;
            self.stale = true;
            if project.is_none() {
                self.local = false;
            }
        }
        if self.stale {
            let probe = self.probe.get_or_insert_with(|| {
                Latest::start(ctx, |(paths, root): (Paths, Option<PathBuf>), _| {
                    inventory::scan(&paths, root.as_deref(), true)
                })
            });
            self.probe_error = probe
                .submit((paths.clone(), project.map(Path::to_owned)))
                .err()
                .map(|e| e.to_string());
            self.loading = self.probe_error.is_none();
            self.stale = false;
        }
        if let Some(result) = self.probe.as_ref().and_then(Latest::take) {
            self.loading = false;
            match result {
                Ok(inventory) => {
                    if inventory.names != self.inventory.names {
                        self.catalog = None;
                    }
                    self.inventory = inventory;
                    self.probe_error = None;
                }
                Err(err) => self.probe_error = Some(err.to_string()),
            }
        }
        if !self
            .catalog
            .as_ref()
            .is_some_and(|(old, l)| Arc::ptr_eq(old, catalog) && *l == lang)
        {
            self.rows = catalog
                .items
                .iter()
                .filter_map(|a| Row::new(a, &self.inventory.names, lang))
                .collect();
            self.rows.sort_by_cached_key(|r| {
                (
                    r.installed,
                    r.tier,
                    r.adapter.label(lang, "displayName").to_lowercase(),
                )
            });
            self.catalog = Some((catalog.clone(), lang));
        }
    }

    fn start(
        &mut self,
        operation: Operation,
        paths: &Paths,
        project: Option<&Path>,
        ctx: &egui::Context,
    ) {
        if self.pending.is_some() || self.reloading.is_some() {
            return;
        }
        let (id, local) = match &operation {
            Operation::Install(id) => (id.clone(), self.local && project.is_some()),
            Operation::SetEnabled(key, _) => (key.operation_id(), key.scope != paths.agent),
            Operation::Sync => ("sync-git-packages".into(), false),
        };
        self.errors.remove(&id);
        let destination = Destination {
            agent: paths.agent.clone(),
            project: project.filter(|_| local).map(Path::to_owned),
        };
        let origin = project.map(Path::to_owned);
        let (tx, rx) = mpsc::channel();
        let (paths, project, wake) = (paths.clone(), project.map(Path::to_owned), ctx.clone());
        match std::thread::Builder::new()
            .name("pi-extension-settings".into())
            .spawn(move || {
                let result = actions::run(&paths, project.as_deref(), local, operation);
                let _ = tx.send(result);
                wake.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(Pending {
                    id,
                    origin,
                    destination,
                    result: rx,
                })
            }
            Err(err) => {
                self.errors.insert(id, err.to_string());
            }
        }
    }

    pub(super) fn wait_for_sessions(
        &mut self,
        id: String,
        sessions: Vec<mpsc::Receiver<Result<(), String>>>,
    ) {
        if !sessions.is_empty() {
            self.reloading = Some((id, sessions));
        }
    }

    pub(super) fn poll(&mut self) -> Option<(String, Destination)> {
        if let Some((id, sessions)) = &mut self.reloading {
            sessions.retain(|reply| match reply.try_recv() {
                Err(mpsc::TryRecvError::Empty) => true,
                Ok(Ok(())) => false,
                Ok(Err(detail)) => {
                    self.errors.insert(id.clone(), detail);
                    false
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.errors.insert(
                        id.clone(),
                        "Session closed before confirming the resource reload".into(),
                    );
                    false
                }
            });
            if sessions.is_empty() {
                self.reloading = None;
            }
        }
        let pending = self.pending.as_ref()?;
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Extension settings worker stopped"))
            }
        };
        let pending = self.pending.take().unwrap();
        match result {
            Ok(()) => {
                self.stale = true;
                Some((pending.id, pending.destination))
            }
            Err(err) => {
                if self.workspace.as_ref().is_some_and(|w| {
                    pending.destination.agent == w.agent && pending.origin == w.project
                }) {
                    self.errors.insert(pending.id, format!("{err:#}"));
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn disabled_packages_still_match_installer_aliases_and_localized_capabilities() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths {
            agent: home.path().join("agent"),
            desktop: home.path().join("desktop"),
        };
        let project = home.path().join("project");
        let manifest = project.join(".pi/desktop/adapters");
        let package = paths
            .agent
            .join("npm/node_modules/@fixture/renamed-package");
        fs::create_dir_all(&manifest).unwrap();
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("package.json"),
            json!({"name":"@fixture/renamed-package","pi":{"extensions":["./index.js"]}})
                .to_string(),
        )
        .unwrap();
        fs::write(package.join("index.js"), "export default function(pi) {}").unwrap();
        fs::write(paths.settings(),json!({"packages":[{"source":"npm:@fixture/renamed-package@1.0.0","extensions":["-./index.js"]}]}).to_string()).unwrap();
        fs::write(manifest.join("renamed.json"),json!({"id":"alternate-id","tier":"native","match":{"names":["renamed-package"],"tools":["fixture_search"]},"widget":{"key":"rows"},"install":{"source":"npm:@other/sample@1"}}).to_string()).unwrap();
        let names = crate::adapter_panels::installed_extension_names(&paths, Some(&project))
            .iter()
            .map(|n| name_key(n))
            .collect();
        let catalog = Catalog::load(&home.path().join("none"), Some(&project));
        let adapter = catalog
            .items
            .iter()
            .find(|a| a.id() == "alternate-id")
            .unwrap();
        let row = Row::new(adapter, &names, Lang::Zh).unwrap();
        assert!(
            row.installed
                && row.search.contains("fixture_search")
                && row.search.contains(label(Lang::Zh, "capWidget"))
        );
        for (kind, tier, source) in [
            ("desktop", "native", "npm:foo"),
            ("plugin", "none", "npm:foo"),
            ("plugin", "partial", " "),
        ] {
            let mut a = adapter.clone();
            let data = Arc::make_mut(&mut a.data);
            data["kind"] = json!(kind);
            data["tier"] = json!(tier);
            data["install"]["source"] = json!(source);
            assert!(Row::new(&a, &names, Lang::En).is_none());
        }
    }
}
