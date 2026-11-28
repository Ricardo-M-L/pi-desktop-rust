use crate::git::{git, os, output};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default, Clone)]
pub struct Status {
    pub branch: String,
    pub head: String,
    pub upstream: String,
    pub ahead: u32,
    pub behind: u32,
    pub dirty: usize,
}
impl Status {
    pub fn read(root: &Path) -> Result<Self> {
        let read = output(
            root,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain=v2",
                "--branch",
                "--untracked-files=normal",
            ],
        )?;
        let mut s = Self::default();
        for line in read.lines() {
            if let Some(v) = line.strip_prefix("# branch.head ") {
                s.branch = v.into();
            } else if let Some(v) = line.strip_prefix("# branch.oid ") {
                s.head = v.chars().take(12).collect();
            } else if let Some(v) = line.strip_prefix("# branch.upstream ") {
                s.upstream = v.into();
            } else if let Some(v) = line.strip_prefix("# branch.ab ") {
                if let Some((a, b)) = v.split_once(" -") {
                    s.ahead = a.trim_start_matches('+').parse().unwrap_or(0);
                    s.behind = b.parse().unwrap_or(0);
                }
            } else if !line.starts_with('#') && !line.is_empty() {
                s.dirty += 1;
            }
        }
        Ok(s)
    }
}
#[derive(Debug, Clone)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub other_tree: Option<PathBuf>,
}
#[derive(Debug, Clone)]
pub struct Tree {
    pub path: PathBuf,
    pub branch: String,
    pub main: bool,
    pub locked: bool,
}
#[derive(Debug, Clone)]
pub struct Stash {
    pub oid: String,
    pub message: String,
}
#[derive(Default)]
pub struct Repository {
    pub status: Status,
    pub branches: Vec<Branch>,
    pub trees: Vec<Tree>,
    pub stash: Option<Stash>,
}

fn checked(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}
fn branches(root: &Path) -> Result<Vec<Branch>> {
    let mut cmd = git(root)?;
    let raw = checked(cmd.args([
        "--no-optional-locks",
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname)%00%(worktreepath)%00%(HEAD)%00",
        "refs/heads",
        "refs/remotes",
    ]))?;
    let mut fields = raw.split(|&c| c == 0);
    let mut out = vec![];
    while let (Some(reference), Some(dir), Some(mark)) =
        (fields.next(), fields.next(), fields.next())
    {
        let name = std::str::from_utf8(reference)?.trim_start_matches('\n');
        let (name, remote) = if let Some(n) = name.strip_prefix("refs/heads/") {
            (n, false)
        } else if let Some(n) = name.strip_prefix("refs/remotes/") {
            if n.ends_with("/HEAD") {
                continue;
            }
            (n, true)
        } else {
            continue;
        };
        let current = mark == b"*";
        out.push(Branch {
            name: name.into(),
            remote,
            current,
            other_tree: (!current && !dir.is_empty())
                .then(|| cmd.returned_path(&os(dir)))
                .transpose()?,
        });
    }
    out.sort_by_key(|b| !b.current);
    Ok(out)
}
pub fn trees(root: &Path) -> Result<Vec<Tree>> {
    let mut cmd = git(root)?;
    let data = checked(cmd.args(["worktree", "list", "--porcelain", "-z"]))?;
    let mut out = vec![];
    let mut record = vec![];
    let mut idx = 0usize;
    for field in data.split(|&b| b == 0) {
        if !field.is_empty() {
            record.push(field);
            continue;
        }
        if record.is_empty() {
            continue;
        }
        if let Some(path) = record.iter().find_map(|f| f.strip_prefix(b"worktree ")) {
            let path = cmd.returned_path(&os(path))?;
            if path.is_dir()
                && !record
                    .iter()
                    .any(|f| *f == b"bare" || f.starts_with(b"prunable"))
            {
                let branch = record
                    .iter()
                    .find_map(|f| f.strip_prefix(b"branch refs/heads/"))
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();
                out.push(Tree {
                    path,
                    branch,
                    main: idx == 0,
                    locked: record.iter().any(|f| f.starts_with(b"locked")),
                });
            }
        }
        record.clear();
        idx += 1;
    }
    Ok(out)
}
fn stash_for(root: &Path, branch: &str) -> Result<Option<Stash>> {
    let listing = output(root, &["stash", "list", "--format=%H%x00%gs"])?;
    let marker = format!("pi-desktop: switch {branch} → ");
    Ok(listing
        .lines()
        .filter_map(|l| l.split_once('\0'))
        .filter_map(|(oid, subject)| {
            let (_, message) = subject.split_once(": ")?;
            message.starts_with(&marker).then(|| Stash {
                oid: oid.into(),
                message: message.into(),
            })
        })
        .next())
}
impl Repository {
    pub fn read(root: &Path) -> Result<Self> {
        let status = Status::read(root)?;
        let stash = stash_for(root, &status.branch)?;
        Ok(Self {
            status,
            branches: branches(root)?,
            trees: trees(root)?,
            stash,
        })
    }
}
#[derive(Clone, Debug)]
pub struct Switch {
    pub name: String,
    pub remote: bool,
    pub create: bool,
    pub stash: bool,
}
#[derive(Clone, Debug)]
pub enum Action {
    Load,
    Switch(Switch),
    Restore(Stash),
    Add {
        branch: String,
        base: String,
        origin: bool,
        pr: Option<u32>,
    },
    Remove {
        path: PathBuf,
        force: bool,
    },
}
pub enum Outcome {
    Done,
    Conflict(Switch, Vec<String>),
}
fn branch_name(root: &Path, name: &str) -> Result<()> {
    ensure!(
        !name.is_empty() && !name.starts_with('-') && name != "HEAD",
        "Enter a branch name"
    );
    let normalized = output(root, &["check-ref-format", "--branch", name])?;
    ensure!(normalized.trim_end() == name, "Enter a literal branch name");
    Ok(())
}
fn exists(root: &Path, reference: &str) -> Result<bool> {
    Ok(git(root)?
        .args(["show-ref", "--verify", "--quiet", reference])
        .status()
        .is_ok_and(|s| s.success()))
}
fn restore(root: &Path, stash: &Stash) -> Result<()> {
    let original = output(root, &["stash", "list", "--format=%H%x00%gd"])?;
    ensure!(
        original
            .lines()
            .any(|l| l.split_once('\0').is_some_and(|(o, _)| o == stash.oid)),
        "The selected stash no longer exists"
    );
    // Restore by object ID even if another program inserts a newer stash.
    output(root, &["stash", "apply", "--index", &stash.oid])?;
    let current = output(root, &["stash", "list", "--format=%H%x00%gd"])?;
    if let Some(reference) = current
        .lines()
        .filter_map(|l| l.split_once('\0'))
        .find(|(o, _)| o == &stash.oid)
        .map(|(_, r)| r)
    {
        output(root, &["stash", "drop", reference])?;
    }
    Ok(())
}
fn switch(root: &Path, request: Switch) -> Result<Outcome> {
    let local = if request.remote {
        request
            .name
            .split_once('/')
            .context("Invalid remote-tracking branch")?
            .1
    } else {
        request.name.as_str()
    };
    branch_name(root, local)?;
    let mut cmd = git(root)?;
    cmd.arg("switch");
    if request.remote && !exists(root, &format!("refs/heads/{local}"))? {
        ensure!(
            exists(root, &format!("refs/remotes/{}", request.name))?,
            "Unknown remote-tracking branch"
        );
        cmd.args(["-c", local, "--track", "--", &request.name]);
    } else if request.create {
        cmd.args(["-c", local]);
    } else {
        cmd.args(["--", local]);
    }
    let mut saved = None;
    if request.stash {
        let from = Status::read(root)?.branch;
        let message = format!("pi-desktop: switch {from} → {local}");
        let before = output(root, &["rev-parse", "--verify", "refs/stash"]).ok();
        output(
            root,
            &["stash", "push", "--include-untracked", "-m", &message],
        )?;
        if let Some(s) = stash_for(root, &from)? {
            if s.message == message && before.as_ref().map(|b| b.trim()) != Some(s.oid.as_str()) {
                saved = Some(s);
            }
        }
    }
    let out = cmd.output()?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        if let Some(stash) = saved {
            restore(root, &stash).with_context(|| {
                format!(
                    "Switch failed. Local changes are recorded in {}: {msg}",
                    stash.oid
                )
            })?;
        }
        let files: Vec<_> = msg
            .lines()
            .filter_map(|l| l.strip_prefix('\t').map(str::to_owned))
            .collect();
        if !request.stash && !files.is_empty() {
            return Ok(Outcome::Conflict(request, files));
        }
        bail!("{}", msg.trim());
    }
    Ok(Outcome::Done)
}
fn create_tree(root: &Path, branch: &str, base: &str, origin: bool, pr: Option<u32>) -> Result<()> {
    branch_name(root, branch)?;
    let list = trees(root)?;
    let main = &list
        .iter()
        .find(|t| t.main)
        .context("Cannot locate the main worktree")?
        .path;
    let mut folder = main
        .file_name()
        .context("Missing repository name")?
        .to_owned();
    folder.push(".worktrees");
    let parent = main
        .parent()
        .context("Missing worktree parent")?
        .join(folder);
    let slug = branch.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
    let dest = parent.join(slug);
    ensure!(!dest.exists(), "Worktree destination already exists");
    let local_exists = exists(main, &format!("refs/heads/{branch}"))?;
    let mut start = base.trim().to_owned();
    if let Some(number) = pr {
        ensure!(
            number > 0 && !local_exists,
            "The pull request needs a new branch name"
        );
        let reference = format!("refs/pull/{number}/head");
        output(main, &["fetch", "--quiet", "origin", &reference])?;
        start = output(main, &["rev-parse", "--verify", "FETCH_HEAD^{commit}"])?
            .trim()
            .into();
    } else if origin {
        let remote = base.trim().strip_prefix("origin/").unwrap_or(base.trim());
        if remote.is_empty() {
            output(main, &["fetch", "--quiet", "origin"])?;
            start = output(
                main,
                &[
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    "refs/remotes/origin/HEAD",
                ],
            )?
            .trim()
            .into();
        } else {
            branch_name(main, remote)?;
            let remote_ref = format!("refs/heads/{remote}");
            output(main, &["fetch", "--quiet", "origin", &remote_ref])?;
            start = output(main, &["rev-parse", "--verify", "FETCH_HEAD^{commit}"])?
                .trim()
                .into();
        }
    }
    let mut cmd = git(main)?;
    let dest_arg = cmd.absolute_argument(&dest)?;
    cmd.args(["worktree", "add"]);
    if local_exists {
        cmd.arg("--").arg(&dest_arg).arg(branch);
    } else {
        if !start.is_empty() {
            start = output(
                main,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{start}^{{commit}}"),
                ],
            )?
            .trim()
            .into();
        }
        cmd.args(["-b", branch, "--"]).arg(&dest_arg);
        if !start.is_empty() {
            cmd.arg(start);
        }
    }
    fs::create_dir_all(parent)?;
    checked(&mut cmd)?;
    Ok(())
}
pub fn run(root: &Path, action: Action) -> Result<Outcome> {
    match action {
        Action::Load => {}
        Action::Switch(request) => return switch(root, request),
        Action::Restore(stash) => restore(root, &stash)?,
        Action::Add {
            branch,
            base,
            origin,
            pr,
        } => create_tree(root, branch.trim(), &base, origin, pr)?,
        Action::Remove { path, force } => {
            let target = fs::canonicalize(&path)?;
            let list = trees(root)?;
            let tree = list
                .iter()
                .find(|t| fs::canonicalize(&t.path).ok().as_ref() == Some(&target))
                .context("Unknown worktree")?;
            ensure!(
                !tree.main && !tree.locked,
                "Cannot remove the main or a locked worktree"
            );
            let main = &list
                .iter()
                .find(|t| t.main)
                .context("Missing main worktree")?
                .path;
            let mut cmd = git(main)?;
            cmd.args(["worktree", "remove"]);
            if force {
                cmd.arg("--force");
            }
            let target = cmd.absolute_argument(&target)?;
            checked(cmd.arg("--").arg(target))?;
        }
    }
    Ok(Outcome::Done)
}
