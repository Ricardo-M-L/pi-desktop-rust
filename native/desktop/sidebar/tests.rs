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
