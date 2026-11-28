use crate::sessions::{Part, Row};
use std::{
    collections::{BTreeSet, HashSet},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    Turn,
    #[default]
    Session,
    Git,
}
pub type TouchedCache = (usize, u64, Scope, std::sync::Arc<BTreeSet<PathBuf>>);
pub fn touched<'a>(
    root: &Path,
    rows: impl IntoIterator<Item = &'a Row>,
    scope: Scope,
) -> BTreeSet<PathBuf> {
    let mut calls = vec![];
    let mut failed = HashSet::new();
    for row in rows {
        if scope == Scope::Turn && row.role == "user" {
            calls.clear();
            failed.clear();
        }
        if row.failed && !row.tool_id.is_empty() {
            failed.insert(row.tool_id.as_str());
        }
        for part in &row.parts {
            if let Part::Tool { id, name, args } = part {
                if !matches!(name.as_str(), "edit" | "write" | "insert") {
                    continue;
                }
                if let Some(p) = ["path", "file_path", "filePath"]
                    .into_iter()
                    .find_map(|k| args[k].as_str().filter(|s| !s.is_empty()))
                {
                    calls.push((id.as_str(), p));
                }
            }
        }
    }
    calls
        .into_iter()
        .filter(|(id, _)| !failed.contains(id))
        .filter_map(|(_, name)| {
            let path = Path::new(name);
            let path = if path.is_absolute() {
                path.strip_prefix(root).ok()?
            } else {
                path
            };
            if path.as_os_str().is_empty()
                || path.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                return None;
            }
            Some(
                path.components()
                    .filter(|c| !matches!(c, Component::CurDir))
                    .collect(),
            )
        })
        .collect()
}
#[derive(Clone, Debug)]
pub struct DiffLine {
    pub range: std::ops::Range<usize>,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub hunk: Option<usize>,
}
fn parse_start(range: &str) -> Option<u32> {
    range.get(1..)?.split(',').next()?.parse().ok()
}
pub fn annotate(patch: &str) -> Vec<DiffLine> {
    let mut offset = 0;
    let mut coords = None;
    let mut hunk = None;
    let mut lines = vec![];
    for full in patch.split_inclusive('\n') {
        let s = full.trim_end_matches(['\r', '\n']);
        let end = offset + s.len();
        let mut old = None;
        let mut new = None;
        if let Some(header) = s.strip_prefix("@@ ") {
            let mut fields = header.split_whitespace();
            coords = fields
                .next()
                .and_then(parse_start)
                .zip(fields.next().and_then(parse_start));
            hunk = Some(hunk.map_or(0, |n| n + 1));
        } else if let Some((o, n)) = coords.as_mut() {
            match s.as_bytes().first() {
                Some(b' ') => {
                    old = Some(*o);
                    new = Some(*n);
                    *o += 1;
                    *n += 1;
                }
                Some(b'+') => {
                    new = Some(*n);
                    *n += 1;
                }
                Some(b'-') => {
                    old = Some(*o);
                    *o += 1;
                }
                _ => {}
            }
        }
        lines.push(DiffLine {
            range: offset..end,
            old,
            new,
            hunk,
        });
        offset += full.len();
    }
    lines
}
pub fn split_lines(lines: &[DiffLine]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut out = vec![];
    let mut minus = vec![];
    let mut plus = vec![];
    fn flush(
        out: &mut Vec<(Option<usize>, Option<usize>)>,
        minus: &mut Vec<usize>,
        plus: &mut Vec<usize>,
    ) {
        for i in 0..minus.len().max(plus.len()) {
            out.push((minus.get(i).copied(), plus.get(i).copied()));
        }
        minus.clear();
        plus.clear();
    }
    for (i, line) in lines.iter().enumerate() {
        match (line.old, line.new) {
            (Some(_), None) => minus.push(i),
            (None, Some(_)) => plus.push(i),
            _ => {
                flush(&mut out, &mut minus, &mut plus);
                out.push((Some(i), Some(i)));
            }
        }
    }
    flush(&mut out, &mut minus, &mut plus);
    out
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Comment {
    pub file: PathBuf,
    pub line: Option<u32>,
    pub old: bool,
    pub hunk: Option<usize>,
    pub text: String,
    pub at: i64,
}
impl Comment {
    pub fn display(&self) -> String {
        let mut location = self.file.display().to_string();
        if let Some(line) = self.line {
            location.push(':');
            location.push_str(&line.to_string());
            if self.old {
                location.push_str(" (old)");
            }
        }
        format!("{location}: {}", self.text)
    }
}
