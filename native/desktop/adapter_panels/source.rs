use crate::adapters::json_path;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{fs, io::Read, path::Path};

const MAX_SOURCE: u64 = 1024 * 1024;

/// Read the same bounded workspace JSON document as the Electron side-panel registry.
pub(super) fn read(root: &Path, source: &Value) -> Result<Value> {
    let path = source["path"]
        .as_str()
        .context("not_found")?
        .replace('\\', "/");
    ensure!(
        !path.starts_with('/')
            && path.as_bytes().get(1) != Some(&b':')
            && !path.split('/').any(|part| part == ".."),
        "outside_workspace"
    );
    let root = root.canonicalize()?;
    let file = root
        .join(path)
        .canonicalize()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => anyhow::anyhow!("not_found"),
            _ => error.into(),
        })?;
    ensure!(file.starts_with(&root), "outside_workspace");
    ensure!(fs::metadata(&file)?.is_file(), "not_a_file");
    let file = fs::File::open(&file)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "not_a_file");
    ensure!(meta.len() <= MAX_SOURCE, "too_large");
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_SOURCE + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_SOURCE, "too_large");
    let data: Value = serde_json::from_slice(&bytes).context("invalid_json")?;
    let items_path = source["itemsPath"].as_str().filter(|p| !p.is_empty());
    let fields = source["fields"].as_object();
    if items_path.is_none() && fields.is_none() {
        return Ok(data);
    }
    let items = items_path.map_or(Some(&data), |p| json_path(p, &data));
    let rows = items.and_then(Value::as_array).context("items_not_array")?;
    let truncated = rows.len() > 500;
    let items = rows
        .iter()
        .take(500)
        .map(|row| match fields {
            Some(fields) => Value::Object(
                fields
                    .iter()
                    .filter_map(|(key, path)| {
                        Some((key.clone(), json_path(path.as_str()?, row)?.clone()))
                    })
                    .collect::<Map<_, _>>(),
            ),
            None => row.clone(),
        })
        .collect::<Vec<_>>();
    Ok(json!({ "items": items, "truncated": truncated }))
}

pub(super) fn state(
    root: &Path,
    adapter: &crate::adapters::Adapter,
    paths: &crate::storage::Paths,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value> {
    let panel = &adapter.data["sidePanel"];
    if panel["source"].is_object() {
        return read(root, &panel["source"]);
    }
    if panel["stateProvider"] == "workspace-trellis" {
        let config = crate::adapters::config::read_view(adapter, paths, root)?;
        return super::trellis::read(root, &config, cancelled);
    }
    bail!(
        "unknown_provider:{}",
        panel["stateProvider"].as_str().unwrap_or("")
    )
}
