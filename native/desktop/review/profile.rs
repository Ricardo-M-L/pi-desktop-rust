//! Persist the review view and import the packaged renderer's two Review values once.
use super::Comment;
use crate::{app::App, storage};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc,
};

const PROFILE: &str = "native-review-comments.json";
const IMPORTED: &str = "_electronReviewImported";
const MODE: &str = "_reviewDiffMode";
const COMMENTS_KEY: &[u8] = b"_file://\0\x01pi-desktop:review-inline-comments:v1";
const MODE_KEY: &[u8] = b"_file://\0\x01reviewDiffMode";

pub(crate) fn file(desktop: &Path) -> PathBuf {
    desktop.join(PROFILE)
}

#[derive(Default)]
pub(crate) struct Profile {
    checked: bool,
    imported: bool,
    pending: Option<mpsc::Receiver<Result<()>>>,
    pub(crate) opened_as: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrowserComment {
    file_path: PathBuf,
    line_index: u32,
    hunk_index: usize,
    text: String,
    created_at: i64,
}

// Electron stores workspace keys with forward slashes. Windows canonical paths may be verbatim.
fn scope_key(path: &str) -> Cow<'_, str> {
    let normalized = if let Some(tail) = path.strip_prefix(r"\\?\UNC\") {
        return Cow::Owned(format!("//{}", tail.replace('\\', "/")));
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path)
    };
    if normalized.as_bytes().get(1) == Some(&b':') || normalized.starts_with(r"\\") {
        return Cow::Owned(normalized.replace('\\', "/"));
    }
    Cow::Borrowed(normalized)
}

pub(super) fn existing_key<'a>(state: &Map<String, Value>, root: &'a str) -> Cow<'a, str> {
    if state.contains_key(root) {
        Cow::Borrowed(root)
    } else {
        scope_key(root)
    }
}

fn unique_time(mut at: i64, occupied: &mut HashSet<i64>) -> Result<i64> {
    while !occupied.insert(at) {
        at = at.checked_add(1).context("Invalid review comment time")?;
    }
    Ok(at)
}

fn import(old: &Path, desktop: &Path) -> Result<()> {
    let [comments, mode] = storage::chromium::read_items(old, [COMMENTS_KEY, MODE_KEY])?;
    let groups: BTreeMap<String, Vec<BrowserComment>> = match comments {
        Some(raw) => serde_json::from_str(&storage::chromium::text(&raw)?)?,
        None => BTreeMap::new(),
    };
    let mode = mode.as_deref().map(storage::chromium::text).transpose()?;
    storage::try_edit_object(&file(desktop), |state| {
        if state.get(IMPORTED) == Some(&Value::Bool(true)) {
            return Ok(());
        }
        let previous: HashMap<_, _> = state
            .keys()
            .map(|p| (scope_key(p).into_owned(), p.clone()))
            .collect();
        for (root, imported) in groups {
            if imported.is_empty() || root.is_empty() {
                continue;
            }
            let root = scope_key(&root).into_owned();
            ensure!(root != IMPORTED && root != MODE, "Invalid review workspace");
            let key = previous.get(&root).cloned().unwrap_or(root);
            let mut notes: Vec<Comment> = match state.get(&key) {
                Some(v) => serde_json::from_value(v.clone())?,
                None => Vec::new(),
            };
            let mut used: HashSet<_> = notes.iter().map(|c| c.at).collect();
            for row in imported {
                let micros = row
                    .created_at
                    .checked_mul(1000)
                    .context("Invalid review comment time")?;
                let at = unique_time(micros, &mut used)?;
                notes.push(Comment {
                    file: row.file_path,
                    line: Some(
                        row.line_index
                            .checked_add(1)
                            .context("Invalid review line")?,
                    ),
                    old: false,
                    hunk: Some(row.hunk_index),
                    text: row.text,
                    at,
                });
            }
            state.insert(key, serde_json::to_value(notes)?);
        }
        if let Some(mode @ ("split" | "inline")) = mode.as_deref() {
            state
                .entry(MODE.to_owned())
                .or_insert_with(|| Value::String(mode.to_owned()));
        }
        state.insert(IMPORTED.to_owned(), Value::Bool(true));
        Ok(())
    })?;
    Ok(())
}

// Reconcile only aliases that the user actually opened. In particular, importing an old
// profile must not wake an offline WSL distribution or contact a disconnected file server.
fn read_for_project(desktop: &Path, root: &str, opened_as: &str) -> Result<Map<String, Value>> {
    let path = file(desktop);
    let state = storage::read_object(&path)?;
    let alias = existing_key(&state, opened_as);
    let canonical = existing_key(&state, root);
    if alias == canonical || !state.contains_key(alias.as_ref()) {
        return Ok(state);
    }
    let (alias, canonical) = (alias.into_owned(), canonical.into_owned());
    storage::try_edit_object(&path, |state| {
        let Some(source) = state.remove(&alias) else {
            return Ok(());
        };
        let mut notes: Vec<Comment> = state
            .get(&canonical)
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?
            .unwrap_or_default();
        let mut occupied: HashSet<_> = notes.iter().map(|note| note.at).collect();
        for mut note in serde_json::from_value::<Vec<Comment>>(source)? {
            note.at = unique_time(note.at, &mut occupied)?;
            notes.push(note);
        }
        state.insert(canonical, serde_json::to_value(notes)?);
        Ok(())
    })
}

impl App {
    pub(crate) fn read_review_profile(&mut self, root: &Path) -> Result<()> {
        let root = root.to_string_lossy();
        let state = read_for_project(
            &self.paths.desktop,
            &root,
            &self.review.profile.opened_as.to_string_lossy(),
        )?;
        self.review.comments = state
            .get(existing_key(&state, &root).as_ref())
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?
            .unwrap_or_default();
        self.review.split = state.get(MODE).and_then(Value::as_str) == Some("split");
        self.review.profile.imported = state.get(IMPORTED) == Some(&Value::Bool(true));
        Ok(())
    }

    pub(crate) fn save_review_mode(&mut self, split: bool) -> Result<()> {
        storage::edit_object(&file(&self.paths.desktop), |state| {
            state.insert(
                MODE.to_owned(),
                Value::String(if split { "split" } else { "inline" }.into()),
            );
        })?;
        self.review.split = split;
        Ok(())
    }

    pub(crate) fn poll_review_profile(&mut self, ctx: &egui::Context) {
        let profile = &mut self.review.profile;
        if !profile.checked {
            profile.checked = true;
            let desktop = &self.paths.desktop;
            let old = desktop.join("Local Storage/leveldb");
            if !profile.imported && old.join("CURRENT").is_file() {
                let dir = desktop.clone();
                let (tx, rx) = mpsc::channel();
                let wake = ctx.clone();
                match std::thread::Builder::new()
                    .name("pi-review-import".into())
                    .spawn(move || {
                        let _ = tx.send(import(&old, &dir));
                        wake.request_repaint();
                    }) {
                    Ok(_) => profile.pending = Some(rx),
                    Err(error) => self.error = error.to_string(),
                }
            }
        }
        let Some(rx) = &profile.pending else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Review import stopped")),
        };
        profile.pending = None;
        if let Err(error) = result.and_then(|()| {
            if let Some(root) = self.project.clone() {
                self.read_review_profile(&root)?;
            }
            Ok(())
        }) {
            self.error = format!("Could not import Review settings and comments: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_leveldb::{DB, Options};
    use serde_json::json;
    use std::fs;

    fn source_bytes(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.file_name().is_some_and(|name| name != "LOCK"))
            .map(|file| {
                let bytes = fs::read(&file).unwrap();
                (file, bytes)
            })
            .collect()
    }

    #[test]
    fn live_snapshot_merges_without_overwriting_or_resurrecting_comments() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        let desk = root.join("profile");
        let old = desk.join("Local Storage/leveldb");
        fs::create_dir_all(&old).unwrap();
        let workspace = root.join("work");
        fs::create_dir(&workspace).unwrap();
        let key = workspace.to_str().unwrap();
        let mut browser = DB::open(&old, Options::default()).unwrap();
        let row = json!({"id":"rc-one","filePath":"图.txt","lineIndex":2,"hunkIndex":1,"text":"Café 文件","createdAt":4});
        let duplicate_time = json!({"id":"rc-two","filePath":"图.txt","lineIndex":2,"hunkIndex":1,"text":"Second note","createdAt":4});
        let legacy = json!({(key):[row,duplicate_time],"/offline/work":[row]}).to_string();
        let mut raw = vec![0];
        for unit in legacy.encode_utf16() {
            raw.extend(unit.to_le_bytes());
        }
        browser.put(COMMENTS_KEY, &raw).unwrap();
        browser.put(MODE_KEY, b"\x01split").unwrap();
        browser.flush().unwrap();
        let before = source_bytes(&old);
        let existing = Comment {
            file: "native.txt".into(),
            line: None,
            old: false,
            hunk: None,
            text: "Native note".into(),
            at: 4000,
        };
        super::super::actions::edit_comments(&desk, &workspace, |notes| {
            notes.push(existing.clone())
        })
        .unwrap();
        storage::edit_object(&file(&desk), |s| {
            s.insert(MODE.into(), json!("inline"));
        })
        .unwrap();
        import(&old, &desk).unwrap();
        let state = storage::read_object(&file(&desk)).unwrap();
        assert_eq!(state[MODE], "inline");
        assert_eq!(state[IMPORTED], true);
        assert_eq!(state["/offline/work"][0]["text"], "Café 文件");
        let notes: Vec<Comment> = serde_json::from_value(state[key].clone()).unwrap();
        assert_eq!(notes[0], existing);
        assert_eq!(notes[1].line, Some(3));
        assert_eq!(notes[1].hunk, Some(1));
        assert_eq!(notes[1].at, 4001);
        assert_eq!(notes[2].at, 4002);
        super::super::actions::edit_comments(&desk, &workspace, |notes| notes.clear()).unwrap();
        import(&old, &desk).unwrap();
        assert!(
            !storage::read_object(&file(&desk))
                .unwrap()
                .contains_key(key)
        );
        assert_eq!(source_bytes(&old), before);
    }

    #[test]
    fn combines_native_notes_with_an_explicitly_opened_alias_only() {
        let dir = tempfile::tempdir().unwrap();
        let note = |text| json!({"file":"x","line":1,"old":false,"hunk":0,"at":1,"text":text});
        storage::edit_object(&file(dir.path()), |state| {
            state.insert("/linked".into(), json!([note("imported")]));
            state.insert("/physical".into(), json!([note("native")]));
            state.insert("//offline/share".into(), json!([note("untouched")]));
        })
        .unwrap();
        let state = read_for_project(dir.path(), "/physical", "/linked").unwrap();
        assert_eq!(state["/physical"][0]["text"], "native");
        assert_eq!(state["/physical"][1]["text"], "imported");
        assert_ne!(state["/physical"][0]["at"], state["/physical"][1]["at"]);
        assert!(!state.contains_key("/linked"));
        assert_eq!(state["//offline/share"][0]["text"], "untouched");
    }

    #[test]
    fn reads_both_electron_and_existing_native_windows_workspace_keys() {
        let drive = r"\\?\C:\dev\app";
        assert_eq!(scope_key(drive), "C:/dev/app");
        assert_eq!(
            scope_key(r"\\?\UNC\wsl.localhost\Debian\home\app"),
            "//wsl.localhost/Debian/home/app"
        );
        let state = Map::from_iter([(drive.to_owned(), json!([]))]);
        assert_eq!(existing_key(&state, drive), drive);
        assert_eq!(existing_key(&Map::new(), drive), "C:/dev/app");
        assert_eq!(scope_key("/tmp/part\\name"), "/tmp/part\\name");
    }
}
