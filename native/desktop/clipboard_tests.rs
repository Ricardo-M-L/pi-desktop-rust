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
    // Keep the fixture available when the key is released in a later input frame.
    // The text-bearing paste must stage exactly one rich payload.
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

    h.get_by_role_and_label(Role::TextInput, "Search sessions").click();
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
fn image_only_paste_supplies_path_when_control_releases_before_v_and_read_returns_image() {
    verify_model_read(false);
}

#[test]
#[ignore = "requires bundled pi-runtime and an isolated loopback model; run native/qa/check.py"]
fn real_worker_receives_screenshot_inside_unicode_text_then_reads_it() {
    verify_model_read(true);
}

fn verify_model_read(in_selection: bool) {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, server) = gui_fixture(&temp.path().canonicalize().unwrap());
    storage::edit_object(&paths.agent.join("models.json"), |m| {
        m.get_mut("providers").unwrap()["fixture"]["models"][0]["input"] = json!(["text", "image"]);
    })
    .unwrap();
    let image_dir = paths.desktop.join("clipboard-images");
    let mut h = harness(paths, &project);
    let bytes = png();
    if in_selection {
        h.event(egui::Event::Text("头👩‍💻替换尾".into()));
        h.key_press(egui::Key::ArrowLeft);
        for _ in 0..2 {
            h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
        }
        h.step();
    }
    h.input_mut()
        .events
        .push(egui::Event::Paste(if in_selection {
            "说明".into()
        } else {
            String::new()
        }));
    // Enter is in the very same input frame as the paste. The worker must wait for
    // the pending atomic write even before the UI has polled the encoder.
    fixture_payload(&h.ctx, encoded(&bytes));
    let event = |key, pressed, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    };
    h.input_mut().events.extend([
        event(egui::Key::V, false, egui::Modifiers::NONE),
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
    let text = match &users[0]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            assert!(parts.iter().all(|p| p["type"] == "text"));
            parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<String>()
        }
        other => panic!("Unexpected first user message {other}"),
    };
    let staged: Vec<_> = fs::read_dir(&image_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "png"))
        .collect();
    assert_eq!(staged.len(), 1);
    let path = &staged[0];
    assert!(path.is_absolute() && path.is_file());
    let expected = if in_selection {
        format!("头👩‍💻 {} 说明尾", path.display())
    } else {
        path.display().to_string()
    };
    assert_eq!(text, expected);
    assert_eq!(fs::read(path).unwrap(), bytes);
    let chunk = |delta: Value, finish_reason: Value| {
        json!({
            "id":"clipboard-read","object":"chat.completion.chunk","created":1,"model":"local",
            "choices":[{"index":0,"delta":delta,"finish_reason":finish_reason}]
        })
    };
    let call = json!({"tool_calls":[{"index":0,"id":"clipboard-read-1","type":"function",
        "function":{"name":"read","arguments":json!({"path":path}).to_string()}}]});
    let stream = [
        chunk(json!({"role":"assistant"}), Value::Null),
        chunk(call, Value::Null),
        chunk(json!({}), json!("tool_calls")),
    ]
    .iter()
    .map(|v| format!("data: {v}\n\n"))
    .collect::<String>()
        + "data: [DONE]\n\n";
    request
        .respond(tiny_http::Response::from_string(stream).with_header(
            tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
        ))
        .unwrap();
    let mut request = server
        .recv_timeout(Duration::from_secs(15))
        .unwrap()
        .expect("model did not receive the real read tool result");
    let after: Value = serde_json::from_reader(request.as_reader()).unwrap();
    let messages = after["messages"].as_array().unwrap();
    let tool = messages
        .iter()
        .position(|m| m["role"] == "tool")
        .expect("read tool response");
    let images: Vec<_> = messages[tool..]
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter(|p| p["type"] == "image_url")
        .collect();
    assert_eq!(images.len(), 1);
    let url = images[0]["image_url"]["url"].as_str().unwrap();
    assert_eq!(
        STANDARD
            .decode(url.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap(),
        bytes
    );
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

fn payload(h: &mut Harness<'_, App>) -> String {
    let c = &mut h.state_mut().chats[0];
    c.inline.payload(&c.draft)
}

#[test]
fn paste_replaces_unicode_selection_in_order_and_undo_restores_the_selection() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let one = project.join("截图 一.txt");
    let two = project.join("notes.md");
    let mut h = harness(paths, &project);

    h.event(egui::Event::Text("起😀待替换终".into()));
    h.key_press(egui::Key::ArrowLeft);
    for _ in 0..3 {
        h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    }
    h.step();
    let files = || Payload::Files(vec![one.clone(), two.clone()]);
    pair(&mut h, "中文批注", files);
    assert_eq!(h.state().chats[0].draft, "起😀中文批注终");
    let expected = format!(
        "起😀 {} {} 中文批注终",
        crate::files::reference(&one, None),
        crate::files::reference(&two, None)
    );
    assert_eq!(payload(&mut h), expected);
    h.key_press_modifiers(paste_modifiers(), egui::Key::Z);
    h.step();
    assert_eq!(payload(&mut h), "起😀待替换终");
    assert!(h.state().chats[0].attachments.is_empty());
    let redo = egui::Modifiers {
        shift: true,
        ..paste_modifiers()
    };
    h.key_press_modifiers(redo, egui::Key::Z);
    h.step();
    assert_eq!(payload(&mut h), expected);
    assert_eq!(h.state().chats[0].attachments, [one, two]);
}

#[test]
fn file_insertion_survives_branch_and_rejected_prompt_with_a_new_rich_draft() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let mut h = harness(paths, &project);
    let first = project.join("first.txt");
    let second = project.join("second.txt");
    h.event(egui::Event::Text("甲乙".into()));
    h.key_press(egui::Key::ArrowLeft);
    h.step();
    pair(&mut h, "", || Payload::Files(vec![first.clone()]));
    let first_payload = format!("甲 {} 乙", crate::files::reference(&first, None));
    assert_eq!(payload(&mut h), first_payload);
    let snapshot = {
        let c = &mut h.state_mut().chats[0];
        let req =
            json!({"text":c.draft,"files":c.attachments,"inline":c.inline.positions(&c.draft)});
        c.file = Some(project.join("source.jsonl"));
        c.preserve_fork_source();
        let orig = c.fork_origin.as_mut().unwrap();
        assert_eq!(orig.inline.payload(&orig.draft), first_payload);
        assert_eq!(orig.attachments, [first.clone()]);
        req
    };
    assert_eq!(payload(&mut h), "");
    h.run_steps(2);
    pair(&mut h, "new", || Payload::Files(vec![second.clone()]));
    h.state_mut().chats[0].restore_prompt(&snapshot);
    assert_eq!(
        payload(&mut h),
        format!(
            "{first_payload}\n{} new",
            crate::files::reference(&second, None)
        )
    );
    let c = &mut h.state_mut().chats[0];
    c.draft.insert_str(0, "queued first\n");
    assert_eq!(
        c.inline.payload(&c.draft),
        format!(
            "queued first\n{first_payload}\n{} new",
            crate::files::reference(&second, None)
        )
    );
    assert_eq!(c.attachments, [first, second]);
}

#[test]
fn paste_keeps_literal_private_use_characters_and_unicode_whitespace_around_the_chip() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let mut h = harness(paths, &project);
    let file = project.join("short.txt");
    h.event(egui::Event::Text("左\u{f0000}\u{3000}右".into()));
    h.key_press(egui::Key::ArrowLeft);
    h.step();
    pair(&mut h, "\u{a0}注\u{f0000}", || {
        Payload::Files(vec![file.clone()])
    });
    assert_eq!(
        payload(&mut h),
        format!(
            "左\u{f0000}\u{3000}{}\u{a0}注\u{f0000}右",
            crate::files::reference(&file, None)
        )
    );
}

#[test]
fn immediately_backspacing_a_pasted_chip_and_undoing_restores_its_path() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let mut h = harness(paths, &project);
    let file = project.join("one.txt");
    fixture_payload(&h.ctx, Payload::Files(vec![file.clone()]));
    h.key_up_modifiers(egui::Modifiers::NONE, egui::Key::V);
    h.step();
    assert!(h.state().chats[0].attachments.is_empty());
    h.event(egui::Event::Paste(String::new()));
    h.step();
    h.key_press(egui::Key::Backspace);
    h.step();
    assert!(h.state().chats[0].attachments.is_empty());
    h.key_press_modifiers(paste_modifiers(), egui::Key::Z);
    h.step();
    assert_eq!(payload(&mut h), crate::files::reference(&file, None));
}

#[test]
fn line_reference_replaces_selection_as_one_chip_and_copy_cut_undo_keep_the_range() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let mut h = harness(paths, &project);
    h.event(egui::Event::Text("前😀后".into()));
    h.key_press(egui::Key::ArrowLeft);
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    h.step();
    let ctx = h.ctx.clone();
    let chat = &mut h.state_mut().chats[0];
    let file = project.join("路径 空格/files notes.ts");
    chat.insert_line_ref(
        &ctx,
        crate::completions::editor_id(0),
        &file,
        7,
        Some(11),
        "   let   x\t= 2;  ",
    );
    let reference = "@路径 空格/files notes.ts:7-11";
    assert_eq!(
        chat.inline.line_chip(0),
        Some((
            "files notes.ts:7-11".into(),
            "路径 空格/files notes.ts:7-11\nlet x = 2;".into()
        ))
    );
    assert_eq!(chat.draft, "前后");
    assert_eq!(payload(&mut h), format!("前 {reference} 后"));
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    h.step();
    for event in [egui::Event::Copy, egui::Event::Cut] {
        h.event(event);
        h.step();
        assert!(
            h.output().platform_output.commands.iter().any(
                |command| matches!(command, egui::OutputCommand::CopyText(s) if s == reference)
            )
        );
    }
    assert_eq!(payload(&mut h), "前后");
    h.key_press_modifiers(paste_modifiers(), egui::Key::Z);
    h.step();
    assert_eq!(payload(&mut h), format!("前 {reference} 后"));
    h.get_by_label("× files notes.ts:7-11").click();
    h.run_steps(2);
    assert_eq!(payload(&mut h), "前后");
    h.key_press_modifiers(paste_modifiers(), egui::Key::Z);
    h.step();
    assert_eq!(payload(&mut h), format!("前 {reference} 后"));
}

#[test]
fn line_reference_recovery_preserves_offset_metadata_duplicates_and_legacy_attachments() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let mut h = harness(paths, &project);
    let ctx = h.ctx.clone();
    let id = crate::completions::editor_id(0);
    let chat = &mut h.state_mut().chats[0];
    let path = project.join("a b.js");
    chat.insert_line_ref(&ctx, id, &path, 12, None, "line one");
    chat.insert_line_ref(&ctx, id, &path, 25, Some(25), &"好".repeat(112));
    chat.insert_line_ref(&ctx, id, &path, 0, None, "");
    let snapshot = json!({"text":chat.draft,"files":chat.attachments,"inline":chat.inline.positions(&chat.draft)});
    assert_eq!(
        snapshot["inline"][1]["snippet"].as_str().unwrap(),
        format!("{}…", "好".repeat(100))
    );
    assert_eq!(snapshot["inline"][1]["endLine"], 25);
    chat.inline.reset();
    chat.attachments.clear();
    chat.draft = "后文".into();
    chat.restore_prompt(&snapshot);
    assert_eq!(
        chat.inline.payload(&chat.draft),
        "@a b.js:12 @a b.js:25\n后文"
    );
    chat.remove_attachment(0);
    assert_eq!(chat.inline.payload(&chat.draft), "@a b.js:25\n后文");
    chat.restore_prompt(
        &json!({"text":"首尾","files":["legacy.txt"],"inline":[{"at":3,"path":"legacy.txt"}]}),
    );
    assert_eq!(
        chat.inline.payload(&chat.draft),
        "首 @legacy.txt 尾\n@a b.js:25\n后文"
    );
}
