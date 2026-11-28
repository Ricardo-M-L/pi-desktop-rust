use super::{
    Library,
    data::{self, Action, Active, Update},
};
use crate::{theme, theme_css};
use eframe::egui::{self, Theme};
use serde_json::{Value, json};
use std::{
    fs, thread,
    time::{Duration, Instant},
};

#[test]
fn shared_snippets_survive_restart_apply_the_original_template_and_preserve_other_writers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let state = root.join("_state.json");
    fs::write(root.join("existing.css"), ":root {--brand:#123456}").unwrap();
    fs::write(
        &state,
        r#"{"existing":{"name":"Base","enabled":true,"custom":77}}"#,
    )
    .unwrap();
    let css = include_str!("template.css");
    let Update::Changed(created) = data::run(
        root,
        Action::Create {
            name: "Template".into(),
            css: css.into(),
        },
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(created.controls.len(), 3);
    let id = created.id;
    let apply = |op| data::run(root, op).unwrap();
    apply(Action::Set(
        id.clone(),
        "--my-bubble-radius".into(),
        json!(19),
    ));
    apply(Action::Set(
        id.clone(),
        "--my-composer-glow".into(),
        json!("#40b050"),
    ));
    apply(Action::Set(
        id.clone(),
        "fx-glass-bubbles".into(),
        true.into(),
    ));
    let ctx = egui::Context::default();
    let mut library = Library::default();
    library.hydrate(&ctx, root);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !library.poll() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(library.active.classes.contains("fx-glass-bubbles"));
    let mut palette = theme::Palette::new(Theme::Light, &Value::Null, &Default::default());
    theme_css::apply(
        &mut palette,
        Theme::Light,
        &library.active.css,
        Some(&library.active.classes),
    );
    assert_eq!(palette.bubble_style.radius, Some(19));
    assert_eq!(palette.bubble_style.border_width, Some(1.));
    let rgb = palette
        .bubble_style
        .border_color
        .unwrap()
        .to_srgba_unmultiplied();
    assert!(rgb[1] > rgb[0] && rgb[1] > rgb[2]);
    assert_eq!(rgb[3], 97);
    assert_eq!(theme::format_hex(palette.accent), "#123456");
    assert!(palette.composer_style.radius.is_none());
    drop(library);
    apply(Action::Enable(id.clone(), false));
    let Update::Listed(list) = apply(Action::Read) else {
        panic!()
    };
    assert!(Active::new(&list).classes.is_empty());
    fs::write(root.join(format!("{id}.css")), "/* edited outside */").unwrap();
    assert!(
        data::run(
            root,
            Action::Edit {
                id: id.clone(),
                before: css.into(),
                css: "/* changed */".into()
            }
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(root.join(format!("{id}.css"))).unwrap(),
        "/* edited outside */"
    );
    apply(Action::Remove(id.clone()));
    assert!(!root.join(format!("{id}.css")).exists());
    let meta = crate::storage::read_object(&state).unwrap();
    assert_eq!(meta["existing"]["custom"], 77);
    assert!(!meta.contains_key(&id));
    assert!(data::run(root, Action::Remove("../existing".into())).is_err());
}

#[test]
fn snippet_writer_flushes_pending_input_in_order_when_the_window_closes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let Update::Changed(row) = data::run(
        root,
        Action::Create {
            name: "Live".into(),
            css: "base".into(),
        },
    )
    .unwrap() else {
        panic!()
    };
    let mut lib = Library::default();
    lib.hydrate(&egui::Context::default(), root);
    let mut previous = "base".to_owned();
    for n in 0..45 {
        let css = format!(":root{{--radius:{n}px}}");
        lib.send(Action::Edit {
            id: row.id.clone(),
            before: previous,
            css: css.clone(),
        });
        previous = css;
    }
    drop(lib);
    assert_eq!(
        fs::read_to_string(root.join(format!("{}.css", row.id))).unwrap(),
        previous
    );
}
