use super::{
    Live,
    actions::write_enabled,
    inventory::{Declarations, Entry, Installed, Key},
};
use crate::storage;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn package(base: &Path, source: Option<&str>, folder: &Path) -> Installed {
    fs::create_dir_all(folder).unwrap();
    let path = folder.join("entry.js");
    fs::write(&path, "").unwrap();
    let pattern = path
        .strip_prefix(if source.is_some() { folder } else { base })
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    Installed {
        key: Key {
            scope: base.to_owned(),
            source: source.map(str::to_owned),
            group: folder.to_owned(),
        },
        name: "kit".into(),
        configured: true,
        enabled: true,
        description: String::new(),
        declared: Declarations::default(),
        entries: vec![Entry {
            path,
            pattern,
            canonical: None,
        }],
    }
}

#[test]
fn toggling_packages_preserves_other_filters_and_reloads_every_entry() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let file = base.join("settings.json");
    let mut row = package(base, Some("npm:kit@1"), &base.join("some-kit"));
    let other = row.key.group.join("second.js");
    fs::write(&other, "").unwrap();
    row.entries.push(Entry {
        path: other,
        pattern: "second.js".into(),
        canonical: None,
    });
    for input in [
        json!("npm:kit@1"),
        json!({"source":"npm:kit@1","extensions":["!generated/**","-./second.js","+entry.js"],"skills":[],"themes":["theme.json"],"future":{"keep":1}}),
    ] {
        fs::write(
            &file,
            json!({"packages":[input,"npm:other"],"defaults":42}).to_string(),
        )
        .unwrap();
        for (enabled, sign) in [(false, "-"), (true, "+"), (true, "+")] {
            write_enabled(&row, enabled).unwrap();
            let value = storage::read_object(&file).unwrap();
            assert_eq!(value["packages"][1], "npm:other");
            assert_eq!(value["defaults"], 42);
            let current = &value["packages"][0];
            assert_eq!(current["source"], "npm:kit@1");
            let mut wanted = Vec::new();
            if input.is_object() {
                wanted.push("!generated/**".to_owned());
                for key in ["skills", "themes", "future"] {
                    assert_eq!(current[key], input[key]);
                }
            }
            wanted.extend(["entry.js", "second.js"].map(|name| format!("{sign}{name}")));
            assert_eq!(current["extensions"], json!(wanted));
        }
    }
}

#[test]
fn stale_targets_and_malformed_documents_cannot_overwrite_user_settings() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let row = package(base, Some("npm:kit@1"), &base.join("kit"));
    let file = base.join("settings.json");
    for data in [
        r#"{"file-is-still-being-edited":"#,
        r#"{"packages":["npm:else"],"other":1}"#,
        r#"{"packages":{},"other":1}"#,
        r#"{"packages":[{"source":"npm:kit@1","extensions":"broken"}]}"#,
    ] {
        fs::write(&file, data).unwrap();
        assert!(write_enabled(&row, false).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), data);
    }
    fs::remove_file(&row.entries[0].path).unwrap();
    let saved = r#"{"packages":["npm:kit@1"]}"#;
    fs::write(&file, saved).unwrap();
    assert!(write_enabled(&row, true).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), saved);
}

#[test]
fn external_top_level_locations_survive_an_on_off_cycle() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let file = base.join("settings.json");
    let row = package(base, None, &base.join("custom"));
    fs::write(
        &file,
        r#"{"extensions":["custom/entry.js","!vendor/**","-./custom/entry.js"],"future":true}"#,
    )
    .unwrap();
    write_enabled(&row, true).unwrap();
    write_enabled(&row, false).unwrap();
    let v = storage::read_object(&file).unwrap();
    assert_eq!(
        v["extensions"],
        json!(["custom/entry.js", "!vendor/**", "-custom/entry.js"])
    );
    assert_eq!(v["future"], Value::Bool(true));
}

#[test]
fn live_attribution_requires_the_loaded_extension_path_and_keeps_real_errors() {
    let dir = tempfile::tempdir().unwrap();
    let row = package(dir.path(), None, &dir.path().join("extensions/a"));
    let file = &row.entries[0].path;
    let other = dir.path().join("different/entry.js");
    let report = Live::parse(&json!({"tools":["same-tool"],"extensions":[{"path":other,"resolvedPath":other,"tools":["same-tool"],"commands":["different"]}],
        "errors":[{"path":file,"error":"fixture failed to load"}]})).unwrap();
    let (loaded, caps, errors) = report.capabilities(&row);
    assert!(!loaded && caps.commands.is_empty() && errors.contains("fixture failed to load"));
    let report = Live::parse(&json!({"tools":[],"extensions":[{"path":other,"resolvedPath":file,"tools":[],"commands":["dynamic"]}],"errors":[]})).unwrap();
    let (loaded, caps, errors) = report.capabilities(&row);
    assert!(loaded && caps.commands.contains("dynamic") && errors.is_empty());
}
