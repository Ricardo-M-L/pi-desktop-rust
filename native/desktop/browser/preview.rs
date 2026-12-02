//! Webview child windows are hidden under egui popups. Keep the page visible behind the menu.
use super::{Browser, sleep::View, snapshot};
use eframe::egui::{self, Color32, Rect, TextureHandle, Ui};
use std::sync::mpsc::{self, Receiver};

pub(super) struct Preview {
    view: View,
    revision: u64,
    visual: u64,
    zoom: f64,
    dark: bool,
    bounds: [usize; 2],
    ready: Receiver<TextureHandle>,
    texture: Option<TextureHandle>,
}

impl Preview {
    #[cfg(feature = "qa-input")]
    pub(super) fn ready(&self) -> bool {
        self.texture.is_some()
    }
}

impl Browser {
    pub(crate) fn paint_popup_preview(&mut self, ui: &Ui, area: Rect) {
        if !area.is_positive() {
            return;
        }
        let Some(tab) = self.selected() else { return };
        if tab.loading || tab.url == crate::browser_store::BLANK {
            self.preview = None;
            return;
        }
        let bounds = [
            area.width().round() as usize,
            area.height().round() as usize,
        ];
        let (view, revision, zoom) = (tab.view_id(), tab.document.revision(), tab.zoom);
        let visual = tab.document.visual_revision();
        let dark = ui.visuals().dark_mode;
        let matches = self.preview.as_ref().is_some_and(|p| {
            p.view == view
                && p.revision == revision
                && p.visual == visual
                && (self.resizing || p.bounds == bounds)
                && p.zoom == zoom
                && p.dark == dark
        });
        if !matches {
            let Some(webview) = tab.view.as_ref() else {
                return;
            };
            let _ = webview.evaluate_script(include_str!("share/watch-preview.js"));
            let (tx, ready) = mpsc::channel();
            let ctx = ui.ctx().clone();
            let scale = ctx.pixels_per_point();
            let max = 1600.;
            let w = (area.width() * scale).min(max).max(1.) as u32;
            let h = (area.height() * scale).min(max).max(1.) as u32;
            let result = snapshot::read(webview, move |result| {
                let Ok(image) = result else { return };
                let rgba = if image.width() > w || image.height() > h {
                    image.thumbnail(w, h).into_rgba8()
                } else {
                    image.into_rgba8()
                };
                let dims = [rgba.width() as usize, rgba.height() as usize];
                let texture = ctx.load_texture(
                    "browser menu preview",
                    egui::ColorImage::from_rgba_unmultiplied(dims, rgba.as_raw()),
                    egui::TextureOptions::LINEAR,
                );
                if tx.send(texture).is_ok() {
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
            });
            if result.is_err() {
                self.preview = None;
                return;
            }
            #[cfg(feature = "qa-input")]
            {
                self.preview_captures += 1;
            }
            self.preview = Some(Preview {
                view,
                revision,
                visual,
                zoom,
                dark,
                bounds,
                ready,
                texture: None,
            });
        }
        let Some(preview) = &mut self.preview else {
            return;
        };
        if preview.texture.is_none() {
            preview.texture = preview.ready.try_recv().ok();
        }
        if let Some(texture) = &preview.texture {
            ui.painter().image(
                texture.id(),
                area,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
        }
    }
}
