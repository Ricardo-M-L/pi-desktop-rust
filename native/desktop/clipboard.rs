use crate::{
    clipboard_html::{ClipboardImage, MAX_IMAGE_BYTES, meaningful_plain},
    conversation::Chat,
};
use anyhow::{Context, Result, bail, ensure};
use eframe::egui::{self, Event};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, SystemTime},
};

pub(crate) enum Payload {
    Files(Vec<PathBuf>),
    Encoded(ClipboardImage),
    ImageFile(PathBuf, image::ImageFormat),
    Bitmap(arboard::ImageData<'static>),
}

#[cfg(not(test))]
fn capture(_ctx: &egui::Context) -> Result<Option<Payload>> {
    #[cfg(feature = "qa-input")]
    if std::env::var_os("PI_DESKTOP_QA_PASTE_HTML").is_some() {
        let html = _ctx.data_mut(|m| m.remove_temp::<String>(egui::Id::new("qa-paste-html")));
        return Ok(html
            .as_deref()
            .map(crate::clipboard_html::extract_image)
            .transpose()?
            .flatten()
            .map(Payload::Encoded));
    }
    let mut board = arboard::Clipboard::new()?;
    if let Ok(paths) = board.get().file_list()
        && !paths.is_empty()
    {
        return Ok(Some(Payload::Files(paths)));
    }
    #[cfg(target_os = "macos")]
    if let Some(image) = crate::clipboard_mac::platform_image()? {
        return Ok(Some(Payload::Encoded(image)));
    }
    if let Ok(image) = board.get_image() {
        return Ok(Some(Payload::Bitmap(image)));
    }
    match board.get().html() {
        Ok(html) => Ok(crate::clipboard_html::extract_image(&html)?.map(Payload::Encoded)),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
type Fixture = std::sync::Arc<std::sync::Mutex<Option<Payload>>>;
#[cfg(test)]
pub(crate) fn fixture_payload(ctx: &egui::Context, payload: Payload) {
    let pending: Fixture = std::sync::Arc::new(std::sync::Mutex::new(Some(payload)));
    ctx.data_mut(|m| m.insert_temp(egui::Id::new("clipboard-test-source"), pending));
}
#[cfg(test)]
fn capture(ctx: &egui::Context) -> Result<Option<Payload>> {
    let source = ctx.data(|m| m.get_temp::<Fixture>(egui::Id::new("clipboard-test-source")));
    Ok(source.and_then(|p| p.lock().unwrap().take()))
}

pub(crate) const MAX_BITMAP_BYTES: usize = 128 * 1024 * 1024;
static ENCODING_BYTES: AtomicUsize = AtomicUsize::new(0);
struct Reservation(usize);
impl Reservation {
    fn acquire(bytes: usize) -> Result<Self> {
        ENCODING_BYTES
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                n.checked_add(bytes)
                    .filter(|&size| size <= MAX_BITMAP_BYTES)
            })
            .map_err(|_| {
                anyhow::anyhow!("Clipboard images exceed the 128 MiB pixel memory limit")
            })?;
        Ok(Self(bytes))
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        ENCODING_BYTES.fetch_sub(self.0, Ordering::Relaxed);
    }
}

struct BoundedFile<'a> {
    file: &'a mut fs::File,
    remaining: usize,
}
impl Write for BoundedFile<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(io::Error::other("Clipboard image exceeds 8 MiB"));
        }
        let count = self.file.write(bytes)?;
        self.remaining -= count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

pub(crate) struct Pending {
    path: PathBuf,
    done: Receiver<Result<()>>,
}

impl Pending {
    #[cfg(test)]
    pub(crate) fn fixture(path: PathBuf) -> (Self, mpsc::Sender<Result<()>>) {
        let (tx, done) = mpsc::channel();
        (Self { path, done }, tx)
    }

    pub(crate) fn ready_path(&self) -> Result<Option<&Path>> {
        match self.done.try_recv() {
            Ok(result) => result.map(|_| Some(self.path.as_path())),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => bail!("Clipboard encoder stopped"),
        }
    }
}

/// A copied file is a file attachment in chat. The terminal's image paste
/// stages the first supported image in the file list, just like a bitmap.
pub(crate) fn terminal_image(
    ctx: &egui::Context,
    desktop: &Path,
    has_text: bool,
) -> Result<Option<Pending>> {
    let payload = match capture(ctx) {
        Ok(payload) => payload,
        // Winit may already hold the text even if the clipboard owner disappeared.
        Err(_) if has_text => return Ok(None),
        Err(error) => return Err(error),
    };
    let payload = match payload {
        Some(Payload::Files(paths)) => paths.into_iter().find_map(|path| {
            let format = image::ImageFormat::from_path(&path).ok()?;
            matches!(
                format,
                image::ImageFormat::Png
                    | image::ImageFormat::Jpeg
                    | image::ImageFormat::Gif
                    | image::ImageFormat::WebP
                    | image::ImageFormat::Bmp
            )
            .then_some(Payload::ImageFile(path, format))
        }),
        other => other,
    };
    payload
        .map(|image| stage_image(&desktop.join("clipboard-images"), image, ctx))
        .transpose()
}

fn stage_image(directory: &Path, payload: Payload, ctx: &egui::Context) -> Result<Pending> {
    let (suffix, bytes) = match &payload {
        Payload::Encoded(image) => {
            ensure!(
                !image.bytes.is_empty() && image.bytes.len() <= MAX_IMAGE_BYTES,
                "Clipboard image must be between 1 byte and 8 MiB"
            );
            let format = image::guess_format(&image.bytes)?;
            ensure!(
                format.to_mime_type() == image.mime
                    && matches!(
                        (image.mime, image.extension),
                        ("image/png", "png")
                            | ("image/jpeg", "jpg")
                            | ("image/webp", "webp")
                            | ("image/gif", "gif")
                            | ("image/bmp", "bmp")
                    ),
                "Invalid clipboard image format"
            );
            (image.extension, image.bytes.len())
        }
        Payload::Bitmap(image) => {
            let size = image
                .width
                .checked_mul(image.height)
                .and_then(|n| n.checked_mul(4));
            ensure!(
                size == Some(image.bytes.len())
                    && !image.bytes.is_empty()
                    && u32::try_from(image.width).is_ok()
                    && u32::try_from(image.height).is_ok(),
                "Invalid clipboard bitmap dimensions"
            );
            ("png", image.bytes.len())
        }
        Payload::ImageFile(_, format) => (format.extensions_str()[0], 8192),
        Payload::Files(_) => bail!("Expected a clipboard image"),
    };
    let reservation = Reservation::acquire(bytes)?;
    let path = directory.join(format!("pi-clipboard-{}.{}", uuid::Uuid::new_v4(), suffix));
    schedule_image(path, ctx, move |target| {
        let _reservation = reservation;
        write_image(target, payload)
    })
}

fn schedule_image(path: PathBuf, ctx: &egui::Context, write: impl FnOnce(&Path) -> Result<()> + Send + 'static) -> Result<Pending> {
    let target = path.clone();
    let ctx = ctx.clone();
    let (tx, done) = mpsc::channel();
    std::thread::Builder::new().name("pi-image-attachment".into()).spawn(move || {
        let _ = tx.send(write(&target));
        ctx.request_repaint();
    })?;
    Ok(Pending { path, done })
}

impl Chat {
    pub(crate) fn attach_browser_annotations(&mut self, mut export: crate::browser::annotations::Export,
        desktop: &Path, ctx: &egui::Context) -> Result<()> {
        let path = desktop.join("clipboard-images").join(format!("pi-clipboard-browser-annotations-{}.png",uuid::Uuid::new_v4()));
        let text = std::mem::take(&mut export.text);
        let pending = schedule_image(path.clone(),ctx,move |target| {
            let image = export.image()?;
            let (w,h) = image.dimensions();
            write_image_with_compression(target, Payload::Bitmap(arboard::ImageData {
                width: w as usize, height: h as usize, bytes: image.into_raw().into(),
            }), CompressionType::Default, FilterType::Sub)
        })?;
        self.pending_images.push(pending);
        self.attachments.push(path);
        if !self.draft.is_empty() { self.draft.push_str("\n\n"); }
        self.draft.push_str(&text);
        Ok(())
    }
}

fn write_image(target: &Path, payload: Payload) -> Result<()> {
    write_image_with_compression(target, payload, CompressionType::Fast, FilterType::NoFilter)
}

fn write_image_with_compression(target: &Path, payload: Payload, compression: CompressionType, filter: FilterType) -> Result<()> {
    let directory = target
        .parent()
        .context("Missing clipboard image directory")?;
    fs::create_dir_all(directory)?;
    let mut tmp = tempfile::NamedTempFile::new_in(directory)?;
    match payload {
        Payload::Encoded(image) => tmp.write_all(&image.bytes)?,
        Payload::Bitmap(image) => {
            let writer = BoundedFile {
                file: tmp.as_file_mut(),
                remaining: MAX_IMAGE_BYTES,
            };
            PngEncoder::new_with_quality(writer, compression, filter)
                .write_image(
                    &image.bytes,
                    image.width as u32,
                    image.height as u32,
                    ExtendedColorType::Rgba8,
                )?;
        }
        Payload::ImageFile(source, expected) => {
            ensure!(source.is_file(), "Clipboard image is not a regular file");
            let file = fs::File::open(source)?;
            let metadata = file.metadata()?;
            ensure!(
                metadata.is_file() && (1..=MAX_IMAGE_BYTES as u64).contains(&metadata.len()),
                "Clipboard image must be a regular file between 1 byte and 8 MiB"
            );
            let mut source = io::BufReader::with_capacity(8192, file);
            ensure!(
                image::guess_format(source.fill_buf()?)? == expected,
                "Invalid clipboard image format"
            );
            io::copy(
                &mut source,
                &mut BoundedFile {
                    file: tmp.as_file_mut(),
                    remaining: MAX_IMAGE_BYTES,
                },
            )?;
        }
        Payload::Files(_) => bail!("Expected a clipboard image"),
    }
    tmp.persist_noclobber(target)?;
    Ok(())
}

impl Chat {
    pub(crate) fn finish_pastes(&mut self, wait: bool) -> Result<()> {
        let mut error = None;
        let mut i = 0;
        while i < self.pending_images.len() {
            let p = &self.pending_images[i];
            // An undo can reinsert a chip while its image is still encoding.
            let attached = self.attachments.contains(&p.path);
            let result = if wait && attached {
                p.done
                    .recv()
                    .context("Clipboard encoder stopped")
                    .and_then(|r| r)
            } else {
                match p.done.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => {
                        i += 1;
                        continue;
                    }
                    Err(TryRecvError::Disconnected) => {
                        Err(anyhow::anyhow!("Clipboard encoder stopped"))
                    }
                }
            };
            let p = self.pending_images.swap_remove(i);
            if attached && let Err(e) = result {
                error = Some(e.context(format!("Could not save {}", p.path.display())));
            }
        }
        error.map_or(Ok(()), Err)
    }
}

pub(crate) fn prune(desktop: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(desktop.join("clipboard-images")) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("pi-clipboard-") {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if (meta.is_file() || meta.is_symlink())
            && meta
                .modified()
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age > Duration::from_secs(7 * 86400))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(crate) fn paste(ctx: &egui::Context, editor: egui::Id, chat: &mut Chat, desktop: &Path) {
    if !ctx.memory(|m| m.has_focus(editor)) {
        return;
    }
    let events = ctx.input(|input| {
        input
            .events
            .iter()
            .enumerate()
            .filter_map(|(index, event)| {
                if let Event::Paste(text) = event {
                    Some((index, meaningful_plain(text)))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    });
    if events.is_empty() {
        chat.inline.insert_events(ctx, Vec::new());
        return;
    }
    let frame = ctx.cumulative_frame_nr();
    let key = editor.with("rich-paste-frame");
    if ctx.data(|m| m.get_temp::<u64>(key)) == Some(frame) {
        return;
    }
    ctx.data_mut(|m| m.insert_temp(key, frame));
    let mut insertions = Vec::new();
    for (index, plain) in events {
        let result = capture(ctx).and_then(|payload| match payload {
            None => Ok(Vec::new()),
            Some(Payload::Files(files)) => Ok(files),
            Some(image) => {
                let pending = stage_image(&desktop.join("clipboard-images"), image, ctx)?;
                let files = vec![pending.path.clone()];
                chat.pending_images.push(pending);
                Ok(files)
            }
        });
        match result {
            Ok(files) if !files.is_empty() => insertions.push((index, files, plain)),
            Err(e) => chat.error = format!("{e:#}"),
            _ => {}
        }
    }
    chat.inline.insert_events(ctx, insertions);
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn bitmap_keeps_exact_pixels_and_failed_writes_leave_no_partial_image() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("clipboard-images/fixture.png");
        let pixels = vec![2, 17, 49, 255, 96, 212, 7, 128];
        let payload = || {
            Payload::Bitmap(arboard::ImageData {
                width: 2,
                height: 1,
                bytes: Cow::Owned(pixels.clone()),
            })
        };
        write_image(&target, payload()).unwrap();
        let image = image::open(&target).unwrap().into_rgba8();
        assert_eq!(image.as_raw(), &pixels);
        assert!(write_image(&target, payload()).is_err());
        assert_eq!(fs::read_dir(target.parent().unwrap()).unwrap().count(), 1);
        let mut other = tempfile::tempfile().unwrap();
        let mut writer = BoundedFile {
            file: &mut other,
            remaining: 2,
        };
        writer.write_all(&[1, 2]).unwrap();
        assert!(writer.write_all(&[3]).is_err());
        assert_eq!(other.metadata().unwrap().len(), 2);
    }

    #[test]
    fn terminal_paste_copies_only_the_first_supported_image_and_rejects_mismatched_or_large_files()
    {
        let home = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let source = home.path().join("source.png");
        let second = home.path().join("second.gif");
        let plain = home.path().join("note.txt");
        fs::write(&plain, "ordinary text").unwrap();
        fixture_payload(&ctx, Payload::Files(vec![plain.clone()]));
        assert!(terminal_image(&ctx, home.path(), true).unwrap().is_none());
        image::RgbaImage::new(2, 2).save(&source).unwrap();
        let capture = || {
            fixture_payload(
                &ctx,
                Payload::Files(vec![plain.clone(), source.clone(), second.clone()]),
            );
            let pending = terminal_image(&ctx, home.path(), false).unwrap().unwrap();
            (
                pending.done.recv_timeout(Duration::from_secs(2)).unwrap(),
                pending.path,
            )
        };
        let (written, path) = capture();
        written.unwrap();
        assert_eq!(fs::read(&path).unwrap(), fs::read(&source).unwrap());
        fs::write(&source, b"plain text pretending to be an image").unwrap();
        let (bad, path) = capture();
        assert!(bad.is_err() && !path.exists());
        fs::File::create(&source)
            .unwrap()
            .set_len(MAX_IMAGE_BYTES as u64 + 1)
            .unwrap();
        let (large, path) = capture();
        assert!(large.is_err() && !path.exists());
    }

    #[test]
    fn prune_keeps_new_images_unrelated_files_and_symlink_targets() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("clipboard-images");
        fs::create_dir(&dir).unwrap();
        let now = SystemTime::now();
        let stale = now - Duration::from_secs(8 * 86400);
        for (name, modified) in [
            ("pi-clipboard-old.png", stale),
            ("pi-clipboard-new.png", now),
            ("original.png", stale),
        ] {
            let handle = fs::File::create(dir.join(name)).unwrap();
            handle.set_modified(modified).unwrap();
        }
        #[cfg(unix)]
        {
            let outside = temp.path().join("original");
            fs::write(&outside, "unchanged").unwrap();
            std::os::unix::fs::symlink(&outside, dir.join("pi-clipboard-link")).unwrap();
            prune(temp.path(), now + Duration::from_secs(8 * 86400));
            assert_eq!(fs::read_to_string(outside).unwrap(), "unchanged");
            fs::File::create(dir.join("pi-clipboard-new.png"))
                .unwrap()
                .set_modified(now)
                .unwrap();
        }
        prune(temp.path(), now);
        assert!(!dir.join("pi-clipboard-old.png").exists());
        assert!(dir.join("pi-clipboard-new.png").is_file());
        assert!(dir.join("original.png").is_file());
    }
}
