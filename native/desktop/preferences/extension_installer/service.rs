use crate::{
    adapters::{Adapter, Catalog},
    storage::{self, Paths},
    wsl,
};
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) fn source(adapter: &Adapter) -> Option<&str> {
    if adapter.data["kind"] == "desktop" || adapter.data["tier"] == "none" {
        return None;
    }
    adapter.data["install"]["source"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn installed_path(base: &Path, value: &str, runtime: Option<&wsl::Runtime>) -> Option<PathBuf> {
    let host = match runtime.and_then(|rt| rt.distro.as_deref()) {
        Some(distro) if value.starts_with('/') => PathBuf::from(wsl::path::host(distro, value)),
        _ => storage::expand(Path::new(value)),
    };
    base.join(host).canonicalize().ok()
}

pub(super) fn command(
    runtime: Option<&wsl::Runtime>,
    cwd: &Path,
    agent: &Path,
    args: &[String],
) -> Result<Command> {
    if let Some(rt) = runtime {
        rt.command(cwd, agent, args)
    } else {
        let mut cmd = Command::new(crate::rpc::runtime_path()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.args(args)
            .current_dir(cwd)
            .env("PI_CODING_AGENT_DIR", agent)
            .env("NO_COLOR", "1");
        Ok(cmd)
    }
}

pub(super) fn install(paths: &Paths, project: Option<&Path>, local: bool, id: &str) -> Result<()> {
    ensure!(
        !local || project.is_some(),
        "Open a project before installing a project extension"
    );
    let base = paths
        .agent
        .parent()
        .unwrap_or(&paths.agent)
        .join("desktop/adapters");
    let catalog = Catalog::load(&base, project);
    let source = catalog
        .items
        .iter()
        .find(|a| a.id() == id)
        .and_then(source)
        .context("The extension no longer has an installation source")?;
    ensure!(
        !source.starts_with('-') && !source.contains('\0'),
        "Invalid package source"
    );
    let runtime = wsl::Runtime::current(paths)?;
    let fallback;
    let cwd = match project {
        Some(project) => project,
        None if runtime.is_some() => {
            std::fs::create_dir_all(&paths.agent)?;
            paths.agent.as_path()
        }
        None => {
            fallback = std::env::current_dir()?;
            &fallback
        }
    };
    let settings_root = if local {
        cwd.join(".pi")
    } else {
        paths.agent.clone()
    };
    let settings = settings_root.join("settings.json");
    storage::read_object(&settings)?;
    let mut args = vec!["install".to_owned()];
    if local {
        // Upstream trusts this one explicit project package write, without changing saved project trust.
        args.extend(["-l".into(), "--approve".into()]);
    } else {
        args.push("--no-approve".into());
    }
    let is_host_absolute = Path::new(source).is_absolute() || source.starts_with('/');
    let argument = if let Some(rt) = runtime.as_ref().filter(|_| is_host_absolute) {
        rt.attachment_path(Path::new(source))?
            .to_string_lossy()
            .into_owned()
    } else {
        source.to_owned()
    };
    args.push(argument.clone());
    let mut cmd = command(runtime.as_ref(), cwd, &paths.agent, &args)?;
    let output = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .context("Cannot start the Pi package manager")?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let message = detail.trim();
        anyhow::bail!(
            "{}",
            if message.is_empty() {
                format!("Pi installer exited with {}", output.status)
            } else {
                message.into()
            }
        );
    }
    let local_path = installed_path(cwd, source, runtime.as_ref());
    let persisted = storage::read_object(&settings)?;
    ensure!(
        persisted
            .get("packages")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .any(|entry| {
                let Some(saved) = entry.as_str().or_else(|| entry["source"].as_str()) else {
                    return false;
                };
                saved == argument
                    || local_path.as_ref().is_some_and(|expected| {
                        installed_path(&settings_root, saved, runtime.as_ref()).as_ref()
                            == Some(expected)
                    })
            }),
        "Pi did not save the extension in {}",
        settings.display()
    );
    Ok(())
}
