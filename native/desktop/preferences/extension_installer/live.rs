use super::inventory::Installed;
use serde::Deserialize;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
pub(crate) struct Capabilities {
    #[serde(default)]
    pub tools: BTreeSet<String>,
    #[serde(default)]
    pub commands: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Loaded {
    path: PathBuf,
    resolved_path: PathBuf,
    #[serde(flatten)]
    capabilities: Capabilities,
}

#[derive(Deserialize)]
struct LoadError {
    path: PathBuf,
    error: String,
}

#[derive(Deserialize)]
struct Snapshot {
    tools: HashSet<String>,
    extensions: Vec<Loaded>,
    errors: Vec<LoadError>,
}

pub(crate) struct Live {
    pub tools: HashSet<String>,
    paths: HashMap<PathBuf, usize>,
    capabilities: Vec<Capabilities>,
    errors: HashMap<PathBuf, String>,
}

impl Live {
    pub(crate) fn parse(data: &serde_json::Value) -> serde_json::Result<Self> {
        let wire: Snapshot = serde_json::from_value(data.clone())?;
        let mut snapshot = Self {
            tools: wire.tools,
            paths: HashMap::new(),
            capabilities: Vec::new(),
            errors: HashMap::new(),
        };
        for extension in wire.extensions {
            let index = snapshot.capabilities.len();
            for path in [extension.path, extension.resolved_path] {
                if path.is_absolute() {
                    snapshot.paths.insert(path, index);
                }
            }
            snapshot.capabilities.push(extension.capabilities);
        }
        for e in wire.errors {
            snapshot.errors.insert(e.path, e.error);
        }
        Ok(snapshot)
    }

    pub(super) fn capabilities(&self, row: &Installed) -> (bool, Capabilities, BTreeSet<&str>) {
        let mut capabilities = Capabilities::default();
        let mut errors = BTreeSet::new();
        let mut loaded = false;
        let paths = row
            .entries
            .iter()
            .flat_map(|e| std::iter::once(e.path.as_path()).chain(e.canonical.as_deref()))
            .chain(std::iter::once(row.key.group.as_path()));
        for path in paths {
            if let Some(index) = self.paths.get::<Path>(path) {
                loaded = true;
                capabilities
                    .tools
                    .extend(self.capabilities[*index].tools.iter().cloned());
                capabilities
                    .commands
                    .extend(self.capabilities[*index].commands.iter().cloned());
            }
            if let Some(error) = self.errors.get::<Path>(path) {
                errors.insert(error.as_str());
            }
        }
        (loaded, capabilities, errors)
    }
}
