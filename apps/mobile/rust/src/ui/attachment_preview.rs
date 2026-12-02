use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui;
use serde_json::Value;
use std::sync::Arc;
use std::{borrow::Cow, io::Cursor, sync::LazyLock};

static PATHS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"(?:"[^"\n]*pi-clipboard-[^"\n]*"|[^\s"]*pi-clipboard-[^\s"]+)"#).unwrap()
});

pub(super) fn split(text: &str) -> (Cow<'_, str>, Vec<&str>) {
    if !text.contains("pi-clipboard-") {
        return (Cow::Borrowed(text), Vec::new());
    }
    let paths = PATHS
        .find_iter(text)
        .map(|m| m.as_str().trim_matches('"'))
        .collect();
    let cleaned = PATHS.replace_all(text, "");
    static TRAILING: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[ \t]+\n").unwrap());
    let cleaned = TRAILING.replace_all(&cleaned, "\n");
    (Cow::Owned(cleaned.trim().to_owned()), paths)
}
pub(super) fn label(path: &str) -> Cow<'_, str> {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let Some(base) = file.strip_prefix("pi-clipboard-") else {
        return file.into();
    };
    if let Some((id, extension)) = base.rsplit_once('.')
        && id.len() == 36
        && !extension.is_empty()
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return format!("image.{extension}").into();
    }
    if let Some((id, name)) = base.split_once('-')
        && id.len() == 8
        && id.bytes().all(|b| b.is_ascii_hexdigit())
        && !name.is_empty()
    {
        return name.into();
    }
    base.into()
}

pub(super) enum Body {
    Text(String, bool),
    Image(egui::ColorImage),
    File,
}
pub(super) struct Data {
    mime: String,
    bytes: usize,
    body: Body,
}
pub(crate) fn raster(bytes: &[u8], edge: u32) -> Result<egui::ColorImage> {
    let probe = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let (w, h) = probe.into_dimensions()?;
    ensure!(
        u64::from(w) * u64::from(h) <= 32_000_000,
        "Image exceeds 32 megapixels"
    );
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(80 * 1024 * 1024);
    reader.limits(limits);
    let pic = reader.decode()?;
    let preview = if pic.width() > edge || pic.height() > edge {
        pic.thumbnail(edge, edge)
    } else {
        pic
    };
    let rgba = preview.into_rgba8();
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}
pub(super) fn decode(v: &Value, edge: u32) -> Result<Data> {
    let mime = v["mime"]
        .as_str()
        .context("Missing attachment type")?
        .to_owned();
    let encoded = v["data"].as_str().context("Missing attachment bytes")?;
    const LIMIT: usize = 10 * 1024 * 1024;
    ensure!(
        encoded.len() <= LIMIT.div_ceil(3) * 4,
        "Attachment exceeds 10 MiB"
    );
    let bytes = STANDARD.decode(encoded)?;
    ensure!(bytes.len() <= LIMIT, "Attachment exceeds 10 MiB");
    let size = bytes.len();
    let body = if mime.starts_with("image/") {
        Body::Image(raster(&bytes, edge)?)
    } else if mime.starts_with("text/")
        || (!bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok())
    {
        let end = size.min(65536);
        Body::Text(
            String::from_utf8_lossy(&bytes[..end]).into_owned(),
            end < size,
        )
    } else {
        Body::File
    };
    Ok(Data {
        mime,
        bytes: size,
        body,
    })
}
#[derive(Default)]
pub(super) struct Decoder {
    // Opening another file while a decode is in flight leaves only the newest preview queued.
    busy: Option<std::sync::mpsc::Receiver<()>>,
}
pub(super) struct Preview {
    edge: u32,
    queued: Option<Arc<Value>>,
    decoded: Option<std::sync::mpsc::Receiver<Result<Data, String>>>,
    pub path: String,
    data: Option<Result<Data, String>>,
    pub(super) texture: Option<egui::TextureHandle>,
    zoom: bool,
}
impl Preview {
    pub fn new(path: &str) -> Self {
        Self {
            path: path.into(),
            queued: None,
            edge: 2048,
            decoded: None,
            data: None,
            texture: None,
            zoom: false,
        }
    }
    pub fn thumbnail(path: &str) -> Self {
        Self {
            edge: 192,
            ..Self::new(path)
        }
    }
    pub fn reset_zoom(&mut self) {
        self.zoom = false;
    }
    pub fn finished(&self) -> bool {
        self.data.is_some()
    }
    pub fn receive(&mut self, result: Result<Arc<Value>, String>) {
        match result {
            Ok(value) => self.queued = Some(value),
            Err(message) => self.data = Some(Err(message)),
        }
    }
    pub fn advance(&mut self, ctx: &egui::Context, worker: &mut Decoder) {
        use std::sync::mpsc::{TryRecvError, channel};
        if let Some(rx) = &self.decoded {
            let result = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("Attachment decoder stopped".into()),
                Ok(result) => result,
            };
            self.decoded = None;
            self.data = Some(result.map(|mut data| {
                if matches!(data.body, Body::Image(_))
                    && let Body::Image(image) = std::mem::replace(&mut data.body, Body::File)
                {
                    self.texture =
                        Some(ctx.load_texture(&self.path, image, egui::TextureOptions::LINEAR));
                }
                data
            }));
        }
        if self.queued.is_none()
            || worker
                .busy
                .as_ref()
                .is_some_and(|rx| matches!(rx.try_recv(), Err(TryRecvError::Empty)))
        {
            return;
        }
        let value = self.queued.take().unwrap();
        let (result, rx) = channel();
        let (done, busy) = channel();
        let repaint = ctx.clone();
        let edge = self.edge;
        match std::thread::Builder::new()
            .name("pi-preview".into())
            .spawn(move || {
                let _ = result.send(decode(&value, edge).map_err(|e| e.to_string()));
                let _ = done.send(());
                repaint.request_repaint();
            }) {
            Ok(_) => {
                worker.busy = Some(busy);
                self.decoded = Some(rx);
            }
            Err(e) => self.data = Some(Err(e.to_string())),
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui, zh: bool) -> bool {
        if ui.button(if zh { "返回" } else { "Back" }).clicked() {
            return true;
        }
        ui.add_space(8.);
        ui.add(
            egui::Label::new(
                egui::RichText::new(label(&self.path).as_ref())
                    .heading()
                    .strong(),
            )
            .wrap(),
        );
        match &self.data {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            Some(Ok(data)) => {
                let size = match data.bytes {
                    n if n >= 1024 * 1024 => format!("{:.1} MiB", n as f64 / 1048576.),
                    n if n >= 1024 => format!("{:.1} KiB", n as f64 / 1024.),
                    n => format!("{n} B"),
                };
                ui.weak(format!("{}  ·  {size}", data.mime));
                ui.add_space(6.);
                ui.separator();
                ui.add_space(6.);
                if let Some(tex) = &self.texture {
                    let size = tex.size_vec2();
                    let fit = (ui.available_width() / size.x)
                        .min(ui.available_height() / size.y)
                        .min(1.);
                    egui::ScrollArea::both().show(ui, |ui| {
                        if ui
                            .add(
                                egui::Image::new(tex)
                                    .fit_to_exact_size(size * if self.zoom { 1. } else { fit })
                                    .sense(egui::Sense::click()),
                            )
                            .clicked()
                        {
                            self.zoom = !self.zoom;
                        }
                    });
                } else if let Body::Text(text, more) = &data.body {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).monospace())
                                .wrap()
                                .selectable(true),
                        );
                        if *more {
                            ui.weak(if zh {
                                "预览前 64 KiB"
                            } else {
                                "Showing the first 64 KiB"
                            });
                        }
                    });
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn desktop_and_phone_names_are_readable_in_the_timeline() {
        let path = r"C:\u\pi-clipboard-0d9f4c2e-1b2a-4c3d-9e8f-001122334455.png";
        assert_eq!(label(path), "image.png");
        assert_eq!(label("/d/pi-clipboard-abc01234-发布清单.md"), "发布清单.md");
        let text = format!("Review {path}  \n   next line");
        assert_eq!(split(&text).0, "Review\n   next line");
        assert_eq!(split("  plain text  ").0, "  plain text  ");
    }
    #[test]
    fn preview_bounds_text_and_detects_binary_files() {
        let text = "发布".repeat(12_000);
        let data = decode(
            &json!({"mime":"text/plain","data":STANDARD.encode(text.as_bytes())}),
            2048,
        )
        .unwrap();
        assert!(matches!(data.body,Body::Text(ref sample,true) if sample.len()<=65539));
        assert_eq!(data.bytes, text.len());
        let binary = decode(
            &json!({"mime":"application/octet-stream","data":STANDARD.encode([0,255])}),
            2048,
        )
        .unwrap();
        assert!(matches!(binary.body, Body::File));
        assert!(decode(&json!({"mime":"image/jpeg","data":"bad"}), 2048).is_err());
    }
}
