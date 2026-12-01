//! Rename an owning worker, a saved file, or a draft before its first turn.
use super::{BAD, DENIED, Failure, Library, open_regular_mode};
use crate::mobile::control::{BUSY, Target};
use crate::sessions::{SavedTail, name_entry};
use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

const SAVE: Failure = Failure("internal", "Could not save the session title");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    session_key: PathBuf,
    title: String,
}

pub(in crate::mobile) struct Rename {
    pub title: String,
    tail: Option<SavedTail>,
}

fn title(raw: &str) -> Result<String, Failure> {
    if raw.encode_utf16().count() > 200 {
        return Err(BAD);
    }
    let name = raw.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    if name.is_empty() {
        return Err(BAD);
    }
    Ok(name.to_owned())
}

impl Library {
    pub(in crate::mobile) fn prepare_rename(
        &self,
        params: &Value,
        ctx: &egui::Context,
    ) -> Result<(Target, Rename), Failure> {
        let request: Request = serde_json::from_value(params.clone()).map_err(|_| BAD)?;
        if request.session_key.as_os_str().is_empty() {
            return Err(BAD);
        }
        let title = title(&request.title)?;
        let target = self.authorize_control(&request.session_key, false, ctx)?;
        let index = self.scope.read().unwrap().index.clone();
        let tail = index
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|index| index.saved_tail(&target.file));
        Ok((target, Rename { title, tail }))
    }

    pub(in crate::mobile) fn rename_without_worker(
        &self,
        target: &Target,
        rename: &Rename,
    ) -> super::Answer {
        let mut drafts = self.drafts.lock().unwrap();
        if let Some(draft) = drafts.get_mut(&target.file) {
            let parent = draft
                .names
                .last()
                .and_then(|v| v["id"].as_str())
                .or(draft.seed_leaf.as_deref());
            draft.names.push(name_entry(&rename.title, parent));
            draft.summary.name.clone_from(&rename.title);
            draft.summary.activity = chrono::Utc::now().timestamp_millis();
        } else {
            drop(drafts);
            let tail = rename.tail.as_ref().ok_or(BUSY)?;
            let mut file = open_regular_mode(&target.file, true).map_err(|_| SAVE)?;
            file.try_lock().map_err(|_| BUSY)?;
            crate::sessions::verify_workspace(&mut file, &target.root).map_err(|_| DENIED)?;
            if !tail.current(&file) {
                return Err(BUSY);
            }
            let row = name_entry(&rename.title, tail.parent.as_deref());
            let mut bytes = serde_json::to_vec(&row).map_err(|_| SAVE)?;
            bytes.push(b'\n');
            file.write_all(&bytes)
                .and_then(|()| file.sync_data())
                .map_err(|_| SAVE)?;
        }
        Ok(json!({"title":rename.title}))
    }

    pub(in crate::mobile) fn renamed(
        &self,
        root: &Path,
        file: &Path,
        revision: u64,
        title: &str,
    ) -> Result<(), Failure> {
        let scope = self.scope.read().unwrap();
        if scope.revision != revision || !scope.grants.iter().any(|g| g.matches(root) && g.valid())
        {
            return Err(DENIED);
        }
        let paths = scope.paths.as_ref().ok_or(DENIED)?;
        self.feed.changed(root);
        let config = paths.config();
        let key = crate::canvas_bridge::key(file);
        let matches = |k: &str| crate::canvas_bridge::key(Path::new(k)) == key;
        let has_overlay = crate::storage::read_object(&config)
            .map_err(|_| SAVE)?
            .get("sessionDisplayNames")
            .and_then(Value::as_object)
            .is_some_and(|obj| obj.keys().any(|k| matches(k)));
        if has_overlay {
            crate::storage::edit_object(&config, |cfg| {
                if let Some(names) = cfg
                    .get_mut("sessionDisplayNames")
                    .and_then(Value::as_object_mut)
                {
                    names.retain(|k, _| !matches(k));
                }
            })
            .map_err(|_| SAVE)?;
        }
        if root.parent() == Some(paths.desktop.join("sandbox-workspaces").as_path()) {
            let meta = root.join(".pi-desktop-sandbox.json");
            if std::fs::symlink_metadata(&meta).is_ok_and(|m| m.is_file()) {
                crate::storage::edit_json_from(
                    &meta,
                    |path| Ok(serde_json::from_reader(open_regular_mode(path, false)?)?),
                    |v: &mut serde_json::Map<String, Value>| {
                        v.insert("label".into(), json!(title));
                        Ok(())
                    },
                )
                .map_err(|_| SAVE)?;
                self.sandbox_name_changed
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobile::library::{Grant, Project};
    use crate::storage::Paths;

    #[test]
    fn verified_tail_includes_extension_entries_and_rejects_partial_lines() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("fixture.jsonl");
        let mut file = std::fs::File::create_new(&path).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"session","version":3,"id":"session","cwd":root})
        )
        .unwrap();
        writeln!(file, "{}", json!({"type":"message","id":"extension","message":{"role":"custom","content":{"data":true}}})).unwrap();
        let mut index =
            crate::sessions::SessionIndex::verified_project_index(&root.join("index.json"));
        index.list(root, root).unwrap();
        let tail = index.saved_tail(&path).unwrap();
        assert_eq!(tail.parent.as_deref(), Some("extension"));
        assert!(tail.current(&file));
        write!(file, "{{").unwrap();
        assert!(!tail.current(&file));
        index.list(root, root).unwrap();
        assert!(index.saved_tail(&path).is_none());
    }

    #[test]
    fn renamed_sandbox_keeps_policy_and_sibling_alias_until_grant_withdrawal() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths {
            desktop: temp.path().join("profile"),
            agent: temp.path().join("agent"),
        };
        let root = paths.desktop.join("sandbox-workspaces").join("example");
        let meta = root.join(".pi-desktop-sandbox.json");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&meta, r#"{"label":"Old","keep":true}"#).unwrap();
        let file = root.join("one.jsonl");
        let sibling = root.join("two.jsonl");
        std::fs::write(paths.config(), json!({"sessionDisplayNames":{file.to_str().unwrap():"Old",sibling.to_str().unwrap():"Sibling"}}).to_string()).unwrap();
        let lib = Library::default();
        let mut project = Project {
            path: root.clone(),
            name: "Old".into(),
            branch: String::new(),
            repo: None,
            temporary: true,
        };
        lib.set_projects(&paths, vec![project.clone()]);
        lib.grants(&[Grant::for_root(&root).unwrap()]);
        let revision = lib.revision();
        assert!(lib.renamed(&root, &file, revision, "New").is_ok());
        project.name = "New".into();
        lib.set_projects(&paths, vec![project]);
        assert!(lib.current(revision));
        assert_eq!(crate::storage::read_object(&meta).unwrap()["label"], "New");
        assert_eq!(crate::storage::read_object(&meta).unwrap()["keep"], true);
        let aliases = crate::storage::read_object(&paths.config()).unwrap();
        assert_eq!(aliases["sessionDisplayNames"].as_object().unwrap().len(), 1);
        assert_eq!(
            aliases["sessionDisplayNames"][sibling.to_str().unwrap()],
            "Sibling"
        );
        assert!(
            lib.sandbox_name_changed
                .load(std::sync::atomic::Ordering::Acquire)
        );
        lib.grants(&[]);
        assert!(lib.renamed(&root, &file, revision, "Withdrawn").is_err());
        assert_eq!(crate::storage::read_object(&meta).unwrap()["label"], "New");
    }

    #[test]
    fn validates_wire_length_before_trimming_and_preserves_unicode() {
        assert_eq!(
            super::title("\u{feff}  构建 😃\n").ok().as_deref(),
            Some("构建 😃")
        );
        assert!(super::title(" \t\u{feff}").is_err());
        assert!(super::title(&"😀".repeat(100)).is_ok());
        assert!(super::title(&format!("{} ", "😀".repeat(100))).is_err());
    }
}
