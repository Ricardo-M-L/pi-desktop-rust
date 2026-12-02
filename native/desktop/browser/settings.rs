use super::Browser;
use crate::{app::App, browser_downloads::aria, ui::attempt};
use anyhow::Result;
use eframe::egui::{self, Ui};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};

type Probe = Result<Option<(PathBuf, Option<String>)>, String>;
#[derive(Default)]
pub(super) struct Settings {
    probed: Option<String>,
    receiver: Option<mpsc::Receiver<Probe>>,
    result: Option<Probe>,
    confirm_clear: bool,
    clear_requested: bool,
    clear_notice: Option<Result<(), String>>,
}
impl Settings {
    fn poll(&mut self, ctx: &egui::Context, path: &str) {
        if self.probed.as_deref() != Some(path) {
            self.probed = Some(path.to_owned());
            self.result = None;
            let (tx, rx) = mpsc::channel();
            self.receiver = Some(rx);
            let path = path.to_owned();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result = aria::status(&path).map_err(|e| e.to_string());
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        }
        if let Some(rx) = &self.receiver {
            match rx.try_recv() {
                Ok(result) => {
                    self.result = Some(result);
                    self.receiver = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.result = Some(Err("Downloader check stopped".into()));
                    self.receiver = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
}
#[cfg(feature = "qa-input")]
fn target(ui: &Ui, r: &egui::Response, label: &str) {
    crate::qa_input::target_widget(ui, r, label);
}

impl App {
    pub(crate) fn browser_preferences(&mut self, ui: &mut Ui) {
        let lang = self.lang;
        ui.separator();
        ui.strong(lang.t("Browser settings", "浏览器设置", "Настройки браузера"));
        let mut change = None;
        let mut choose_executable = false;
        for (key, label, default, choices) in [
            (
                "browserSearchEngine",
                lang.t("Search engine", "搜索引擎", "Поисковая система"),
                "bing",
                &[
                    ("bing", "Bing"),
                    ("google", "Google"),
                    ("duckduckgo", "DuckDuckGo"),
                    ("baidu", "Baidu"),
                ][..],
            ),
            (
                "browserDownloader",
                lang.t("Downloader", "下载器", "Загрузчик"),
                "auto",
                &[
                    (
                        "auto",
                        lang.t(
                            "Automatic (aria2 when available)",
                            "自动（优先 aria2）",
                            "Авто (aria2 при наличии)",
                        ),
                    ),
                    (
                        "electron",
                        lang.t("Built-in browser", "内置浏览器", "Встроенный браузер"),
                    ),
                ][..],
            ),
        ] {
            let current = self
                .config
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or(default);
            let selected = choices
                .iter()
                .find(|(id, _)| *id == current)
                .unwrap_or(&choices[0])
                .1;
            let _combo = egui::ComboBox::from_label(label)
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for &(id, name) in choices {
                        let option = ui.selectable_label(current == id, name);
                        #[cfg(feature = "qa-input")]
                        target(ui, &option, &format!("Browser choice {key} {id}"));
                        if option.clicked() {
                            change = Some((key, json!(id)));
                        }
                    }
                });
            #[cfg(feature = "qa-input")]
            target(ui, &_combo.response, &format!("Browser choice {key}"));
        }
        let path = self
            .config
            .get("browserAria2Path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if self.config.get("browserDownloader").and_then(Value::as_str) != Some("electron") {
            self.browser.settings.poll(ui.ctx(), path);
            ui.horizontal_wrapped(|ui| {
                ui.label("aria2c");
                let settings = &self.browser.settings;
                match settings.result.as_ref() {
                    None => {
                        ui.weak(lang.t("Checking…", "检查中…", "Проверка…"));
                    }
                    Some(Ok(Some((file, version)))) => {
                        ui.label(format!(
                            "{} · {}",
                            version.as_deref().unwrap_or("?"),
                            file.display()
                        ));
                    }
                    Some(Ok(None)) => {
                        ui.weak(lang.t(
                            "Executable not found",
                            "未找到可执行文件",
                            "Исполняемый файл не найден",
                        ));
                    }
                    Some(Err(error)) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                }
                let choose =
                    ui.button(lang.t("Choose executable", "选择可执行文件", "Выбрать файл"));
                #[cfg(feature = "qa-input")]
                target(ui, &choose, "Browser choose aria2");
                choose_executable = choose.clicked();
                if !path.is_empty() {
                    let reset = ui.button(lang.t("Use PATH", "从 PATH 查找", "Искать в PATH"));
                    #[cfg(feature = "qa-input")]
                    target(ui, &reset, "Browser reset aria2");
                    if reset.clicked() {
                        change = Some(("browserAria2Path", json!("")));
                    }
                }
            });
            let mut n = self
                .config
                .get("browserDownloadConnections")
                .and_then(Value::as_i64)
                .unwrap_or(16)
                .clamp(1, 16);
            ui.horizontal(|ui| {
                ui.label(lang.t(
                    "Connections per download",
                    "每次下载的连接数",
                    "Соединения на загрузку",
                ));
                let input = ui.add(egui::DragValue::new(&mut n).range(1..=16));
                #[cfg(feature = "qa-input")]
                target(ui, &input, "Browser download connections");
                if input.changed() {
                    change = Some(("browserDownloadConnections", json!(n)));
                }
            });
        }
        if choose_executable && let Some(path) = rfd::FileDialog::new().pick_file() {
            change = Some(("browserAria2Path", json!(path.to_string_lossy())));
        }
        if let Some((key, value)) = change {
            attempt!(self, self.setting(key, value));
        }
        self.site_notes_settings(ui);
        let settings = &mut self.browser.settings;
        if settings.confirm_clear {
            ui.label(lang.t(
                "Clear cookies, site storage and cache for the built-in browser?",
                "清除内置浏览器的 Cookie、站点数据和缓存？",
                "Очистить файлы cookie, данные сайтов и кеш встроенного браузера?",
            ));
            ui.horizontal(|ui| {
                let confirm = ui.button(lang.t("Clear data", "清除数据", "Очистить данные"));
                #[cfg(feature = "qa-input")]
                target(ui, &confirm, "Browser confirm clear");
                if confirm.clicked() {
                    settings.clear_requested = true;
                    settings.confirm_clear = false;
                }
                let cancel = ui.button(lang.t("Cancel", "取消", "Отменить"));
                #[cfg(feature = "qa-input")]
                target(ui, &cancel, "Browser cancel clear");
                if cancel.clicked() {
                    settings.confirm_clear = false;
                }
            });
        } else {
            let clear = ui.button(lang.t(
                "Clear browsing data…",
                "清除浏览数据…",
                "Очистить данные браузера…",
            ));
            #[cfg(feature = "qa-input")]
            target(ui, &clear, "Browser clear data");
            if clear.clicked() {
                settings.confirm_clear = true;
                settings.clear_notice = None;
            }
        }
        if let Some(result) = &settings.clear_notice {
            match result {
                Ok(()) => {
                    ui.label(lang.t(
                        "Requested clearing of browser data.",
                        "已请求清除浏览器数据。",
                        "Отправлен запрос очистки данных.",
                    ));
                }
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
        }
    }
}
impl Browser {
    pub(super) fn process_clear(&mut self, ctx: &egui::Context, frame: &eframe::Frame, dir: &Path) {
        if std::mem::take(&mut self.settings.clear_requested) {
            self.settings.clear_notice = Some(
                self.clear_profile(ctx, frame, dir)
                    .map_err(|e| e.to_string()),
            );
            #[cfg(feature = "qa-input")]
            println!(
                "PI_BROWSER_CLEAR {}",
                serde_json::json!({"submitted":self.settings.clear_notice.as_ref().is_some_and(|r|r.is_ok())})
            );
            ctx.request_repaint();
        }
    }
    fn clear_profile(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        dir: &Path,
    ) -> Result<()> {
        self.history.start(ctx, dir);
        self.history.change(super::history::Change::Clear);
        self.address_box.dirty = true;
        if let Some(view) = self
            .tabs
            .iter()
            .filter(|t| !t.private)
            .find_map(|t| t.view.as_ref())
        {
            view.clear_all_browsing_data()?;
            return Ok(());
        }
        if !dir.join("native-browser/default").exists() && !dir.join("native-webview.json").exists()
        {
            return Ok(());
        }
        self.environment(ctx, dir)?;
        let env = self.env.as_mut().expect("initialized webview");
        let builder = wry::WebViewBuilder::new_with_web_context(&mut env.ctx)
            .with_visible(false)
            .with_focused(false)
            .with_url(crate::browser_store::BLANK);
        #[cfg(target_os = "macos")]
        let builder = {
            use wry::WebViewBuilderExtDarwin;
            builder.with_data_store_identifier(*env.identity.as_bytes())
        };
        #[cfg(not(target_os = "linux"))]
        let view = builder.build_as_child(frame)?;
        #[cfg(target_os = "linux")]
        let (view, _holder) = {
            use wry::WebViewBuilderExtUnix;
            let _ = frame;
            let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
            (builder.build_gtk(&holder)?, holder)
        };
        view.clear_all_browsing_data()?;
        Ok(())
    }
}
