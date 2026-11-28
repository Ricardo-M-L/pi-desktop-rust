//! Inspect AppKit's live window hierarchy before and after each compositor change.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[path = "../desktop/window_material.rs"]
mod window_material;

#[cfg(target_os = "macos")]
mod mac {
    use super::window_material::{self, Host, Material};
    use eframe::egui;
    use objc2::{rc::Retained, runtime::AnyObject};
    use objc2_app_kit::{
        NSUserInterfaceItemIdentification, NSView, NSVisualEffectBlendingMode,
        NSVisualEffectMaterial, NSVisualEffectView,
    };
    use serde_json::{Value, json};
    use std::{path::PathBuf, time::Duration};
    use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const MODES: [&str; 5] = ["none", "mica", "acrylic", "tabbed", "none"];
    #[derive(Default)]
    struct Probe {
        host: Host,
        records: Vec<Value>,
        window_number: Option<isize>,
        frame_ready: bool,
        screenshot_pending: bool,
        output: PathBuf,
    }

    impl Probe {
        fn observe(&mut self, frame: &eframe::Frame, requested: Material) -> Value {
            let RawWindowHandle::AppKit(raw) = frame.window_handle().unwrap().as_raw() else {
                panic!("AppKit window required")
            };
            // eframe owns this live NSView on the current application thread.
            let content = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
            let window = content.window().unwrap();
            let number = window.windowNumber();
            assert_eq!(
                *self.window_number.get_or_insert(number),
                number,
                "recreated window"
            );
            assert_eq!(
                Retained::as_ptr(&window.contentView().unwrap()),
                content as *const NSView
            );
            let siblings = unsafe { content.superview() }.unwrap().subviews();
            let content_index = siblings.indexOfObjectIdenticalTo(content);
            let mut ours = Vec::new();
            for index in 0..siblings.count() {
                let item = siblings.objectAtIndex(index);
                let obj: &AnyObject = &item;
                let Some(view) = obj.downcast_ref::<NSVisualEffectView>() else {
                    continue;
                };
                if view.identifier().is_some_and(|id| {
                    *id == *objc2_foundation::ns_string!("pi-theme-window-material")
                }) {
                    assert!(
                        index < content_index,
                        "effect obscured the interactive GL view"
                    );
                    let backdrop = view.frame();
                    let app = content.frame();
                    assert!(backdrop.origin.x <= app.origin.x && backdrop.origin.y <= app.origin.y);
                    assert!(
                        backdrop.origin.x + backdrop.size.width >= app.origin.x + app.size.width
                    );
                    assert!(
                        backdrop.origin.y + backdrop.size.height >= app.origin.y + app.size.height
                    );
                    assert_eq!(
                        view.blendingMode(),
                        NSVisualEffectBlendingMode::BehindWindow
                    );
                    ours.push(view.material());
                }
            }
            let expected = match requested {
                Material::None => None,
                Material::Mica => Some(NSVisualEffectMaterial::UnderWindowBackground),
                Material::Acrylic => Some(NSVisualEffectMaterial::HUDWindow),
                Material::Tabbed => Some(NSVisualEffectMaterial::Sidebar),
            };
            assert_eq!(ours.as_slice(), expected.as_slice());
            assert_eq!(window.isOpaque(), expected.is_none());
            json!({"requested":MODES[self.records.len()],"windowNumber":number,"opaque":window.isOpaque(),
                "materialId":expected.map(|m|m.0),"effectViews":ours.len(),"contentViewPreserved":true})
        }
    }

    impl eframe::App for Probe {
        fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
            if self.host.effective() == Material::None {
                [0.12, 0.12, 0.12, 1.]
            } else {
                [0.; 4]
            }
        }
        fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
            if self.records.len() == MODES.len() {
                return;
            }
            let mode = MODES[self.records.len()];
            let requested = Material::from_variant(&json!({"windowMaterial":mode}));
            assert_eq!(self.host.sync(frame, requested), requested);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.label(format!("pi window material · {mode}"));
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(egui::pos2(20., 40.), egui::vec2(30., 30.)),
                        0.,
                        egui::Color32::from_rgb(205, 31, 57),
                    );
                });
            let sample = ctx.input(|input| {
                input.events.iter().find_map(|event| {
                    let egui::Event::Screenshot { image, .. } = event else {
                        return None;
                    };
                    let background =
                        image.pixels[(image.height() / 2) * image.width() + image.width() / 2].a();
                    let marker = image
                        .pixels
                        .iter()
                        .any(|p| *p == egui::Color32::from_rgb(205, 31, 57));
                    Some((background, marker))
                })
            });
            if let Some((alpha, marker)) = sample {
                assert_eq!(alpha, if requested == Material::None { 255 } else { 0 });
                assert!(marker, "foreground did not render on the unchanged GL view");
                let mut record = self.observe(frame, requested);
                record["glBackgroundAlpha"] = json!(alpha);
                record["glForegroundVisible"] = json!(marker);
                self.records.push(record);
                self.frame_ready = false;
                self.screenshot_pending = false;
                if self.records.len() == MODES.len() {
                    std::fs::write(
                        &self.output,
                        serde_json::to_vec_pretty(&self.records).unwrap(),
                    )
                    .unwrap();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
            } else if self.frame_ready && !self.screenshot_pending {
                self.screenshot_pending = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            } else {
                self.frame_ready = true;
            }
            ctx.request_repaint_after(Duration::from_millis(70));
        }
    }
    pub(super) fn run() {
        let output = PathBuf::from(
            std::env::args_os()
                .nth(1)
                .expect("pass an output JSON file"),
        );
        eframe::run_native(
            "pi window material QA",
            eframe::NativeOptions {
                viewport: window_material::viewport(
                    egui::ViewportBuilder::default()
                        .with_inner_size([420., 270.])
                        .with_active(false),
                ),
                ..Default::default()
            },
            Box::new(move |_| {
                Ok(Box::new(Probe {
                    output,
                    ..Default::default()
                }))
            }),
        )
        .unwrap();
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    mac::run();
    #[cfg(not(target_os = "macos"))]
    eprintln!("The native AppKit window probe runs on macOS.");
}
