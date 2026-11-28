use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use std::{
    fs,
    io::Write,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

#[test]
fn append_index_handles_partial_lines_and_transcript_uses_only_selected_branch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let dir = temp.path().join(storage::encode_project(&root));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("session.jsonl");
    let mut f = fs::File::create(&file).unwrap();
    writeln!(
        f,
        "{}",
        json!({"type":"session","version":3,"id":"s","cwd":root})
    )
    .unwrap();
    for (id, parent, role, text) in [
        ("a", None, "user", "first"),
        ("b", Some("a"), "assistant", "abandoned"),
        ("c", Some("a"), "assistant", "selected"),
    ] {
        writeln!(f,"{}",json!({"id":id,"parentId":parent,"type":"message","message":{"role":role,"content":[{"type":"text","text":text}]}})).unwrap();
    }
    write!(f, "{}", r#"{"type":"session_info","id":"d","#).unwrap();
    f.flush().unwrap();
    let mut idx = sessions::SessionIndex::default();
    let (list, dirty) = idx.list(&dir, &root).unwrap();
    assert!(dirty);
    assert_eq!(list[0].1.title(), "first");
    assert_eq!(list[0].1.messages, 3);
    writeln!(f, "{}", r#""parentId":"c","name":"new name"}"#).unwrap();
    assert_eq!(idx.list(&dir, &root).unwrap().0[0].1.title(), "new name");
    let cache = temp.path().join("index.json");
    idx.save(&cache).unwrap();
    assert!(
        !sessions::SessionIndex::load(&cache)
            .list(&dir, &root)
            .unwrap()
            .1
    );
    let mut history = sessions::Transcript::load(&file, &root).unwrap();
    assert_eq!(
        history
            .active
            .iter()
            .map(|i| history.rows[*i].text.as_str())
            .collect::<Vec<_>>(),
        ["first", "selected"]
    );
    history.select_leaf(Some("b"));
    assert_eq!(
        history.rows[*history.active.last().unwrap()].text,
        "abandoned"
    );
    assert!(sessions::Transcript::load(&file, temp.path()).is_err());
}

#[test]
fn git_stage_one_hunk_then_unstage_it_without_changing_worktree() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path();
    let exec = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(p)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    exec(&["init", "-q"]);
    let file = p.join("[file] with spaces");
    let original = (0..40).map(|i| format!("line {i}\n")).collect::<String>();
    fs::write(&file, &original).unwrap();
    exec(&["add", "."]);
    exec(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "baseline",
    ]);
    let changed = original
        .replace("line 2\n", "first change\n")
        .replace("line 35\n", "other change\n");
    fs::write(&file, &changed).unwrap();
    let rows = git::changes(p).unwrap();
    assert_eq!(rows.len(), 1);
    let patch = git::diff(p, &rows[0], false).unwrap();
    assert_eq!(patch.hunks.len(), 2);
    git::stage_hunk(p, &patch, 0, false).unwrap();
    let rows = git::changes(p).unwrap();
    assert!(rows[0].unstaged() && rows[0].staged());
    let staged = git::diff(p, &rows[0], true).unwrap();
    assert!(staged.text.contains("+first change"));
    assert!(!staged.text.contains("other change"));
    git::stage_hunk(p, &staged, 0, true).unwrap();
    assert!(!git::changes(p).unwrap()[0].staged());
    git::stage_hunk(p, &patch, 1, false).unwrap();
    let second = git::diff(p, &git::changes(p).unwrap()[0], true).unwrap();
    assert!(second.text.contains("+other change"));
    assert!(!second.text.contains("+first change"));
    assert!(git::stage_hunk(p, &patch, 2, false).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), changed);
}

#[cfg(unix)]
#[test]
fn preview_rejects_symlink_outside_the_project() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("work");
    fs::create_dir(&p).unwrap();
    let outside = t.path().join("note");
    fs::write(&outside, "other project").unwrap();
    std::os::unix::fs::symlink(outside, p.join("alias")).unwrap();
    assert!(files::load(&p, Path::new("alias"), files::INITIAL_LIMIT).is_err());
}
#[cfg(unix)]
#[test]
fn terminal_reaches_shell_and_resizes_without_losing_output() {
    let t = tempfile::tempdir().unwrap();
    let mut term = terminal::Terminal::start(t.path(), &Default::default()).unwrap();
    term.resize(13, 72).unwrap();
    term.send(b"printf 'PI_PTY_%s\\n' 42; stty size\r").unwrap();
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        let s = term.text();
        if s.contains("PI_PTY_42") && s.contains("13 72") {
            break;
        }
        assert!(Instant::now() < end, "{s}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub(crate) fn gui_fixture(root: &Path) -> (storage::Paths, std::path::PathBuf, tiny_http::Server) {
    let project = root.join("project");
    let agent = root.join("agent");
    let profile = root.join("profile");
    for p in [&project, &agent, &profile] {
        fs::create_dir(p).unwrap();
    }
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let address = server.server_addr().to_ip().unwrap();
    fs::write(agent.join("models.json"),json!({"providers":{"fixture":{"baseUrl":format!("http://{address}/v1"),"api":"openai-completions","apiKey":"fixture","models":[{"id":"local","name":"local","reasoning":false,"input":["text"],"contextWindow":20000,"maxTokens":512}]}}}).to_string()).unwrap();
    fs::write(
        agent.join("settings.json"),
        json!({"defaultProvider":"fixture","defaultModel":"local","defaultThinkingLevel":"off"})
            .to_string(),
    )
    .unwrap();
    fs::write(
        profile.join("pi-desktop.json"),
        r#"{"theme":"light","language":"en","alertSoundEnabled":false}"#,
    )
    .unwrap();
    (
        storage::Paths {
            agent,
            desktop: profile,
        },
        project,
        server,
    )
}
pub(crate) fn gui_reply(req: tiny_http::Request, reply: &str) {
    let chunk = |delta: serde_json::Value, reason: serde_json::Value| {
        json!({"id":"q","object":"chat.completion.chunk","model":"local","created":1,"choices":[{"index":0,"delta":delta,"finish_reason":reason}]}).to_string()
    };
    let result = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        chunk(json!({"role":"assistant","content":reply}), json!(null)),
        chunk(json!({}), json!("stop"))
    );
    req.respond(
        tiny_http::Response::from_string(result).with_header(
            tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
        ),
    )
    .unwrap();
}
// Run by native/qa/check.py after building the bundled native runtime. No remote model is contacted.
#[test]
#[ignore = "requires an adjacent built pi-runtime; run native/qa/check.py"]
fn send_from_graphical_composer_renders_answer_from_native_worker() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let (paths, project, server) = gui_fixture(&root);
    let model = std::thread::spawn(move || {
        let mut req = server
            .recv_timeout(Duration::from_secs(18))
            .unwrap()
            .expect("No local request from composer");
        let body: serde_json::Value = serde_json::from_reader(req.as_reader()).unwrap();
        assert_eq!(body["model"], "local");
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["role"] == "user"
                    && m["content"].to_string().contains("Desktop input contract"))
        );
        gui_reply(req, "Native GUI response");
    });
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .build_eframe(|cc| App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap());
    h.run_steps(3);
    h.event(egui::Event::Text("Desktop input contract".into()));
    h.run_steps(2);
    assert_eq!(h.state().chats[0].draft, "Desktop input contract");
    h.get_by_label("Send").click();
    h.run_steps(3);
    let end = Instant::now() + Duration::from_secs(20);
    while h.query_by_label("Native GUI response").is_none() {
        assert!(
            Instant::now() < end,
            "status: {} {}",
            h.state().error,
            h.state().chats[0].error
        );
        std::thread::sleep(Duration::from_millis(25));
        h.step();
    }
    model.join().unwrap();
    h.get_by_label("Tree").click();
    h.run_steps(3);
    let deadline = Instant::now() + Duration::from_secs(4);
    while h.state().chats[0].history.active.len() < 2 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
    assert!(h.state().chats[0].file.as_ref().unwrap().is_file());
}

#[test]
fn legacy_history_previews_without_modifying_original_file() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("old.jsonl");
    let original = [
        json!({"type":"session","cwd":temp.path(),"id":"old"}),
        json!({"type":"message","message":{"role":"user","content":"hello"}}),
        json!({"type":"message","message":{"role":"hookMessage","content":"extension"}}),
    ]
    .map(|r| r.to_string())
    .join("\n")
        + "\n";
    fs::write(&file, &original).unwrap();
    let transcript = sessions::Transcript::load(&file, temp.path()).unwrap();
    assert_eq!(transcript.active, [0, 1]);
    assert_eq!(transcript.turns, [0]);
    assert_eq!(transcript.rows[1].role, "custom");
    assert_eq!(transcript.rows[0].id, "desktop-legacy/0");
    assert_eq!(fs::read_to_string(file).unwrap(), original);
}

#[test]
fn changing_a_custom_model_preserves_other_models_options_and_credentials() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("models.json");
    fs::write(&file,json!({"providers":{"fixture":{"apiKey":"keep","headers":{"X-Test":"yes"},"models":[{"id":"a","reasoning":true},{"id":"b"}]}},"extra":12}).to_string()).unwrap();
    let mut doc = crate::model_settings::Document::load(&file).unwrap();
    let provider = doc.providers_mut().get_mut("fixture").unwrap();
    provider["baseUrl"] = json!("http://localhost:9800/v1");
    provider["models"][0]["name"] = json!("New display");
    doc.save(&file, |_| Ok(())).unwrap();
    let result = serde_json::Value::Object(storage::read_object(&file).unwrap());
    assert_eq!(result["providers"]["fixture"]["apiKey"], "keep");
    assert_eq!(result["providers"]["fixture"]["headers"]["X-Test"], "yes");
    let a = &result["providers"]["fixture"]["models"][0];
    assert_eq!(a["name"], "New display");
    assert_eq!(a["reasoning"], true);
    assert_eq!(result["providers"]["fixture"]["models"][1]["id"], "b");
    assert_eq!(result["extra"], 12);
}

#[test]
fn switch_conflict_stash_rollback_and_worktrees_on_real_git_repository() {
    use branches::{Action, Outcome, Switch};
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap().join("project");
    fs::create_dir(&root).unwrap();
    let run = |args: &[&str]| git::output(&root, args).unwrap();
    run(&["init", "-q", "-b", "main"]);
    run(&["config", "user.name", "Fixture"]);
    run(&["config", "user.email", "fixture@example.invalid"]);
    let file = root.join("a.txt");
    fs::write(&file, "main\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-qm", "initial"]);
    run(&["switch", "-qc", "feature"]);
    fs::write(&file, "feature\n").unwrap();
    run(&["commit", "-qam", "feature"]);
    run(&["switch", "-q", "main"]);
    fs::write(&file, "local\n").unwrap();
    let switch = |name: &str, stash| {
        Action::Switch(Switch {
            name: name.into(),
            stash,
            create: false,
            remote: false,
        })
    };
    assert!(
        matches!(branches::run(&root,switch("feature",false)).unwrap(),Outcome::Conflict(_,files) if files==["a.txt"])
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "local\n");
    assert!(branches::run(&root, switch("no-such-branch", true)).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "local\n");
    branches::run(&root, switch("feature", true)).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "feature\n");
    branches::run(&root, switch("main", false)).unwrap();
    let repo = branches::Repository::read(&root).unwrap();
    assert!(repo.branches.iter().any(|b| b.current && b.name == "main"));
    branches::run(&root, Action::Restore(repo.stash.unwrap())).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "local\n");
    assert!(run(&["stash", "list"]).is_empty());
    branches::run(
        &root,
        Action::Add {
            branch: "qa/topic".into(),
            base: "feature".into(),
            origin: false,
            pr: None,
        },
    )
    .unwrap();
    let repo = branches::Repository::read(&root).unwrap();
    let topic = repo.trees.iter().find(|t| t.branch == "qa/topic").unwrap();
    assert_eq!(
        fs::read_to_string(topic.path.join("a.txt")).unwrap(),
        "feature\n"
    );
    assert!(
        repo.branches
            .iter()
            .find(|b| b.name == "qa/topic")
            .unwrap()
            .other_tree
            .is_some()
    );
    assert!(
        branches::run(
            &root,
            Action::Remove {
                path: root.clone(),
                force: true
            }
        )
        .is_err()
    );
    fs::write(topic.path.join("new"), "untracked").unwrap();
    assert!(
        branches::run(
            &root,
            Action::Remove {
                path: topic.path.clone(),
                force: false
            }
        )
        .is_err()
    );
    assert!(topic.path.join("new").is_file());
    branches::run(
        &root,
        Action::Remove {
            path: topic.path.clone(),
            force: true,
        },
    )
    .unwrap();
    assert!(!topic.path.exists());
}

#[test]
#[ignore = "requires the native worker; run native/qa/check.py"]
fn occupied_workers_survive_capacity_and_stale_background_workers_are_reclaimed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let paths = storage::Paths {
        agent: root.join("agent"),
        desktop: root.join("desktop"),
    };
    fs::create_dir_all(&paths.agent).unwrap();
    fs::create_dir_all(&paths.desktop).unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    fs::write(paths.agent.join("models.json"),json!({"providers":{"test":{"baseUrl":format!("http://{addr}/v1"),"api":"openai-completions","apiKey":"fixture","models":[{"id":"mock","name":"mock","contextWindow":12000,"maxTokens":512}]}}}).to_string()).unwrap();
    fs::write(
        paths.settings(),
        json!({"defaultProvider":"test","defaultModel":"mock","defaultThinkingLevel":"off"})
            .to_string(),
    )
    .unwrap();
    fs::write(
        paths.config(),
        json!({"maxSessionWorkers":"2","sessionWorkerIdleTimeoutMinutes":"0"}).to_string(),
    )
    .unwrap();
    let ctx = egui::Context::default();
    let mut app = App::create(&ctx, paths, Some(project), None, None).unwrap();
    let response = |request: tiny_http::Request| {
        let event = json!({"id":"1","object":"chat.completion.chunk","created":1,"model":"mock","choices":[{"index":0,"delta":{"role":"assistant","content":"completed"},"finish_reason":"stop"}]});
        request
            .respond(
                tiny_http::Response::from_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
                    .with_header(
                        tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
                    ),
            )
            .unwrap();
    };
    let poll = |app: &mut App, condition: &dyn Fn(&App) -> bool| {
        let limit = Instant::now() + Duration::from_secs(12);
        while !condition(app) {
            assert!(
                Instant::now() < limit,
                "{}; {:?}",
                app.error,
                app.chats
                    .iter()
                    .map(|c| (&c.error, c.busy, c.queued.len()))
                    .collect::<Vec<_>>()
            );
            app.poll(&ctx);
            std::thread::sleep(Duration::from_millis(8));
        }
    };
    app.chats[0].draft = "first".into();
    app.send(&ctx, false).unwrap();
    let first = server
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    app.new_chat().unwrap();
    app.chats[1].draft = "second".into();
    app.send(&ctx, false).unwrap();
    let second = server
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    app.chats[1].draft = "a queued follow-up".into();
    app.send(&ctx, true).unwrap();
    poll(&mut app, &|a| a.chats[1].queued == ["a queued follow-up"]);
    app.chats[1].restore_queue().unwrap();
    poll(&mut app, &|a| {
        a.chats[1].queued.is_empty() && a.chats[1].draft == "a queued follow-up"
    });
    app.new_chat().unwrap();
    app.chats[2].draft = "third".into();
    assert!(app.send(&ctx, false).is_err());
    assert_eq!(app.chats[2].draft, "third");
    app.setting("maxSessionWorkers", json!(1)).unwrap();
    app.poll(&ctx);
    assert!(app.chats[0].busy && app.chats[1].busy);
    assert!(app.chats[0].worker.is_some() && app.chats[1].worker.is_some());
    app.setting("maxSessionWorkers", json!(2)).unwrap();
    response(first);
    poll(&mut app, &|a| a.chats[0].can_evict());
    // A new admission can arrive before the next maintenance frame after lowering the cap.
    app.setting("maxSessionWorkers", json!(1)).unwrap();
    assert!(app.send(&ctx, false).is_err());
    assert!(app.chats[0].worker.is_none() && app.chats[2].worker.is_none());
    assert_eq!(app.chats[2].draft, "third");
    app.setting("maxSessionWorkers", json!(2)).unwrap();
    app.send(&ctx, false).unwrap();
    assert!(app.chats[0].worker.is_none());
    assert!(app.chats[1].worker.is_some() && app.chats[1].busy);
    let third = server
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    response(second);
    response(third);
    poll(&mut app, &|a| {
        a.chats[1].can_evict() && a.chats[2].can_evict()
    });
    let stale = Instant::now() - Duration::from_secs(61);
    app.chats[1].last_idle = stale;
    app.chats[2].last_idle = stale;
    app.poll(&ctx);
    assert!(app.chats[1].worker.is_some() && app.chats[2].worker.is_some());
    app.setting("sessionWorkerIdleTimeoutMinutes", json!("1")).unwrap();
    app.poll(&ctx);
    assert!(app.chats[1].worker.is_none());
    assert!(app.chats[2].worker.is_some());
}

#[cfg(unix)]
#[test]
fn terminal_can_find_copy_and_page_scrollback() {
    let t = tempfile::tempdir().unwrap();
    let mut term = terminal::Terminal::start(t.path(), &Default::default()).unwrap();
    term.resize(6, 80).unwrap();
    term.send(
        b"for n in 1 2 3 4 5 6 7 8 9 10; do printf '\x1b[31mSCROLL_%s\x1b[0m\\n' \"$n\"; done\r",
    )
    .unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while !term.text().contains("SCROLL_10") {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    term.query = "scroll_3".into();
    term.find(false, true);
    assert_eq!(term.found, Some((1, 1)));
    assert!(term.selected_text().contains("SCROLL_3"));
    assert!(term.view().cursor.is_none());
    term.scroll(-10000);
    assert!(term.text().contains("SCROLL_10"));
}

#[test]
fn usage_counts_forks_once_and_keeps_distinct_legacy_calls_with_incremental_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let paths = storage::Paths {
        agent: root.join("agent"),
        desktop: root.join("desktop"),
    };
    let files = paths.agent.join("sessions").join("workspace");
    fs::create_dir_all(&files).unwrap();
    let extra = root.join("custom");
    fs::create_dir(&extra).unwrap();
    fs::write(paths.settings(), json!({"sessionDir":extra}).to_string()).unwrap();
    let original = files.join("original.jsonl");
    let fork = extra.join("fork.jsonl");
    let header = |project: &str, day: u8| json!({"type":"session","cwd":project,"timestamp":format!("2026-01-{day:02}T00:00:00Z")});
    let ts = 1767398400000_i64;
    let call = |id: Option<&str>, t: i64, stop: &str| json!({"type":"message","id":id,"message":{"role":"assistant","timestamp":t,"provider":"local","model":"m","api":"openai-completions","stopReason":stop,"durationMs":300,"ttftMs":20,"usage":{"input":5,"output":2,"cacheRead":8,"cacheWrite":1,"reasoning":1,"cost":{"total":0.01}}}});
    let same = call(Some("a"), ts, "stop");
    let legacy = call(None, ts + 1, "stop");
    let write = |path: &Path, head: serde_json::Value| {
        fs::write(
            path,
            [head, same.clone(), legacy.clone()]
                .map(|v| v.to_string())
                .join("\n")
                + "\n",
        )
        .unwrap();
    };
    write(&original, header("original", 1));
    write(&fork, header("copy", 2));
    let q = usage::Query {
        days: 0,
        ..Default::default()
    };
    let get = || usage::report(&paths, &[], &q, ts + 10000, 480).unwrap();
    let first = get();
    assert_eq!(first.total.count, 3);
    assert_eq!(first.total.tokens(), 48);
    assert_eq!(first.projects["original"].count, 2);
    assert_eq!(first.projects["copy"].count, 1);
    assert_eq!(first.scanned, 2);
    assert_eq!(get().scanned, 0);
    let mut f = fs::OpenOptions::new().append(true).open(&fork).unwrap();
    writeln!(f, "{}", call(Some("b"), ts + 3, "error")).unwrap();
    drop(f);
    let after = get();
    assert_eq!(after.total.count, 4);
    assert_eq!(after.appended, 1);
    assert_eq!(after.total.errors, 1);
    assert_eq!(after.total.timed, 3);
    fs::remove_file(&original).unwrap();
    let only = get();
    assert_eq!(only.total.count, 3);
    assert_eq!(only.projects.len(), 1);
    fs::write(
        &fork,
        format!(
            "{}\n{}",
            header("replaced", 1),
            call(Some("c"), ts, "length")
        ),
    )
    .unwrap();
    let after = get();
    assert_eq!(after.total.count, 1);
    assert_eq!(after.total.length, 1);
    assert!(after.projects.contains_key("replaced"));
}

#[test]
fn adapter_identity_precedence_errors_and_nested_fields_match_reference() {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    let project = dir.path().join("project");
    let local = project.join(".pi/desktop/adapters");
    fs::create_dir_all(&local).unwrap();
    fs::create_dir(&user).unwrap();
    assert_eq!(
        serde_json::from_str::<Vec<serde_json::Value>>(adapters::BUILTIN)
            .unwrap()
            .len(),
        43
    );
    assert_eq!(adapters::identity("npm:@scope/pkg@1.2"), "@scope/pkg");
    assert_eq!(
        adapters::identity("/tmp/a/node_modules/@scope/pkg/dist/tool.js"),
        "@scope/pkg"
    );
    let make = |id: &str, tool: &str| json!({"id":id,"tier":"partial","match":{"names":["npm:pi-goal"],"tools":[tool]}});
    fs::write(
        user.join("one.json"),
        make("my-goal", "local_goal").to_string(),
    )
    .unwrap();
    fs::write(
        local.join("one.json"),
        make("project-goal", "project_tool").to_string(),
    )
    .unwrap();
    fs::write(
        local.join("two.json"),
        make("duplicate", "unused").to_string(),
    )
    .unwrap();
    fs::write(local.join("broken.json"), "{").unwrap();
    let catalog = adapters::Catalog::load(&user, Some(&project));
    assert!(
        !catalog
            .items
            .iter()
            .any(|a| matches!(a.id(), "my-goal" | "pi-goal" | "duplicate"))
    );
    assert_eq!(catalog.tool("project_tool").unwrap().id(), "project-goal");
    assert!(catalog.widget("magic-context-todos").is_some());
    assert!(catalog.errors.iter().any(|e| e.contains("duplicate")));
    assert!(catalog.errors.iter().any(|e| e.contains("broken.json")));
    assert_eq!(
        adapters::card_field(
            "$.details.items.0.name",
            &json!({}),
            &json!({"items":[{"name":"one"}]}),
            &json!(null)
        ),
        Some(&json!("one"))
    );
}

#[test]
fn review_scopes_follow_the_active_turn_ignore_failed_tools_and_anchor_diff_lines() {
    use review::Scope;
    let row = |role: &str, content: serde_json::Value| {
        sessions::Row::message(&json!({"role":role,"content":content}))
    };
    let tool = |id: &str, path: &str| json!({"type":"toolCall","name":"edit","id":id,"arguments":{"path":path}});
    let rows = [
        row("user", json!("first")),
        row("assistant", json!([tool("one", "earlier.txt")])),
        row("user", json!("next")),
        row(
            "assistant",
            json!([
                tool("two", "new.txt"),
                tool("three", "failed.txt"),
                tool("outside", "../other")
            ]),
        ),
        sessions::Row::message(
            &json!({"role":"toolResult","toolCallId":"three","isError":true,"content":"failed"}),
        ),
    ];
    let project = Path::new("/project");
    let names = |scope| {
        review::touched(project, rows.iter(), scope)
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(Scope::Turn), ["new.txt"]);
    assert_eq!(names(Scope::Session), ["earlier.txt", "new.txt"]);
    let patch = "--- a/file\n+++ b/file\n@@ -8,2 +8,3 @@\n context\n-old\n+new\n+extra\n";
    let lines = review::annotate(patch);
    assert_eq!((lines[4].old, lines[4].new), (Some(9), None));
    assert_eq!((lines[6].old, lines[6].new), (None, Some(10)));
    assert_eq!(review::split_lines(&lines).last(), Some(&(None, Some(6))));
}

#[test]
fn splits_preserve_sessions_geometry_snap_and_focus_across_rearrangement() {
    use crate::split::{Layout, Preset, Side};
    let mut split = Layout::default();
    let size = egui::vec2(1500., 900.);
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    split.assign(10);
    let first = split.active;
    assert!(split.open(first, Side::Right, Some(11), size));
    let second = split.active;
    assert!(split.open(second, Side::Bottom, Some(12), size));
    assert!(split.open(split.active, Side::Right, Some(13), size));
    let last = split.active;
    assert!(!split.open(last, Side::Right, Some(14), size));
    split.preset(Preset::Grid);
    let rects = split.geometry(area);
    let top_left = rects.panes[0].1;
    let bottom_right = rects.panes[3].1;
    assert_eq!(top_left.min, area.min);
    assert_eq!(bottom_right.max, area.max);
    assert_eq!(top_left.size(), bottom_right.size());
    assert_eq!(split.neighbour(Side::Left), Some(rects.panes[2].0.id));
    let grip = rects.handles[1];
    let pos = egui::pos2(grip.area.width() / 3., grip.area.center().y);
    assert_eq!(split.resize(grip, pos), Some("1/3"));
    assert!((split.geometry(area).panes[0].1.width() - (area.width() - 6.) / 3.).abs() < 1.);
    assert!(split.focus_mode(egui::vec2(520., 380.)));
    split.relocate(last, first, None);
    assert_eq!(split.geometry(area).panes[0].0.id, last);
    assert_eq!(split.chat(last), Some(13));
    split.relocate(last, second, Some(Side::Left));
    split.preset(Preset::MainLeft);
    assert_eq!(split.geometry(area).panes[0].0.id, last);
    split.equalize();
    assert!(split.valid());
    split.assign(10);
    assert_eq!(split.active, first);
    split.close(first);
    assert_eq!(split.count(), 3);
    assert_eq!(split.pane_for(10), None);
}

#[test]
fn desktop_split_shortcuts_keep_drafts_and_restore_layout_while_workers_stay_lazy() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let project = base.join("repo");
    fs::create_dir(&project).unwrap();
    let paths = storage::Paths {
        agent: base.join("agent"),
        desktop: base.join("desktop"),
    };
    let build = || {
        Harness::builder()
            .with_size(egui::vec2(1480., 940.))
            .build_eframe(|cc| {
                App::create(
                    &cc.egui_ctx,
                    paths.clone(),
                    Some(project.clone()),
                    None,
                    None,
                )
                .unwrap()
            })
    };
    let mut harness = build();
    harness.run_steps(3);
    harness.event(egui::Event::Text("draft for the left pane".into()));
    harness.run_steps(2);
    let left = harness.state().selected.unwrap();
    assert_eq!(harness.state().chats[left].draft, "draft for the left pane");
    let key = |h: &mut Harness<'_, App>, key, mods| {
        h.input_mut().modifiers = mods;
        h.event(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: mods,
        });
        h.step();
        h.input_mut().modifiers = egui::Modifiers::NONE;
        h.event(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
    };
    key(&mut harness, egui::Key::Backslash, egui::Modifiers::COMMAND);
    assert_eq!(harness.state().workspace.layout.count(), 2);
    let other = harness.state().selected.unwrap();
    assert_ne!(other, left);
    harness.event(egui::Event::Text("right draft".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().chats[other].draft, "right draft");
    key(
        &mut harness,
        egui::Key::ArrowLeft,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
    );
    assert_eq!(harness.state().selected, Some(left));
    assert_eq!(harness.state().chats[left].draft, "draft for the left pane");
    assert!(harness.state().chats.iter().all(|c| c.worker.is_none()));
    harness.state().save_workspace().unwrap();
    let focused = harness.state().workspace.layout.active;
    drop(harness);
    let mut restored = build();
    restored.run_steps(2);
    assert_eq!(restored.state().workspace.layout.count(), 2);
    assert_eq!(restored.state().workspace.layout.active, focused);
    assert!(restored.state().chats.iter().all(|c| c.worker.is_none()));
}

#[test]
fn file_search_previews_and_native_mutations_respect_workspace_and_reference_limits() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let folder = files::create(&root, &root, "src/sample", true).unwrap();
    let file = files::create(&root, &folder, "two words.rs", false).unwrap();
    fs::write(&file, "a\nπ after\r\nthird").unwrap();
    let files::Page::Source(preview) = files::load(&root, &file, 3).unwrap() else {
        panic!("expected text")
    };
    assert!(preview.truncated);
    assert_eq!(preview.text.as_str(), "a\n");
    let files::Page::Source(full) = files::load(&root, &file, files::FULL_LIMIT).unwrap() else {
        panic!("expected text")
    };
    assert_eq!(full.line(1), "π after");
    assert_eq!(full.mode, files::Mode::Code);
    let result = files::search(&root, "src/two", &|| false).unwrap();
    assert_eq!(result[0].path, file);
    assert!(files::search(&root, "../two", &|| false).is_err());
    assert!(files::create(&root, &root, "../outside", false).is_err());
    assert_eq!(
        files::reference(Path::new("src/two words.rs"), Some((3, 1))),
        r#"@"src/two words.rs:1-3""#
    );
    assert!(files::create(&root, &folder, "two words.rs", false).is_err());
    let other = files::create(&root, &folder, "old.rs", false).unwrap();
    assert!(files::rename(&root, &file, "old.rs").is_err());
    assert_eq!(fs::metadata(other).unwrap().len(), 0);
    let updated = files::rename(&root, &file, "new.rs").unwrap();
    assert_eq!(fs::read_to_string(updated).unwrap(), "a\nπ after\r\nthird");
    let png = root.join("diagram.png");
    image::RgbaImage::from_pixel(16, 8, image::Rgba([3, 7, 11, 255]))
        .save(&png)
        .unwrap();
    let files::Page::Image(im) = files::load(&root, &png, 1).unwrap() else {
        panic!("expected image")
    };
    assert_eq!(im.size, [16, 8]);
    assert_eq!(im.pixels[0].to_array(), [3, 7, 11, 255]);
    fs::write(root.join("test.pdf"), b"%PDF").unwrap();
    assert!(matches!(
        files::load(&root, Path::new("test.pdf"), 1).unwrap(),
        files::Page::External(4)
    ));
}

#[test]
fn saved_message_images_decode_from_the_requested_entry_and_live_images_render_the_same_pixels() {
    use crate::sessions::Part;
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let tile = image::RgbaImage::from_pixel(8, 4, image::Rgba([5, 11, 19, 255]));
    let mut stream = std::io::Cursor::new(Vec::new());
    tile.write_to(&mut stream, image::ImageFormat::Png).unwrap();
    let block = json!({"type":"image","mimeType":"image/png","data":base64::engine::general_purpose::STANDARD.encode(stream.into_inner())});
    let msg = json!({"role":"user","content":[{"type":"text","text":"preview"},block]});
    let live = sessions::Row::message(&msg);
    let Part::Image(im) = &live.parts[1] else {
        panic!("expected image")
    };
    assert_eq!(im.pixels(None, "").unwrap().size, [8, 4]);
    let hdr = json!({"type":"session","version":3,"id":"sid","cwd":root});
    let entry = json!({"type":"message","id":"abcd1111","parentId":null,"message":msg});
    let session = root.join("session.jsonl");
    fs::write(&session, format!("{hdr}\n{entry}\n")).unwrap();
    let parsed = sessions::Transcript::load(&session, &root).unwrap();
    let row = &parsed.rows[0];
    let Part::Image(im) = &row.parts[1] else {
        panic!("expected image")
    };
    let pixels = im.pixels(Some(&session), &row.id).unwrap();
    assert_eq!(pixels.pixels[0].to_array(), [5, 11, 19, 255]);
    fs::write(
        &session,
        format!(
            "{hdr}\n{}\n",
            entry.to_string().replace("abcd1111", "abcd2222")
        ),
    )
    .unwrap();
    assert!(im.pixels(Some(&session), &row.id).is_err());
    let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="8"><rect width="18" height="8" fill="red"/></svg>"#;
    assert_eq!(files::decode_svg(svg, 10).unwrap().size, [10, 4]);
}

#[test]
fn graphical_file_browser_selects_source_lines_and_inserts_a_scoped_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(
        project.join("two words.txt"),
        "first line\nsecond line\nthird line\n",
    )
    .unwrap();
    let paths = storage::Paths {
        agent: root.join("agent"),
        desktop: root.join("profile"),
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400., 840.))
        .build_eframe(|cc| App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap());
    h.run_steps(2);
    h.get_by_label("Files").click();
    h.run_steps(3);
    h.get_by_label("two words.txt").click();
    let deadline = Instant::now() + Duration::from_secs(4);
    while h.query_by_label("second line").is_none() {
        assert!(
            Instant::now() < deadline,
            "file pane error {}",
            h.state().error
        );
        std::thread::sleep(Duration::from_millis(12));
        h.step();
    }
    h.get_by_label("2").click();
    h.run_steps(2);
    h.get_by_label("Add lines to chat 2–2").click();
    h.run_steps(2);
    let id = h.state().selected.unwrap();
    assert_eq!(h.state().chats[id].draft, "@\"two words.txt:2\" ");
    assert!(h.state().chats[id].worker.is_none());
}

#[test]
fn unicode_mentions_and_graphical_completions_apply_at_the_caret_and_route_builtins_locally() {
    use crate::completions::{Kind, token_at};
    let text = "中文 @src/file 之后";
    let t = token_at(text, "中文 @src/fi".chars().count()).unwrap();
    assert_eq!(t.kind, Kind::File);
    assert_eq!(&text[t.range], "@src/fi");
    assert!(token_at("someone@example", 15).is_none());
    assert!(token_at("@\"two words/\"", 13).is_none());
    assert_eq!(token_at("/thinking hi", 12).unwrap().kind, Kind::Thinking);
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("two words.txt"), "source").unwrap();
    let paths = storage::Paths {
        agent: root.join("agent"),
        desktop: root.join("profile"),
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400., 840.))
        .build_eframe(|cc| App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap());
    h.run_steps(3);
    h.event(egui::Event::Text("请看 @two".into()));
    let deadline = Instant::now() + Duration::from_secs(4);
    while h.query_by_label("two words.txt").is_none() {
        assert!(
            Instant::now() < deadline,
            "missing completion, editor holds {}",
            h.state().chats[0].draft
        );
        std::thread::sleep(Duration::from_millis(15));
        h.step();
    }
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    h.event(egui::Event::Text("now".into()));
    h.run_steps(2);
    assert_eq!(h.state().chats[0].draft, "请看 @\"two words.txt\" now");
    let first = h.state().selected.unwrap();
    h.state_mut().new_chat().unwrap();
    h.run_steps(2);
    h.event(egui::Event::Text("/review".into()));
    h.run_steps(3);
    assert!(h.query_by_label("/review").is_some());
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().dock.shows(app::Dock::Review));
    assert_ne!(h.state().selected, Some(first));
    assert!(
        h.state().chats[h.state().selected.unwrap()]
            .draft
            .is_empty()
    );
    assert!(h.state().chats.iter().all(|c| c.worker.is_none()));
}

#[test]
fn mcp_config_respects_nearest_trust_overrides_and_concurrent_edits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let project = root.join("parent/project");
    let agent = root.join("agent");
    let global = agent.join("mcp.json");
    let local = project.join(".pi/mcp.json");
    let def = json!({"command":"echo","args":["a b"],"extra":{"preserve":true}});
    mcp::save(&global, "echo1", def.clone(), None).unwrap();
    storage::edit_object(&global, |m| {
        m.insert("custom".into(), json!(42));
    })
    .unwrap();
    mcp::patch(&local, "echo1", "enabled", Some(json!(false)), true).unwrap();
    mcp::save(
        &local,
        "local",
        json!({"url":"https://fixture.invalid/mcp"}),
        None,
    )
    .unwrap();
    let untrusted = mcp::Config::read(&agent, Some(&project));
    assert!(!untrusted.trusted);
    assert_eq!(untrusted.rows.len(), 1);
    assert_eq!(untrusted.rows["echo1"].config, def);
    let trust = agent.join("trust.json");
    storage::edit_object(&trust, |m| {
        m.insert(
            project.parent().unwrap().to_string_lossy().into_owned(),
            json!(true),
        );
    })
    .unwrap();
    let view = mcp::Config::read(&agent, Some(&project));
    assert!(view.trusted && view.auto);
    assert_eq!(view.rows["echo1"].base, def);
    assert_eq!(view.rows["echo1"].config["enabled"], false);
    assert_eq!(view.rows["local"].source, local);
    mcp::patch(&local, "echo1", "exposure", Some(json!("direct")), true).unwrap();
    mcp::patch(&local, "echo1", "enabled", None, true).unwrap();
    assert_eq!(
        storage::read_object(&local).unwrap()["mcpServers"]["echo1"],
        json!({"exposure":"direct"})
    );
    mcp::patch(&local, "echo1", "exposure", None, true).unwrap();
    assert!(
        storage::read_object(&local).unwrap()["mcpServers"]
            .get("echo1")
            .is_none()
    );
    let (imported, errors) = mcp::import(&global, r#"{"servers":{"docs":{"type":"http","url":"https://fixture.invalid/mcp"},"invalid name":{"command":"no"},"bad":{"type":"sse","url":"https://fixture.invalid/mcp"}}}"#).unwrap();
    assert_eq!((imported, errors.len()), (1, 2));
    assert!(
        !mcp::Config::read(&agent, None).rows["docs"]
            .base
            .as_object()
            .unwrap()
            .contains_key("type")
    );
    mcp::patch(&global, "echo1", "exposure", Some(json!("deferred")), false).unwrap();
    assert!(mcp::save(&global, "renamed", def.clone(), Some(("echo1", &def))).is_err());
    let current = mcp::Config::read(&agent, None).rows["echo1"].base.clone();
    mcp::save(
        &global,
        "renamed",
        current.clone(),
        Some(("echo1", &current)),
    )
    .unwrap();
    mcp::auto(&global, false).unwrap();
    assert_eq!(storage::read_object(&global).unwrap()["custom"], 42);
    let edited = mcp::Config::read(&agent, Some(&project));
    assert!(!edited.auto && !edited.rows.contains_key("echo1"));
    assert_eq!(edited.rows["renamed"].base["extra"], def["extra"]);
    storage::edit_object(&trust, |m| {
        m.insert(project.to_string_lossy().into_owned(), json!(false));
    })
    .unwrap();
    assert!(!mcp::Config::read(&agent, Some(&project)).trusted);
}

#[test]
fn graphical_mcp_settings_save_toggle_and_import_from_another_client() {
    use egui::accesskit::Role;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let paths = storage::Paths {
        agent: root.join("agent"),
        desktop: root.join("profile"),
    };
    let global = paths.agent.join("mcp.json");
    let mut h = Harness::builder()
        .with_size(egui::vec2(1360., 960.))
        .build_eframe(|cc| App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap());
    h.run_steps(3);
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_label("MCP").click();
    h.run_steps(3);
    h.get_by_label("Add server").click();
    h.run_steps(3);
    for (role, label, value) in [
        (Role::TextInput, "Name", "fixture"),
        (Role::TextInput, "Command", "fixture-missing-binary"),
        (
            Role::MultilineTextInput,
            "Arguments (one per line)",
            "a b\nsecond",
        ),
    ] {
        h.get_by_role_and_label(role, label).click();
        h.run_steps(2);
        h.event(egui::Event::Text(value.into()));
        h.run_steps(2);
    }
    h.get_by_label("Save").scroll_to_me();
    h.run_steps(12);
    h.get_by_label("Save").click();
    h.run_steps(4);
    let definition = json!({"command":"fixture-missing-binary","args":["a b","second"]});
    assert_eq!(
        storage::read_object(&global).unwrap()["mcpServers"]["fixture"],
        definition
    );
    h.get_by_label("fixture").click();
    h.run_steps(4);
    assert_eq!(
        storage::read_object(&global).unwrap()["mcpServers"]["fixture"]["enabled"],
        false
    );
    h.get_by_label("Import").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::MultilineTextInput, "Import from another client")
        .click();
    h.run_steps(2);
    h.event(egui::Event::Text(
        r#"{"servers":{"docs":{"type":"http","url":"http://127.0.0.1:1","enabled":false}}}"#.into(),
    ));
    h.run_steps(2);
    h.get_by_label("Import servers").click();
    h.run_steps(4);
    assert_eq!(
        storage::read_object(&global).unwrap()["mcpServers"]["docs"],
        json!({"url":"http://127.0.0.1:1","enabled":false})
    );
}

#[test]
fn timeline_click_drag_and_keyboard_browse_across_pages_without_touching_the_session() {
    use eframe::egui::{Key, Modifiers, PointerButton};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let paths = storage::Paths {
        agent: root.join("agent"),
        desktop: root.join("profile"),
    };
    storage::edit_object(&paths.config(), |m| {
        m.insert("language".into(), json!("en"));
    })
    .unwrap();
    let file = project.join("history.jsonl");
    let mut lines = vec![json!({"type":"session","version":3,"id":"test","cwd":project})];
    let mut parent = None;
    for i in 1..=32 {
        for (role, text) in [
            ("user", format!("QUESTION-{i:02}")),
            (
                "assistant",
                format!(
                    "Reply {i}.\n\n{}",
                    "Line of a longer answer.\n\n".repeat(11)
                ),
            ),
        ] {
            let id = format!("{role}-{i}");
            lines.push(json!({"type":"message","id":id,"parentId":parent,"message":{"role":role,"content":[{"type":"text","text":text}]}}));
            parent = Some(id);
        }
    }
    let bytes = lines.iter().map(|v| format!("{v}\n")).collect::<String>();
    fs::write(&file, &bytes).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .build_eframe(|cc| {
            App::create(&cc.egui_ctx, paths, Some(project), Some(file.clone()), None).unwrap()
        });
    let deadline = Instant::now() + Duration::from_secs(5);
    while h.query_by_label("Conversation timeline").is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    h.run_steps(12);
    let id = h.state().selected.unwrap();
    assert_eq!(h.state().chats[id].timeline.count(), 32);
    assert_eq!(h.state().chats[id].timeline.active, 31);
    assert!(h.query_by_label("QUESTION-01").is_none());
    let rail = h.get_by_label("Conversation timeline").rect();
    let top = egui::pos2(rail.center().x, rail.top() + 4.);
    let mid = rail.center();
    let pointer = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(top));
    h.event(pointer(top, true));
    h.run_steps(3);
    assert_eq!(h.state().chats[id].timeline.active, 0);
    h.event(egui::Event::PointerMoved(mid));
    h.run_steps(4);
    h.event(pointer(mid, false));
    h.run_steps(4);
    let middle = h.state().chats[id].timeline.active;
    assert!((14..=17).contains(&middle), "{middle}");
    assert!(h.query_by_label("QUESTION-32").is_none());
    h.key_press(Key::ArrowDown);
    h.run_steps(3);
    assert_eq!(h.state().chats[id].timeline.active, middle + 1);
    h.key_press(Key::Home);
    h.run_steps(3);
    assert_eq!(h.state().chats[id].timeline.active, 0);
    h.key_press(Key::End);
    h.run_steps(3);
    assert_eq!(h.state().chats[id].timeline.active, 31);
    h.get_by_role(egui::accesskit::Role::MultilineTextInput)
        .click();
    h.run_steps(2);
    h.event(egui::Event::Text("保持这个草稿".into()));
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
    h.run_steps(3);
    let chat = &h.state().chats[id];
    assert_eq!(chat.timeline.active, 30);
    assert_eq!(chat.draft, "保持这个草稿");
    assert!(chat.worker.is_none());
    assert_eq!(fs::read_to_string(&file).unwrap(), bytes);
}

#[test]
fn notification_grace_period_read_flags_quiet_hours_and_redacted_previews() {
    use crate::notifications::{GRACE, Inbox, Outcome, Settings, Signal, Tracker, preview};
    let now = Instant::now();
    let mut conf = Settings::read(&Default::default());
    let mut inbox = Inbox::default();
    let mut tracker = Tracker::default();
    let root = Path::new("qa");
    assert_eq!(
        preview(
            "Read /Users/demo/token and ?api_key=sample for Bearer dummy_value",
            140
        ),
        "Read [path] and ?api_key=[redacted] for [redacted]"
    );
    assert_eq!(preview("👩🏽‍💻🏠", 1), "👩🏽‍💻…");
    tracker.start();
    tracker.message("user", &json!(null), "Review", &json!(null));
    tracker.message("assistant", &json!("stop"), "Complete", &json!(null));
    tracker.finish(None);
    tracker.finish(None);
    assert_eq!(tracker.signals.len(), 2);
    inbox.advance(now, 1000, Some(1), true, &conf, app::Lang::En);
    for signal in tracker.signals.drain(..) {
        inbox.event(2, root, None, signal, now, &conf);
    }
    assert!(
        inbox
            .advance(now, 1000, Some(1), true, &conf, app::Lang::En)
            .is_empty()
    );
    assert!(inbox.cards.is_empty());
    assert!(
        inbox
            .advance(now + GRACE, 3000, Some(1), true, &conf, app::Lang::En)
            .is_empty()
    );
    assert_eq!(inbox.unread(), 1);
    assert_eq!(inbox.cards[0].body, "Complete");
    inbox.advance(now + GRACE, 3000, Some(2), true, &conf, app::Lang::En);
    assert_eq!(inbox.unread(), 0);
    let event = || Signal::Settled {
        title: "job".into(),
        body: "ok".into(),
        outcome: Outcome::Done,
        elapsed: Duration::from_secs(1),
    };
    inbox.event(2, root, None, event(), now, &conf);
    inbox.advance(now, 1000, Some(2), false, &conf, app::Lang::En);
    assert_eq!(
        inbox
            .advance(now + GRACE, 3000, Some(2), false, &conf, app::Lang::En)
            .len(),
        1
    );
    conf.dnd = 10000;
    inbox.event(2, root, None, event(), now, &conf);
    assert!(
        inbox
            .advance(now + GRACE, 3000, Some(2), false, &conf, app::Lang::En)
            .is_empty()
    );
    inbox.event(2, root, None, event(), now, &conf);
    inbox.event(2, root, None, Signal::Started, now, &conf);
    assert!(inbox.next_deadline().is_none());
    inbox.event(
        2,
        root,
        None,
        Signal::Settled {
            title: String::new(),
            body: String::new(),
            outcome: Outcome::Cancelled,
            elapsed: Duration::ZERO,
        },
        now,
        &conf,
    );
    assert!(inbox.next_deadline().is_none());
}

#[test]
#[ignore = "requires an adjacent built pi-runtime; run native/qa/check.py"]
fn background_completion_from_native_worker_opens_the_session_and_reads_its_inbox_entry() {
    use std::sync::mpsc;
    let temp = tempfile::tempdir().unwrap();
    let (paths, project, server) = gui_fixture(&temp.path().canonicalize().unwrap());
    let (release, hold) = mpsc::channel();
    let (accepted, received) = mpsc::channel();
    let model = std::thread::spawn(move || {
        let request = server
            .recv_timeout(Duration::from_secs(15))
            .unwrap()
            .unwrap();
        accepted.send(()).unwrap();
        hold.recv_timeout(Duration::from_secs(10)).unwrap();
        gui_reply(request, "The report is ready.");
    });
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .build_eframe(|cc| App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap());
    h.run_steps(3);
    h.event(egui::Event::Text("Background report".into()));
    h.run_steps(2);
    h.get_by_label("Send").click();
    h.run_steps(3);
    let a = h.state().selected.unwrap();
    let end = Instant::now() + Duration::from_secs(15);
    while received.try_recv().is_err() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    h.run_steps(3);
    assert_ne!(h.state().selected, Some(a));
    release.send(()).unwrap();
    while h.state().notifications.inbox.cards.is_empty() {
        assert!(
            Instant::now() < end,
            "worker error {}",
            h.state().chats[a].error
        );
        std::thread::sleep(Duration::from_millis(15));
        h.step();
    }
    assert_eq!(h.state().notifications.inbox.unread(), 1);
    let c = &h.state().notifications.inbox.cards[0];
    assert_eq!(c.title, "Background report");
    assert_eq!(c.body, "The report is ready.");
    h.get_by_label("Notifications").click();
    h.run_steps(3);
    assert!(h.query_by_label("Recently completed").is_some());
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "Background report")
        .last()
        .unwrap()
        .click();
    h.run_steps(4);
    assert_eq!(h.state().selected, Some(a));
    assert_eq!(h.state().notifications.inbox.unread(), 0);
    assert!(h.query_by_label("The report is ready.").is_some());
    model.join().unwrap();
}
#[test]
fn large_git_patch_scrolls_to_the_last_line_in_both_views() {
    use crate::{
        app::{App, Dock},
        review::Scope,
        tests::gui_fixture,
    };
    use eframe::egui;
    use egui_kittest::{Harness, kittest::Queryable};
    use std::{fs, process::Command};

    let temp = tempfile::tempdir().unwrap();
    let (paths, project, _server) = gui_fixture(&temp.path().canonicalize().unwrap());
    assert!(
        Command::new("git")
            .arg("init")
            .current_dir(&project)
            .output()
            .unwrap()
            .status
            .success()
    );
    let file = project.join("large.txt");
    let content: String = (1..=2000).map(|n| format!("sample-{n:04}\n")).collect();
    fs::write(file, content).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1300., 850.))
        .build_eframe(|cc| {
            let mut app = App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap();
            app.open_dock(Dock::Review).unwrap();
            app.review.scope = Scope::Git;
            app.review.expanded.toggle(std::path::Path::new("large.txt"), false);
            app
        });
    let path = std::path::Path::new("large.txt");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !h.state_mut().review.expanded.get(path, false).fresh {
        assert!(std::time::Instant::now() < deadline, "Git diff did not arrive");
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for split in [false, true] {
        h.state_mut().review.split = split;
        h.run_steps(8);
        let first = h.get_by_label_contains("+sample-0001").rect();
        assert!(h.query_by_label_contains("+sample-2000").is_none());
        h.event(egui::Event::PointerMoved(egui::pos2(
            first.left() + 2.,
            first.center().y,
        )));
        h.run_steps(2);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -100000.),
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(35);
        h.get_by_label_contains("+sample-2000").click();
        h.run_steps(3);
        assert_eq!(h.state_mut().review.expanded.get(path, false).anchor, Some((2000, false, Some(0))));
        assert!(h.query_by_label_contains("+sample-0001").is_none());
        h.state_mut().review.expanded.get(path, false).anchor = None;
    }
}
