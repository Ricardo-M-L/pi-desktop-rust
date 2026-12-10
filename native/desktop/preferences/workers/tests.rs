use super::*;
use crate::storage::Paths;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;

#[test]
fn legacy_limits_use_the_same_numeric_conversion_and_timer_ceiling() {
    let defaults = Limits::read(&Map::new());
    assert_eq!(defaults.capacity(), 4);
    assert_eq!(defaults.idle_delay(), Some(Duration::from_secs(900)));
    for (v, maximum, idle) in [
        (json!(null), 4, 0),
        (json!(false), 4, 0),
        (json!(true), 1, 1),
        (json!(""), 4, 0),
        (json!(" 12 "), 12, 12),
        (json!("0x10"), 16, 16),
        (json!("1e2"), 100, 100),
        (json!(["8"]), 8, 8),
        (json!(12.0), 12, 12),
        (json!(-2), 4, 15),
        (json!("1.25"), 4, 15),
        (json!("无限"), 4, 15),
        (json!(["one", "two"]), 4, 15),
        (json!(9007199254740992_u64), MAX_SAFE, MAX_SAFE),
    ] {
        let mut cfg = Map::new();
        cfg.insert(MAXIMUM.into(), v.clone());
        cfg.insert(IDLE.into(), v.clone());
        assert_eq!(
            Limits::read(&cfg),
            Limits {
                maximum,
                idle_minutes: idle
            },
            "{v}"
        );
    }
    assert_eq!(
        Limits {
            maximum: 1,
            idle_minutes: 0
        }
        .idle_delay(),
        None
    );
    assert_eq!(
        Limits {
            maximum: 1,
            idle_minutes: MAX_SAFE
        }
        .idle_delay(),
        Some(Duration::from_secs(35_791 * 60))
    );
}

#[test]
fn general_and_pi_share_worker_draft_and_save_or_discard_against_disk() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        desktop: dir.path().join("desktop"),
        agent: dir.path().join("agent"),
    };
    let path = paths.config();
    storage::edit_object(&path, |config| {
        config.insert("language".into(), "en".into());
        config.insert(MAXIMUM.into(), "6".into());
        config.insert(IDLE.into(), "15".into());
    })
    .unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1320., 890.))
        .build_eframe(|cc| {
            let mut app = App::create(&cc.egui_ctx, paths, None, None, None).unwrap();
            app.settings = true;
            app
        });
    let click = |h: &mut Harness<'_, App>, label| {
        h.get_by_label(label).click();
        h.run_steps(3);
    };
    let switch = |h: &mut Harness<'_, App>, page| {
        h.get_by_role_and_label(Role::Button, page).click();
        h.run_steps(3);
    };
    let enter = |h: &mut Harness<'_, App>, field, text| {
        // The Runtime settings document loads asynchronously. Use the live numeric
        // control's accessible activation even if another row just changed height.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while h.query_by_label(field).is_none() {
            assert!(std::time::Instant::now() < until, "Missing worker limit field: {field}");
            h.run_steps(1);
            std::thread::yield_now();
        }
        h.get_by_label(field).click_accesskit();
        h.run_steps(3);
        h.event(egui::Event::Text(String::from(text)));
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
    };
    h.run_steps(3);
    click(&mut h, "Workers presets");
    for preset in [
        "Workers preset 4",
        "Workers preset 8",
        "Workers preset 12",
        "Workers preset 16",
    ] {
        h.get_by_label(preset);
    }
    click(&mut h, "Workers preset 12");
    switch(&mut h, "Runtime");
    assert_eq!(
        h.state().preferences.worker_draft.unwrap().edited.maximum,
        12
    );
    enter(&mut h, "Workers idle minutes", "0");
    assert_eq!(
        h.state()
            .preferences
            .worker_draft
            .unwrap()
            .edited
            .idle_minutes,
        0
    );
    assert_eq!(Limits::read(&h.state().config).capacity(), 6);
    assert_eq!(storage::read_object(&path).unwrap()[IDLE], "15");
    // Another config writer may run between opening the page and pressing Save.
    storage::edit_object(&path, |config| {
        config.insert("other".into(), true.into());
    })
    .unwrap();
    switch(&mut h, "Models");
    assert!(h.query_by_label("Workers Save").is_none());
    switch(&mut h, "General");
    click(&mut h, "Workers Save");
    let saved = storage::read_object(&path).unwrap();
    assert_eq!(saved[MAXIMUM], 12);
    assert_eq!(saved[IDLE], 0);
    assert_eq!(saved["other"], true);
    assert_eq!(Limits::read(&h.state().config).idle_delay(), None);
    switch(&mut h, "Runtime");
    enter(&mut h, "Workers maximum", "23");
    assert_eq!(
        h.state().preferences.worker_draft.unwrap().edited.maximum,
        23
    );
    switch(&mut h, "General");
    click(&mut h, "Workers Discard");
    assert!(h.state().preferences.worker_draft.is_none());
    assert_eq!(storage::read_object(&path).unwrap(), saved);
    click(&mut h, "Workers presets");
    click(&mut h, "Workers preset 16");
    click(&mut h, "Back from settings");
    click(&mut h, "Settings");
    assert!(h.state().preferences.worker_draft.is_none());
    assert_eq!(Limits::read(&h.state().config).capacity(), 12);
}
