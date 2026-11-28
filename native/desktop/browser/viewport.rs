//! Browser viewport preferences use CSS pixels regardless of the display's backing scale.
use crate::storage;
use anyhow::Result;
use eframe::egui;
use serde::Serialize;
use serde_json::Value;
use std::{path::Path, sync::mpsc};

const KEY: &[u8] = b"_file://\0\x01pi-browser-viewport-v1";

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Fit,
    Fixed {
        width: u32,
        height: u32,
    },
}
impl Mode {
    pub(crate) fn fixed(width: f64, height: f64) -> Self {
        let clamp = |v: f64, min: f64, max: f64| {
            if v.is_finite() {
                v.clamp(min, max).round() as u32
            } else {
                min as u32
            }
        };
        Self::Fixed {
            width: clamp(width, 320., 3840.),
            height: clamp(height, 240., 2400.),
        }
    }
    fn parse(value: &Value) -> Self {
        if value["kind"] == "fixed" {
            Self::fixed(
                value["width"].as_f64().unwrap_or_default(),
                value["height"].as_f64().unwrap_or_default(),
            )
        } else {
            Self::Fit
        }
    }
    /// Returns the centered page rectangle and its scale relative to CSS pixels.
    pub(super) fn fit(self, area: egui::Rect) -> (egui::Rect, f64) {
        let Self::Fixed { width, height } = self else {
            return (area, 1.);
        };
        if area.width() <= 0. || area.height() <= 0. {
            return (area, 1.);
        }
        let scale = (f64::from(area.width()) / f64::from(width))
            .min(f64::from(area.height()) / f64::from(height))
            .min(1.);
        let size = egui::vec2(
            (f64::from(width) * scale).floor() as f32,
            (f64::from(height) * scale).floor() as f32,
        );
        let left = ((area.width() - size.x) * 0.5).floor();
        (
            egui::Rect::from_min_size(area.min + egui::vec2(left, 0.), size),
            scale,
        )
    }
}

#[derive(Default)]
pub(crate) struct Settings {
    pub(crate) mode: Mode,
    pub(crate) open: bool,
    pub(crate) dimensions: [String; 2],
    loaded: bool,
    migration: Option<mpsc::Receiver<Mode>>,
}
impl Settings {
    fn set_local(&mut self, mode: Mode) {
        self.mode = mode;
        if let Mode::Fixed { width, height } = mode {
            self.dimensions = [width.to_string(), height.to_string()];
        }
    }
    pub(crate) fn poll(&mut self, ctx: &egui::Context, dir: &Path) {
        if !self.loaded {
            self.loaded = true;
            let path = dir.join("native-browser/viewport.json");
            if path.exists() {
                self.set_local(
                    storage::read_json::<Value>(&path)
                        .ok()
                        .map_or(Mode::Fit, |v| Mode::parse(&v)),
                );
            } else {
                let old = dir.join("Local Storage/leveldb");
                if old.join("CURRENT").is_file() {
                    let (tx, rx) = mpsc::channel();
                    let ctx = ctx.clone();
                    self.migration = Some(rx);
                    let _ = std::thread::Builder::new()
                        .name("pi-browser-viewport-import".into())
                        .spawn(move || {
                            let saved = storage::chromium::read_item(&old, KEY, |raw| {
                                Ok(Mode::parse(&serde_json::from_str(
                                    &storage::chromium::text(raw)?,
                                )?))
                            });
                            if let Ok(mode) = saved {
                                let merged = storage::edit_json(&path, |disk: &mut Value| {
                                    if !path.try_exists()? {
                                        *disk = serde_json::to_value(mode.unwrap_or_default())?;
                                    }
                                    Ok(())
                                });
                                if let Ok(v) = merged {
                                    let _ = tx.send(Mode::parse(&v));
                                }
                            }
                            drop(tx);
                            ctx.request_repaint();
                        });
                }
            }
        }
        if let Some(rx) = &self.migration {
            match rx.try_recv() {
                Ok(mode) => {
                    self.migration = None;
                    self.set_local(mode);
                }
                Err(mpsc::TryRecvError::Disconnected) => self.migration = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
    pub(crate) fn save(&mut self, profile: &Path, mode: Mode) -> Result<()> {
        let path = profile.join("native-browser/viewport.json");
        self.migration.take();
        self.set_local(mode);
        storage::edit_json_from(&path, |_| Ok(mode), |_| Ok(())).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn fixed_area_matches_reference_and_never_upscales() {
        let area = egui::Rect::from_min_size(egui::pos2(17., 30.), egui::vec2(843., 512.));
        let (rect, zoom) = Mode::fixed(1280., 800.).fit(area);
        assert_eq!(
            rect,
            egui::Rect::from_min_size(egui::pos2(29., 30.), egui::vec2(819., 512.))
        );
        assert_eq!(zoom, 0.64);
        let (rect, zoom) = Mode::fixed(320., 240.).fit(area);
        assert_eq!(rect.min, egui::pos2(278., 30.));
        assert_eq!(rect.size(), egui::vec2(320., 240.));
        assert_eq!(zoom, 1.);
        assert_eq!(Mode::Fit.fit(area), (area, 1.));
        assert_eq!(
            Mode::parse(&json!({"kind":"fixed","width":1,"height":2470})),
            Mode::fixed(320., 2400.)
        );
        assert_eq!(
            Mode::fixed(f64::NAN, 256.5),
            Mode::Fixed {
                width: 320,
                height: 257
            }
        );
    }
    #[test]
    fn imports_chromium_viewport_once_and_keeps_a_native_choice() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Local Storage/leveldb");
        std::fs::create_dir_all(&old).unwrap();
        let mut db = rusty_leveldb::DB::open(&old, rusty_leveldb::Options::default()).unwrap();
        let payload = br#"{"kind":"fixed","width":1350,"height":810}"#;
        let raw = [&[1u8][..], payload].concat();
        db.put(KEY, &raw).unwrap();
        db.flush().unwrap();
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        settings.poll(&ctx, dir.path());
        let mode = settings
            .migration
            .as_ref()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(4))
            .unwrap();
        assert_eq!(mode, Mode::fixed(1350., 810.));
        assert_eq!(db.get(KEY).as_deref(), Some(raw.as_slice()));
        settings.save(dir.path(), Mode::Fit).unwrap();
        let mut again = Settings::default();
        again.poll(&ctx, dir.path());
        assert_eq!(again.mode, Mode::Fit);
        assert!(again.migration.is_none());
    }
}
