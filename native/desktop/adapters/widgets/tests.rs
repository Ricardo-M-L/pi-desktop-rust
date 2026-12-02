use super::*;
use serde_json::json;

fn state() -> Widgets {
    let temp = tempfile::tempdir().unwrap();
    let catalog = super::super::Catalog::load(temp.path(), None).composer_widgets;
    Widgets {
        catalog,
        ..Default::default()
    }
}

#[test]
fn tool_payloads_take_precedence_over_partial_text_widgets_and_can_clear() {
    let mut s = state();
    let event = |lines: Value| json!({"type":"extension_ui_request","method":"setWidget","widgetKey":"magic-context-todos","widgetLines":lines});
    s.observe(&event(json!([
        "▓ Todos — sample",
        "├─ ◐ #2 Read fixtures",
        "+3 more",
        "└─ ✓ #3 Done"
    ])));
    let slot = &s.slots[0];
    assert_eq!(slot.items.len(), 2);
    assert_eq!((slot.current, slot.completed), (Some(0), 1));
    assert_eq!(
        (&slot.items[0].id, &slot.items[0].text),
        (&"2".into(), &"Read fixtures".into())
    );
    s.observe(&json!({"type":"tool_execution_start","toolName":"todowrite","args":{"todos":[{"id":8,"content":"Structured","status":"in-progress","priority":"high"}]}}));
    s.observe(&event(json!(["text summary"])));
    assert_eq!(s.slots[0].items[0].text, "Structured");
    assert_eq!(s.slots[0].items[0].priority, Some(Priority::High));
    s.observe(&json!({"type":"tool_execution_end","toolName":"todowrite","result":{"details":{"todos":[{"content":"invalid"}]}}}));
    assert_eq!(s.slots[0].items.len(), 1);
    s.observe(&json!({"type":"extension_ui_request","method":"desktopWidget","widgetKey":"magic-context-todos","widgetDetails":{"todos":[]}}));
    assert!(s.slots[0].items.is_empty());
    s.observe(&event(json!(["plain fallback"])));
    assert_eq!(s.slots[0].items[0].text, "plain fallback");
    s.observe(&event(Value::Null));
    assert!(s.slots[0].items.is_empty());
}

#[test]
fn nested_fields_custom_entries_and_boolean_done_follow_the_selected_branch() {
    let mut s = state();
    let session = tempfile::tempdir().unwrap();
    let file = session.path().join("chat.jsonl");
    let records = [
        json!({"type":"session","version":3,"cwd":session.path(),"id":"fixture"}),
        json!({"type":"custom","id":"first","parentId":null,"customType":"pi-goal-x-tasks","data":{"goal":{"taskList":{"tasks":[{"id":"a","title":"Plan first","status":"active"}]}}}}),
        json!({"type":"message","id":"result","parentId":"first","message":{"role":"toolResult","toolName":"update_goal_task","details":{"goal":{"taskList":{"tasks":[{"id":"a","title":"Plan first","status":"complete"},{"id":"b","title":"Later","status":"skipped"}]}}}}}),
        json!({"type":"message","id":"other","parentId":null,"message":{"role":"toolResult","toolName":"todo","details":{"todos":[{"text":"Another branch","done":false}]}}}),
    ];
    std::fs::write(
        &file,
        records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let mut t =
        crate::sessions::Transcript::load_with_widgets(&file, session.path(), &s.catalog).unwrap();
    t.select_leaf(Some("result"));
    s.restore(&t, false);
    assert_eq!(s.slots.len(), 1);
    assert_eq!(s.slots[0].completed, 1);
    assert_eq!(s.slots[0].items[1].status, Status::Cancelled);
    t.select_leaf(Some("first"));
    s.restore(&t, false);
    assert_eq!(s.slots[0].current, Some(0));
    t.select_leaf(Some("other"));
    s.restore(&t, false);
    assert_eq!(s.slots[0].items[0].text, "Another branch");
    t.clear_active();
    s.restore(&t, false);
    assert!(s.slots.is_empty());
}

#[test]
fn catalog_refresh_preserves_live_items_until_their_projection_changes() {
    let temp = tempfile::tempdir().unwrap();
    let definition = temp.path().join("custom.json");
    let write = |title, text| {
        std::fs::write(
            &definition,
            json!({
                "id":"workspace-list","displayName":"Workspace","tier":"native",
                "widget":{"keys":["board"],"title":title,"protocol":"todo-list-v1",
                          "placement":"aboveComposer","fields":{"items":"rows","text":text}}
            })
            .to_string(),
        )
        .unwrap();
    };
    write("Workspace", "title");
    let mut catalog = Arc::new(super::super::Catalog::load(temp.path(), None));
    let mut state = Widgets::default();
    assert!(state.set_catalog(&catalog.composer_widgets));
    state.observe(&json!({"type":"extension_ui_request","method":"desktopWidget","widgetKey":"board",
                          "widgetDetails":{"rows":[{"id":"build","title":"Build workspace","status":"active"}]}}));
    state.expanded.insert("board".into());
    let identical = super::super::Catalog::refresh(&catalog, temp.path(), None);
    assert!(Arc::ptr_eq(&catalog, &identical));
    assert!(!state.set_catalog(&identical.composer_widgets));
    write("Release tasks", "title");
    catalog = super::super::Catalog::refresh(&catalog, temp.path(), None);
    assert!(!state.set_catalog(&catalog.composer_widgets));
    assert_eq!(state.slots[0].title, "Release tasks");
    assert_eq!(state.slots[0].items[0].text, "Build workspace");
    assert!(state.expanded.contains("board"));
    write("Release tasks", "caption");
    let next = super::super::Catalog::refresh(&catalog, temp.path(), None);
    assert!(state.set_catalog(&next.composer_widgets));
    assert!(state.slots.is_empty());
    assert!(
        !next
            .composer_widgets
            .same_history_rules(&catalog.composer_widgets)
    );
    std::fs::remove_file(&definition).unwrap();
    let removed = super::super::Catalog::refresh(&next, temp.path(), None);
    assert!(state.set_catalog(&removed.composer_widgets));
    assert!(!state.expanded.contains("board"));
}
