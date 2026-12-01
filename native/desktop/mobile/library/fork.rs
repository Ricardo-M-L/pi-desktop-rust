//! Extract one saved branch without starting or refocusing an agent worker.
use super::{ABSENT, BAD, DENIED, Failure, Library, Summary, open_regular, path_key};
use crate::mobile::control::{BUSY, Operation, Target};
use chrono::{SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{File, Metadata},
    io::{BufRead, BufReader, BufWriter, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const INVALID: Failure = Failure("not_found", "Saved user message not found");
const SAVE: Failure = Failure("internal", "Could not create the session fork");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    session_key: PathBuf,
    anchor: String,
}

struct Entry {
    id: String,
    parent: Option<String>,
    offset: u64,
    label: bool,
}

pub(in crate::mobile) struct Prepared {
    source: Metadata,
    editor: String,
    branch: Option<Branch>,
}

struct Branch {
    file: PathBuf,
    staged: NamedTempFile,
    has_conversation: bool,
    leaf: Option<String>,
    id: String,
    timestamp: String,
}

fn same_snapshot(a: &Metadata, b: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
            return false;
        }
    }
    a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

fn prompt(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect(),
        _ => String::new(),
    }
}

fn line(out: &mut impl Write, row: &Value) -> Result<(), Failure> {
    serde_json::to_writer(&mut *out, row).map_err(|_| SAVE)?;
    out.write_all(b"\n").map_err(|_| SAVE)
}

struct SavedTree {
    source: Metadata,
    reader: BufReader<File>,
    version: u64,
    entries: Vec<Entry>,
    ids: HashMap<String, usize>,
    labels: HashMap<String, (usize, Value, Value)>,
}

impl SavedTree {
    fn scan(file: File, anchor: &str) -> Result<(Self, usize, String), Failure> {
        let source = file.metadata().map_err(|_| ABSENT)?;
        let mut reader = BufReader::new(file);
        let mut buf = Vec::new();
        let mut offset = reader.read_until(b'\n', &mut buf).map_err(|_| ABSENT)? as u64;
        let header: Value = serde_json::from_slice(&buf).map_err(|_| ABSENT)?;
        let version = header["version"].as_u64().unwrap_or(1);
        let mut entries: Vec<Entry> = Vec::new();
        let mut ids = HashMap::new();
        let mut labels: HashMap<String, (usize, Value, Value)> = HashMap::new();
        let legacy_target = anchor
            .strip_prefix("desktop-legacy/")
            .and_then(|n| n.parse::<usize>().ok());
        let mut selected = None;
        // Only offsets, ancestry, and the requested prompt survive this pass. Large
        // attachments on unrelated branches never become part of the fork buffer.
        while offset < source.len() {
            buf.clear();
            let at = offset;
            let n = reader.read_until(b'\n', &mut buf).map_err(|_| ABSENT)?;
            if n == 0 {
                return Err(BUSY);
            }
            offset += n as u64;
            let Ok(v) = serde_json::from_slice::<Value>(&buf) else {
                continue;
            };
            if !v.is_object() {
                return Err(INVALID);
            }
            let i = entries.len();
            let (id, parent, matches) = if version < 2 {
                (
                    uuid::Uuid::new_v4().simple().to_string(),
                    entries.last().map(|e| e.id.clone()),
                    legacy_target == Some(i),
                )
            } else {
                let Some(id) = v["id"].as_str() else {
                    continue;
                };
                (
                    id.to_owned(),
                    v["parentId"].as_str().map(str::to_owned),
                    id == anchor,
                )
            };
            if matches && v["type"] == "message" && v["message"]["role"] == "user" {
                selected = Some((i, prompt(&v["message"]["content"])));
            }
            let label = v["type"] == "label";
            if label && let Some(target) = v["targetId"].as_str() {
                if v["label"].as_str().is_some_and(|s| !s.is_empty()) {
                    let entry =
                        labels
                            .entry(target.to_owned())
                            .or_insert((i, Value::Null, Value::Null));
                    entry.1 = v["label"].clone();
                    entry.2 = v["timestamp"].clone();
                } else {
                    labels.remove(target);
                }
            }
            ids.insert(id.clone(), i);
            entries.push(Entry {
                id,
                parent,
                offset: at,
                label,
            });
        }
        let (selected, editor) = selected.ok_or(INVALID)?;
        Ok((
            Self {
                source,
                reader,
                version,
                entries,
                ids,
                labels,
            },
            selected,
            editor,
        ))
    }

    fn ancestors(&self, selected: usize) -> Result<Vec<usize>, Failure> {
        let mut path = Vec::new();
        let mut seen = HashSet::from([selected]);
        let mut next = self.entries[selected].parent.as_deref();
        while let Some(parent) = next {
            let i = *self.ids.get(parent).ok_or(INVALID)?;
            if !seen.insert(i) {
                return Err(INVALID);
            }
            path.push(i);
            next = self.entries[i].parent.as_deref();
        }
        path.reverse();
        Ok(path)
    }
}

impl Prepared {
    fn read(file: File, path: &Path, root: &Path, anchor: &str) -> Result<Self, Failure> {
        let (mut tree, selected, editor) = SavedTree::scan(file, anchor)?;
        let path_indices = tree.ancestors(selected)?;
        let branch = if path_indices.is_empty() {
            None
        } else {
            Some(tree.stage(&path_indices, path, root)?)
        };
        Ok(Self {
            source: tree.source,
            editor,
            branch,
        })
    }
}

impl SavedTree {
    fn stage(
        &mut self,
        path_indices: &[usize],
        path: &Path,
        root: &Path,
    ) -> Result<Branch, Failure> {
        let dir = path.parent().ok_or(DENIED)?;
        let mut staged = NamedTempFile::new_in(dir).map_err(|_| SAVE)?;
        let now = Utc::now();
        let timestamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let id = uuid::Uuid::new_v4().to_string();
        let file = dir.join(format!(
            "{}_{}.jsonl",
            timestamp.replace([':', '.'], "-"),
            id
        ));
        let mut parent_file = path.to_path_buf();
        let mut cwd = root.to_path_buf();
        if let Some((distro, _)) = root.to_str().and_then(crate::wsl::path::unc) {
            cwd = crate::wsl::path::guest(distro, root.to_str().ok_or(DENIED)?)
                .map_err(|_| DENIED)?
                .into();
            parent_file = crate::wsl::path::guest(distro, path.to_str().ok_or(DENIED)?)
                .map_err(|_| DENIED)?
                .into();
        }
        let mut out = BufWriter::new(staged.as_file_mut());
        line(
            &mut out,
            &json!({"type":"session","version":3,"id":id,"timestamp":timestamp,"cwd":cwd,"parentSession":parent_file}),
        )?;
        let (has_conversation, leaf) = self.copy_ancestors(path_indices, &mut out)?;
        out.flush().map_err(|_| SAVE)?;
        drop(out);
        Ok(Branch {
            file,
            staged,
            has_conversation,
            leaf,
            id,
            timestamp,
        })
    }

    fn copy_ancestors(
        &mut self,
        path_indices: &[usize],
        out: &mut impl Write,
    ) -> Result<(bool, Option<String>), Failure> {
        let mut parent: Option<&str> = None;
        let mut skipped = Vec::new();
        let mut replacements = HashMap::new();
        let mut has_conversation = false;
        let mut buf = Vec::new();
        let mut position = None;
        for &i in path_indices {
            let e = &self.entries[i];
            if e.label {
                skipped.push(e.id.as_str());
                continue;
            }
            for label in skipped.drain(..) {
                replacements.insert(label, e.id.as_str());
            }
            if position != Some(e.offset) {
                self.reader
                    .seek(SeekFrom::Start(e.offset))
                    .map_err(|_| ABSENT)?;
            }
            buf.clear();
            let n = self
                .reader
                .read_until(b'\n', &mut buf)
                .map_err(|_| ABSENT)?;
            position = Some(e.offset + n as u64);
            let mut v: Value = serde_json::from_slice(&buf).map_err(|_| BUSY)?;
            if !v.is_object() {
                return Err(BUSY);
            }
            v["id"] = json!(e.id);
            v["parentId"] = json!(parent);
            if v["type"] == "compaction" {
                if self.version < 2
                    && let Some(pos) = v["firstKeptEntryIndex"].as_u64()
                {
                    v.as_object_mut().unwrap().remove("firstKeptEntryIndex");
                    if let Some(kept) = pos
                        .checked_sub(1)
                        .and_then(|p| self.entries.get(p as usize))
                    {
                        v["firstKeptEntryId"] = json!(kept.id);
                    }
                }
                if let Some(replacement) = v["firstKeptEntryId"]
                    .as_str()
                    .and_then(|id| replacements.get(id))
                {
                    v["firstKeptEntryId"] = json!(replacement);
                }
            }
            if v["type"] == "message" {
                if self.version < 3 && v["message"]["role"] == "hookMessage" {
                    v["message"]["role"] = "custom".into();
                }
                has_conversation |=
                    matches!(v["message"]["role"].as_str(), Some("user" | "assistant"));
            }
            line(out, &v)?;
            parent = Some(&e.id);
        }
        let included: HashSet<_> = path_indices.iter().copied().collect();
        let mut labels: Vec<_> = std::mem::take(&mut self.labels)
            .into_iter()
            .filter(|(id, _)| {
                self.ids
                    .get(id)
                    .is_some_and(|i| included.contains(i) && !self.entries[*i].label)
            })
            .collect();
        labels.sort_unstable_by_key(|(_, (order, _, _))| *order);
        let mut parent = parent.map(str::to_owned);
        for (target, (_, label, timestamp)) in labels {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let mut row =
                json!({"type":"label","id":id,"parentId":parent,"targetId":target,"label":label});
            if !timestamp.is_null() {
                row["timestamp"] = timestamp;
            }
            line(out, &row)?;
            parent = Some(id);
        }
        Ok((has_conversation, parent))
    }
}

// A fork retains the source persona, including records stored with Windows path aliases.
fn inherit_persona(
    path: &Path,
    source: &Path,
    dest: &Path,
) -> anyhow::Result<Option<Map<String, Value>>> {
    use crate::{canvas_bridge::key, storage};
    let from = key(source);
    let to = key(dest);
    storage::with_writer_lock(path, || {
        let mut config = storage::read_object(path)?;
        let Some(records) = config
            .get_mut("purgedSessions")
            .and_then(Value::as_object_mut)
        else {
            return Ok(None);
        };
        let find = |wanted: &str| {
            records.iter().rev().find_map(|(k, v)| {
                (key(Path::new(k)) == wanted
                    && v["body"].as_str().is_some_and(|s| !s.trim().is_empty()))
                .then_some(v)
            })
        };
        if find(&to).is_some() {
            return Ok(None);
        }
        let Some(mut record) = find(&from).cloned() else {
            return Ok(None);
        };
        record["lockedAt"] = json!(Utc::now().timestamp_millis());
        records.insert(to, record);
        storage::write_json_atomic(path, &config, None)?;
        Ok(Some(config))
    })
}

impl Library {
    pub(in crate::mobile) fn prepare_fork(
        &self,
        params: &Value,
        ctx: &eframe::egui::Context,
    ) -> Result<(Target, Operation), Failure> {
        let req: Request = serde_json::from_value(params.clone()).map_err(|_| BAD)?;
        if req.anchor.is_empty() || req.session_key.as_os_str().is_empty() {
            return Err(BAD);
        }
        let target = self.authorize_control(&req.session_key, false, ctx)?;
        let live = self
            .live
            .read(HashSet::from([path_key(&target.root)]), ctx)?;
        if live.get(&path_key(&target.file)).is_some_and(|s| s.running) {
            return Err(BUSY);
        }
        if req.anchor.starts_with("live:") {
            return Err(Failure("conflict", "Message has not been saved yet"));
        }
        let mut file = self
            .open_session(&target.file, &target.root)?
            .ok_or(INVALID)?;
        crate::sessions::verify_workspace(&mut file, &target.root).map_err(|_| DENIED)?;
        let fork = Prepared::read(file, &target.file, &target.root, &req.anchor)?;
        Ok((target, Operation::Fork(Box::new(fork))))
    }

    pub(in crate::mobile) fn publish_fork(
        &self,
        target: &Target,
        fork: Prepared,
        config: &mut Map<String, Value>,
    ) -> super::Answer {
        let current = open_regular(&target.file)
            .and_then(|f| f.metadata())
            .map_err(|_| ABSENT)?;
        if !same_snapshot(&fork.source, &current) {
            return Err(BUSY);
        }
        let mut result = if let Some(branch) = fork.branch {
            let scope = self.scope.read().unwrap();
            if scope.revision != target.revision {
                return Err(DENIED);
            }
            let grant = scope
                .grants
                .iter()
                .find(|g| g.matches(&target.root) && g.valid())
                .ok_or(DENIED)?;
            let settings = scope.paths.as_ref().ok_or(DENIED)?.config();
            let inherited = if branch.has_conversation {
                let saved = branch
                    .staged
                    .persist_noclobber(&branch.file)
                    .map_err(|_| SAVE)?;
                match inherit_persona(&settings, &target.file, &branch.file) {
                    Ok(config) => config,
                    Err(_) => {
                        // Roll back only the file this request just published.
                        if let (Ok(ours), Ok(now)) =
                            (saved.metadata(), std::fs::symlink_metadata(&branch.file))
                            && same_snapshot(&ours, &now)
                        {
                            let _ = std::fs::remove_file(&branch.file);
                        }
                        return Err(SAVE);
                    }
                }
            } else {
                let inherited =
                    inherit_persona(&settings, &target.file, &branch.file).map_err(|_| SAVE)?;
                self.drafts.lock().unwrap().insert(
                    branch.file.clone(),
                    super::provisional::Draft {
                        grant: grant.clone(),
                        timestamp: branch.timestamp,
                        summary: Summary {
                            id: branch.id,
                            cwd: target.root.clone(),
                            activity: Utc::now().timestamp_millis(),
                            parent: Some(target.file.clone()),
                            forked: true,
                            ..Default::default()
                        },
                        seed: Some(branch.staged),
                        seed_leaf: branch.leaf,
                        names: Vec::new(),
                    },
                );
                inherited
            };
            if let Some(latest) = inherited {
                *config = latest;
            }
            self.feed.changed(&target.root);
            json!({"sessionKey":branch.file})
        } else {
            self.create_session(&json!({"projectId":target.root}), target.revision, config)?
        };
        if !fork.editor.is_empty() {
            result["editorText"] = fork.editor.into();
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn save(path: &Path, version: u64, rows: &[Value]) {
        let mut file = File::create(path).unwrap();
        let header = json!({"type":"session","id":"source","version":version,"cwd":path.parent()});
        for row in std::iter::once(&header).chain(rows) {
            serde_json::to_writer(&mut file, row).unwrap();
            writeln!(file).unwrap();
        }
    }

    fn prepare(path: &Path, anchor: &str) -> Result<Prepared, Failure> {
        Prepared::read(
            File::open(path).unwrap(),
            path,
            path.parent().unwrap(),
            anchor,
        )
    }

    fn staged(branch: &Branch) -> Vec<Value> {
        fs::read_to_string(branch.staged.path())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn copies_only_ancestors_with_current_labels_and_rebased_compaction() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source.jsonl");
        let image = json!({"type":"image","data":"AQID","mimeType":"image/png"});
        let initial = json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":[image]}});
        save(
            &path,
            3,
            &[
                initial.clone(),
                json!({"type":"label","id":"tag","parentId":"a","targetId":"a","label":"old"}),
                json!({"type":"custom","id":"b","parentId":"tag","data":{"preserved":17}}),
                json!({"type":"compaction","id":"c","parentId":"b","firstKeptEntryId":"tag"}),
                json!({"type":"message","id":"chosen","parentId":"c","message":{"role":"user","content":[{"type":"text","text":"revise "}, image, {"type":"text","text":"this"}]}}),
                json!({"type":"message","id":"answer","parentId":"chosen","message":{"role":"assistant","content":"private future"}}),
                json!({"type":"label","id":"also","parentId":"answer","targetId":"b","label":"remove me"}),
                json!({"type":"label","id":"rename","parentId":"a","targetId":"a","timestamp":"later","label":"renamed"}),
                json!({"type":"label","id":"remove","parentId":"rename","targetId":"b"}),
                json!({"type":"label","id":"outside","parentId":"remove","targetId":"answer","label":"other branch"}),
            ],
        );
        let original = fs::read(&path).unwrap();
        let prepared = prepare(&path, "chosen").ok().unwrap();
        assert_eq!(prepared.editor, "revise this");
        let branch = prepared.branch.unwrap();
        let rows = staged(&branch);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0]["version"], 3);
        assert_eq!(rows[0]["parentSession"], json!(path));
        assert_eq!(rows[1], initial);
        assert_eq!(rows[2]["data"]["preserved"], 17);
        assert_eq!(rows[2]["parentId"], "a");
        assert_eq!(rows[3]["firstKeptEntryId"], "b");
        assert_eq!(rows[4]["parentId"], "c");
        assert_eq!(rows[4]["label"], "renamed");
        assert_eq!(rows[4]["timestamp"], "later");
        assert!(branch.has_conversation && !branch.file.exists());
        let root = prepare(&path, "a").ok().unwrap();
        assert!(root.branch.is_none() && root.editor.is_empty());
        assert!(matches!(
            prepare(&path, "answer"),
            Err(Failure("not_found", _))
        ));
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn migrates_linear_entries_and_hook_messages_while_copying_the_saved_path() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("legacy.jsonl");
        let rows = [
            json!({"type":"message","message":{"role":"hookMessage","content":"old hook"}}),
            json!({"type":"compaction","summary":"saved","firstKeptEntryIndex":1}),
            json!({"type":"message","message":{"role":"user","content":"original draft"}}),
        ];
        save(&path, 1, &rows);
        let p = prepare(&path, "desktop-legacy/2").ok().unwrap();
        assert_eq!(p.editor, "original draft");
        let branch = p.branch.unwrap();
        let projected = staged(&branch);
        assert_eq!(projected.len(), 3);
        assert!(!branch.has_conversation);
        assert_eq!(projected[1]["message"]["role"], "custom");
        assert!(projected[1]["id"].as_str().is_some());
        assert_eq!(projected[2]["parentId"], projected[1]["id"]);
        assert_eq!(projected[2]["firstKeptEntryId"], projected[1]["id"]);
        assert!(projected[2].get("firstKeptEntryIndex").is_none());
        assert_ne!(projected[2]["id"], projected[1]["id"]);
        let mut v2 = rows;
        v2[0]["id"] = "first".into();
        v2[2]["id"] = "prompt".into();
        v2[2]["parentId"] = "first".into();
        save(&path, 2, &v2);
        let converted = prepare(&path, "prompt").ok().unwrap().branch.unwrap();
        assert_eq!(staged(&converted)[1]["message"]["role"], "custom");
    }

    #[test]
    fn rejects_cycles_and_stale_source_before_publication() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("source.jsonl");
        let mut row = json!({"id":"u","type":"message","parentId":"u","message":{"role":"user","content":"test"}});
        save(&file, 3, &[row.clone()]);
        assert!(matches!(prepare(&file, "u"), Err(Failure("not_found", _))));
        row["parentId"] = Value::Null;
        save(&file, 3, &[row]);
        let p = prepare(&file, "u").ok().unwrap();
        writeln!(
            fs::OpenOptions::new().append(true).open(&file).unwrap(),
            "{{}}"
        )
        .unwrap();
        let target = Target {
            root: temp.path().into(),
            file,
            title: String::new(),
            revision: 0,
            history: None,
        };
        assert!(matches!(
            Library::default().publish_fork(&target, p, &mut Map::new()),
            Err(Failure("busy", _))
        ));
    }

    #[test]
    fn persona_inherits_after_normalizing_aliases_and_preserves_unrelated_settings() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("config.json");
        let original = json!({"body":"Persona","strategy":{"tools":true},"lockedAt":4});
        let source = r"c:\work\original";
        let dest = "C:/work/fork";
        fs::write(
            &file,
            json!({"theme":"dark","purgedSessions":{source:original}}).to_string(),
        )
        .unwrap();
        let cfg = inherit_persona(&file, Path::new("C:/work/original"), Path::new(dest))
            .unwrap()
            .unwrap();
        assert_eq!(cfg["theme"], "dark");
        assert_eq!(cfg["purgedSessions"][source], original);
        let new = &cfg["purgedSessions"][dest];
        assert_eq!(new["body"], original["body"]);
        assert_eq!(new["strategy"], original["strategy"]);
        assert!(new["lockedAt"].as_i64().unwrap() > 4);
        assert!(
            inherit_persona(&file, Path::new(source), Path::new(dest))
                .unwrap()
                .is_none()
        );
    }
}
