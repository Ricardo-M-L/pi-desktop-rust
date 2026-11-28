pub(crate) mod chromium;
pub(crate) mod pi_settings;
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};
use std::fs::{self, OpenOptions};
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

pub fn expand(path: &Path) -> PathBuf {
    if let Ok(tail) = path.strip_prefix("~") {
        if let Some(home) = dirs::home_dir() {
            return home.join(tail);
        }
    }
    path.to_owned()
}

// Electron uses its own executable name for userData when the original desktop
// runs from its main JS entry. Only adopt a directory containing Pi's settings.
fn configured_desktop(config: &Path) -> PathBuf {
    ["pi Desktop", "pi-desktop", "Electron"]
        .into_iter()
        .map(|name| config.join(name))
        .find(|p| p.join("pi-desktop.json").is_file())
        .unwrap_or_else(|| config.join("pi Desktop"))
}

#[cfg(test)]
#[test]
fn discovers_original_desktop_and_developer_profiles_in_priority_order() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let generic = root.join("Electron");
    fs::create_dir(&generic).unwrap();
    assert_eq!(configured_desktop(root), root.join("pi Desktop"));
    for name in ["Electron", "pi-desktop", "pi Desktop"] {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("pi-desktop.json"), "{}").unwrap();
        assert_eq!(configured_desktop(root), dir);
    }
}

#[derive(Clone)]
pub struct Paths {
    pub agent: PathBuf,
    pub desktop: PathBuf,
}

impl Paths {
    pub fn discover(agent: Option<PathBuf>, desktop: Option<PathBuf>) -> Result<Self> {
        let home = dirs::home_dir().context("Cannot locate the home directory")?;
        let config = dirs::config_dir().context("Cannot locate the configuration directory")?;
        let desktop = desktop.unwrap_or_else(|| configured_desktop(&config));
        let agent = agent
            .or_else(|| std::env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from))
            .map(|p| expand(&p))
            .unwrap_or_else(|| home.join(".pi/agent"));
        // Worker tools resolve relative paths against the project, which can differ
        // from the application's launch directory.
        Ok(Self {
            agent: std::path::absolute(agent)?,
            desktop: std::path::absolute(expand(&desktop))?,
        })
    }
    pub fn config(&self) -> PathBuf {
        self.desktop.join("pi-desktop.json")
    }
    pub fn settings(&self) -> PathBuf {
        self.agent.join("settings.json")
    }
    pub fn sessions(&self, project: &Path) -> PathBuf {
        let settings = read_object(&self.settings()).unwrap_or_default();
        let custom = std::env::var_os("PI_CODING_AGENT_SESSION_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                settings
                    .get("sessionDir")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
            });
        if cfg!(windows)
            && let Some((distro, _)) = self.agent.to_str().and_then(crate::wsl::path::unc)
        {
            if let Some(dir) = custom.as_ref().and_then(|p| p.to_str()) {
                if let Some(tail) = dir.strip_prefix("~/")
                    && let Some(home) = self.agent.parent().and_then(Path::parent)
                {
                    return home.join(tail);
                }
                if dir.starts_with('/') && !dir.starts_with("//") {
                    return crate::wsl::path::host(distro, dir).into();
                }
            }
            if custom.is_none()
                && let Some(guest) = project
                    .to_str()
                    .and_then(|p| crate::wsl::path::guest(distro, p).ok())
            {
                return self
                    .agent
                    .join("sessions")
                    .join(encode_project(Path::new(&guest)));
            }
        }
        if let Some(dir) = custom {
            return project.join(expand(&dir));
        }
        self.agent.join("sessions").join(encode_project(project))
    }
}

pub fn encode_project(project: &Path) -> String {
    let text = project.to_string_lossy();
    let path = text.strip_prefix(['/', '\\']).unwrap_or(&text);
    format!("--{}--", path.replace(['/', '\\', ':'], "-"))
}

pub fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match fs::File::open(path) {
        Ok(f) => Ok(serde_json::from_reader(BufReader::new(f))
            .with_context(|| format!("Invalid JSON at {}", path.display()))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}
pub fn read_object(path: &Path) -> Result<Map<String, Value>> {
    read_json(path)
}

// Re-read under the writer lock. Changing a desktop preference must preserve unrelated keys.
pub fn edit_object(
    path: &Path,
    edit: impl FnOnce(&mut Map<String, Value>),
) -> Result<Map<String, Value>> {
    try_edit_object(path, |obj| {
        edit(obj);
        Ok(())
    })
}
pub fn try_edit_object(
    path: &Path,
    edit: impl FnOnce(&mut Map<String, Value>) -> Result<()>,
) -> Result<Map<String, Value>> {
    edit_json(path, edit)
}
pub fn edit_json<T>(path: &Path, edit: impl FnOnce(&mut T) -> Result<()>) -> Result<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    edit_json_from(path, read_json, edit)
}

pub(crate) fn edit_json_from<T: serde::Serialize>(
    path: &Path,
    read: impl FnOnce(&Path) -> Result<T>,
    edit: impl FnOnce(&mut T) -> Result<()>,
) -> Result<T> {
    with_writer_lock(path, || {
        let mut obj = read(path)?;
        edit(&mut obj)?;
        write_json_atomic(path, &obj, None)?;
        Ok(obj)
    })
}

pub(crate) fn with_writer_lock<T>(path: &Path, action: impl FnOnce() -> Result<T>) -> Result<T> {
    let dir = path.parent().context("Settings path has no parent")?;
    fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path.with_extension("native.lock"))?;
    lock.lock()?;
    action()
}

pub(crate) fn write_json_atomic(
    path: &Path,
    value: &impl serde::Serialize,
    permissions: Option<fs::Permissions>,
) -> Result<()> {
    let dir = path.parent().context("Settings path has no parent")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, value)?;
    tmp.write_all(b"\n")?;
    if let Some(mode) = permissions {
        tmp.as_file().set_permissions(mode)?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

pub fn checked_path(root: &Path, candidate: &Path) -> Result<PathBuf> {
    let root = fs::canonicalize(root)?;
    let path = fs::canonicalize(root.join(candidate))?;
    if !path.starts_with(root) {
        bail!("This path is outside the open project");
    }
    Ok(path)
}

pub fn recent_after_open(old: &[PathBuf], current: &Path, fixed: bool) -> Vec<PathBuf> {
    if fixed && old.iter().any(|p| p == current) {
        return old.to_vec();
    }
    let mut paths: Vec<_> = old.iter().filter(|p| *p != current).cloned().collect();
    if fixed {
        paths.push(current.to_owned());
    } else {
        paths.insert(0, current.to_owned());
    }
    paths
}
