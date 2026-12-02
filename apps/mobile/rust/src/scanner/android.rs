use super::{Code, Decoder, Plane, Scene, camera::Camera, preview};
use crate::PairOffer;
use android_activity::AndroidApp;
use anyhow::{Result, bail};
use eframe::egui::{self, Color32, Context, Pos2, Rect, TextureHandle, TextureOptions, Ui};
use jni::{Env, JValue, JavaVM, jni_sig, jni_str, objects::JObject, refs::Global};
use ndk::media::image_reader::{AcquireResult, Image};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

pub(crate) enum Outcome {
    Pair(PairOffer),
    Cancelled,
    Denied,
    Invalid,
    Unavailable,
}
struct Frame {
    image: egui::ColorImage,
    orientation: i32,
    mirror: bool,
}
#[derive(Default)]
struct Pending {
    frame: Option<Frame>,
    outcome: Option<Outcome>,
}
struct Signal {
    id: usize,
    ctx: Context,
    stopped: AtomicBool,
    started: AtomicBool,
    rotation: AtomicI32,
    pending: Mutex<Pending>,
}
static CURRENT: Mutex<Weak<Signal>> = Mutex::new(Weak::new());
static NEXT: AtomicUsize = AtomicUsize::new(1);
static CAMERA: Mutex<()> = Mutex::new(());
fn current() -> Option<Arc<Signal>> {
    CURRENT
        .lock()
        .ok()?
        .upgrade()
        .filter(|s| !s.stopped.load(Ordering::Acquire))
}
impl Signal {
    fn finish(&self, outcome: Outcome) {
        let mut pending = self.pending.lock().unwrap();
        if !self.stopped.swap(true, Ordering::AcqRel) {
            pending.outcome = Some(outcome);
            pending.frame = None;
            self.ctx.request_repaint();
        }
    }
}
pub(super) fn camera_failed(id: usize) {
    if let Some(s) = current().filter(|s| s.id == id) {
        s.finish(Outcome::Unavailable);
    }
}
#[unsafe(no_mangle)]
extern "system" fn Java_dev_pi_remote_rust_PiActivity_scannerPermission(
    _: *mut jni::sys::JNIEnv,
    _: jni::sys::jclass,
    id: i64,
    allowed: bool,
    rotation: i32,
) {
    let Some(s) = current().filter(|s| s.id == id as usize) else {
        return;
    };
    if !allowed {
        s.finish(Outcome::Denied);
        return;
    }
    s.rotation.store(rotation, Ordering::Release);
    if s.started.swap(true, Ordering::AcqRel) {
        return;
    }
    let worker = s.clone();
    if std::thread::Builder::new()
        .name("pi-qr-camera".into())
        .spawn(move || {
            let _exclusive = CAMERA.lock().unwrap();
            if worker.stopped.load(Ordering::Acquire) {
                return;
            }
            match capture(&worker) {
                Ok(Some(outcome)) => worker.finish(outcome),
                Ok(None) => (),
                Err(error) => {
                    eprintln!("QR camera unavailable: {error}");
                    worker.finish(Outcome::Unavailable);
                }
            }
        })
        .is_err()
    {
        s.finish(Outcome::Unavailable);
    }
}
#[unsafe(no_mangle)]
extern "system" fn Java_dev_pi_remote_rust_PiActivity_stopScanner(
    _: *mut jni::sys::JNIEnv,
    _: jni::sys::jclass,
    only_running: bool,
) -> bool {
    if let Some(s) = current().filter(|s| !only_running || s.started.load(Ordering::Acquire)) {
        s.finish(Outcome::Cancelled);
        true
    } else {
        false
    }
}
fn plane(image: &Image, i: i32) -> Result<Plane<'_>> {
    Ok(Plane {
        data: image.plane_data(i)?,
        row: image.plane_row_stride(i)?.try_into()?,
        step: image.plane_pixel_stride(i)?.try_into()?,
    })
}
fn capture(s: &Signal) -> Result<Option<Outcome>> {
    let camera = Camera::open(s.id)?;
    let mut decoder = Decoder::default();
    let mut last_image = Instant::now();
    let mut decoded_at = None;
    let mut preview_at = None;
    let mut decoded_scene: Option<Scene> = None;
    let mut preview_scene: Option<Scene> = None;
    while !s.stopped.load(Ordering::Acquire) {
        let start = Instant::now();
        if let AcquireResult::Image(image) = camera.reader.acquire_latest_image()? {
            last_image = start;
            let (w, h) = (image.width()?.try_into()?, image.height()?.try_into()?);
            let y = plane(&image, 0)?;
            let scene = Scene::sample(w, h, &y)?;
            let since_decode = decoded_at.map_or(Duration::MAX, |at| start.duration_since(at));
            if since_decode >= Duration::from_millis(1100)
                || (since_decode >= Duration::from_millis(360)
                    && decoded_scene
                        .as_ref()
                        .is_none_or(|prev| scene.differs(prev)))
            {
                if let Some(code) = decoder.read(w, h, &y)? {
                    return Ok(Some(match code {
                        Code::Pair(offer) => Outcome::Pair(offer),
                        Code::Invalid => Outcome::Invalid,
                    }));
                }
                decoded_scene = Some(Scene(scene.0));
                decoded_at = Some(start);
            }
            // Refresh occasionally even if the camera moves only between sample points.
            if preview_at.is_none_or(|at| start.duration_since(at) >= Duration::from_millis(700))
                || preview_scene
                    .as_ref()
                    .is_none_or(|prev| scene.differs(prev))
            {
                let frame = Frame {
                    image: preview(w, h, &y, &plane(&image, 1)?, &plane(&image, 2)?)?,
                    orientation: camera.orientation,
                    mirror: camera.front,
                };
                s.pending.lock().unwrap().frame = Some(frame);
                // Each uploaded texture needs one draw. Immediate egui requests schedule
                // two passes, which would redraw the entire Android surface twice.
                s.ctx.request_repaint_after(Duration::from_millis(1));
                preview_scene = Some(scene);
                preview_at = Some(start);
            }
        } else if start.duration_since(last_image) > Duration::from_secs(8) {
            bail!("Camera did not deliver frames");
        }
        std::thread::sleep(Duration::from_millis(135).saturating_sub(start.elapsed()));
    }
    Ok(None)
}

pub(crate) struct Scan {
    signal: Arc<Signal>,
    texture: Option<TextureHandle>,
    orientation: i32,
    mirror: bool,
}
impl Scan {
    pub fn open(app: &AndroidApp, ctx: &Context) -> Result<Self> {
        let signal = Arc::new(Signal {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            ctx: ctx.clone(),
            stopped: false.into(),
            started: false.into(),
            rotation: 0.into(),
            pending: Mutex::default(),
        });
        *CURRENT.lock().unwrap() = Arc::downgrade(&signal);
        JavaVM::singleton()?.attach_current_thread(|env: &mut Env| -> Result<()> {
            let raw = app.activity_as_ptr().cast();
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
            env.call_method(
                &activity,
                jni_str!("requestScannerPermission"),
                jni_sig!("(J)V"),
                &[JValue::Long(signal.id as i64)],
            )?;
            Ok(())
        })?;
        Ok(Self {
            signal,
            texture: None,
            orientation: 0,
            mirror: false,
        })
    }
    pub fn show(&mut self, ui: &mut Ui, zh: bool) -> Option<Outcome> {
        let text = |en, cn| if zh { cn } else { en };
        let mut pending = std::mem::take(&mut *self.signal.pending.lock().unwrap());
        if let Some(outcome) = pending.outcome.take() {
            return Some(outcome);
        }
        if ui.button(text("‹  Back", "‹  返回")).clicked()
            || ui.input(|i| {
                i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::BrowserBack)
            })
        {
            return Some(Outcome::Cancelled);
        }
        ui.add_space(12.);
        ui.heading(text("Scan to connect", "扫码连接"));
        ui.label(text(
            "Point the camera at the pairing code on your desktop.",
            "将相机对准桌面端显示的配对二维码。",
        ));
        ui.add_space(14.);
        if let Some(frame) = pending.frame {
            self.orientation = frame.orientation;
            self.mirror = frame.mirror;
            if let Some(texture) = &mut self.texture {
                texture.set(frame.image, TextureOptions::LINEAR)
            } else {
                self.texture = Some(ui.ctx().load_texture(
                    "pairing-camera",
                    frame.image,
                    TextureOptions::LINEAR,
                ))
            }
        }
        let Some(texture) = &self.texture else {
            ui.label(
                egui::RichText::new(if self.signal.started.load(Ordering::Acquire) {
                    text("Opening camera…", "正在打开相机…")
                } else {
                    text("Waiting for camera access…", "正在等待相机权限…")
                })
                .weak(),
            );
            return None;
        };
        let rot = self.signal.rotation.load(Ordering::Acquire);
        let turns =
            ((self.orientation / 90) + if self.mirror { rot } else { -rot }).rem_euclid(4) as usize;
        let mut size = texture.size_vec2();
        if turns % 2 != 0 {
            size = egui::vec2(size.y, size.x)
        }
        let bounds = ui.available_size().max(egui::Vec2::splat(1.));
        let size = size * (bounds.x / size.x).min(bounds.y / size.y);
        let (area, _) = ui.allocate_exact_size(egui::vec2(bounds.x, size.y), egui::Sense::hover());
        let rect = Rect::from_center_size(area.center(), size);
        let mut mesh = egui::Mesh::with_texture(texture.id());
        let corners = [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ];
        let uv = [
            Pos2::new(0., 0.),
            Pos2::new(1., 0.),
            Pos2::new(1., 1.),
            Pos2::new(0., 1.),
        ];
        for (index, point) in corners.into_iter().enumerate() {
            let display = if self.mirror {
                [1, 0, 3, 2][index]
            } else {
                index
            };
            mesh.vertices.push(egui::epaint::Vertex {
                pos: point,
                uv: uv[(display + 4 - turns) % 4],
                color: Color32::WHITE,
            });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        ui.painter().add(mesh);
        let guide =
            Rect::from_center_size(rect.center(), egui::Vec2::splat(size.min_elem() * 0.74));
        for (p, x, y) in [
            (guide.left_top(), 1., 1.),
            (guide.right_top(), -1., 1.),
            (guide.left_bottom(), 1., -1.),
            (guide.right_bottom(), -1., -1.),
        ] {
            let points = [p + egui::vec2(x * 16., 0.), p, p + egui::vec2(0., y * 16.)];
            for (width, color) in [
                (4.0_f32, Color32::from_black_alpha(165)),
                (2., Color32::WHITE),
            ] {
                ui.painter().add(egui::Shape::line(
                    points.to_vec(),
                    egui::Stroke::new(width, color),
                ));
            }
        }
        None
    }
}
impl Drop for Scan {
    fn drop(&mut self) {
        self.signal.stopped.store(true, Ordering::Release);
    }
}
