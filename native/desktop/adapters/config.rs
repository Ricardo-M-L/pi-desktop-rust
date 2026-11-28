//! Read and patch the adapter's extension-owned JSON and desktop-local settings.
use super::{Adapter, strings};
use crate::storage::{self, Paths};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(super) fn fields(config: &Value) -> impl Iterator<Item = &Value> {
    config["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|s| s["fields"].as_array().into_iter().flatten())
}

fn destination(config: &Value, paths: &Paths, workspace: &Path) -> Result<Option<PathBuf>> {
    if config["piSettingsKey"].is_string() {
        return Ok(Some(paths.agent.join("settings.json")));
    }
    let Some(file) = config["configFile"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if file == "~" || file.starts_with("~/") || file.starts_with("~\\") {
        let home = dirs::home_dir().context("Cannot locate the home directory")?;
        return Ok(Some(home.join(file.get(2..).unwrap_or(""))));
    }
    Ok(Some(workspace.join(file)))
}

fn scoped_keys(paths: &Paths, workspace: &Path, id: &str) -> (String, String) {
    let old = format!("{}:{id}", workspace.display());
    (format!("{}|{old}", paths.agent.display()), old)
}

fn local<'a>(settings: &'a Map<String, Value>, key: &str, old: &str) -> &'a Value {
    let all = settings.get("extensionConfigs");
    all.and_then(|a| a.get(key).or_else(|| a.get(old)))
        .unwrap_or(&Value::Null)
}

fn dotted<'a>(file: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut keys = path.split('.');
    let mut node = file.get(keys.next()?)?;
    for key in keys {
        node = node.get(key)?;
    }
    Some(node)
}

fn set_dotted(file: &mut Map<String, Value>, path: &str, value: Value) {
    let mut object = file;
    let mut keys = path.split('.').peekable();
    while let Some(key) = keys.next() {
        if keys.peek().is_none() {
            object.insert(key.into(), value);
            return;
        }
        let nested = object.entry(key).or_insert_with(|| json!({}));
        if !nested.is_object() {
            *nested = json!({});
        }
        object = nested.as_object_mut().unwrap();
    }
}

pub(crate) fn read_view(adapter: &Adapter, paths: &Paths, workspace: &Path) -> Result<Value> {
    let mut view = raw_view(adapter, paths, workspace, false)?;
    for field in fields(&adapter.data["config"]) {
        let Some(key) = field["key"].as_str() else {
            continue;
        };
        if field["type"] == "secret" {
            let set = view[key].as_str().is_some_and(|value| !value.is_empty());
            view[format!("{key}Set")] = json!(set);
            view[key] = json!(if set { "••••••••" } else { "" });
        }
    }
    Ok(view)
}

/// Local declarations may read their workspace and their own saved desktop configuration.
/// Only built-in or user-installed declarations use ambient credentials in outbound requests.
pub(super) fn raw_view(
    adapter: &Adapter,
    paths: &Paths,
    workspace: &Path,
    outbound: bool,
) -> Result<Value> {
    let cfg = &adapter.data["config"];
    let settings = storage::read_object(&paths.config())?;
    let (key, old) = scoped_keys(paths, workspace, adapter.id());
    let local = local(&settings, &key, &old);
    let location = destination(cfg, paths, workspace)?;
    let shared = !outbound || !super::network::from_project(adapter, workspace);
    let file = match &location {
        Some(file)
            if shared
                || file.canonicalize().is_ok_and(|file| {
                    workspace
                        .canonicalize()
                        .is_ok_and(|root| file.starts_with(root))
                }) =>
        {
            Some(storage::read_object(file)?)
        }
        _ => None,
    };
    let mut view = json!({});
    for field in fields(cfg) {
        let Some(key) = field["key"].as_str() else {
            continue;
        };
        let mut value = field.get("default").cloned().unwrap_or_else(|| json!(""));
        if cfg["piSettingsKey"] == key {
            if let Some(v) = file.as_ref().and_then(|f| f.get(key)) {
                value = v.clone();
            }
        } else if let Some(path) = cfg["fileKeyMap"][key].as_str() {
            if let Some(v) = file
                .as_ref()
                .and_then(|f| dotted(f, path))
                .filter(|v| !v.is_null())
            {
                value = v.clone();
            }
            if shared
                && location.is_some()
                && let Some(v) = cfg["envOverride"][key]
                    .as_str()
                    .and_then(|name| std::env::var(name).ok())
            {
                value = json!(v);
            }
        }
        if (location.is_none() || strings(&cfg["localKeys"]).any(|k| k == key))
            && let Some(v) = local.get(key).filter(|v| !v.is_null())
        {
            value = v.clone();
        }
        view[key] = value;
    }
    Ok(view)
}

fn backup(path: &Path) -> Result<()> {
    let mut previous = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    let mut tmp =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing config directory")?)?;
    std::io::copy(&mut previous, tmp.as_file_mut())?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(name)?;
    Ok(())
}

pub(super) fn save(
    adapter: &Adapter,
    paths: &Paths,
    workspace: &Path,
    original: &Value,
    draft: &Value,
) -> Result<Value> {
    let config = &adapter.data["config"];
    let file = destination(config, paths, workspace)?;
    let mut shared = Map::new();
    let mut edits = Map::new();
    for field in fields(config) {
        let Some(key) = field["key"].as_str() else {
            continue;
        };
        let value = &draft[key];
        if value == &original[key] || field["readOnly"] == true {
            continue;
        }
        match field["type"].as_str() {
            Some("secret")
                if value
                    .as_str()
                    .is_some_and(|s| s.is_empty() || s.contains(['•', '…'])) =>
            {
                continue;
            }
            Some("secret" | "text" | "select") => {
                ensure!(value.is_string(), "Invalid text for {key}")
            }
            Some("number") => ensure!(
                value.as_f64().is_some_and(f64::is_finite),
                "Invalid number for {key}"
            ),
            Some("boolean") => ensure!(value.is_boolean(), "Invalid boolean for {key}"),
            _ => bail!("Unknown adapter field type for {key}"),
        }
        if file.is_none() || strings(&config["localKeys"]).any(|k| k == key) {
            edits.insert(key.to_owned(), value.clone());
        } else if config["piSettingsKey"] == key {
            shared.insert(key.to_owned(), value.clone());
        } else if let Some(p) = config["fileKeyMap"][key].as_str() {
            shared.insert(p.to_owned(), value.clone());
        }
    }
    if let Some(path) = file
        && (!shared.is_empty() || !edits.is_empty())
    {
        storage::try_edit_object(&path, |m| {
            for (path, value) in shared {
                set_dotted(m, &path, value);
            }
            if let Some(constants) = config["fileConstants"].as_object() {
                m.extend(constants.clone());
            }
            backup(&path)?;
            Ok(())
        })?;
    }
    if !edits.is_empty() {
        let (key, old) = scoped_keys(paths, workspace, adapter.id());
        storage::try_edit_object(&paths.config(), |m| {
            let mut next = local(m, &key, &old)
                .as_object()
                .cloned()
                .unwrap_or_default();
            next.extend(edits);
            let all = m.entry("extensionConfigs").or_insert_with(|| json!({}));
            ensure!(all.is_object(), "Invalid desktop extension configuration");
            all[key] = Value::Object(next);
            Ok(())
        })?;
    }
    read_view(adapter, paths, workspace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::declaration;
    use std::sync::Arc;

    #[test]
    fn merged_shared_and_scoped_adapter_fields_preserve_secrets_and_make_private_backups() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path();
        let paths = Paths {
            desktop: project.join("desktop"),
            agent: project.join("agent"),
        };
        let data = json!({"id":"fixture","tier":"partial","config":{"configFile":"adapter.json",
            "fileKeyMap":{"first":"features.first","secret":"secret","readonly":"readonly","number":"n"},
            "localKeys":["local"],"fileConstants":{"version":3},
            "sections":[{"fields":[{"key":"first","type":"boolean","default":false},{"key":"local","type":"text"},
                {"key":"secret","type":"secret"},{"key":"readonly","type":"text","readOnly":true},{"key":"number","type":"number"}]}]}});
        let adapter = declaration(Arc::new(data), None).unwrap();
        let path = project.join("adapter.json");
        let input = r#"{"secret":"private-test","features":{"other":11},"readonly":"old"}"#;
        fs::write(&path, input).unwrap();
        storage::edit_object(&paths.config(), |m| {
            m.insert(
                "extensionConfigs".into(),
                json!({format!("{}:fixture",project.display()): {"local":"legacy","keep":2}}),
            );
        })
        .unwrap();
        let original = read_view(&adapter, &paths, project).unwrap();
        assert_eq!(original["secret"], "••••••••");
        assert_eq!(original["secretSet"], true);
        assert_eq!(original["local"], "legacy");
        let mut draft = original.clone();
        draft["first"] = json!(true);
        draft["readonly"] = json!("modified");
        draft["local"] = json!("native");
        let next = save(&adapter, &paths, project, &original, &draft).unwrap();
        assert_eq!(next["local"], "native");
        assert_eq!(next["readonly"], "old");
        assert_eq!(
            fs::read_to_string(path.with_extension("json.bak")).unwrap(),
            input
        );
        let data = storage::read_object(&path).unwrap();
        assert_eq!(data["features"], json!({"first":true,"other":11}));
        assert_eq!(data["version"], 3);
        assert_eq!(data["secret"], "private-test");
        assert!(!data.contains_key("local"));
        let local = storage::read_object(&paths.config()).unwrap();
        let (key, _) = scoped_keys(&paths, project, "fixture");
        assert_eq!(
            local["extensionConfigs"][key],
            json!({"local":"native","keep":2})
        );
        let mut invalid = next.clone();
        invalid["number"] = json!("invalid");
        assert!(save(&adapter, &paths, project, &next, &invalid).is_err());
        assert_eq!(storage::read_object(&path).unwrap(), data);
        fs::write(&path, "broken").unwrap();
        assert!(read_view(&adapter, &paths, project).is_err());
        assert!(save(&adapter, &paths, project, &original, &draft).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "broken");
    }
}
