use super::*;
use crate::tests::{gui_fixture, gui_reply};
use egui_kittest::{Harness, kittest::Queryable};
use std::time::{Duration, Instant};

#[test]
fn message_ids_and_prefills_do_not_overwrite_unrelated_data() {
    let mut tail = vec![Row {
        role: "user".into(),
        ..Default::default()
    }];
    stored(&mut tail, &json!({"entryId":"wrong","role":"assistant"}));
    assert!(tail[0].id.is_empty());
    stored(&mut tail, &json!({"entryId":"right","role":"user"}));
    stored(&mut tail, &json!({"entryId":"other","role":"user"}));
    assert_eq!(tail[0].id, "right");

    let original = json!({"draft":"unfinished"});
    let mut draft = String::from("unfinished");
    prefill(&mut draft, Some(&original), "previous question");
    assert_eq!(draft, "previous question\n\nunfinished");
    draft = "typed while waiting".into();
    prefill(&mut draft, Some(&original), "previous question");
    assert_eq!(draft, "typed while waiting");
    draft.clear();
    prefill(&mut draft, Some(&original), "previous question");
    assert!(draft.is_empty());
}

#[test]
fn hover_copies_verbatim_and_assistant_context_menu_has_no_fork() {
    let row = Row {
        id: "answer".into(),
        role: "assistant".into(),
        text: "**literal**\nsecond line".into(),
        ..Default::default()
    };
    let mut h = Harness::builder().build_ui(|ui| {
        let message = ui.label("assistant row");
        controls(ui, &message, &row, false, false, Lang::En);
    });
    h.get_by_label("assistant row").hover();
    h.step();
    h.get_by_label("Copy").click();
    h.step();
    assert!(h.output().platform_output.commands.iter().any(
        |command| matches!(command, egui::OutputCommand::CopyText(text) if text == &row.text)
    ));
    h.get_by_label("assistant row").click_secondary();
    h.run_steps(2);
    assert!(h.query_by_label("Rewind to this message").is_some());
    assert!(h.query_by_label("Fork").is_none());
}

fn wait_for(h: &mut Harness<'_, App>, condition: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !condition(h.state()) {
        assert!(
            Instant::now() < deadline,
            "worker waiting: {} / {}",
            h.state().error,
            h.state().chats[0].error
        );
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
}

fn send(h: &mut Harness<'_, App>, text: &str) {
    h.state_mut().chats[0].draft = text.into();
    h.step();
    h.get_by_label("Send").click();
    h.run_steps(2);
}

fn hover(h: &mut Harness<'_, App>, label: &str) {
    h.get_all_by_label(label).last().unwrap().hover();
    h.run_steps(2);
}

fn next_request(server: &tiny_http::Server) -> (tiny_http::Request, Value) {
    let mut request = server
        .recv_timeout(Duration::from_secs(15))
        .unwrap()
        .expect("local model request");
    let body = serde_json::from_reader(request.as_reader()).unwrap();
    (request, body)
}

#[test]
#[ignore = "requires bundled pi-runtime and a loopback model; run native/qa/check.py"]
fn busy_rewind_resends_on_new_branch_and_fork_preserves_source_draft() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (paths, project, server) = gui_fixture(&root);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 850.))
        .build_eframe(|cc| App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap());
    h.run_steps(3);
    send(&mut h, "first branch question");
    let (req, _) = next_request(&server);
    gui_reply(req, "original branch answer");
    wait_for(&mut h, |app| {
        !app.chats[0].busy && app.chats[0].history.turns.len() == 1
    });
    let source = h.state().chats[0].file.clone().unwrap();

    send(&mut h, "second busy question");
    let (held, _) = next_request(&server);
    wait_for(&mut h, |app| {
        app.chats[0]
            .tail
            .iter()
            .any(|r| r.text == "second busy question" && !r.id.is_empty())
    });
    hover(&mut h, "first branch question");
    h.get_by_label("Rewind").click();
    h.run_steps(2);
    wait_for(&mut h, |app| {
        let c = &app.chats[0];
        !c.busy && !c.navigating() && c.draft == "first branch question"
    });
    let rewound = &h.state().chats[0];
    assert!(
        !rewound
            .history
            .active
            .iter()
            .any(|&i| { matches!(rewound.history.rows[i].role.as_str(), "user" | "assistant") }),
        "leaf {:?}, active {:?}",
        rewound.leaf,
        rewound
            .history
            .active
            .iter()
            .map(|&i| (&rewound.history.rows[i].role, &rewound.history.rows[i].text))
            .collect::<Vec<_>>()
    );
    drop(held);
    send(&mut h, "revised branch question");
    let (req, body) = next_request(&server);
    let users: Vec<_> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .collect();
    assert_eq!(users.len(), 1);
    assert!(
        users[0]["content"]
            .to_string()
            .contains("revised branch question")
    );
    gui_reply(req, "revised branch answer");
    wait_for(&mut h, |app| {
        app.chats[0]
            .history
            .rows
            .iter()
            .any(|r| r.text == "revised branch answer")
    });
    let c = &h.state().chats[0];
    assert_eq!(c.file.as_ref(), Some(&source));
    assert!(
        c.history
            .rows
            .iter()
            .any(|r| r.text == "original branch answer" && !r.on_path)
    );
    assert!(
        c.history
            .rows
            .iter()
            .any(|r| r.text == "revised branch answer" && r.on_path)
    );

    let attachment = root.join("unsubmitted-notes.txt");
    h.state_mut().chats[0].attachments.push(attachment.clone());
    h.state_mut().chats[0].draft = "source scratch text".into();
    hover(&mut h, "revised branch question");
    h.get_by_label("Fork").click();
    h.run_steps(2);
    wait_for(&mut h, |app| {
        app.chats.len() == 2 && app.chats[0].file.as_ref().is_some_and(|f| f != &source)
    });
    let fork = &h.state().chats[0];
    assert_eq!(fork.draft, "revised branch question");
    assert!(fork.attachments.is_empty());
    let original = &h.state().chats[1];
    assert_eq!(original.file.as_ref(), Some(&source));
    assert_eq!(original.draft, "source scratch text");
    assert_eq!(original.attachments, [attachment]);
}
