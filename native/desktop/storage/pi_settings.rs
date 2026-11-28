//! Modify the active Pi settings object under the native and Pi CLI writer locks.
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
        // FileSettingsStorage, so a CLI writer also sees desktop edits.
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

pub(crate) fn edit(
    path: &Path,
    edit: impl FnOnce(&mut Map<String, Value>) -> Result<()>,
) -> Result<Map<String, Value>> {
    super::with_writer_lock(path, || {
        let _sdk = PiLock::acquire(path)?;
        let file = write_target(path)?;
        let permissions = match fs::OpenOptions::new().write(true).open(&file) {
            Ok(f) => Some(f.metadata()?.permissions()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let mut settings = super::read_object(&file)?;
        edit(&mut settings)?;
        super::write_json_atomic(&file, &settings, permissions)?;
        Ok(settings)
    })
}
