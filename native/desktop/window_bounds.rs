//! Store normal outer bounds in the same logical screen coordinates as Electron.
//! eframe creates a content-sized window. Measure the platform decorations once it is mapped.
use crate::app::App;
use eframe::egui;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MINIMUM: egui::Vec2 = egui::vec2(900., 600.);
const DEFAULT_SIZE: egui::Vec2 = egui::vec2(1200., 800.);
const SAVE_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    size: egui::Vec2,
    position: Option<egui::Pos2>,
}

impl Bounds {
    fn read(value: Option<&Value>) -> Option<Self> {
        let value = value?;
        let field = |key: &str| {
            let v = value.get(key)?.as_f64()?.round();
            (v >= i32::MIN as f64 && v <= i32::MAX as f64).then_some(v as f32)
        };
        let size = egui::vec2(field("width")?, field("height")?);
        if size.x < MINIMUM.x || size.y < MINIMUM.y {
            return None;
        }
        let position = field("x").zip(field("y")).map(|(x, y)| egui::pos2(x, y));
        Some(Self { size, position })
    }

    fn value(self) -> Value {
        let mut value = json!({"width":self.size.x as i32,"height":self.size.y as i32});
        if let Some(p) = self.position {
            value["x"] = json!(p.x as i32);
            value["y"] = json!(p.y as i32);
        }
        value
    }
}

pub(crate) struct WindowBounds {
    saved: Option<Bounds>,
    normal: Option<Bounds>,
    initial: bool,
    due: Option<Instant>,
}

impl WindowBounds {
    pub fn new(value: Option<&Value>) -> Self {
        Self {
            saved: Bounds::read(value),
            normal: None,
            initial: true,
            due: None,
        }
    }

    pub fn viewport(&self) -> egui::ViewportBuilder {
        let mut builder = egui::ViewportBuilder::default()
            .with_title("pi Desktop")
            .with_app_id("com.pi.desktop")
            .with_inner_size(self.saved.map_or(DEFAULT_SIZE, |b| b.size))
            .with_min_inner_size([680., 420.]);
        if let Some(p) = self.saved.and_then(|b| b.position) {
            builder = builder.with_position(p);
        }
        builder
    }

    fn observe(&mut self, ctx: &egui::Context) -> Option<Bounds> {
        let (outer, inner, normal) = ctx.input(|i| {
            let v = i.viewport();
            (
                v.outer_rect,
                v.inner_rect,
                v.minimized != Some(true)
                    && v.maximized != Some(true)
                    && v.fullscreen != Some(true),
            )
        });
        if !normal {
            return None;
        }
        let scale = ctx.zoom_factor();
        let chrome = outer.zip(inner).map_or(egui::Vec2::ZERO, |(o, i)| {
            (o.size() - i.size()).max(egui::Vec2::ZERO)
        });
        // Wayland leaves screen positions to the compositor. Its content size can still be restored.
        let size = outer.map_or_else(|| ctx.viewport_rect().size(), |r| r.size()) * scale;
        if !size.is_finite() || size.x < 1. || size.y < 1. {
            return None;
        }
        let bounds = Bounds {
            size: egui::vec2(size.x.round(), size.y.round()),
            position: outer
                .map(|r| egui::pos2((r.min.x * scale).round(), (r.min.y * scale).round()))
                .or_else(|| self.saved.and_then(|b| b.position)),
        };
        if self.initial {
            self.initial = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
                (MINIMUM / scale - chrome).max(egui::vec2(1., 1.)),
            ));
            // The OS can clamp a large saved window to the current monitor. Correct only
            // the decorations, without insisting that it exceed the available screen.
            let wanted = self.saved.map_or(DEFAULT_SIZE, |b| b.size);
            let content = (wanted.min(bounds.size) / scale - chrome).max(egui::vec2(1., 1.));
            if (bounds.size - wanted).length_sq() > 0.5 && chrome != egui::Vec2::ZERO {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(content));
                ctx.request_repaint();
                return None;
            }
        }
        if bounds.size.x < MINIMUM.x || bounds.size.y < MINIMUM.y {
            return None;
        }
        let now = Instant::now();
        if self.normal != Some(bounds) {
            self.normal = Some(bounds);
            self.due = (self.saved != self.normal).then_some(now + SAVE_DELAY);
        }
        if let Some(due) = self.due {
            if now < due {
                ctx.request_repaint_after(due - now);
            } else {
                self.due = None;
                return Some(bounds);
            }
        }
        None
    }
}

impl App {
    pub(crate) fn track_window_bounds(&mut self, ctx: &egui::Context) {
        if let Some(bounds) = self.window_bounds.as_mut().and_then(|w| w.observe(ctx)) {
            self.persist_window_bounds(bounds);
        }
    }

    pub(crate) fn flush_window_bounds(&mut self) {
        if let Some(w) = &self.window_bounds
            && w.normal != w.saved
            && let Some(bounds) = w.normal
        {
            self.persist_window_bounds(bounds);
        }
    }

    fn persist_window_bounds(&mut self, bounds: Bounds) {
        match self.setting("windowBounds", bounds.value()) {
            Ok(()) => {
                if let Some(w) = self.window_bounds.as_mut() {
                    w.saved = Some(bounds);
                }
            }
            Err(e) => self.error = format!("Cannot save window bounds: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_electron_outer_bounds_including_negative_screen_origins() {
        let saved = json!({"width":1200.4,"height":799.6,"x":-1290,"y":-8});
        let b = Bounds::read(Some(&saved)).unwrap();
        assert_eq!(
            b.value(),
            json!({"width":1200,"height":800,"x":-1290,"y":-8})
        );
        assert_eq!(
            WindowBounds::new(Some(&b.value())).viewport().position,
            b.position
        );
        assert!(Bounds::read(Some(&json!({"width":600,"height":400}))).is_none());
        assert_eq!(
            Bounds::read(Some(&json!({"width":1000,"height":640,"x":43})))
                .unwrap()
                .position,
            None
        );
    }
}
