//! Match the desktop Git policy: use native Windows Git for drive-mounted workspaces and
//! the selected distribution's Git for workspaces on its Linux filesystem.
use crate::wsl::{Runtime, path};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{OsStr, OsString},
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    process::Command,
    sync::RwLock,
};

#[derive(Clone)]
struct Distro {
    name: String,
    exe: OsString,
    #[cfg(test)]
    mapped_fixture: Option<PathBuf>,
}

// The desktop owns one runtime choice per process. Keep the selected name in memory so
// Git status and Review workers never reread the settings file to spawn a subprocess.
static ACTIVE: RwLock<Option<Distro>> = RwLock::new(None);

pub(crate) fn configure(runtime: Option<&Runtime>) {
    if !crate::wsl::enabled_platform() {
        return;
    }
    let distro = runtime
        .filter(|r| r.mode == "wsl")
        .and_then(|r| r.distro.as_ref())
        .map(|name| Distro {
            name: name.clone(),
            exe: crate::wsl::launcher(),
            #[cfg(test)]
            mapped_fixture: None,
        });
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = distro;
}

pub(crate) struct GitCommand {
    cmd: Command,
    distro: Option<Distro>,
}
impl Deref for GitCommand {
    type Target = Command;
    fn deref(&self) -> &Self::Target {
        &self.cmd
    }
}
impl DerefMut for GitCommand {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.cmd
    }
}
impl GitCommand {
    pub(crate) fn new(root: &Path) -> Result<Self> {
        let named = root.to_str().and_then(path::unc);
        let distro = if named.is_some() || cfg!(test) {
            let snapshot = ACTIVE.read().unwrap_or_else(|e| e.into_inner());
            snapshot
                .as_ref()
                .filter(|_d| {
                    #[cfg(test)]
                    if _d
                        .mapped_fixture
                        .as_ref()
                        .is_some_and(|p| root.starts_with(p))
                    {
                        return true;
                    }
                    named.is_some()
                })
                .cloned()
        } else {
            None
        };
        let mut cmd = if let Some(distro) = &distro {
            let cwd = path::guest(
                &distro.name,
                root.to_str()
                    .context("Unsupported WSL Git workspace path")?,
            )?;
            let mut c = crate::child_process::command(&distro.exe);
            c.args(["-d", &distro.name, "--cd", &cwd, "--exec", "git"]);
            c
        } else {
            let mut c = crate::child_process::command("git");
            c.current_dir(root);
            c
        };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.args(["--no-pager", "--literal-pathspecs", "-c", "color.ui=false"]);
        Ok(Self { cmd, distro })
    }
    pub(crate) fn null_file(&self) -> &'static str {
        if cfg!(windows) && self.distro.is_none() {
            "NUL"
        } else {
            "/dev/null"
        }
    }
    pub(crate) fn absolute_argument(&self, p: &Path) -> Result<OsString> {
        match &self.distro {
            Some(d) => Ok(path::guest(
                &d.name,
                p.to_str().context("Unsupported Git worktree path")?,
            )?
            .into()),
            None => Ok(p.as_os_str().to_owned()),
        }
    }
    pub(crate) fn returned_path(&self, raw: &OsStr) -> Result<PathBuf> {
        let Some(distro) = &self.distro else {
            return Ok(raw.into());
        };
        let linux = raw
            .to_str()
            .context("Unsupported Git worktree path encoding")?;
        ensure!(
            linux.starts_with('/') && !linux.starts_with("//"),
            "Git returned a non-absolute worktree path"
        );
        #[cfg(test)]
        if distro.mapped_fixture.is_some() {
            return Ok(linux.into());
        }
        Ok(path::host(&distro.name, linux).into())
    }
}
#[cfg(test)]
mod tests;
