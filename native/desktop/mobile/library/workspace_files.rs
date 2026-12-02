//! Read-only file service rooted in the individually granted workspace.
use super::{Answer, BAD, DENIED, Failure, Grant};
use cap_std::fs::{Dir, OpenOptions};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const MISSING: Failure = Failure("not_found", "File not found in the project");
const OUTSIDE: Failure = Failure("forbidden", "Path outside workspace");
const READ: Failure = Failure("bad_request", "Could not read file");
const LIST_MAX: usize = 1000;

pub(super) enum Request<'a> {
    List(&'a str, bool),
    Read(&'a str),
    Search(&'a str),
}
impl<'a> Request<'a> {
    pub(super) fn parse(method: &str, args: &'a Value) -> Result<Self, Failure> {
        let string = |k: &str, limit| {
            args[k]
                .as_str()
                .filter(|s| s.encode_utf16().count() <= limit)
                .ok_or(BAD)
        };
        match method {
            "file.search" => Ok(Self::Search(string("query", 512)?)),
            "file.list" => Ok(Self::List(
                string("path", 4096)?,
                args.get("dotfiles")
                    .map(|v| v.as_bool().ok_or(BAD))
                    .transpose()?
                    .unwrap_or(false),
            )),
            "file.read" => {
                let p = string("path", 4096)?;
                if p.is_empty() {
                    Err(BAD)
                } else {
                    Ok(Self::Read(p))
                }
            }
            _ => Err(BAD),
        }
    }

    pub(super) fn run(&self, grant: &Grant) -> Answer {
        let root = open_root(&grant.physical).map_err(|_| DENIED)?;
        match self {
            Self::Read(raw) => read(&root, &grant.physical, raw),
            Self::List(raw, hidden) => list(&root, &grant.physical, raw, *hidden),
            Self::Search(raw) => {
                let rows =
                    crate::files::search(&grant.physical, raw, &|| false).unwrap_or_default();
                let entries: Vec<_> = rows
                    .into_iter()
                    .filter_map(|row| {
                        let relative = row.path.strip_prefix(&grant.physical).ok()?;
                        let meta = root
                            .metadata(resolve(&grant.physical, relative).ok()?)
                            .ok()?;
                        (meta.is_dir() || meta.is_file()).then(|| json!({
                        "name": row.name,
                        "path": relative.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"),
                        "dir": meta.is_dir(),
                    }))
                    })
                    .collect();
                Ok(json!({"entries":entries}))
            }
        }
    }
}

#[cfg(unix)]
pub(super) fn open_root(root: &Path) -> io::Result<Dir> {
    use rustix::fs::{Mode, OFlags, openat};
    use std::path::Component;
    let mut dir = fs::File::open("/")?;
    for part in root.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                dir = openat(
                    &dir,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                    Mode::empty(),
                )?
                .into()
            }
            _ => return Err(io::Error::other("Invalid physical root")),
        }
    }
    Ok(Dir::from_std_file(dir))
}

#[cfg(windows)]
pub(super) fn open_root(root: &Path) -> io::Result<Dir> {
    let dir = Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    let file = dir.into_std_file();
    if super::review::handle_path(&file).as_deref() != Some(root) {
        return Err(io::Error::other("Workspace changed"));
    }
    Ok(Dir::from_std_file(file))
}

pub(super) fn resolve(root: &Path, path: &Path) -> Result<PathBuf, Failure> {
    // Match path.resolve before resolving symlinks. Keep all subsequent opens scoped
    // to the granted directory handle, including when the host edits a symlink.
    let mut abs = PathBuf::new();
    for part in root.join(path).components() {
        if part == std::path::Component::ParentDir {
            abs.pop();
        } else {
            abs.push(part);
        }
    }
    let physical = match abs.canonicalize() {
        Ok(found) => found,
        Err(_) => {
            for parent in abs.ancestors().skip(1) {
                if let Ok(existing) = parent.canonicalize() {
                    return Err(if existing.starts_with(root) {
                        MISSING
                    } else {
                        OUTSIDE
                    });
                }
            }
            return Err(MISSING);
        }
    };
    let rel = physical.strip_prefix(root).map_err(|_| OUTSIDE)?;
    Ok(if rel.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        rel.to_owned()
    })
}

#[derive(Serialize)]
struct Entry {
    name: String,
    path: String,
    dir: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mtime: Option<i64>,
}

fn list(root: &Dir, physical: &Path, raw: &str, hidden: bool) -> Answer {
    let folder = resolve(physical, Path::new(raw.trim())).map_err(|_| MISSING)?;
    let dir = root.open_dir(&folder).map_err(|_| MISSING)?;
    let mut rows = Vec::new();
    for item in dir.entries().map_err(|_| MISSING)? {
        let item = item.map_err(|_| MISSING)?;
        let name = item.file_name();
        if !hidden && name.to_string_lossy().starts_with('.') {
            continue;
        }
        let ty = item.file_type().map_err(|_| MISSING)?;
        rows.push((name.to_string_lossy().into_owned(), ty));
    }
    rows.sort_by(|a, b| {
        b.1.is_dir()
            .cmp(&a.1.is_dir())
            .then_with(|| crate::ui::collation::BASE_COLLATOR.compare(&a.0, &b.0))
    });
    let truncated = rows.len() > LIST_MAX;
    let mut entries = Vec::with_capacity(rows.len().min(LIST_MAX));
    for (name, ty) in rows.into_iter().take(LIST_MAX) {
        let child = if folder == Path::new(".") {
            PathBuf::from(&name)
        } else {
            folder.join(&name)
        };
        let meta = if ty.is_symlink() {
            resolve(physical, &child)
                .ok()
                .and_then(|p| root.metadata(p).ok())
        } else {
            dir.symlink_metadata(&name).ok()
        };
        let mtime = meta.as_ref().and_then(|m| m.modified().ok()).map(|t| {
            let time = t.into_std();
            match time.duration_since(UNIX_EPOCH) {
                Ok(d) => (d.as_secs_f64() * 1000.).round() as i64,
                Err(e) => (-e.duration().as_secs_f64() * 1000.).round() as i64,
            }
        });
        entries.push(Entry {
            name,
            path: child
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/"),
            dir: ty.is_dir(),
            size: meta.filter(|_| !ty.is_dir()).map(|m| m.len()),
            mtime,
        });
    }
    Ok(json!({"entries":entries,"truncated":truncated}))
}

fn read(root: &Dir, physical: &Path, raw: &str) -> Answer {
    let mut path = raw.trim();
    let stripped = path.trim_start_matches(['/', '\\']);
    if stripped.len() < path.len()
        && stripped.split_once('/').is_some_and(|(p, _)| {
            !p.is_empty()
                && p.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        })
    {
        path = stripped;
    }
    let rel = resolve(physical, Path::new(path))?;
    if !root.metadata(&rel).is_ok_and(|m| m.is_file()) {
        return Err(MISSING);
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        opts.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = root.open_with(rel, &opts).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            MISSING
        } else {
            READ
        }
    })?;
    let meta = file.metadata().map_err(|_| READ)?;
    if !meta.is_file() {
        return Err(MISSING);
    }
    let size = meta.len();
    let limit = size.min(crate::files::FULL_LIMIT as u64);
    let mut buf = Vec::with_capacity(limit as usize);
    file.take(limit).read_to_end(&mut buf).map_err(|_| READ)?;
    if buf.contains(&0) {
        return Ok(json!({"path":raw,"content":"","size":0,"truncated":false,"binary":true}));
    }
    let mut truncated = (buf.len() as u64) < size;
    if truncated {
        // The upstream streaming UTF-8 decoder retains an unfinished final code point.
        let tail = buf.len().saturating_sub(3);
        if let Some(i) = buf[tail..].iter().rposition(|&b| b >= 0xc2)
            && std::str::from_utf8(&buf[tail + i..])
                .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
        {
            buf.truncate(tail + i);
        }
    }
    let mut content = String::from_utf8(buf)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    // Control characters and malformed UTF-8 can expand well beyond the v1 frame limit.
    const WIRE_BUDGET: usize = 16 * 1024 * 1024 - 64 * 1024;
    if content.len() > WIRE_BUDGET / 6 {
        let mut bytes = 0;
        for (i, c) in content.char_indices() {
            bytes += match c {
                '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
                '\0'..='\u{1f}' => 6,
                _ => c.len_utf8(),
            };
            if bytes > WIRE_BUDGET {
                content.truncate(i);
                truncated = true;
                break;
            }
        }
    }
    Ok(json!({"path":raw,"content":content,"size":size,"truncated":truncated}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(request: Request, root: &Path) -> Value {
        request
            .run(&Grant::for_root(root).unwrap())
            .map_err(|e| e.0)
            .unwrap()
    }

    #[test]
    fn directory_rows_and_scoped_search_follow_the_remote_contract() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("docs")).unwrap();
        fs::write(root.join("src/demo.rs"), "code").unwrap();
        for name in [".hidden", "docs/demo.md", "notes.txt"] {
            fs::write(root.join(name), "hello").unwrap();
        }
        let rows = call(Request::List("", false), root);
        assert_eq!(rows["truncated"], false);
        let names: Vec<_> = rows["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["docs", "src", "notes.txt"]);
        assert!(rows["entries"][0].get("size").is_none());
        assert_eq!(rows["entries"][2]["size"], 5);
        assert!(rows["entries"][2]["mtime"].is_i64());
        assert_eq!(
            call(Request::List(".", true), root)["entries"][2]["name"],
            ".hidden"
        );
        assert_eq!(
            call(Request::Search("docs/demo"), root),
            json!({"entries":[{"name":"demo.md","path":"docs/demo.md","dir":false}]})
        );
        fs::create_dir(root.join("many")).unwrap();
        for i in 0..=LIST_MAX {
            fs::File::create(root.join("many").join(format!("{i:04}"))).unwrap();
        }
        let page = call(Request::List("many", false), root);
        assert_eq!(page["entries"].as_array().unwrap().len(), LIST_MAX);
        assert_eq!(page["entries"][999]["path"], "many/0999");
        assert_eq!(page["truncated"], true);
    }

    #[test]
    fn file_read_preserves_eof_replaces_bad_utf8_and_bounds_preview_frames() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source");
        let get = || call(Request::Read("source"), temp.path());
        fs::write(&path, b"\xef\xbb\xbfA\r\n\xff\xc2").unwrap();
        assert_eq!(get()["content"], "\u{feff}A\r\n��");
        fs::write(&path, b"a\0b").unwrap();
        assert_eq!(
            get(),
            json!({"path":"source","content":"","binary":true,"size":0,"truncated":false})
        );
        let max = crate::files::FULL_LIMIT as usize;
        let mut data = vec![b'a'; max - 1];
        data.extend_from_slice("字".as_bytes());
        fs::write(&path, &data).unwrap();
        let result = get();
        assert_eq!(result["size"], max + 2);
        assert_eq!(result["content"].as_str().unwrap().len(), max - 1);
        assert_eq!(result["truncated"], true);
        fs::write(&path, vec![1u8; max]).unwrap();
        let result = get();
        assert!(serde_json::to_vec(&result).unwrap().len() < 16 * 1024 * 1024);
        assert_eq!(result["truncated"], true);
    }

    #[cfg(unix)]
    #[test]
    fn opening_links_keeps_data_and_metadata_within_the_shared_directory() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("real.txt"), "inside").unwrap();
        fs::write(temp.path().join("sibling.txt"), "outside").unwrap();
        symlink(root.join("real.txt"), root.join("alias.txt")).unwrap();
        symlink(temp.path(), root.join("elsewhere")).unwrap();
        symlink(temp.path().join("sibling.txt"), root.join("outside.txt")).unwrap();
        let grant = Grant::for_root(&root).unwrap();
        assert_eq!(call(Request::Read("alias.txt"), &root)["content"], "inside");
        for path in ["outside.txt", "elsewhere/missing", "../sibling.txt"] {
            assert_eq!(Request::Read(path).run(&grant).unwrap_err().0, "forbidden");
        }
        assert_eq!(
            Request::Read("dir/../missing").run(&grant).unwrap_err().0,
            "not_found"
        );
        let list = call(Request::List(".", false), &root);
        let outside = list["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "outside.txt")
            .unwrap();
        assert!(outside.get("size").is_none() && outside.get("mtime").is_none());
        assert_eq!(
            call(Request::Search("elsewhere/sib"), &root)["entries"],
            json!([])
        );
    }
}
