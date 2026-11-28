use super::{Scope, touched};
use crate::sessions::Row;
use serde_json::json;
use std::path::{Path, PathBuf};

#[test]
fn legacy_nested_results_match_full_arguments_by_id_and_use_only_executed_literal_calls() {
    let root = Path::new("/workspace");
    let rows = [
        Row::message(
            &json!({"role":"assistant","content":[{"type":"toolCall","toolCall":{"id":"cm","name":"codemode","input":{
                "code":"await tools.write({path:'one.txt'}); await tools.write({path:'two.txt'}); await tools.edit({path:'skipped.txt'}); await tools.insert({path:'never-ran.txt'})"
            }}}]}),
        ),
        Row::message(
            &json!({"role":"toolResult","toolUseId":"cm","details":{"calls":[
                {"id":"a","name":"write","args":"truncated"},
                {"id":"b","name":"write","args":"truncated"},
                {"id":"c","name":"edit","status":"error"},
                {"id":"r","name":"read","path":"unrelated.txt"}
            ]},"nestedCalls":{"calls":[
                {"id":"c","name":"edit","arguments":{"path":"skipped.txt"}},
                {"id":"a","name":"write","arguments":{"file_path":"one.txt","content":"large write body"}}
            ]}}),
        ),
    ];
    assert!(!rows[1].details.to_string().contains("large write body"));
    assert_eq!(
        touched(root, &rows, Scope::Session)
            .into_iter()
            .collect::<Vec<_>>(),
        vec![PathBuf::from("one.txt"), PathBuf::from("two.txt")]
    );
}

#[test]
fn windows_records_normalize_separators_case_and_root_boundaries() {
    let root = Path::new(r"D:\work\repo");
    let row = Row::message(&json!({"role":"assistant","content":[
        {"type":"toolCall","id":"1","name":"write","arguments":{"path":"./src/View.rs"}},
        {"type":"toolCall","id":"2","name":"edit","arguments":{"path":r"d:\WORK\REPO\src\Util.rs"}},
        {"type":"toolCall","id":"3","name":"edit","arguments":{"path":r"d:\work\repo-other\bad.rs"}},
        {"type":"toolCall","id":"4","name":"write","arguments":{"path":"../outside.rs"}}
    ]}));
    let paths = touched(root, [&row], Scope::Turn);
    assert!(paths.contains(Path::new("src/view.rs")));
    assert!(paths.contains(Path::new("src/util.rs")));
    assert_eq!(paths.iter().count(), 2);
}

#[test]
fn failed_outer_call_has_no_nested_changes_and_a_new_user_turn_resets_attribution() {
    let rows = [
        Row::message(
            &json!({"role":"assistant","content":[{"type":"toolCall","id":"1","name":"write","arguments":{"path":"earlier"}}]}),
        ),
        Row::message(&json!({"role":"user","content":"again"})),
        Row::message(
            &json!({"role":"toolResult","toolName":"codemode","toolCallId":"2","isError":true,"details":{"calls":[{"name":"write","path":"invalid"}]}}),
        ),
        Row::message(
            &json!({"role":"toolResult","toolName":"codemode","toolCallId":"3","details":{"calls":[
                {"name":"insert","status":"cancelled","path":"cancelled"},
                {"name":"edit","args":"{\"path\":\"last\",\"edits\":..."},
                {"name":"edit","args":"{\"path\":\"/other-workspace/ignored\"}"}
            ]}}),
        ),
    ];
    let p = Path::new("/workspace");
    assert_eq!(
        touched(p, &rows, Scope::Turn)
            .into_iter()
            .collect::<Vec<_>>(),
        [PathBuf::from("last")]
    );
    assert_eq!(touched(p, &rows, Scope::Session).iter().count(), 2);
}
