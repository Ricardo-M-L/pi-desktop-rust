use super::{SessionIndex, Summary};
use crate::storage::Paths;
use anyhow::Result;
use std::path::{Path, PathBuf};

/// Pi records the spelling used by the CLI. The desktop opens the physical project directory.
pub(crate) fn same_project(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    if cfg!(windows)
        && let (Some(stored), Some(host)) = (left.to_str(), right.to_str())
        && stored.starts_with('/')
        && !stored.starts_with("//")
    {
        let distro = crate::wsl::path::unc(host).map_or("", |(d, _)| d);
        if let Ok(guest) = crate::wsl::path::guest(distro, host)
            && guest == stored
        {
            return true;
        }
    }
    if !left.is_absolute() || !right.is_absolute() {
        return false;
    }
    left.canonicalize()
        .ok()
        .zip(right.canonicalize().ok())
        .is_some_and(|(a, b)| a == b)
}

impl SessionIndex {
    pub(super) fn sort_rows(rows: &mut [(PathBuf, Summary)]) {
        rows.sort_by(|a, b| b.1.activity.cmp(&a.1.activity).then_with(|| b.0.cmp(&a.0)));
    }

    pub(crate) fn remember_alias(&mut self, root: &Path, opened: &Path) -> bool {
        if root == opened || !same_project(root, opened) {
            return false;
        }
        let aliases = self.aliases.entry(root.to_owned()).or_default();
        if aliases.iter().any(|p| p == opened) {
            return false;
        }
        aliases.push(opened.to_owned());
        true
    }

    /// The SDK uses a separate on-disk session directory for each spelling of a project.
    pub(crate) fn list_project(
        &mut self,
        paths: &Paths,
        root: &Path,
    ) -> Result<(Vec<(PathBuf, Summary)>, bool)> {
        let base = paths.sessions(root);
        let Some(aliases) = self.aliases.get(root) else {
            return self.list(&base, root);
        };
        let mut dirs = vec![base];
        for alias in aliases {
            if same_project(root, alias) {
                let dir = paths.sessions(alias);
                if !dirs.iter().any(|existing| same_project(existing, &dir)) {
                    dirs.push(dir);
                }
            }
        }
        if dirs.len() == 1 {
            return self.list(&dirs[0], root);
        }
        let mut rows = Vec::new();
        let mut dirty = false;
        for dir in dirs {
            let (found, changed) = self.list(&dir, root)?;
            rows.extend(found);
            dirty |= changed;
        }
        Self::sort_rows(&mut rows);
        Ok((rows, dirty))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::sessions::Transcript;
    use serde_json::json;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn restored_project_includes_cli_alias_history_and_rechecks_retargeted_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("physical");
        let alias = dir.path().join("linked");
        let other = dir.path().join("other");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&other).unwrap();
        symlink(&root, &alias).unwrap();
        let paths = Paths {
            agent: dir.path().join("agent"),
            desktop: dir.path().join("desktop"),
        };
        let mut index = SessionIndex::default();
        assert!(index.remember_alias(&root, &alias));
        assert!(!index.remember_alias(&root, &alias));
        assert!(!index.remember_alias(&root, &other));
        let mut files = Vec::new();
        for (id, folder, cwd) in [
            ("canonical", &root, &root),
            ("aliased", &alias, &alias),
            ("foreign", &alias, &other),
        ] {
            let dir = paths.sessions(folder);
            fs::create_dir_all(&dir).unwrap();
            let file = dir.join(format!("{id}.jsonl"));
            let header = json!({"type":"session", "version":3, "id":id,"cwd":cwd});
            fs::write(&file, format!("{header}\n")).unwrap();
            files.push(file);
        }
        assert!(Transcript::load(&files[1], &root).is_ok());
        assert!(Transcript::load(&files[2], &root).is_err());
        let (rows, _) = index.list_project(&paths, &root).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|(_, s)| s.id == "aliased"));
        let cache = paths.desktop.join("index.json");
        index.save(&cache).unwrap();
        let mut reopened = SessionIndex::load(&cache);
        assert_eq!(reopened.list_project(&paths, &root).unwrap().0.len(), 2);
        fs::remove_file(&alias).unwrap();
        assert!(!same_project(&alias, &dir.path().join("missing")));
        symlink(&other, &alias).unwrap();
        assert!(Transcript::load(&files[1], &root).is_err());
        assert_eq!(reopened.list_project(&paths, &root).unwrap().0.len(), 1);
    }
}
