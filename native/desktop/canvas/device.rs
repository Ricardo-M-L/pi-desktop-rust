//! Read-only viewing of a device explicitly chosen from the local ADB server.
mod adb;

use super::assets::Bitmap;
use super::store::Surface;
use crate::app::Lang;
use adb::{Adb, Frame, Job};
use eframe::egui::{self, Ui};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Device {
    pub serial: String,
    pub name: String,
    state: String,
}

struct Picker {
    listing: Option<Job<Vec<Device>>>,
    entries: Result<Vec<Device>, String>,
}
struct Stream {
    id: String,
    chosen: Device,
    owner: (Option<usize>, Option<PathBuf>),
    last_frame: Option<u64>,
    pending: Option<Job<Frame>>,
    bitmap: Option<Bitmap>,
    digest: Option<[u8; 20]>,
    paused: bool,
    error: Option<String>,
    due: Instant,
    unchanged: usize,
}

#[derive(Default)]
pub(super) struct Devices {
    suppressed: bool,
    adb: Option<Adb>,
    picker: Option<Picker>,
    stream: Option<Stream>,
}

impl Devices {
    pub(super) fn choose_button(&mut self, ui: &mut Ui, l: Lang) -> bool {
        let response = ui.button(l.t(
            "Choose Android device…",
            "选择 Android 设备…",
            "Выбрать Android-устройство…",
        ));
        #[cfg(feature = "qa-input")]
        crate::qa_input::target(ui.ctx(), "Choose Android device", response.rect.center());
        if response.clicked() {
            self.choose(ui.ctx());
        }
        response.clicked()
    }
    fn choose(&mut self, ctx: &egui::Context) {
        if self
            .picker
            .as_ref()
            .is_some_and(|panel| panel.listing.is_some())
        {
            return;
        }
        let result = Adb::locate();
        let mut picker = Picker {
            listing: None,
            entries: Ok(vec![]),
        };
        match result {
            Ok(adb) => {
                self.adb = Some(adb.clone());
                picker.listing = Some(Job::new(ctx, move |cancel| adb.list(cancel)));
            }
            Err(e) => {
                self.adb = None;
                picker.entries = Err(e.to_string());
            }
        }
        self.picker = Some(picker);
    }

    pub(super) fn picker(&mut self, ui: &mut Ui, l: Lang) -> Option<Device> {
        let missing_tool = self.adb.is_none();
        let panel = self.picker.as_mut()?;
        if let Some(done) = panel.listing.as_ref().and_then(Job::take) {
            #[cfg(feature = "qa-input")]
            if let Ok(entries) = &done {
                println!("PI_CANVAS_DEVICE_LIST {}", entries.len());
            }
            panel.entries = done.map_err(|e| e.to_string());
            panel.listing = None;
        }
        let mut close = false;
        let mut refresh = false;
        let mut choice = None;
        ui.group(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(l.t("Android devices", "Android 设备", "Устройства Android"));
                refresh = ui
                    .add_enabled(
                        panel.listing.is_none(),
                        egui::Button::new(l.t("Refresh", "刷新", "Обновить")),
                    )
                    .clicked();
                close = ui.small_button(l.t("Cancel", "取消", "Отмена")).clicked();
            });
            if panel.listing.is_some() {
                ui.weak(l.t(
                    "Reading device list…",
                    "正在读取设备列表…",
                    "Чтение списка…",
                ));
                return;
            }
            match &panel.entries {
                Err(msg) => {
                    let text = if missing_tool {
                        l.t(
                            "ADB was not found. Install Android SDK Platform-Tools.",
                            "未找到 ADB。请安装 Android SDK Platform-Tools。",
                            "ADB не найден. Установите Android SDK Platform-Tools.",
                        )
                    } else {
                        msg
                    };
                    let _message = ui.colored_label(ui.visuals().error_fg_color, text);
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target(ui.ctx(), "ADB unavailable", _message.rect.center());
                }
                Ok(entries) if entries.is_empty() => {
                    let _empty = ui.weak(l.t("No devices found", "未发现设备", "Устройств нет"));
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target(ui.ctx(), "No ADB devices", _empty.rect.center());
                }
                Ok(entries) => {
                    for device in entries {
                        let ready = device.state == "device";
                        let mut label = format!("{}  ·  {}", device.name, device.serial);
                        if !ready {
                            label.push_str(&format!(" ({})", device.state));
                        }
                        let button = ui.add_enabled(ready, egui::Button::new(label));
                        #[cfg(feature = "qa-input")]
                        if ready {
                            crate::qa_input::target(
                                ui.ctx(),
                                &format!("Select ADB {}", device.serial),
                                button.rect.center(),
                            );
                        }
                        if button.clicked() {
                            choice = Some(device.clone());
                        }
                    }
                }
            }
        });
        if refresh {
            self.choose(ui.ctx());
        }
        if close || choice.is_some() {
            self.picker = None;
        }
        choice
    }

    pub(super) fn select(&mut self, device: Device, chat: Option<usize>, session: Option<&Path>) {
        if device.state != "device" {
            return;
        }
        self.stream = Some(Stream {
            id: format!("adb-{}", device.serial),
            chosen: device,
            owner: (chat, session.map(Path::to_owned)),
            last_frame: None,
            pending: None,
            bitmap: None,
            digest: None,
            paused: false,
            error: None,
            due: Instant::now(),
            unchanged: 0,
        });
    }

    pub(super) fn scope(&mut self, chat: Option<usize>, session: Option<&Path>) {
        if self
            .stream
            .as_ref()
            .is_some_and(|s| s.owner.0 != chat || s.owner.1.as_deref() != session)
        {
            self.stream = None;
        }
    }

    // Only the in-memory, user-selected surface can receive device pixels.
    pub(super) fn local(&self, s: &Surface) -> bool {
        self.stream.as_ref().is_some_and(|stream| {
            s.source == "user"
                && s.id.strip_prefix("adb-") == Some(&stream.chosen.serial)
                && s.payload["serial"].as_str() == Some(&stream.chosen.serial)
                && matches!(
                    s.payload["streamMode"].as_str(),
                    Some("adb-screencap" | "screencap")
                )
        })
    }

    pub(super) fn agent_capture_allowed(&self, s: &Surface) -> bool {
        s.kind != super::store::Kind::Html && !self.local(s)
    }

    pub(super) fn retain(&mut self, model: &super::store::Store) {
        if self
            .stream
            .as_ref()
            .is_some_and(|s| !model.get(&s.id).is_some_and(|surface| self.local(surface)))
        {
            self.stream = None;
        }
    }

    pub(super) fn finish(&mut self, ctx: &egui::Context, shown: bool, overlay: bool) {
        let suppressed = !shown || overlay;
        if self.suppressed && !suppressed && self.stream.is_some() {
            ctx.request_repaint();
        }
        self.suppressed = suppressed;
        if !shown {
            self.picker = None;
        }
        if let Some(s) = &mut self.stream {
            if !shown || overlay || s.last_frame != Some(ctx.cumulative_frame_nr()) {
                #[cfg(feature = "qa-input")]
                if s.pending.is_some() || s.bitmap.is_some() {
                    println!("PI_CANVAS_DEVICE_HIDDEN");
                }
                s.pending = None;
                s.bitmap = None;
                s.digest = None;
                s.due = Instant::now();
            }
        }
    }

    pub(super) fn view(&mut self, ui: &mut Ui, l: Lang) -> Option<Bitmap> {
        let s = self.stream.as_mut()?;
        s.last_frame = Some(ui.ctx().cumulative_frame_nr());
        let mut disconnect = false;
        let mut reconnect = false;
        ui.horizontal_wrapped(|ui| {
            if s.error.is_some() {
                let button = ui.button(l.t("Reconnect", "重新连接", "Подключить"));
                #[cfg(feature = "qa-input")]
                crate::qa_input::target(ui.ctx(), "Reconnect ADB", button.rect.center());
                reconnect = button.clicked();
            } else {
                let text = if s.paused {
                    l.t("Resume", "继续预览", "Продолжить")
                } else {
                    l.t("Pause", "暂停预览", "Пауза")
                };
                let button = ui.button(text);
                #[cfg(feature = "qa-input")]
                crate::qa_input::target(
                    ui.ctx(),
                    if s.paused { "Resume ADB" } else { "Pause ADB" },
                    button.rect.center(),
                );
                if button.clicked() {
                    s.paused = !s.paused;
                    s.pending = None;
                    s.due = Instant::now();
                }
            }
            let button = ui.button(l.t("Disconnect", "断开连接", "Отключить"));
            #[cfg(feature = "qa-input")]
            crate::qa_input::target(ui.ctx(), "Disconnect ADB", button.rect.center());
            disconnect = button.clicked();
        });
        if disconnect || reconnect {
            self.stream = None;
            if reconnect {
                self.choose(ui.ctx());
            }
            return None;
        }
        if let Some(done) = s.pending.as_ref().and_then(Job::take) {
            s.pending = None;
            match done {
                Ok(Frame::Same) => s.unchanged = s.unchanged.saturating_add(1),
                Ok(Frame::Image(digest, image)) => {
                    let natural = image.source_size;
                    if let Some(bitmap) = &mut s.bitmap {
                        bitmap.texture.set(image, egui::TextureOptions::LINEAR);
                        bitmap.natural = natural;
                    } else {
                        s.bitmap = Some(Bitmap {
                            texture: ui.ctx().load_texture(
                                "canvas-adb",
                                image,
                                egui::TextureOptions::LINEAR,
                            ),
                            natural,
                        });
                    }
                    #[cfg(feature = "qa-input")]
                    println!("PI_CANVAS_DEVICE_FRAME {} {}", natural.x, natural.y);
                    s.digest = Some(digest);
                    s.unchanged = 0;
                }
                Err(e) => {
                    s.error = Some(e.to_string());
                    s.bitmap = None;
                    s.digest = None;
                }
            }
            let ms = if !ui.input(|i| i.focused) {
                1500
            } else if s.unchanged >= 3 {
                1000
            } else {
                350
            };
            s.due = Instant::now() + Duration::from_millis(ms);
        }
        if let Some(message) = &s.error {
            ui.colored_label(ui.visuals().error_fg_color, message);
        } else if !self.suppressed
            && !s.paused
            && !ui.input(|i| i.viewport().minimized == Some(true))
            && ui.is_rect_visible(ui.available_rect_before_wrap())
        {
            if s.pending.is_none()
                && let Some(adb) = &self.adb
            {
                if Instant::now() >= s.due {
                    let adb = adb.clone();
                    let serial = s.chosen.serial.clone();
                    let old = s.digest;
                    let max = (ui.clip_rect().size().max_elem() * ui.ctx().pixels_per_point())
                        .clamp(512., 1536.) as u32;
                    s.pending = Some(Job::new(ui.ctx(), move |cancel| {
                        adb.frame(&serial, old, max, cancel)
                    }));
                } else {
                    ui.ctx()
                        .request_repaint_after(s.due.saturating_duration_since(Instant::now()));
                }
            }
        } else {
            s.pending = None;
        }
        if s.bitmap.is_none() && s.error.is_none() {
            ui.weak(l.t("Waiting for a frame", "等待设备画面", "Ожидание кадра"));
        }
        s.bitmap.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn adb_selection_is_scoped_to_a_user_chosen_surface_and_session() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state.json");
        let info = Device {
            serial: "LAB42".into(),
            name: "Lab phone".into(),
            state: "device".into(),
        };
        let session = Path::new("/fixture/session.jsonl");
        let mut state = super::super::store::Store::default();
        state.mount_device(&file, &info, Some(session)).unwrap();
        let s = state.get("adb-LAB42").unwrap();
        let mut devices = Devices::default();
        assert!(devices.agent_capture_allowed(s));
        assert!(!devices.local(s));
        devices.select(info.clone(), Some(5), Some(session));
        assert!(devices.local(s));
        assert!(!devices.agent_capture_allowed(s));
        let mut changed = s.clone();
        changed.payload["serial"] = json!("OTHER");
        assert!(!devices.local(&changed));
        changed = s.clone();
        changed.source = "agent".into();
        assert!(!devices.local(&changed));
        devices.scope(Some(6), Some(session));
        assert!(!devices.local(s));
        devices.select(info, Some(5), Some(session));
        devices.retain(&super::super::store::Store::default());
        assert!(!devices.local(s));
        let disk = std::fs::read_to_string(file).unwrap();
        assert!(disk.contains("disconnected") && !disk.contains("frameDataUrl"));
    }
}
