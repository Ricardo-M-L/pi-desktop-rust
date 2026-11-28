//! Trellis project tasks, active-session pointers and recent development journals.
use crate::app::Lang;
use anyhow::{Result, ensure};
use eframe::egui::{self, Ui};
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::BinaryHeap, fs, io::Read, path::Path, sync::LazyLock};

const MAX_FILE: usize = 1024 * 1024;
static TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^#\s+([^\r\n\x{2028}\x{2029}]+)").unwrap());
static DESCRIPTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^#\s+.+\n(.*)\z").unwrap());
static ACCEPTANCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)##\s+(?:验收条件|Acceptance[^\n]*|DoD)").unwrap());
static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n##\s").unwrap());
static ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:[-*]|[0-9]+\.|AC[0-9]+:)\s*").unwrap());
static CURRENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"tasks/([^/\s]+)$").unwrap());

fn system_locale() -> String {
    for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(s) = std::env::var(name)
            && !s.is_empty()
        {
            return s.split(['.', '@']).next().unwrap_or("").replace('_', "-");
        }
    }
    #[cfg(target_os = "macos")]
    {
        return objc2_foundation::NSLocale::currentLocale()
            .localeIdentifier()
            .to_string()
            .replace('_', "-");
    }
    #[cfg(windows)]
    {
        let mut locale = [0u16; 85];
        let n = unsafe {
            windows_sys::Win32::Globalization::GetUserDefaultLocaleName(
                locale.as_mut_ptr(),
                locale.len() as i32,
            )
        };
        if n > 1 {
            return String::from_utf16_lossy(&locale[..(n - 1) as usize]);
        }
    }
    #[cfg(not(target_os = "macos"))]
    String::new()
}
static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    let prefs = system_locale()
        .parse()
        .ok()
        .and_then(|loc| CollatorPreferences::from_locale_strict(&loc).ok())
        .unwrap_or_default();
    Collator::try_new(prefs, Default::default()).expect("compiled ICU collation data")
});

fn text(path: &Path) -> String {
    let Ok(info) = fs::metadata(path) else {
        return String::new();
    };
    if !info.is_file() || info.len() > MAX_FILE as u64 {
        return String::new();
    }
    let Ok(file) = fs::File::open(path) else {
        return String::new();
    };
    let mut data = Vec::with_capacity(info.len() as usize);
    if file
        .take(MAX_FILE as u64 + 1)
        .read_to_end(&mut data)
        .is_err()
        || data.len() > MAX_FILE
    {
        return String::new();
    }
    String::from_utf8(data).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}
fn title(s: &str) -> Option<&str> {
    TITLE.captures(s)?.get(1).map(|m| m.as_str())
}
fn excerpt(s: &str, limit: usize) -> String {
    let s = s.trim();
    if s.len() <= limit {
        return s.into();
    }
    String::from_utf16_lossy(&s.encode_utf16().take(limit).collect::<Vec<_>>())
}

// Node's scandir enumerates sorted names before applying each upstream limit.
// Keep the bounded prefix without retaining all names in a large workspace.
fn names(
    dir: &Path,
    limit: usize,
    keep: impl Fn(&fs::DirEntry, &str) -> bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<String>> {
    let mut selected = BinaryHeap::new();
    for item in fs::read_dir(dir).into_iter().flatten().flatten() {
        ensure!(!cancelled(), "Cancelled");
        let name = item.file_name().to_string_lossy().into_owned();
        if keep(&item, &name)
            && (selected.len() < limit || selected.peek().is_some_and(|last| &name < last))
        {
            if selected.len() == limit {
                selected.pop();
            }
            selected.push(name);
        }
    }
    Ok(selected.into_sorted_vec())
}
fn current_task(
    dir: &Path,
    key: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<String>> {
    let mut single = None;
    let mut count = 0;
    let expected = key.map(|k| format!("{k}.json"));
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        ensure!(!cancelled(), "Cancelled");
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        if expected.as_deref() == Some(&name) {
            single = Some(name);
            count = 1;
            break;
        }
        count += 1;
        if count == 1 {
            single = Some(name);
        }
    }
    if count != 1 {
        return Ok(None);
    }
    let data: Value = serde_json::from_str(&text(&dir.join(single.unwrap()))).unwrap_or_default();
    Ok(data["current_task"].as_str().and_then(|s| {
        CURRENT
            .captures(&s.replace('\\', "/"))
            .map(|m| m[1].to_owned())
    }))
}
fn js_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(js_text).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
        _ => v.to_string(),
    }
}
fn meta_or(v: &Value, fallback: &str) -> String {
    if v.is_null() || v == false || v.as_f64() == Some(0.) || v.as_str() == Some("") {
        fallback.into()
    } else {
        js_text(v)
    }
}
fn row(name: &str, folder: &Path, current: Option<&str>) -> Value {
    let mut meta: Value =
        serde_json::from_str(&text(&folder.join("task.json"))).unwrap_or_default();
    let prd = text(&folder.join("prd.md"));
    let active = Some(name) == current;
    let mut task = json!({"name":name,"isCurrent":active,"title":title(&prd).map(str::to_owned).unwrap_or_else(||meta_or(&meta["title"],name)),"status":meta_or(&meta["status"],if active{"in_progress"}else{"planning"})});
    for key in ["priority", "assignee"] {
        if let Some(s) = meta[key].as_str() {
            task[key] = json!(s);
        }
    }
    if let Some(m) = DESCRIPTION.captures(&prd) {
        task["description"] = json!(excerpt(&m[1], 200));
    }
    if let Some(m) = ACCEPTANCE.find(&prd) {
        let rest = &prd[m.end()..];
        let end = HEADING
            .find(rest)
            .map_or(prd.len(), |h| m.end() + h.start());
        let criteria = prd[m.start()..end]
            .split('\n')
            .filter_map(|line| ITEM.find(line).map(|p| line[p.end()..].trim()))
            .take(8)
            .collect::<Vec<_>>();
        task["acceptanceCriteria"] = json!(criteria);
    }
    let key = if !meta["children"].is_null() {
        "children"
    } else {
        "subtasks"
    };
    if meta[key].is_array() {
        task["subtasks"] = meta[key].take();
    }
    task
}
fn journals(root: &Path, config: &Value, cancelled: &dyn Fn() -> bool) -> Result<Vec<Value>> {
    let limit = config["journalLimit"].as_f64().unwrap_or(5.).trunc() as isize;
    if config["showRecentJournal"] == false || limit == 0 {
        return Ok(vec![]);
    }
    let developers = names(
        root,
        40,
        |e, _| e.file_type().is_ok_and(|t| t.is_dir()),
        cancelled,
    )?;
    let mut files = Vec::new();
    for developer in developers {
        let folder = root.join(developer);
        for name in names(&folder, 100, |_, name| name.ends_with(".md"), cancelled)? {
            ensure!(!cancelled(), "Cancelled");
            let path = folder.join(&name);
            if let Ok(m) = fs::metadata(&path)
                && m.is_file()
            {
                files.push((m.modified().ok(), name, path));
            }
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let len = files.len().min(20);
    let take = if limit < 0 {
        len.saturating_sub(limit.unsigned_abs())
    } else {
        len.min(limit as usize)
    };
    let mut out = Vec::with_capacity(take);
    for (_, name, path) in files.into_iter().take(take) {
        ensure!(!cancelled(), "Cancelled");
        let raw = text(&path);
        let preview = raw
            .split('\n')
            .find(|line| {
                !line.trim().is_empty()
                    && !["#", ">", "<!--", "|", "---"]
                        .iter()
                        .any(|p| line.starts_with(p))
            })
            .unwrap_or("");
        out.push(json!({"title":title(&raw).unwrap_or(&name),"date":name.strip_suffix(".md"),"lines":raw.split('\n').count(),"preview":excerpt(preview,80)}));
    }
    Ok(out)
}

pub(super) fn read(root: &Path, config: &Value, cancelled: &dyn Fn() -> bool) -> Result<Value> {
    let session = std::env::var("TRELLIS_CONTEXT_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("PI_SESSION_ID")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|s| format!("pi_{s}"))
        });
    read_for(root, config, cancelled, session.as_deref())
}
fn read_for(
    root: &Path,
    config: &Value,
    cancelled: &dyn Fn() -> bool,
    key: Option<&str>,
) -> Result<Value> {
    ensure!(!cancelled(), "Cancelled");
    let root = root.join(".trellis");
    let tasks = root.join("tasks");
    let current = current_task(&root.join(".runtime/sessions"), key, cancelled)?;
    let mut rows = Vec::new();
    for name in names(
        &tasks,
        200,
        |e, n| n != "archive" && e.file_type().is_ok_and(|t| t.is_dir()),
        cancelled,
    )? {
        ensure!(!cancelled(), "Cancelled");
        rows.push(row(&name, &tasks.join(&name), current.as_deref()));
    }
    rows.sort_by(|a, b| {
        b["isCurrent"]
            .as_bool()
            .cmp(&a["isCurrent"].as_bool())
            .then_with(|| {
                COLLATOR.compare(
                    a["priority"].as_str().unwrap_or("P9"),
                    b["priority"].as_str().unwrap_or("P9"),
                )
            })
            .then_with(|| {
                COLLATOR.compare(
                    a["name"].as_str().unwrap_or(""),
                    b["name"].as_str().unwrap_or(""),
                )
            })
    });
    let mut result = json!({"ready":root.is_dir(),"layout":"tasks","tasks":rows,"recentJournals":journals(&root.join("workspace"),config,cancelled)?});
    if let Some(current) = current {
        result["currentTaskName"] = json!(current);
    }
    Ok(result)
}

pub(super) fn ui(ui: &mut Ui, lang: Lang, state: &Value, expanded: &mut Option<String>) {
    #[cfg(feature = "qa-input")]
    if ui
        .ctx()
        .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-trellis-status")))
        .unwrap_or(false)
    {
        println!("PI_TRELLIS {}", json!({"state":state,"expanded":expanded}));
    }
    if state["ready"] != true {
        ui.weak(lang.t(
            "This project has no tasks workspace layout",
            "当前项目无任务工作区布局",
            "В проекте нет структуры задач",
        ));
        ui.weak(lang.t(
            "Requires .trellis/ in the project root",
            "需在项目根目录中存在 .trellis/",
            "Требуется .trellis/ в корне проекта",
        ));
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("trellis-tasks")
        .show(ui, |ui| {
            let rows = state["tasks"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            if rows.is_empty() {
                ui.weak(lang.t("No active tasks", "暂无活跃任务", "Активных задач нет"));
            } else {
                ui.label(format!(
                    "{} ({})",
                    lang.t("Active tasks", "活跃任务", "Активные задачи"),
                    rows.len()
                ));
            }
            for task in rows {
                let name = task["name"].as_str().unwrap_or_default();
                let opened = expanded.as_deref() == Some(name);
                ui.group(|ui| {
                    let title = task["title"].as_str().unwrap_or(name);
                    let marker = if opened { "▾" } else { "▸" };
                    let header = ui.vertical(|ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(marker);
                            if task["isCurrent"] == true {
                                ui.colored_label(egui::Color32::from_rgb(59, 163, 101), "●")
                                    .on_hover_text(lang.t(
                                        "Current task",
                                        "当前任务",
                                        "Текущая задача",
                                    ));
                            }
                            ui.strong(title);
                        });
                        ui.horizontal_wrapped(|ui| {
                            let status = task["status"].as_str().unwrap_or_default();
                            let (label, color) = match status {
                                "in_progress" => (
                                    lang.t("In progress", "进行中", "В работе"),
                                    egui::Color32::from_rgb(59, 163, 101),
                                ),
                                "planning" => (
                                    lang.t("Planning", "规划中", "Планируется"),
                                    ui.visuals().hyperlink_color,
                                ),
                                "review" => (
                                    lang.t("In review", "审查中", "На проверке"),
                                    ui.visuals().warn_fg_color,
                                ),
                                "completed" => (
                                    lang.t("Completed", "已完成", "Завершено"),
                                    ui.visuals().weak_text_color(),
                                ),
                                other => (other, ui.visuals().weak_text_color()),
                            };
                            ui.colored_label(color, label);
                            if let Some(priority) = task["priority"].as_str() {
                                ui.monospace(priority);
                            }
                            if let Some(count) =
                                task["subtasks"].as_array().map(Vec::len).filter(|n| *n > 0)
                            {
                                ui.weak(format!(
                                    "{count} {}",
                                    lang.t("subtasks", "子任务", "подзадач")
                                ));
                            }
                        });
                    });
                    let head = ui.interact(
                        header.response.rect,
                        ui.id().with(("trellis-task", name)),
                        egui::Sense::click(),
                    );
                    head.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title)
                    });
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &head, &format!("Trellis task {name}"));
                    if head.clicked() {
                        *expanded = (!opened).then(|| name.into());
                    }
                    if opened {
                        let description = task["description"].as_str().unwrap_or("");
                        if !description.is_empty() {
                            ui.label(description);
                        }
                        for (key, label) in [
                            ("subtasks", lang.t("Subtasks", "子任务", "Подзадачи")),
                            (
                                "acceptanceCriteria",
                                lang.t("Acceptance criteria", "验收条件", "Критерии приёмки"),
                            ),
                        ] {
                            if let Some(items) = task[key].as_array().filter(|a| !a.is_empty()) {
                                ui.strong(label);
                                for item in items {
                                    ui.label(format!("• {}", js_text(item)));
                                }
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            if let Some(s) = task["assignee"].as_str().filter(|s| !s.is_empty()) {
                                ui.weak(format!("@{s}"));
                            }
                            ui.monospace(name);
                        });
                    }
                });
            }
            if let Some(items) = state["recentJournals"].as_array().filter(|v| !v.is_empty()) {
                ui.separator();
                ui.strong(lang.t("Recent journals", "最近日志", "Свежие журналы"));
                for journal in items {
                    ui.group(|ui| {
                        ui.label(journal["title"].as_str().unwrap_or_default());
                        ui.weak(format!(
                            "{} · {} {}",
                            journal["date"].as_str().unwrap_or(""),
                            journal["lines"].as_u64().unwrap_or_default(),
                            lang.t("lines", "行", "строк")
                        ));
                        if let Some(preview) = journal["preview"].as_str().filter(|v| !v.is_empty())
                        {
                            ui.small(preview);
                        }
                    });
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn write(root: &Path, file: &str, data: impl AsRef<[u8]>) {
        let p = root.join(".trellis").join(file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }
    #[test]
    fn honors_session_hints_and_optional_metadata_and_journal_limits() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        assert_eq!(
            read_for(p, &Value::Null, &|| false, None).unwrap()["ready"],
            false
        );
        for (name, data) in [
            ("one.json", r#"{"current_task":"wrong"}"#),
            (
                "pi_ctx.json",
                r#"{"current_task":".trellis\\tasks\\active"}"#,
            ),
        ] {
            write(p, &format!(".runtime/sessions/{name}"), data);
        }
        write(
            p,
            "tasks/active/task.json",
            r#"{"priority":"P2","assignee":"Owner","children":["child"]}"#,
        );
        write(
            p,
            "tasks/active/prd.md",
            "# Active\n\n## 验收条件\n- A\n2. B\nAC3: C\n\n## Details\nEnd",
        );
        write(
            p,
            "tasks/other/task.json",
            r#"{"priority":"P1","title":"Other"}"#,
        );
        write(p, "tasks/archive/old/task.json", "{}");
        write(
            p,
            "workspace/dev/2024-01.md",
            "# Day\n> quote\n| table\nProgress\n",
        );
        let data = read_for(p, &Value::Null, &|| false, Some("pi_ctx")).unwrap();
        assert_eq!(data["currentTaskName"], "active");
        let t = &data["tasks"][0];
        assert_eq!(
            t,
            &json!({"name":"active","title":"Active","priority":"P2","status":"in_progress","assignee":"Owner","description":"End","subtasks":["child"],"isCurrent":true,"acceptanceCriteria":["A","B","C"]})
        );
        assert_eq!(data["tasks"].as_array().unwrap().len(), 2);
        assert_eq!(
            data["recentJournals"],
            json!([{"title":"Day","date":"2024-01","lines":5,"preview":"Progress"}])
        );
        let other = read_for(p, &json!({"showRecentJournal":false}), &|| false, None).unwrap();
        assert!(other.get("currentTaskName").is_none());
        assert_eq!(other["recentJournals"], json!([]));
        assert_eq!(other["tasks"][0]["name"], "other");
        assert!(read_for(p, &Value::Null, &|| true, None).is_err());
    }
    #[test]
    fn caps_sorted_directories_and_skips_oversized_files() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        for i in (0..204).rev() {
            write(p, &format!("tasks/t{i:03}/task.json"), "{}");
        }
        write(p, "tasks/t000/prd.md", vec![b'x'; MAX_FILE + 1]);
        for i in 0..23 {
            write(p, &format!("workspace/dev/j{i:02}.md"), "# One\nnote\n");
        }
        let state = read_for(p, &json!({"journalLimit":-1}), &|| false, None).unwrap();
        assert_eq!(state["tasks"].as_array().unwrap().len(), 200);
        assert_eq!(state["tasks"][0]["title"], "t000");
        assert_eq!(state["tasks"][199]["name"], "t199");
        assert_eq!(state["recentJournals"].as_array().unwrap().len(), 19);
    }
}
