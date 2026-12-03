//! The Windows desktop owns the UI and JSONL index; the selected Linux worker owns agent execution.
mod detect;
pub(crate) mod path;
mod settings;
#[cfg(test)]
mod tests;

use crate::storage::{self, Paths};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(crate) use settings::Panel;
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Runtime {
    pub mode: String,
    pub distro: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub home: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub worker_path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub search_path: String,
}
pub(crate) fn enabled_platform() -> bool {
    if cfg!(windows) {
        return true;
    }
    #[cfg(feature = "qa-input")]
    if std::env::var_os("PI_DESKTOP_QA_WSL_EXE").is_some() {
        return true;
    }
    false
}
pub(crate) fn launcher() -> OsString {
    #[cfg(feature = "qa-input")]
    if let Some(test) = std::env::var_os("PI_DESKTOP_QA_WSL_EXE") {
        return test;
    }
    #[cfg(windows)]
    if let Some(windows) = std::env::var_os("SystemRoot") {
        return Path::new(&windows)
            .join("System32/wsl.exe")
            .into_os_string();
    }
    "wsl.exe".into()
}
/// Only enumerate names for terminal tabs. No distribution is started or probed.
#[cfg(any(windows, test))]
pub(crate) fn terminal_distros(exe: &OsStr) -> Vec<String> {
    detect::output(exe, &["-l", "-q"], Duration::from_secs(4))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|name| {
            path::valid_terminal_distro(name)
                && !name.to_ascii_lowercase().starts_with("docker-desktop")
        })
        .map(str::to_owned)
        .collect()
}
#[cfg(all(test, unix))]
#[test]
fn terminal_distro_list_only_identifies_installed_names() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let fake = tmp.path().join("isolated-wsl");
    std::fs::write(
        &fake,
        "#!/bin/sh\n[ \"$#\" = 2 ] && [ \"$1\" = -l ] && [ \"$2\" = -q ] || exit 1\nprintf '%s\\n' 'Ubuntu-24.04' 'docker-desktop-DATA' '本地 QA' '-invalid'\n",
    ).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        terminal_distros(fake.as_os_str()),
        ["Ubuntu-24.04", "本地 QA"]
    );
}
impl Runtime {
    pub(crate) fn local_log(&self, path: &Path) -> PathBuf {
        match (self.distro.as_deref(), path.to_str()) {
            (Some(distro), Some(s)) if s.starts_with('/') => PathBuf::from(host_path(distro, s)),
            _ => path.to_owned(),
        }
    }
    pub(crate) fn host() -> Self {
        Self {
            mode: "host".into(),
            ..Self::default()
        }
    }
    pub(crate) fn configured(map: &Map<String, Value>) -> Result<Option<Self>> {
        if !enabled_platform()
            || map.get("agentRuntime").and_then(|v| v["mode"].as_str()) != Some("wsl")
        {
            return Ok(None);
        }
        let mut c: Self = serde_json::from_value(map["agentRuntime"].clone())?;
        if let Some(cached) = map
            .get("wslEnvCache")
            .and_then(|v| v.get(c.distro.as_deref()?))
        {
            if c.home.is_empty() {
                c.home = cached["home"].as_str().unwrap_or_default().to_owned();
            }
            if c.search_path.is_empty() {
                c.search_path = cached["path"].as_str().unwrap_or_default().to_owned();
            }
        }
        c.distro()?;
        Ok(Some(c))
    }
    pub(crate) fn current(paths: &Paths) -> Result<Option<Self>> {
        if !enabled_platform() {
            return Ok(None);
        }
        Self::configured(&storage::read_object(&paths.config())?)
    }
    fn distro(&self) -> Result<&str> {
        self.distro
            .as_deref()
            .filter(|d| path::valid_distro(d))
            .context("Select a valid WSL distribution")
    }
    fn bundled(&self) -> Result<(String, String)> {
        let Some(parent) = std::env::current_exe()?.parent().map(Path::to_owned) else {
            return Ok(Default::default());
        };
        let file = parent.join("pi-runtime-linux-x64");
        if file.is_file() {
            let receipt: Value = serde_json::from_reader(std::fs::File::open(
                parent.join("pi-runtime-linux-x64.wsl.json"),
            )?)?;
            let hash = receipt["worker_sha256"]
                .as_str()
                .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                .context("Invalid bundled Linux worker checksum")?;
            Ok((
                path::guest(
                    self.distro()?,
                    file.to_str().context("Unsupported worker path encoding")?,
                )?,
                hash.to_owned(),
            ))
        } else {
            Ok(Default::default())
        }
    }
    pub(crate) fn agent(&self) -> Result<PathBuf> {
        let distro = self.distro()?;
        let home = if self.home.is_empty() {
            detect::output(
                &launcher(),
                &["-d", distro, "--exec", "printenv", "HOME"],
                Duration::from_secs(6),
            )?
        } else {
            self.home.clone()
        };
        ensure!(
            home.starts_with('/') && !home.contains(['\n', '\r', '\0']),
            "Invalid WSL home directory"
        );
        Ok(PathBuf::from(host_path(
            distro,
            &format!("{}/.pi/agent", home.trim_end_matches('/')),
        )))
    }
    pub(crate) fn attachment_path(&self, file: &Path) -> Result<PathBuf> {
        let text = file.to_str().context("Invalid attachment path encoding")?;
        if file.is_absolute()
            || text.starts_with(['/', char::from(92)])
            || text.as_bytes().get(1) == Some(&b':')
        {
            Ok(path::guest(self.distro()?, text)?.into())
        } else {
            Ok(text.replace(char::from(92), "/").into())
        }
    }
    fn arguments(&self, project: &Path, agent: &Path, tail: &[String]) -> Result<Vec<String>> {
        let distro = self.distro()?;
        let convert =
            |p: &Path| path::guest(distro, p.to_str().context("Unsupported WSL path encoding")?);
        ensure!(
            self.worker_path.is_empty()
                || self.worker_path.starts_with('/')
                || self.worker_path.starts_with("~/"),
            "Specify an absolute Linux worker path"
        );
        let (bundled, checksum) = if self.worker_path.is_empty() {
            self.bundled()?
        } else {
            Default::default()
        };
        let mut args = vec![
            "-d".into(),
            distro.into(),
            "--exec".into(),
            "sh".into(),
            "-c".into(),
            LAUNCH.into(),
            "pi-desktop".into(),
            convert(project)?,
            convert(agent)?,
            self.worker_path.clone(),
            bundled,
            checksum,
            self.search_path.clone(),
        ];
        args.extend_from_slice(tail);
        Ok(args)
    }
    pub(crate) fn command(&self, project: &Path, agent: &Path, args: &[String]) -> Result<Command> {
        let mut cmd = crate::child_process::command(launcher());
        cmd.args(self.arguments(project, agent, args)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        Ok(cmd)
    }
    pub(crate) fn rpc_command(
        &self,
        paths: &Paths,
        root: &Path,
        file: Option<&Path>,
    ) -> Result<Command> {
        let distro = self.distro()?;
        let dir = paths.sessions(root);
        let mut args = vec![
            "--mode".into(),
            "rpc".into(),
            "--session-dir".into(),
            path::guest(distro, dir.to_str().context("Invalid session directory")?)?,
        ];
        if let Some(p) = file {
            args.extend([
                "--session".into(),
                path::guest(distro, p.to_str().context("Invalid session file")?)?,
            ]);
        }
        self.command(root, &paths.agent, &args)
    }
    pub(crate) fn incoming(&self, v: &mut Value) {
        let Some(d) = self.distro.as_deref() else {
            return;
        };
        let extension_state = v["command"] == "desktop_extension_state";
        let data = if v["type"] == "response" {
            &mut v["data"]
        } else {
            v
        };
        if let Some(obj) = data.as_object_mut() {
            let map_file = |val: &mut Value| {
                if let Some(s) = val.as_str().filter(|s| s.starts_with('/')) {
                    *val = Value::String(host_path(d, s));
                }
            };
            if extension_state {
                for key in ["extensions", "errors"] {
                    for row in obj.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
                        for field in ["path", "resolvedPath"] {
                            if let Some(path) = row.get_mut(field) { map_file(path); }
                        }
                    }
                }
            }
            for field in ["sessionFile", "sessionPath", "cwd", "systemSource"] {
                if let Some(val) = obj.get_mut(field) {
                    map_file(val);
                }
            }
            for field in ["agentFiles", "appendSources"] {
                if let Some(values) = obj.get_mut(field).and_then(Value::as_array_mut) {
                    values.iter_mut().for_each(map_file);
                }
            }
            let map_resources = |rows: &mut Value| {
                for row in rows.as_array_mut().into_iter().flatten() {
                    for field in ["filePath", "baseDir"] {
                        if let Some(path) = row.get_mut(field) {
                            map_file(path);
                        }
                    }
                    if let Some(info) = row.get_mut("sourceInfo") {
                        for field in ["path", "baseDir"] {
                            if let Some(path) = info.get_mut(field) {
                                map_file(path);
                            }
                        }
                    }
                }
            };
            for field in ["skills", "prompts"] {
                let Some(resources) = obj.get_mut(field) else {
                    continue;
                };
                if resources.is_array() {
                    map_resources(resources);
                } else {
                    for bucket in [field, "disabled", "shadowed"] {
                        if let Some(rows) = resources.get_mut(bucket) {
                            map_resources(rows);
                        }
                    }
                }
            }
        }
    }
    pub(crate) fn outgoing(&self, v: &mut Value) -> Result<()> {
        let distro = self.distro()?;
        if let Some(o) = v.as_object_mut() {
            for field in ["sessionPath", "sessionFile", "parentSession", "dataDir"] {
                if let Some(value) = o.get_mut(field)
                    && let Some(s) = value.as_str()
                {
                    *value = Value::String(path::guest(distro, s)?);
                }
            }
        }
        Ok(())
    }
}
// Arguments are passed separately to sh. No user path or distribution name is parsed as shell code.
const LAUNCH: &str = r#"cd "$1" || exit 1
export PI_CODING_AGENT_DIR="$2"
worker=$3
bundled=$4
checksum=$5
if [ -n "$6" ]; then export PATH="$6"; fi
shift 6
case "$worker" in '~/'*) worker="$HOME/${worker#??}";; esac
if [ -z "$worker" ]; then
  if [ -n "$bundled" ]; then
    cache="$HOME/.cache/pi-desktop/runtime/$checksum"
    worker="$cache/pi-runtime"
    if [ ! -x "$worker" ]; then
      umask 077
      mkdir -p "$cache" || exit 1
      tmp=$(mktemp "$cache/.pi-runtime.XXXXXX") || exit 1
      trap 'rm -f "$tmp"' EXIT
      cp "$bundled" "$tmp" || exit 1
      actual=$(sha256sum < "$tmp") || exit 1
      if [ "${actual%% *}" != "$checksum" ]; then echo 'Bundled Linux worker checksum mismatch' >&2; exit 1; fi
      chmod 700 "$tmp" && mv -f "$tmp" "$worker" || exit 1
      trap - EXIT
    fi
  elif command -v pi-runtime >/dev/null 2>&1; then worker=$(command -v pi-runtime)
  else worker="$HOME/.local/bin/pi-runtime"; fi
fi
if [ ! -x "$worker" ]; then printf '%s\n' 'Matching Linux pi-runtime is unavailable. Choose its Linux path in Runtime settings.' >&2; exit 127; fi
exec "$worker" "$@""#;
fn host_path(distro: &str, p: &str) -> String {
    #[cfg(feature = "qa-input")]
    if !cfg!(windows) && std::env::var_os("PI_DESKTOP_QA_WSL_EXE").is_some() {
        return p.to_owned();
    }
    path::host(distro, p)
}
#[derive(Clone)]
struct Probe {
    home: String,
    search_path: String,
    arch: String,
    git: String,
    version: String,
}
fn probe(exe: &OsStr, r: &Runtime) -> Result<Probe> {
    let d = r.distro()?;
    let timeout = Duration::from_secs(12);
    // Take PATH from the user's shell just once, before choosing the executable. Rc output
    // belongs to the shell, so only the marked records are used as runtime configuration.
    let capture = r#"emit='printf "\nPI_WSL_ENV\n%s\n%s\n" "$HOME" "$PATH"; uname -m; command -v git || true; printf "\nPI_WSL_END\n"'
s=${SHELL:-/bin/sh}
for flag in -ilc -lc -c; do
  if command -v timeout >/dev/null 2>&1; then data=$(timeout -k 1 4 "$s" "$flag" "$emit" </dev/null 2>/dev/null)
  else data=$("$s" "$flag" "$emit" </dev/null 2>/dev/null); fi
  case "$data" in *PI_WSL_END*) printf '%s\n' "$data"; exit 0;; esac
done
exec sh -c "$emit""#;
    let s = detect::output(
        exe,
        &["-d", d, "--exec", "sh", "-c", capture],
        Duration::from_secs(20),
    )?;
    let mut rows = s.lines().skip_while(|l| *l != "PI_WSL_ENV").skip(1);
    let home = rows
        .next()
        .filter(|p| p.starts_with('/'))
        .context("WSL home unavailable")?
        .to_owned();
    let search_path = rows
        .next()
        .filter(|p| !p.is_empty())
        .context("WSL PATH unavailable")?
        .to_owned();
    let arch = rows
        .next()
        .context("WSL architecture unavailable")?
        .to_owned();
    let git = rows.next().unwrap_or_default().to_owned();
    let runtime = Runtime {
        search_path: search_path.clone(),
        ..r.clone()
    };
    let call = |args: &[String], input: Option<&[u8]>| -> Result<String> {
        let base = runtime.arguments(
            Path::new(&home),
            Path::new(&format!("{home}/.pi/agent")),
            args,
        )?;
        let refs = base.iter().map(String::as_str).collect::<Vec<_>>();
        detect::output_with_input(exe, &refs, timeout, input)
    };
    let version = call(&["--version".into()], None)?;
    let valid: Value = serde_json::from_str(&call(
        &["--desktop-model-settings".into()],
        Some(br#"{"operation":"validate","content":"{\"providers\":{}}"}"#),
    )?)?;
    ensure!(
        valid["valid"] == true,
        "Selected worker lacks the native desktop protocol"
    );
    Ok(Probe {
        home,
        search_path,
        arch,
        git,
        version,
    })
}
