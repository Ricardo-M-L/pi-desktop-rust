use crate::{app::App, storage, theme, theme_css, theme_fonts};
use eframe::egui::{self, Theme};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};

#[test]
fn theme_strings_and_library_round_trip_original_presets_and_css() {
    let preset = theme::PRESETS.iter().find(|v| v.id == "claude").unwrap();
    assert_eq!(theme::PRESETS.len(), 12);
    for preset in theme::PRESETS.iter() {
        for mode in [Theme::Light, Theme::Dark] {
            let data = preset.variant(mode);
            if data.is_null() {
                continue;
            }
            let encoded = theme::as_string(data, mode).unwrap();
            let (m, decoded) = theme::from_string(&encoded, Theme::Light).unwrap();
            assert_eq!(m, mode);
            assert_eq!(decoded, theme::normalized(data, mode).unwrap());
        }
    }
    let external = r##"codex-theme-v1:{"theme":{"accent":"#0ac","surface":"#ffffff80","ink":"#123","contrast":"80","fonts":{"code":"  JetBrains  Mono "},"semanticColors":{"diffRemoved":"#e00"}}}"##;
    let (m, value) = theme::from_string(external, Theme::Dark).unwrap();
    assert_eq!(m, Theme::Dark);
    assert_eq!(value["contrast"], 60);
    assert_eq!(value["accent"], "#00aacc");
    assert_eq!(value["surface"], "#ffffff");
    assert_eq!(value["diffRemoved"], "#ee0000");
    assert_eq!(value["fontCode"], "JetBrains Mono");
    for malformed in [
        external.replace("#0ac", "red"),
        external.replace(r#""80""#, r#"1,"variant":null"#),
        external.replace(r#""  JetBrains  Mono ""#, "true"),
    ] {
        assert!(theme::from_string(&malformed, Theme::Light).is_err());
    }
    let dir = tempfile::tempdir().unwrap();
    let css = ":root { --chat-bg: #0baded }";
    let mut light = preset.light.clone();
    light["futureField"] = json!({"keep":true});
    let pack = theme::pack(
        &json!({"name":"../../my theme","theme":{"light":light},"customCss":css}),
        "Imported",
    )
    .unwrap();
    let a = theme::save_new(dir.path(), &pack).unwrap();
    let b = theme::save_new(dir.path(), &pack).unwrap();
    assert_ne!(a, b);
    assert_eq!(a.parent(), Some(dir.path()));
    assert!(theme::write_pack(&a, json!({}), true).is_err());
    let loaded = theme::read_json(&a).unwrap();
    assert_eq!(
        loaded["theme"]["light"]["futureField"],
        json!({"keep":true})
    );
    assert_eq!(loaded["customCss"], css);
    assert_eq!(theme::list(dir.path()).unwrap().len(), 2);
    assert!(!theme::valid_id("../outside"));
}

#[test]
fn theme_css_obeys_mode_specificity_important_and_variable_fallbacks() {
    let css = r#"
        /* from a shared Pi profile */
        :root { --brand: #aabbcc; --test: #f00; --chat-bg: var(--unused, var(--test)); }
        :root:not(.dark) { --brand: #00ef12; --chat-font-size: 16px; }
        :root.dark { --test: rgb(5, 6, 7); --brand: #010203 !important; }
        .dark { --brand: #555; }
        .other { --chat-bg: #123456; }
        @media print { :root { --chat-bg: #777; } }
        html { --brand: black; }
        :root { --composer-content-max: 100%; --timeline-content-max: 780px; }
    "#;
    let mut light = theme::Palette::new(Theme::Light, &Value::Null, &Default::default());
    let mut dark = theme::Palette::new(Theme::Dark, &Value::Null, &Default::default());
    theme_css::apply(&mut light, Theme::Light, css, None);
    theme_css::apply(&mut dark, Theme::Dark, css, None);
    assert_eq!(theme::format_hex(light.chat), "#ff0000");
    assert_eq!(theme::format_hex(dark.chat), "#050607");
    assert_eq!(theme::format_hex(light.accent), "#00ef12");
    assert_eq!(theme::format_hex(dark.accent), "#010203");
    assert_eq!(light.size, 16.);
    assert_eq!(dark.size, 14.);
    assert_eq!(light.width, Some(780.));
    assert_eq!(light.composer_width, Some(f32::INFINITY));
}

#[test]
fn theme_studio_previews_saves_reopens_and_cancels_from_the_settings_window() {
    let temp = tempfile::tempdir().unwrap();
    let paths = storage::Paths {
        agent: temp.path().join("agent"),
        desktop: temp.path().join("profile"),
    };
    let file = paths.config();
    storage::edit_object(&file, |m| {
        m.insert("theme".into(), json!("light"));
        m.insert("unrelated".into(), json!(42));
    })
    .unwrap();
    let build = || {
        Harness::builder()
            .with_size(egui::vec2(1440., 960.))
            .build_eframe(|cc| App::create(&cc.egui_ctx, paths.clone(), None, None, None).unwrap())
    };
    let mut h = build();
    h.run_steps(3);
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_label("Appearance").click();
    h.run_steps(3);
    h.get_all_by_label("Claude").next().unwrap().click();
    h.run_steps(4);
    let p = theme::current(&h.ctx);
    assert_eq!(theme::format_hex(p.chat), "#faf9f5");
    assert_eq!(theme::format_hex(p.sidebar), "#f3f1ea");
    assert_eq!(theme::format_hex(p.bubble), "#f0eee6");
    assert_eq!(p.size, 16.);
    // Use the same available fallback as the actual native font database on this system.
    let mut fonts = theme_fonts::Fonts::default();
    let fontctx = egui::Context::default();
    fonts.refresh(&fontctx, &json!({"light":{"fontDisplay":"serif"}}));
    assert_eq!(p.prose, fonts.family(Some("serif"), false));
    assert!(
        !storage::read_object(&file)
            .unwrap()
            .contains_key("customTheme")
    );
    h.get_all_by_label("Claude").next_back().unwrap().click();
    h.run_steps(3);
    h.get_by_label("Dark").click();
    h.run_steps(3);
    assert_eq!(theme::format_hex(theme::current(&h.ctx).chat), "#262624");
    h.get_by_label("Save").click();
    h.run_steps(3);
    h.get_by_label("Back").click();
    h.run_steps(3);
    assert!(!h.state().settings);
    let saved = storage::read_object(&file).unwrap();
    assert_eq!(saved["unrelated"], 42);
    assert_eq!(saved["customTheme"]["dark"]["preset"], "claude");
    assert_eq!(saved["customTheme"]["light"]["preset"], "claude");
    drop(h);
    let mut h = build();
    h.run_steps(4);
    assert_eq!(theme::format_hex(theme::current(&h.ctx).chat), "#262624");
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_label("Appearance").click();
    h.run_steps(3);
    h.get_all_by_label("Pi default")
        .next_back()
        .unwrap()
        .click();
    h.run_steps(3);
    assert_eq!(theme::format_hex(theme::current(&h.ctx).chat), "#1f1f1f");
    h.get_by_label("Back").click();
    h.run_steps(3);
    assert_eq!(theme::format_hex(theme::current(&h.ctx).chat), "#262624");
    assert_eq!(storage::read_object(&file).unwrap(), saved);
}
