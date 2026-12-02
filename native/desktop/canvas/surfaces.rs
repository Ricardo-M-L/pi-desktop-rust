use super::assets::{Assets, Bitmap, Display, Format, Source};
use super::store::{Kind, Surface};
use crate::{app::Lang, conversation::Chat, html_preview::Preview};
use eframe::egui::{self, Color32, Id, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

#[derive(Default)]
pub(super) struct View {
    assets: Assets,
    pub(super) devices: super::device::Devices,
    saving: Option<mpsc::Receiver<anyhow::Result<()>>>,
    save_error: Option<String>,
    pub(super) loading: bool,
    html: HashMap<String, Web>,
}
struct Web {
    raw: Arc<String>,
    doc: super::prototype::Document,
    dark: bool,
    preview: Preview,
    frame: u64,
    version: i64,
}
pub(super) enum Reply {
    Quote(String),
    QuoteFile(String, PathBuf),
    Interaction(Value),
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn source<'a>(v: &'a Value, file: &str, value: &str) -> Option<Source<'a>> {
    if let Some(f) = v[file].as_str().filter(|f| !f.is_empty()) {
        Some(Source::File(f))
    } else {
        v[value]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Source::Inline)
    }
}
fn label<'a>(v: &'a Value, key: &str, default: &'a str) -> &'a str {
    v[key].as_str().unwrap_or(default)
}
fn inspect(ui: &mut Ui, display: Option<Display>, l: Lang) -> Option<Display> {
    match display {
        Some(Display::Error(e)) => {
            ui.colored_label(ui.visuals().error_fg_color, e);
            None
        }
        None => {
            ui.weak(l.t("Loading…", "加载中…", "Загрузка…"));
            None
        }
        other => other,
    }
}
impl View {
    pub fn finish(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        overlay: bool,
        shown: bool,
    ) {
        self.devices.finish(ctx, shown, overlay);
        self.html.retain(|_, w| {
            let visible = shown && w.frame == ctx.cumulative_frame_nr();
            w.preview
                .present(ctx, frame, w.doc.html.as_ref().filter(|_| visible), overlay);
            visible
        });
        if !shown {
            self.assets = Assets::default();
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        s: &Surface,
        root: &Path,
        chat: Option<&Chat>,
        md: &mut egui_commonmark::CommonMarkCache,
        l: Lang,
    ) -> Option<Reply> {
        self.loading = false;
        if let Some(done) = self.saving.as_ref().and_then(|r| match r.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("Image export stopped")))
            }
            Err(mpsc::TryRecvError::Empty) => None,
        }) {
            self.saving = None;
            self.save_error = done.err().map(|e| e.to_string());
        }
        if let Some(err) = &self.save_error {
            ui.colored_label(ui.visuals().error_fg_color, err);
        }
        let p = &s.payload;
        let id = ui.id().with("content");
        let key = id.with((s.updated_at, root));
        let watch = p["watch"] != false;
        let mut quote = false;
        let mut raw = ui.data(|d| d.get_temp::<bool>(id.with("raw")).unwrap_or_default());
        let textual = matches!(s.kind, Kind::Markdown | Kind::Html | Kind::Diagram);
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button(l.t("Quote in chat", "引用到对话", "Цитировать в чате"))
                .clicked()
            {
                quote = true;
            }
            if textual
                && ui
                    .selectable_label(raw, l.t("Source", "源码", "Исходник"))
                    .clicked()
            {
                raw = !raw;
                ui.data_mut(|d| d.insert_temp(id.with("raw"), raw));
            }
        });
        let mut reply = None;
        let mut quote_body = None;
        match s.kind {
            Kind::UiBlock => {
                if let Some(patch) = super::blocks::show(ui, &s.id, p, s.interaction.as_ref(), "Copy JSON") {
                    reply = Some(Reply::Interaction(patch));
                }
                if quote {
                    quote_body = Some(p.to_string());
                }
            }
            Kind::DeviceStream if self.devices.local(s) => {
                if let Some(frame) = self.devices.view(ui, l) {
                    let (viewport, picture, _) =
                        bitmap(ui, ui.id().with("adb-frame"), &frame, None, p, l);
                    markers(ui, viewport, picture, p, frame.natural);
                    if quote {
                        quote_body = Some(format!("{} × {}", frame.natural.x, frame.natural.y));
                    }
                }
            }
            Kind::Image | Kind::DeviceStream => {
                if s.kind == Kind::DeviceStream
                    && matches!(
                        p["streamMode"].as_str(),
                        Some("adb-screencap" | "screencap")
                    )
                {
                    self.devices.choose_button(ui, l);
                }
                reply = self.image(ui, s, root, key, l, quote);
            }
            Kind::DelegationTree => {
                reply = tree(ui, s, chat, l, quote);
            }
            Kind::Diagram | Kind::Html | Kind::Markdown => {
                let field = match s.kind {
                    Kind::Markdown => "markdown",
                    Kind::Html if p["code"].is_null() => "html",
                    _ => "code",
                };
                let Some(input) = source(p, "filePath", field) else {
                    ui.weak(l.t("No source", "暂无内容", "Нет исходника"));
                    return None;
                };
                let is_graph = s.kind == Kind::Diagram && !raw;
                let format = if is_graph {
                    if p["format"] == "svg" {
                        Format::Svg
                    } else {
                        Format::Mermaid
                    }
                } else {
                    Format::Text
                };
                let display =
                    self.assets
                        .load(ui, key.with((raw, is_graph)), input, format, root, watch);
                self.loading = display.is_none();
                match inspect(ui, display, l) {
                    Some(Display::Image(texture)) => {
                        bitmap(ui, id, &texture, None, p, l);
                    }
                    Some(Display::Text(text)) => {
                        if quote {
                            quote_body = Some(text.to_string());
                        }
                        if raw {
                            if ui
                                .small_button(l.t("Copy source", "复制源码", "Копировать код"))
                                .clicked()
                            {
                                ui.ctx().copy_text(text.to_string());
                            }
                            ui.monospace(text.as_str());
                        } else if s.kind == Kind::Html {
                            let dark = ui.visuals().dark_mode;
                            let make =
                                || super::prototype::Document::new(text.clone(), p, dark, ui.ctx());
                            let web = self.html.entry(s.id.clone()).or_insert_with(|| Web {
                                doc: make(),
                                raw: text.clone(),
                                preview: Default::default(),
                                frame: 0,
                                version: s.updated_at,
                                dark,
                            });
                            if !Arc::ptr_eq(&web.raw, &text)
                                || web.version != s.updated_at
                                || web.dark != dark
                            {
                                web.doc = make();
                                web.raw = text;
                                web.version = s.updated_at;
                                web.dark = dark;
                            }
                            web.preview.canvas_scripts = Some(p["allowScripts"] != false);
                            web.doc.poll(ui.ctx());
                            if web.doc.html.is_none() {
                                ui.weak(l.t("Loading…", "加载中…", "Загрузка…"));
                            }
                            web.frame = ui.ctx().cumulative_frame_nr();
                            let width = match string(p, "viewport") {
                                "mobile" => 390.,
                                "tablet" => 768.,
                                _ => ui.available_width(),
                            }
                            .min(ui.available_width())
                            .max(1.);
                            let height = (ui.clip_rect().height() - 82.).clamp(120., 800.);
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, height),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_max_size(egui::vec2(width, height));
                                    web.preview.allocate(ui);
                                },
                            );
                        } else {
                            crate::file_view::markdown(ui, md, &text, Some(root));
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(cap) = p["caption"].as_str() {
            ui.weak(cap);
        }
        if quote && reply.is_none() {
            return Some(Reply::Quote(format!(
                "[Canvas: {}]\n{}",
                s.title,
                quote_body
                    .as_deref()
                    .unwrap_or_else(|| label(p, "filePath", ""))
            )));
        }
        reply
    }

    fn image(
        &mut self,
        ui: &mut Ui,
        s: &Surface,
        root: &Path,
        key: Id,
        l: Lang,
        quote: bool,
    ) -> Option<Reply> {
        let p = &s.payload;
        let device = s.kind == Kind::DeviceStream;
        if device {
            ui.horizontal_wrapped(|ui| {
                ui.strong(string(p, "deviceName"));
                ui.label(string(p, "status"));
                ui.weak(string(p, "activeApp"));
            });
            if let Some(error) = p["error"].as_str() {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        }
        let items = p["images"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mode = p["mode"].as_str().unwrap_or(
            if p["compareSrc"].is_string() || p["compareFilePath"].is_string() {
                "compare"
            } else if items.len() > 1 {
                "gallery"
            } else {
                "single"
            },
        );
        let mut idx = s
            .interaction
            .as_ref()
            .and_then(|v| v["selectedImageIndex"].as_u64())
            .unwrap_or(0) as usize;
        idx = idx.min(items.len().saturating_sub(1));
        let mut reply = None;
        if mode == "gallery" {
            ui.horizontal_wrapped(|ui| {
                for (i, row) in items.iter().enumerate() {
                    let name = row["label"]
                        .as_str()
                        .or(row["id"].as_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("#{}", i + 1));
                    if ui.selectable_label(i == idx, &name).clicked() {
                        idx = i;
                        reply = Some(Reply::Interaction(
                            json!({"selectedImageIndex":i,"selectedImageLabel":name}),
                        ));
                    }
                }
            });
        }
        let item = if mode == "gallery" {
            items.get(idx).unwrap_or(p)
        } else {
            p
        };
        let inline = if device { "frameDataUrl" } else { "src" };
        let Some(src) = source(item, "filePath", inline).or_else(|| source(p, "filePath", inline))
        else {
            ui.weak(if device {
                l.t("Waiting for a frame", "等待设备画面", "Ожидание кадра")
            } else {
                l.t("No image", "暂无图片", "Нет изображения")
            });
            return reply;
        };
        let first = self.assets.load(
            ui,
            key.with(("image", idx)),
            src,
            Format::Image,
            root,
            p["watch"] != false,
        );
        let second = if mode == "compare" {
            source(p, "compareFilePath", "compareSrc").and_then(|src| {
                self.assets.load(
                    ui,
                    key.with("compare"),
                    src,
                    Format::Image,
                    root,
                    p["watch"] != false,
                )
            })
        } else {
            None
        };
        self.loading = first.is_none() || (mode == "compare" && second.is_none());
        let second = if mode == "compare" {
            match inspect(ui, second, l) {
                Some(Display::Image(t)) => Some(t),
                _ => None,
            }
        } else {
            None
        };
        if let Some(Display::Image(t)) = inspect(ui, first, l) {
            let (viewport, picture, res) =
                bitmap(ui, ui.id().with("image-view"), &t, second.as_ref(), p, l);
            if device {
                markers(ui, viewport, picture, p, t.natural);
                if res.clicked()
                    && let Some(pos) = res.interact_pointer_pos().filter(|p| picture.contains(*p))
                {
                    let point = (pos - picture.min) / picture.size();
                    reply = Some(Reply::Interaction(
                        json!({"lastTap":{"x":point.x,"y":point.y,"executed":false}}),
                    ));
                }
            }
            let file = self.assets.file(key.with(("image", idx)));
            if quote {
                let text = format!(
                    "[Canvas: {}]\n{} · {:.0} × {:.0}",
                    s.title,
                    label(item, "caption", label(item, "label", string(p, "filePath"))),
                    t.natural.x,
                    t.natural.y
                );
                reply = Some(match file {
                    Some(path) => Reply::QuoteFile(text, path.to_owned()),
                    None => Reply::Quote(text),
                });
            }
            if ui
                .add_enabled(
                    self.saving.is_none(),
                    egui::Button::new(l.t("Save image", "保存图片", "Сохранить изображение")),
                )
                .clicked()
            {
                let name = file
                    .and_then(Path::file_name)
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| {
                        let ext = match src {
                            Source::Inline(data) => data
                                .strip_prefix("data:image/")
                                .and_then(|s| s.split_once(';'))
                                .map(|(mime, _)| match mime {
                                    "jpeg" => "jpg",
                                    "webp" => "webp",
                                    "gif" => "gif",
                                    "bmp" => "bmp",
                                    "svg+xml" => "svg",
                                    "avif" => "avif",
                                    _ => "png",
                                })
                                .unwrap_or("png"),
                            Source::File(_) => "png",
                        };
                        let title: String = s
                            .title
                            .chars()
                            .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
                            .take(80)
                            .collect();
                        format!(
                            "{}.{}",
                            if title.is_empty() {
                                "canvas-image"
                            } else {
                                &title
                            },
                            ext
                        )
                    });
                if let Some(dest) = rfd::FileDialog::new().set_file_name(name).save_file() {
                    let (is_file, raw) = match src {
                        Source::File(p) => (true, p.to_owned()),
                        Source::Inline(s) => (false, s.to_owned()),
                    };
                    let root = root.to_owned();
                    let ctx = ui.ctx().clone();
                    let (tx, rx) = mpsc::channel();
                    self.saving = Some(rx);
                    self.save_error = None;
                    std::thread::spawn(move || {
                        let src = if is_file {
                            Source::File(&raw)
                        } else {
                            Source::Inline(&raw)
                        };
                        let result = super::assets::export_image(src, &root, &dest);
                        let _ = tx.send(result);
                        ctx.request_repaint();
                    });
                }
            }
        }
        if item.get("caption").is_some() && !std::ptr::eq(item, p) {
            ui.weak(string(item, "caption"));
        }
        reply
    }
}

#[derive(Clone)]
struct Camera {
    zoom: f32,
    pan: Vec2,
    split: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            zoom: 1.,
            pan: Vec2::ZERO,
            split: 0.5,
        }
    }
}
fn bitmap(
    ui: &mut Ui,
    id: Id,
    image: &Bitmap,
    compare: Option<&Bitmap>,
    p: &Value,
    l: Lang,
) -> (Rect, Rect, egui::Response) {
    let mut c = ui.data(|d| d.get_temp::<Camera>(id).unwrap_or_default());
    let width = ui.available_width().max(1.);
    let height = (ui.clip_rect().height() * 0.62).clamp(96., 680.);
    let natural = image.natural;
    let fit = (width / natural.x).min(height / natural.y).min(1.);
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("−").clicked() {
            c.zoom = (c.zoom / 1.25).max(0.1);
        }
        if ui.small_button("+").clicked() {
            c.zoom = (c.zoom * 1.25).min(16.);
        }
        if ui.small_button(l.t("Fit", "适应", "Вписать")).clicked() {
            c.zoom = 1.;
            c.pan = Vec2::ZERO;
        }
        if ui.small_button("1:1").clicked() {
            c.zoom = 1. / fit.max(0.001);
            c.pan = Vec2::ZERO;
        }
        ui.weak(format!("{}%", (fit * c.zoom * 100.).round()));
        if compare.is_some() {
            ui.weak(format!(
                "{} / {}",
                label(p, "leftLabel", "A"),
                label(p, "rightLabel", "B")
            ));
        }
    });
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height), Sense::click_and_drag());
    if response.dragged() {
        if compare.is_some() {
            if let Some(pos) = response.interact_pointer_pos() {
                c.split = ((pos.x - rect.left()) / width).clamp(0., 1.);
            }
        } else {
            c.pan += ui.input(|i| i.pointer.delta());
        }
    }
    if response.hovered() {
        let delta = ui.input(|i| i.zoom_delta());
        if delta != 1.
            && let Some(cursor) = ui.input(|i| i.pointer.hover_pos())
        {
            let prev = c.zoom;
            c.zoom = (c.zoom * delta).clamp(0.1, 16.);
            c.pan = (c.pan - (cursor - rect.center())) * (c.zoom / prev) + (cursor - rect.center());
        }
    }
    let picture = Rect::from_center_size(rect.center() + c.pan, natural * fit * c.zoom);
    let uv = Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.));
    let view = rect.intersect(ui.clip_rect());
    let painter = ui.painter().with_clip_rect(view);
    if let Some(other) = compare {
        let n = other.natural;
        let r = Rect::from_center_size(
            picture.center(),
            n * (picture.width() / n.x).min(picture.height() / n.y),
        );
        painter.image(other.texture.id(), r, uv, Color32::WHITE);
        let cut = rect.left() + c.split * width;
        painter
            .with_clip_rect(
                view.intersect(Rect::from_min_max(rect.min, egui::pos2(cut, rect.bottom()))),
            )
            .image(image.texture.id(), picture, uv, Color32::WHITE);
        painter.vline(cut, rect.y_range(), Stroke::new(2.0_f32, Color32::WHITE));
    } else {
        painter.image(image.texture.id(), picture, uv, Color32::WHITE);
    }
    ui.data_mut(|d| d.insert_temp(id, c));
    (view, picture, response)
}
fn markers(ui: &Ui, view: Rect, img: Rect, p: &Value, natural: Vec2) {
    let draw = ui.painter().with_clip_rect(view.intersect(img));
    for m in p["markers"].as_array().into_iter().flatten() {
        let n = |k: &str| m[k].as_f64().unwrap_or_default() as f32;
        let scale = if m["unit"] == "px" {
            img.size() / natural
        } else {
            img.size()
        };
        let at = img.min + egui::vec2(n("x"), n("y")) * scale;
        let color = m["color"]
            .as_str()
            .and_then(|s| Color32::from_hex(s).ok())
            .unwrap_or(Color32::LIGHT_RED);
        match string(m, "kind") {
            "box" => {
                draw.rect_stroke(
                    Rect::from_min_size(at, egui::vec2(n("w"), n("h")) * scale),
                    0.,
                    Stroke::new(2.0_f32, color),
                    egui::StrokeKind::Inside,
                );
            }
            "tap" => {
                draw.circle_stroke(at, 8., Stroke::new(2.0_f32, color));
            }
            _ => {}
        }
        if let Some(label) = m["label"].as_str() {
            draw.text(
                at,
                egui::Align2::LEFT_BOTTOM,
                label,
                egui::FontId::proportional(14.),
                color,
            );
        }
    }
}
fn tree(ui: &mut Ui, s: &Surface, chat: Option<&Chat>, l: Lang, quote: bool) -> Option<Reply> {
    let p = &s.payload;
    if let Some(summary) = p["summary"].as_str() {
        ui.label(summary);
    }
    let chosen = s
        .interaction
        .as_ref()
        .and_then(|v| v["selectedNodeId"].as_str());
    let mut patch = None;
    let mut detail = None;
    let mut row = |ui: &mut Ui, id: &str, agent: &str, state: &str, task: &str| {
        if ui
            .selectable_label(chosen == Some(id), format!("{agent} · {state}"))
            .clicked()
        {
            patch = Some(json!({"selectedNodeId":id,"selectedAgent":agent,"state":state}));
        }
        if chosen == Some(id) {
            ui.label(task);
            detail = Some(format!("{agent} · {state}\n{task}"));
        }
    };
    if p["source"] == "live" {
        if let Some(c) = chat {
            row(
                ui,
                "session",
                &c.title,
                if c.busy { "running" } else { "completed" },
                &c.root.display().to_string(),
            );
            ui.indent("children", |ui| {
                for n in c.subagents.children() {
                    row(
                        ui,
                        &n.key,
                        &n.agent,
                        if n.running { "running" } else { "completed" },
                        &n.task,
                    );
                }
            });
        }
    } else if let Some(nodes) = p["nodes"].as_array() {
        let parents: HashMap<_, _> = nodes
            .iter()
            .filter_map(|n| Some((n["id"].as_str()?, n["parentId"].as_str()?)))
            .collect();
        for n in nodes {
            let id = string(n, "id");
            let mut parent = id;
            let mut depth = 0;
            while let Some(&next) = parents.get(parent) {
                depth += 1;
                if depth >= 12 || next == id {
                    break;
                }
                parent = next;
            }
            ui.horizontal_wrapped(|ui| {
                ui.add_space(depth as f32 * 10.);
                ui.vertical(|ui| {
                    row(
                        ui,
                        id,
                        string(n, "agent"),
                        string(n, "state"),
                        string(n, "task"),
                    );
                    if chosen == Some(id) {
                        for k in ["role", "model", "activeTool", "error", "outputPreview"] {
                            if let Some(v) = n[k].as_str() {
                                ui.label(v);
                            }
                        }
                    }
                });
            });
        }
    } else {
        ui.weak(l.t("No delegates", "暂无委派", "Нет делегатов"));
    }
    if quote {
        Some(Reply::Quote(format!(
            "[Canvas: {}]\n{}",
            s.title,
            detail.as_deref().unwrap_or(string(p, "summary"))
        )))
    } else {
        patch.map(Reply::Interaction)
    }
}
