use crate::{
    adapters::identity,
    storage::{self, Paths},
};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn normalized(value: &str) -> String {
    value.trim_start_matches("./").replace('\\', "/")
}

fn enabled_package(path: &Path, overrides: &Value) -> Option<String> {
    let package = storage::read_object(&path.join("package.json")).ok()?;
    let mut extensions: Vec<&str> = package
        .get("pi")
        .and_then(|v| v.get("extensions"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if extensions.is_empty() {
        if let Some(entry) = package.get("main").and_then(Value::as_str) {
            extensions.push(entry);
        } else if path.join("index.ts").is_file() {
            extensions.push("index.ts");
        }
    }
    let excluded: HashSet<_> = strings(overrides)
        .filter_map(|s| s.strip_prefix('-'))
        .map(normalized)
        .collect();
    if !extensions
        .iter()
        .any(|p| !excluded.contains(&normalized(p)))
    {
        return None;
    }
    Some(identity(
        package
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| path.file_name()?.to_str())?,
    ))
}

pub(crate) fn git_packages(root: &Path, depth: u8, paths: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        if dir.join("package.json").is_file() {
            paths.push(dir);
        } else {
            git_packages(&dir, depth + 1, paths);
        }
    }
}

/// Only probe extension installations when the catalog actually contributes an optional plugin panel.
pub(super) fn installed_names(paths: &Paths, root: Option<&Path>) -> HashSet<String> {
    extension_names(paths, root, false)
}

/// An extension stays installed when the user disables its entry points.
pub(crate) fn installed_extension_names(paths: &Paths, root: Option<&Path>) -> HashSet<String> {
    extension_names(paths, root, true)
}

fn extension_names(paths: &Paths, root: Option<&Path>, include_disabled: bool) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut claimed = HashSet::new();
    let mut clones = Vec::new();
    git_packages(&paths.agent.join("git"), 0, &mut clones);
    if let Some(root) = root {
        git_packages(&root.join(".pi/git"), 0, &mut clones);
    }
    for scope in std::iter::once(paths.agent.clone()).chain(root.map(|p| p.join(".pi"))) {
        let settings = storage::read_object(&scope.join("settings.json")).unwrap_or_default();
        for entry in settings
            .get("packages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(source) = entry.as_str().or_else(|| entry["source"].as_str()) else {
                continue;
            };
            let source_id = identity(source);
            let candidates = [
                scope.join("npm/node_modules").join(&source_id),
                scope.join(storage::expand(Path::new(source))),
            ];
            let dir = candidates.into_iter().find(|p| p.is_dir()).or_else(|| {
                clones
                    .iter()
                    .find(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| identity(n) == source_id)
                    })
                    .cloned()
            });
            let Some(dir) = dir else {
                continue;
            };
            claimed.insert(dir.clone());
            let filters = if include_disabled { &Value::Null } else { &entry["extensions"] };
            if let Some(name) = enabled_package(&dir, filters) {
                names.insert(source_id);
                names.insert(name);
            }
        }
        let excluded: HashSet<_> = settings
            .get("extensions")
            .into_iter()
            .flat_map(strings)
            .filter_map(|s| s.strip_prefix('-'))
            .map(normalized)
            .collect();
        if let Ok(entries) = fs::read_dir(scope.join("extensions")) {
            for entry in entries.flatten() {
                let path = entry.path();
                let rel = normalized(&path.strip_prefix(&scope).unwrap_or(&path).to_string_lossy());
                let dir = path.is_dir();
                let allowed = dir
                    || (matches!(
                        path.extension().and_then(|s| s.to_str()),
                        Some("ts" | "js" | "mjs")
                    ) && !rel.ends_with(".d.ts"));
                if !allowed || !include_disabled && excluded.contains(&rel) {
                    continue;
                }
                if !include_disabled && dir
                    && ["index.ts", "src/index.ts", "index.js"]
                        .iter()
                        .find(|p| path.join(p).is_file())
                        .is_some_and(|p| excluded.contains(&format!("{rel}/{p}")))
                {
                    continue;
                }
                let fallback = if dir {
                    path.file_name()
                } else {
                    path.file_stem()
                }
                .and_then(|s| s.to_str());
                if let Some(name) = fallback {
                    names.insert(identity(name));
                }
                if dir
                    && let Ok(p) = storage::read_object(&path.join("package.json"))
                    && let Some(name) = p.get("name").and_then(Value::as_str)
                {
                    names.insert(identity(name));
                }
            }
        }
    }
    for dir in clones {
        if !claimed.contains(&dir)
            && let Some(name) = enabled_package(&dir, &Value::Null)
        {
            names.insert(name);
            if let Some(alias) = dir.file_name().and_then(|s| s.to_str()) {
                names.insert(identity(alias));
            }
        }
    }
    names
}
