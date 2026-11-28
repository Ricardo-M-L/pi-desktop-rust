use super::*;
use crate::storage;
use eframe::egui::Ui;

fn field(ui: &mut Ui, label: &str, key: &str, value: &mut String, secret: bool) {
    let label = ui.label(label);
    let input = ui
        .add(
            egui::TextEdit::singleline(value)
                .password(secret)
                .desired_width(340.),
        )
        .labelled_by(label.id);
    target(ui, &input, key);
}
fn button(ui: &mut Ui, title: &str, key: &str) -> bool {
    let b = ui.button(title);
    target(ui, &b, key);
    b.clicked()
}
fn binary() -> Option<PathBuf> {
    let file = if cfg!(windows) {
        "codex-asr.exe"
    } else {
        "codex-asr"
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|p| p.join(file))
        .find(|p| p.is_file())
}
pub(super) enum SettingResult {
    Status(String),
    Detected(String),
    Imported(String),
    Saved(serde_json::Value),
}
#[derive(Clone, Copy)]
enum Action {
    Save,
    Discard,
    Test,
    Probe,
    Import,
    Detect,
}
impl App {
    pub(crate) fn voice_settings(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let l = self.lang;
        let state = &mut self.preferences.voice;
        let cfg = state
            .draft
            .get_or_insert_with(|| Config::load(self.config.get("asrConfig")));
        let mut action = None;
        ui.add_enabled_ui(state.check.is_none(), |ui| {
            ui.label(l.t("Transcription provider", "转写服务", "Распознавание речи"));
            ui.horizontal_wrapped(|ui| {
                for (value, title, key) in [
                    (
                        "codex-asr-builtin",
                        l.t("Built-in", "内置", "Встроенный"),
                        "Voice builtin",
                    ),
                    ("codex-asr-cli", "codex-asr CLI", "Voice CLI"),
                    (
                        "codex-asr-serve",
                        l.t("HTTP service", "HTTP 服务", "HTTP-сервис"),
                        "Voice service",
                    ),
                ] {
                    let b = ui.selectable_value(&mut cfg.provider, value.into(), title);
                    target(ui, &b, key);
                }
            });
            match cfg.provider.as_str() {
                "codex-asr-cli" => {
                    field(
                        ui,
                        l.t("Executable", "可执行文件", "Исполняемый файл"),
                        "Voice executable",
                        &mut cfg.cli_binary_path,
                        false,
                    );
                    if button(
                        ui,
                        l.t("Detect executable", "检测程序", "Найти программу"),
                        "Voice detect",
                    ) {
                        action = Some(Action::Detect);
                    }
                }
                "codex-asr-serve" => {
                    field(
                        ui,
                        l.t("Server URL", "服务地址", "Адрес сервера"),
                        "Voice server URL",
                        &mut cfg.server_url,
                        false,
                    );
                    field(
                        ui,
                        l.t("API key", "API 密钥", "Ключ API"),
                        "Voice API key",
                        &mut cfg.api_key,
                        true,
                    );
                }
                _ => {
                    field(
                        ui,
                        l.t("Codex sign-in file", "Codex 登录文件", "Файл входа Codex"),
                        "Voice auth file",
                        &mut cfg.codex_auth_file,
                        false,
                    );
                    field(
                        ui,
                        l.t("Access token", "访问令牌", "Токен доступа"),
                        "Voice access token",
                        &mut cfg.codex_access_token,
                        true,
                    );
                    if cfg.has_saved_token() {
                        ui.checkbox(
                            &mut state.forget,
                            l.t(
                                "Remove saved access token",
                                "清除已保存的令牌",
                                "Удалить сохранённый токен",
                            ),
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        if button(
                            ui,
                            l.t("Check sign-in", "检查登录状态", "Проверить вход"),
                            "Voice sign-in",
                        ) {
                            action = Some(Action::Probe);
                        }
                        if button(
                            ui,
                            l.t(
                                "Import from sign-in file",
                                "从登录文件导入",
                                "Импорт из файла",
                            ),
                            "Voice import",
                        ) {
                            action = Some(Action::Import);
                        }
                    });
                }
            }
            ui.horizontal(|ui| {
                ui.label(l.t("Language", "语言", "Язык"));
                for (v, label) in [
                    ("auto", l.t("Auto", "自动", "Авто")),
                    ("zh", "中文"),
                    ("en", "English"),
                ] {
                    let b = ui.selectable_value(&mut cfg.language, v.into(), label);
                    target(ui, &b, &format!("Voice language {v}"));
                }
            });
            ui.horizontal(|ui| {
                ui.label(l.t("Timeout (ms)", "超时（毫秒）", "Тайм-аут (мс)"));
                ui.add(egui::DragValue::new(&mut cfg.timeout_ms).range(1..=600_000));
            });
            ui.horizontal_wrapped(|ui| {
                if button(
                    ui,
                    l.t("Test connection", "测试连接", "Проверить связь"),
                    "Voice test",
                ) {
                    action = Some(Action::Test);
                }
                if button(ui, l.t("Save", "保存", "Сохранить"), "Voice save") {
                    action = Some(Action::Save);
                }
                if button(ui, l.t("Discard", "放弃修改", "Отменить"), "Voice discard") {
                    action = Some(Action::Discard);
                }
            });
        });
        if state.check.is_some() {
            ui.spinner();
        }
        if !state.feedback.is_empty() {
            ui.label(&state.feedback);
        }
        let Some(action) = action else { return };
        if matches!(action, Action::Discard) {
            state.draft = None;
            state.forget = false;
            state.feedback.clear();
            return;
        }
        let mut cfg = cfg.clone();
        let forget = state.forget;
        let profile = self.paths.desktop.clone();
        let config_path = self.paths.config();
        let (sender, receiver) = mpsc::channel();
        state.check = Some(receiver);
        state.feedback.clear();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<SettingResult> {
                Ok(match action {
                    Action::Save => {
                        let value = cfg.store(&profile, forget)?;
                        storage::edit_object(&config_path, |m| {
                            m.insert("asrConfig".into(), value.clone());
                        })?;
                        SettingResult::Saved(value)
                    }
                    Action::Test => SettingResult::Status(provider::test(&cfg, &profile)?),
                    Action::Probe => {
                        cfg.token(&profile)?;
                        SettingResult::Status(l.t("Signed in", "已登录", "Вход выполнен").into())
                    }
                    Action::Import => SettingResult::Imported(cfg.file_token()?),
                    Action::Detect => SettingResult::Detected(
                        binary()
                            .ok_or_else(|| anyhow::anyhow!("codex-asr was not found on PATH"))?
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    Action::Discard => unreachable!(),
                })
            })();
            let _ = sender.send(result);
            wake.request_repaint();
        });
    }
}
