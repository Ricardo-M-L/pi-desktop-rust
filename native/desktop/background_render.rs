use super::*;
use crate::latest::Latest;
use eframe::egui::{
    ColorImage, Context as EguiContext, Id, LayerId, Rect, TextureHandle, TextureOptions,
};
use image::{
    AnimationDecoder, DynamicImage, Frame, Frames, ImageDecoder, Rgba, RgbaImage,
    metadata::LoopCount,
};
use std::{io::Cursor, path::PathBuf};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

fn check_dimensions(w: u32, h: u32) -> Result<()> {
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 64 * 1024 * 1024,
        "Background image exceeds 64 megapixels"
    );
    Ok(())
}
fn decode(data: &[u8], avif: bool) -> Result<DynamicImage> {
    if !avif {
        let mut decoder = image::ImageReader::new(Cursor::new(data))
            .with_guessed_format()?
            .into_decoder()?;
        let (w, h) = decoder.dimensions();
        check_dimensions(w, h)?;
        let orientation = decoder.orientation()?;
        let mut image = DynamicImage::from_decoder(decoder)?;
        image.apply_orientation(orientation);
        return Ok(image);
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
pub(super) fn thumbnail(dir: &Path, file: &str) -> Result<ColorImage> {
    ensure!(safe(file), "Invalid stored image name");
    let image = decode(&read_limited(&dir.join(file))?, file.ends_with(".avif"))?
        .resize_to_fill(160, 96, image::imageops::FilterType::Triangle)
        .into_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [160, 96],
        image.as_raw(),
    ))
}
struct Animation {
    data: Arc<[u8]>,
    frames: Frames<'static>,
    loops: LoopCount,
    displayed: usize,
    delay: Duration,
}
fn sequence(data: Arc<[u8]>) -> Result<Option<(LoopCount, Frames<'static>)>> {
    let format = image::guess_format(&data)?;
    let reader = Cursor::new(data);
    macro_rules! frames {
        ($decoder:expr) => {{
            let decoder = $decoder;
            let (w, h) = decoder.dimensions();
            check_dimensions(w, h)?;
            Some((decoder.loop_count(), decoder.into_frames()))
        }};
    }
    Ok(match format {
        image::ImageFormat::Gif => frames!(image::codecs::gif::GifDecoder::new(reader)?),
        image::ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(reader)?;
            if d.has_animation() { frames!(d) } else { None }
        }
        image::ImageFormat::Png => {
            let d = image::codecs::png::PngDecoder::new(reader)?;
            if d.is_apng()? {
                let (w, h) = d.dimensions();
                check_dimensions(w, h)?;
                let d = d.apng()?;
                Some((d.loop_count(), d.into_frames()))
            } else {
                None
            }
        }
        _ => None,
    })
}
impl Animation {
    fn next(&mut self) -> Result<Option<Frame>> {
        let next = match self.frames.next().transpose()? {
            Some(frame) => Some(frame),
            None if self.displayed <= 1 => None,
            None => {
                if let LoopCount::Finite(remaining) = self.loops {
                    let Some(left) = std::num::NonZeroU32::new(remaining.get() - 1) else {
                        return Ok(None);
                    };
                    self.loops = LoopCount::Finite(left);
                }
                self.frames = sequence(self.data.clone())?
                    .context("Missing animation stream")?
                    .1;
                self.frames.next().transpose()?
            }
        };
        if let Some(frame) = &next {
            self.displayed += 1;
            let delay: Duration = frame.delay().into();
            self.delay = if delay <= Duration::from_millis(10) {
                Duration::from_millis(100)
            } else {
                delay
            };
        }
        Ok(next)
    }
}
struct Source {
    name: String,
    image: RgbaImage,
    size: [f32; 2],
    animation: Option<Animation>,
    tick: u64,
}
impl Source {
    fn scaled(img: DynamicImage) -> RgbaImage {
        if img.width().max(img.height()) > 2560 {
            img.thumbnail(2560, 2560).into_rgba8()
        } else {
            img.into_rgba8()
        }
    }
    fn load(dir: &Path, file: &str) -> Result<Self> {
        ensure!(safe(file), "Invalid stored image name");
        let data: Arc<[u8]> = read_limited(&dir.join(file))?.into();
        let mut animation = None;
        let img = if !file.ends_with(".avif")
            && let Some((loops, frames)) = sequence(data.clone())?
        {
            let mut a = Animation {
                data,
                frames,
                loops,
                displayed: 0,
                delay: Duration::ZERO,
            };
            let frame = a.next()?.context("Empty animation")?;
            animation = Some(a);
            DynamicImage::ImageRgba8(frame.into_buffer())
        } else {
            decode(&data, file.ends_with(".avif"))?
        };
        let size = [img.width() as f32, img.height() as f32];
        Ok(Self {
            name: file.into(),
            image: Self::scaled(img),
            size,
            animation,
            tick: 0,
        })
    }
    fn advance(&mut self, tick: u64) -> Result<()> {
        if tick != self.tick
            && let Some(animation) = &mut self.animation
        {
            if let Some(frame) = animation.next()? {
                self.image = Self::scaled(DynamicImage::ImageRgba8(frame.into_buffer()));
            } else {
                self.animation = None;
            }
        }
        self.tick = tick;
        Ok(())
    }
}
#[derive(Clone, PartialEq)]
struct Job {
    dir: PathBuf,
    pic: Picture,
    view: [u32; 2],
    tick: u64,
    base: Color32,
    sidebar: Color32,
    chat: Color32,
}
struct Images {
    delay: Option<Duration>,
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
                pic.saturation as f32,
                pic.brightness as f32 * vignette,
            );
            *p = Rgba(mix(
                rgb,
                job.base,
                1. - pic.opacity as f32 * c[3] as f32 / 255.,
            ));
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
        pic.layer.ui_opacity as f32 * if pic.full_cover { 0.65 } else { 0.62 },
    );
    ensure!(!cancelled(), "Background rendering superseded");
    let layer = pic.content.as_ref().unwrap_or(&pic.layer);
    let content = filter_layer(
        &frame,
        layer,
        ratio,
        true,
        job.chat,
        layer.ui_opacity as f32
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
        delay: source.animation.as_ref().map(|a| a.delay),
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
    next_frame: Option<Instant>,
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
                self.next_frame = None;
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
        let now = Instant::now();
        let advance = self.next_frame.is_some_and(|t| t <= now);
        if changed || advance {
            let job = Job {
                dir: dir.join("backgrounds"),
                pic: pic.clone(),
                tick: self
                    .wanted
                    .as_ref()
                    .filter(|j| j.pic.file == pic.file)
                    .map_or(0, |j| j.tick.wrapping_add(u64::from(advance))),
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
                Latest::start_with_state(ctx, |cached: &mut Option<Source>, job: Job, cancelled| {
                    if cached.as_ref().is_none_or(|c| c.name != job.pic.file) {
                        *cached = Some(Source::load(&job.dir, &job.pic.file)?);
                    }
                    let source = cached.as_mut().unwrap();
                    source.advance(job.tick)?;
                    render(&job, source, cancelled)
                })
            });
            self.next_frame = None;
            self.error.clear();
            if let Err(e) = worker.submit(job.clone()) {
                self.error = e.to_string();
            }
            self.wanted = Some(job);
        }
        let mut upload = false;
        if let Some(result) = self.worker.as_ref().and_then(Latest::take) {
            match result {
                Ok(images) => {
                    self.next_frame = images.delay.and_then(|d| now.checked_add(d));
                    let glass = pic.content.as_ref().unwrap_or(&pic.layer).material == "glass";
                    let dark = ctx.style().visuals.dark_mode;
                    if let Some(loaded) = self.loaded.as_mut() {
                        loaded.frame.set(images.frame, TextureOptions::LINEAR);
                        loaded.content.set(images.content, TextureOptions::LINEAR);
                        loaded.glass = glass;
                        loaded.dark = dark;
                    } else {
                        self.loaded = Some(Painted {
                            view: rect,
                            frame: ctx.load_texture(
                                "wallpaper-frame",
                                images.frame,
                                TextureOptions::LINEAR,
                            ),
                            content: ctx.load_texture(
                                "wallpaper-content",
                                images.content,
                                TextureOptions::LINEAR,
                            ),
                            glass,
                            dark,
                        });
                    }
                    upload = true;
                }
                Err(e) => self.error = e.to_string(),
            }
        }
        if let Some(due) = self.next_frame {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
        if let Some(painted) = self.loaded.as_mut() {
            if upload || painted.view != rect {
                painted.view = rect;
                ctx.data_mut(|d| d.insert_temp(id(), painted.clone()));
            }
            ctx.layer_painter(LayerId::background()).image(
                painted.frame.id(),
                rect,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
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
            let mut sheen = egui::Mesh::default();
            let end = bounds.top() + bounds.height() * 0.38;
            let start = Color32::from_white_alpha(if p.dark { 15 } else { 41 });
            sheen.colored_vertex(bounds.left_top(), start);
            sheen.colored_vertex(bounds.right_top(), Color32::from_white_alpha(start.a() / 2));
            sheen.colored_vertex(egui::pos2(bounds.right(), end), Color32::TRANSPARENT);
            sheen.colored_vertex(egui::pos2(bounds.left(), end), Color32::TRANSPARENT);
            sheen.add_triangle(0, 1, 2);
            sheen.add_triangle(0, 2, 3);
            painter.add(sheen);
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_a_four_pixel_wide_avif() {
        use base64::Engine;
        let bytes=base64::engine::general_purpose::STANDARD.decode("AAAAHGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZgAAANZtZXRhAAAAAAAAACFoZGxyAAAAAAAAAABwaWN0AAAAAAAAAAAAAAAAAAAAAA5waXRtAAAAAAABAAAAImlsb2MAAAAAREAAAQABAAAAAAD6AAEAAAAAAAAAHwAAACNpaW5mAAAAAAABAAAAFWluZmUCAAAAAAEAAGF2MDEAAAAAVmlwcnAAAAA4aXBjbwAAAAxhdjFDgQAMAAAAABRpc3BlAAAAAAAAAAQAAAAEAAAAEHBpeGkAAAAAAwgICAAAABZpcG1hAAAAAAAAAAEAAQOBAgMAAAAnbWRhdBIACggYBH2CAhoNCDIRGAAKKKKEAACwE3CDxCZk7EA=").unwrap();
        let image = decode(&bytes, true).unwrap().into_rgba8();
        assert_eq!(image.dimensions(), (4, 4));
        let pixel = image[(0, 0)];
        assert!(pixel[0] > 180 && pixel[1] < 60 && pixel[2] < 60);
    }
    #[test]
    fn animated_wallpaper_preserves_frame_delay_and_loops_without_reopening_source() {
        let dir = tempfile::tempdir().unwrap();
        let file = "0123456789abcdef.gif";
        let path = dir.path().join(file);
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(fs::File::create(&path).unwrap());
            encoder
                .set_repeat(image::codecs::gif::Repeat::Infinite)
                .unwrap();
            for (rgb, ms) in [([255, 0, 0, 255], 60), ([0, 0, 255, 255], 120)] {
                encoder
                    .encode_frame(Frame::from_parts(
                        RgbaImage::from_pixel(3, 3, Rgba(rgb)),
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(ms, 1),
                    ))
                    .unwrap();
            }
        }
        let mut source = Source::load(dir.path(), file).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(source.image[(1, 1)][0], 255);
        assert_eq!(
            source.animation.as_ref().unwrap().delay,
            Duration::from_millis(60)
        );
        source.advance(1).unwrap();
        assert_eq!(source.image[(1, 1)][2], 255);
        assert_eq!(
            source.animation.as_ref().unwrap().delay,
            Duration::from_millis(120)
        );
        source.advance(1).unwrap();
        assert_eq!(source.image[(1, 1)][2], 255);
        source.advance(2).unwrap();
        assert_eq!(source.image[(1, 1)][0], 255);
    }
}
