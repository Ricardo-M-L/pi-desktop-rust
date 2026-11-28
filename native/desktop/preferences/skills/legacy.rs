//! Older Electron profiles kept disabled skills in the desktop store. Move them
//! under both writer locks before exposing the editable catalog.
use crate::storage::{self, Paths};
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

struct PiLock(PathBuf);

impl PiLock {
    fn acquire(file: &Path) -> Result<Self> {
        let lock = PathBuf::from({
            let mut name = file.as_os_str().to_owned();
            name.push(".lock");
            name
        });
        fs::create_dir_all(file.parent().context("Missing Pi settings directory")?)?;
        // Use the same lock directory, retry interval and stale threshold as
        // FileSettingsStorage, so a CLI writer also sees the desktop migration.
        for attempt in 0..10 {
            match fs::create_dir(&lock) {
                Ok(()) => return Ok(Self(lock)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&lock)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|mtime| mtime.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(10));
                    if stale && fs::remove_dir(&lock).is_ok() {
                        continue;
                    }
                    if attempt != 9 {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        bail!("Pi settings are in use. Retry after the other writer finishes")
    }
}

impl Drop for PiLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

// Pi edits the referent of a linked dotfile. Resolve the last component before
// replacing it atomically, including relative links whose target is still absent.
fn write_target(path: &Path) -> Result<PathBuf> {
    let mut file = path.to_owned();
    for _ in 0..40 {
        match fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_symlink() => {
                let link = fs::read_link(&file)?;
                file = file
                    .parent()
                    .context("Missing Pi settings directory")?
                    .join(link);
            }
            Ok(_) => return Ok(file),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(file),
            Err(e) => return Err(e.into()),
        }
    }
    bail!("Too many symbolic links in the Pi settings path")
}

fn merge_into_pi(path: &Path, legacy: &Map<String, Value>) -> Result<()> {
    storage::with_writer_lock(path, || {
        let _sdk = PiLock::acquire(path)?;
        let file = write_target(path)?;
        let permissions = match fs::OpenOptions::new().write(true).open(&file) {
            Ok(f) => Some(f.metadata()?.permissions()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let mut settings = storage::read_object(&file)?;
        let overrides = settings
            .entry("desktopSkillOverrides")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .context("Invalid desktopSkillOverrides in Pi settings")?;
        for (key, enabled) in legacy {
            if enabled.as_bool() == Some(false) {
                overrides.insert(key.clone(), Value::Bool(false));
            }
        }
        storage::write_json_atomic(&file, &settings, permissions)
    })
}

pub(super) fn migrate(paths: &Paths) -> Result<Map<String, Value>> {
    storage::try_edit_object(&paths.config(), |desktop| {
        anyhow::ensure!(
            desktop.get("skillOverrides").is_none_or(Value::is_object),
            "Invalid skillOverrides in desktop settings"
        );
        if let Some(legacy) = desktop.get("skillOverrides").and_then(Value::as_object)
            && !legacy.is_empty()
        {
            merge_into_pi(&paths.settings(), legacy)?;
        }
        desktop.insert("skillOverrides".into(), Value::Object(Map::new()));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            agent: dir.path().join("agent"),
            desktop: dir.path().join("desktop"),
        };
        fs::create_dir(&paths.desktop).unwrap();
        fs::create_dir(&paths.agent).unwrap();
        fs::write(
            paths.config(),
            json!({"unrelated":42,"skillOverrides":{"path:/absent/work.md":false,
            "name:old":false,"name:enabled":true,"name:unknown":"broken"}})
            .to_string(),
        )
        .unwrap();
        (dir, paths)
    }

    #[test]
    fn migration_reads_locked_files_and_preserves_unknown_paths_and_unrelated_values() {
        let (_dir, paths) = profile();
        fs::write(
            paths.settings(),
            json!({"defaultModel":"retained","desktopSkillOverrides":{
            "name:old":true,"name:other":true,"future":{"key":"value"}}})
            .to_string(),
        )
        .unwrap();
        let stored = migrate(&paths).unwrap();
        assert_eq!(stored["unrelated"], 42);
        assert_eq!(stored["skillOverrides"], json!({}));
        let settings = storage::read_object(&paths.settings()).unwrap();
        assert_eq!(settings["defaultModel"], "retained");
        assert_eq!(
            settings["desktopSkillOverrides"],
            json!({"name:old":false,
            "path:/absent/work.md":false,"name:other":true,"future":{"key":"value"}})
        );
        storage::edit_object(&paths.settings(), |s| {
            s["desktopSkillOverrides"]["name:old"] = true.into();
        })
        .unwrap();
        migrate(&paths).unwrap();
        assert_eq!(
            storage::read_object(&paths.settings()).unwrap()["desktopSkillOverrides"]["name:old"],
            true
        );
    }

    #[cfg(unix)]
    #[test]
    fn relative_link_and_configured_file_mode_survive_migration() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (_dir, paths) = profile();
        let target = paths.desktop.join("pi-dotfile.json");
        fs::write(&target, r#"{"editor":"vim"}"#).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        symlink("../desktop/pi-dotfile.json", paths.settings()).unwrap();
        migrate(&paths).unwrap();
        assert!(paths.settings().is_symlink());
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let settings = storage::read_object(&target).unwrap();
        assert_eq!(settings["editor"], "vim");
        assert_eq!(settings["desktopSkillOverrides"]["name:old"], false);
    }

    #[test]
    fn malformed_or_busy_settings_keep_legacy_values_for_retry() {
        let (_dir, paths) = profile();
        let before = fs::read(paths.config()).unwrap();
        fs::write(paths.settings(), b"broken").unwrap();
        assert!(migrate(&paths).is_err());
        assert_eq!(fs::read(paths.settings()).unwrap(), b"broken");
        assert_eq!(fs::read(paths.config()).unwrap(), before);
        fs::remove_file(paths.settings()).unwrap();
        let lock = PiLock::acquire(&paths.settings()).unwrap();
        assert!(migrate(&paths).is_err());
        assert_eq!(fs::read(paths.config()).unwrap(), before);
        assert!(!paths.settings().exists());
        drop(lock);
        migrate(&paths).unwrap();
        assert_eq!(
            storage::read_object(&paths.settings()).unwrap()["desktopSkillOverrides"]["name:old"],
            false
        );
    }
}
