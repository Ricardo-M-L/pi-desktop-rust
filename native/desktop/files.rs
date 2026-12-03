use crate::storage::checked_path;
use anyhow::{Context, Result, bail};
use eframe::egui;
use std::{
    fs,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

pub const INITIAL_LIMIT: usize = 280 * 1024;
pub const FULL_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct FileRow {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
}
pub fn children(root: &Path, path: &Path) -> Result<Vec<FileRow>> {
    let dir = checked_path(root, path)?;
    let mut out = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let ty = entry.file_type()?;
        let subdir = if ty.is_symlink() {
            match checked_path(root, &entry.path()) {
                Ok(p) => p.is_dir(),
                Err(_) => continue,
            }
        } else {
            ty.is_dir()
        };
        out.push(FileRow {
            path: entry.path(),
            name: name.to_string_lossy().into_owned(),
            dir: subdir,
        });
    }
    out.sort_by_cached_key(|r| (!r.dir, r.name.to_lowercase()));
    Ok(out)
}

pub fn search(root: &Path, input: &str, cancelled: &dyn Fn() -> bool) -> Result<Vec<FileRow>> {
    let normalized = input.replace('\\', "/");
    let qpath = Path::new(&normalized);
    if qpath.is_absolute()
        || normalized.as_bytes().get(1) == Some(&b':')
        || qpath.components().any(|p| p == Component::ParentDir)
    {
        bail!("Choose a path within the project")
    }
    let (scope, query) = normalized.rsplit_once('/').unwrap_or(("", &normalized));
    let root = fs::canonicalize(root)?;
    let sub = checked_path(&root, Path::new(scope))?;
    let bound = root.clone();
    let mut builder = ignore::WalkBuilder::new(&sub);
    builder
        .follow_links(true)
        .hidden(false)
        .filter_entry(move |entry| {
            entry.file_name() != ".git"
                && (!entry.path_is_symlink()
                    || fs::canonicalize(entry.path()).is_ok_and(|p| p.starts_with(&bound)))
        });
    let mut candidates = Vec::with_capacity(100);
    let query = query.to_lowercase();
    let start = Instant::now();
    for entry in builder.build().filter_map(Result::ok) {
        if cancelled() || start.elapsed() > Duration::from_millis(2500) {
            break;
        }
        if entry.depth() == 0 {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        let rel = entry.path().strip_prefix(&root)?;
        let path = rel.to_string_lossy().replace('\\', "/").to_lowercase();
        let key = name.to_lowercase();
        let dir = entry.file_type().is_some_and(|ty| ty.is_dir());
        let score = if query.is_empty() {
            0
        } else if key == query {
            100
        } else if key.starts_with(&query) {
            80
        } else if key.contains(&query) {
            50
        } else if path.contains(&query) {
            30
        } else {
            continue;
        };
        let name = name.into_owned();
        candidates.push((
            score + if dir { 10 } else { 0 },
            path,
            FileRow {
                path: entry.into_path(),
                name,
                dir,
            },
        ));
        if candidates.len() == 100 {
            break;
        }
    }
    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| crate::ui::collation::BASE_COLLATOR.compare(&a.1, &b.1))
    });
    Ok(candidates
        .into_iter()
        .take(20)
        .map(|(_, _, entry)| entry)
        .collect())
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Mode {
    Image,
    Markdown,
    Html,
    Code,
    Text,
    External,
}
pub fn mode(path: &Path) -> Mode {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "tiff" | "tif"
        | "avif" => Mode::Image,
        "md" | "markdown" => Mode::Markdown,
        "html" | "htm" => Mode::Html,
        "pdf" | "xls" | "xlsx" | "ods" | "numbers" | "zip" | "rar" | "7z" | "tar" | "gz"
        | "bz2" | "xz" | "tgz" | "zst" | "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a"
        | "opus" | "wma" | "mp4" | "mov" | "avi" | "mkv" | "webm" | "flv" | "wmv" | "doc"
        | "docx" | "rtf" | "odt" | "pages" => Mode::External,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "json" | "jsonc"
        | "json5" | "css" | "scss" | "less" | "vue" | "svelte" | "astro" | "mdx" | "py" | "pyi"
        | "rs" | "go" | "java" | "kt" | "kts" | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh"
        | "cs" | "rb" | "php" | "swift" | "dart" | "scala" | "sc" | "lua" | "r" | "pl" | "pm"
        | "jl" | "hs" | "ex" | "exs" | "erl" | "clj" | "cljs" | "fs" | "fsi" | "fsx" | "ml"
        | "mli" | "zig" | "nim" | "cr" | "v" | "sol" | "move" | "wat" | "s" | "asm" | "sh"
        | "bash" | "zsh" | "ps1" | "psm1" | "bat" | "cmd" | "fish" | "dockerfile" | "nginx"
        | "makefile" | "mk" | "cmake" | "gradle" | "groovy" | "yaml" | "yml" | "toml" | "xml"
        | "xsl" | "xsd" | "sql" | "graphql" | "gql" | "prisma" | "proto" | "tf" | "tfvars"
        | "hcl" | "properties" | "tex" | "bib" | "rst" | "adoc" | "diff" | "patch" | "http"
        | "mermaid" | "mmd" | "hbs" | "hndl" | "j2" | "jinja" | "jinja2" | "liquid" | "twig"
        | "pug" | "jade" | "m" | "mm" | "glsl" | "frag" | "vert" | "hlsl" | "wgsl" | "gd"
        | "nix" | "scm" | "el" | "vim" => Mode::Code,
        _ => Mode::Text,
    }
}

pub struct Source {
    pub text: std::sync::Arc<String>,
    pub offsets: Vec<u32>,
    pub truncated: bool,
    pub mode: Mode,
}
impl Source {
    pub fn line(&self, n: usize) -> &str {
        let start = self.offsets[n] as usize;
        let end = self
            .offsets
            .get(n + 1)
            .map_or(self.text.len(), |&p| p as usize);
        self.text[start..end].trim_end_matches(['\r', '\n'])
    }
}
pub enum Page {
    Source(Source),
    Image(egui::ColorImage),
    External(u64),
}
pub fn decode_svg(data: &[u8], max_side: u32) -> Result<egui::ColorImage> {
    use resvg::usvg;
    let mut options = usvg::Options::default();
    if data.windows(5).any(|w| w == b"<text") {
        static FONTS: std::sync::OnceLock<std::sync::Arc<usvg::fontdb::Database>> =
            std::sync::OnceLock::new();
        options.fontdb = FONTS
            .get_or_init(|| {
                let mut fonts = usvg::fontdb::Database::new();
                fonts.load_system_fonts();
                std::sync::Arc::new(fonts)
            })
            .clone();
    }
    rasterize_svg(data, max_side, options)
}
pub(crate) fn rasterize_svg(data: &[u8], max_side: u32, mut options: resvg::usvg::Options) -> Result<egui::ColorImage> {
    use resvg::{tiny_skia, usvg};
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_data(data, &options)?;
    let size = tree.size();
    let scale = (max_side as f32 / size.width().max(size.height())).min(1.);
    let w = (size.width() * scale).round().max(1.) as u32;
    let h = (size.height() * scale).round().max(1.) as u32;
    let mut image = tiny_skia::Pixmap::new(w, h).context("Invalid SVG viewport")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut image.as_mut(),
    );
    let mut color = egui::ColorImage::from_rgba_premultiplied([w as usize,h as usize], image.data());
    color.source_size = egui::vec2(size.width(),size.height());
    Ok(color)
}
pub fn decode_image(data: &[u8], max_side: u32) -> Result<egui::ColorImage> {
    let probe = image::ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    let im = if probe.format() == Some(image::ImageFormat::Avif)
        || data.get(4..12) == Some(b"ftypavis")
    {
        crate::background::decode_avif(data, 32_000_000, 128 << 20)?
    } else {
        let (w, h) = probe.into_dimensions()?;
        if (w as u64) * (h as u64) > 32_000_000 {
            bail!("Image exceeds the 32 megapixel native preview limit")
        }
        let mut reader = image::ImageReader::new(Cursor::new(data)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        reader.decode()?
    };
    let natural = egui::vec2(im.width() as f32, im.height() as f32);
    let rgba = if im.width() > max_side || im.height() > max_side {
        im.thumbnail(max_side, max_side).into_rgba8()
    } else {
        im.into_rgba8()
    };
    let mut color = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    color.source_size = natural;
    Ok(color)
}
pub fn load(root: &Path, path: &Path, max: usize) -> Result<Page> {
    load_with_image_size(root, path, max, 1536)
}
pub(crate) fn load_with_image_size(
    root: &Path,
    path: &Path,
    max: usize,
    image_size: u32,
) -> Result<Page> {
    let file = fs::File::open(checked_path(root, path)?)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        bail!("Select a regular file")
    }
    let mode = mode(path);
    if mode == Mode::External {
        return Ok(Page::External(meta.len()));
    }
    let cap = if mode == Mode::Image {
        FULL_LIMIT
    } else {
        max.clamp(1, FULL_LIMIT)
    };
    if mode == Mode::Image && meta.len() > cap as u64 {
        bail!("Image preview limit is 8 MiB")
    }
    let mut buf = Vec::with_capacity((meta.len().min(cap as u64 + 1)) as usize);
    file.take(cap as u64 + 1).read_to_end(&mut buf)?;
    let truncated = buf.len() > cap;
    buf.truncate(cap);
    if mode == Mode::Image {
        if truncated {
            bail!("Image preview limit is 8 MiB")
        }
        let vector = path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("svg"));
        return Ok(Page::Image(if vector {
            decode_svg(&buf, image_size)?
        } else {
            decode_image(&buf, image_size)?
        }));
    }
    if buf.contains(&0) {
        return Ok(Page::External(meta.len()));
    }
    if truncated
        && let Err(e) = std::str::from_utf8(&buf)
        && e.error_len().is_none()
    {
        buf.truncate(e.valid_up_to())
    }
    let text = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    let mut offsets = vec![0];
    offsets.extend(text.match_indices('\n').map(|(i, _)| (i + 1) as u32));
    Ok(Page::Source(Source {
        text: std::sync::Arc::new(text),
        offsets,
        truncated,
        mode,
    }))
}

pub fn reference(path: &Path, lines: Option<(usize, usize)>) -> String {
    let mut name = path.to_string_lossy().replace('\\', "/");
    if let Some((a, b)) = lines {
        name.push(':');
        name.push_str(&a.min(b).to_string());
        if a != b {
            name.push('-');
            name.push_str(&a.max(b).to_string())
        }
    }
    if name.chars().any(char::is_whitespace) {
        format!("@\"{}\"", name.replace('"', "\\\""))
    } else {
        format!("@{name}")
    }
}

pub fn create(root: &Path, parent: &Path, name: &str, directory: bool) -> Result<PathBuf> {
    let parent = checked_path(root, parent)?;
    let name = Path::new(name.trim());
    if name.as_os_str().is_empty()
        || name
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        bail!("Enter a relative name inside the folder")
    }
    let mut current = parent;
    let mut parts = name.components().peekable();
    while let Some(part) = parts.next() {
        current.push(part.as_os_str());
        if parts.peek().is_some() {
            match fs::create_dir(&current) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.into()),
            }
            current = checked_path(root, &current)?;
        }
    }
    if directory {
        fs::create_dir(&current)?
    } else {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&current)?;
    }
    Ok(current)
}
pub fn rename(root: &Path, path: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    if name.is_empty()
        || name.contains(['/', '\\'])
        || !matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
    {
        bail!("Enter a single file or folder name")
    }
    let root = fs::canonicalize(root)?;
    let original = checked_path(&root, path)?;
    if original == root {
        bail!("Choose a file or folder within the project")
    }
    let parent = checked_path(&root, path.parent().context("Missing parent")?)?;
    let source = parent.join(path.file_name().context("Missing file name")?);
    let target = parent.join(name);
    if source == target {
        return Ok(target);
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    ))]
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        &source,
        rustix::fs::CWD,
        &target,
        rustix::fs::RenameFlags::NOREPLACE,
    )?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &Path| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        };
        let (a, b) = (wide(&source), wide(&target));
        // MoveFileW fails if the destination exists.
        if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(a.as_ptr(), b.as_ptr()) }
            == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios",
        windows
    )))]
    {
        bail!("Atomic rename is unavailable on this platform")
    }
    Ok(target)
}
pub fn system_open(root: &Path, path: &Path, reveal: bool) -> Result<()> {
    let path = checked_path(root, path)?;
    open_in_system(&path, reveal)
}

pub(crate) fn open_in_system(path: &Path, reveal: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("/usr/bin/open");
        if reveal {
            c.arg("-R");
        }
        c.arg(path);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer.exe");
        if reveal {
            c.arg(format!("/select,{}", path.display()));
        } else {
            c.arg(path);
        }
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = crate::child_process::command("xdg-open");
        c.arg(if reveal {
            path.parent().unwrap_or(path)
        } else {
            path
        });
        c
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
