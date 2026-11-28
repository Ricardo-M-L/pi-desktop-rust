pub(crate) mod actions;
pub(crate) mod body;
pub(crate) mod codemode;
pub(crate) mod expanded;
pub(crate) mod live;
pub(crate) mod profile;
#[cfg(test)]
mod tests;
use crate::sessions::{Part, Row};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    Turn,
    #[default]
    Session,
    Git,
}
pub type TouchedCache = (usize, u64, Scope, std::sync::Arc<Touched>);
pub struct Touched {
    paths: BTreeSet<PathBuf>,
    windows_keys: Option<HashSet<String>>,
}
fn windows_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}
impl Touched {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
    pub fn contains(&self, path: &Path) -> bool {
        self.paths.contains(path)
            || self
                .windows_keys
                .as_ref()
                .is_some_and(|keys| keys.contains(&windows_key(path)))
    }
    pub fn iter(&self) -> impl Iterator<Item = &PathBuf> {
        self.paths.iter()
    }
    pub fn same(&self, a: &Path, b: &Path) -> bool {
        a == b || self.windows_keys.is_some() && windows_key(a) == windows_key(b)
    }
}
impl IntoIterator for Touched {
    type Item = PathBuf;
    type IntoIter = std::collections::btree_set::IntoIter<PathBuf>;
    fn into_iter(self) -> Self::IntoIter {
        self.paths.into_iter()
    }
}
pub fn touched<'a>(root: &Path, rows: impl IntoIterator<Item = &'a Row>, scope: Scope) -> Touched {
    let mut calls = Vec::new();
    let mut scripts = HashMap::new();
    let mut failed = HashSet::new();
    let mut paths = BTreeSet::new();
    for row in rows {
        if scope == Scope::Turn && row.role == "user" {
            calls.clear();
            failed.clear();
            scripts.clear();
            paths.clear();
        }
        if row.failed && !row.tool_id.is_empty() {
            failed.insert(row.tool_id.as_str());
        }
        for part in &row.parts {
            if let Part::Tool { id, name, args } = part {
                if codemode::mutation(name) {
                    if let Some(p) = codemode::path(args) {
                        calls.push((id.as_str(), p));
                    }
                } else if name.eq_ignore_ascii_case("codemode") {
                    scripts.insert(id.as_str(), args["code"].as_str());
                }
            }
        }
        if row.role == "toolResult" && !row.failed {
            if row.tool_name.eq_ignore_ascii_case("codemode")
                || scripts.contains_key(row.tool_id.as_str())
            {
                codemode::paths(
                    &row.details,
                    scripts.get(row.tool_id.as_str()).copied().flatten(),
                    |p| {
                        if let Some(p) = relative(root, p) {
                            paths.insert(p);
                        }
                    },
                );
            } else if codemode::mutation(&row.tool_name)
                && let Some(p) = codemode::path(&row.details)
            {
                calls.push((row.tool_id.as_str(), p));
            }
        }
    }
    paths.extend(
        calls
            .into_iter()
            .filter(|(id, _)| !failed.contains(id))
            .filter_map(|(_, p)| relative(root, p)),
    );
    let root_name = root.to_string_lossy();
    let windows = windows_path(&root_name);
    let windows_keys = windows.then(|| {
        let mut seen = HashSet::new();
        paths.retain(|p| seen.insert(windows_key(p)));
        seen
    });
    Touched {
        paths,
        windows_keys,
    }
}

fn windows_path(s: &str) -> bool {
    s.as_bytes().get(1) == Some(&b':') || s.starts_with("//") || s.starts_with(r"\\")
}
fn relative(root: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim();
    let name = if name.contains('\\') {
        std::borrow::Cow::Owned(name.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(name)
    };
    let path = Path::new(name.as_ref());
    let unc;
    let path = if windows_path(&name) {
        let root = crate::sidebar::path_key(root);
        let root = root.to_string_lossy();
        let normalized = if name
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("//?/unc/"))
        {
            unc = format!("//{}", &name[8..]);
            unc.as_str()
        } else {
            name.strip_prefix("//?/").unwrap_or(&name)
        };
        let prefix = normalized.get(..root.len())?;
        if !prefix.eq_ignore_ascii_case(&root) {
            return None;
        }
        Path::new(normalized[root.len()..].strip_prefix('/')?)
    } else if path.is_absolute() {
        path.strip_prefix(root).ok()?
    } else {
        path
    };
    if path.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return None;
    }
    let out = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect::<PathBuf>();
    (!out.as_os_str().is_empty()).then_some(out)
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

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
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
