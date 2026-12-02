use super::*;
use crate::adapters::Catalog;
use std::path::Path;

fn catalog() -> Catalog {
    Catalog::load(Path::new("/nonexistent-pi-jobs-fixture"), None)
}

#[test]
fn parses_custom_fields_and_limits_log_paths_and_tail() {
    let mut spec = catalog().background_jobs[0].clone();
    spec.fields.insert("id".into(), "identity".into());
    let tail = "中".repeat(9000);
    let raw = json!({"details": {"tasks":[{"identity":"custom-1","command":"ls","status":"running","tail":tail,
        "createdAt":"2025-01-02T00:00:00Z","outputPath":"/tmp/pi-background-terminal/BG_A01.LOG"}]}});
    let mut items = HashMap::new();
    ingest(&mut items, &raw, &spec, 100);
    let job = &items["custom-1"];
    assert_eq!(job.tail.chars().count(), 8000);
    assert_eq!(job.created, 1735776000000);
    assert!(job.path.is_some());
    for path in [
        "/tmp/wrong/bg_abc.log",
        "/tmp/pi-background-terminal/.env",
        "/tmp/pi-background-terminal/../pi-background-terminal/bg_01.log",
        "bg_01.log",
    ] {
        assert!(spec.log_path(path).is_none());
    }
}

#[test]
fn live_and_historical_results_merge_without_reopening_a_finished_task() {
    let mut jobs = Jobs {
        specs: catalog().background_jobs,
        ..Default::default()
    };
    let job = json!({"id":"bg_ab","command":"ls","status":"running","updatedAt":4,"lineCount":5,"tail":"ok",
        "cwd":"/test","outputPath":"/tmp/pi-background-terminal/bg_ab.log"});
    let message = json!({"role":"toolResult","toolName":"background_run","details":job});
    jobs.observe(&json!({"type":"message_end","message":message}));
    jobs.observe(&json!({"type":"extension_ui_request","method":"setStatus","statusKey":"background-terminal"}));
    assert!(jobs.refresh.is_some());
    let result = json!({"role":"custom","customType":"background-exit",
        "details":{"id":"bg_ab","command":"ls","status":"exited","updatedAt":5,"exitCode":7}});
    jobs.observe(&json!({"type":"message_end","message":result}));
    jobs.observe(&json!({"type":"tool_execution_end","toolName":"background_status","result":{"details":job}}));
    let final_job = &jobs.items["bg_ab"];
    assert!(!final_job.running());
    assert_eq!(final_job.exit, Some(7));
    assert_eq!(final_job.cwd, "/test");
    assert_eq!(final_job.tail, "ok");
    assert!(final_job.path.is_some());
    let mut history = Transcript {
        rows: vec![
            crate::sessions::Row::message(&message),
            crate::sessions::Row::message(&result),
        ],
        active: vec![0],
        ..Default::default()
    };
    let mut other = Jobs {
        specs: jobs.specs.clone(),
        ..Default::default()
    };
    other.restore(&history, false, false);
    assert!(!other.running());
    assert!(other.pending.is_empty());
    history.active = vec![0, 1];
    let mut live = Jobs {
        specs: jobs.specs.clone(),
        ..Default::default()
    };
    live.restore(&history, true, false);
    assert_eq!(live.items["bg_ab"].exit, Some(7));
    history.active.clear();
    live.restore(&history, true, false);
    assert!(live.items.is_empty());
}
