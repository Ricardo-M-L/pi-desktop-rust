pub(crate) mod config;
pub(crate) mod panel;
mod network;
mod operations;
mod slash;
pub(crate) mod status;
pub(crate) mod widgets;

use crate::app::Lang;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};
pub const BUILTIN: &str = include_str!(concat!(env!("OUT_DIR"), "/pi-desktop-adapters.json"));
#[derive(Clone)]
pub struct Adapter {
    pub data: Arc<Value>,
    pub source: Option<PathBuf>,
    keys: HashSet<String>,
}
impl Adapter {
    pub fn id(&self) -> &str {
        self.data["id"].as_str().unwrap_or("")
    }
    pub fn label(&self, lang: Lang, key: &str) -> &str {
        self.data["i18n"][lang.code()][key]
            .as_str()
            .or_else(|| self.data[key].as_str())
            .unwrap_or_else(|| if key == "displayName" { self.id() } else { "" })
    }
}
#[derive(Default, Clone)]
pub struct Catalog {
    pub items: Vec<Adapter>,
    pub errors: Vec<String>,
    pub(crate) background_jobs: Arc<[crate::background_jobs::Spec]>,
    pub(crate) composer_widgets: Arc<widgets::Catalog>,
    pub(crate) worker_bindings: Arc<Value>,
    tools: HashMap<String, usize>,
    widgets: HashMap<String, usize>,
    status_keys: HashMap<String, usize>,
}
fn strings(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
}
pub fn identity(input: &str) -> String {
    let s = input.trim().replace('\\', "/");
    let s = s.strip_prefix("package:").unwrap_or(&s);
    let mut s = s.strip_prefix("npm:").unwrap_or(s).to_owned();
    if let Some(path) = s
        .rsplit_once("/node_modules/")
        .map(|p| p.1)
        .or_else(|| s.rsplit_once("/local-packages/").map(|p| p.1))
        .or_else(|| s.trim_start_matches("./").strip_prefix("local-packages/"))
    {
        let mut components = path.split('/').filter(|s| !s.is_empty());
        let first = components.next().unwrap_or("");
        s = if first.starts_with('@') {
            components
                .next()
                .map_or_else(|| first.into(), |n| format!("{first}/{n}"))
        } else {
            first.into()
        };
    } else if s.starts_with("git:")
        || s.starts_with("http:")
        || s.starts_with("https:")
        || s.contains("github.com/")
    {
        s = s
            .rsplit('/')
            .next()
            .unwrap_or(&s)
            .split(['#', '@'])
            .next()
            .unwrap_or("")
            .trim_end_matches(".git")
            .into();
    }
    if let Some((name, version)) = s.rsplit_once('@')
        && !name.is_empty()
        && !version.contains('/')
    {
        s = name.into();
    }
    s.to_lowercase()
}
fn declaration(data: Arc<Value>, source: Option<PathBuf>) -> Result<Adapter> {
    let id = data["id"].as_str().unwrap_or("").trim();
    ensure!(!id.is_empty(), "Adapter ID is required");
    ensure!(
        matches!(
            data["tier"].as_str(),
            Some("native" | "partial" | "headless" | "none")
        ),
        "Unsupported adapter tier for {id}"
    );
    ensure!(
        data.get("schemaVersion").is_none_or(|v| v == 1),
        "Unsupported schema version for {id}"
    );
    ensure!(
        data["match"].is_null() || data["match"].is_object(),
        "Invalid match declaration for {id}"
    );
    for key in ["names", "commands", "tools"] {
        if let Some(v) = data["match"].get(key) {
            ensure!(
                v.as_array()
                    .is_some_and(|a| a.iter().all(|s| s.as_str().is_some_and(|s| !s.is_empty()))),
                "Invalid match.{key} for {id}"
            );
        }
    }
    let keys = strings(&data["match"]["names"])
        .chain(std::iter::once(id))
        .map(identity)
        .collect();
    Ok(Adapter { data, source, keys })
}
impl Catalog {
    pub(crate) fn layer(&mut self, entries: impl IntoIterator<Item = (Arc<Value>, Option<PathBuf>)>) {
        let mut layer = Vec::<Adapter>::new();
        let mut keys = HashSet::new();
        for (v, file) in entries {
            match declaration(v, file) {
                Ok(a) => {
                    if a.keys.iter().any(|k| keys.contains(k)) {
                        self.errors.push(format!(
                            "{}: duplicate package identity in one adapter directory",
                            a.id()
                        ));
                        continue;
                    }
                    keys.extend(a.keys.iter().cloned());
                    layer.push(a);
                }
                Err(e) => self.errors.push(e.to_string()),
            }
        }
        self.items.retain(|a| a.keys.is_disjoint(&keys));
        self.items.extend(layer);
    }
    pub fn load(user: &Path, project: Option<&Path>) -> Self {
        Self::read(user, project).finish()
    }

    pub(crate) fn refresh(previous: &Arc<Self>, user: &Path, project: Option<&Path>) -> Arc<Self> {
        let next = Self::read(user, project);
        if previous.errors == next.errors && previous.items.len() == next.items.len()
            && previous.items.iter().zip(&next.items).all(|(a,b)| {
                a.source == b.source && (Arc::ptr_eq(&a.data, &b.data) || a.data == b.data)
            }) {
            previous.clone()
        } else {
            Arc::new(next.finish())
        }
    }

    fn read(user: &Path, project: Option<&Path>) -> Self {
        static SHIPPED: OnceLock<Vec<Arc<Value>>> = OnceLock::new();
        let builtin = SHIPPED.get_or_init(|| {
            serde_json::from_str::<Vec<Value>>(BUILTIN)
                .expect("shipped adapter JSON")
                .into_iter()
                .map(Arc::new)
                .collect()
        });
        let mut catalog = Self::default();
        catalog.layer(builtin.iter().cloned().map(|v| (v, None)));
        let dirs =
            std::iter::once(user.to_owned()).chain(project.map(|p| p.join(".pi/desktop/adapters")));
        for dir in dirs {
            let entries = match fs::read_dir(&dir) {
                Ok(r) => r,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    catalog.errors.push(format!("{}: {e}", dir.display()));
                    continue;
                }
            };
            let mut paths = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .collect::<Vec<_>>();
            paths.sort();
            let mut layer = vec![];
            for path in paths {
                match fs::File::open(&path)
                    .map_err(anyhow::Error::from)
                    .and_then(|f| Ok(serde_json::from_reader(f)?))
                {
                    Ok(v) => layer.push((Arc::new(v), Some(path))),
                    Err(e) => catalog.errors.push(format!("{}: {e}", path.display())),
                }
            }
            catalog.layer(layer);
        }
        for (i, a) in catalog.items.iter().enumerate() {
            for tool in strings(&a.data["match"]["tools"]) {
                if let Some(owner) = catalog.tools.get(tool) {
                    catalog.errors.push(format!(
                        "{tool} claimed by {} and {}",
                        catalog.items[*owner].id(),
                        a.id()
                    ));
                } else {
                    catalog.tools.insert(tool.into(), i);
                }
            }
            for key in strings(&a.data["widget"]["keys"]) {
                catalog.widgets.entry(key.into()).or_insert(i);
            }
            if a.data["statusBar"]["protocol"] == "status-pill-v1" {
                for key in strings(&a.data["statusBar"]["statusKeys"]) {
                    catalog.status_keys.entry(key.into()).or_insert(i);
                }
            }
        }
        catalog
    }

    fn finish(mut self) -> Self {
        self.background_jobs = self.items.iter().filter_map(crate::background_jobs::Spec::from_adapter).collect();
        self.composer_widgets = Arc::new(widgets::Catalog::load(&self.items));
        let mut questions = self.questionnaire_tools();
        for names in questions.values_mut() {
            names.sort_unstable();
            names.dedup();
        }
        let mut keys: Vec<_> = self.composer_widgets.keys().collect();
        keys.sort_unstable();
        self.worker_bindings = Arc::new(serde_json::json!({
            "widgetKeys":keys, "questionnaireTools":questions, "reviewTools":self.review_tools()
        }));
        self
    }
    pub fn review_tools(&self) -> HashMap<&str, &Value> {
        let mut tools = HashMap::new();
        for adapter in &self.items {
            let interaction = &adapter.data["interact"];
            if let Some(tool) = interaction["trigger"]["tool"].as_str() {
                tools.entry(tool).or_insert(interaction);
            }
        }
        tools.retain(|_, interaction| interaction["schema"] == "review");
        tools
    }
    pub fn questionnaire_tools(&self) -> HashMap<&str, Vec<&str>> {
        let mut tools = HashMap::<&str, Vec<&str>>::new();
        for adapter in &self.items {
            let interaction = &adapter.data["interact"];
            if interaction["schema"] == "questions" && let Some(tool) = interaction["trigger"]["tool"].as_str() {
                tools.entry(tool).or_default().extend(adapter.keys.iter().map(String::as_str));
            }
        }
        tools
    }
    pub(crate) fn for_extension(&self, name: &str, source: Option<&str>) -> Option<&Adapter> {
        let own = identity(name);
        let package = source.map(identity);
        [Some(own.as_str()), package.as_deref()].into_iter().flatten().find_map(|key| {
            let unscoped = key.strip_prefix('@').and_then(|name| name.split_once('/')).map(|(_, n)| n);
            self.items.iter().find(|a| a.keys.contains(key) || unscoped.is_some_and(|name| a.keys.contains(name)))
        })
    }

    pub fn tool(&self, name: &str) -> Option<&Adapter> {
        self.tools.get(name).map(|i| &self.items[*i])
    }
    pub fn widget(&self, key: &str) -> Option<&Adapter> {
        self.widgets.get(key).map(|i| &self.items[*i])
    }
}
pub fn json_path<'a>(path: &str, mut v: &'a Value) -> Option<&'a Value> {
    for key in path
        .trim_start_matches('$')
        .split('.')
        .filter(|p| !p.is_empty())
    {
        v = if v.is_array() {
            v.get(key.parse::<usize>().ok()?)?
        } else {
            v.get(key)?
        };
    }
    Some(v)
}
pub fn card_field<'a>(
    path: &str,
    args: &'a Value,
    details: &'a Value,
    output: &'a Value,
) -> Option<&'a Value> {
    for (key, v) in [
        ("$.args.", args),
        ("$.details.", details),
        ("$.output.", output),
    ] {
        if let Some(rest) = path.strip_prefix(key) {
            return json_path(rest, v);
        }
    }
    [args, details, output]
        .into_iter()
        .find_map(|v| json_path(path, v).filter(|v| !v.is_null()))
}

pub fn tool_card(
    ui: &mut eframe::egui::Ui,
    catalog: &Catalog,
    lang: Lang,
    name: &str,
    args: &Value,
    result: Option<&crate::sessions::Row>,
) {
    let adapter = catalog.tool(name);
    let brief = ["path", "command", "query"]
        .into_iter()
        .find_map(|k| args[k].as_str())
        .unwrap_or("");
    let mark = if result.is_some_and(|r| r.failed) {
        "× "
    } else {
        ""
    };
    let heading = format!(
        "{mark}{name}  {}",
        brief.chars().take(75).collect::<String>()
    );
    ui.collapsing(heading, |ui| {
        let details = result.map_or(&Value::Null, |r| &r.details);
        if let Some(adapter) = adapter {
            let card = &adapter.data["toolCard"];
            let parsed = result
                .and_then(|r| serde_json::from_str::<Value>(&r.text).ok())
                .unwrap_or(Value::Null);
            if let Some(fields) = card["fields"].as_object() {
                for (label, path) in fields {
                    if let Some(v) = path
                        .as_str()
                        .and_then(|p| card_field(p, args, details, &parsed))
                    {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(label);
                            ui.label(
                                v.as_str()
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| v.to_string()),
                            );
                        });
                    }
                }
            }
            if let Some(s) = card["statusField"]
                .as_str()
                .and_then(|p| card_field(p, args, details, &parsed))
                .and_then(Value::as_str)
            {
                ui.small(s);
            }
            // Built-in tool names can be supplied by several extensions. Only display
            // specialized content when the result actually carries that representation.
            if let Some(diff) = details["diff"].as_str() {
                ui.monospace(diff);
            } else if card["template"] == "list" {
                if let Some(list) = parsed.as_array().or_else(|| details["items"].as_array()) {
                    for item in list {
                        ui.label(
                            item.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| item.to_string()),
                        );
                    }
                }
            } else if card["template"] == "tree" {
                if let Some(children) = details["results"].as_array() {
                    for child in children {
                        let title = child["agent"]
                            .as_str()
                            .or_else(|| child["name"].as_str())
                            .unwrap_or(name);
                        ui.collapsing(title, |ui| {
                            ui.monospace(serde_json::to_string_pretty(child).unwrap_or_default())
                        });
                    }
                }
            }
            ui.weak(adapter.label(lang, "displayName"));
        }
        if !args.is_null() {
            ui.monospace(serde_json::to_string_pretty(args).unwrap_or_default());
        }
    });
}
