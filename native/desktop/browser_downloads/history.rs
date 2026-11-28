use crate::storage;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

const LIMIT: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Progressing,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub file_name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub save_path: PathBuf,
    #[serde(default)]
    pub received: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub speed: u64,
    pub state: State,
    #[serde(default)]
    pub via: String,
    #[serde(default)]
    pub started_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

pub(super) fn load(path: &Path) -> Result<Vec<Record>> {
    let file = match fs::File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    let rows: Value = match serde_json::from_reader(io::BufReader::new(file)) {
        Ok(value) => value,
        Err(e) if e.is_io() => return Err(e.into()),
        Err(_) => return Ok(Vec::new()),
    };
    let Value::Array(rows) = rows else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    for row in rows.into_iter().take(LIMIT) {
        if let Ok(mut record) = serde_json::from_value::<Record>(row) {
            if record.state == State::Progressing {
                record.state = State::Cancelled;
            }
            record.speed = 0;
            if let Some(i) = result.iter().position(|r: &Record| r.id == record.id) {
                result[i] = record;
            } else {
                result.push(record);
            }
        }
    }
    result.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    Ok(result)
}

pub(super) fn finish(path: &Path, record: &Record) -> Result<()> {
    storage::edit_json_from(path, load, |records| {
        records.retain(|r| r.id != record.id);
        records.push(record.clone());
        records.sort_by_key(|r| std::cmp::Reverse(r.started_at));
        records.truncate(LIMIT);
        Ok(())
    })?;
    Ok(())
}

pub(super) fn clear(path: &Path, ids: HashSet<&str>) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    storage::edit_json_from(path, load, |records| {
        records.retain(|r| !ids.contains(r.id.as_str()));
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn interrupted_legacy_rows_survive_atomic_merges_and_concurrent_clears() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("browser-downloads.json");
        let old = json!({"id":"upstream string id","fileName":"old.bin","state":"progressing","via":"chrome","startedAt":2,"speed":40,"future":{"a":true}});
        fs::write(&path, serde_json::to_vec(&json!([false, old])).unwrap()).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].state, State::Cancelled);
        assert_eq!(loaded[0].speed, 0);
        assert_eq!(loaded[0].extra["future"]["a"], true);

        let mut rows: Vec<_> = (0..54)
            .map(|n| {
                let mut r = loaded[0].clone();
                r.id = format!("local-{n}");
                r.started_at = n + 3;
                r.state = State::Completed;
                r
            })
            .collect();
        std::thread::scope(|scope| {
            let path = path.as_path();
            for chunk in rows.chunks(11) {
                scope.spawn(move || {
                    for r in chunk {
                        finish(path, r).unwrap();
                    }
                });
            }
        });
        let capped = load(&path).unwrap();
        assert_eq!(capped.len(), LIMIT);
        assert!(capped.windows(2).all(|w| w[0].started_at > w[1].started_at));
        let ids = capped.iter().map(|r| r.id.as_str()).collect();
        let mut new = rows.pop().unwrap();
        new.id = "concurrent-new".into();
        new.started_at += 1;
        finish(&path, &new).unwrap();
        clear(&path, ids).unwrap();
        assert_eq!(load(&path).unwrap()[0].id, new.id);
        assert_eq!(load(&path).unwrap().len(), 1);
    }
}
