use super::*;
use std::time::{Duration, Instant};

fn note() -> Comment {
    Comment {
        file: "notes.txt".into(),
        line: Some(9),
        old: true,
        hunk: Some(0),
        text: "Review the old line".into(),
        at: 123,
    }
}

#[test]
fn match_only_unmerged_index_pairs_and_preserve_old_line_locations() {
    let mut row = Change {
        path: "merge.txt".into(),
        previous: None,
        index: 0,
        work: 0,
    };
    for (pair, expected) in [
        (b"UU", true),
        (b"AA", true),
        (b"DD", true),
        (b"AU", true),
        (b"UA", true),
        (b"DU", true),
        (b"UD", true),
        (b"MM", false),
        (b"??", false),
        (b" D", false),
        (b"D ", false),
        (b"R ", false),
    ] {
        (row.index, row.work) = (pair[0], pair[1]);
        assert_eq!(conflict(&row), expected, "{pair:?}");
    }
    assert_eq!(
        comments_prompt(Lang::En, &[note()]),
        "Please address these review comments:\n- notes.txt:9 (old) hunk 1: Review the old line"
    );
}

#[test]
#[ignore = "requires the bundled worker; run native/qa/check.py"]
fn review_preflight_refusal_preserves_saved_notes_draft_and_attachments_for_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let (paths, project, service) = crate::tests::gui_fixture(&tmp.path().canonicalize().unwrap());
    let ctx = egui::Context::default();
    let mut app = App::create(&ctx, paths.clone(), Some(project.clone()), None, None).unwrap();
    app.edit_comments(|notes| notes.push(note())).unwrap();
    let idx = app.selected.unwrap();
    app.command(
        json!({"type":"set_model", "provider":"fixture", "modelId":"removed-before-send"}),
        &ctx,
    )
    .unwrap();
    let attachment = project.join("local only.txt");
    std::fs::write(&attachment, "private attachment").unwrap();
    app.chats[idx].draft = "Unsent message".into();
    app.chats[idx].attachments.push(attachment.clone());
    for _ in 0..2 {
        app.send_review(&ctx, Request::Comments).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.chats[idx].review_send.is_some() {
            assert!(Instant::now() < deadline, "No worker preflight result");
            std::thread::sleep(Duration::from_millis(10));
            app.poll(&ctx);
        }
        assert!(app.chats[idx].review_send_failed);
        assert!(!app.chats[idx].busy);
        assert_eq!(app.chats[idx].draft, "Unsent message");
        assert_eq!(app.chats[idx].attachments, [attachment.clone()]);
        assert_eq!(app.review.comments, [note()]);
        let persisted =
            storage::read_object(&paths.desktop.join("native-review-comments.json")).unwrap();
        assert_eq!(persisted[project.to_str().unwrap()], json!([note()]));
    }
    assert!(
        service
            .recv_timeout(Duration::from_millis(100))
            .unwrap()
            .is_none()
    );
}
