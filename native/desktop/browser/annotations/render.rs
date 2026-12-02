use super::{Element, Page, Target, Tool};
use crate::app::Lang;
use anyhow::{Context, Result, ensure};
use eframe::egui::{Pos2, Rect, Vec2};
use image::{Rgba, RgbaImage, imageops};
use resvg::tiny_skia::{FillRule, Paint, PathBuilder, PixmapMut, Stroke as Pen, Transform};

#[derive(Clone, Copy)]
pub(super) struct Stroke {
    pub tool: Tool,
    pub start: Pos2,
    pub end: Pos2,
    pub frame: u64,
}

pub(super) struct Item {
    pub target: Target,
    pub comment: String,
    pub frame: u64,
    pub crop: RgbaImage,
}

pub(crate) struct Export {
    pub text: String,
    pub(super) items: Vec<Item>,
}

fn point(p: Pos2, size: Vec2) -> Pos2 {
    (p.to_vec2() * size).to_pos2()
}

fn shape(tool: Tool, a: Pos2, b: Pos2) -> Option<resvg::tiny_skia::Path> {
    let rect = Rect::from_two_pos(a, b);
    let mut path = PathBuilder::new();
    let skinny = || {
        resvg::tiny_skia::Rect::from_xywh(
            rect.left(),
            rect.top(),
            rect.width().max(0.1),
            rect.height().max(0.1),
        )
    };
    match tool {
        Tool::Select | Tool::Rect => path.push_rect(skinny()?),
        Tool::Ellipse => path.push_oval(skinny()?),
        Tool::Arrow => {
            path.move_to(a.x, a.y);
            path.line_to(b.x, b.y);
        }
    }
    path.finish()
}

pub(super) fn arrow_head(a: Pos2, b: Pos2, length: f32) -> [Pos2; 3] {
    let direction = (a - b).normalized() * length;
    let rotate = eframe::egui::emath::Rot2::from_angle(std::f32::consts::FRAC_PI_6);
    [b, b + rotate * direction, b + rotate.inverse() * direction]
}

pub(super) fn crop(
    image: &RgbaImage,
    logical: Vec2,
    target: &Target,
    mark_target: bool,
    strokes: impl Iterator<Item = Stroke>,
) -> Result<RgbaImage> {
    let pixels = Vec2::new(image.width() as f32, image.height() as f32);
    let bounds = target.rect();
    let scale = pixels / logical.max(Vec2::splat(1.));
    let padding = Vec2::splat(32.);
    let lo = (point(bounds.min, logical).to_vec2() - padding) * scale;
    let hi = (point(bounds.max, logical).to_vec2() + padding) * scale;
    let left = lo.x.floor().clamp(0., pixels.x - 1.) as u32;
    let top = lo.y.floor().clamp(0., pixels.y - 1.) as u32;
    let right = hi.x.ceil().clamp((left + 1) as f32, pixels.x) as u32;
    let bottom = hi.y.ceil().clamp((top + 1) as f32, pixels.y) as u32;
    let mut cropped = imageops::crop_imm(image, left, top, right - left, bottom - top).to_image();
    let (w, h) = cropped.dimensions();
    let mut canvas =
        PixmapMut::from_bytes(cropped.as_mut(), w, h).context("Invalid annotation crop")?;
    let local = |p| point(p, pixels) - Vec2::new(left as f32, top as f32);
    let mut red = Paint::default();
    red.set_color_rgba8(239, 68, 68, 255);
    red.anti_alias = true;
    let scale = (pixels.x / logical.x.max(1.)).max(1.);
    let mut draw = |tool: Tool, start: Pos2, end: Pos2, width: f32| {
        let (a, b) = (local(start), local(end));
        if let Some(path) = shape(tool, a, b) {
            let pen = Pen {
                width: width * scale,
                line_cap: resvg::tiny_skia::LineCap::Round,
                line_join: resvg::tiny_skia::LineJoin::Round,
                ..Default::default()
            };
            canvas.stroke_path(&path, &red, &pen, Transform::identity(), None);
        }
        if tool == Tool::Arrow {
            let [p, q, r] = arrow_head(a, b, 10. * scale);
            let mut path = PathBuilder::new();
            path.move_to(p.x, p.y);
            path.line_to(q.x, q.y);
            path.line_to(r.x, r.y);
            path.close();
            if let Some(path) = path.finish() {
                canvas.fill_path(&path, &red, FillRule::Winding, Transform::identity(), None);
            }
        }
    };
    if mark_target {
        match target {
            Target::Elements(elements) => {
                for e in elements {
                    let r = e.rect();
                    draw(Tool::Rect, r.min, r.max, 2.);
                }
            }
            Target::Area(r) => draw(Tool::Rect, r.min, r.max, 2.),
        }
    }
    for stroke in strokes {
        draw(stroke.tool, stroke.start, stroke.end, 2.5);
    }
    Ok(cropped)
}

fn describe(el: &Element) -> String {
    let mut tag = format!("<{}", el.tag);
    if !el.id.is_empty() {
        tag.push('#');
        tag.push_str(&el.id);
    }
    for class in el.classes.iter().take(2) {
        tag.push('.');
        tag.push_str(class);
    }
    tag.push('>');
    let name = if el.name.is_empty() {
        &el.text
    } else {
        &el.name
    };
    if !name.is_empty() {
        tag.push_str(&format!(" \"{name}\""));
    }
    let location = el
        .components
        .first()
        .into_iter()
        .chain(el.source_hints.first())
        .cloned()
        .collect::<Vec<_>>()
        .join(" · ");
    if !location.is_empty() {
        tag.push_str(&format!(" ({location})"));
    }
    format!("{tag} [{}]", el.selector)
}

pub(super) fn comment(target: &Target, note: &str) -> String {
    if let Target::Elements(elements) = target
        && elements.len() > 1
    {
        let selectors = elements[1..]
            .iter()
            .map(|e| e.selector.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return format!(
            "[+{} elements: {selectors}] {}",
            elements.len() - 1,
            note.trim()
        )
        .trim_end()
        .to_owned();
    }
    note.trim().to_owned()
}

impl Export {
    pub(super) fn new(page: &Page, items: Vec<Item>, logical: Vec2, lang: Lang) -> Self {
        let label = lang.t("Browser annotations", "浏览器批注", "Аннотации браузера");
        let title = if page.title.is_empty() {
            &page.url
        } else {
            &page.title
        };
        let mut text = format!("[{label}] {title} — {}", page.url);
        for (i, item) in items.iter().enumerate() {
            let target = match &item.target {
                Target::Elements(elements) => elements.first().map(describe).unwrap_or_default(),
                Target::Area(r) => {
                    let size = r.size() * logical;
                    let p = point(r.min, logical);
                    format!(
                        "{} {}×{} @ ({}, {})",
                        lang.t("Area", "区域", "Область"),
                        size.x.round() as i32,
                        size.y.round() as i32,
                        p.x.round() as i32,
                        p.y.round() as i32
                    )
                }
            };
            let note = if item.comment.is_empty() {
                lang.t("(no comment)", "（无评论）", "(без комментария)")
            } else {
                &item.comment
            };
            text.push_str(&format!("\n{}. {target}: {note}", i + 1));
        }
        Self { text, items }
    }
    pub(crate) fn image(self) -> Result<RgbaImage> {
        let width = self
            .items
            .iter()
            .map(|item| item.crop.width())
            .max()
            .context("No annotations")?
            .min(1000);
        let heights: Vec<_> = self
            .items
            .iter()
            .map(|item| {
                let (w, h) = item.crop.dimensions();
                if w <= width {
                    h
                } else {
                    ((h as f64 * width as f64 / w as f64).round() as u32).max(1)
                }
            })
            .collect();
        let full = heights
            .iter()
            .try_fold(0u32, |sum, h| sum.checked_add(*h)?.checked_add(44))
            .context("Annotation image is too large")?
            - 16;
        ensure!(
            u64::from(width) * u64::from(full) * 4 <= crate::clipboard::MAX_BITMAP_BYTES as u64,
            "Annotations exceed the supported image size"
        );
        let mut sheet = RgbaImage::from_pixel(width, full, Rgba([255, 255, 255, 255]));
        let mut y = 0;
        for (idx, (item, h)) in self.items.into_iter().zip(heights).enumerate() {
            draw_label(&mut sheet, y, idx + 1, &item.comment)?;
            let cropped = if item.crop.width() > width {
                imageops::resize(&item.crop, width, h, imageops::FilterType::Triangle)
            } else {
                item.crop
            };
            imageops::overlay(&mut sheet, &cropped, 0, i64::from(y + 28));
            y += 28 + h + 16;
        }
        Ok(sheet)
    }
}

fn draw_label(sheet: &mut RgbaImage, y: u32, index: usize, note: &str) -> Result<()> {
    let width = sheet.width();
    let escaped = note
        .chars()
        .take(90)
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="28"><rect width="100%" height="28" fill="white"/><rect y="2" width="36" height="22" fill="#ef4444"/><g font-family="sans-serif"><text x="6" y="18" fill="white" font-weight="bold" font-size="14">#{index}</text><text x="44" y="18" fill="#111827" font-size="13">{escaped}</text></g></svg>"##
    );
    let options = resvg::usvg::Options {
        fontdb: crate::theme_fonts::annotation_label_fonts(),
        ..Default::default()
    };
    let strip = crate::files::rasterize_svg(svg.as_bytes(), width.max(28), options)?;
    for (i, p) in strip.pixels.into_iter().enumerate() {
        sheet.put_pixel(i as u32 % width, y + i as u32 / width, Rgba(p.to_array()));
    }
    Ok(())
}
