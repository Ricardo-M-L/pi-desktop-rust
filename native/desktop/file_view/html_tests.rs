use super::*;
#[test]
fn graphical_markdown_citation_opens_html_as_source_and_selects_the_line() {
    use egui_kittest::{Harness, kittest::Queryable};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let project = root.join("project");
    std::fs::create_dir_all(project.join("docs")).unwrap();
    let index = project.join("docs").join("index.md");
    std::fs::write(&index, "[Open source](../page.html:2:8)").unwrap();
    std::fs::write(project.join("page.html"), "<p>first</p>\n<p>target</p>\n").unwrap();
    let paths = crate::storage::Paths {
        agent: root.join("agent"),
        desktop: root.join("profile"),
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400., 840.))
        .build_eframe(|cc| {
            App::create(&cc.egui_ctx, paths, Some(project.clone()), None, None).unwrap()
        });
    h.run_steps(3);
    h.get_by_label("Files").click();
    h.run_steps(2);
    h.get_by_label("▸ docs").click();
    h.run_steps(2);
    h.get_by_label("index.md").click();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while h.query_by_label("Open source").is_none() {
        assert!(std::time::Instant::now() < end, "{}", h.state().error);
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.step();
    }
    h.get_by_label("Open source").click();
    while h.query_by_label("<p>target</p>").is_none() {
        assert!(std::time::Instant::now() < end, "{}", h.state().error);
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.step();
    }
    assert_eq!(
        h.state().files.path(),
        Some(project.join("page.html").as_path())
    );
    assert!(h.state().files.source_mode);
    assert_eq!(h.state().files.selection, Some((2, 2)));
}

#[test]
fn html_and_line_references_use_the_full_read_limit() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut files = Files::default();
    let ctx = egui::Context::default();
    files.refresh(&root).unwrap();
    for (name, line, expected) in [
        ("page.HTML", None, files::FULL_LIMIT),
        ("notes.md", Some(15000), files::FULL_LIMIT),
        ("notes.md", None, files::INITIAL_LIMIT),
    ] {
        let path = root.join(name);
        std::fs::write(&path, "sample line\n".repeat(36_000)).unwrap();
        files.open(&ctx, path, false, line).unwrap();
        assert_eq!(files.limit, expected);
        assert_eq!(files.source_mode, line.is_some());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while matches!(files.doc, Some(Document::Loading)) {
            assert!(std::time::Instant::now() < deadline);
            files.poll(&ctx);
            std::thread::yield_now();
        }
        let Some(Document::Source(src)) = &files.doc else {
            panic!("missing source")
        };
        assert_eq!(src.truncated, expected == files::INITIAL_LIMIT);
    }
    files.expanded = true;
    files.close(&ctx, files.active.unwrap()).unwrap();
    assert!(!files.expanded);
}

#[test]
fn html_citation_from_another_workspace_uses_its_own_project_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let first = root.join("first");
    let second = root.join("second");
    for project in [&first, &second] {
        std::fs::create_dir(project).unwrap();
        std::fs::write(
            project.join("same.html"),
            project.to_string_lossy().as_bytes(),
        )
        .unwrap();
    }
    let paths = crate::storage::Paths {
        agent: root.join("agent"),
        desktop: root.join("profile"),
    };
    let ctx = egui::Context::default();
    let mut app = App::create(&ctx, paths, Some(first), None, None).unwrap();
    let target = second.join("same.html");
    app.follow_file_link(
        &ctx,
        FileLink {
            workspace: second.clone(),
            path: target.clone(),
            line: Some(1),
        },
    )
    .unwrap();
    assert_eq!(app.project.as_deref(), Some(second.as_path()));
    assert_eq!(app.files.path(), Some(target.as_path()));
    assert!(app.files.source_mode);
    assert_eq!(app.files.selection, Some((1, 1)));
}
