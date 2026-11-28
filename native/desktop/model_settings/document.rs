use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::Path,
    sync::LazyLock,
};

use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde_json::{Map, Value, json};

#[derive(Clone)]
pub struct Document {
    pub baseline: Value,
    pub draft: Value,
}

impl Document {
    pub fn load(path: &Path) -> Result<Self> {
        let baseline = read(path)?;
        Ok(Self {
            draft: baseline.clone(),
            baseline,
        })
    }

    pub fn save(&self, path: &Path, validate: impl FnOnce(&Value) -> Result<()>) -> Result<Self> {
        let committed = crate::storage::edit_json_from(path, read, |current| {
            let merged = merge(Some(&self.baseline), Some(&self.draft), Some(current), "")?
                .context("The models configuration must be an object")?;
            validate(&merged)?;
            *current = merged;
            Ok(())
        })?;
        Ok(Self {
            draft: committed.clone(),
            baseline: committed,
        })
    }

    pub fn providers(&self) -> &Map<String, Value> {
        self.draft["providers"].as_object().expect("validated root")
    }

    pub fn providers_mut(&mut self) -> &mut Map<String, Value> {
        self.draft["providers"]
            .as_object_mut()
            .expect("validated root")
    }

    pub fn rename(&mut self, old: &str, raw: &str) -> Result<String> {
        let key = raw.trim();
        checked_key(key)?;
        let providers = self.providers_mut();
        if old != key {
            ensure!(
                !providers.contains_key(key),
                "This provider ID already exists"
            );
            let entry = providers.remove(old).context("Provider no longer exists")?;
            providers.insert(key.to_owned(), entry);
        }
        Ok(key.to_owned())
    }
}

pub fn checked_key(key: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&key.len())
            && key.as_bytes()[0].is_ascii_alphanumeric()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')),
        "Use a provider ID of 1–64 letters, digits, dots, hyphens or underscores, starting with a letter or digit"
    );
    Ok(())
}

pub(super) fn valid_manual_id(s: &str) -> bool {
    let start = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    s.len() <= 256
        && s.as_bytes().first().copied().is_some_and(start)
        && s.bytes()
            .all(|b| start(b) || matches!(b, b'.' | b'-' | b':' | b'+' | b'/' | b'%' | b'@'))
}
pub(super) fn manual_ids(input: &str, existing: &[Value]) -> Vec<String> {
    let mut seen: std::collections::HashSet<String> = existing
        .iter()
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect();
    input
        .split(['\n', ',', ';'])
        .map(|s| s.chars().filter(|c| !c.is_whitespace()).collect::<String>())
        .filter(|id| valid_manual_id(id) && seen.insert(id.clone()))
        .collect()
}

pub fn add_model(
    provider: &mut Value,
    id: &str,
    spec: Option<&super::upstream::Spec>,
) -> Result<()> {
    let id = id.trim();
    ensure!(!id.is_empty(), "Enter a model ID");
    let models = provider
        .as_object_mut()
        .context("The provider must be an object")?
        .entry("models")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("models must be an array")?;
    ensure!(
        !models.iter().any(|m| m["id"] == id),
        "This model ID already exists"
    );
    models.push(Value::Object(super::upstream::new_entry(id, spec)));
    Ok(())
}

fn read(path: &Path) -> Result<Value> {
    let text = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({"providers":{}}));
        }
        Err(err) => return Err(err.into()),
    };
    let input = text.trim_start_matches('\u{feff}');
    let mut root: Value = match serde_json::from_str(input) {
        Ok(value) => value,
        Err(_) => {
            // Match the upstream models.json reader: strings, // comments, and trailing commas.
            static TOKENS: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r#""(?:\\(?s:.)|[^"\\])*"|//[^\n]*"#).unwrap());
            static COMMAS: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r#""(?:\\(?s:.)|[^"\\])*"|,(\s*[}\]])"#).unwrap());
            let no_comments = TOKENS.replace_all(input, |c: &regex::Captures| {
                if c[0].starts_with("//") {
                    String::new()
                } else {
                    c[0].to_owned()
                }
            });
            let clean = COMMAS.replace_all(&no_comments, |c: &regex::Captures| {
                c.get(1)
                    .unwrap_or_else(|| c.get(0).unwrap())
                    .as_str()
                    .to_owned()
            });
            serde_json::from_str(&clean).map_err(|e| {
                anyhow::anyhow!(
                    "Invalid models.json at line {}, column {}",
                    e.line(),
                    e.column()
                )
            })?
        }
    };
    let providers = root
        .as_object_mut()
        .context("models.json must contain an object")?
        .entry("providers")
        .or_insert_with(|| json!({}));
    ensure!(providers.is_object(), "providers must contain an object");
    Ok(root)
}

// Reconcile a draft with a newer CLI/desktop save. Only overlapping edits conflict.
// Models are identified by their ID, so adding or editing a sibling model preserves both writers' work.
pub(super) fn merge(
    base: Option<&Value>,
    draft: Option<&Value>,
    live: Option<&Value>,
    path: &str,
) -> Result<Option<Value>> {
    if draft == base || draft == live {
        return Ok(live.cloned());
    }
    if live == base {
        return Ok(draft.cloned());
    }
    if let (
        Some(Value::Object(before)),
        Some(Value::Object(edited)),
        Some(Value::Object(current)),
    ) = (base, draft, live)
    {
        let mut out = Map::new();
        let keys: BTreeSet<_> = before
            .keys()
            .chain(edited.keys())
            .chain(current.keys())
            .collect();
        for key in keys {
            let here = format!("{path}/{key}");
            if let Some(value) = merge(before.get(key), edited.get(key), current.get(key), &here)? {
                out.insert(key.clone(), value);
            }
        }
        return Ok(Some(Value::Object(out)));
    }
    if path.ends_with("/models")
        && let (Some(Value::Array(b)), Some(Value::Array(d)), Some(Value::Array(l))) =
            (base, draft, live)
    {
        let (before, edited, current) = (models_by_id(b)?, models_by_id(d)?, models_by_id(l)?);
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        let same_order = b.iter().map(|r| &r["id"]).eq(d.iter().map(|r| &r["id"]));
        let (first, second) = if same_order { (l, d) } else { (d, l) };
        for row in first.iter().chain(second).chain(b) {
            let id = row["id"].as_str().unwrap_or_default();
            if seen.insert(id)
                && let Some(value) = merge(
                    before.get(id).copied(),
                    edited.get(id).copied(),
                    current.get(id).copied(),
                    &format!("{path}/{id}"),
                )?
            {
                out.push(value);
            }
        }
        return Ok(Some(Value::Array(out)));
    }
    bail!("Another writer changed {path}. Reload the configuration before applying this edit")
}

fn models_by_id(rows: &[Value]) -> Result<HashMap<&str, &Value>> {
    let mut map = HashMap::new();
    for row in rows {
        let id = row["id"]
            .as_str()
            .context("Concurrent model edit involves an invalid ID")?;
        ensure!(
            map.insert(id, row).is_none(),
            "Duplicate model ID in concurrent edits"
        );
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn batch_ids_follow_the_desktop_rules_and_keep_new_ids_in_input_order() {
        let existing = [json!({"id":"old"})];
        assert_eq!(
            manual_ids(
                "old, one/ab:fast ; !bad\ntwo@date ;one/ab:fast;_ local",
                &existing
            ),
            ["one/ab:fast", "two@date", "_local"]
        );
        assert!(!valid_manual_id(&"a".repeat(257)));
        assert!(!valid_manual_id("bad[index]"));
    }

    #[test]
    fn model_draft_merges_independent_edits_preserves_unknowns_and_refuses_stale_values() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("models.json");
        fs::write(
            &path,
            r#"{
           // preserved semantically on save
           "future":{"key":"literal//x,}"},
           "providers":{"demo":{"name":"before","apiKey":"fixture-value","models":[
               {"id":"a","reasoning":true},{"id":"b","maxTokens":512},],},},
        }"#,
        )
        .unwrap();
        let mut local = Document::load(&path).unwrap();
        let mut other = local.clone();
        local.providers_mut()["demo"]["models"][0]["name"] = json!("A");
        other.providers_mut()["demo"]["models"][1]["maxTokens"] = json!(2048);
        add_model(&mut other.providers_mut()["demo"], "c", None).unwrap();
        other.save(&path, |_| Ok(())).unwrap();
        let merged = local
            .save(&path, |cfg| {
                ensure!(
                    cfg["providers"]["demo"]["models"][1]["maxTokens"] == 2048,
                    "Wrong validation input"
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(merged.draft["future"]["key"], "literal//x,}");
        assert_eq!(merged.providers()["demo"]["models"][2]["id"], "c");
        assert_eq!(merged.providers()["demo"]["apiKey"], "fixture-value");
        assert_eq!(merged.providers()["demo"]["models"][0]["reasoning"], true);
        let mut first = merged.clone();
        let mut second = merged;
        first.providers_mut()["demo"]["name"] = json!("one");
        second.providers_mut()["demo"]["name"] = json!("two");
        first.save(&path, |_| Ok(())).unwrap();
        let original = fs::read(&path).unwrap();
        assert!(second.save(&path, |_| Ok(())).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn draft_rename_remove_add_and_validation_failure_keep_the_written_file_intact() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("models.json");
        let mut doc = Document::load(&path).unwrap();
        doc.providers_mut().insert(
            "relay".into(),
            json!({"extra":12,"headers":{"test":"fixture"},"models":[]}),
        );
        doc.rename("relay", "new.relay").unwrap();
        let p = &mut doc.providers_mut()["new.relay"];
        add_model(
            p,
            "m",
            Some(
                &serde_json::from_value(
                    json!({"id":"m","name":"demo","contextWindow":4096,"maxTokens":256}),
                )
                .unwrap(),
            ),
        )
        .unwrap();
        assert!(add_model(p, "m", None).is_err());
        assert!(doc.rename("new.relay", "!bad").is_err());
        let mut doc = doc.save(&path, |_| Ok(())).unwrap();
        assert_eq!(doc.providers()["new.relay"]["models"][0]["maxTokens"], 256);
        let original = fs::read(&path).unwrap();
        doc.providers_mut().remove("new.relay");
        assert!(doc.save(&path, |_| bail!("invalid fixture")).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::write(&path, "broken fixture").unwrap();
        assert!(doc.save(&path, |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "broken fixture");
    }
}
