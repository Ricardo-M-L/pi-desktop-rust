use super::{DownloadState, Downloads, Handler};
use crate::{app::Lang, files::open_in_system};
use eframe::egui::{self, Ui};
use std::path::Path;

fn button(ui: &mut Ui, label: &str) -> bool {
    let response = ui.small_button(label);
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, &response, label);
    response.clicked()
}

fn format_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut value = n as f64 / 1024.;
    let mut units = ["KB", "MB", "GB", "TB"].into_iter();
    let mut unit = units.next().unwrap();
    while value >= 1024. {
        let Some(next) = units.next() else {
            break;
        };
        value /= 1024.;
        unit = next;
    }
    if value >= 100. {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

fn reveal_target(path: &Path, completed: bool) -> anyhow::Result<(&Path, bool)> {
    anyhow::ensure!(path.is_absolute(), "Download path is unavailable");
    if completed && path.is_file() {
        Ok((path, true))
    } else {
        let dir = path
            .parent()
            .filter(|p| p.is_dir())
            .ok_or_else(|| anyhow::anyhow!("Download folder is unavailable"))?;
        Ok((dir, false))
    }
}

fn reveal(path: &Path, completed: bool) -> anyhow::Result<()> {
    let (target, select_file) = reveal_target(path, completed)?;
    open_in_system(target, select_file)
}

impl Downloads {
    pub(crate) fn ui(&mut self, ui: &mut Ui, lang: Lang) {
        ui.horizontal_wrapped(|ui| {
            if button(
                ui,
                lang.t(
                    "Open download folder",
                    "打开下载文件夹",
                    "Открыть папку загрузок",
                ),
            ) {
                let dir = Handler::folder();
                if let Err(e) = std::fs::create_dir_all(&dir)
                    .map_err(anyhow::Error::from)
                    .and_then(|_| open_in_system(&dir, false))
                {
                    self.error = e.to_string();
                } else {
                    ui.close();
                }
            }
            if self
                .items
                .iter()
                .any(|i| i.data.state != DownloadState::Progressing)
                && button(
                    ui,
                    lang.t("Clear finished", "清除已结束的下载", "Очистить завершённые"),
                )
                && let Err(e) = self.clear_finished()
            {
                self.error = e.to_string();
            }
        });
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        if self.items.is_empty() {
            let response = ui.weak(lang.t("No downloads yet", "暂无下载", "Загрузок пока нет"));
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &response, "Empty download history");
            let _ = response;
            return;
        }
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("browser-downloads")
            .max_height(160.)
            .show_rows(ui, row_height, self.items.len(), |ui, visible| {
                for index in visible {
                    let item = &self.items[self.items.len() - index - 1];
                    let d = &item.data;
                    ui.push_id(&d.id, |ui| {
                        ui.horizontal(|ui| {
                            let available = ui.available_width();
                            let width = (available * 0.44).max(20.);
                            let name = ui.add_sized(
                                [width, row_height],
                                egui::Label::new(&d.file_name).truncate(),
                            );
                            #[cfg(feature = "qa-input")]
                            crate::qa_input::target_widget(
                                ui,
                                &name,
                                &format!("Download row {}", d.file_name),
                            );
                            name.on_hover_text(d.save_path.to_string_lossy());
                            let label = match d.state {
                                DownloadState::Progressing if d.via == "aria2" => "aria2",
                                DownloadState::Progressing => {
                                    lang.t("Downloading", "下载中", "Загрузка")
                                }
                                DownloadState::Cancelled => {
                                    lang.t("Cancelled", "已取消", "Отменено")
                                }
                                DownloadState::Failed => lang.t("Failed", "失败", "Ошибка"),
                                DownloadState::Completed => {
                                    lang.t("Completed", "已完成", "Завершено")
                                }
                            };
                            let detail = if d.state == DownloadState::Completed && d.total > 0 {
                                format!("{} · {label}", format_bytes(d.total))
                            } else {
                                label.into()
                            };
                            let status = ui.weak(detail);
                            if let Some(error) = &d.error {
                                status.on_hover_text(error);
                            }
                            if d.state == DownloadState::Progressing {
                                if let Some(cancel) = &item.cancel
                                    && button(ui, lang.t("Cancel", "取消", "Отменить"))
                                {
                                    cancel.cancel();
                                }
                            } else if button(
                                ui,
                                lang.t("Show in folder", "在文件夹中显示", "Показать в папке"),
                            ) && let Err(e) =
                                reveal(&d.save_path, d.state == DownloadState::Completed)
                            {
                                self.error = e.to_string();
                            }
                        })
                    });
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveals_finished_files_and_uses_the_folder_for_missing_or_failed_files() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("sample.bin");
        let missing = temp.path().join("absent.bin");
        std::fs::write(&file, b"test").unwrap();
        assert_eq!(reveal_target(&file, true).unwrap(), (file.as_path(), true));
        assert_eq!(reveal_target(&file, false).unwrap(), (temp.path(), false));
        assert_eq!(reveal_target(&missing, true).unwrap(), (temp.path(), false));
        assert!(reveal_target(Path::new(""), true).is_err());
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1024 * 1024 * 201), "201 MB");
    }
}
