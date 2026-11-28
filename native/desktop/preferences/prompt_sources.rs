//! Prompt sources as resolved by the worker serving the selected conversation.
use crate::{app::Lang, model_settings::target};
use eframe::egui::{self, Ui};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) enum Selection {
    File(PathBuf),
    Global,
    DefaultPreview,
}

pub(super) fn row(ui: &mut Ui, title: &str, detail: &str, active: bool, target_name: &str) -> bool {
    let response = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(6, 7))
        .corner_radius(5)
        .fill(if active {
            ui.visuals().selection.bg_fill
        } else {
            egui::Color32::TRANSPARENT
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new(title).strong());
            if !detail.is_empty() {
                ui.add(
                    egui::Label::new(egui::RichText::new(detail).size(12.).weak())
                        .wrap_mode(egui::TextWrapMode::Truncate),
                )
                .on_hover_text(detail);
            }
        })
        .response
        .interact(egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            title,
        )
    });
    target(ui, &response, target_name);
    response.clicked()
}

pub(super) fn show(
    ui: &mut Ui,
    lang: Lang,
    agent: &Path,
    context: &Value,
    inventory: &super::prompt_inventory::Files,
    document: Option<&Path>,
    preview_open: bool,
) -> Option<Selection> {
    let mut selected = None;
    if let Some(files) = context["agentFiles"].as_array().filter(|f| !f.is_empty()) {
        ui.strong(lang.t(
            "Project context (AGENTS.md etc.)",
            "项目上下文（AGENTS.md 等）",
            "Контекст проекта (AGENTS.md и др.)",
        ));
        for path in files.iter().filter_map(Value::as_str).map(Path::new) {
            let location = path.display().to_string();
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .unwrap_or(&location);
            if row(
                ui,
                name,
                &location,
                document == Some(path),
                &format!("Edit prompt source {location}"),
            ) {
                selected = Some(Selection::File(path.to_owned()));
            }
        }
    }
    let global = agent.join("SYSTEM.md");
    let active = context["systemSource"].as_str().map(Path::new);
    let project_system = active.filter(|p| *p != global);
    let global_exists = inventory.global_system || active == Some(global.as_path());
    let default_visible = !global_exists && project_system.is_none();
    let append_global = agent.join("APPEND_SYSTEM.md");
    let mut appended: Vec<_> = context["appendSources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(Path::new)
        .collect();
    if context.is_null() && inventory.global_append {
        appended.push(&append_global);
    }
    let count =
        1 + usize::from(project_system.is_some()) + usize::from(default_visible) + appended.len();
    ui.strong(format!(
        "{}  ({count})",
        lang.t(
            "PI BUILT-IN / SYSTEM",
            "PI 内置 / SYSTEM",
            "ВСТРОЕННЫЕ / SYSTEM"
        )
    ));
    if let Some(path) = project_system {
        if row(
            ui,
            lang.t(
                "SYSTEM.md (project)",
                "SYSTEM.md（项目）",
                "SYSTEM.md (проект)",
            ),
            lang.t(
                "Overrides the global system prompt",
                "优先于全局系统提示词",
                "Переопределяет глобальный системный промпт",
            ),
            document == Some(path),
            "Project system prompt",
        ) {
            selected = Some(Selection::File(path.to_owned()));
        }
    }
    let (name, detail) = if global_exists {
        (
            lang.t(
                "SYSTEM.md (global)",
                "SYSTEM.md（全局）",
                "SYSTEM.md (глобальный)",
            ),
            lang.t(
                "Replaces the default harness system prompt",
                "替换默认系统提示词",
                "Заменяет системный промпт по умолчанию",
            ),
        )
    } else {
        (
            lang.t(
                "SYSTEM.md (global · editable)",
                "SYSTEM.md（全局 · 可编辑）",
                "SYSTEM.md (глобальный · доступен для правки)",
            ),
            lang.t(
                "Saving creates ~/.pi/agent/SYSTEM.md and replaces the built-in default",
                "保存后将创建 ~/.pi/agent/SYSTEM.md 并替换内置默认提示词",
                "При сохранении создаётся ~/.pi/agent/SYSTEM.md и заменяется встроенный промпт",
            ),
        )
    };
    if row(
        ui,
        name,
        detail,
        document == Some(global.as_path()),
        "Global system prompt",
    ) {
        selected = Some(Selection::Global);
    }
    if default_visible
        && row(
            ui,
            lang.t(
                "Built-in system (read-only preview)",
                "内置系统提示词（只读预览）",
                "Встроенный системный промпт (только чтение)",
            ),
            lang.t(
                "System prompt assembled for the current session",
                "当前会话实际使用的系统提示词",
                "Системный промпт текущей сессии",
            ),
            preview_open,
            "Built-in system prompt preview",
        )
    {
        selected = Some(Selection::DefaultPreview);
    }
    for path in appended {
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
        if row(
            ui,
            name,
            lang.t(
                "Appended to the end of the system prompt",
                "追加到系统提示词末尾",
                "Добавляется в конец системного промпта",
            ),
            document == Some(path),
            &format!("Edit prompt source {}", path.display()),
        ) {
            selected = Some(Selection::File(path.to_owned()));
        }
    }
    selected
}

pub(super) fn files(
    ui: &mut Ui,
    lang: Lang,
    templates: &Value,
    inventory: &super::prompt_inventory::Files,
    document: Option<&Path>,
) -> Option<PathBuf> {
    let mut selected = None;
    let mut live_paths = std::collections::HashSet::new();
    let live = templates.as_array().map(Vec::as_slice).unwrap_or_default();
    if !live.is_empty() || !inventory.templates.is_empty() {
        ui.strong(lang.t(
            "Prompt Template (/name)",
            "提示词模板（/名称）",
            "Шаблон промпта (/имя)",
        ));
    }
    for entry in live {
        let (Some(name), Some(path)) = (
            entry["name"].as_str(),
            entry["filePath"].as_str().map(Path::new),
        ) else {
            continue;
        };
        live_paths.insert(path);
        let command = format!("/{name}");
        if row(
            ui,
            &command,
            entry["description"].as_str().unwrap_or(""),
            document == Some(path),
            &format!("Edit resource {command}"),
        ) {
            selected = Some(path.to_owned());
        }
    }
    for item in &inventory.templates {
        if !live_paths.contains(item.path.as_path())
            && row(
                ui,
                &format!("/{}", item.name),
                &item.description,
                document == Some(&item.path),
                &format!("Edit prompt source {}", item.path.display()),
            )
        {
            selected = Some(item.path.clone());
        }
    }
    if !inventory.extensions.is_empty() {
        ui.strong(lang.t("Plugin injection", "插件注入", "Вставки расширений"));
        for item in &inventory.extensions {
            if row(
                ui,
                &item.name,
                &item.description,
                document == Some(&item.path),
                &format!("Edit prompt source {}", item.path.display()),
            ) {
                selected = Some(item.path.clone());
            }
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
