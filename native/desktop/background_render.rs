use super::*;
use crate::latest::Latest;
use eframe::egui::{
    ColorImage, Context as EguiContext, Id, LayerId, Rect, TextureHandle, TextureOptions,
};
use image::{DynamicImage, ImageDecoder, Rgba, RgbaImage};
use std::{cell::RefCell, io::Cursor, path::PathBuf};

fn check_dimensions(w: u32, h: u32) -> Result<()> {
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 64 * 1024 * 1024,
        "Background image exceeds 64 megapixels"
    );
    Ok(())
}
fn decode(data: &[u8], avif: bool) -> Result<DynamicImage> {
    if !avif {
        let decoder = image::ImageReader::new(Cursor::new(data))
            .with_guessed_format()?
            .into_decoder()?;
        let (w, h) = decoder.dimensions();
        check_dimensions(w, h)?;
        return Ok(DynamicImage::from_decoder(decoder)?);
    }
    let parsed = avif_parse::read_avif(&mut Cursor::new(data))?;
    let color = parsed.primary_item_metadata()?;
    check_dimensions(color.max_frame_width.get(), color.max_frame_height.get())?;
    if let Some(a) = parsed.alpha_item_metadata()? {
        check_dimensions(a.max_frame_width.get(), a.max_frame_height.get())?;
    }
    drop(parsed);
    use avif_decode::Image::*;
    macro_rules! convert {
        ($image:ident,$pixel:expr) => {{
            let (pixels, w, h) = $image.into_contiguous_buf();
            let out: Vec<_> = pixels.into_iter().flat_map($pixel).collect();
            RgbaImage::from_raw(w as u32, h as u32, out).context("Invalid AVIF dimensions")?
        }};
    }
    let image = match avif_decode::Decoder::from_avif(data)?.to_image()? {
        Rgb8(p) => convert!(p, |c| [c.r, c.g, c.b, 255]),
        Rgba8(p) => convert!(p, |c| [c.r, c.g, c.b, c.a]),
        Rgb16(p) => convert!(p, |c| [
            (c.r >> 8) as u8,
            (c.g >> 8) as u8,
            (c.b >> 8) as u8,
            255
        ]),
        Rgba16(p) => convert!(p, |c| [
            (c.r >> 8) as u8,
            (c.g >> 8) as u8,
            (c.b >> 8) as u8,
            (c.a >> 8) as u8
        ]),
        Gray8(p) => convert!(p, |c| [c.value(), c.value(), c.value(), 255]),
        Gray16(p) => convert!(p, |c| {
            let v = (c.value() >> 8) as u8;
            [v, v, v, 255]
        }),
    };
    Ok(DynamicImage::ImageRgba8(image))
}
struct Source {
    name: String,
    image: RgbaImage,
    size: [f32; 2],
}
impl Source {
    fn load(dir: &Path, file: &str) -> Result<Self> {
        ensure!(safe(file), "Invalid stored image name");
        let img = decode(&read_limited(&dir.join(file))?, file.ends_with(".avif"))?;
        let size = [img.width() as f32, img.height() as f32];
        let img = if img.width().max(img.height()) > 2560 {
            img.thumbnail(2560, 2560)
        } else {
            img
        };
        Ok(Self {
            name: file.to_owned(),
            image: img.into_rgba8(),
            size,
        })
    }
}
#[derive(Clone, PartialEq)]
struct Job {
    dir: PathBuf,
    pic: Picture,
    view: [u32; 2],
    base: Color32,
    sidebar: Color32,
    chat: Color32,
}
struct Images {
    frame: ColorImage,
    content: ColorImage,
}
fn adjust(rgb: [f32; 3], saturation: f32, brightness: f32) -> [f32; 3] {
    let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    rgb.map(|c| ((luma + (c - luma) * saturation) * brightness).clamp(0., 255.))
}
fn mix(rgb: [f32; 3], color: Color32, alpha: f32) -> [u8; 4] {
    let tint = [color.r(), color.g(), color.b()];
    let rgb: [u8; 3] =
        std::array::from_fn(|i| (rgb[i] * (1. - alpha) + tint[i] as f32 * alpha).round() as u8);
    [rgb[0], rgb[1], rgb[2], 255]
}
fn filter_layer(
    base: &RgbaImage,
    layer: &Layer,
    ratio: f32,
    filter: bool,
    tint: Color32,
    alpha: f32,
) -> RgbaImage {
    let blur = filter && layer.material != "clear" && layer.pane_blur > 0;
    let mut image = if blur {
        image::imageops::fast_blur(base, layer.pane_blur as f32 * ratio)
    } else {
        base.clone()
    };
    let (sat, bright) = if !filter || layer.material == "clear" {
        (1., 1.)
    } else if layer.material == "glass" {
        (1.8, 1.04)
    } else {
        (1.12, 1.)
    };
    for p in image.pixels_mut() {
        let rgb = adjust([p[0] as f32, p[1] as f32, p[2] as f32], sat, bright);
        *p = Rgba(mix(rgb, tint, alpha));
    }
    image
}
fn render(job: &Job, source: &Source, cancelled: &dyn Fn() -> bool) -> Result<Images> {
    let pic = &job.pic;
    let [vw, vh] = job.view.map(|v| v.max(1) as f32);
    let ratio = (1600. / vw.max(vh)).min(1.);
    let (w, h) = (
        (vw * ratio).round().max(1.) as u32,
        (vh * ratio).round().max(1.) as u32,
    );
    let [sw, sh] = source.size;
    let scale = match pic.fit.as_str() {
        "cover" => (vw / sw).max(vh / sh),
        "contain" => (vw / sw).min(vh / sh),
        _ => 1.,
    };
    let left = (vw - sw * scale) * 0.5;
    let top = (vh - sh * scale)
        * if pic.fit == "cover" {
            match pic.position.as_str() {
                "top" => 0.,
                "bottom" => 1.,
                _ => 0.5,
            }
        } else {
            0.5
        };
    let mut image = RgbaImage::new(w, h);
    for (y, row) in image.rows_mut().enumerate() {
        ensure!(!cancelled(), "Background rendering superseded");
        let ny = (y as f32 + 0.5) / h as f32;
        for (x, p) in row.enumerate() {
            let nx = (x as f32 + 0.5) / w as f32;
            let (mut u, mut v) = (
                (nx * vw - left) / (sw * scale),
                (ny * vh - top) / (sh * scale),
            );
            if pic.fit == "tile" {
                u = u.rem_euclid(1.);
                v = v.rem_euclid(1.);
            }
            let c = image::imageops::sample_bilinear(&source.image, u, v).unwrap_or(Rgba([0; 4]));
            let vignette = if pic.vignette {
                1. - 0.42 * ((((nx - 0.5) * 2.).hypot((ny - 0.5) * 2.) - 0.48) / 0.52).clamp(0., 1.)
            } else {
                1.
            };
            let rgb = adjust(
                [c[0] as f32, c[1] as f32, c[2] as f32],
                pic.saturation,
                pic.brightness * vignette,
            );
            *p = Rgba(mix(rgb, job.base, 1. - pic.opacity * c[3] as f32 / 255.));
        }
    }
    if pic.blur > 0 {
        image = image::imageops::fast_blur(&image, pic.blur as f32 * ratio);
    }
    let frame = filter_layer(
        &image,
        &pic.layer,
        ratio,
        pic.full_cover,
        job.sidebar,
        pic.layer.ui_opacity * if pic.full_cover { 0.65 } else { 0.62 },
    );
    ensure!(!cancelled(), "Background rendering superseded");
    let layer = pic.content.as_ref().unwrap_or(&pic.layer);
    let content = filter_layer(
        &frame,
        layer,
        ratio,
        true,
        job.chat,
        layer.ui_opacity
            * if layer.material == "glass" {
                1.
            } else if pic.full_cover {
                0.45
            } else {
                0.42
            },
    );
    let color =
        |img: RgbaImage| ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    Ok(Images {
        frame: color(frame),
        content: color(content),
    })
}

#[derive(Clone)]
struct Painted {
    view: Rect,
    frame: TextureHandle,
    content: TextureHandle,
    glass: bool,
    dark: bool,
}
fn id() -> Id {
    Id::new("native-background-frame")
}
#[derive(Default)]
pub(crate) struct Canvas {
    worker: Option<Latest<Job, Images>>,
    wanted: Option<Job>,
    loaded: Option<Painted>,
    pub(crate) error: String,
}
impl Canvas {
    pub(crate) fn loading(&self) -> bool {
        self.wanted.is_some() && self.loaded.is_none() && self.error.is_empty()
    }

    pub(crate) fn paint(&mut self, ctx: &EguiContext, dir: &Path, picture: Option<&Picture>) {
        let Some(pic) = picture else {
            if self.wanted.take().is_some() {
                self.worker = None;
                self.loaded = None;
                self.error.clear();
                ctx.data_mut(|d| d.remove::<Painted>(id()));
            }
            return;
        };
        let palette = crate::theme::current(ctx);
        let rect = ctx.content_rect();
        let view = [rect.width().ceil() as u32, rect.height().ceil() as u32];
        let changed = self.wanted.as_ref().is_none_or(|r| {
            &r.pic != pic
                || r.view != view
                || r.base != palette.surface
                || r.chat != palette.chat
                || r.sidebar != palette.sidebar
        });
        if changed {
            let job = Job {
                dir: dir.join("backgrounds"),
                pic: pic.clone(),
                view,
                base: palette.surface,
                chat: palette.chat,
                sidebar: palette.sidebar,
            };
            if self.wanted.as_ref().is_none_or(|r| r.pic.file != pic.file) {
                self.loaded = None;
                ctx.data_mut(|d| d.remove::<Painted>(id()));
            }
            let worker = self.worker.get_or_insert_with(|| {
                let source: RefCell<Option<Source>> = RefCell::default();
                Latest::start(ctx, move |job: Job, cancelled| {
                    let mut cached = source.borrow_mut();
                    if cached.as_ref().is_none_or(|c| c.name != job.pic.file) {
                        *cached = Some(Source::load(&job.dir, &job.pic.file)?);
                    }
                    render(&job, cached.as_ref().unwrap(), cancelled)
                })
            });
            self.error.clear();
            if let Err(e) = worker.submit(job.clone()) {
                self.error = e.to_string();
            }
            self.wanted = Some(job);
        }
        if let Some(result) = self.worker.as_ref().and_then(Latest::take) {
            match result {
                Ok(images) => {
                    let texture = |name, img| ctx.load_texture(name, img, TextureOptions::LINEAR);
                    self.loaded = Some(Painted {
                        view: rect,
                        frame: texture("wallpaper-frame", images.frame),
                        content: texture("wallpaper-content", images.content),
                        glass: pic.content.as_ref().unwrap_or(&pic.layer).material == "glass",
                        dark: ctx.style().visuals.dark_mode,
                    });
                }
                Err(e) => self.error = e.to_string(),
            }
        }
        if let Some(painted) = self.loaded.as_mut() {
            painted.view = rect;
            ctx.layer_painter(LayerId::background()).image(
                painted.frame.id(),
                rect,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
            ctx.data_mut(|d| d.insert_temp(id(), painted.clone()));
        }
    }
}
pub(crate) fn surface(ctx: &EguiContext, color: Color32) -> Color32 {
    if ctx.data(|d| d.get_temp::<Painted>(id()).is_some()) {
        Color32::TRANSPARENT
    } else {
        color
    }
}
pub(crate) fn content(ui: &Ui) {
    if let Some(p) = ui.ctx().data(|d| d.get_temp::<Painted>(id())) {
        let bounds = ui
            .max_rect()
            .expand2(egui::vec2(12., 8.))
            .intersect(ui.clip_rect());
        let painter = ui.painter().with_clip_rect(bounds);
        painter.image(
            p.content.id(),
            p.view,
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );
        if p.glass {
            painter.rect_stroke(
                bounds,
                0.,
                egui::Stroke::new(
                    1_f32,
                    Color32::from_white_alpha(if p.dark { 18 } else { 46 }),
                ),
                egui::StrokeKind::Inside,
            );
            painter.line_segment(
                [bounds.left_top(), bounds.right_top()],
                egui::Stroke::new(
                    1_f32,
                    Color32::from_white_alpha(if p.dark { 36 } else { 140 }),
                ),
            );
        }
    }
}
