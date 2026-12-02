use super::{Catalog, Commands, Source};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
};

static REGISTRATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)\bregisterCommand\??\s*\(\s*(?:\{[^}]*?\bname\s*:\s*)?['"]([^'"]+)['"]"#)
        .unwrap()
});

fn javascript(path: &Path) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|n| {
        !n.ends_with(".d.ts") && [".js", ".mjs", ".ts"].iter().any(|e| n.ends_with(e))
    })
}
fn probe(commands: &mut Commands, source: &Source, file: &Path, desc: &str) {
    let Some(mut stream) = source.file(file) else {
        return;
    };
    let mut text = String::new();
    if stream.read_to_string(&mut text).is_err() {
        return;
    }
    for entry in REGISTRATION.captures_iter(&text) {
        let name = entry[1].trim();
        if !name.contains(' ') {
            commands.add(name, desc, "extension");
        }
    }
}
fn declarations(commands: &mut Commands, adapter: &Value, desc: &str) {
    for key in adapter["slash"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys().map(String::as_str))
        .chain(
            adapter["match"]["commands"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
    {
        commands.add(key, desc, "extension");
    }
}
fn info<'a>(manifest: &'a Value, default: &'a str) -> (&'a str, &'a str) {
    let name = manifest["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(default);
    (
        name,
        manifest["description"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(name),
    )
}
fn matched(commands: &mut Commands, catalog: &Catalog, name: &str, desc: &str) {
    let key = crate::adapters::identity(name);
    if let Some(adapter) = catalog.items.iter().find(|a| {
        crate::adapters::identity(a.id()) == key
            || a.data["match"]["names"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(|n| crate::adapters::identity(n) == key)
    }) {
        declarations(commands, &adapter.data, desc);
    }
}
fn directory(
    commands: &mut Commands,
    source: &Source,
    folder: &Path,
    catalog: &Catalog,
    cancelled: &dyn Fn() -> bool,
) {
    for path in source.entries(folder) {
        if cancelled() {
            return;
        }
        let Ok(meta) = source.metadata(&path) else {
            continue;
        };
        if !meta.is_dir() && !javascript(&path) {
            continue;
        }
        let fallback = if meta.is_dir() {
            path.file_name()
        } else {
            path.file_stem()
        }
        .and_then(|s| s.to_str())
        .unwrap_or("");
        let manifest = if meta.is_dir() {
            source.json(&path.join("package.json")).unwrap_or_default()
        } else {
            Value::Null
        };
        let (name, desc) = info(&manifest, fallback);
        if meta.is_dir() {
            if let Some(file) = ["index.ts", "src/index.ts", "index.js"]
                .iter()
                .map(|f| path.join(f))
                .find(|p| source.metadata(p).is_ok_and(|m| m.is_file()))
            {
                probe(commands, source, &file, desc);
            }
        } else {
            probe(commands, source, &path, desc);
        }
        matched(commands, catalog, name, desc);
    }
}
fn git_dirs(
    source: &Source,
    folder: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
    cancelled: &dyn Fn() -> bool,
) {
    if depth > 4 || cancelled() {
        return;
    }
    for path in source.entries(folder) {
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_none_or(|n| n.starts_with('.') || n == "node_modules")
            || !source.metadata(&path).is_ok_and(|m| m.is_dir())
        {
            continue;
        }
        if source
            .metadata(path.join("package.json"))
            .is_ok_and(|m| m.is_file())
        {
            out.push(path)
        } else {
            git_dirs(source, &path, depth + 1, out, cancelled)
        }
    }
}
fn package(
    commands: &mut Commands,
    source: &Source,
    dir: &Path,
    overrides: Option<&Vec<Value>>,
    catalog: &Catalog,
    cancelled: &dyn Fn() -> bool,
) {
    let Some(manifest) = source.json(&dir.join("package.json")) else {
        return;
    };
    let (name, desc) = info(
        &manifest,
        dir.file_name().and_then(|s| s.to_str()).unwrap_or(""),
    );
    let entries: Vec<&str> = match manifest["pi"]["extensions"].as_array() {
        Some(entries) => entries.iter().filter_map(Value::as_str).collect(),
        None => manifest["main"]
            .as_str()
            .or_else(|| {
                source
                    .metadata(dir.join("index.ts"))
                    .is_ok_and(|m| m.is_file())
                    .then_some("index.ts")
            })
            .into_iter()
            .collect(),
    };
    if entries.is_empty() {
        return;
    }
    for entry in entries {
        if cancelled() {
            return;
        }
        let normalized = entry.trim_start_matches("./");
        if overrides.is_some_and(|o| {
            o.iter().filter_map(Value::as_str).any(|s| {
                s.strip_prefix('-')
                    .is_some_and(|s| s.trim_start_matches("./") == normalized)
            })
        }) {
            continue;
        }
        let path = dir.join(entry);
        if source.metadata(&path).is_ok_and(|m| m.is_dir()) {
            for file in source.entries(&path) {
                if cancelled() {
                    return;
                }
                let n = file.to_string_lossy();
                if javascript(&file) && !n.contains(".test.") && !n.contains(".spec.") {
                    probe(commands, source, &file, desc)
                }
            }
        } else {
            probe(commands, source, &path, desc)
        }
    }
    matched(commands, catalog, name, desc);
}
pub(super) fn scan(
    commands: &mut Commands,
    project: &Source,
    agent: Option<&Source>,
    settings: &Value,
    catalog: &Catalog,
    cancelled: &dyn Fn() -> bool,
) {
    directory(
        commands,
        project,
        Path::new(".pi/extensions"),
        catalog,
        cancelled,
    );
    if let Some(agent) = agent {
        directory(commands, agent, Path::new("extensions"), catalog, cancelled);
        let mut clones = Vec::new();
        git_dirs(agent, Path::new("git"), 0, &mut clones, cancelled);
        let mut seen = HashSet::new();
        for entry in settings["packages"].as_array().into_iter().flatten() {
            let Some(raw) = entry.as_str().or_else(|| entry["source"].as_str()) else {
                continue;
            };
            let name = if let Some(name) = raw.strip_prefix("npm:") {
                name.rsplit_once('@')
                    .filter(|(base, version)| !base.is_empty() && !version.contains('/'))
                    .map_or(name, |(base, _)| base)
            } else if raw.starts_with("git:") || raw.starts_with("http") {
                raw.rsplit('/')
                    .next()
                    .unwrap_or(raw)
                    .trim_end_matches(".git")
            } else {
                raw
            };
            let configured = Path::new(name);
            if configured.is_absolute() {
                // Only the desktop owner's settings can designate an external package root.
                if let Some(source) = Source::open(configured) {
                    package(
                        commands,
                        &source,
                        Path::new("."),
                        entry["extensions"].as_array(),
                        catalog,
                        cancelled,
                    );
                }
                continue;
            }
            let path = [Path::new("npm/node_modules").join(name), configured.into()]
                .into_iter()
                .find(|p| agent.metadata(p).is_ok_and(|m| m.is_dir()))
                .or_else(|| {
                    clones
                        .iter()
                        .find(|p| p.file_name().and_then(|s| s.to_str()) == Some(name))
                        .cloned()
                });
            if let Some(path) = path
                && seen.insert(path.clone())
            {
                package(
                    commands,
                    agent,
                    &path,
                    entry["extensions"].as_array(),
                    catalog,
                    cancelled,
                )
            }
        }
        for dir in clones {
            if seen.insert(dir.clone()) {
                package(commands, agent, &dir, None, catalog, cancelled)
            }
        }
    }
    for adapter in &catalog.items {
        if adapter.data["tier"] != "none" {
            let desc = adapter.data["description"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| adapter.data["displayName"].as_str())
                .unwrap_or(adapter.id());
            declarations(commands, &adapter.data, desc);
        }
    }
}
