use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, TextureHandle};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant, SystemTime},
};

const MAX_IMAGE: usize = 12 * 1024 * 1024;
const MAX_TEXT: usize = 2 * 1024 * 1024;
const WATCH: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Format {
    Text,
    Image,
    Svg,
    Mermaid,
}
#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    File(&'a str),
    Inline(&'a str),
}
#[derive(Clone)]
pub(super) struct Bitmap {
    pub texture: TextureHandle,
    pub natural: egui::Vec2,
}
#[derive(Clone)]
pub(super) enum Display {
    Text(Arc<String>),
    Image(Bitmap),
    Error(String),
}
enum Loaded {
    Text(String),
    Image(egui::ColorImage),
    Unchanged,
}
#[derive(PartialEq, Eq, Clone)]
struct Stamp {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
    #[cfg(unix)]
    inode: u64,
}
impl Stamp {
    fn from(path: PathBuf, meta: &fs::Metadata) -> Self {
        Self {
            path,
            modified: meta.modified().ok(),
            size: meta.len(),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(meta),
        }
    }
}
type Reply = Result<(Option<Stamp>, Loaded)>;
struct Item {
    display: Option<Display>,
    loading: Option<Receiver<Reply>>,
    stamp: Option<Stamp>,
    next: Instant,
    used: u64,
}
impl Item {
    fn memory(&self) -> usize {
        match self.display.as_ref() {
            Some(Display::Image(t)) => t.texture.byte_size(),
            Some(Display::Text(s)) => s.len(),
            _ => 0,
        }
    }
}
#[derive(Default)]
pub(super) struct Assets {
    items: HashMap<egui::Id, Item>,
}
impl Assets {
    pub fn file(&self, key: egui::Id) -> Option<&Path> {
        self.items
            .get(&key)?
            .stamp
            .as_ref()
            .map(|stamp| stamp.path.as_path())
    }
    pub fn load(
        &mut self,
        ui: &egui::Ui,
        key: egui::Id,
        source: Source<'_>,
        format: Format,
        root: &Path,
        watch: bool,
    ) -> Option<Display> {
        let frame = ui.ctx().cumulative_frame_nr();
        let now = Instant::now();
        let pending = self.items.values().filter(|c| c.loading.is_some()).count();
        let item = self.items.entry(key).or_insert_with(|| Item {
            display: None,
            loading: None,
            stamp: None,
            next: now,
            used: frame,
        });
        item.used = frame;
        if let Some(rx) = &item.loading {
            let reply = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Canvas reader stopped")))
                }
            };
            if let Some(reply) = reply {
                item.loading = None;
                item.next = now + WATCH;
                match reply {
                    Ok((stamp, loaded)) => {
                        item.stamp = stamp;
                        match loaded {
                            Loaded::Text(s) => item.display = Some(Display::Text(Arc::new(s))),
                            Loaded::Image(p) => {
                                let natural = p.source_size;
                                let texture = ui.ctx().load_texture(
                                    format!("canvas-{key:?}"),
                                    p,
                                    egui::TextureOptions::LINEAR,
                                );
                                item.display = Some(Display::Image(Bitmap { texture, natural }));
                            }
                            Loaded::Unchanged => {}
                        }
                    }
                    Err(e) => {
                        item.stamp = None;
                        item.display = Some(Display::Error(e.to_string()));
                    }
                }
            }
        }
        let watching = watch && matches!(source, Source::File(_));
        if item.loading.is_none()
            && (item.display.is_none() || watching && now >= item.next)
            && pending < 3
        {
            let stamp = item.stamp.clone();
            let file = matches!(source, Source::File(_));
            let raw = match source {
                Source::File(s) | Source::Inline(s) => s.to_owned(),
            };
            let root = root.to_owned();
            let ctx = ui.ctx().clone();
            let (tx, rx) = std::sync::mpsc::channel();
            match std::thread::Builder::new()
                .name("pi-canvas-asset".into())
                .spawn(move || {
                    let result = if file {
                        read(&raw, &root, format, stamp)
                    } else {
                        inline(&raw, format).map(|v| (None, v))
                    };
                    let _ = tx.send(result);
                    ctx.request_repaint();
                }) {
                Ok(_) => item.loading = Some(rx),
                Err(e) => {
                    item.display = Some(Display::Error(e.to_string()));
                    item.next = now + WATCH;
                }
            }
        }
        if watching && item.loading.is_none() {
            ui.ctx()
                .request_repaint_after(item.next.saturating_duration_since(now));
        }
        let result = item.display.clone();
        let mut size = self.items.values().map(Item::memory).sum::<usize>();
        while self.items.len() > 24 || size > 32 * 1024 * 1024 {
            let id = self
                .items
                .iter()
                .filter(|(id, v)| **id != key && v.loading.is_none())
                .min_by_key(|(_, v)| v.used)
                .map(|(k, _)| *k);
            let Some(id) = id else { break };
            size = size.saturating_sub(self.items.remove(&id).unwrap().memory());
        }
        result
    }
}

fn resolve(raw: &str, root: &Path) -> Result<PathBuf> {
    let input = Path::new(raw);
    let root = fs::canonicalize(root)?;
    let path = if input.is_absolute() {
        input.to_owned()
    } else {
        root.join(input)
    };
    let tmp = std::env::temp_dir();
    let pi = dirs::home_dir().map(|p| p.join(".pi"));
    let allowed = |p: &Path| {
        p.starts_with(&root)
            || input.is_absolute()
                && (tmp.canonicalize().is_ok_and(|r| p.starts_with(r))
                    || pi
                        .as_ref()
                        .and_then(|v| v.canonicalize().ok())
                        .is_some_and(|r| p.starts_with(r)))
    };
    #[cfg(windows)]
    if raw.starts_with(r"\\") && !path.starts_with(&root) {
        bail!("Canvas file is outside the workspace");
    }
    let real = path.canonicalize().context("Canvas file not found")?;
    ensure!(
        allowed(&real),
        "Canvas file is outside the permitted directories"
    );
    Ok(real)
}
fn read(raw: &str, root: &Path, format: Format, old: Option<Stamp>) -> Reply {
    let real = resolve(raw, root)?;
    let file = fs::File::open(&real)?;
    let meta = file.metadata()?;
    let max = if matches!(format, Format::Text | Format::Mermaid) {
        MAX_TEXT
    } else {
        MAX_IMAGE
    };
    ensure!(
        meta.is_file() && meta.len() <= max as u64,
        "Canvas file is too large or is not a regular file"
    );
    let stamp = Stamp::from(real.clone(), &meta);
    if old.as_ref() == Some(&stamp) {
        return Ok((Some(stamp), Loaded::Unchanged));
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take((max + 1) as u64).read_to_end(&mut data)?;
    ensure!(data.len() <= max, "Canvas file exceeds size limit");
    let svg = real
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("svg"));
    let got = if format == Format::Mermaid {
        mermaid(std::str::from_utf8(&data)?)?
    } else if format == Format::Text {
        Loaded::Text(String::from_utf8_lossy(&data).into_owned())
    } else {
        pixels(&data, format == Format::Svg || svg)?
    };
    Ok((Some(stamp), got))
}
fn pixels(bytes: &[u8], svg: bool) -> Result<Loaded> {
    Ok(Loaded::Image(if svg {
        crate::files::decode_svg(bytes, 1536)?
    } else {
        crate::files::decode_image(bytes, 1536)?
    }))
}
fn inline(s: &str, format: Format) -> Result<Loaded> {
    if format == Format::Mermaid {
        return mermaid(s);
    }
    if format == Format::Svg {
        return pixels(s.as_bytes(), true);
    }
    if format == Format::Text {
        return Ok(Loaded::Text(s.into()));
    }
    let (bytes, svg) = inline_image(s)?;
    pixels(&bytes, svg)
}
fn inline_image(s: &str) -> Result<(Vec<u8>, bool)> {
    let (header, data) = s
        .split_once(',')
        .context("Canvas image has no embedded data")?;
    ensure!(
        header.starts_with("data:image/") && header.ends_with(";base64"),
        "Unsupported canvas image source"
    );
    if data.len() > MAX_IMAGE.div_ceil(3) * 4 {
        bail!("Canvas image exceeds 12 MiB");
    }
    let bytes = STANDARD.decode(data)?;
    ensure!(bytes.len() <= MAX_IMAGE, "Canvas image exceeds 12 MiB");
    Ok((bytes, header.starts_with("data:image/svg+xml;")))
}

pub(super) fn export_image(source: Source<'_>, root: &Path, to: &Path) -> Result<()> {
    use std::io::Write;
    let parent = to.parent().context("Missing image export directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    match source {
        Source::File(path) => {
            let file = fs::File::open(resolve(path, root)?)?;
            let meta = file.metadata()?;
            ensure!(
                meta.is_file() && meta.len() <= MAX_IMAGE as u64,
                "Canvas image is too large"
            );
            let n = std::io::copy(&mut file.take((MAX_IMAGE + 1) as u64), temp.as_file_mut())?;
            ensure!(
                n <= MAX_IMAGE as u64,
                "Canvas image exceeds the export limit"
            );
        }
        Source::Inline(s) => temp.write_all(&inline_image(s)?.0)?,
    }
    temp.as_file().sync_all()?;
    temp.persist(to)?;
    Ok(())
}

fn mermaid(s: &str) -> Result<Loaded> {
    ensure!(
        s.len() <= MAX_TEXT,
        "Diagram exceeds the canvas source limit"
    );
    let svg = mermaid_svg::render(s)?;
    pixels(svg.as_bytes(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_cache_detects_replacements_and_never_escapes_the_project_by_relative_path() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("repo");
        std::fs::create_dir(&project).unwrap();
        let path = project.join("status.md");
        std::fs::write(&path, "first").unwrap();
        let (stamp, loaded) = read("status.md", &project, Format::Text, None).unwrap();
        assert!(matches!(loaded,Loaded::Text(ref s) if s=="first"));
        assert!(matches!(
            read("status.md", &project, Format::Text, stamp.clone())
                .unwrap()
                .1,
            Loaded::Unchanged
        ));
        std::fs::write(&path, "second report").unwrap();
        assert!(
            matches!(read("status.md",&project,Format::Text,stamp).unwrap().1,Loaded::Text(ref s) if s=="second report")
        );
        std::fs::write(temp.path().join("private.md"), "outside").unwrap();
        assert!(read("../private.md", &project, Format::Text, None).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path().join("private.md"), project.join("link.md"))
                .unwrap();
            assert!(read("link.md", &project, Format::Text, None).is_err());
        }
    }
    #[test]
    fn mermaid_flowchart_and_sequence_render_to_actual_distinct_pixels() {
        for s in [
            "flowchart LR\n A[Start] --> B[End]",
            "sequenceDiagram\n Alice->>Bob: Hello",
        ] {
            let Loaded::Image(img) = mermaid(s).unwrap() else {
                panic!("Expected diagram pixels")
            };
            assert!(img.width() > 40 && img.height() > 16);
            assert!(img.pixels.iter().any(|c| *c != img.pixels[0]));
        }
        assert!(mermaid("invalid diagram text").is_err());
    }
}
