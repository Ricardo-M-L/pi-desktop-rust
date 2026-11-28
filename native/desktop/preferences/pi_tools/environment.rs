//! Read-only Pi installation, directory and provider information for the Runtime page.
use super::{Settings, limits::label};
use crate::{app::Lang, files::open_in_system, latest::Latest, model_settings, storage::Paths};
use eframe::egui::{self, Ui};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

fn find_pi(path: &OsStr, cwd: &Path, names: &[String], include_cwd: bool) -> Option<PathBuf> {
    let directories = include_cwd
        .then(|| cwd.to_owned())
        .into_iter()
        .chain(env::split_paths(path).map(|part| cwd.join(part)));
    for dir in directories {
        for name in names {
            let file = dir.join(name);
            if file.is_file() {
                #[cfg(unix)]
                if rustix::fs::access(&file, rustix::fs::Access::EXEC_OK).is_err() {
                    continue;
                }
                return Some(file);
            }
        }
    }
    None
}

#[cfg(windows)]
fn pi_names() -> Vec<String> {
    let extensions = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    std::iter::once("pi".to_owned())
        .chain(
            extensions
                .split(';')
                .filter(|ext| ext.starts_with('.') && ext.len() > 1)
                .filter(|ext| !ext.contains(['/', '\\']))
                .map(|ext| format!("pi{ext}")),
        )
        .collect()
}

fn terminal_pi() -> Option<PathBuf> {
    #[cfg(windows)]
    let names = pi_names();
    #[cfg(not(windows))]
    let names = ["pi".to_owned()];
    find_pi(
        &env::var_os("PATH")?,
        &env::current_dir().ok()?,
        &names,
        cfg!(windows),
    )
}

#[derive(Deserialize)]
struct Providers {
    providers: Vec<String>,
}

struct Info {
    binary: Option<PathBuf>,
    providers: Option<Providers>,
}

#[derive(Default)]
pub(super) struct Environment {
    agent: Option<PathBuf>,
    task: Option<Latest<Paths, Info>>,
    result: Option<Info>,
    copied: bool,
    error: Option<String>,
}

impl Environment {
    fn load(&mut self, ctx: &egui::Context, paths: &Paths) {
        if self.agent.as_ref() != Some(&paths.agent) {
            *self = Self::default();
            self.agent = Some(paths.agent.clone());
            let task = Latest::start(ctx, |paths: Paths, cancel| {
                Ok(Info {
                    binary: terminal_pi(),
                    providers: model_settings::request(
                        &paths,
                        &json!({"operation":"environment"}),
                        cancel,
                    )
                    .ok(),
                })
            });
            if let Err(error) = task.submit(paths.clone()) {
                self.error = Some(error.to_string());
            } else {
                self.task = Some(task);
            }
        }
        if let Some(reply) = self.task.as_ref().and_then(Latest::take) {
            self.task = None;
            match reply {
                Ok(info) => self.result = Some(info),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        paths: &Paths,
        project: Option<&Path>,
        doc: &Settings,
        live: Option<&Settings>,
    ) {
        self.load(ui.ctx(), paths);
        ui.heading(label(l, "sectionEnvAuth"));
        let binary = self.result.as_ref().and_then(|info| info.binary.as_deref());
        let loading = l.t("Loading…", "正在加载…", "Загрузка…");
        let mut reveal = None;
        ui.label(label(l, "pathTitle"))
            .on_hover_text(label(l, "pathDesc"));
        if let Some(path) = binary {
            let text = path.to_string_lossy();
            value(ui, "binary", &text);
            ui.horizontal_wrapped(|ui| {
                let caption = if self.copied {
                    l.t("Copied", "已复制", "Скопировано")
                } else {
                    label(l, "pathCopy")
                };
                let copy = ui.small_button(caption);
                model_settings::target(ui, &copy, "Copy terminal Pi path");
                if copy.clicked() {
                    ui.ctx().copy_text(text.into_owned());
                    self.copied = true;
                }
                if reveal_button(ui, l, "terminal Pi") {
                    reveal = Some(path.to_owned());
                }
            });
        } else {
            value(
                ui,
                "binary",
                if self.task.is_some() {
                    loading
                } else {
                    label(l, "pathMissing")
                },
            );
        }
        ui.label(label(l, "agentDir"))
            .on_hover_text(label(l, "agentDirDesc"));
        ui.horizontal_wrapped(|ui| {
            value(ui, "agent", &paths.agent.to_string_lossy());
            if reveal_button(ui, l, "Pi config") {
                reveal = Some(paths.agent.clone());
            }
        });
        ui.label(label(l, "auth"));
        match self
            .result
            .as_ref()
            .and_then(|info| info.providers.as_ref())
        {
            Some(info) if !info.providers.is_empty() => {
                ui.horizontal_wrapped(|ui| {
                    for name in &info.providers {
                        value(ui, "provider", name);
                    }
                });
            }
            Some(_) => value(ui, "auth", label(l, "authNotConfigured")),
            None if self.task.is_some() => value(ui, "auth", loading),
            None => value(
                ui,
                "auth",
                l.t(
                    "Authentication status unavailable",
                    "无法读取认证状态",
                    "Состояние авторизации недоступно",
                ),
            ),
        }
        ui.label(label(l, "sessionDir"));
        let custom = live
            .and_then(|state| state.get("sessionDir"))
            .or_else(|| doc.get("sessionDir"))
            .and_then(Value::as_str)
            .filter(|dir| !dir.is_empty());
        if let Some(raw) = custom {
            let path = session_path(raw, paths);
            ui.horizontal_wrapped(|ui| {
                value(ui, "sessions", &path.to_string_lossy());
                if reveal_button(ui, l, "Pi sessions") {
                    reveal = Some(project.unwrap_or_else(|| Path::new(".")).join(path));
                }
            });
        } else {
            value(ui, "sessions", label(l, "sessionDirDefault"));
        }
        if let Some(path) = reveal {
            self.error = std::path::absolute(path)
                .map_err(anyhow::Error::from)
                .and_then(|path| {
                    open_in_system(&path, true)?;
                    #[cfg(feature = "qa-input")]
                    if std::env::var_os("PI_DESKTOP_QA_INPUT").is_some() {
                        eprintln!("PI_ENVIRONMENT_REVEAL {}", path.display());
                    }
                    Ok(())
                })
                .err()
                .map(|e| e.to_string());
        }
        if let Some(error) = &self.error {
            ui.weak(error);
        }
        ui.separator();
    }
}

fn value(ui: &mut Ui, _kind: &str, text: &str) {
    let response = ui.monospace(text);
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, &response, &format!("Pi environment {_kind} {text}"));
    response.on_hover_text(text);
}

fn reveal_button(ui: &mut Ui, lang: Lang, row: &str) -> bool {
    let response = ui.small_button(label(lang, "reveal"));
    model_settings::target(ui, &response, &format!("Reveal {row}"));
    response.clicked()
}

fn session_path(raw: &str, _paths: &Paths) -> PathBuf {
    #[cfg(windows)]
    if let Some((distro, _)) = _paths.agent.to_str().and_then(crate::wsl::path::unc) {
        if raw.starts_with('/') && !raw.starts_with("//") {
            return crate::wsl::path::host(distro, raw).into();
        }
        if let Some(tail) = raw.strip_prefix("~/")
            && let Some(home) = _paths.agent.parent().and_then(Path::parent)
        {
            return home.join(tail);
        }
    }
    if raw.starts_with("file://")
        && let Ok(url) = url::Url::parse(raw)
        && let Ok(path) = url.to_file_path()
    {
        return path;
    }
    crate::storage::expand(Path::new(raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[cfg(unix)]
    #[test]
    fn reports_the_first_executable_on_path_without_running_it() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        for dir in ["broken", "blocked", "working", "link"] {
            std::fs::create_dir(cwd.join(dir)).unwrap();
        }
        let pi = cwd.join("working/pi");
        std::fs::write(
            &pi,
            format!("#!/bin/sh\ntouch '{}/was-executed'\n", cwd.display()),
        )
        .unwrap();
        std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&pi, cwd.join("link/pi")).unwrap();
        symlink(cwd.join("absent"), cwd.join("broken/pi")).unwrap();
        std::fs::write(cwd.join("blocked/pi"), "").unwrap();
        let path = env::join_paths(["broken", "blocked", "link", "working"]).unwrap();
        assert_eq!(
            find_pi(&path, cwd, &["pi".into()], false),
            Some(cwd.join("link/pi"))
        );
        assert!(!cwd.join("was-executed").exists());
    }

    #[test]
    fn copying_the_displayed_binary_emits_the_exact_path_without_a_system_clipboard() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths {
            agent: temp.path().join("agent"),
            desktop: temp.path().join("profile"),
        };
        let binary = temp.path().join("folder with spaces").join("pi");
        let view = Environment {
            agent: Some(paths.agent.clone()),
            result: Some(Info {
                binary: Some(binary.clone()),
                providers: Some(Providers {
                    providers: vec!["synthetic".into()],
                }),
            }),
            ..Default::default()
        };
        let mut harness = Harness::new_ui_state(
            move |ui, view: &mut Environment| {
                view.show(ui, Lang::En, &paths, None, &Settings::new(), None);
            },
            view,
        );
        harness.get_by_label("Copy terminal Pi path").click();
        harness.step();
        assert!(
            harness.output().platform_output.commands.iter().any(
                |cmd| matches!(cmd, egui::OutputCommand::CopyText(t) if Path::new(t) == binary)
            )
        );
        assert!(harness.state().copied);
    }
}
