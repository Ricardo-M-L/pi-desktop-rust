use super::*;
use crate::{app::App, storage};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use std::time::{Duration, Instant};

const WALLPAPER_FIXTURE: &[u8] = include_bytes!("../../e2e/fixtures/background.jpg");

#[test]
fn legacy_settings_choose_the_right_slot_and_imports_use_existing_content_names() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = dir.path().join("fixture.jpg");
    fs::write(&fixture, WALLPAPER_FIXTURE).unwrap();
    let file = import(dir.path(), &fixture).unwrap();
    assert_eq!(file, import(dir.path(), &fixture).unwrap());
    let hash = format!("{:x}", Sha1::digest(fs::read(fixture).unwrap()));
    assert_eq!(file, format!("{}.jpg", &hash[..24]));
    assert!(dir.path().join(&file).is_file());
    let json = json!({"shared":false,"light":{"file":file,"uiOpacity":"0.7","fit":"cover","fullCover":true,"vignette":true,"material":"glass","content":{"uiOpacity":0.5,"material":"clear"}},
        "dark":{"file":"1234567890abcdef.webp","blur":99,"opacity":0}});
    let mut settings = Settings::from(Some(&json));
    let light = settings.active(false).unwrap();
    assert_eq!(light.layer.ui_opacity, 0.7);
    assert_eq!(
        serde_json::to_value(light).unwrap()["uiOpacity"],
        json!(0.7)
    );
    assert_eq!(light.content.as_ref().unwrap().material, "clear");
    assert_eq!(light.content.as_ref().unwrap().ui_opacity, 0.5);
    assert_eq!(settings.active(true).unwrap().blur, 24);
    assert_eq!(settings.active(true).unwrap().opacity, 0.05);
    settings.shared = true;
    assert_eq!(settings.active(true), settings.active(false));
    assert!(Picture::from(&json!({"file":"../../secret.jpg"})).is_none());
}

fn appearance(h: &mut Harness<'_, App>) {
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Appearance").click();
    h.run_steps(3);
}
fn loaded(h: &mut Harness<'_, App>) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while surface(&h.ctx, Color32::BLACK) != Color32::TRANSPARENT {
        assert!(Instant::now() < deadline, "Wallpaper failed to load");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
}
#[test]
fn native_appearance_previews_cancels_saves_restarts_and_removes_wallpaper() {
    let dir = tempfile::tempdir().unwrap();
    let paths = storage::Paths {
        agent: dir.path().join("agent"),
        desktop: dir.path().join("profile"),
    };
    let config = paths.config();
    storage::edit_object(&config, |m| {
        m.insert("theme".into(), json!("light"));
        m.insert("unrelated".into(), json!(17));
    })
    .unwrap();
    let input = dir.path().join("original.jpg");
    fs::write(&input, WALLPAPER_FIXTURE).unwrap();
    let build = || {
        Harness::builder()
            .with_size(egui::vec2(1280., 900.))
            .build_eframe(|cc| App::create(&cc.egui_ctx, paths.clone(), None, None, None).unwrap())
    };
    let mut h = build();
    h.run_steps(3);
    appearance(&mut h);
    h.ctx
        .data_mut(|d| d.insert_temp(egui::Id::new("test-background-file"), input.clone()));
    h.get_by_label("Choose image…").click();
    h.run_steps(3);
    loaded(&mut h);
    assert!(
        !storage::read_object(&config)
            .unwrap()
            .contains_key("background")
    );
    h.get_by_label("Back").click();
    h.run_steps(3);
    assert_eq!(surface(&h.ctx, Color32::BLACK), Color32::BLACK);
    appearance(&mut h);
    h.ctx
        .data_mut(|d| d.insert_temp(egui::Id::new("test-background-file"), input.clone()));
    h.get_by_label("Choose image…").click();
    h.run_steps(3);
    loaded(&mut h);
    h.get_by_label("Vignette").click();
    h.run_steps(2);
    h.get_by_label("Show through the whole interface").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    h.run_steps(3);
    let persisted = storage::read_object(&config).unwrap();
    assert_eq!(persisted["unrelated"], 17);
    assert_eq!(persisted["background"]["light"]["vignette"], true);
    assert_eq!(persisted["background"]["light"]["fullCover"], true);
    assert!(
        paths
            .desktop
            .join("backgrounds")
            .join(persisted["background"]["light"]["file"].as_str().unwrap())
            .is_file()
    );
    drop(h);
    fs::remove_file(input).unwrap();
    let mut restarted = build();
    loaded(&mut restarted);
    // An idle frame reuses the uploaded image even if the backing file becomes unavailable.
    let archived = paths
        .desktop
        .join("backgrounds")
        .join(persisted["background"]["light"]["file"].as_str().unwrap());
    let moved = dir.path().join("moved-fixture.jpg");
    fs::rename(&archived, &moved).unwrap();
    restarted.run_steps(8);
    assert_eq!(
        surface(&restarted.ctx, Color32::BLACK),
        Color32::TRANSPARENT
    );
    fs::rename(moved, archived).unwrap();
    appearance(&mut restarted);
    restarted.get_by_label("Remove").click();
    restarted.run_steps(3);
    assert_eq!(surface(&restarted.ctx, Color32::BLACK), Color32::BLACK);
    restarted.get_by_label("Save").click();
    restarted.run_steps(3);
    assert!(
        storage::read_object(&config).unwrap()["background"]
            .get("light")
            .is_none()
    );
}

#[test]
fn startup_prunes_only_unreferenced_assets_and_respects_unsaved_picks_in_other_windows() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("backgrounds");
    fs::create_dir(&dir).unwrap();
    let used = "0123456789abcdef.jpg";
    let stale = "1111111111111111.png";
    let unsaved = "2222222222222222.gif";
    for file in [used, stale, "notes.txt"] {
        fs::write(dir.join(file), "fixture").unwrap();
    }
    let background = json!({"shared":true,"light":{"file":used}});
    crate::storage::edit_object(&temp.path().join("pi-desktop.json"), |m| {
        m.insert("background".into(), background.clone());
    })
    .unwrap();
    let settings = Settings::from(Some(&background));
    let mut first = Assets::default();
    first.open(&dir, Some(&settings)).unwrap();
    assert!(dir.join(used).exists() && dir.join("notes.txt").exists() && !dir.join(stale).exists());
    fs::write(dir.join(unsaved), "new draft").unwrap();
    let mut second = Assets::default();
    second.open(&dir, Some(&settings)).unwrap();
    assert!(dir.join(unsaved).exists());
    // On Unix a child between fork and exec holds the same open file description.
    #[cfg(unix)]
    let _inherited_descriptor = first.lock.as_ref().unwrap().try_clone().unwrap();
    drop(first);
    // A separately opened window still protects its own draft.
    Assets::default().open(&dir, Some(&settings)).unwrap();
    assert!(dir.join(unsaved).exists());
    drop(second);
    Assets::default().open(&dir, Some(&settings)).unwrap();
    assert!(!dir.join(unsaved).exists());
}
