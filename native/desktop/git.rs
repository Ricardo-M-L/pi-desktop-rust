use anyhow::{Context, Result, bail};
use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) fn git(root: &Path) -> Command {
    let mut c = Command::new("git");
    c.args(["--no-pager", "--literal-pathspecs", "-c", "color.ui=false"])
        .current_dir(root);
    c
}
pub fn output(root: &Path, args: &[&str]) -> Result<String> {
    let out = git(root).args(args).output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
#[derive(Clone, Debug)]
pub struct Change {
    pub path: PathBuf,
    pub previous: Option<PathBuf>,
    pub index: u8,
    pub work: u8,
}
impl Change {
    pub fn staged(&self) -> bool {
        !matches!(self.index, b' ' | b'?' | b'!')
    }
    pub fn unstaged(&self) -> bool {
        self.work != b' '
    }
}
#[cfg(unix)]
pub(crate) fn os(b: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(b).to_owned()
}
#[cfg(not(unix))]
pub(crate) fn os(b: &[u8]) -> OsString {
    String::from_utf8_lossy(b).into_owned().into()
}

pub fn changes(root: &Path) -> Result<Vec<Change>> {
    let out = git(root)
        .args([
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ])
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let mut fields = out.stdout.split(|b| *b == 0);
    let mut rows = vec![];
    while let Some(rec) = fields.next() {
        if rec.len() < 4 {
            continue;
        }
        let previous = if matches!(rec[0], b'R' | b'C') || matches!(rec[1], b'R' | b'C') {
            fields.next().map(|b| PathBuf::from(os(b)))
        } else {
            None
        };
        rows.push(Change {
            path: os(&rec[3..]).into(),
            previous,
            index: rec[0],
            work: rec[1],
        });
    }
    Ok(rows)
}
#[derive(Default)]
pub struct Patch {
    pub text: String,
    pub hunks: Vec<std::ops::Range<usize>>,
    pub lines: Vec<crate::review::DiffLine>,
    pub sides: Vec<(Option<usize>, Option<usize>)>,
}
impl Patch {
    fn split(text: String) -> Self {
        let mut hunks: Vec<std::ops::Range<usize>> = Vec::new();
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            if line.starts_with("@@ ") {
                if let Some(last) = hunks.last_mut() {
                    last.end = offset;
                }
                hunks.push(offset..text.len());
            }
            offset += line.len();
        }
        let lines = crate::review::annotate(&text);
        let sides = crate::review::split_lines(&lines);
        Self {
            text,
            hunks,
            lines,
            sides,
        }
    }
}
pub fn diff(root: &Path, row: &Change, staged: bool) -> Result<Patch> {
    let mut c = git(root);
    let new_file = row.index == b'?' && !staged;
    c.args(["diff", "--no-ext-diff", "--no-textconv", "--no-color"]);
    if new_file {
        #[cfg(windows)]
        let empty = "NUL";
        #[cfg(not(windows))]
        let empty = "/dev/null";
        c.args(["--no-index", "--", empty]).arg(&row.path);
    } else {
        if staged {
            c.arg("--cached");
        }
        c.arg("--").arg(&row.path);
        if let Some(old) = &row.previous {
            c.arg(old);
        }
    }
    let out = c.output()?;
    if !out.status.success() && !(new_file && out.status.code() == Some(1)) {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let text = String::from_utf8(out.stdout)
        .context("Non-UTF-8 patch. Use whole-file staging for this change.")?;
    Ok(Patch::split(text))
}
pub fn stage_hunk(root: &Path, patch: &Patch, hunk_index: usize, reverse: bool) -> Result<()> {
    let hunk = patch
        .hunks
        .get(hunk_index)
        .context("The selected hunk is no longer available")?;
    let header = &patch.text.as_bytes()[..patch.hunks[0].start];
    let mut c = git(root);
    c.args(["apply", "--cached", "--recount", "--whitespace=nowarn"]);
    if reverse {
        c.arg("--reverse");
    }
    let mut p = c
        .arg("-")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let write = {
        let mut input = p.stdin.take().context("Missing git apply stdin")?;
        input
            .write_all(header)
            .and_then(|_| input.write_all(&patch.text.as_bytes()[hunk.clone()]))
    };
    let out = p.wait_with_output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    write.context("Could not write the selected hunk to git apply")?;
    Ok(())
}
pub fn stage_file(root: &Path, row: &Change, reverse: bool) -> Result<()> {
    let mut c = git(root);
    if reverse {
        if output(root, &["rev-parse", "--verify", "HEAD"]).is_ok() {
            c.args(["reset", "-q", "HEAD", "--"]);
        } else {
            c.args(["rm", "--cached", "--ignore-unmatch", "--"]);
        }
    } else {
        c.args(["add", "-A", "--"]);
    }
    c.arg(&row.path);
    if let Some(old) = &row.previous {
        c.arg(old);
    }
    let out = c.output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}
