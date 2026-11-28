use crate::{app::App, storage::Paths};
use eframe::egui;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use std::{
    fs, thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires the native worker; run native/qa/check.py"]
fn queue_edit_during_stream_and_stop_restore_to_owning_composer() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let project = root.join("project");
    let paths = Paths {
        agent: root.join("agent"),
        desktop: root.join("desktop"),
    };
    fs::create_dir(&project).unwrap();
    fs::create_dir(&paths.agent).unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let provider = json!({
        "baseUrl": format!("http://{}/v1",server.server_addr()),
        "api": "openai-completions", "apiKey": "fixture",
        "models": [{"id":"mock","name":"mock","contextWindow":12000,"maxTokens":512}]
    });
    fs::write(
        paths.agent.join("models.json"),
        json!({"providers":{"test":provider}}).to_string(),
    )
    .unwrap();
    fs::write(
        paths.settings(),
        json!({"defaultProvider":"test","defaultModel":"mock","defaultThinkingLevel":"off"})
            .to_string(),
    )
    .unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 840.))
        .build_eframe(|cc| App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap());
    h.run_steps(2);
    let ctx = h.ctx.clone();
    let chat = h.state().selected.unwrap();
    let send = |app: &mut App, text: &str, follow_up: bool| {
        app.chats[chat].draft = text.into();
        app.send(&ctx, follow_up).unwrap();
    };
    send(h.state_mut(), "working", false);
    // Keep the model call open, so every queued message and the abort use a live worker.
    let _active_request = server
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    send(h.state_mut(), "duplicate", true);
    send(h.state_mut(), "方向一", false);
    send(h.state_mut(), "duplicate", false);
    send(h.state_mut(), "follow-up", true);
    let until = |h: &mut Harness<'_, App>, check: &dyn Fn(&App) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !check(h.state()) {
            let c = &h.state().chats[chat];
            assert!(
                Instant::now() < deadline,
                "busy={}, queue={:?}, draft={:?}, worker error={:?}, UI error={:?}",
                c.busy,
                c.queued,
                c.draft,
                c.error,
                h.state().error
            );
            thread::sleep(Duration::from_millis(8));
            h.step();
        }
    };
    until(&mut h, &|app| {
        app.chats[chat].queued == ["方向一", "duplicate", "duplicate", "follow-up"]
    });
    assert_eq!(h.state().chats[chat].steering_count, 2);
    h.run_steps(2);
    h.get_by_label("steer · 方向一");
    h.get_by_label("queued · duplicate");
    h.get_by_role(egui::accesskit::Role::MultilineTextInput)
        .click();
    h.run_steps(2);
    h.state_mut().chats[chat].draft = "  my draft  ".into();
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::ArrowUp);
    until(&mut h, &|app| {
        app.chats[chat].draft == "方向一\nduplicate\nduplicate\nfollow-up\nmy draft"
    });
    assert!(h.state().chats[chat].busy);
    assert!(h.state().chats[chat].queued.is_empty());
    send(h.state_mut(), "later", true);
    send(h.state_mut(), "first", false);
    until(&mut h, &|app| app.chats[chat].queued == ["first", "later"]);
    h.state_mut().chats[chat].draft = "saved".into();
    h.get_by_label("Stop").click();
    h.step();
    h.state_mut().new_chat().unwrap();
    let other = h.state().selected.unwrap();
    assert_ne!(other, chat);
    h.state_mut().chats[other].draft = "other chat".into();
    until(&mut h, &|app| {
        let c = &app.chats[chat];
        !c.busy && c.queued.is_empty() && c.draft == "first\nlater\nsaved"
    });
    assert_eq!(h.state().chats[other].draft, "other chat");
    assert!(h.state().chats[other].worker.is_none());
}
