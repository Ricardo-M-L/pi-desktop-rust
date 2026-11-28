use anyhow::{Context, Result, ensure};
use base64::Engine;
use eframe::egui::{self, Id, TextureHandle, Ui};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::{
    borrow::Cow,
    collections::{HashSet, VecDeque},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
};

const MAX_ENCODED: usize = 28 * 1024 * 1024;
const CACHE_BYTES: usize = 24 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Hash)]
pub struct Record {
    pub at: u64,
    pub len: u64,
}
#[derive(Clone, Debug)]
enum Data {
    Stored { record: Record, index: usize },
    Live { serial: u64, base64: Arc<str> },
    Missing,
}
#[derive(Clone, Debug)]
pub struct MessageImage {
    pub mime: String,
    source: Data,
}
impl MessageImage {
    pub fn new(block: &Value, index: usize, record: Option<Record>) -> Self {
        let mime = block["mimeType"].as_str().unwrap_or("image").to_owned();
        let source = if let Some(record) = record {
            Data::Stored { record, index }
        } else if let Some(s) = block["data"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= MAX_ENCODED)
        {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            Data::Live {
                serial: NEXT.fetch_add(1, Ordering::Relaxed),
                base64: s.into(),
            }
        } else {
            Data::Missing
        };
        Self { mime, source }
    }
    fn key(&self, file: Option<&Path>, entry: &str) -> Id {
        match self.source {
            Data::Stored { record, index } => {
                Id::new(("image-on-disk", file, entry, record, index))
            }
            Data::Live { serial, .. } => Id::new(("live-image", serial)),
            Data::Missing => Id::new(("unavailable-image", entry)),
        }
    }
    pub fn pixels(&self, file: Option<&Path>, entry: &str) -> Result<egui::ColorImage> {
        let decode = |s: &str| -> Result<_> {
            ensure!(
                s.len() <= MAX_ENCODED,
                "Image attachment exceeds preview size"
            );
            let data = base64::engine::general_purpose::STANDARD.decode(s)?;
            if self.mime == "image/svg+xml" {
                crate::files::decode_svg(&data, 1024)
            } else {
                crate::files::decode_image(&data, 1024)
            }
        };
        match &self.source {
            Data::Live { base64, .. } => decode(base64),
            Data::Missing => anyhow::bail!("Image data is unavailable"),
            Data::Stored { record, index } => {
                let mut file = File::open(file.context("Session file is unavailable")?)?;
                file.seek(SeekFrom::Start(record.at))?;
                ensure!(
                    record.len <= 96 * 1024 * 1024,
                    "Session entry exceeds image preview size"
                );
                let mut bytes = Vec::with_capacity(record.len as usize);
                file.take(record.len).read_to_end(&mut bytes)?;
                #[derive(Deserialize)]
                struct Message<'a> {
                    #[serde(borrow, default)]
                    content: Vec<&'a RawValue>,
                }
                #[derive(Deserialize)]
                struct Entry<'a> {
                    #[serde(borrow)]
                    id: Option<Cow<'a, str>>,
                    #[serde(borrow)]
                    message: Option<Message<'a>>,
                    #[serde(borrow, default)]
                    content: Vec<&'a RawValue>,
                }
                #[derive(Deserialize)]
                struct Block<'a> {
                    #[serde(borrow)]
                    data: Cow<'a, str>,
                }
                let parsed: Entry = serde_json::from_slice(&bytes)?;
                if !entry.starts_with("desktop-legacy/") {
                    ensure!(
                        parsed.id.as_deref() == Some(entry),
                        "Session entry changed; reopen the session"
                    )
                }
                let content = parsed.message.map_or(parsed.content, |m| m.content);
                let block = content.get(*index).context("Image block is unavailable")?;
                let image: Block = serde_json::from_str(block.get())?;
                decode(&image.data)
            }
        }
    }
}
enum Thumbnail {
    Ready(TextureHandle),
    Error(String),
}
struct Cached {
    key: Id,
    image: Thumbnail,
    bytes: usize,
}
struct Request {
    key: Id,
    image: MessageImage,
    file: Option<PathBuf>,
    entry: String,
}
struct Worker {
    tx: SyncSender<Request>,
    rx: Receiver<(Id, Result<egui::ColorImage>)>,
}
impl Worker {
    fn new(ctx: &egui::Context) -> Self {
        let (tx, requests) = mpsc::sync_channel::<Request>(6);
        let (done, rx) = mpsc::sync_channel(2);
        let wake = ctx.clone();
        std::thread::spawn(move || {
            for req in requests {
                let res = req.image.pixels(req.file.as_deref(), &req.entry);
                if done.send((req.key, res)).is_err() {
                    break;
                }
                wake.request_repaint();
            }
        });
        Self { tx, rx }
    }
}
#[derive(Default)]
pub struct Gallery {
    cache: VecDeque<Cached>,
    pending: HashSet<Id>,
    worker: Option<Worker>,
    bytes: usize,
    expanded: Option<TextureHandle>,
    zoom: f32,
}
impl Gallery {
    pub fn is_open(&self) -> bool {
        self.expanded.is_some()
    }
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.worker else { return };
        for (key, result) in worker.rx.try_iter() {
            self.pending.remove(&key);
            let (image, bytes) = match result {
                Ok(pixels) => {
                    let bytes = pixels.pixels.len() * 4;
                    (
                        Thumbnail::Ready(ctx.load_texture(
                            "session-image",
                            pixels,
                            egui::TextureOptions::LINEAR,
                        )),
                        bytes,
                    )
                }
                Err(e) => (Thumbnail::Error(e.to_string()), 0),
            };
            self.bytes += bytes;
            self.cache.push_back(Cached { key, image, bytes });
            while self.bytes > CACHE_BYTES || self.cache.len() > 32 {
                if let Some(old) = self.cache.pop_front() {
                    self.bytes -= old.bytes;
                }
            }
        }
    }
    pub fn thumbnail(
        &mut self,
        ui: &mut Ui,
        file: Option<&Path>,
        entry: &str,
        image: &MessageImage,
    ) {
        let key = image.key(file, entry);
        if let Some(i) = self.cache.iter().position(|c| c.key == key) {
            let stored = self.cache.remove(i).unwrap();
            match &stored.image {
                Thumbnail::Ready(texture) => {
                    let size = texture.size_vec2();
                    let scale = (ui.available_width().min(300.) / size.x)
                        .min(180. / size.y)
                        .clamp(0.01, 1.);
                    if ui
                        .add(
                            egui::Image::new((texture.id(), size * scale))
                                .sense(egui::Sense::click()),
                        )
                        .clicked()
                    {
                        self.expanded = Some(texture.clone());
                        self.zoom = 1.;
                    }
                }
                Thumbnail::Error(s) => {
                    ui.weak(&image.mime).on_hover_text(s);
                }
            }
            self.cache.push_back(stored);
            return;
        }
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().min(180.), 92.),
            egui::Sense::hover(),
        );
        if !ui.is_rect_visible(rect) {
            return;
        }
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            &image.mime,
            egui::FontId::proportional(12.),
            ui.visuals().weak_text_color(),
        );
        if !self.pending.contains(&key) {
            let worker = self.worker.get_or_insert_with(|| Worker::new(ui.ctx()));
            let request = Request {
                key,
                image: image.clone(),
                file: file.map(Path::to_owned),
                entry: entry.to_owned(),
            };
            if worker.tx.try_send(request).is_ok() {
                self.pending.insert(key);
            }
        }
    }
    pub fn dialog(&mut self, ctx: &egui::Context, lang: crate::app::Lang) {
        let Some(texture) = &self.expanded else {
            return;
        };
        let mut open = true;
        egui::Window::new(lang.t("Image", "图片", "Изображение"))
            .id(Id::new("image-lightbox"))
            .open(&mut open)
            .default_size(egui::vec2(640., 480.))
            .show(ctx, |ui| {
                ui.add(
                    egui::Slider::new(&mut self.zoom, 0.25..=3.0)
                        .logarithmic(true)
                        .suffix("×"),
                );
                egui::ScrollArea::both().show(ui, |ui| {
                    ui.image((texture.id(), texture.size_vec2() * self.zoom));
                });
            });
        if !open {
            self.expanded = None;
        }
    }
}
