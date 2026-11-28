use crate::{
    app::{App, Lang},
    latest::Latest,
    mcp::{self, Config, EXPOSURE, Operation, Report, Request, Row},
};
use anyhow::{Context, Result};
use eframe::egui::{self, Ui};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Panel {
    config: Option<Config>,
    root: Option<PathBuf>,
    report: Option<Report>,
    worker: Option<Latest<Request, Report>>,
    busy: bool,
    form: Option<Form>,
    import: Option<(bool, String)>,
    remove: Option<(PathBuf, String)>,
    message: String,
}
#[derive(Default)]
struct Form {
    project: bool,
    original: Option<(String, Value)>,
    http: bool,
    name: String,
    command: String,
    args: String,
    env: String,
    cwd: String,
    url: String,
    headers: String,
    description: String,
    timeout: String,
    exposure: String,
}
fn field(ui: &mut Ui, label: &str, text: &mut String, multi: bool) {
    let label = ui.label(label);
    let input = if multi {
        egui::TextEdit::multiline(text).desired_rows(2)
    } else {
        egui::TextEdit::singleline(text)
    };
    ui.add(input.desired_width(f32::INFINITY))
        .labelled_by(label.id);
}
fn pairs(v: &Value, separator: &str) -> String {
    v.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some(format!("{k}{separator}{}", v.as_str()?)))
        .collect::<Vec<_>>()
        .join("\n")
}
fn object(text: &str, separator: char) -> Result<Value> {
    let mut value = json!({});
    for line in text.lines().filter(|s| !s.trim().is_empty()) {
        let (key, val) = line
            .split_once(separator)
            .with_context(|| format!("Separate names and values with {separator}"))?;
        anyhow::ensure!(!key.trim().is_empty(), "Enter a key name");
        value[key.trim()] = json!(val.trim());
    }
    Ok(value)
}
impl Form {
    fn new(row: Option<&Row>, project: bool) -> Self {
        let base = row.map(|r| &r.base).unwrap_or(&Value::Null);
        let s = |k: &str| base[k].as_str().unwrap_or("").to_owned();
        Self {
            project,
            original: row.map(|r| (r.name.clone(), r.base.clone())),
            http: base["url"].is_string(),
            name: row.map(|r| r.name.clone()).unwrap_or_default(),
            command: s("command"),
            args: base["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            env: pairs(&base["env"], "="),
            cwd: s("cwd"),
            url: s("url"),
            headers: pairs(&base["headers"], ": "),
            description: s("description"),
            timeout: base
                .get("timeout")
                .filter(|v| v.is_number())
                .map(ToString::to_string)
                .unwrap_or_default(),
            exposure: base["exposure"].as_str().unwrap_or("codemode").into(),
        }
    }
    fn value(&self) -> Result<Value> {
        let mut v = self
            .original
            .as_ref()
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| json!({}));
        let m = v.as_object_mut().context("Invalid MCP server definition")?;
        for k in [
            "command",
            "url",
            "type",
            "cwd",
            "args",
            "headers",
            "env",
            "description",
            "timeout",
            "exposure",
        ] {
            m.remove(k);
        }
        let put = |m: &mut serde_json::Map<String, Value>, k: &str, s: &str| {
            if !s.trim().is_empty() {
                m.insert(k.into(), json!(s.trim()));
            }
        };
        if self.http {
            put(m, "url", &self.url);
            if !self.headers.trim().is_empty() {
                m.insert("headers".into(), object(&self.headers, ':')?);
            }
        } else {
            put(m, "command", &self.command);
            put(m, "cwd", &self.cwd);
            if !self.args.trim().is_empty() {
                m.insert(
                    "args".into(),
                    json!(
                        self.args
                            .lines()
                            .map(str::trim)
                            .filter(|a| !a.is_empty())
                            .collect::<Vec<_>>()
                    ),
                );
            }
            if !self.env.trim().is_empty() {
                m.insert("env".into(), object(&self.env, '=')?);
            }
        }
        put(m, "description", &self.description);
        if !self.timeout.trim().is_empty() {
            m.insert(
                "timeout".into(),
                json!(
                    self.timeout
                        .trim()
                        .parse::<f64>()
                        .context("Enter a timeout in seconds")?
                ),
            );
        }
        if self.exposure != "codemode" {
            put(m, "exposure", &self.exposure);
        }
        mcp::validate(self.name.trim(), &v)?;
        Ok(v)
    }
}
fn scope(ui: &mut Ui, l: Lang, local: &mut bool, project: bool) {
    ui.horizontal(|ui| {
        ui.selectable_value(local, false, l.t("Global", "全局", "Глобально"));
        ui.add_enabled_ui(project, |ui| {
            ui.selectable_value(local, true, l.t("Project", "项目", "Проект"))
        });
    });
}
fn file_for(config: &Config, project: bool) -> Result<&Path> {
    if project {
        config.project.as_deref().context("Open a project first")
    } else {
        Ok(&config.global)
    }
}
fn exposure(ui: &mut Ui, id: impl std::hash::Hash, value: &mut String) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.as_str())
        .show_ui(ui, |ui| {
            for &mode in EXPOSURE {
                ui.selectable_value(value, mode.into(), mode);
            }
        });
}

enum Action {
    Patch(PathBuf, String, &'static str, Option<Value>, bool),
    Check(Operation),
    Edit(Row),
    Remove(PathBuf, String),
    Auto(bool),
    Reload,
}
impl App {
    pub(crate) fn load_mcp(&mut self, ctx: &egui::Context, check: bool) {
        let config = Config::read(&self.paths.agent, self.project.as_deref());
        let need_check = check && !config.rows.is_empty();
        self.preferences.mcp.root = self.project.clone();
        self.preferences.mcp.config = Some(config);
        if need_check {
            self.mcp_command(ctx, Operation::Status);
        }
    }
    fn mcp_command(&mut self, ctx: &egui::Context, operation: Operation) {
        let p = &mut self.preferences.mcp;
        let request = Request {
            agent: self.paths.agent.clone(),
            project: self
                .project
                .clone()
                .unwrap_or_else(|| self.paths.agent.clone()),
            operation,
        };
        let queue = p.worker.get_or_insert_with(|| Latest::start(ctx, mcp::run));
        match queue.submit(request) {
            Ok(()) => p.busy = true,
            Err(e) => {
                p.busy = false;
                p.message = e.to_string();
            }
        }
    }
    pub(crate) fn mcp_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let l = self.lang;
        if self.preferences.mcp.config.is_none() || self.preferences.mcp.root != self.project {
            self.preferences.mcp = Panel::default();
            self.load_mcp(ctx, true);
        }
        let p = &mut self.preferences.mcp;
        if let Some(res) = p.worker.as_ref().and_then(Latest::take) {
            p.busy = false;
            match res {
                Ok(report) => {
                    p.message = report.errors.join("\n");
                    p.report = Some(report);
                }
                Err(e) => p.message = e.to_string(),
            }
        }
        let Some(config) = &p.config else { return };
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(l.t("Add server", "添加服务器", "Добавить сервер"))
                .clicked()
            {
                p.form = Some(Form::new(None, false));
                p.import = None;
            }
            if ui.button(l.t("Import", "导入", "Импорт")).clicked() {
                p.import = Some((false, String::new()));
                p.form = None;
            }
            if ui
                .add_enabled(
                    !p.busy,
                    egui::Button::new(l.t("Check connections", "检查连接", "Проверить соединения")),
                )
                .clicked()
            {
                action = Some(Action::Check(Operation::Status));
            }
            if p.busy {
                ui.spinner();
            }
        });
        let mut auto = config.auto;
        if ui
            .checkbox(
                &mut auto,
                l.t(
                    "Automatically enable codemode",
                    "自动启用 codemode",
                    "Автоматически включать codemode",
                ),
            )
            .changed()
        {
            action = Some(Action::Auto(auto));
        }
        if self.project.is_some() && !config.trusted {
            ui.small(l.t(
                "Pi loads project MCP servers in trusted projects.",
                "Pi 在受信任的项目中加载项目级 MCP 服务器。",
                "Pi загружает MCP проекта в доверенных проектах.",
            ));
        }
        for error in &config.errors {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if !p.message.is_empty() {
            ui.label(&p.message);
        }
        let mut edit_result = None;
        let mut check_after_write = false;
        if let Some(form) = &mut p.form {
            egui::ScrollArea::vertical()
                .id_salt("mcp-form")
                .max_height(420.)
                .show(ui, |ui| {
                    if form.original.is_none() {
                        scope(ui, l, &mut form.project, config.project.is_some());
                    }
                    field(ui, l.t("Name", "名称", "Имя"), &mut form.name, false);
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut form.http, false, "stdio");
                        ui.selectable_value(&mut form.http, true, "HTTP");
                    });
                    if form.http {
                        field(ui, "URL", &mut form.url, false);
                        field(
                            ui,
                            l.t("Headers", "请求头", "Заголовки"),
                            &mut form.headers,
                            true,
                        );
                    } else {
                        field(
                            ui,
                            l.t("Command", "命令", "Команда"),
                            &mut form.command,
                            false,
                        );
                        field(
                            ui,
                            l.t(
                                "Arguments (one per line)",
                                "参数（每行一个）",
                                "Аргументы (по одному в строке)",
                            ),
                            &mut form.args,
                            true,
                        );
                        field(
                            ui,
                            l.t("Working directory", "工作目录", "Рабочая папка"),
                            &mut form.cwd,
                            false,
                        );
                        field(
                            ui,
                            l.t(
                                "Environment (KEY=value)",
                                "环境变量（KEY=value）",
                                "Окружение (KEY=value)",
                            ),
                            &mut form.env,
                            true,
                        );
                    }
                    field(
                        ui,
                        l.t("Description", "说明", "Описание"),
                        &mut form.description,
                        false,
                    );
                    field(
                        ui,
                        l.t("Timeout (seconds)", "超时（秒）", "Тайм-аут (секунды)"),
                        &mut form.timeout,
                        false,
                    );
                    ui.horizontal(|ui| {
                        ui.label(l.t("Exposure", "工具可见范围", "Видимость"));
                        exposure(ui, "form-exposure", &mut form.exposure);
                    });
                    ui.horizontal(|ui| {
                        if ui.button(l.t("Save", "保存", "Сохранить")).clicked() {
                            check_after_write = true;
                            edit_result = Some((|| {
                                mcp::save(
                                    file_for(config, form.project)?,
                                    form.name.trim(),
                                    form.value()?,
                                    form.original.as_ref().map(|(n, v)| (n.as_str(), v)),
                                )
                            })());
                        }
                        if ui.button(l.t("Cancel", "取消", "Отмена")).clicked() {
                            edit_result = Some(Ok(()));
                        }
                    });
                });
        } else if let Some((project, text)) = &mut p.import {
            scope(ui, l, project, config.project.is_some());
            field(
                ui,
                l.t(
                    "Import from another client",
                    "从其他客户端导入",
                    "Импорт из другого клиента",
                ),
                text,
                true,
            );
            ui.horizontal(|ui| {
                if ui
                    .button(l.t("Import servers", "导入服务器", "Импортировать серверы"))
                    .clicked()
                {
                    let result =
                        file_for(config, *project).and_then(|path| mcp::import(path, text));
                    match result {
                        Ok((count, problems)) => {
                            check_after_write = count > 0;
                            p.message = format!("{count} · {}", problems.join("\n"));
                            edit_result = Some(Ok(()));
                        }
                        Err(e) => edit_result = Some(Err(e)),
                    }
                }
                if ui.button(l.t("Cancel", "取消", "Отмена")).clicked() {
                    edit_result = Some(Ok(()));
                }
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("mcp-servers")
                .max_height(400.)
                .show(ui, |ui| {
                    for row in config.rows.values() {
                        ui.push_id(&row.name, |ui| {
                            let local = config.project.as_ref() == Some(&row.source);
                            let over = row.overrides.is_some();
                            let target = config
                                .project
                                .as_ref()
                                .filter(|_| over)
                                .unwrap_or(&row.source);
                            let mut enabled = row.config["enabled"] != false;
                            let state = p.report.as_ref().and_then(|r| r.servers.get(&row.name));
                            ui.horizontal_wrapped(|ui| {
                                if ui.checkbox(&mut enabled, &row.name).changed() {
                                    action = Some(Action::Patch(
                                        target.clone(),
                                        row.name.clone(),
                                        "enabled",
                                        Some(json!(enabled)),
                                        over,
                                    ));
                                }
                                let status = if !enabled {
                                    "disabled"
                                } else {
                                    state.and_then(|s| s["state"].as_str()).unwrap_or("—")
                                };
                                ui.weak(status);
                                ui.small(if local {
                                    l.t("Project", "项目", "Проект")
                                } else {
                                    l.t("Global", "全局", "Глобально")
                                });
                                if ui.small_button(l.t("Edit", "编辑", "Изменить")).clicked()
                                {
                                    action = Some(Action::Edit(row.clone()));
                                }
                                if ui.small_button(l.t("Remove", "移除", "Удалить")).clicked()
                                {
                                    action =
                                        Some(Action::Remove(row.source.clone(), row.name.clone()));
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                let old = row.config["exposure"].as_str().unwrap_or("codemode");
                                let mut selected = old.to_owned();
                                ui.label(l.t("Exposure", "工具可见范围", "Видимость"));
                                exposure(ui, "visible", &mut selected);
                                if selected != old {
                                    action = Some(Action::Patch(
                                        target.clone(),
                                        row.name.clone(),
                                        "exposure",
                                        Some(json!(selected)),
                                        over,
                                    ));
                                }
                                if !local
                                    && config.trusted
                                    && let Some(path) = &config.project
                                {
                                    let old =
                                        row.overrides.as_ref().and_then(|v| v["enabled"].as_bool());
                                    let mut v = old;
                                    egui::ComboBox::from_id_salt("local-enable")
                                        .selected_text(match old {
                                            Some(true) => {
                                                l.t("Project on", "项目启用", "Вкл. в проекте")
                                            }
                                            Some(false) => {
                                                l.t("Project off", "项目禁用", "Выкл. в проекте")
                                            }
                                            None => l.t("Inherit", "继承", "Наследовать"),
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut v,
                                                None,
                                                l.t("Inherit", "继承", "Наследовать"),
                                            );
                                            ui.selectable_value(
                                                &mut v,
                                                Some(true),
                                                l.t("Project on", "项目启用", "Вкл. в проекте"),
                                            );
                                            ui.selectable_value(
                                                &mut v,
                                                Some(false),
                                                l.t("Project off", "项目禁用", "Выкл. в проекте"),
                                            );
                                        });
                                    if old != v {
                                        action = Some(Action::Patch(
                                            path.clone(),
                                            row.name.clone(),
                                            "enabled",
                                            v.map(Value::Bool),
                                            true,
                                        ));
                                    }
                                }
                                if row.config["url"].is_string() {
                                    for (logout, label) in [
                                        (false, l.t("Sign in", "登录", "Войти")),
                                        (true, l.t("Sign out", "退出登录", "Выйти")),
                                    ] {
                                        if ui
                                            .add_enabled(!p.busy, egui::Button::new(label))
                                            .clicked()
                                        {
                                            action = Some(Action::Check(if logout {
                                                Operation::Logout(row.name.clone())
                                            } else {
                                                Operation::Login(row.name.clone())
                                            }));
                                        }
                                    }
                                }
                            });
                            if let Some(status) = state {
                                if let Some(e) = status["error"].as_str() {
                                    ui.colored_label(ui.visuals().error_fg_color, e);
                                }
                                if let Some(tools) =
                                    status["tools"].as_array().filter(|t| !t.is_empty())
                                {
                                    ui.collapsing(
                                        format!(
                                            "{} ({})",
                                            l.t("Tools", "工具", "Инструменты"),
                                            tools.len()
                                        ),
                                        |ui| {
                                            for tool in tools.iter().filter_map(Value::as_str) {
                                                ui.monospace(tool);
                                            }
                                        },
                                    );
                                }
                            }
                            ui.separator();
                        });
                    }
                });
        }
        if let Some(result) = edit_result {
            match result {
                Ok(()) => {
                    p.form = None;
                    p.import = None;
                    action = Some(Action::Reload);
                }
                Err(e) => p.message = e.to_string(),
            }
        }
        if let Some((path, name)) = &p.remove {
            let mut keep = true;
            egui::Window::new(l.t("Remove server", "移除服务器", "Удалить сервер"))
                .id(egui::Id::new("remove-mcp"))
                .open(&mut keep)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(name);
                    if ui.button(l.t("Remove", "移除", "Удалить")).clicked() {
                        match mcp::remove(path, name) {
                            Ok(()) => action = Some(Action::Reload),
                            Err(e) => p.message = e.to_string(),
                        }
                    }
                });
            if !keep || matches!(action, Some(Action::Reload)) {
                p.remove = None;
            }
        }
        let result = match action {
            Some(Action::Patch(path, name, field, value, over)) => {
                mcp::patch(&path, &name, field, value, over)
            }
            Some(Action::Auto(v)) => mcp::auto(&config.global, v),
            Some(Action::Edit(row)) => {
                p.form = Some(Form::new(
                    Some(&row),
                    config.project.as_ref() == Some(&row.source),
                ));
                return;
            }
            Some(Action::Remove(path, name)) => {
                p.remove = Some((path, name));
                return;
            }
            Some(Action::Check(op)) => {
                self.mcp_command(ctx, op);
                return;
            }
            Some(Action::Reload) => Ok(()),
            None => return,
        };
        match result {
            Ok(()) => self.load_mcp(ctx, check_after_write),
            Err(e) => self.preferences.mcp.message = e.to_string(),
        }
    }
}
