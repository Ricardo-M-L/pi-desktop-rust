use super::*;
use crate::{app::App, latest::Latest, model_settings::target};
use eframe::egui;
enum Request {
    List,
    Probe(Runtime),
}
enum Answer {
    Listed(Vec<detect::Distro>),
    Probed(Runtime, Probe),
}
#[derive(Default)]
pub(crate) struct Panel {
    pub(crate) host_agent: PathBuf,
    worker: Option<Latest<Request, Answer>>,
    distros: Option<Vec<detect::Distro>>,
    draft: Option<Runtime>,
    probe: Option<(Runtime, Probe)>,
    busy: bool,
    notice: String,
}
impl App {
    pub(crate) fn runtime_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let l = self.lang;
        let state = &mut self.preferences.runtime;
        let worker = state.worker.get_or_insert_with(|| {
            Latest::start(ctx, |r, _| match r {
                Request::List => detect::list(&launcher()).map(Answer::Listed),
                Request::Probe(r) => probe(&launcher(), &r).map(|p| Answer::Probed(r, p)),
            })
        });
        if let Some(response) = worker.take() {
            state.busy = false;
            match response {
                Ok(Answer::Listed(rows)) => {
                    state.distros = Some(rows);
                    state.notice.clear();
                }
                Ok(Answer::Probed(r, p)) => {
                    state.probe = Some((r, p));
                    state.notice.clear();
                }
                Err(e) => state.notice = e.to_string(),
            }
        }
        let draft = state.draft.get_or_insert_with(|| {
            Runtime::configured(&self.config)
                .ok()
                .flatten()
                .unwrap_or_else(|| Runtime {
                    mode: "host".into(),
                    ..Default::default()
                })
        });
        let mut request = None;
        ui.horizontal(|ui| {
            let h = ui.selectable_value(
                &mut draft.mode,
                "host".into(),
                l.t("Windows host", "Windows 主机", "Windows"),
            );
            target(ui, &h, "Runtime host");
            let w = ui.selectable_value(&mut draft.mode, "wsl".into(), "WSL");
            target(ui, &w, "Runtime WSL");
        });
        if draft.mode == "wsl" {
            if state.distros.is_none() && !state.busy && state.notice.is_empty() {
                request = Some(Request::List);
            }
            if ui
                .button(l.t(
                    "Refresh distributions",
                    "刷新发行版",
                    "Обновить дистрибутивы",
                ))
                .clicked()
            {
                request = Some(Request::List);
            }
            if let Some(rows) = &state.distros {
                if !rows.iter().any(|r| Some(&r.name) == draft.distro.as_ref()) {
                    draft.distro = rows
                        .iter()
                        .find(|d| d.default)
                        .or_else(|| rows.first())
                        .map(|d| d.name.clone());
                }
                let comb = egui::ComboBox::from_id_salt("wsl-distros")
                    .selected_text(draft.distro.as_deref().unwrap_or("—"))
                    .show_ui(ui, |ui| {
                        for d in rows {
                            let label = match (d.default, d.version) {
                                (true, _) => format!(
                                    "{} ({})",
                                    d.name,
                                    l.t("default", "默认", "по умолчанию")
                                ),
                                (_, Some(v)) => format!("{} (WSL {v})", d.name),
                                _ => d.name.clone(),
                            };
                            let button =
                                ui.selectable_value(&mut draft.distro, Some(d.name.clone()), label);
                            target(ui, &button, &format!("Runtime distro {}", d.name));
                        }
                    });
                target(ui, &comb.response, "Runtime distribution");
                if rows.is_empty() {
                    ui.weak(l.t(
                        "No WSL distributions are installed",
                        "未安装 WSL 发行版",
                        "Нет установленных дистрибутивов WSL",
                    ));
                }
            }
            let label = ui.label(l.t(
                "Linux worker path (optional)",
                "Linux 工作进程路径（可选）",
                "Путь к Linux-воркеру (необязательно)",
            ));
            let edit = ui
                .text_edit_singleline(&mut draft.worker_path)
                .labelled_by(label.id);
            target(ui, &edit, "Runtime Linux worker");
            let b = ui.add_enabled(
                draft.distro.is_some() && !state.busy,
                egui::Button::new(l.t("Check distribution", "检查发行版", "Проверить дистрибутив")),
            );
            target(ui, &b, "Runtime probe");
            if b.clicked() {
                request = Some(Request::Probe(draft.clone()));
            }
        }
        let verified = state
            .probe
            .as_ref()
            .filter(|(r, _)| r.distro == draft.distro && r.worker_path == draft.worker_path);
        if draft.mode == "wsl"
            && let Some((_, p)) = verified
        {
            ui.monospace(format!(
                "{} · {}\n{}\nGit: {}",
                p.arch,
                p.version,
                p.home,
                if p.git.is_empty() { "—" } else { &p.git }
            ));
        }
        let mut apply = None;
        ui.horizontal(|ui| {
            let save = ui.add_enabled(
                !state.busy && (draft.mode == "host" || verified.is_some()),
                egui::Button::new(l.t("Apply runtime", "应用运行环境", "Применить среду")),
            );
            target(ui, &save, "Runtime apply");
            if save.clicked() {
                let mut r = draft.clone();
                if r.mode == "host" {
                    r = Runtime {
                        mode: "host".into(),
                        ..Default::default()
                    };
                } else if let Some((_, p)) = verified {
                    r.home = p.home.clone();
                    r.search_path = p.search_path.clone();
                }
                apply = Some(r);
            }
        });
        if state.busy {
            ui.spinner();
        }
        if !state.notice.is_empty() {
            ui.label(&state.notice);
        }
        #[cfg(feature = "qa-input")]
        if ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-runtime-status"))) == Some(true)
        {
            eprintln!(
                "PI_RUNTIME {}",
                serde_json::json!({"draft":draft.mode,"distro":draft.distro,"verified":verified.is_some(),"notice":state.notice, "busy":state.busy, "sessionsBusy": self.chats.iter().any(|c| c.busy)})
            );
        }
        if let Some(req) = request {
            match worker.submit(req) {
                Ok(()) => {
                    state.probe = None;
                    state.busy = true;
                    state.notice.clear();
                }
                Err(e) => state.notice = e.to_string(),
            }
        }
        if let Some(r) = apply {
            match self.apply_runtime(r) {
                Ok(()) => {
                    self.preferences.runtime.notice = l
                        .t("Runtime saved", "已保存运行环境", "Среда сохранена")
                        .into()
                }
                Err(e) => self.preferences.runtime.notice = e.to_string(),
            }
        }
    }
}
