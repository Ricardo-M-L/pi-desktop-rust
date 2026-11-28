//! Capture only the surface that remained visible across the window's screenshot request.
use crate::app::{App, Dock};
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, ColorImage, Rect};
use image::{ImageEncoder, codecs::jpeg::JpegEncoder};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Captures {
    queue: VecDeque<Job>,
}
struct Job {
    chat: usize,
    id: String,
    call: String,
    version: i64,
    summary: Value,
    deadline: Instant,
    stage: Stage,
}
enum Stage {
    Paint,
    Window(Region),
    Encode(Receiver<Option<String>>),
}
#[derive(Clone, Copy, PartialEq)]
struct Region {
    rect: Rect,
    viewport: Rect,
    scale: f32,
}
struct Ticket(String);

impl Region {
    fn crop(&self, image: &ColorImage) -> Option<image::RgbImage> {
        let s = self.scale;
        if !s.is_finite() || s <= 0. || !self.viewport.contains_rect(self.rect) {
            return None;
        }
        let expected = self.viewport.size() * s;
        if (expected.x - image.size[0] as f32).abs() > 1.
            || (expected.y - image.size[1] as f32).abs() > 1.
        {
            return None;
        }
        // Round inward so a partial border pixel cannot reveal the next panel.
        let a = (self.rect.min - self.viewport.min) * s;
        let b = (self.rect.max - self.viewport.min) * s;
        let (x, y) = (a.x.ceil() as usize, a.y.ceil() as usize);
        let (end_x, end_y) = (b.x.floor() as usize, b.y.floor() as usize);
        if end_x > image.size[0] || end_y > image.size[1] || x >= end_x || y >= end_y {
            return None;
        }
        let (w, h) = (end_x - x, end_y - y);
        if w.checked_mul(h)? > 8 * 1024 * 1024 {
            return None;
        }
        let mut rgb = Vec::with_capacity(w * h * 3);
        for row in image.pixels.chunks_exact(image.size[0]).skip(y).take(h) {
            for px in &row[x..end_x] {
                rgb.extend_from_slice(&px.to_array()[..3]);
            }
        }
        image::RgbImage::from_raw(w.try_into().ok()?, h.try_into().ok()?, rgb)
    }
}
fn encode(pixels: image::RgbImage) -> Option<String> {
    let (w, h) = pixels.dimensions();
    let shrunk;
    let pixels = if w > 1024 || h > 2048 {
        let scale = (1024. / w as f32).min(2048. / h as f32);
        shrunk = image::imageops::resize(
            &pixels,
            (w as f32 * scale).round().max(1.) as u32,
            (h as f32 * scale).round().max(1.) as u32,
            image::imageops::FilterType::Triangle,
        );
        &shrunk
    } else {
        &pixels
    };
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 78)
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(STANDARD.encode(out))
}

impl App {
    pub(crate) fn canvas_screenshot(
        &mut self,
        chat: usize,
        args: &Value,
        ctx: &egui::Context,
        call_id: &str,
        summary: &Value,
    ) -> bool {
        if self.selected != Some(chat)
            || !self.dock.shows(Dock::Canvas)
            || self.canvas.captures.queue.len() >= 4
        {
            return false;
        }
        let Some(store) = &self.canvas.model else {
            return false;
        };
        let Some(target) = args["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(store.active_surface_id.as_deref())
            .or_else(|| summary["surfaces"][0]["id"].as_str())
        else {
            return false;
        };
        let Some(surface) = store.get(target).filter(|s| {
            self.canvas.view.devices.agent_capture_allowed(s)
                && s.visible(self.chats[chat].file.as_deref())
        }) else {
            return false;
        };
        self.canvas.captures.queue.push_back(Job {
            chat,
            id: target.into(),
            call: call_id.into(),
            version: surface.updated_at,
            summary: summary.clone(),
            deadline: Instant::now() + Duration::from_secs(3),
            stage: Stage::Paint,
        });
        ctx.request_repaint();
        true
    }
    pub(crate) fn finish_canvas_captures(&mut self, ctx: &egui::Context, overlay: bool) {
        let Some(mut job) = self.canvas.captures.queue.pop_front() else {
            return;
        };
        let owns = self
            .chats
            .get(job.chat)
            .and_then(|c| c.worker.as_ref())
            .is_some_and(|w| w.canvas_calls.contains(&job.call));
        if !owns {
            if !self.canvas.captures.queue.is_empty() {
                ctx.request_repaint();
            }
            return;
        }
        let visible = !overlay
            && self.selected == Some(job.chat)
            && self.dock.shows(Dock::Canvas)
            && self.canvas_enabled(job.chat)
            && self
                .canvas
                .model
                .as_ref()
                .and_then(|m| m.get(&job.id))
                .is_some_and(|s| {
                    self.canvas.view.devices.agent_capture_allowed(s)
                        && s.updated_at == job.version
                        && s.visible(self.chats[job.chat].file.as_deref())
                });
        let region = self
            .canvas
            .rects
            .get(&job.id)
            .filter(|(r, v)| {
                visible
                    && *v == job.version
                    && r.is_finite()
                    && r.width() >= 16.
                    && r.height() >= 16.
            })
            .map(|(r, _)| Region {
                rect: *r,
                viewport: ctx.viewport_rect(),
                scale: ctx.pixels_per_point(),
            });
        let mut jpeg = None;
        let mut waiting = region.is_none()
            && visible
            && matches!(job.stage, Stage::Paint)
            && Instant::now() < job.deadline
            && self
                .canvas
                .model
                .as_ref()
                .is_some_and(|s| s.grid || s.active_surface_id.as_deref() == Some(&job.id));
        if let Some(region) = region
            && Instant::now() < job.deadline
        {
            match &job.stage {
                Stage::Paint => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                        Ticket(job.call.clone()),
                    )));
                    job.stage = Stage::Window(region);
                    waiting = true;
                }
                Stage::Window(requested) if *requested == region => {
                    let image = ctx.input(|i| {
                        i.events.iter().find_map(|e| {
                            if let egui::Event::Screenshot {
                                viewport_id,
                                user_data,
                                image,
                            } = e
                                && *viewport_id == egui::ViewportId::ROOT
                                && user_data
                                    .data
                                    .as_ref()
                                    .and_then(|d| d.downcast_ref::<Ticket>())
                                    .is_some_and(|t| t.0 == job.call)
                            {
                                Some(image.clone())
                            } else {
                                None
                            }
                        })
                    });
                    if let Some(image) = image {
                        if let Some(rgb) = region.crop(&image) {
                            let (tx, rx) = mpsc::sync_channel(1);
                            let wake = ctx.clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(encode(rgb));
                                wake.request_repaint();
                            });
                            job.stage = Stage::Encode(rx);
                            waiting = true;
                        }
                    } else {
                        waiting = true;
                    }
                }
                Stage::Encode(result) => match result.try_recv() {
                    Ok(image) => jpeg = image,
                    Err(TryRecvError::Empty) => waiting = true,
                    Err(TryRecvError::Disconnected) => {}
                },
                _ => {}
            }
        }
        if waiting {
            ctx.request_repaint_after(job.deadline.saturating_duration_since(Instant::now()));
            self.canvas.captures.queue.push_front(job);
        } else {
            let result = if let Some(data) = jpeg {
                json!({"content":[{"type":"text","text":job.summary.to_string()},{"type":"image","mimeType":"image/jpeg","data":data}]})
            } else {
                job.summary
            };
            self.reply_canvas(job.chat, &job.call, Ok(result));
            if !self.canvas.captures.queue.is_empty() {
                ctx.request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canvas_screenshot_crops_inward_and_encodes_only_matching_viewport_pixels() {
        let viewport = Rect::from_min_size(egui::pos2(4., 5.), egui::vec2(110., 70.));
        let rect = Rect::from_min_max(egui::pos2(14.2, 16.4), egui::pos2(84.7, 55.75));
        let region = Region {
            rect,
            viewport,
            scale: 2.,
        };
        let mut image = ColorImage::filled([220, 140], egui::Color32::RED);
        for y in 23..101 {
            for x in 21..161 {
                image[(x, y)] = egui::Color32::GREEN;
            }
        }
        let crop = region.crop(&image).unwrap();
        assert_eq!(crop.dimensions(), (140, 78));
        assert!(crop.pixels().all(|p| p.0 == [0, 255, 0]));
        let jpeg = STANDARD.decode(encode(crop).unwrap()).unwrap();
        let decoded = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (140, 78));
        assert!(decoded.pixels().all(|p| p[0] < 4 && p[1] > 250 && p[2] < 4));
        assert!(
            Region {
                scale: 1.,
                ..region
            }
            .crop(&image)
            .is_none()
        );
        assert!(
            Region {
                rect: rect.translate(egui::vec2(90., 0.)),
                ..region
            }
            .crop(&image)
            .is_none()
        );
    }
}
