use super::{name_key, service};
use crate::{
    adapter_panels,
    storage::{self, Paths},
    wsl,
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Key {
    pub scope: PathBuf,
    pub source: Option<String>,
    pub group: PathBuf,
}

#[derive(Default)]
pub(super) struct Declarations {
    pub tools: BTreeSet<String>,
    pub commands: BTreeSet<String>,
    pub ui: bool,
}

#[derive(Clone)]
pub(super) struct Entry {
    pub path: PathBuf,
    pub pattern: String,
    pub canonical: Option<PathBuf>,
}

pub(super) struct Installed {
    pub key: Key,
    pub name: String,
    pub description: String,
    pub entries: Vec<Entry>,
    pub enabled: bool,
    pub configured: bool,
    pub declared: Declarations,
}

#[derive(Default)]
pub(super) struct Inventory {
    pub installed: Vec<Installed>,
    pub names: HashSet<String>,
    pub missing: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    scope: String,
    source: String,
    origin: String,
    package_root: Option<PathBuf>,
    base_dir: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Resource {
    path: PathBuf,
    enabled: bool,
    metadata: Metadata,
}

pub(super) fn package_source(entry: &Value) -> Option<&str> {
    entry.as_str().or_else(|| entry["source"].as_str())
}

fn relative(base: &Path, path: &Path) -> String {
    let base: Vec<_> = base.components().collect();
    let path_components: Vec<_> = path.components().collect();
    let shared = base
        .iter()
        .zip(&path_components)
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 {
        return path.to_string_lossy().replace('\\', "/");
    }
    let mut parts = vec!["..".to_owned(); base.len() - shared];
    parts.extend(
        path_components[shared..]
            .iter()
            .map(|p| p.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

fn top_group(scope: &Path, path: &Path) -> PathBuf {
    let extensions = scope.join("extensions");
    if let Some(Component::Normal(first)) = path
        .strip_prefix(&extensions)
        .ok()
        .and_then(|p| p.components().next())
    {
        extensions.join(first)
    } else {
        path.to_owned()
    }
}

impl Installed {
    fn new(key: Key, configured: bool) -> Self {
        let manifest = if key.group.is_dir() {
            storage::read_object(&key.group.join("package.json")).ok()
        } else {
            None
        };
        let field = |k: &str| {
            manifest
                .as_ref()
                .and_then(|m| m.get(k))
                .and_then(Value::as_str)
        };
        let fallback = if key.group.is_dir() {
            key.group.file_name()
        } else {
            key.group.file_stem()
        };
        let name = field("name")
            .or_else(|| fallback.and_then(|s| s.to_str()))
            .unwrap_or_default()
            .to_owned();
        Self {
            name,
            description: field("description").unwrap_or_default().into(),
            key,
            configured,
            entries: Vec::new(),
            enabled: false,
            declared: Declarations::default(),
        }
    }
}

impl Key {
    pub fn operation_id(&self) -> String {
        format!("toggle:{self:?}")
    }
}

static REGISTRATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?s)\b(registerTool|defineTool|registerCommand)\s*\??\.?\s*\(\s*(?:\{[^}]*?\bname\s*:\s*)?["']([^"'\s]+)["']"#,
).unwrap()
});

fn read_declarations(path: &Path, declared: &mut Declarations) {
    let Ok(file) = fs::File::open(path) else {
        return;
    };
    let mut bytes = Vec::new();
    if file.take(256 * 1024).read_to_end(&mut bytes).is_err() {
        return;
    }
    let source = String::from_utf8_lossy(&bytes);
    for cap in REGISTRATION.captures_iter(&source) {
        let names = if &cap[1] == "registerCommand" {
            &mut declared.commands
        } else {
            &mut declared.tools
        };
        names.insert(cap[2].into());
    }
    declared.ui |= [
        "ctx.ui",
        "pi.ui",
        "registerShortcut",
        "setWidget",
        "customComponent",
    ]
    .iter()
    .any(|name| source.contains(name));
}

const RECOMMENDED: [&str; 2] = ["pi-search", "pi-fast-context"];

fn git_source(name: &str) -> String {
    format!("git:github.com/justhil/{name}")
}

pub(super) fn missing_sources(
    paths: &Paths,
    packages: Option<&Value>,
    dirs: &[PathBuf],
) -> Vec<String> {
    if !paths.settings().is_file() {
        return Vec::new();
    }
    let configured: HashSet<_> = packages
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(package_source)
        .collect();
    RECOMMENDED
        .iter()
        .filter(|name| {
            dirs.iter()
                .any(|d| d.file_name().is_some_and(|n| n == **name))
        })
        .map(|name| git_source(name))
        .filter(|s| !configured.contains(s.as_str()))
        .collect()
}

fn resolved(
    paths: &Paths,
    project: Option<&Path>,
    runtime: Option<&wsl::Runtime>,
) -> Result<Vec<Resource>> {
    let cwd = project.unwrap_or(&paths.agent);
    let mut cmd = service::command(
        runtime,
        cwd,
        &paths.agent,
        &["--desktop-extension-inventory".into()],
    )?;
    let output = cmd
        .env("PI_OFFLINE", "1")
        .stdin(Stdio::null())
        .output()
        .context("Cannot read Pi extension inventory")?;
    ensure!(
        output.status.success(),
        "Pi extension inventory failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

pub(super) fn scan(paths: &Paths, project: Option<&Path>, details: bool) -> Result<Inventory> {
    let mut inventory = Inventory::default();
    let project_scope = project.map(|p| p.join(".pi"));
    let mut inspect = false;
    let mut clones = Vec::new();
    for scope in std::iter::once(&paths.agent).chain(&project_scope) {
        let settings = storage::read_object(&scope.join("settings.json"))?;
        inspect |= scope.join("extensions").is_dir()
            || ["extensions", "packages"].iter().any(|k| {
                settings
                    .get(*k)
                    .and_then(Value::as_array)
                    .is_some_and(|v| !v.is_empty())
            });
        let mut dirs = Vec::new();
        adapter_panels::git_packages(&scope.join("git"), 0, &mut dirs);
        if scope == &paths.agent {
            inventory.missing = missing_sources(paths, settings.get("packages"), &dirs);
        }
        clones.extend(dirs.into_iter().map(|dir| (scope.clone(), dir)));
    }
    let mut rows = BTreeMap::new();
    if inspect {
        let runtime = wsl::Runtime::current(paths)?;
        let host = |p: &Path| {
            runtime
                .as_ref()
                .map_or_else(|| p.to_owned(), |rt| rt.local_log(p))
        };
        for resource in resolved(paths, project, runtime.as_ref())? {
            let meta = resource.metadata;
            let scope = match meta.scope.as_str() {
                "user" => &paths.agent,
                "project" if project_scope.is_some() => project_scope.as_ref().unwrap(),
                _ => continue,
            };
            let path = host(&resource.path);
            if !path.is_file() {
                continue;
            }
            let package = meta.origin == "package";
            let base = if package {
                meta.package_root
                    .as_deref()
                    .or(meta.base_dir.as_deref())
                    .map(host)
                    .unwrap_or_else(|| scope.clone())
            } else {
                scope.clone()
            };
            let group = if !package {
                top_group(scope, &path)
            } else if meta.package_root.is_none() {
                path.clone()
            } else {
                base.clone()
            };
            let key = Key {
                scope: scope.clone(),
                source: package.then_some(meta.source),
                group,
            };
            let row = rows
                .entry(key.clone())
                .or_insert_with(|| Installed::new(key, true));
            let pattern = relative(&base, &path);
            row.entries.push(Entry {
                canonical: path.canonicalize().ok().filter(|p| p != &path),
                path,
                pattern,
            });
            row.enabled |= resource.enabled;
        }
    }
    // Quick Install also counts a physically installed package whose pinned version no longer resolves.
    if details && inspect {
        inventory.names.extend(
            adapter_panels::installed_extension_names(paths, project)
                .iter()
                .map(|s| name_key(s)),
        );
    }
    let claimed: HashSet<_> = rows
        .keys()
        .filter(|k| k.source.is_some())
        .map(|k| &k.group)
        .cloned()
        .collect();
    for (scope, dir) in clones {
        if claimed.contains(&dir) {
            continue;
        }
        let manifest = storage::read_object(&dir.join("package.json")).unwrap_or_default();
        let mut files: Vec<_> = manifest
            .get("pi")
            .and_then(|v| v["extensions"].as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|p| dir.join(p))
            .filter(|p| p.is_file())
            .collect();
        if files.is_empty() {
            files.extend(
                manifest
                    .get("main")
                    .and_then(Value::as_str)
                    .into_iter()
                    .chain(["index.ts", "index.js"])
                    .map(|p| dir.join(p))
                    .find(|p| p.is_file()),
            );
        }
        if files.is_empty() {
            continue;
        }
        let key = Key {
            scope,
            source: None,
            group: dir,
        };
        let mut row = Installed::new(key.clone(), false);
        row.entries = files
            .into_iter()
            .map(|path| Entry {
                pattern: relative(&key.group, &path),
                canonical: None,
                path,
            })
            .collect();
        rows.insert(key, row);
    }
    for mut row in rows.into_values() {
        inventory.names.insert(name_key(&row.name));
        if let Some(s) = &row.key.source {
            inventory.names.insert(name_key(s));
        }
        if let Some(s) = row.key.group.file_stem().and_then(|s| s.to_str()) {
            inventory.names.insert(name_key(s));
        }
        if details {
            for file in &row.entries {
                read_declarations(&file.path, &mut row.declared);
            }
        }
        inventory.installed.push(row);
    }
    inventory
        .installed
        .sort_by_cached_key(|r| r.name.to_lowercase());
    Ok(inventory)
}
