use crate::storage::checked_path;
use anyhow::{Result, bail};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct FileRow {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
}
pub fn children(root: &Path, path: &Path) -> Result<Vec<FileRow>> {
    let dir = checked_path(root, path)?;
    let mut out = vec![];
    for ent in fs::read_dir(dir)? {
        let ent = ent?;
        let name = ent.file_name();
        if name == ".git" {
            continue;
        }
        let ty = ent.file_type()?;
        out.push(FileRow {
            path: ent.path(),
            name: name.to_string_lossy().into_owned(),
            dir: ty.is_dir(),
        });
    }
    out.sort_by_cached_key(|r| (!r.dir, r.name.to_lowercase()));
    Ok(out)
}
pub fn preview(root: &Path, path: &Path) -> Result<String> {
    let s = checked_path(root, path)?;
    let f = fs::File::open(s)?;
    if !f.metadata()?.is_file() {
        bail!("Select a regular file");
    }
    let mut buf = Vec::new();
    f.take(512 * 1024 + 1).read_to_end(&mut buf)?;
    if buf.iter().take(8192).any(|b| *b == 0) {
        bail!("Binary file");
    }
    let large = buf.len() > 512 * 1024;
    buf.truncate(512 * 1024);
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if large {
        text.push_str("\n…");
    }
    Ok(text)
}
