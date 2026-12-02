use super::inventory::{self, Installed, Key};
use crate::{
    adapter_panels,
    storage::{self, Paths},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::{collections::HashSet, path::Path};

#[derive(Clone)]
pub(super) enum Operation {
    Install(String),
    SetEnabled(Key, bool),
    Sync,
}

fn list<'a>(map: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut Vec<Value>> {
    map.entry(key)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(|| format!("Expected an array for {key} in Pi settings"))
}

fn bare(pattern: &str) -> String {
    let path = pattern.strip_prefix(['+', '-', '!']).unwrap_or(pattern);
    let path = path.replace('\\', "/");
    path.trim_start_matches("./").to_owned()
}

pub(super) fn write_enabled(row: &Installed, enabled: bool) -> Result<()> {
    ensure!(
        row.configured && !row.entries.is_empty(),
        "Extension has no configured entry points"
    );
    let settings = row.key.scope.join("settings.json");
    let paths: HashSet<_> = row
        .entries
        .iter()
        .map(|entry| bare(&entry.pattern))
        .collect();
    storage::try_edit_object(&settings, |settings| {
        ensure!(
            row.entries.iter().all(|entry| entry.path.exists()),
            "Extension files have changed. Refresh the inventory."
        );
        let map = if let Some(source) = row.key.source.as_deref() {
            let package = list(settings, "packages")?
                .iter_mut()
                .find(|p| inventory::package_source(p) == Some(source))
                .context("Package was removed from Pi settings")?;
            if package.is_string() {
                *package = json!({ "source": source });
            }
            package
                .as_object_mut()
                .context("Invalid Pi package configuration")?
        } else {
            settings
        };
        let rules = list(map, "extensions")?;
        rules.retain(|v| {
            let Some(rule) = v.as_str() else { return true };
            // A positive plain external entry is also its discovery location.
            let discovery = row.key.source.is_none()
                && !row.key.group.starts_with(row.key.scope.join("extensions"))
                && !rule.starts_with(['+', '-', '!']);
            discovery || !paths.contains(&bare(rule))
        });
        let mut added = HashSet::new();
        for entry in &row.entries {
            if added.insert(&entry.pattern) {
                rules.push(Value::String(format!(
                    "{}{}",
                    if enabled { '+' } else { '-' },
                    entry.pattern
                )));
            }
        }
        Ok(())
    })?;
    Ok(())
}

pub(super) fn run(
    paths: &Paths,
    project: Option<&Path>,
    local: bool,
    operation: Operation,
) -> Result<()> {
    match operation {
        Operation::Install(id) => super::service::install(paths, project, local, &id),
        Operation::SetEnabled(key, enabled) => {
            let inventory = inventory::scan(paths, project, false)?;
            let row = inventory
                .installed
                .iter()
                .find(|row| row.key == key && row.configured)
                .context("Extension is no longer configured in this workspace")?;
            write_enabled(row, enabled)
        }
        Operation::Sync => {
            let mut dirs = Vec::new();
            adapter_panels::git_packages(&paths.agent.join("git"), 0, &mut dirs);
            storage::try_edit_object(&paths.settings(), |map| {
                let missing = inventory::missing_sources(paths, map.get("packages"), &dirs);
                if !missing.is_empty() {
                    list(map, "packages")?.extend(missing.into_iter().map(Value::String));
                }
                Ok(())
            })?;
            Ok(())
        }
    }
}
