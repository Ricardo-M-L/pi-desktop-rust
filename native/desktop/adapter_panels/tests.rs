use super::*;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use std::{
    fs,
    time::{Duration, Instant},
};

fn declare(project: &Path, id: &str, component: &str) -> PathBuf {
    let base = project.join(".pi/desktop/adapters");
    fs::create_dir_all(&base).unwrap();
    let declaration = json!({
        "id":id,"displayName":"Tasks fixture","kind":"desktop","tier":"native",
        "sidePanel":{"panelComponent":component,"panelId":"adapter:qa-tasks","label":"QA Tasks",
            "source":{"type":"json","path":"tasks.json","itemsPath":"$.cards",
                "fields":{"title":"$.text","description":"$.meta.description","status":"$.state"}}}
    });
    let path = base.join(format!("{id}.json"));
    fs::write(&path, declaration.to_string()).unwrap();
    path
}
fn write_cards(project: &Path, title: &str) {
    fs::write(project.join("tasks.json"),json!({"cards":[{"text":title,"meta":{"description":"Visible description"},"state":"open"}]}).to_string()).unwrap();
}
fn rendered(app: &mut Harness<'_, App>, text: &str) {
    let start = Instant::now();
    loop {
        app.run_steps(1);
        if app.query_by_label(text).is_some() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "Missing panel text {text}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn restored_dynamic_tab_reads_each_workspace_and_refreshes_on_request() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, root, _server) = crate::tests::gui_fixture(temp.path());
    let other = temp.path().join("other");
    for (project, text) in [
        (&root, "First project task"),
        (&other, "Other project task"),
    ] {
        declare(project, "qa-tasks", "list");
        write_cards(project, text);
    }
    let mut app = Harness::builder()
        .with_size(egui::vec2(1280., 840.))
        .build_eframe(|cc| {
            App::create(&cc.egui_ctx, paths.clone(), Some(root.clone()), None, None).unwrap()
        });
    app.run_steps(3);
    app.get_by_label("Toggle right panel").click();
    app.run_steps(2);
    app.get_by_label("More panels").click();
    app.run_steps(2);
    app.get_by_role_and_label(Role::Button, "Open panel QA Tasks")
        .click();
    rendered(&mut app, "First project task");
    app.get_by_role_and_label(Role::Tab, "QA Tasks");
    write_cards(&root, "Updated project task");
    app.get_by_label("Refresh").click();
    rendered(&mut app, "Updated project task");
    app.state().save_workspace().unwrap();
    let mut reopened = Harness::builder()
        .with_size(egui::vec2(1280., 840.))
        .build_eframe(|cc| {
            App::create(&cc.egui_ctx, paths.clone(), Some(root.clone()), None, None).unwrap()
        });
    rendered(&mut reopened, "Updated project task");
    reopened.state_mut().open_project(&other, true).unwrap();
    rendered(&mut reopened, "Other project task");
    assert!(reopened.query_by_label("Updated project task").is_none());
    fs::remove_file(other.join(".pi/desktop/adapters/qa-tasks.json")).unwrap();
    reopened.state_mut().reload_adapters();
    rendered(&mut reopened, "Panel unavailable");
    assert!(reopened.query_by_label("Other project task").is_none());
}

#[test]
fn json_panel_projects_nested_data_and_limits_resources() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("data.json");
    let mut request = json!({"type":"json","path":"data.json","itemsPath":"$.payload.rows","fields":{
        "title":"$.names.1","status":"$.status","missing":"$.unavailable"}});
    fs::write(
        &file,
        json!({"payload":{"rows":vec![json!({"names":["a","b"],"status":null});512]}}).to_string(),
    )
    .unwrap();
    let projected = source::read(root, &request).unwrap();
    assert_eq!(projected["items"].as_array().unwrap().len(), 500);
    assert_eq!(projected["items"][0], json!({"title":"b","status":null}));
    assert_eq!(projected["truncated"], true);
    request["itemsPath"] = json!("$.absent");
    assert_eq!(
        source::read(root, &request).unwrap_err().to_string(),
        "items_not_array"
    );
    for outside in ["../secret", "/tmp/example", "C:\\x", "..\\secret"] {
        request["path"] = json!(outside);
        assert_eq!(
            source::read(root, &request).unwrap_err().to_string(),
            "outside_workspace"
        );
    }
    request = json!({"type":"json","path":"data.json"});
    fs::write(&file, "no JSON").unwrap();
    assert_eq!(
        source::read(root, &request).unwrap_err().to_string(),
        "invalid_json"
    );
    fs::write(&file, vec![b' '; 1024 * 1024 + 1]).unwrap();
    assert_eq!(
        source::read(root, &request).unwrap_err().to_string(),
        "too_large"
    );
    fs::remove_file(&file).unwrap();
    assert_eq!(
        source::read(root, &request).unwrap_err().to_string(),
        "not_found"
    );
    fs::create_dir(&file).unwrap();
    assert_eq!(
        source::read(root, &request).unwrap_err().to_string(),
        "not_a_file"
    );
    #[cfg(unix)]
    {
        let other = tempfile::tempdir().unwrap();
        let secret = other.path().join("data.json");
        fs::write(&secret, "42").unwrap();
        std::os::unix::fs::symlink(secret, root.join("alias.json")).unwrap();
        assert_eq!(
            source::read(root, &json!({"path":"alias.json"}))
                .unwrap_err()
                .to_string(),
            "outside_workspace"
        );
    }
}

#[test]
fn legacy_and_extension_panel_ids_roundtrip_and_filter_hidden_plugins() {
    for id in ["review", "context", "adapter:qa", "my-panel"] {
        let dock = Dock::from_panel_id(id);
        assert_eq!(serde_json::to_value(&dock).unwrap(), json!(id));
        assert_eq!(serde_json::from_value::<Dock>(json!(id)).unwrap(), dock);
    }
    let dir = tempfile::tempdir().unwrap();
    let (paths, root, _server) = crate::tests::gui_fixture(dir.path());
    let decl = declare(&root, "qa-tasks", "tree");
    let mut data: Value = serde_json::from_slice(&fs::read(&decl).unwrap()).unwrap();
    data["kind"] = json!("plugin");
    data["match"] = json!({"names":["render-fixture"]});
    fs::write(&decl, data.to_string()).unwrap();
    let catalog = Catalog::load(&dir.path().join("none"), Some(&root));
    let mut panels = Panels::default();
    panels.reload(&catalog, &paths, Some(&root));
    assert!(!panels.has("adapter:qa-tasks"));
    fs::create_dir_all(root.join(".pi/extensions")).unwrap();
    fs::write(
        root.join(".pi/extensions/render-fixture.ts"),
        "export default function() {}",
    )
    .unwrap();
    panels.reload(&catalog, &paths, Some(&root));
    assert!(panels.has("adapter:qa-tasks"));
    let config = json!({"rightPanelPrefs":{"adapter:qa-tasks":false}});
    assert!(
        !panels
            .docks(config.as_object().unwrap())
            .any(|d| d.id() == "adapter:qa-tasks")
    );
    fs::write(
        root.join(".pi/settings.json"),
        r#"{"extensions":["-extensions/render-fixture.ts"]}"#,
    )
    .unwrap();
    panels.reload(&catalog, &paths, Some(&root));
    assert!(!panels.has("adapter:qa-tasks"));
}
