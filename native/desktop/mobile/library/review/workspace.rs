use super::{Answer, Failure, Lines, Summary, response};
use crate::git::git;
use serde_json::json;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Component, Path, PathBuf},
    process::Stdio,
};

const READ: Failure = Failure("internal", "Could not read the Git working tree");
const LIMIT: u64 = 256 * 1024;

#[derive(Clone, Copy)]
enum Against {
    Head,
    Index,
    Worktree,
}
impl Against {
    fn base(self) -> &'static [&'static str] {
        match self {
            Self::Head => &["HEAD"],
            Self::Index => &["--cached"],
            Self::Worktree => &[],
        }
    }
}
struct Tracked {
    summary: Summary,
    path: PathBuf,
    previous: Option<PathBuf>,
}

// Raw and numstat use the same byte paths and order, including two-path rename records.
fn tracked(root: &Path, against: Against) -> anyhow::Result<Vec<Tracked>> {
    let out = git(root)?
        .args([
            "diff",
            "--relative",
            "--no-ext-diff",
            "--no-textconv",
            "--raw",
            "--numstat",
            "-z",
        ])
        .args(against.base())
        .args(["--", "."])
        .output()?;
    anyhow::ensure!(out.status.success(), "Git status failed");
    let mut fields = out.stdout.split(|&b| b == 0).peekable();
    let mut files = Vec::new();
    let mut by_path = HashMap::new();
    while fields.peek().is_some_and(|v| v.starts_with(b":")) {
        let info = fields.next().unwrap();
        let status = info.rsplit(|&b| b == b' ').next().and_then(|v| v.first());
        let first = fields
            .next()
            .ok_or_else(|| anyhow::anyhow!("Missing raw path"))?;
        let (path, previous) = if matches!(status, Some(b'R' | b'C')) {
            (
                fields
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing rename path"))?,
                Some(PathBuf::from(crate::git::os(first))),
            )
        } else {
            (first, None)
        };
        by_path.insert(path, files.len());
        files.push(Tracked {
            summary: Summary {
                path: String::from_utf8_lossy(path).into_owned(),
                add: 0,
                del: 0,
                status: match status {
                    Some(b'A') => "added",
                    Some(b'D') => "deleted",
                    Some(b'R') => "renamed",
                    _ => "modified",
                },
            },
            path: crate::git::os(path).into(),
            previous,
        });
    }
    while let Some(rec) = fields.next().filter(|r| !r.is_empty()) {
        let mut cols = rec.splitn(3, |&b| b == b'\t');
        let (Some(add), Some(del), Some(mut path)) = (cols.next(), cols.next(), cols.next()) else {
            anyhow::bail!("Invalid Git numstat")
        };
        if path.is_empty() {
            fields.next();
            path = fields
                .next()
                .ok_or_else(|| anyhow::anyhow!("Missing numstat path"))?
        }
        let f = &mut files[*by_path
            .get(path)
            .ok_or_else(|| anyhow::anyhow!("Unknown numstat path"))?]
        .summary;
        if add == b"-" || del == b"-" {
            f.status = "binary"
        } else {
            f.add = std::str::from_utf8(add)?.parse()?;
            f.del = std::str::from_utf8(del)?.parse()?
        }
    }
    Ok(files)
}
// Retain a prefix comfortably longer than the display limit, while still draining
// the entire physical line before parsing the next hunk or line number.
fn read_prefix(input: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<bool> {
    const KEEP: usize = 8192;
    line.clear();
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            return Ok(!line.is_empty());
        }
        let end = buf.iter().position(|&b| b == b'\n');
        let content = end.unwrap_or(buf.len());
        let count = content.min(KEEP - line.len());
        line.extend_from_slice(&buf[..count]);
        input.consume(content + usize::from(end.is_some()));
        if end.is_some() {
            return Ok(true);
        }
    }
}
fn patch(root: &Path, against: Against, entry: &Tracked) -> anyhow::Result<Lines> {
    let mut cmd = git(root)?;
    cmd.args([
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--relative",
    ])
    .args(against.base())
    .arg("--")
    .arg(&entry.path);
    if let Some(old) = &entry.previous {
        cmd.arg(old);
    }
    let mut child = cmd.stdout(Stdio::piped()).spawn()?;
    let mut input = BufReader::new(child.stdout.take().unwrap());
    let mut result = Lines::default();
    let mut line = Vec::new();
    let mut coords = None;
    let read = (|| -> std::io::Result<()> {
        loop {
            if !read_prefix(&mut input, &mut line)? {
                break;
            }
            let text = String::from_utf8_lossy(&line);
            if let Some(head) = text.strip_prefix("@@ ") {
                let Some((ranges, label)) = head.split_once(" @@") else {
                    continue;
                };
                let mut ranges = ranges.split_whitespace();
                let number = |v: &str| v.get(1..)?.split(',').next()?.parse::<u64>().ok();
                coords = ranges
                    .next()
                    .and_then(number)
                    .zip(ranges.next().and_then(number));
                if !result.rows.is_empty() {
                    result.push("gap", None, None, label.trim())
                }
            } else if let Some((o, n)) = coords.as_mut()
                && let Some((prefix, s)) = text.split_at_checked(1)
            {
                match prefix {
                    "+" => {
                        result.push("add", None, Some(*n), s);
                        *n += 1
                    }
                    "-" => {
                        result.push("del", Some(*o), None, s);
                        *o += 1
                    }
                    " " => {
                        result.push("ctx", Some(*o), Some(*n), s);
                        *o += 1;
                        *n += 1
                    }
                    _ => {}
                }
            }
            if result.truncated {
                break;
            }
        }
        Ok(())
    })();
    drop(input);
    if read.is_err() || result.truncated {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    anyhow::ensure!(status.success() || result.truncated, "Git diff failed");
    Ok(result)
}

#[cfg(windows)]
pub(in crate::mobile::library) fn handle_path(file: &File) -> Option<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut path = vec![0u16; 512];
    loop {
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                0,
            )
        };
        if n == 0 {
            return None;
        }
        if (n as usize) < path.len() {
            let physical = PathBuf::from(std::ffi::OsString::from_wide(&path[..n as usize]));
            return Some(physical);
        }
        path.resize(n as usize + 1, 0);
    }
}

fn untracked(root: &Path, path: &Path) -> Option<Vec<u8>> {
    if !path.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, openat};
        let mut dir = File::open(root).ok()?;
        let mut parts = path.components().peekable();
        loop {
            let name = parts.next()?.as_os_str();
            let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::NONBLOCK;
            let last = parts.peek().is_none();
            let fd = openat(
                &dir,
                name,
                if last {
                    flags
                } else {
                    flags | OFlags::DIRECTORY
                },
                Mode::empty(),
            )
            .ok()?;
            if last {
                break File::from(fd);
            }
            dir = File::from(fd);
        }
    };
    #[cfg(windows)]
    let file = {
        let abs = root.join(path);
        let f = super::super::open_regular(&abs).ok()?;
        if !handle_path(&f).is_some_and(|p| p.starts_with(root)) {
            return None;
        }
        f
    };
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT || meta.len() == 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() <= LIMIT as usize && !bytes.contains(&0)).then_some(bytes)
}

pub(in crate::mobile::library) fn working_tree(root: &Path, want: Option<&str>) -> Answer {
    let branch = crate::git::output(root, &["rev-parse", "--abbrev-ref", "HEAD"]);
    if branch.is_err()
        && !crate::git::output(root, &["rev-parse", "--is-inside-work-tree"])
            .is_ok_and(|v| v.trim() == "true")
    {
        if want.is_some() {
            return Err(super::MISSING_FILE);
        }
        return Ok(json!({"isRepo":false,"files":[],"message":"Not a Git repository"}));
    }
    let bases = if branch.is_ok() {
        &[Against::Head][..]
    } else {
        &[Against::Index, Against::Worktree][..]
    };
    let mut files = Vec::new();
    let mut lines = None;
    for &base in bases {
        for entry in tracked(root, base).map_err(|_| READ)? {
            if lines.is_none() && want == Some(entry.summary.path.as_str()) {
                lines = Some(patch(root, base, &entry).map_err(|_| READ)?);
            }
            files.push(entry.summary);
        }
    }
    let paths = git(root)
        .map_err(|_| READ)?
        .args([
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ])
        .output()
        .map_err(|_| READ)?;
    if !paths.status.success() {
        return Err(READ);
    }
    for name in paths.stdout.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        let Some(data) = untracked(root, Path::new(&crate::git::os(name))) else {
            continue;
        };
        let path = String::from_utf8_lossy(name);
        let selected = want == Some(path.as_ref()) && lines.is_none();
        let count =
            data.iter().filter(|&&b| b == b'\n').count() as u64 + u64::from(!data.ends_with(b"\n"));
        if selected {
            let patch = lines.get_or_insert_with(Lines::default);
            for (i, line) in data.split_inclusive(|&b| b == b'\n').take(4001).enumerate() {
                let text = line
                    .strip_suffix(b"\r\n")
                    .or_else(|| line.strip_suffix(b"\n"))
                    .unwrap_or(line);
                patch.push(
                    "add",
                    None,
                    Some(i as u64 + 1),
                    &String::from_utf8_lossy(text),
                );
            }
        }
        files.push(Summary {
            path: path.into_owned(),
            status: "added",
            add: count,
            del: 0,
        });
    }
    response(
        files,
        want,
        lines.unwrap_or_default(),
        branch.unwrap_or_default().trim(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    fn git_at(root: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=qa@invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fn review(root: &Path, path: Option<&str>) -> serde_json::Value {
        working_tree(root, path).map_err(|f| f.1).unwrap()
    }

    #[test]
    fn workspace_reports_head_totals_safe_untracked_files_and_scoped_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(review(root, None)["isRepo"], false);
        git_at(root, &["init", "-b", "main"]);
        let sub = root.join("sub");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("file.txt"), "alpha\nbeta\n").unwrap();
        fs::write(root.join("old"), "rename me\n").unwrap();
        fs::write(root.join("binary"), [0, 1]).unwrap();
        git_at(root, &["add", "."]);
        assert_eq!(
            review(&sub, Some("file.txt"))["file"]["lines"][0]["s"],
            "alpha"
        );
        git_at(root, &["commit", "-m", "baseline"]);
        fs::write(sub.join("file.txt"), "alpha\nSTAGED\n").unwrap();
        git_at(root, &["add", "sub/file.txt"]);
        fs::write(sub.join("file.txt"), "alpha\nFINAL\n").unwrap();
        git_at(root, &["mv", "old", "renamed"]);
        fs::write(root.join("binary"), [0, 3]).unwrap();
        fs::write(sub.join("中文 notes.md"), "one\r\n+two\nthree").unwrap();
        fs::write(sub.join("large"), vec![b'x'; LIMIT as usize + 1]).unwrap();
        fs::write(sub.join("empty"), []).unwrap();
        fs::write(sub.join("raw"), [1, 0]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("old"), sub.join("link")).unwrap();
        let scoped = review(&sub, Some("file.txt"));
        assert_eq!(scoped["files"].as_array().unwrap().len(), 2);
        assert_eq!(
            scoped["file"]["lines"],
            json!([{"k":"ctx","o":1,"n":1,"s":"alpha"},{"k":"del","o":2,"s":"beta"},{"k":"add","n":2,"s":"FINAL"}])
        );
        let untracked = review(&sub, Some("中文 notes.md"));
        assert_eq!(
            untracked["file"]["lines"][1],
            json!({"k":"add","n":2,"s":"+two"})
        );
        assert_eq!(untracked["file"]["lines"][2]["s"], "three");
        let list = review(root, None);
        assert!(list.get("file").is_none());
        let files = list["files"].as_array().unwrap();
        assert!(
            files
                .iter()
                .any(|f| f["status"] == "binary" && f["path"] == "binary")
        );
        assert!(
            files
                .iter()
                .any(|f| f["status"] == "renamed" && f["path"] == "renamed")
        );
        assert!(working_tree(&sub, Some("../binary")).is_err());
    }
    #[test]
    fn large_selected_patch_limits_rows_and_utf16_and_drains_long_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git_at(root, &["init", "-b", "main"]);
        fs::write(root.join("large.txt"), "base\n").unwrap();
        git_at(root, &["add", "."]);
        git_at(root, &["commit", "-m", "baseline"]);
        fs::write(
            root.join("large.txt"),
            format!("{}\n{}", "界".repeat(100_000), "line\n".repeat(4100)),
        )
        .unwrap();
        let v = review(root, Some("large.txt"));
        assert_eq!(v["file"]["truncated"], true);
        let rows = v["file"]["lines"].as_array().unwrap();
        assert_eq!(rows.len(), 4000);
        assert_eq!(
            rows[1]["s"].as_str().unwrap(),
            format!("{}…", "界".repeat(2000))
        );
        assert_eq!(rows[2]["s"], "line");
        assert_eq!(v["files"][0]["add"], 4101);
    }
}
