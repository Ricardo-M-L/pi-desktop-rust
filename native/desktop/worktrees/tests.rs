use super::*;
use std::{fs, process::Command};

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
fn create(root: &Path, name: &str) -> PathBuf {
    mutate(
        root,
        Change::Create {
            branch: name.into(),
            base: "".into(),
            origin: false,
            prompt: String::new(),
        },
    )
    .unwrap()
    .created
    .unwrap()
    .0
}

#[test]
fn worktree_cleanup_rechecks_git_state_and_preserves_unrelated_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("main");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(
        &root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "root",
        ],
    );
    let one = create(&root, "first");
    let two = create(&root, "second");
    fs::write(one.join("new-file"), "after confirmation").unwrap();
    let status = Snapshot::read(
        Request {
            root: root.clone(),
            hidden: HashSet::new(),
        },
        &|| false,
    )
    .unwrap();
    assert_eq!(status.statuses[&one].dirty, 1);
    let result = mutate(
        &root,
        Change::Remove {
            paths: vec![one.clone(), two.clone()],
            bulk: true,
        },
    )
    .unwrap();
    assert_eq!(result.removed, vec![two.clone()]);
    assert_eq!(result.failures.len(), 1);
    assert!(one.join("new-file").is_file());
    assert!(!two.exists());
    let result = mutate(
        &root,
        Change::Remove {
            paths: vec![root.clone()],
            bulk: false,
        },
    )
    .unwrap();
    assert!(result.removed.is_empty());
    assert!(root.join(".git").is_dir());
    git(&root, &["worktree", "lock", one.to_str().unwrap()]);
    let result = mutate(
        &root,
        Change::Remove {
            paths: vec![one.clone()],
            bulk: false,
        },
    )
    .unwrap();
    assert!(result.removed.is_empty());
    assert!(one.join("new-file").is_file());
}

#[test]
fn worktree_generated_branch_uses_four_words_and_accepts_non_ascii_prompts() {
    for (prompt, stem) in [
        (
            "Read src/Tree.rs and review changes",
            "wt/read-src-tree-rs-and-",
        ),
        ("", "wt/parallel-"),
        ("修正登录", "wt/task-"),
        (
            "12345678901234567890123456789012",
            "wt/1234567890123456789012345678-",
        ),
    ] {
        let branch = branch_from_prompt(prompt);
        let suffix = branch.strip_prefix(stem).unwrap();
        assert_eq!(suffix.len(), 4);
        assert!(
            suffix
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
    }
}
