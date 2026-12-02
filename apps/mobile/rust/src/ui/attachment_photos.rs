use super::attachment_preview::{self, Decoder, Preview};
use eframe::egui;
use serde_json::Value;
use std::{collections::VecDeque, sync::Arc};

struct Entry {
    path: String,
    thumb: Option<egui::TextureHandle>,
    bytes: Option<Arc<Value>>,
}
#[derive(Default)]
pub(super) struct Photos {
    entries: VecDeque<Entry>,
    loading: Option<Preview>,
    source: Option<Arc<Value>>,
    last_viewed: Option<Preview>,
}
pub(super) fn is_photo(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["png", "jpg", "jpeg", "webp", "bmp", "gif", "heic", "heif"]
            .iter()
            .any(|format| format.eq_ignore_ascii_case(ext))
    })
}
impl Photos {
    pub fn open(&mut self, path: &str, link: Option<&super::Network>) -> Preview {
        if let Some(existing) = self.reopen(path) {
            return existing;
        }
        let mut p = Preview::new(path);
        if let Some(data) = self.cached(path) {
            p.receive(Ok(data));
        } else if !self.loading(path)
            && let Some(link) = link
        {
            link.request("attachment.get", serde_json::json!({"path":path}));
        }
        p
    }
    pub fn reopen(&mut self, path: &str) -> Option<Preview> {
        if self.last_viewed.as_ref().is_some_and(|p| p.path == path) {
            self.last_viewed.take()
        } else {
            None
        }
    }
    pub fn remember(&mut self, mut preview: Preview) {
        if preview
            .texture
            .as_ref()
            .is_some_and(|t| t.byte_size() <= 4 * 1024 * 1024)
        {
            preview.reset_zoom();
            self.last_viewed = Some(preview);
        }
    }
    pub fn loading(&self, path: &str) -> bool {
        self.loading.as_ref().is_some_and(|p| p.path == path)
    }
    pub fn receive(&mut self, path: &str, result: &Result<Arc<Value>, String>) {
        if let Some(p) = self.loading.as_mut().filter(|p| p.path == path) {
            self.source = result.as_ref().ok().cloned();
            p.receive(result.clone());
        }
    }
    pub fn cached(&self, path: &str) -> Option<Arc<Value>> {
        if self.loading(path) {
            return self.source.clone();
        }
        self.entries.iter().find(|e| e.path == path)?.bytes.clone()
    }
    pub fn advance(&mut self, ctx: &egui::Context, worker: &mut Decoder) {
        let Some(p) = &mut self.loading else { return };
        p.advance(ctx, worker);
        if !p.finished() {
            return;
        }
        let p = self.loading.take().unwrap();
        self.entries.push_back(Entry {
            path: p.path,
            thumb: p.texture,
            bytes: self.source.take(),
        });
        while self.entries.len() > 40 {
            self.entries.pop_front();
        }
        // Keep recent uploads cheap to reopen. Older images retain only their display thumbnail.
        let mut budget = 8 * 1024 * 1024;
        for e in self.entries.iter_mut().rev() {
            let cost = e
                .bytes
                .as_ref()
                .and_then(|v| v["data"].as_str())
                .map_or(0, str::len);
            if cost > budget {
                e.bytes = None
            } else {
                budget -= cost
            }
        }
        ctx.request_repaint();
    }
    pub fn tile(
        &mut self,
        ui: &mut egui::Ui,
        path: &str,
        width: f32,
        request: &mut Option<String>,
    ) -> bool {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, width), egui::Sense::click());
        let name = attachment_preview::label(path);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.as_ref())
        });
        let entry = self.entries.iter().find(|e| e.path == path);
        if ui.is_rect_visible(rect) {
            ui.painter()
                .rect_filled(rect, 10., ui.visuals().extreme_bg_color);
            if let Some(tex) = entry.and_then(|e| e.thumb.as_ref()) {
                let size = tex.size_vec2();
                let fit = (width / size.x).min(width / size.y);
                egui::Image::new(tex)
                    .corner_radius(8)
                    .paint_at(ui, egui::Rect::from_center_size(rect.center(), size * fit));
            } else {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "▧",
                    egui::FontId::proportional(23.),
                    ui.visuals().weak_text_color(),
                );
                if entry.is_none() && self.loading.is_none() {
                    self.loading = Some(Preview::thumbnail(path));
                    *request = Some(path.to_owned());
                }
            }
            ui.painter().rect_stroke(
                rect,
                10.,
                ui.visuals().widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        response.on_hover_text(name.as_ref()).clicked()
    }
}
