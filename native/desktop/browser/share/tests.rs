use super::*;
use std::{fs, sync::Arc};

fn context(title: &str) -> ContextData {
    ContextData {
        title: title.into(),
        url: "https://example.org/notes".into(),
        text: "水边\n\nNorth shore".into(),
        selection: "first\nsecond".into(),
        truncated: false,
    }
}

#[test]
fn draft_and_attachment_are_committed_together_and_use_a_safe_title() {
    let tmp = tempfile::tempdir().unwrap();
    let mut doc = context("North/北岸: survey");
    doc.truncated = true;
    let transfer = Transfer::from_context(doc, Kind::Page, tmp.path(), Lang::Zh).unwrap();
    let mut chat = Chat::new(tmp.path().into(), None, "test".into());
    chat.draft = "My draft".into();
    transfer.apply(&mut chat).unwrap();
    let path = &chat.attachments[0];
    assert_eq!(path.parent(), Some(tmp.path()));
    assert_eq!(
        file_label(path.file_name().unwrap().to_str().unwrap(), Lang::Zh),
        Some("North_北岸_ survey.md")
    );
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "# North/北岸: survey\n\nSource: https://example.org/notes (truncated)\n\n水边\n\nNorth shore"
    );
    assert_eq!(
        chat.draft,
        "My draft\n\n页面: North/北岸: survey (https://example.org/notes)"
    );
    let selection =
        Transfer::from_context(context(""), Kind::Selection, tmp.path(), Lang::En).unwrap();
    selection.apply(&mut chat).unwrap();
    assert!(chat.draft.ends_with(
        "Page: https://example.org/notes (https://example.org/notes)\n\n> first\n> second"
    ));
    assert_eq!(chat.attachments.len(), 1);
}

#[test]
fn document_logs_are_bounded_scoped_and_reset_on_navigation() {
    let first = Document::default();
    let second = Document::default();
    first.record(r#"{"kind":"tool","level":"error","message":"bad command"}"#);
    for n in 0..205 {
        first.record(&serde_json::json!({"kind":"network","level":"error","message":format!("Fail  {n}\n  here")}).to_string());
    }
    first.record(
        r#"{"kind":"console","level":"warning","message":"check","source":"example.js:9"}"#,
    );
    let report = first.caption("https://example.org/", Lang::En);
    assert_eq!(report.lines().count(), 31);
    assert_eq!(report.lines().nth(1), Some("- network: Fail 176 here"));
    assert!(report.ends_with("- warning: check (example.js:9)"));
    assert!(
        second
            .caption("https://other.example/", Lang::En)
            .ends_with("no errors or warnings")
    );
    let before = first.revision();
    first.begin();
    assert_ne!(first.revision(), before);
    assert_eq!(
        first.caption("/", Lang::Zh),
        "[浏览器日志] /: 没有错误或警告"
    );
}

#[test]
fn out_of_order_replies_preserve_click_order_and_navigation_discards_old_files() {
    let tmp = tempfile::tempdir().unwrap();
    let mut chat = Chat::new(tmp.path().into(), None, "test".into());
    let doc = Arc::new(Document::default());
    let mut senders = vec![];
    for _ in 0..3 {
        let (tx, result) = mpsc::channel();
        chat.browser_shares.push_back(Pending {
            page: Arc::downgrade(&doc),
            revision: doc.revision(),
            result,
            deadline: Instant::now() + TIMEOUT,
        });
        senders.push(tx);
    }
    senders[1]
        .send(Ok(Transfer::text("second".into())))
        .ok()
        .unwrap();
    assert!(!chat.accept_browser_shares(Lang::En));
    senders[0]
        .send(Ok(Transfer::text("first".into())))
        .ok()
        .unwrap();
    assert!(chat.accept_browser_shares(Lang::En));
    assert_eq!(chat.draft, "first\n\nsecond");
    let stale = Transfer::from_context(context("Old"), Kind::Page, tmp.path(), Lang::En).unwrap();
    senders[2].send(Ok(stale)).ok().unwrap();
    doc.begin();
    assert!(!chat.accept_browser_shares(Lang::En));
    assert!(chat.attachments.is_empty() && tmp.path().read_dir().unwrap().next().is_none());
    assert_eq!(chat.draft, "first\n\nsecond");
}

#[test]
fn utf16_limits_keep_non_bmp_characters_whole() {
    assert_eq!(utf16_prefix("海🌊A", 2), "海");
    assert_eq!(utf16_prefix("海🌊A", 3), "海🌊");
    assert_eq!(page_name(&"🌊".repeat(100)), "🌊".repeat(20));
}
