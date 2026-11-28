use crate::{
    app::App,
    clipboard::{Payload, fixture_payload},
    clipboard_html::ClipboardImage,
    storage,
    tests::{gui_fixture, gui_reply},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, accesskit::Role};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use std::{
    fs,
    io::Cursor,
    path::Path,
    time::{Duration, Instant},
};

fn harness(paths: storage::Paths, project: &Path) -> Harness<'static, App> {
    let project = project.to_owned();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 840.))
        .build_eframe(move |cc| {
            App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap()
        });
    h.run_steps(3);
    h.get_by_role(Role::MultilineTextInput).click();
    h.run_steps(2);
    h
}
fn png() -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    let image = image::RgbaImage::from_pixel(3, 2, image::Rgba([12, 34, 56, 255]));
    image
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    cursor.into_inner()
}
fn encoded(data: &[u8]) -> Payload {
    Payload::Encoded(ClipboardImage {
        bytes: data.to_vec(),
        mime: "image/png",
        extension: "png",
    })
}
fn paste_modifiers() -> egui::Modifiers {
    egui::Modifiers {
        command: true,
        mac_cmd: cfg!(target_os = "macos"),
        ctrl: !cfg!(target_os = "macos"),
        ..Default::default()
    }
}
fn release(h: &mut Harness<'_, App>, payload: Payload) {
    fixture_payload(&h.ctx, payload);
    h.key_up_modifiers(paste_modifiers(), egui::Key::V);
    h.step();
}
fn pair(h: &mut Harness<'_, App>, plain: &str, rich: impl Fn() -> Payload) {
    // Native integrations deliver a Paste event for text and a V release for the same
    // shortcut. Give both halves the same clipboard contents and exercise distinct UI frames.
    fixture_payload(&h.ctx, rich());
    h.event(egui::Event::Paste(plain.into()));
    h.step();
    release(h, rich());
    h.run_steps(2);
}
fn until(h: &mut Harness<'_, App>, what: &str, condition: impl Fn(&App) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !condition(h.state()) {
        assert!(
            Instant::now() < end,
            "waiting for {what}: {} / {}",
            h.state().error,
            h.state().chats[0].error
        );
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
}

#[test]
fn compositor_pastes_file_metadata_and_plain_text_once_without_stealing_sidebar_focus() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let file = project.join("clipboard fixture.txt");
    fs::write(&file, "from the file list").unwrap();
    let mut h = harness(paths, &project);
    pair(&mut h, "Caption for file", || {
        Payload::Files(vec![file.clone()])
    });
    until(&mut h, "file chip", |app| {
        app.chats[0].attachments.contains(&file)
    });
    assert_eq!(h.state().chats[0].attachments, [file.clone()]);
    assert_eq!(h.state().chats[0].draft, "Caption for file");

    pair(&mut h, " — plain clipboard text", || {
        Payload::Files(Vec::new())
    });
    assert_eq!(
        h.state().chats[0].draft,
        "Caption for file — plain clipboard text"
    );
    assert_eq!(h.state().chats[0].attachments, [file.clone()]);

    h.get_by_role(Role::TextInput).click();
    h.run_steps(2);
    let bytes = png();
    pair(&mut h, "sidebar search", || encoded(&bytes));
    assert_eq!(h.state().sidebar_data.search, "sidebar search");
    assert_eq!(
        h.state().chats[0].draft,
        "Caption for file — plain clipboard text"
    );
    assert_eq!(h.state().chats[0].attachments, [file]);
}

#[test]
fn paste_event_and_v_release_only_stage_one_encoded_image_with_its_caption() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let profile = paths.desktop.clone();
    let mut h = harness(paths, &project);
    let bytes = png();
    pair(&mut h, "Explain this picture", || encoded(&bytes));
    until(&mut h, "encoded image paste", |app| {
        app.chats[0]
            .attachments
            .first()
            .is_some_and(|path| path.is_file())
            && app.chats[0].pending_images.is_empty()
    });
    let chat = &h.state().chats[0];
    assert_eq!(chat.draft, "Explain this picture");
    assert_eq!(chat.attachments.len(), 1);
    let image = &chat.attachments[0];
    assert_eq!(fs::read(image).unwrap(), bytes);
    // A second decoder invocation would mint a new temporary path even for identical bytes.
    let image_dir = image.parent().unwrap();
    assert!(
        image_dir.starts_with(&profile),
        "use the isolated desktop image store"
    );
    assert_eq!(
        fs::read_dir(image_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "png"))
            .count(),
        1
    );
}

#[test]
#[ignore = "requires bundled pi-runtime and an isolated loopback model; run native/qa/check.py"]
fn image_only_v_release_supplies_readable_path_and_image_to_real_worker() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, server) = gui_fixture(&temp.path().canonicalize().unwrap());
    storage::edit_object(&paths.agent.join("models.json"), |m| {
        m.get_mut("providers").unwrap()["fixture"]["models"][0]["input"] = json!(["text", "image"]);
    })
    .unwrap();
    let image_dir = paths.desktop.join("clipboard-images");
    let mut h = harness(paths, &project);
    let bytes = png();
    // Feed both native events in a single input frame. Sending must wait for the newly
    // scheduled background write. No intervening poll or file check makes the image ready.
    fixture_payload(&h.ctx, encoded(&bytes));
    let event = |key, pressed, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    };
    h.input_mut().events.extend([
        event(egui::Key::V, false, paste_modifiers()),
        event(egui::Key::Enter, true, egui::Modifiers::NONE),
    ]);
    h.step();
    assert!(
        h.state().chats[0].busy,
        "the same-frame Enter must dispatch the prompt"
    );
    let mut request = server
        .recv_timeout(Duration::from_secs(15))
        .unwrap()
        .expect("local model did not receive the image-only message");
    let body: Value = serde_json::from_reader(request.as_reader()).unwrap();
    let users: Vec<_> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .collect();
    assert_eq!(users.len(), 1);
    let content = users[0]["content"]
        .as_array()
        .expect("multimodal user message");
    let images: Vec<_> = content
        .iter()
        .filter(|p| p["type"] == "image_url")
        .collect();
    assert_eq!(images.len(), 1);
    let actual = images[0]["image_url"]["url"]
        .as_str()
        .unwrap()
        .strip_prefix("data:image/png;base64,")
        .unwrap();
    assert_eq!(STANDARD.decode(actual).unwrap(), bytes);
    let text = content
        .iter()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let staged: Vec<_> = fs::read_dir(&image_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "png"))
        .collect();
    assert_eq!(staged.len(), 1);
    let path = &staged[0];
    assert!(path.is_absolute() && path.is_file());
    assert!(
        text.replace('\\', "/")
            .contains(&path.to_string_lossy().replace('\\', "/")),
        "user text must refer to the actual staged image"
    );
    assert_eq!(fs::read(path).unwrap(), bytes);
    gui_reply(request, "Image and workspace path received");
    until(&mut h, "worker reply", |app| {
        let c = &app.chats[0];
        !c.busy
            && c.history
                .rows
                .iter()
                .chain(&c.tail)
                .any(|r| r.text == "Image and workspace path received")
    });
    assert!(h.state().chats[0].attachments.is_empty());
}
