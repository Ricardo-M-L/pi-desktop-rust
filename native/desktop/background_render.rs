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
    decode_avif(data, 64 << 20, 512 << 20)
}

pub(crate) fn decode_avif(data: &[u8], max_pixels: usize, max_live: usize) -> Result<DynamicImage> {
    let decoded = avif_rust::decode_frame_bytes_strict_with_limits(
        data,
        &avif_limits(max_pixels, max_live)?,
    )?;
    Ok(DynamicImage::ImageRgba8(avif_pixels(decoded.frame())?))
}

fn avif_limits(max_pixels: usize, max_live: usize) -> Result<avif_rust::NativeDecodeLimits> {
    // Bound native frame planes as well as compressed file and decoded pixel dimensions.
    let limits = avif_rust::NativeDecodeLimits::new(
        MAX_BYTES as usize,
        65_536,
        65_536,
        max_pixels,
        128 << 20,
        16 << 20,
        8 << 20,
        65_536,
        65_536,
        4096,
        256,
        12_000,
    );
    Ok(limits.with_max_live_allocation_bytes(max_live)?)
}
fn avif_pixels(frame: &avif_rust::DecodedFrame) -> Result<RgbaImage> {
    let image = frame.to_rgba8()?;
    RgbaImage::from_raw(
        u32::try_from(image.width)?,
        u32::try_from(image.height)?,
        image.rgba,
    )
    .context("Invalid AVIF dimensions")
}
fn next_avif(decoder: &mut avif_rust::StrictAvifSequenceDecoder) -> Result<Option<Frame>> {
    let Some(prepared) = decoder.prepare_next_frame()? else {
        return Ok(None);
    };
    let picture = avif_pixels(prepared.frame().context("Missing AVIF frame")?)?;
    let delay = image::Delay::from_numer_denom_ms(
        prepared.timing().duration_ms.min(u32::MAX as u64) as u32,
        1,
    );
    prepared.commit()?;
    Ok(Some(Frame::from_parts(picture, 0, 0, delay)))
}
fn avif_sequence(data: &[u8]) -> Result<Option<(LoopCount, Frames<'static>)>> {
    // AVIS uses the same file extension as a still. The bounded still parser intentionally
    // rejects movie boxes; dispatch using the major and compatible brands in the ftyp box.
    let mut cursor = data;
    let mut sequence = false;
    while cursor.len() >= 8 {
        let size = u32::from_be_bytes(cursor[..4].try_into()?);
        let (header, size) = match size {
            0 => (8, cursor.len()),
            1 if cursor.len() >= 16 => (
                16,
                usize::try_from(u64::from_be_bytes(cursor[8..16].try_into()?))?,
            ),
            n => (8, n as usize),
        };
        ensure!(
            size >= header && size <= cursor.len(),
            "Invalid AVIF box size"
        );
        if &cursor[4..8] == b"ftyp" {
            let brands = &cursor[header..size];
            sequence = brands.get(..4) == Some(b"avis")
                || brands
                    .get(8..)
                    .is_some_and(|names| names.chunks_exact(4).any(|b| b == b"avis"));
            break;
        }
        cursor = &cursor[size..];
    }
    if !sequence {
        return Ok(None);
    }
    let mut decoder =
        avif_rust::StrictAvifSequenceDecoder::new(data, avif_limits(64 << 20, 512 << 20)?)?;
    use avif_rust::AvifRepetitionCount;
    let loops = match decoder.repetition_count() {
        AvifRepetitionCount::Infinite => LoopCount::Infinite,
        AvifRepetitionCount::Unknown => LoopCount::Finite(std::num::NonZeroU32::MIN),
        AvifRepetitionCount::Finite(n) => {
            LoopCount::Finite(std::num::NonZeroU32::new(n.saturating_add(1)).unwrap())
        }
    };
    let frames = std::iter::from_fn(move || {
        next_avif(&mut decoder)
            .transpose()
            .map(|result| result.map_err(|e| image::ImageError::IoError(std::io::Error::other(e))))
    });
    Ok(Some((loops, Frames::new(Box::new(frames)))))
}

pub(super) fn thumbnail(dir: &Path, file: &str) -> Result<ColorImage> {
    let source = Source::load(dir, file)?;
    let image = DynamicImage::ImageRgba8(source.image)
        .resize_to_fill(160, 96, image::imageops::FilterType::Triangle)
        .into_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [160, 96],
        image.as_raw(),
    ))
}
struct Animation {
    avif: bool,
    data: Arc<[u8]>,
    frames: Frames<'static>,
    loops: LoopCount,
    displayed: usize,
    delay: Duration,
}
fn sequence(data: Arc<[u8]>, avif: bool) -> Result<Option<(LoopCount, Frames<'static>)>> {
    if avif {
        return avif_sequence(&data);
    }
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
                self.frames = sequence(self.data.clone(), self.avif)?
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
        let avif = file.ends_with(".avif");
        let img = if let Some((loops, frames)) = sequence(data.clone(), avif)? {
            let mut a = Animation {
                avif,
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
        let preview = crate::files::decode_image(&bytes, 2).unwrap();
        assert_eq!(preview.size, [2, 2]);
        let image = decode(&bytes, true).unwrap().into_rgba8();
        assert_eq!(image.dimensions(), (4, 4));
        let pixel = image[(0, 0)];
        assert!(pixel[0] > 180 && pixel[1] < 60 && pixel[2] < 60);
    }
    #[test]
    fn avif_sequence_advances_with_track_timing_and_stops_after_its_declared_loop() {
        let dir = tempfile::tempdir().unwrap();
        let file = "1111111111111111.avif";
        fs::write(
            dir.path().join(file),
            include_bytes!("../qa/fixtures/background-sequence.avif"),
        )
        .unwrap();
        assert_eq!(thumbnail(dir.path(), file).unwrap().size, [160, 96]);
        let mut source = Source::load(dir.path(), file).unwrap();
        assert_eq!(
            source.animation.as_ref().unwrap().delay,
            Duration::from_millis(100)
        );
        assert!(source.image[(0, 0)][0] > 200);
        source.advance(1).unwrap();
        assert_eq!(
            source.animation.as_ref().unwrap().delay,
            Duration::from_millis(200)
        );
        assert!(source.image[(0, 0)][2] > 200);
        source.advance(2).unwrap();
        assert!(source.animation.is_none());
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
