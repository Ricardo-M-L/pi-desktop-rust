use crate::{
    app::Lang,
    terminal::profiles::{self, ShellProfile},
};
use eframe::egui;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};

#[derive(Default)]
pub(crate) struct ProfileMenu {
    agent: PathBuf,
    state: Load,
}

#[derive(Default)]
enum Load {
    #[default]
    Idle,
    Loading(mpsc::Receiver<anyhow::Result<Vec<ShellProfile>>>),
    Ready(Vec<ShellProfile>),
    Error(String),
}

impl ProfileMenu {
    fn load(&mut self, agent: &Path, ctx: &egui::Context) {
        if self.agent != agent {
            self.agent = agent.to_owned();
            self.state = Load::Idle;
        }
        if matches!(self.state, Load::Idle) {
            let (tx, rx) = mpsc::channel();
            let (dir, wake) = (agent.to_owned(), ctx.clone());
            self.state = match std::thread::Builder::new()
                .name("terminal-profiles".into())
                .spawn(move || {
                    let _ = tx.send(profiles::list(&dir));
                    wake.request_repaint();
                }) {
                Ok(_) => Load::Loading(rx),
                Err(error) => Load::Error(error.to_string()),
            };
        }
        if let Load::Loading(rx) = &self.state {
            match rx.try_recv() {
                Ok(Ok(profiles)) => self.state = Load::Ready(profiles),
                Ok(Err(error)) => self.state = Load::Error(error.to_string()),
                Err(mpsc::TryRecvError::Disconnected) => self.state = Load::Idle,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    pub(super) fn button(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        agent: &Path,
        split: bool,
    ) -> (bool, Option<ShellProfile>) {
        let (icon, label) = if split {
            ("◫", lang.t("Split right", "向右分屏", "Разделить"))
        } else {
            ("+", lang.t("New terminal", "新终端", "Новый терминал"))
        };
        let button = ui.small_button(icon).on_hover_text(label);
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(
            ui,
            &button,
            if split {
                "Split terminal right"
            } else {
                "New terminal"
            },
        );
        let mut picked = None;
        let popup = egui::Popup::menu(&button)
            .align(egui::RectAlign::TOP_START)
            .show(|ui| {
                self.load(agent, ui.ctx());
                ui.set_min_width(180.0);
                match &self.state {
                    Load::Ready(items) if items.is_empty() => {
                        ui.label(lang.t("No shells found", "未找到 shell", "Оболочки не найдены"));
                    }
                    Load::Ready(items) => {
                        for profile in items {
                            let text = if profile.pi_default {
                                format!(
                                    "{}   {}",
                                    profile.name,
                                    lang.t("Default", "默认", "По умолчанию")
                                )
                            } else {
                                profile.name.clone()
                            };
                            let row = ui
                                .button(text)
                                .on_hover_text(profile.path.to_string_lossy());
                            #[cfg(feature = "qa-input")]
                            crate::qa_input::target_widget(
                                ui,
                                &row,
                                &format!(
                                    "Terminal {} profile {}",
                                    if split { "split" } else { "new" },
                                    profile.id
                                ),
                            );
                            if row.clicked() {
                                picked = Some(profile.clone());
                                ui.close();
                            }
                        }
                    }
                    Load::Error(message) => {
                        ui.label(message);
                    }
                    Load::Idle | Load::Loading(_) => {
                        ui.spinner();
                    }
                }
            });
        (popup.is_some(), picked)
    }
}
