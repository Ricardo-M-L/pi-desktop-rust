use super::button;
use crate::app::Lang;
use eframe::egui::Ui;
use serde_json::Value;
use url::Url;

pub(super) struct Handoff {
    pub prompt: String,
    pub branch: String,
    pub base: String,
    pub pr: Option<u32>,
    pub worktree: bool,
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn nodes(v: &Value) -> &[Value] {
    v["nodes"].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn labels(row: &Value) -> String {
    nodes(&row["labels"])
        .iter()
        .filter_map(|v| v["name"].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
fn rollup(row: &Value) -> &Value {
    &row["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
}
pub(super) fn metadata(row: &Value) -> String {
    let mut fields = Vec::new();
    let state = if row["isDraft"] == true && row["state"] == "OPEN" {
        "DRAFT"
    } else {
        text(&row["state"])
    };
    fields.push(state.to_owned());
    if let Some(author) = row["author"]["login"].as_str() {
        fields.push(format!("@{author}"));
    }
    if let Some(count) = row["comments"]["totalCount"].as_u64().filter(|n| *n > 0) {
        fields.push(format!("💬 {count}"));
    }
    if let Some(state) = rollup(row)["state"].as_str() {
        fields.push(format!("CI {state}"));
    }
    let labels = labels(row);
    if !labels.is_empty() {
        fields.push(labels);
    }
    if let Some(date) = row["updatedAt"].as_str().and_then(|t| t.get(..10)) {
        fields.push(date.into());
    }
    fields.join(" · ")
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Status {
    Failed,
    Running,
    Passed,
    Skipped,
}
struct Check<'a> {
    status: Status,
    name: &'a str,
    description: &'a str,
    url: &'a str,
}
fn checks(row: &Value) -> Vec<Check<'_>> {
    nodes(&rollup(row)["contexts"])
        .iter()
        .filter_map(|node| match text(&node["__typename"]) {
            "CheckRun" => Some(Check {
                name: text(&node["name"]),
                description: text(&node["title"]),
                url: text(&node["detailsUrl"]),
                status: if node["status"] != "COMPLETED" {
                    Status::Running
                } else {
                    match text(&node["conclusion"]) {
                        "SUCCESS" | "NEUTRAL" => Status::Passed,
                        "SKIPPED" => Status::Skipped,
                        _ => Status::Failed,
                    }
                },
            }),
            "StatusContext" => Some(Check {
                name: text(&node["context"]),
                description: text(&node["description"]),
                url: text(&node["targetUrl"]),
                status: match text(&node["state"]) {
                    "SUCCESS" => Status::Passed,
                    "FAILURE" | "ERROR" => Status::Failed,
                    _ => Status::Running,
                },
            }),
            _ => None,
        })
        .collect()
}
fn discussions(row: &Value) -> Vec<(&str, &str, &str, &str)> {
    let mut result = Vec::new();
    for (field, date) in [("comments", "createdAt"), ("reviews", "submittedAt")] {
        for item in nodes(&row[field]) {
            let body = text(&item["body"]).trim();
            if body.is_empty() && (field == "comments" || item["state"] == "COMMENTED") {
                continue;
            }
            result.push((
                text(&item[date]),
                item["author"]["login"].as_str().unwrap_or("ghost"),
                text(&item["state"]),
                body,
            ));
        }
    }
    result.sort_by(|a, b| a.0.cmp(b.0));
    if result.len() > 10 {
        result.drain(..result.len() - 10);
    }
    result
}
fn short(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[derive(Clone, Copy)]
enum Intent {
    Work,
    Fix,
    Resolve,
}
fn handoff(row: &Value, issue: bool, intent: Intent, worktree: bool) -> Handoff {
    let number = row["number"].as_u64().unwrap_or_default() as u32;
    let title = text(&row["title"]);
    let url = text(&row["url"]);
    let head = text(&row["headRefName"]);
    let base = text(&row["baseRefName"]);
    let branch = if issue {
        format!("issue-{number}")
    } else {
        format!("pr-{number}")
    };
    let mut lines = Vec::<String>::new();
    if issue {
        lines.extend([
            format!("请帮我分析并实现/修复 GitHub Issue #{number}：{title}"),
            format!("链接：{url}"),
        ]);
        let labels = labels(row);
        if !labels.is_empty() {
            lines.push(format!("标签：{labels}"));
        }
        if let Some(body) = row["body"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("\nIssue 描述：\n{}", short(body, 1800)));
        }
    } else {
        let failed = checks(row)
            .into_iter()
            .filter(|c| c.status == Status::Failed)
            .collect::<Vec<_>>();
        let refs = format!("分支：{head} → {base}");
        match intent {
            Intent::Fix => {
                lines.extend([
                    format!("请帮我排查并修复 PR #{number}（{title}）的失败检查项："),
                    refs,
                    format!("链接：{url}"),
                    "\n失败的 CI Checks：".into(),
                ]);
                if failed.is_empty() {
                    lines.push("- (CI checks reported failing)".to_owned());
                }
                lines.extend(failed.into_iter().map(|c| {
                    if c.description.is_empty() {
                        format!("- {}", c.name)
                    } else {
                        format!("- {}: {}", c.name, c.description)
                    }
                }));
                lines.push("\n请先复现或查看对应测试/构建失败原因，修复后跑相关验证。".into());
            }
            Intent::Resolve => lines.extend([
                format!("请帮我解决 PR #{number}（{title}）与基准分支 `{base}` 的合并冲突。"),
                refs,
                format!("链接：{url}"),
                "\n请先检查冲突文件与双方改动意图，合并解决后跑 typecheck 与测试确认无回归。"
                    .into(),
            ]),
            Intent::Work => {
                lines.extend([
                    format!("请帮我处理 GitHub PR #{number}：{title}"),
                    format!(
                        "{refs}（+{} / -{}，{} 个文件）",
                        row["additions"], row["deletions"], row["changedFiles"]
                    ),
                    format!("链接：{url}"),
                ]);
                if !failed.is_empty() {
                    lines.push("\n当前失败检查：".into());
                    lines.extend(failed.into_iter().map(|c| format!("- {}", c.name)));
                }
                if let Some(body) = row["body"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    lines.push(format!("\nPR 说明：\n{}", short(body, 1400)));
                }
                let notes = discussions(row);
                if !notes.is_empty() {
                    lines.push("\n最新 Review / 评论意见：".to_owned());
                    for (_, author, state, body) in &notes[notes.len().saturating_sub(5)..] {
                        let state = if state.is_empty() {
                            String::new()
                        } else {
                            format!(" [{state}]")
                        };
                        lines.push(format!(
                            "- @{author}{state}: {}",
                            short(&body.split_whitespace().collect::<Vec<_>>().join(" "), 240)
                        ));
                    }
                }
            }
        }
    }
    Handoff {
        prompt: lines.join("\n"),
        branch,
        base: base.into(),
        pr: (!issue).then_some(number),
        worktree,
    }
}
fn link(ui: &mut Ui, label: &str, raw: &str) {
    if Url::parse(raw).is_ok_and(|url| matches!(url.scheme(), "https" | "http")) {
        ui.hyperlink_to(label, raw);
    }
}
pub(super) fn detail(
    ui: &mut Ui,
    markdown: &mut egui_commonmark::CommonMarkCache,
    l: Lang,
    row: &Value,
    issue: bool,
    show_passed: &mut bool,
    hide_comments: &mut bool,
    enabled: bool,
) -> Option<Handoff> {
    ui.heading(text(&row["title"]));
    ui.label(format!("#{}  {}", row["number"], metadata(row)));
    link(
        ui,
        l.t("Open on GitHub", "在 GitHub 打开", "Открыть на GitHub"),
        text(&row["url"]),
    );
    if issue {
        let assignees = nodes(&row["assignees"])
            .iter()
            .filter_map(|v| v["login"].as_str())
            .collect::<Vec<_>>()
            .join(", ");
        if !assignees.is_empty() {
            ui.label(format!(
                "{} · {assignees}",
                l.t("Assignees", "负责人", "Исполнители")
            ));
        }
    } else {
        ui.monospace(format!(
            "{} → {}",
            text(&row["headRefName"]),
            text(&row["baseRefName"])
        ));
        ui.small(format!(
            "+{}  −{}  · {} {}",
            row["additions"],
            row["deletions"],
            row["changedFiles"],
            l.t("files", "个文件", "файлов")
        ));
        for key in ["reviewDecision", "mergeable"] {
            if let Some(value) = row[key].as_str() {
                ui.label(value);
            }
        }
    }
    let body = text(&row["body"]).trim();
    if !body.is_empty() {
        ui.separator();
        crate::file_view::markdown(ui, markdown, body, None);
    }
    let checks = checks(row);
    if !checks.is_empty() {
        ui.separator();
        ui.strong(l.t("Checks", "检查", "Проверки"));
        let complete = checks
            .iter()
            .filter(|c| matches!(c.status, Status::Passed | Status::Skipped))
            .count();
        if complete > 0 {
            ui.toggle_value(
                show_passed,
                format!(
                    "{} ({complete})",
                    l.t("Passed and skipped", "通过和跳过", "Успешные и пропущенные")
                ),
            );
        }
        for c in &checks {
            let icon = match c.status {
                Status::Passed | Status::Skipped if !*show_passed => continue,
                Status::Passed => "✓",
                Status::Skipped => "−",
                Status::Failed => "✕",
                Status::Running => "◷",
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{icon} {}", c.name));
                link(ui, "↗", c.url);
            });
            if !c.description.is_empty() {
                ui.weak(c.description);
            }
        }
    }
    let notes = discussions(row);
    if !notes.is_empty() {
        ui.separator();
        let heading = format!(
            "{} ({})",
            l.t("Reviews and comments", "评审与评论", "Обсуждение"),
            notes.len()
        );
        if button(ui, &heading, "GitHub discussions") {
            *hide_comments = !*hide_comments;
        }
        if !*hide_comments {
            for (_, author, state, body) in notes {
                ui.strong(format!("@{author} {state}"));
                ui.label(short(body, 1200));
            }
        }
    }
    ui.separator();
    ui.add_enabled_ui(enabled, |ui| {
        let fail = checks.iter().any(|c| c.status == Status::Failed)
            || matches!(rollup(row)["state"].as_str(), Some("FAILURE" | "ERROR"));
        for (available, intent, worktree, title, id) in [
            (
                !issue && fail,
                Intent::Fix,
                false,
                l.t("Fix failing checks", "修复失败检查", "Исправить проверки"),
                "GitHub fix checks",
            ),
            (
                !issue && row["mergeable"] == "CONFLICTING",
                Intent::Resolve,
                false,
                l.t("Resolve conflicts", "解决冲突", "Разрешить конфликты"),
                "GitHub resolve conflicts",
            ),
            (
                true,
                Intent::Work,
                false,
                l.t(
                    "Work here with Pi",
                    "在此使用 Pi 处理",
                    "Открыть здесь в Pi",
                ),
                "GitHub work here",
            ),
            (
                true,
                Intent::Work,
                true,
                l.t(
                    "Work in a new worktree",
                    "在新工作树处理",
                    "Открыть в новом рабочем дереве",
                ),
                "GitHub worktree",
            ),
        ] {
            if available && button(ui, title, id) {
                return Some(handoff(row, issue, intent, worktree));
            }
        }
        None
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn detailed_checks_handoffs_and_reviews_use_the_selected_item() {
        let row = json!({"number":17,"title":"Fixture","url":"https://github.com/s/r/pull/17","headRefName":"topic","baseRefName":"main","body":" PR description ",
            "additions":5,"deletions":2,"changedFiles":1,
            "reviews":{"nodes":[{"body":"Needs work","author":{"login":"dev"},"submittedAt":"2026-11-28","state":"CHANGES_REQUESTED"}]},
            "comments":{"nodes":[{"body":"Earlier comment","createdAt":"2026-11-27"}]},
            "commits":{"nodes":[{"commit":{"statusCheckRollup":{"contexts":{"nodes":[
                {"__typename":"CheckRun","status":"COMPLETED","name":"Compile","title":"error detail","conclusion":"FAILURE"},
                {"__typename":"StatusContext","context":"Ready","state":"SUCCESS"}]}}}}]}});
        let fix = handoff(&row, false, Intent::Fix, false);
        assert!(fix.prompt.contains("Compile: error detail"));
        assert!(!fix.prompt.contains("Ready"));
        let all = handoff(&row, false, Intent::Work, true);
        assert_eq!(all.pr, Some(17));
        assert_eq!(all.branch, "pr-17");
        assert_eq!(all.base, "main");
        assert!(all.prompt.contains("+5 / -2"));
        assert!(all.prompt.contains("@dev [CHANGES_REQUESTED]"));
        assert!(all.prompt.find("Earlier comment") < all.prompt.find("Needs work"));
        let issue = handoff(
            &json!({"number":8,"title":"任务","labels":{"nodes":[{"name":"bug"}]},"body":"日".repeat(2000)}),
            true,
            Intent::Work,
            true,
        );
        assert!(issue.pr.is_none());
        assert_eq!(issue.branch, "issue-8");
        assert_eq!(issue.prompt.matches('日').count(), 1800);
    }
}
