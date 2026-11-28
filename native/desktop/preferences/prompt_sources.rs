//! Prompt sources as resolved by the worker serving the selected conversation.
use crate::{app::Lang, model_settings::target};
use eframe::egui::Ui;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) enum Selection {
    File(PathBuf),
    Global,
    DefaultPreview,
}

fn choose(ui: &mut Ui, title: &str, key: &str, file: Option<&Path>) -> bool {
    let response = ui.selectable_label(false, title);
    target(ui, &response, key);
    if let Some(file) = file {
        response.on_hover_text(file.display().to_string()).clicked()
    } else {
        response.clicked()
    }
}

pub(super) fn show(ui: &mut Ui, lang: Lang, agent: &Path, context: &Value) -> Option<Selection> {
    let mut selected = None;
    if let Some(files) = context["agentFiles"].as_array().filter(|f| !f.is_empty()) {
        ui.strong(lang.t("Project context", "项目上下文", "Контекст проекта"));
        for path in files.iter().filter_map(Value::as_str).map(Path::new) {
            let path_label = path.display().to_string();
            if choose(
                ui,
                &path_label,
                &format!("Edit prompt source {path_label}"),
                Some(path),
            ) {
                selected = Some(Selection::File(path.to_owned()));
            }
        }
    }
    ui.strong(lang.t("System prompts", "系统提示词", "Системные промпты"));
    let global = agent.join("SYSTEM.md");
    let active = context["systemSource"].as_str().map(Path::new);
    if let Some(path) = active.filter(|p| *p != global) {
        let name = lang.t(
            "SYSTEM.md (project)",
            "SYSTEM.md（项目）",
            "SYSTEM.md (проект)",
        );
        if choose(ui, name, "Project system prompt", Some(path)) {
            selected = Some(Selection::File(path.to_owned()));
        }
    }
    if choose(
        ui,
        lang.t(
            "SYSTEM.md (global)",
            "SYSTEM.md（全局）",
            "SYSTEM.md (глобальный)",
        ),
        "Global system prompt",
        Some(&global),
    ) {
        selected = Some(Selection::Global);
    }
    if active.is_none()
        && context["systemPrompt"].is_string()
        && choose(
            ui,
            lang.t(
                "Built-in system prompt (read only)",
                "内置系统提示词（只读）",
                "Системный промпт (только чтение)",
            ),
            "Built-in system prompt preview",
            None,
        )
    {
        selected = Some(Selection::DefaultPreview);
    }
    for path in context["appendSources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(Path::new)
    {
        let name = if path.parent() == Some(agent) {
            lang.t(
                "APPEND_SYSTEM.md (global)",
                "APPEND_SYSTEM.md（全局）",
                "APPEND_SYSTEM.md (глобальный)",
            )
        } else {
            lang.t(
                "APPEND_SYSTEM.md (project)",
                "APPEND_SYSTEM.md（项目）",
                "APPEND_SYSTEM.md (проект)",
            )
        };
        if choose(
            ui,
            name,
            &format!("Edit prompt source {}", path.display()),
            Some(path),
        ) {
            selected = Some(Selection::File(path.to_owned()));
        }
    }
    selected
}

pub(super) fn preview(context: &Value) -> String {
    let text = context["systemPrompt"].as_str().unwrap_or_default();
    // Match the upstream worker's slice(0, 12000) UTF-16 preview boundary.
    String::from_utf16_lossy(&text.encode_utf16().take(12_000).collect::<Vec<_>>())
}

pub(super) fn seed(context: &Value, lang: Lang) -> String {
    let preview = preview(context);
    if !preview.trim().is_empty() {
        return preview.trim().to_owned();
    }
    lang.t(
        "# pi System Prompt\n\nSaving this file replaces the built-in harness default prompt (matches terminal pi SYSTEM.md).\n\n",
        "# pi 系统提示词\n\n保存本文件后将替换 pi 内置 harness 默认文案（与终端 pi 的 SYSTEM.md 一致）。\n\n",
        "# Системный промпт pi\n\nСохранение этого файла заменяет встроенный стандартный промпт harness (как SYSTEM.md в терминальном pi).\n\n"
    ).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_preview_matches_javascript_utf16_boundary() {
        let body = format!("{}😀tail", "a".repeat(11999));
        let data = serde_json::json!({"systemPrompt":body});
        assert_eq!(preview(&data), format!("{}�", "a".repeat(11999)));
        assert!(seed(&Value::Null, Lang::Zh).contains("系统提示词"));
    }
}
