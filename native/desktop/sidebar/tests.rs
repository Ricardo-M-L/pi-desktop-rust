use super::*;
use crate::{sessions::SessionIndex, split::Side, storage::Paths};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn session(
    root: &Path,
    dir: &Path,
    id: &str,
    text: &str,
    parent: Option<&Path>,
    stamp: i64,
) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let file = dir.join(format!("{id}.jsonl"));
    let mut header =
        json!({"type":"session","version":3,"id":id,"cwd":root,"timestamp":"2026-10-19T05:00:00Z"});
    if let Some(parent) = parent {
        header["parentSession"] = json!(parent);
    }
    let msg = json!({"type":"message","id":format!("m-{id}"),"timestamp":"2026-10-19T05:01:00Z","message":{"role":"user","content":text,"timestamp":stamp}});
    fs::write(&file, format!("{header}\n{msg}\n")).unwrap();
    file
}

#[test]
fn sidebar_tree_shows_selected_roots_ancestors_forks_and_survives_cycles() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("sessions");
    let roots: Vec<_> = (0..8)
        .map(|i| {
            session(
                root,
                &dir,
                &format!("root-{i}"),
                &format!("Item {i}"),
                None,
                1_800_000_000_000 + i,
            )
        })
        .collect();
    let child = session(
        root,
        &dir,
        "Child-ID",
        "child",
        Some(&roots[0]),
        1_800_000_000_020,
    );
    let leaf = session(
        root,
        &dir,
        "Leaf-ID",
        "deep marker",
        Some(&child),
        1_800_000_000_040,
    );
    let fork = session(
        root,
        &dir,
        "Fork-ID",
        "fork copy",
        Some(&roots[0]),
        1_800_000_000_010,
    );
    let raw = fs::read_to_string(&fork)
        .unwrap()
        .replace("2026-10-19T05:01:00Z", "2026-10-18T01:00:00Z");
    fs::write(&fork, raw).unwrap();
    let a = session(
        root,
        &dir,
        "Loop-A",
        "loop A",
        Some(&dir.join("Loop-B.jsonl")),
        1_800_000_000_014,
    );
    session(root, &dir, "Loop-B", "loop B", Some(&a), 1_800_000_000_015);
    let mut index = SessionIndex::default();
    let mut t = Tree::new(index.list(&dir, root).unwrap().0);
    t.update("", None);
    assert_eq!(t.visible.len(), 5);
    assert!(t.lookup(&fork).unwrap().forked);
    t.update("", Some(&leaf));
    assert!(
        t.visible
            .iter()
            .any(|&(i, d)| t.items[i].0 == leaf && d == 2)
    );
    t.update("leaf-id", None);
    let rows: Vec<_> = t.visible.iter().map(|&(i, d)| (&t.items[i].0, d)).collect();
    assert_eq!(rows, vec![(&roots[0], 0), (&child, 1), (&leaf, 2)]);
    t.update("loop", None);
    assert_eq!(t.visible.len(), 2);
    t.update("fork copy", None);
    assert_eq!(t.visible.len(), 1);
    assert_eq!(t.visible[0].1, 0);
}

#[test]
fn sidebar_worktrees_group_by_repository_and_keep_recent_order() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let repo = root.join("repo");
    let wt = root.join("feature");
    let other = root.join("other");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&other).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "fixture",
    ]);
    git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "feature",
        wt.to_str().unwrap(),
    ]);
    let groups = discover(&[other.clone(), wt.clone(), repo.clone()]);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].projects[0].path, other);
    assert_eq!(groups[1].repository.as_ref(), Some(&repo));
    assert_eq!(groups[1].projects[0].path, repo);
    assert_eq!(groups[1].projects[1].path, wt);
    assert_eq!(groups[1].projects[1].branch, "feature");
}

#[test]
fn project_draft_matches_search_in_the_current_ui_language() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("localized-project");
    let paths = Paths { agent: base.join("agent"), desktop: base.join("desktop") };
    for dir in [&root, &paths.agent, &paths.desktop] {
        fs::create_dir(dir).unwrap();
    }
    fs::write(paths.config(), json!({"language":"ru","recentProjects":[&root]}).to_string()).unwrap();
    let mut h = Harness::builder().with_size(egui::vec2(1280., 800.)).build_eframe(|cc|
        App::create(&cc.egui_ctx, paths, Some(root.clone()), None, None).unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !h.state().sidebar_data.projects.contains_key(&root) || h.query_all_by_label("New session").count() < 2 {
        assert!(Instant::now() < deadline, "project draft did not render");
        h.step();
        thread::sleep(Duration::from_millis(8));
    }
    h.state_mut().sidebar_data.search = "new session".into();
    h.run_steps(3);
    assert!(h.query_all_by_label("New session").count() >= 2);
    h.state_mut().lang = Lang::Zh;
    h.run_steps(3);
    let unmatched = h.query_all_by_label("新会话").count();
    h.state_mut().sidebar_data.search = "新会".into();
    h.run_steps(3);
    assert_eq!(h.query_all_by_label("新会话").count(), unmatched + 1);
    assert!(h.query_by_label("Новая сессия").is_none());
}

#[test]
fn sidebar_large_list_search_cross_project_and_pins_survive_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let a = base.join("large-project");
    let b = base.join("second-project");
    let paths = Paths {
        agent: base.join("agent"),
        desktop: base.join("desktop"),
    };
    for p in [&a, &b, &paths.agent, &paths.desktop] {
        fs::create_dir(p).unwrap();
    }
    fs::write(
        paths.config(),
        json!({"language":"en","recentProjects":[&a,&b]}).to_string(),
    )
    .unwrap();
    for i in 0..125 {
        session(
            &a,
            &paths.sessions(&a),
            &format!("s-{i:03}"),
            &format!("Conversation {i:03}"),
            None,
            1_800_000_000_000 - i,
        );
    }
    let other_file = session(
        &b,
        &paths.sessions(&b),
        "other",
        "Elsewhere",
        None,
        1_800_000_000_000,
    );
    let make = || {
        Harness::builder()
            .with_size(egui::vec2(1280., 800.))
            .build_eframe(|cc| {
                App::create(&cc.egui_ctx, paths.clone(), Some(a.clone()), None, None).unwrap()
            })
    };
    let mut h = make();
    let until = |h: &mut Harness<'_, App>, label: &str| {
        let limit = Instant::now() + Duration::from_secs(6);
        while h.query_by_label(label).is_none() {
            assert!(
                Instant::now() < limit,
                "missing label {label}, error={}",
                h.state().error
            );
            thread::sleep(Duration::from_millis(8));
            h.step();
        }
    };
    until(&mut h, "Show more (120)");
    assert!(h.query_by_label("Conversation 004").is_some());
    assert!(h.query_by_label("Conversation 005").is_none());
    h.get_by_label("Show more (120)").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!(h.query_by_label("Show less").is_some());
    assert_eq!(h.state().sidebar_data.projects[&a].visible.len(), 125);
    assert!(h.query_by_label("Conversation 124").is_none());
    let more = h.get_by_label("Show less").rect();
    let next = h.get_by_label("second-project").rect();
    assert!(next.top() > more.bottom() && next.bottom() < 800.);
    assert!(h.get_by_label("Show less").is_focused());
    let row = h.get_by_label("Conversation 004").rect().center();
    h.event(egui::Event::PointerMoved(row));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -550.),
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(8);
    assert!(h.query_by_label("Conversation 000").is_none());
    assert!(h.get_by_label("second-project").rect().bottom() < 800.);
    h.key_press(egui::Key::Space);
    h.run_steps(2);
    h.state_mut().sidebar_data.search = "Elsewhere".into();
    h.run_steps(3);
    assert!(h.query_by_label("Elsewhere").is_none());
    h.get_by_label("Project").click();
    until(&mut h, "Elsewhere");
    h.get_by_label("Pin session").click();
    h.run_steps(2);
    let stored = crate::storage::read_object(&paths.config()).unwrap();
    assert_eq!(stored["pinnedSessions"], json!([other_file]));
    h.get_by_label("Elsewhere").click();
    h.run_steps(2);
    let app = h.state();
    assert_eq!(app.project.as_ref(), Some(&b));
    assert_eq!(
        app.chats[app.selected.unwrap()].file.as_ref(),
        Some(&other_file)
    );
    assert_eq!(app.recent, [a.clone(), b.clone()]);
    drop(h);
    let mut cold = make();
    until(&mut cold, "Pinned");
    cold.get_by_label("Elsewhere").click();
    cold.run_steps(2);
    assert_eq!(cold.state().project.as_ref(), Some(&b));
    let file = paths.sessions(&a).join("s-000.jsonl");
    let pane = cold.state().workspace.layout.active;
    cold.state_mut()
        .open_pane_file(
            &a,
            file.clone(),
            "Conversation 000".into(),
            pane,
            Some(Side::Right),
        )
        .unwrap();
    let app = cold.state();
    assert_eq!(app.project.as_ref(), Some(&a));
    assert_eq!(app.workspace.layout.count(), 2);
    assert_eq!(app.chats[app.selected.unwrap()].file.as_ref(), Some(&file));
    assert!(app.workspace.layout.panes().iter().any(|p| {
        p.chat
            .is_some_and(|id| app.chats[id].file.as_ref() == Some(&other_file))
    }));
}

#[test]
fn sidebar_live_children_merge_once_ignore_unrelated_tools_and_clear_on_end() {
    use super::live::Activity;
    let parent = PathBuf::from("/workspace/sessions/parent.jsonl");
    let existing = PathBuf::from("/workspace/sessions/existing.jsonl");
    let alias = PathBuf::from("/workspace/sessions/parent/run-id/run-0/session.jsonl");
    let items = vec![
        (parent.clone(), Summary::default()),
        (
            existing.clone(),
            Summary {
                name: "scout-run-id-1".into(),
                ..Default::default()
            },
        ),
    ];
    let mut tree = Tree::new(items);
    let mut activity = Activity::default();
    let names = HashSet::from(["subagent".to_owned()]);
    let event = json!({"type":"tool_execution_update","toolCallId":"c","toolName":"subagent","partialResult":{"details":{"progress":[
        {"agent":"scout","task":"read files","status":"running","sessionFile":alias},
        {"agent":"second","task":"find marker","status":"queued"},
        {"agent":"duplicate","sessionFile":alias}, {"agent":"done","status":"completed"}
    ]}}});
    let mut other = event.clone();
    other["toolName"] = json!("unrelated");
    activity.observe(&other, Some(&names));
    assert!(activity.children().is_empty());
    activity.observe(&event, Some(&names));
    activity.changed = false;
    activity.observe(&event, Some(&names));
    assert!(!activity.changed);
    let groups = HashMap::from([(parent.clone(), activity.children())]);
    tree.sync_live(Some(&groups));
    tree.update("find marker", None);
    assert_eq!(tree.visible.len(), 2);
    assert_eq!(tree.visible[0].1, 0);
    assert_eq!(tree.visible[1].1, 1);
    assert_eq!(tree.live.len(), 2);
    let i = tree.live.iter().find(|(_, c)| c.running).unwrap().0;
    assert_eq!(tree.items[*i].0, existing);
    assert_eq!(tree.owner(*i), Some(parent.as_path()));
    activity.observe(
        &json!({"type":"tool_execution_end","toolCallId":"c"}),
        Some(&names),
    );
    assert!(activity.children().is_empty());
    tree.sync_live(None);
    tree.update("", None);
    assert!(tree.live.is_empty());
    assert_eq!(tree.visible.len(), 2);
    assert!(tree.visible.iter().all(|(_, d)| *d == 0));
}

#[test]
#[ignore = "requires the native worker; run native/qa/check.py"]
fn sidebar_live_subagent_previews_while_real_parent_worker_remains_busy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let paths = Paths {
        agent: root.join("agent"),
        desktop: root.join("desktop"),
    };
    let extensions = paths.agent.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let provider = json!({"baseUrl":format!("http://{}/v1",server.server_addr()),"api":"openai-completions","apiKey":"fixture","models":[{"id":"mock","name":"mock","contextWindow":12000,"maxTokens":512}]});
    fs::write(
        paths.agent.join("models.json"),
        json!({"providers":{"test":provider}}).to_string(),
    )
    .unwrap();
    fs::write(
        paths.settings(),
        json!({"defaultProvider":"test","defaultModel":"mock","defaultThinkingLevel":"off"})
            .to_string(),
    )
    .unwrap();
    let dir = paths.sessions(&project);
    let parent = session(
        &project,
        &dir,
        "parent",
        "Parent conversation",
        None,
        1_800_000_000_000,
    );
    let child = session(
        &project,
        &root.join("outside-index"),
        "child",
        "Child transcript",
        Some(&parent),
        1_800_000_000_001,
    );
    let gate = root.join("release-tool");
    let extension=r#"import {existsSync} from 'node:fs';
export default function(pi) {
    pi.registerTool({ name:'subagent', label:'Subagent', description:'Run a local test child',
        parameters:{type:'object',properties:{agent:{type:'string'},task:{type:'string'}}},
        async execute(_id,params,_signal,onUpdate) {
            onUpdate({content:[{type:'text',text:'child ready'}],details:{progress:[{...params,status:'running',sessionFile:CHILD}]}});
            while(!existsSync(GATE)) await new Promise(r=>setTimeout(r,25));
            return {content:[{type:'text',text:'finished'}],details:{results:[]}};
        } });
}"#.replace("CHILD",&json!(child).to_string()).replace("GATE",&json!(gate).to_string());
    fs::write(extensions.join("subagent-fixture.ts"), extension).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .build_eframe(|cc| {
            App::create(
                &cc.egui_ctx,
                paths,
                Some(project.clone()),
                Some(parent.clone()),
                None,
            )
            .unwrap()
        });
    let ctx = h.ctx.clone();
    h.run_steps(2);
    let parent_id = h.state().selected.unwrap();
    h.state_mut().chats[parent_id].draft = "run the child".into();
    h.state_mut().send(&ctx, false).unwrap();
    let stream = |request: tiny_http::Request, delta: Value, reason: &str| {
        let chunk = |message, finish| json!({"id":"turn","object":"chat.completion.chunk","created":1,"model":"mock","choices":[{"index":0,"delta":message,"finish_reason":finish}]});
        let body = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            chunk(delta, Value::Null),
            chunk(json!({}), json!(reason))
        );
        request
            .respond(tiny_http::Response::from_string(body).with_header(
                tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
            ))
            .unwrap();
    };
    let first = server
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    stream(
        first,
        json!({"role":"assistant","tool_calls":[{"index":0,"id":"call-child","type":"function","function":{"name":"subagent","arguments":"{\"agent\":\"scout\",\"task\":\"inspect files\"}"}}]}),
        "tool_calls",
    );
    let until = |h: &mut Harness<'_, App>, condition: &dyn Fn(&App) -> bool| {
        let limit = Instant::now() + Duration::from_secs(12);
        while !condition(h.state()) {
            let c = &h.state().chats[parent_id];
            assert!(
                Instant::now() < limit,
                "worker={} app={} tools={:?} files={:?} rows={:?}",
                c.error,
                h.state().error,
                c.executing,
                c.file,
                c.tail
                    .iter()
                    .map(|r| (&r.role, &r.text))
                    .collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(12));
            h.step();
        }
    };
    until(&mut h, &|a| {
        a.sidebar_data.projects.get(&project).is_some_and(|t| {
            t.live
                .values()
                .any(|c| c.running && c.file.as_ref() == Some(&child))
        })
    });
    h.state_mut().sidebar_data.search = "inspect files".into();
    h.run_steps(3);
    h.get_by_label("● scout · inspect files").click();
    h.run_steps(3);
    let id = h.state().selected.unwrap();
    assert_ne!(id, parent_id);
    assert!(h.state().chats[parent_id].busy);
    assert!(h.state().chats[id].worker.is_none());
    assert_eq!(h.state().chats[id].preview_parent.as_ref(), Some(&parent));
    h.get_by_label("Read-only subagent preview");
    assert!(h.state_mut().send(&ctx, false).is_err());
    until(&mut h, &|a| {
        a.chats[id]
            .history
            .rows
            .iter()
            .any(|r| r.text == "Child transcript")
    });
    h.get_by_label("Return to parent session").click();
    h.run_steps(3);
    assert_eq!(h.state().selected, Some(parent_id));
    fs::write(gate, b"done").unwrap();
    let second = server
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    stream(
        second,
        json!({"role":"assistant","content":"all done"}),
        "stop",
    );
    until(&mut h, &|a| {
        !a.chats[parent_id].busy && a.sidebar_data.projects[&project].live.is_empty()
    });
}

#[test]
#[ignore = "requires bundled pi-runtime and a loopback model; run native/qa/check.py"]
fn sidebar_menu_targets_selected_files_keeps_pins_forks_from_message_and_confirms_deletion() {
    use crate::tests::{gui_fixture, gui_reply};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (paths, project, server) = gui_fixture(&root);
    let cold = session(
        &project,
        &paths.sessions(&project),
        "cold",
        r"C:\Users\me\AppData\clipboard-images\image.png grade the report",
        None,
        1_800_000_000_000,
    );
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400., 880.))
        .build_eframe(|cc| {
            App::create(
                &cc.egui_ctx,
                paths.clone(),
                Some(project.clone()),
                None,
                None,
            )
            .unwrap()
        });
    h.run_steps(2);
    let ctx = h.ctx.clone();
    let until = |h: &mut Harness<'_, App>, check: &dyn Fn(&App) -> bool| {
        let time = Instant::now() + Duration::from_secs(10);
        while !check(h.state()) {
            assert!(
                Instant::now() < time,
                "{} {:?}",
                h.state().error,
                h.state()
                    .chats
                    .iter()
                    .map(|c| (&c.title, &c.error, &c.draft, c.busy))
                    .collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(10));
            h.step();
        }
        h.run_steps(2);
    };
    let open_menu = |h: &mut Harness<'_, App>, label: &str| {
        h.get_all_by_label(label).next().unwrap().click_secondary();
        h.run_steps(3);
    };
    for (i, question) in ["first question", "second question"]
        .into_iter()
        .enumerate()
    {
        h.state_mut().chats[0].draft = question.into();
        h.state_mut().send(&ctx, false).unwrap();
        gui_reply(
            server
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap(),
            "agent answer",
        );
        until(&mut h, &|a| {
            !a.chats[0].busy && a.chats[0].history.turns.len() == i + 1
        });
    }
    let active = h.state().chats[0].file.clone().unwrap();
    until(&mut h, &|a| {
        a.sidebar_data
            .projects
            .get(&project)
            .is_some_and(|t| t.lookup(&cold).is_some() && t.lookup(&active).is_some())
    });
    for (old, new, file) in [
        ("first question", "My active session", &active),
        ("grade the report", "My offline session", &cold),
    ] {
        open_menu(&mut h, old);
        h.get_by_label("Rename").click();
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(new.into()));
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        until(&mut h, &|a| {
            a.sidebar_data.projects[&project].lookup(file).unwrap().name == new
        });
        assert!(fs::read_to_string(file).unwrap().contains(new));
        assert_eq!(h.state().selected, Some(0));
    }
    open_menu(&mut h, "My offline session");
    h.get_by_label("Copy session path").click();
    h.step();
    assert!(
        h.output()
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c,egui::OutputCommand::CopyText(s) if Path::new(s)==cold))
    );
    open_menu(&mut h, "My offline session");
    h.get_by_label("Delete").click();
    h.run_steps(2);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(cold.is_file());
    open_menu(&mut h, "My offline session");
    h.get_all_by_label("Pin session")
        .find(|n| n.rect().width() > 55.)
        .unwrap()
        .click();
    h.run_steps(2);
    open_menu(&mut h, "My offline session");
    h.get_by_label("Delete").click();
    h.run_steps(2);
    h.get_by_label("Delete").click();
    h.run_steps(2);
    until(&mut h, &|a| {
        a.sidebar_data.projects[&project].lookup(&cold).is_none()
    });
    assert!(!cold.exists());
    assert_eq!(
        crate::storage::read_object(&paths.config()).unwrap()["pinnedSessions"],
        json!([])
    );
    assert!(active.is_file());
    open_menu(&mut h, "My active session");
    h.get_by_label("Fork").click();
    h.run_steps(3);
    let end = Instant::now() + Duration::from_secs(4);
    while h
        .query_by_role_and_label(egui::accesskit::Role::Button, "second question")
        .is_none()
    {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(8));
        h.step();
    }
    h.get_by_role_and_label(egui::accesskit::Role::Button, "second question")
        .click();
    h.run_steps(3);
    until(&mut h, &|a| {
        let c = &a.chats[a.selected.unwrap()];
        c.file.as_ref().is_some_and(|f| f != &active) && c.draft == "second question"
    });
    let fork = h.state().chats[h.state().selected.unwrap()]
        .file
        .clone()
        .unwrap();
    until(&mut h, &|a| {
        a.sidebar_data.projects[&project]
            .lookup(&fork)
            .is_some_and(|s| s.forked)
    });
    h.get_by_label("Forked from: My active session");
    let indexed = &h.state().sidebar_data.projects[&project];
    assert!(
        indexed
            .forks(&active)
            .unwrap()
            .iter()
            .any(|&i| indexed.items[i].0 == fork)
    );
    assert!(
        fs::read_to_string(&active)
            .unwrap()
            .contains("second question")
    );
    let summary = h.state().sidebar_data.projects[&project]
        .lookup(&active)
        .unwrap();
    let target = Pin::new(&active, &project, summary.title(), &summary.id);
    let before = fs::read(&active).unwrap();
    h.state_mut()
        .sidebar_menu_command(super::menu::Command::Fork(target, None), &ctx)
        .unwrap();
    until(&mut h, &|a| {
        let c = &a.chats[a.selected.unwrap()];
        c.file.as_ref().is_some_and(|f| f != &active && f != &fork) && c.history.turns.len() == 2
    });
    assert_eq!(fs::read(&active).unwrap(), before);
}

#[test]
fn sidebar_project_menu_renames_groups_creates_hides_reopens_and_confirms_worktree_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let project = base.join("repository");
    let paths = Paths {
        agent: base.join("agent"),
        desktop: base.join("profile"),
    };
    for p in [&project, &paths.agent, &paths.desktop] {
        fs::create_dir(p).unwrap();
    }
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&project)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "--allow-empty",
        "-qm",
        "fixture",
    ]);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 850.))
        .build_eframe(|cc| {
            App::create(
                &cc.egui_ctx,
                paths.clone(),
                Some(project.clone()),
                None,
                None,
            )
            .unwrap()
        });
    let until = |h: &mut Harness<'_, App>, cond: &dyn Fn(&App) -> bool| {
        let end = Instant::now() + Duration::from_secs(7);
        while !cond(h.state()) {
            assert!(Instant::now() < end, "{}", h.state().error);
            thread::sleep(Duration::from_millis(8));
            h.step();
        }
        h.run_steps(3);
    };
    let menu = |h: &mut Harness<'_, App>, row: &str, button: &str| {
        h.get_by_role_and_label(egui::accesskit::Role::Button, row)
            .click_secondary();
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::Button, button)
            .click();
        h.run_steps(3);
    };
    let fill = |h: &mut Harness<'_, App>, text: &str| {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(text.into()));
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
    };
    h.run_steps(3);
    menu(&mut h, "repository", "New worktree");
    fill(&mut h, "sidebar-topic");
    until(&mut h, &|a| {
        a.project.as_ref().is_some_and(|p| p != &project)
            && a.sidebar_data.groups.iter().any(|g| g.projects.len() == 2)
    });
    let tree = h.state().project.clone().unwrap();
    assert!(tree.is_dir());
    menu(&mut h, "repository", "Rename");
    fill(&mut h, "Client worktrees");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Client worktrees");
    assert!(project.is_dir());
    menu(&mut h, "sidebar-topic", "Remove from list");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
        .click();
    h.run_steps(3);
    assert_eq!(h.state().project.as_ref(), Some(&tree));
    menu(&mut h, "sidebar-topic", "Remove from list");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Remove from list")
        .click();
    h.run_steps(3);
    until(&mut h, &|a| {
        a.project.as_ref() == Some(&project)
            && !a
                .sidebar_data
                .groups
                .iter()
                .flat_map(|g| &g.projects)
                .any(|w| w.path == tree)
    });
    assert!(tree.join(".git").is_file());
    h.state_mut().open_project(&tree, true).unwrap();
    h.state_mut().refresh_sidebar();
    until(&mut h, &|a| {
        a.sidebar_data
            .groups
            .iter()
            .flat_map(|g| &g.projects)
            .any(|w| w.path == tree)
    });
    let dirty = tree.join("untracked.txt");
    fs::write(&dirty, "keep this file").unwrap();
    menu(&mut h, "sidebar-topic", "Delete worktree");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Delete worktree")
        .click();
    h.run_steps(3);
    until(&mut h, &|a| !a.error.is_empty());
    assert_eq!(fs::read_to_string(&dirty).unwrap(), "keep this file");
    fs::remove_file(dirty).unwrap();
    h.state_mut().error.clear();
    let file = session(
        &tree,
        &paths.sessions(&tree),
        "only",
        "Only session in topic",
        None,
        1_800_000_000_000,
    );
    h.state_mut().session_index_changed(&tree);
    until(&mut h, &|a| {
        a.sidebar_data
            .projects
            .get(&tree)
            .is_some_and(|t| t.lookup(&file).is_some())
    });
    menu(&mut h, "Only session in topic", "Delete");
    assert!(
        h.query_by_label("Also remove the empty worktree sidebar-topic")
            .is_some()
    );
    h.get_by_label("Also remove the empty worktree sidebar-topic")
        .click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Delete")
        .click();
    until(&mut h, &|a| {
        !tree.exists() && a.project.as_ref() == Some(&project)
    });
    assert!(!file.exists());
    assert!(project.join(".git").is_dir());
    until(&mut h, &|a| {
        a.sidebar_data.groups.iter().all(|g| g.repository.is_none())
    });
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Client worktrees");
}

#[test]
fn sidebar_fits_search_scope_and_pin_inside_the_resized_panel() {
    for (width, lang, scope) in [(165., "zh", "项目"), (222., "en", "Project")] {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("project");
        let paths = Paths {
            agent: base.join("agent"),
            desktop: base.join("desktop"),
        };
        for p in [&root, &paths.agent, &paths.desktop] {
            fs::create_dir(p).unwrap();
        }
        fs::write(
            paths.config(),
            json!({"language":lang,"panelWidths":{"sidebar":width},"recentProjects":[&root]})
                .to_string(),
        )
        .unwrap();
        let f = session(
            &root,
            &paths.sessions(&root),
            "fixture",
            "Project evidence",
            None,
            1_800_000_000_000,
        );
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280., 800.))
            .build_eframe(|cc| {
                App::create(&cc.egui_ctx, paths, Some(root), Some(f), None).unwrap()
            });
        let until = Instant::now() + Duration::from_secs(3);
        let pin = if lang == "zh" {
            "置顶会话"
        } else {
            "Pin session"
        };
        while h.query_by_label(pin).is_none() {
            assert!(Instant::now() < until, "session did not load");
            thread::sleep(Duration::from_millis(5));
            h.step();
        }
        for _ in 0..4 {
            let panel =
                egui::containers::panel::PanelState::load(&h.ctx, egui::Id::new("projects"))
                    .unwrap()
                    .rect;
            assert!(
                (panel.width() - width).abs() <= 1.,
                "expected {width} pt, actual panel {panel:?}, scope {:?}, pin {:?}",
                h.get_by_role_and_label(egui::accesskit::Role::Button, scope).rect(),
                h.get_by_label(pin).rect()
            );
            assert!(panel.right() - 9. <= h.get_by_role_and_label(egui::accesskit::Role::Button, scope).rect().right() + 2.);
            for name in [scope, pin] {
                assert!(panel.contains_rect(h.get_by_role_and_label(egui::accesskit::Role::Button, name).rect()));
            }
            h.step();
        }
    }
}
