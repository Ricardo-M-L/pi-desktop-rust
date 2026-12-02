use super::{Answer, Failure, live::Status};
use crate::{model_settings::service, storage::Paths};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(in crate::mobile) const THINKING_LEVELS: [&str; 7] =
    ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

pub(super) fn qualified(provider: &str, id: &str) -> String {
    if provider.is_empty() || id.is_empty() {
        id.into()
    } else {
        format!("{provider}/{id}")
    }
}

// The available snapshot determines membership, including active routers. Some SDK models
// only supply their credential classification in the settings projection.
#[derive(Deserialize)]
struct ProviderRow {
    provider: String,
    auth: Option<Value>,
}
#[derive(Deserialize)]
struct Providers {
    models: Vec<ProviderRow>,
}

pub(super) fn list(paths: &Paths, status: Option<&Status>, cancelled: &dyn Fn() -> bool) -> Answer {
    let snapshot: Value = service::invoke(
        paths,
        &json!({"operation":"list","scope":"available"}),
        cancelled,
    )
    .map_err(|_| Failure("internal", "Could not load the available models"))?;
    let rows = snapshot["models"]
        .as_array()
        .ok_or(Failure("internal", "Invalid model catalog"))?;
    let mut auth = HashMap::new();
    if rows
        .iter()
        .any(|row| row["available"] != false && row["auth"].is_null())
        && !cancelled()
    {
        let snapshot: Providers = service::invoke(
            paths,
            &json!({"operation":"list","scope":"settings"}),
            cancelled,
        )
        .map_err(|_| Failure("internal", "Could not load the model groups"))?;
        for row in snapshot.models {
            if let Some(info) = row.auth {
                auth.entry(row.provider).or_insert(info);
            }
        }
    }
    Ok(project(rows, &auth, status))
}

fn project(
    rows: &[Value],
    groups_by_provider: &HashMap<String, Value>,
    status: Option<&Status>,
) -> Value {
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    for row in rows {
        let Some(id) = row["id"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        if row["available"] == false {
            continue;
        }
        let provider = row["provider"].as_str().unwrap_or("");
        let auth = row
            .get("auth")
            .filter(|v| !v.is_null())
            .or_else(|| groups_by_provider.get(provider))
            .unwrap_or(&Value::Null);
        let (index, group) = if auth["type"] == "oauth" {
            (2, "login")
        } else if matches!(
            auth["source"].as_str(),
            Some("models_json_key" | "models_json_command")
        ) {
            (0, "custom")
        } else {
            (1, "apiKey")
        };
        let mut model = json!({"id":qualified(provider,id),"group":group});
        if !provider.is_empty() {
            model["provider"] = provider.into();
        }
        if let Some(name) = row["name"].as_str().filter(|s| !s.is_empty()) {
            model["name"] = name.into();
        }
        groups[index].push(model);
    }
    let mut out = json!({"models":groups.into_iter().flatten().collect::<Vec<_>>(), "availableThinking":THINKING_LEVELS});
    if let Some(s) = status {
        if !s.model.is_empty() {
            out["current"] = json!(s.model);
        }
        if !s.thinking.is_empty() {
            out["thinking"] = json!(s.thinking);
        }
        if !s.levels.is_empty() {
            out["availableThinking"] = json!(s.levels);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exposes_only_picker_fields_and_keeps_registry_order_within_each_group() {
        let rows = [
            json!({"id":"a","provider":"one","auth":{"type":"oauth","source":"models_json_key"}}),
            json!({"id":"r/a","provider":"two","auth":{"source":"models_json_command"},"headers":{"Authorization":"private"}}),
            json!({"id":"b","name":"Second","auth":{"source":"models_json_key"}}),
            json!({"id":"hidden","available":false}),
            json!({"id":"plain"}),
        ];
        assert_eq!(
            project(&rows, &HashMap::new(), None),
            json!({"models":[
            {"id":"two/r/a","provider":"two","group":"custom"},{"id":"b","name":"Second","group":"custom"},
            {"id":"plain","group":"apiKey"},{"id":"one/a","provider":"one","group":"login"}],"availableThinking":THINKING_LEVELS})
        );
    }
}
