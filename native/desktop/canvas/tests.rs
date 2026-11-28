use super::*;
use eframe::egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use std::{
    thread,
    time::{Duration, Instant},
};

#[test]
fn mount_quote_pin_and_reopen_from_the_dock_launcher() {
    let tmp = tempfile::tempdir().unwrap();
    let (paths, project, _provider) = crate::tests::gui_fixture(tmp.path());
    let (next_paths, next_project) = (paths.clone(), project.clone());
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 840.))
        .build_eframe(move |cc| {
            App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap()
        });
    h.run_steps(3);
    h.get_by_label("Toggle right panel").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Open panel Canvas")
        .click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Mount live delegation tree")
        .click();
    h.run_steps(2);
    assert_eq!(h.state().canvas.model.as_ref().unwrap().surfaces.len(), 1);
    assert!(h.state().dock.shows(Dock::Canvas));
    h.get_by_label("Pin").click();
    h.run_steps(2);
    let chat = h.state().selected.unwrap();
    h.get_by_label("Quote in chat").click();
    h.run_steps(2);
    assert!(h.state().chats[chat].draft.contains("实时委派树"));
    let app = App::create(
        &egui::Context::default(),
        next_paths.clone(),
        Some(next_project),
        None,
        None,
    )
    .unwrap();
    let mut restored = app.canvas;
    let saved = restored.load(&store::file(&next_paths.desktop)).unwrap();
    assert!(saved.get("live-delegation-tree").unwrap().pinned);
    h.get_by_label("Expand").click();
    h.run_steps(2);
    assert!(h.state().canvas.expanded);
    h.get_by_label("Collapse").click();
    h.run_steps(2);
    assert!(!h.state().canvas.expanded);
}

#[test]
fn markdown_file_content_is_reloaded_and_quoted_by_the_composer() {
    let tmp = tempfile::tempdir().unwrap();
    let (paths, project, _provider) = crate::tests::gui_fixture(tmp.path());
    let file = project.join("live.md");
    std::fs::write(&file, "# First revision").unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1200., 800.))
        .build_eframe(move |cc| {
            App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap()
        });
    let chat = h.state().selected.unwrap();
    h.state_mut().canvas_tool(chat,"canvas_present",&json!({"id":"notes","title":"Release notes","kind":"markdown","payload":{"filePath":"live.md","watch":true}})).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    for title in ["First revision", "Updated release notes"] {
        while h.query_by_label(title).is_none() {
            h.run_steps(1);
            assert!(
                Instant::now() < deadline,
                "Missing watched markdown title {title}"
            );
            thread::sleep(Duration::from_millis(15));
        }
        if title == "First revision" {
            std::fs::write(&file, "# Updated release notes").unwrap();
        }
    }
    h.get_by_label("Quote in chat").click();
    h.run_steps(2);
    assert!(
        h.state().chats[chat]
            .draft
            .contains("# Updated release notes")
    );
}

#[test]
fn gallery_quotes_the_active_original_at_its_source_resolution_and_exports_its_bytes() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let tmp = tempfile::tempdir().unwrap();
    let (paths, project, _provider) = crate::tests::gui_fixture(tmp.path());
    let photo = project.join("wide.png");
    image::RgbImage::from_pixel(2048, 64, image::Rgb([8, 114, 75]))
        .save(&photo)
        .unwrap();
    let original = std::fs::read(&photo).unwrap();
    let copy = tmp.path().join("saved.png");
    super::assets::export_image(super::assets::Source::File("wide.png"), &project, &copy).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), original);
    let inline = format!("data:image/png;base64,{}", STANDARD.encode(&original));
    super::assets::export_image(super::assets::Source::Inline(&inline), &project, &copy).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), original);
    assert!(
        super::assets::export_image(super::assets::Source::Inline("invalid"), &project, &copy)
            .is_err()
    );
    assert_eq!(std::fs::read(&copy).unwrap(), original);
    let canonical = photo.canonicalize().unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 840.))
        .build_eframe(move |cc| {
            App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap()
        });
    let chat = h.state().selected.unwrap();
    h.state_mut().canvas_tool(chat,"canvas_present",&json!({"id":"wide","kind":"image","title":"Review image","payload":{"mode":"gallery","images":[{"label":"First","src":inline},{"label":"Wide original","filePath":"wide.png"}]}})).unwrap();
    h.run_steps(3);
    h.get_by_label("Wide original").click();
    h.run_steps(1);
    let end = Instant::now() + Duration::from_secs(8);
    while !h.state().canvas.rects.contains_key("wide") {
        assert!(Instant::now() < end);
        h.run_steps(1);
        thread::sleep(Duration::from_millis(8));
    }
    h.get_by_label("Quote in chat").click();
    h.run_steps(2);
    let c = &h.state().chats[chat];
    assert!(c.draft.contains("2048 × 64"), "{}", c.draft);
    assert_eq!(c.attachments, [canonical]);
    let (summary, _) = h
        .state_mut()
        .canvas
        .model
        .as_mut()
        .unwrap()
        .tool(Path::new("unused"), "canvas_read", &json!({}), None, true)
        .unwrap();
    assert_eq!(
        summary["surfaces"][0]["interactionState"]["selectedImageLabel"],
        "Wide original"
    );
}
