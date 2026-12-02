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
