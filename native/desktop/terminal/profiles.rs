//! Interactive shell profiles from Pi's global settings and the host operating system.
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    fs,
    io::BufReader,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShellProfile {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub args: Vec<OsString>,
    pub kind: &'static str,
    pub pi_default: bool,
}

impl ShellProfile {
    fn local(path: PathBuf, windows: bool, pi_default: bool) -> Self {
        let full = path.to_string_lossy();
        let base = full.rsplit(['/', '\\']).next().unwrap_or_default();
        let lower = base.to_ascii_lowercase();
        let binary = lower.strip_suffix(".exe").unwrap_or(&lower);
        let (kind, name, args): (_, _, &[&str]) = match binary {
            "bash" if windows => {
                let git = full
                    .split(['/', '\\'])
                    .any(|part| part.eq_ignore_ascii_case("git"));
                (
                    "bash",
                    if git { "Git Bash" } else { "bash" },
                    &["--login", "-i"],
                )
            }
            "bash" => ("bash", "bash", &["-l"]),
            "zsh" => ("zsh", "zsh", &["-l"]),
            "fish" => ("fish", "fish", &["-l"]),
            "sh" | "dash" => ("sh", "sh", &["-l"]),
            "pwsh" => ("pwsh", "PowerShell 7", &["-NoLogo"]),
            "powershell" => ("powershell", "Windows PowerShell", &["-NoLogo"]),
            "cmd" => ("cmd", "Command Prompt", &[]),
            "wsl" => ("wsl", base, &[]),
            _ => ("other", base, &[]),
        };
        Self {
            id: format!("{kind}:{full}"),
            name: name.to_owned(),
            kind,
            path,
            args: args.iter().map(OsString::from).collect(),
            pi_default,
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(path: OsString) -> Self {
        let mut profile = Self::local(path.into(), cfg!(windows), false);
        profile.args.clear();
        profile
    }
}

fn configured_shell(agent_dir: &Path) -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Settings {
        #[serde(rename = "shellPath")]
        shell_path: Option<String>,
    }
    let path = agent_dir.join("settings.json");
    if !path.is_file() {
        return None;
    }
    let settings: Settings =
        serde_json::from_reader(BufReader::new(fs::File::open(path).ok()?)).ok()?;
    settings
        .shell_path
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn on_path(exe: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(exe))
        .find(|file| {
            let Ok(meta) = file.metadata() else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                meta.is_file() && meta.permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            meta.is_file()
        })
}

fn pi_candidate(
    custom: Option<PathBuf>,
    installed: impl IntoIterator<Item = PathBuf>,
    search_path: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    // A stale explicit setting suppresses Pi's automatic default. The menu may still
    // supply a usable first entry. Keep that entry's pi_default flag false.
    custom.or_else(|| {
        installed
            .into_iter()
            .find(|p| p.is_absolute() && p.is_file())
            .or_else(search_path)
    })
}

#[derive(Default)]
struct Menu {
    windows: bool,
    seen: HashSet<PathBuf>,
    profiles: Vec<ShellProfile>,
}

impl Menu {
    fn add(&mut self, path: Option<PathBuf>, pi_default: bool) {
        let Some(path) = path.filter(|p| p.is_absolute() && p.is_file()) else {
            return;
        };
        let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let key = if self.windows {
            PathBuf::from(real.to_string_lossy().to_lowercase())
        } else {
            real
        };
        if self.seen.insert(key) {
            self.profiles
                .push(ShellProfile::local(path, self.windows, pi_default));
        }
    }

    #[cfg(any(unix, test))]
    fn unix_shells(&mut self, contents: &str, fallback: &[&str]) {
        for shell in contents
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with('/'))
        {
            let path = Path::new(shell);
            if matches!(
                path.file_name().and_then(OsStr::to_str),
                Some("bash" | "zsh" | "fish")
            ) {
                self.add(Some(path.to_owned()), false);
            }
        }
        for shell in fallback {
            self.add(Some(PathBuf::from(shell)), false);
        }
    }

    #[cfg(any(windows, test))]
    fn windows_shells(
        &mut self,
        root: &Path,
        pwsh: Option<PathBuf>,
        comspec: Option<PathBuf>,
        all: bool,
        distros: impl FnOnce(&OsStr) -> Vec<String>,
    ) {
        self.add(pwsh, false);
        let system = root.join("System32");
        self.add(
            Some(
                system
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe"),
            ),
            false,
        );
        self.add(
            Some(comspec.unwrap_or_else(|| system.join("cmd.exe"))),
            false,
        );
        let wsl = system.join("wsl.exe");
        if all && wsl.is_absolute() && wsl.is_file() {
            for distro in distros(wsl.as_os_str()) {
                self.profiles.push(ShellProfile {
                    id: format!("wsl:{distro}"),
                    name: format!("WSL · {distro}"),
                    path: wsl.clone(),
                    args: vec!["-d".into(), distro.into(), "--cd".into(), "~".into()],
                    kind: "wsl",
                    pi_default: false,
                });
            }
        }
    }
}

fn detect(agent_dir: &Path, all: bool) -> Vec<ShellProfile> {
    let custom = configured_shell(agent_dir);
    #[cfg(windows)]
    let pi = pi_candidate(
        custom,
        ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(env::var_os)
            .map(|root| PathBuf::from(root).join("Git").join("bin").join("bash.exe")),
        || on_path("bash.exe"),
    );
    #[cfg(not(windows))]
    let pi = pi_candidate(custom, [PathBuf::from("/bin/bash")], || on_path("bash"));
    // Pi falls back to the bare command "sh" if no bash exists. The Electron profile
    // menu accepts existing paths. Its Unix fallback list below includes /bin/sh.
    let mut menu = Menu {
        windows: cfg!(windows),
        ..Menu::default()
    };
    menu.add(pi, true);
    if all || menu.profiles.is_empty() {
        #[cfg(windows)]
        {
            let root = env::var_os("SystemRoot")
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| r"C:\Windows".into());
            menu.windows_shells(
                Path::new(&root),
                on_path("pwsh.exe"),
                env::var_os("ComSpec")
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from),
                all,
                crate::wsl::terminal_distros,
            );
        }
        #[cfg(not(windows))]
        {
            menu.add(env::var_os("SHELL").map(PathBuf::from), false);
            if all || menu.profiles.is_empty() {
                let shells = fs::read_to_string("/etc/shells").unwrap_or_default();
                menu.unix_shells(
                    &shells,
                    &["/bin/bash", "/bin/zsh", "/usr/bin/fish", "/bin/sh"],
                );
            }
        }
    }
    menu.profiles
}

pub(crate) fn default_profile(agent_dir: &Path) -> Result<ShellProfile> {
    detect(agent_dir, false)
        .into_iter()
        .next()
        .context("No terminal shell found")
}

pub(crate) fn list(agent_dir: &Path) -> Result<Vec<ShellProfile>> {
    Ok(detect(agent_dir, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(root: &Path, path: &str) -> PathBuf {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        path
    }

    #[test]
    fn reads_only_global_shell_path_without_creating_settings() {
        let temp = tempfile::tempdir().unwrap();
        let agent = temp.path().join("agent");
        let global = agent.join("settings.json");
        let project = temp.path().join("project");
        let workspace = file(&project, ".pi/settings.json");
        fs::write(workspace, r#"{"shellPath":"workspace-shell"}"#).unwrap();
        assert_eq!(configured_shell(&agent), None);
        assert!(!agent.exists());
        fs::create_dir(&agent).unwrap();
        for raw in ["{", "[]", r#"{"shellPath":42}"#, r#"{"shellPath":""}"#] {
            fs::write(&global, raw).unwrap();
            assert_eq!(configured_shell(&agent), None);
        }
        let custom = file(temp.path(), "my shells/own-shell");
        let payload = serde_json::json!({"shellPath": custom,"unrelated":{"shellPath":"ignored"}});
        fs::write(&global, payload.to_string()).unwrap();
        let first = default_profile(&agent).unwrap();
        assert_eq!(first.path, custom);
        assert_eq!(first.name, "own-shell");
        assert!(first.pi_default && first.args.is_empty());
        assert_eq!(fs::read_to_string(global).unwrap(), payload.to_string());
    }

    #[test]
    fn missing_explicit_shell_does_not_mark_the_next_profile_as_pi_default() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing");
        let bash = file(temp.path(), "bash");
        let alternative = file(temp.path(), "zsh");
        let shell = pi_candidate(Some(missing), [bash.clone()], || {
            panic!("unexpected PATH lookup")
        });
        let mut menu = Menu::default();
        menu.add(shell, true);
        menu.add(Some(alternative.clone()), false);
        assert_eq!(menu.profiles[0].path, alternative);
        assert!(!menu.profiles[0].pi_default);
        assert_eq!(
            pi_candidate(None, [bash.clone()], || panic!("unexpected PATH lookup")),
            Some(bash.clone())
        );
        assert_eq!(
            pi_candidate(None, [temp.path().join("missing")], || Some(bash.clone())),
            Some(bash)
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_orders_pi_user_allowed_login_shells_and_fallbacks_once_per_real_binary() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let bash = file(root, "usr/bin/bash");
        let fish = file(root, "opt/bin/fish");
        let zsh = file(root, "usr/bin/zsh");
        let sh = file(root, "usr/bin/sh");
        let restricted = file(root, "usr/bin/git-shell");
        let alias = root.join("bin/bash");
        fs::create_dir(alias.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&bash, &alias).unwrap();
        let mut menu = Menu::default();
        menu.add(Some(alias.clone()), true);
        menu.add(Some(fish.clone()), false);
        let etc = [bash, restricted, zsh.clone(), fish.clone()]
            .map(|p| p.display().to_string())
            .join("\n");
        menu.unix_shells(&etc, &[sh.to_str().unwrap()]);
        assert_eq!(
            menu.profiles
                .iter()
                .map(|p| (&p.path, p.pi_default))
                .collect::<Vec<_>>(),
            [(&alias, true), (&fish, false), (&zsh, false), (&sh, false)]
        );
        assert!(menu.profiles.iter().all(|p| p.args == ["-l"]));
    }

    #[test]
    fn windows_profiles_order_arguments_and_deferred_distribution_enumeration() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let bash = file(root, "Program Files/Git/bin/bash.exe");
        let pwsh = file(root, "Program Files/PowerShell/7/pwsh.exe");
        file(root, "System32/WindowsPowerShell/v1.0/powershell.exe");
        file(root, "System32/cmd.exe");
        let wsl = file(root, "System32/wsl.exe");
        let mut menu = Menu {
            windows: true,
            ..Menu::default()
        };
        menu.add(Some(bash), true);
        menu.windows_shells(root, Some(pwsh.clone()), None, true, |exe| {
            assert_eq!(exe, wsl.as_os_str());
            vec!["Ubuntu-24.04".into(), "本地 QA".into()]
        });
        let names = menu
            .profiles
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "Git Bash",
                "PowerShell 7",
                "Windows PowerShell",
                "Command Prompt",
                "WSL · Ubuntu-24.04",
                "WSL · 本地 QA"
            ]
        );
        let rows = &menu.profiles;
        assert!(rows[0].pi_default && rows[1..].iter().all(|s| !s.pi_default));
        assert_eq!(rows[0].args, ["--login", "-i"]);
        assert_eq!(rows[1].args, ["-NoLogo"]);
        assert_eq!(rows[2].args, ["-NoLogo"]);
        assert!(rows[3].args.is_empty());
        assert_eq!(rows[5].args, ["-d", "本地 QA", "--cd", "~"]);
        assert_eq!(rows[5].id, "wsl:本地 QA");

        let mut quick = Menu {
            windows: true,
            ..Menu::default()
        };
        quick.windows_shells(root, Some(pwsh.clone()), None, false, |_| {
            panic!("default queried WSL")
        });
        assert_eq!(quick.profiles[0].path, pwsh);
    }
}
