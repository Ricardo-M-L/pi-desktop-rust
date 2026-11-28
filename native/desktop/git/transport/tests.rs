#[cfg(unix)]
#[test]
fn review_and_worktrees_use_guest_git_for_the_selected_share_only() {
    use super::*;
    use crate::{
        app::{App, Dock},
        branches::{self, Action, Repository},
        git,
        storage::Paths,
    };
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let root = dir.join("project with spaces and $(touch bogus)");
    fs::create_dir(&root).unwrap();
    let cli = |args: &[&str]| {
        let o = Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    cli(&["init", "-q", "-b", "main"]);
    let file = root.join("- file [literal].txt");
    fs::write(&file, "initial\n").unwrap();
    cli(&["add", "--", "- file [literal].txt"]);
    cli(&[
        "-c",
        "user.name=QA",
        "-c",
        "user.email=test@invalid",
        "commit",
        "-qm",
        "fixture",
    ]);
    fs::write(&file, "changed draft\n").unwrap();
    fs::write(root.join("new file.txt"), "free text\n").unwrap();
    let script = dir.join("wsl.exe");
    fs::write(&script,r#"#!/bin/sh
[ "$1" = -d ] && [ "$2" = PiQA ] && [ "$3" = --cd ] && [ "$5" = --exec ] && [ "$6" = git ] || exit 16
{ printf '%s\0' "$@"; printf '\0'; } >> "$(dirname "$0")/calls"
cd "$4" || exit 17
shift 5
exec "$@"
"#).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let distro = Distro {
        name: "PiQA".into(),
        exe: script.as_os_str().into(),
        mapped_fixture: Some(dir.clone()),
    };
    struct Reset(Option<Distro>);
    impl Drop for Reset {
        fn drop(&mut self) {
            *ACTIVE.write().unwrap() = self.0.take();
        }
    }
    let ctx = eframe::egui::Context::default();
    let mut app = App::create(
        &ctx,
        Paths {
            desktop: dir.join("desktop"),
            agent: dir.join("agent"),
        },
        Some(root.clone()),
        None,
        None,
    )
    .unwrap();
    let _reset = Reset(ACTIVE.write().unwrap().replace(distro.clone()));

    let drive = GitCommand::new(Path::new(r"C:\drive project")).unwrap();
    assert_eq!(drive.get_program(), "git");
    let unc = GitCommand::new(Path::new(r"\\wsl$\PiQA\home\qa repo")).unwrap();
    assert_eq!(unc.get_program(), script);
    assert!(unc.get_args().any(|a| a == "/home/qa repo"));
    assert_eq!(
        unc.absolute_argument(Path::new(r"\\wsl.localhost\PiQA\home\new worktree"))
            .unwrap(),
        "/home/new worktree"
    );
    assert!(GitCommand::new(Path::new(r"\\wsl.localhost\Other\home\repo")).is_err());
    let back = GitCommand {
        cmd: Command::new(&script),
        distro: Some(Distro {
            mapped_fixture: None,
            ..distro
        }),
    };
    assert_eq!(
        back.returned_path(OsStr::new("/home/qa repo")).unwrap(),
        Path::new(r"\\wsl.localhost\PiQA\home\qa repo")
    );
    assert_eq!(
        back.returned_path(OsStr::new("/mnt/d/other tree")).unwrap(),
        Path::new(r"D:\other tree")
    );

    app.refresh_dock(Dock::Review).unwrap();
    assert_eq!(app.review.rows.len(), 2);
    let changed = app
        .review
        .rows
        .iter()
        .find(|r| r.path == Path::new("- file [literal].txt"))
        .unwrap();
    let patch = git::diff(&root, changed, false).unwrap();
    assert!(patch.text.contains("+changed draft"));
    git::stage_hunk(&root, &patch, 0, false).unwrap();
    let staged = git::changes(&root)
        .unwrap()
        .into_iter()
        .find(|r| r.staged())
        .unwrap();
    let staged_patch = git::diff(&root, &staged, true).unwrap();
    git::stage_hunk(&root, &staged_patch, 0, true).unwrap();
    let new = git::changes(&root)
        .unwrap()
        .into_iter()
        .find(|r| r.index == b'?')
        .unwrap();
    assert!(
        git::diff(&root, &new, false)
            .unwrap()
            .text
            .contains("+free text")
    );
    git::stage_file(&root, &new, false).unwrap();
    git::stage_file(&root, &new, true).unwrap();
    assert!(!git::changes(&root).unwrap().iter().any(|r| r.staged()));

    branches::run(
        &root,
        Action::Add {
            branch: "qa/topic".into(),
            base: "HEAD".into(),
            origin: false,
            pr: None,
        },
    )
    .unwrap();
    let repo = Repository::read(&root).unwrap();
    let worktree = repo
        .trees
        .iter()
        .find(|t| t.branch == "qa/topic")
        .unwrap()
        .path
        .clone();
    assert!(worktree.join("- file [literal].txt").is_file());
    assert!(
        repo.branches
            .iter()
            .any(|b| b.other_tree.as_deref() == Some(&worktree))
    );
    branches::run(
        &root,
        Action::Remove {
            path: worktree.clone(),
            force: false,
        },
    )
    .unwrap();
    assert!(!worktree.exists());
    assert!(!dir.join("bogus").exists() && !root.join("bogus").exists());
    let log = fs::read(dir.join("calls")).unwrap();
    let mut calls = vec![];
    let mut args = vec![];
    for item in log.split(|&b| b == 0) {
        if item.is_empty() {
            if !args.is_empty() {
                calls.push(std::mem::take(&mut args));
            }
        } else {
            args.push(String::from_utf8(item.to_vec()).unwrap());
        }
    }
    let has = |want: &[&str]| {
        calls
            .iter()
            .any(|a| a.windows(want.len()).any(|p| p == want))
    };
    assert!(has(&["--cd", root.to_str().unwrap(), "--exec", "git"]));
    assert!(has(&["--no-index", "--", "/dev/null", "new file.txt"]));
    assert!(has(&["apply", "--cached", "--recount"]));
    assert!(has(&["-q", "HEAD", "--", "new file.txt"]));
    assert!(has(&["-b", "qa/topic", "--", worktree.to_str().unwrap()]));
    assert!(has(&[
        "worktree",
        "remove",
        "--",
        worktree.to_str().unwrap()
    ]));
}
