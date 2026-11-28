use super::*;
use crate::right_dock::RightDock;
use tempfile::tempdir;

fn fixture_catalog() -> Vec<Dock> {
    let mut docks = CORE.to_vec();
    docks.extend(["adapter:zeta", "adapter:trellis"].map(Dock::from_panel_id));
    docks
}

#[test]
fn normalizes_original_disk_preferences_order_types_and_old_trellis_key() {
    let catalog = fixture_catalog();
    let order = json!(["tree", "invalid", 2, "tree", "adapter:zeta", "files"]);
    let prefs = json!({"review":true,"context":"true","trellis":false,"unknown":true});
    let layout = Layout::read(&catalog, Some(&prefs), Some(&order));
    assert_eq!(
        layout.order.iter().map(Dock::id).collect::<Vec<_>>(),
        [
            "tree",
            "adapter:zeta",
            "files",
            "review",
            "run",
            "context",
            "canvas",
            "browser",
            "worktrees",
            "github",
            "adapter:trellis"
        ]
    );
    assert_eq!(
        layout
            .prefs
            .iter()
            .filter(|(_, v)| **v)
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        [
            "adapter:zeta",
            "browser",
            "canvas",
            "files",
            "review",
            "run"
        ]
    );
    let new = json!({"trellis":false,"adapter:trellis":true});
    assert!(
        Layout::read(&catalog, Some(&new), None).enabled(&Dock::from_panel_id("adapter:trellis"))
    );
}

#[test]
fn empty_rail_recovers_files_and_run_and_reorder_clamps_at_end() {
    let catalog = fixture_catalog();
    let off: Map<_, _> = catalog
        .iter()
        .map(|d| (d.id().into(), json!(false)))
        .collect();
    let mut layout = Layout::read(&catalog, Some(&Value::Object(off)), None);
    assert_eq!(
        layout
            .order
            .iter()
            .filter(|d| layout.enabled(d))
            .map(Dock::id)
            .collect::<Vec<_>>(),
        ["run", "files"]
    );
    layout.reorder(&Dock::Run, usize::MAX);
    assert_eq!(layout.order.last(), Some(&Dock::Run));
    let mut dock = RightDock::default();
    dock.open(Dock::Context);
    dock.open(Dock::Browser);
    dock.collapse();
    assert_eq!(
        rail::visible(&layout, &dock, true)
            .map(Dock::id)
            .collect::<Vec<_>>(),
        ["browser"]
    );
    assert_eq!(
        rail::visible(&layout, &dock, false)
            .map(Dock::id)
            .collect::<Vec<_>>(),
        ["context", "files", "run"]
    );
}

#[test]
fn reset_draft_and_committed_catalog_match_the_reference_adapter_fallback() {
    let catalog = fixture_catalog();
    let draft = Layout::reset(&catalog);
    assert_eq!(
        draft
            .order
            .iter()
            .filter(|d| draft.enabled(d))
            .map(Dock::id)
            .collect::<Vec<_>>(),
        ["run", "files", "canvas", "browser"]
    );
    let saved = Layout::read(
        &catalog,
        Some(&json!(draft.prefs)),
        Some(&json!(draft.order)),
    );
    assert!(saved.enabled(&Dock::from_panel_id("adapter:trellis")));
    assert_eq!(saved.order, catalog);
}

#[test]
fn migrates_version_seven_live_chromium_rail_only_if_no_native_choice() {
    let dir = tempdir().unwrap();
    let old = dir.path().join("Local Storage/leveldb");
    std::fs::create_dir_all(&old).unwrap();
    let path = dir.path().join("pi-desktop.json");
    let mut db = rusty_leveldb::DB::open(&old, rusty_leveldb::Options::default()).unwrap();
    let store = |db: &mut rusty_leveldb::DB, version: u64| {
        let raw = [
            vec![1u8],
            json!({"version":version,"state":{RAIL_KEY:true}})
                .to_string()
                .into_bytes(),
        ]
        .concat();
        db.put(CHROMIUM_KEY, &raw).unwrap();
        db.flush().unwrap();
        raw
    };
    let raw = store(&mut db, 7);
    assert!(import_rail(&old, &path).unwrap());
    assert_eq!(db.get(CHROMIUM_KEY).as_deref(), Some(raw.as_slice()));
    storage::edit_object(&path, |m| {
        m.insert(RAIL_KEY.into(), json!(false));
        m.insert("unrelated".into(), json!(81));
    })
    .unwrap();
    assert!(!import_rail(&old, &path).unwrap());
    assert_eq!(storage::read_json::<Value>(&path).unwrap()["unrelated"], 81);
    store(&mut db, 6);
    assert!(!import_rail(&old, &dir.path().join("old-profile.json")).unwrap());
}
