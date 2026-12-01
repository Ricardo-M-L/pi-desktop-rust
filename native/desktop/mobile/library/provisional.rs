//! Empty remote sessions are advertised in the library immediately. The SDK
//! receives their reserved JSONL file when the operator sends the first prompt.
use super::*;
use chrono::{SecondsFormat, Utc};
use serde_json::Map;
use std::{
    fs,
    io::{ErrorKind, Write},
};

pub(super) struct Draft {
    pub(super) grant: Grant,
    pub(super) summary: Summary,
    pub(super) timestamp: String,
    pub(super) seed: Option<tempfile::NamedTempFile>,
    pub(super) seed_leaf: Option<String>,
    pub(super) names: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Create {
    project_id: String,
    #[serde(default)]
    capabilities: Vec<String>,
}

impl Library {
    pub(in crate::mobile) fn revision(&self) -> u64 {
        self.scope.read().unwrap().revision
    }

    pub(super) fn restrict_drafts(&self, scope: &Scope) {
        self.drafts.lock().unwrap().retain(|_, draft| {
            let root = &draft.summary.cwd;
            scope.projects.iter().any(|p| &p.path == root)
                && scope.grants.iter().any(|g| g == &draft.grant && g.valid())
        });
    }

    pub(in crate::mobile) fn create_session(
        &self,
        args: &Value,
        revision: u64,
        config: &mut Map<String, Value>,
    ) -> Answer {
        let req: Create = serde_json::from_value(args.clone()).map_err(|_| BAD)?;
        let scope = self.scope.read().unwrap();
        let paths = scope.paths.as_ref().ok_or(DENIED)?;
        let requested = path_key(Path::new(&req.project_id));
        let project = scope
            .projects
            .iter()
            .find(|p| path_key(&p.path) == requested)
            .ok_or(DENIED)?;
        let root = &project.path;
        if scope.revision != revision {
            return Err(DENIED);
        }
        let grant = scope
            .grants
            .iter()
            .find(|g| g.matches(root) && g.valid())
            .ok_or(DENIED)?;
        let now = Utc::now();
        let timestamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let id = uuid::Uuid::new_v4().to_string();
        let filename = format!("{}_{}.jsonl", timestamp.replace([':', '.'], "-"), id);
        let file = paths.sessions(root).join(filename);
        let caps: Vec<_> = req
            .capabilities
            .into_iter()
            .filter(|id| matches!(id.as_str(), "canvas" | "pi-ui" | "browser" | "chrome"))
            .collect();
        if !caps.is_empty() {
            let key = crate::canvas_bridge::key(&file);
            *config = crate::storage::edit_object(&paths.config(), |config| {
                let by_session = config
                    .entry("sessionCapabilities")
                    .or_insert_with(|| json!({}));
                if !by_session.is_object() {
                    *by_session = json!({});
                }
                by_session[key] = json!(caps);
            })
            .map_err(|_| Failure("internal", "Could not save session capabilities"))?;
        }
        let summary = Summary {
            id,
            cwd: root.clone(),
            activity: now.timestamp_millis(),
            ..Default::default()
        };
        self.drafts.lock().unwrap().insert(
            file.clone(),
            Draft {
                grant: grant.clone(),
                summary,
                timestamp,
                seed: None,
                seed_leaf: None,
                names: Vec::new(),
            },
        );
        self.feed.changed(root);
        Ok(json!({"sessionKey":file}))
    }

    pub(super) fn files(
        &self,
        index: &mut SessionIndex,
        paths: &Paths,
        root: &Path,
    ) -> Result<Vec<(PathBuf, Summary)>, Failure> {
        let mut provisional: std::collections::HashMap<_, _> = self
            .drafts
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, d)| d.summary.cwd == root)
            .map(|(file, d)| (file.clone(), d.summary.clone()))
            .collect();
        let mut rows = index.list_project(paths, root).map_err(|_| ABSENT)?.0;
        if !provisional.is_empty() {
            for (file, _) in &rows {
                provisional.remove(file);
            }
            rows.extend(provisional);
        }
        Ok(rows)
    }

    pub(super) fn open_session(
        &self,
        file: &Path,
        root: &Path,
    ) -> Result<Option<fs::File>, Failure> {
        let drafts = self.drafts.lock().unwrap();
        match (drafts.get(file), open_regular(file)) {
            (None, Ok(handle)) => Ok(Some(handle)),
            (Some(d), Err(e)) if e.kind() == ErrorKind::NotFound && d.summary.cwd == root => {
                Ok(None)
            }
            _ => Err(ABSENT),
        }
    }

    pub(super) fn transcript(
        file: Option<fs::File>,
        root: &Path,
        branches: bool,
    ) -> Result<Transcript, Failure> {
        match file {
            Some(handle) => Transcript::from_file(handle, root, branches).map_err(|_| DENIED),
            None => Ok(Transcript {
                loaded: true,
                ..Default::default()
            }),
        }
    }

    pub(in crate::mobile) fn materialize(
        &self,
        target: &super::super::control::Target,
    ) -> Result<(), Failure> {
        let scope = self.scope.read().unwrap();
        let mut drafts = self.drafts.lock().unwrap();
        let Some(draft) = drafts.get(&target.file) else {
            return Ok(());
        };
        let paths = scope.paths.as_ref().ok_or(DENIED)?;
        let parent = target.file.parent().ok_or(DENIED)?;
        if scope.revision != target.revision
            || draft.summary.cwd != target.root
            || parent
                != draft
                    .seed
                    .as_ref()
                    .and_then(|seed| seed.path().parent().map(Path::to_owned))
                    .unwrap_or_else(|| paths.sessions(&target.root))
            || !scope
                .grants
                .iter()
                .any(|g| g.matches(&target.root) && g.valid())
        {
            return Err(DENIED);
        }
        let mut cwd = target.root.clone();
        if cfg!(windows)
            && let Some((distro, _)) = paths.agent.to_str().and_then(crate::wsl::path::unc)
        {
            cwd = crate::wsl::path::guest(distro, cwd.to_str().ok_or(DENIED)?)
                .map_err(|_| DENIED)?
                .into();
        }
        let header = json!({"type":"session","version":3,"id":draft.summary.id,"timestamp":draft.timestamp,"cwd":cwd});
        let save = || -> anyhow::Result<()> {
            fs::create_dir_all(parent)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            if let Some(seed) = &draft.seed {
                use std::io::Seek;
                let mut input = seed.reopen()?;
                input.rewind()?;
                std::io::copy(&mut input, &mut temp)?;
            } else {
                serde_json::to_writer(&mut temp, &header)?;
                temp.write_all(b"\n")?;
            }
            for entry in &draft.names {
                serde_json::to_writer(&mut temp, entry)?;
                temp.write_all(b"\n")?;
            }
            temp.persist_noclobber(&target.file)?;
            Ok(())
        };
        save().map_err(|_| Failure("internal", "Could not start the session file"))?;
        drafts.remove(&target.file);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_session_disappears_after_withdrawal_and_cannot_overwrite_an_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir(&root).unwrap();
        let paths = Paths {
            agent: temp.path().join("agent"),
            desktop: temp.path().join("desktop"),
        };
        let lib = Library::default();
        lib.set_projects(
            &paths,
            vec![Project {
                path: root.clone(),
                name: "Shared".into(),
                branch: String::new(),
                repo: None,
                temporary: false,
            }],
        );
        let grant = Grant::for_root(&root).unwrap();
        lib.grants(std::slice::from_ref(&grant));
        let args = json!({"projectId":root});
        let mut config = Map::new();
        assert!(matches!(
            lib.create_session(
                &json!({"projectId":root,"capabilities":[false]}),
                lib.revision(),
                &mut config
            ),
            Err(Failure("bad_request", _))
        ));
        let ready = lib
            .create_session(&args, lib.revision(), &mut config)
            .ok()
            .unwrap();
        let file = PathBuf::from(ready["sessionKey"].as_str().unwrap());
        let target = crate::mobile::control::Target {
            root: root.clone(),
            file: file.clone(),
            title: String::new(),
            revision: lib.revision(),
            history: None,
        };
        assert!(lib.check_target(&target).is_ok());
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"occupied").unwrap();
        assert!(lib.check_target(&target).is_err());
        assert!(lib.materialize(&target).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"occupied");
        fs::remove_file(&file).unwrap();
        lib.grants(&[]);
        lib.grants(&[grant]);
        assert!(lib.open_session(&file, &root).is_err());
        assert!(
            lib.create_session(&args, target.revision, &mut config)
                .is_err()
        );
    }
}
