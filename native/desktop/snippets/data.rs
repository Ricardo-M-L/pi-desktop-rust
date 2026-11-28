use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::Path,
    sync::LazyLock,
};
use tempfile::NamedTempFile;

#[derive(Debug)]
pub struct Control {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    pub default: Value,
}
#[derive(Debug)]
pub enum Kind {
    Color,
    Number {
        min: f64,
        max: f64,
        step: f64,
        unit: String,
    },
    Toggle,
}
#[derive(Debug)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub css: String,
    pub enabled: bool,
    pub controls: Vec<Control>,
    pub values: Map<String, Value>,
}
#[derive(Default, PartialEq)]
pub struct Active {
    pub css: String,
    pub classes: BTreeSet<String>,
}

pub(super) fn bounded(text: &str, limit: usize) -> &str {
    let mut count = 0;
    for (i, c) in text.char_indices() {
        count += c.len_utf16();
        if count > limit {
            return &text[..i];
        }
    }
    text
}
pub fn color(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|n| (3..=8).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_hexdigit()))
}
static HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)/\*\s*@settings\b(.*?)\*/").unwrap());
fn controls(css: &str) -> Vec<Control> {
    let Some(settings) = HEADER.captures(css) else {
        return vec![];
    };
    let mut blocks: Vec<Map<String, Value>> = Vec::new();
    for line in settings[1].lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields = if let Some(rest) = line.strip_prefix('-') {
            blocks.push(Map::new());
            rest.trim()
        } else {
            line
        };
        if let Some((k, v)) = fields.split_once(':')
            && let Some(block) = blocks.last_mut()
        {
            let v = v.trim().trim_matches(['\'', '"']);
            if !v.is_empty() {
                block.insert(k.trim().into(), v.into());
            }
        }
    }
    blocks
        .into_iter()
        .filter_map(|m| {
            let get = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or_default();
            let number = |k: &str| get(k).parse::<f64>().ok().filter(|n| n.is_finite());
            let id = get("id");
            if id.is_empty() {
                return None;
            }
            let (kind, default) = match get("type").to_ascii_lowercase().as_str() {
                "color" | "variable-color" if id.starts_with("--") => (
                    Kind::Color,
                    json!(if color(get("default")) {
                        get("default")
                    } else {
                        "#888888"
                    }),
                ),
                "number" | "slider" | "variable-number" | "variable-number-slider"
                    if id.starts_with("--") =>
                {
                    let min = number("min").unwrap_or(0.);
                    let unit = get("unit");
                    (
                        Kind::Number {
                            min,
                            max: number("max").unwrap_or(100.),
                            step: number("step").filter(|n| *n > 0.).unwrap_or(1.),
                            unit: if unit.is_empty() { get("format") } else { unit }.into(),
                        },
                        json!(number("default").unwrap_or(min)),
                    )
                }
                "toggle" | "class-toggle"
                    if id.as_bytes()[0].is_ascii_alphabetic()
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) =>
                {
                    (Kind::Toggle, json!(get("default") == "true"))
                }
                _ => return None,
            };
            let title = get("title");
            Some(Control {
                id: id.into(),
                title: if title.is_empty() { id } else { title }.into(),
                kind,
                default,
            })
        })
        .collect()
}

impl Active {
    pub fn new(items: &[Item]) -> Self {
        let mut out = Self::default();
        let mut vars = String::new();
        for item in items.iter().filter(|i| i.enabled) {
            out.css.push_str(&item.css);
            out.css.push('\n');
            for c in &item.controls {
                let v = item.values.get(&c.id).unwrap_or(&c.default);
                match &c.kind {
                    Kind::Toggle if v == true => {
                        out.classes.insert(c.id.clone());
                    }
                    Kind::Color if v.as_str().is_some_and(color) => {
                        vars.push_str(&format!("{}:{};", c.id, v.as_str().unwrap()));
                    }
                    Kind::Number { unit, .. } if v.is_number() => {
                        vars.push_str(&format!("{}:{}{};", c.id, v, unit));
                    }
                    _ => {}
                }
            }
        }
        if !vars.is_empty() {
            out.css.push_str(":root{");
            out.css.push_str(&vars);
            out.css.push('}');
        }
        out
    }
}

pub enum Action {
    Read,
    Create {
        name: String,
        css: String,
    },
    Enable(String, bool),
    Set(String, String, Value),
    Edit {
        id: String,
        before: String,
        css: String,
    },
    Remove(String),
}
pub enum Update {
    Listed(Vec<Item>),
    Changed(Item),
    Removed(String),
}

fn read_css(path: &Path) -> Result<String> {
    ensure!(
        fs::symlink_metadata(path)?.file_type().is_file(),
        "Expected a regular snippet file"
    );
    // Read just enough UTF-8 to cover the upstream limit in UTF-16 code units.
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(200_004)
        .read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(bounded(&text, 50_000).to_owned())
}
fn item(id: &str, css: String, meta: &Map<String, Value>) -> Item {
    let m = meta.get(id).unwrap_or(&Value::Null);
    Item {
        id: id.into(),
        name: m["name"]
            .as_str()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(id)
            .into(),
        enabled: m["enabled"] == true,
        controls: controls(&css),
        css,
        values: m["values"].as_object().cloned().unwrap_or_default(),
    }
}
fn list(dir: &Path) -> Result<Vec<Item>> {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let meta = crate::storage::read_object(&dir.join("_state.json")).unwrap_or_default();
    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|s| s == "css")
            && let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| crate::theme::valid_id(s))
            && let Ok(css) = read_css(&path)
        {
            rows.push(item(id, css, &meta));
        }
    }
    sort(&mut rows);
    Ok(rows)
}
pub fn sort(rows: &mut [Item]) {
    rows.sort_by_cached_key(|i| (i.name.to_lowercase(), i.id.clone()));
}
fn temp_css(dir: &Path, css: &str) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(css.as_bytes())?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub fn run(dir: &Path, op: Action) -> Result<Update> {
    if matches!(op, Action::Read) {
        return Ok(Update::Listed(list(dir)?));
    }
    fs::create_dir_all(dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(".native-snippets.lock"))?;
    lock.lock()?;
    let state = dir.join("_state.json");
    if let Action::Create { name, css } = op {
        let name = bounded(name.trim(), 60);
        let name = if name.is_empty() { "Snippet" } else { name };
        let css = bounded(&css, 50_000);
        let slug = name
            .to_ascii_lowercase()
            .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let slug = bounded(slug.trim_matches('-'), 48);
        let slug = if crate::theme::valid_id(slug) {
            slug
        } else {
            "snip"
        };
        let id = format!(
            "{slug}-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..10]
        );
        let path = dir.join(format!("{id}.css"));
        temp_css(dir, css)?.persist_noclobber(&path)?;
        let meta = crate::storage::edit_object(&state, |m| {
            m.insert(id.clone(), json!({"name":name,"enabled":true,"values":{}}));
        });
        if meta.is_err() {
            fs::remove_file(&path)?;
        }
        return Ok(Update::Changed(item(&id, css.into(), &meta?)));
    }
    let id = match &op {
        Action::Enable(id, _)
        | Action::Set(id, ..)
        | Action::Edit { id, .. }
        | Action::Remove(id) => id.clone(),
        _ => unreachable!(),
    };
    ensure!(crate::theme::valid_id(&id), "Invalid snippet ID");
    let path = dir.join(format!("{id}.css"));
    let css = read_css(&path)?;
    if let Action::Edit {
        before, css: next, ..
    } = op
    {
        ensure!(
            css == before,
            "This snippet changed on disk. Reload it before editing."
        );
        let meta = crate::storage::read_object(&state)?;
        let next = bounded(&next, 50_000);
        temp_css(dir, next)?.persist(&path)?;
        return Ok(Update::Changed(item(&id, next.into(), &meta)));
    }
    if matches!(op, Action::Remove(_)) {
        let temp = tempfile::tempdir_in(dir)?;
        let moved = temp.path().join("content.css");
        fs::rename(&path, &moved)?;
        if let Err(e) = crate::storage::edit_object(&state, |m| {
            m.remove(&id);
        }) {
            fs::rename(&moved, &path)?;
            return Err(e);
        }
        return Ok(Update::Removed(id));
    }
    let meta = crate::storage::try_edit_object(&state, |m| {
        let entry = m
            .entry(&id)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("Invalid snippet metadata")?;
        match op {
            Action::Enable(_, enabled) => {
                entry.insert("enabled".into(), enabled.into());
            }
            Action::Set(_, key, val) => {
                entry
                    .entry("values")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .context("Invalid snippet control values")?
                    .insert(key, val);
            }
            _ => unreachable!(),
        }
        Ok(())
    })?;
    Ok(Update::Changed(item(&id, css, &meta)))
}
