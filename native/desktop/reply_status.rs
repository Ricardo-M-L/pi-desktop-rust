use crate::{
    app::Lang,
    conversation::Chat,
    sessions::{Part, Row},
    timeline::row_at,
};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interrupted {
    Empty,
    Provider(String),
    Partial,
}

impl Interrupted {
    pub fn from_message(row: &Row, msg: &Value) -> Option<Box<Self>> {
        if row.role != "assistant" {
            return None;
        }
        let failed = matches!(
            msg["stopReason"].as_str(),
            Some("error" | "interrupted" | "aborted")
        );
        if !row.text.trim().is_empty()
            || row
                .parts
                .iter()
                .any(|p| matches!(p, Part::Thinking(t) if !t.trim().is_empty()))
        {
            return failed.then(|| Box::new(Self::Partial));
        }
        if row
            .parts
            .iter()
            .any(|p| matches!(p, Part::Tool { .. } | Part::Image(_)))
        {
            return None;
        }
        let detail = msg["errorMessage"]
            .as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        let state = match (msg["stopReason"].as_str(), detail) {
            (Some("error"), Some(detail)) => Self::Provider(detail.into()),
            _ => Self::Empty,
        };
        Some(Box::new(state))
    }

    pub fn banner(&self, lang: Lang, row: &Row) -> Option<String> {
        match self {
            Self::Empty => Some(
                lang.t(
                    "Incomplete reply — rewind to continue",
                    "回复未完成，可回退继续",
                    "Ответ не завершён — откатитесь, чтобы продолжить",
                )
                .into(),
            ),
            Self::Provider(error) => Some(match lang {
                Lang::En => {
                    format!("Reply failed: {error} — send a message to continue, or rewind")
                }
                Lang::Zh => format!("回复失败：{error}，可直接发消息继续，或回退"),
                Lang::Ru => format!(
                    "Ответ не получился: {error} — отправьте сообщение, чтобы продолжить, или откатитесь"
                ),
            }),
            Self::Partial if row.text.trim().is_empty() => Some(
                lang.t("Incomplete reply", "回复未完成", "Ответ не завершён")
                    .into(),
            ),
            Self::Partial => None,
        }
    }
}

/// Only scan a branch if its visible page contains an empty, interrupted reply.
/// Keep successful retries out of the timeline while retaining every entry in the tree.
pub fn superseded(history: &crate::sessions::Transcript, tail: &[Row]) -> Vec<usize> {
    let total = history.active.len() + tail.len();
    let mut hidden = Vec::new();
    let mut continued = false;
    for ordinal in (0..total).rev() {
        let Some(row) = row_at(history, tail, ordinal) else {
            continue;
        };
        match row.role.as_str() {
            "user" => continued = false,
            "assistant" => match row.interrupted.as_deref() {
                None => continued = true,
                Some(Interrupted::Empty | Interrupted::Provider(_)) if continued => {
                    hidden.push(ordinal)
                }
                _ => {}
            },
            _ => {}
        }
    }
    hidden.reverse();
    hidden
}

pub fn rewind_target<'a>(chat: &'a Chat, ordinal: usize, row: &'a Row) -> &'a str {
    if matches!(
        row.interrupted.as_deref(),
        Some(Interrupted::Provider(_) | Interrupted::Empty)
    ) {
        for prior in (0..ordinal)
            .rev()
            .filter_map(|i| row_at(&chat.history, &chat.tail, i))
        {
            if prior.role == "user" && !prior.id.is_empty() {
                return &prior.id;
            }
        }
    }
    &row.id
}
#[derive(Debug)]
pub enum Retry {
    Waiting { attempt: u64, maximum: u64 },
    Failed(String),
}

impl Retry {
    pub fn label(&self, lang: Lang) -> String {
        match self {
            Self::Waiting { attempt, maximum } => match lang {
                Lang::En => format!("Retrying ({attempt}/{maximum})"),
                Lang::Zh => format!("正在重试（{attempt}/{maximum}）"),
                Lang::Ru => format!("Повтор ({attempt} из {maximum})"),
            },
            Self::Failed(error) => {
                let label = lang.t("Retry failed", "重试失败", "Повтор не удался");
                if error.is_empty() {
                    label.into()
                } else {
                    format!("{label} · {error}")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::App, tests::gui_fixture};
    use eframe::egui;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use std::{
        fs,
        io::Write,
        time::{Duration, Instant},
    };

    #[test]
    #[ignore = "requires the built Rust worker"]
    fn native_provider_retries_and_keeps_the_last_error_after_reopening() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        let temp = tempfile::tempdir().unwrap();
        let (paths, project, server) = gui_fixture(&temp.path().canonicalize().unwrap());
        let settings = paths.agent.join("settings.json");
        let mut config: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        config["retry"] =
            json!({"enabled":true,"maxRetries":1,"baseDelayMs":5,"provider":{"maxRetries":0}});
        fs::write(&settings, serde_json::to_vec(&config).unwrap()).unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let requests = count.clone();
        let stop = done.clone();
        let model = std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(req) = server.recv_timeout(Duration::from_millis(100)).unwrap() {
                    requests.fetch_add(1, Ordering::Relaxed);
                    let response = tiny_http::Response::from_string(
                        json!({"error":{"message":"Request timed out.","type":"server_error"}})
                            .to_string(),
                    )
                    .with_status_code(503)
                    .with_header(
                        tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                    );
                    let _ = req.respond(response);
                }
            }
        });
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280., 800.))
            .build_eframe(|cc| {
                App::create(&cc.egui_ctx, paths, Some(project.clone()), None, None).unwrap()
            });
        h.run_steps(3);
        h.event(egui::Event::Text("fail me".into()));
        h.key_press(egui::Key::Enter);
        let deadline = Instant::now() + Duration::from_secs(25);
        let id = h.state().selected.unwrap();
        while Instant::now() < deadline {
            h.run_steps(2);
            if matches!(h.state().chats[id].retry, Some(Retry::Failed(_)))
                && !h.state().chats[id].busy
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        done.store(true, Ordering::Relaxed);
        model.join().unwrap();
        assert!(
            count.load(Ordering::Relaxed) >= 2,
            "the model must actually receive a retry"
        );
        let chat = &h.state().chats[id];
        assert!(
            matches!(chat.retry, Some(Retry::Failed(_))),
            "terminal retry state missing: {:?}",
            chat.retry
        );
        h.get_by_label_contains("Retry failed");
        let transcript =
            crate::sessions::Transcript::load(chat.file.as_ref().unwrap(), &project).unwrap();
        let leaf = &transcript.rows[*transcript.active.last().unwrap()];
        assert!(
            matches!(leaf.interrupted.as_deref(),Some(Interrupted::Provider(reason)) if reason.contains("Request timed out.")),
            "{:?}",
            leaf.interrupted
        );
    }

    #[test]
    fn restored_history_shows_provider_failure_only_until_that_turn_makes_progress() {
        let temp = tempfile::tempdir().unwrap();
        let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
        let session = project.join("reply-status.jsonl");
        let mut file = fs::File::create(&session).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"session","version":3,"id":"local","cwd":project})
        )
        .unwrap();
        let mut parent = None;
        let failed = |message| json!({"role":"assistant","content":[],"stopReason":"error","errorMessage":message});
        for (id, message) in [
            ("u1", json!({"role":"user","content":"Retry successfully"})),
            ("fail1", failed("Temporary rate limit")),
            (
                "tool",
                json!({"role":"assistant","stopReason":"toolUse","content":[{"type":"toolCall","id":"c","name":"read","arguments":{}}]}),
            ),
            (
                "ok",
                json!({"role":"assistant","content":"Result received.","stopReason":"stop"}),
            ),
            ("u2", json!({"role":"user","content":"Fail this turn"})),
            ("fail2", failed("Request timed out.")),
        ] {
            writeln!(
                file,
                "{}",
                json!({"type":"message","id":id,"parentId":parent,"message":message})
            )
            .unwrap();
            parent = Some(id);
        }
        drop(file);
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280., 800.))
            .build_eframe(|cc| {
                App::create(&cc.egui_ctx, paths, Some(project), Some(session), None).unwrap()
            });
        let expected = "Reply failed: Request timed out. — send a message to continue, or rewind";
        let deadline = Instant::now() + Duration::from_secs(5);
        while h.query_by_label(expected).is_none() && Instant::now() < deadline {
            h.run_steps(2);
            std::thread::sleep(Duration::from_millis(10));
        }
        h.get_by_label(expected);
        assert!(h.query_by_label_contains("Temporary rate limit").is_none());
        assert!(h.query_by_label_contains("Incomplete reply").is_none());
        let chat = &h.state().chats[h.state().selected.unwrap()];
        let failed = row_at(&chat.history, &chat.tail, 5).unwrap();
        assert_eq!(rewind_target(chat, 5, failed), "u2");
        assert!(
            row_at(&chat.history, &chat.tail, 2)
                .unwrap()
                .interrupted
                .is_none()
        );
        assert_eq!(
            rewind_target(chat, 2, row_at(&chat.history, &chat.tail, 2).unwrap()),
            "tool"
        );
    }
}
