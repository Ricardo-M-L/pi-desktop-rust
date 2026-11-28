use eframe::egui::{self, Pos2, Ui};
use std::path::PathBuf;

pub(super) fn files(ui: &Ui) -> Vec<PathBuf> {
    let ctx = ui.ctx();
    if ctx.input(|i| i.raw.dropped_files.is_empty()) {
        return Vec::new();
    }
    let moved = ctx.input(|i| {
        i.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerMoved(pos) => Some(*pos),
            _ => None,
        })
    });
    // Native file-drop events contain paths, and some window systems suppress cursor motion
    // during an OS drag. Query the platform pointer only when an actual file has arrived.
    let position = moved
        .or_else(|| screen_pointer(ctx))
        .or_else(|| ctx.pointer_hover_pos());
    if !position.is_some_and(|p| {
        ui.clip_rect().intersect(ui.min_rect()).contains(p)
            && ctx.layer_id_at(p) == Some(ui.layer_id())
    }) {
        return Vec::new();
    }
    ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files))
        .into_iter()
        .filter_map(|file| file.path)
        .collect()
}

fn screen_pointer(ctx: &egui::Context) -> Option<Pos2> {
    let origin = ctx.input(|i| i.viewport().inner_rect)?.min;
    let (x, y, scale) = screen_coordinates(ctx)?;
    Some(egui::pos2(x / scale - origin.x, y / scale - origin.y))
}

#[cfg(target_os = "macos")]
fn screen_coordinates(ctx: &egui::Context) -> Option<(f32, f32, f32)> {
    use std::ffi::c_void;
    #[repr(C)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreate(source: *const c_void) -> *const c_void;
        fn CGEventGetLocation(event: *const c_void) -> Point;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
    }
    // A created event reports the current pointer in global display points. No event is posted.
    let event = unsafe { CGEventCreate(std::ptr::null()) };
    if event.is_null() {
        return None;
    }
    let point = unsafe { CGEventGetLocation(event) };
    unsafe { CFRelease(event) };
    Some((point.x as f32, point.y as f32, ctx.zoom_factor()))
}

#[cfg(windows)]
fn screen_coordinates(ctx: &egui::Context) -> Option<(f32, f32, f32)> {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
    }
    let mut point = Point { x: 0, y: 0 };
    // The winit window is DPI aware, so GetCursorPos and its inner position share physical pixels.
    (unsafe { GetCursorPos(&mut point) } != 0).then_some((
        point.x as f32,
        point.y as f32,
        ctx.pixels_per_point(),
    ))
}

#[cfg(target_os = "linux")]
fn screen_coordinates(ctx: &egui::Context) -> Option<(f32, f32, f32)> {
    use gtk::prelude::*;
    gtk::init().ok()?;
    let display = gtk::gdk::Display::default()?;
    if display.backend().is_wayland() {
        return None;
    }
    let (_, x, y) = display.default_seat()?.pointer()?.position();
    let monitor = display.monitor_at_point(x, y)?;
    let scale = ctx.pixels_per_point() / monitor.scale_factor() as f32;
    Some((x as f32, y as f32, scale))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn screen_coordinates(_: &egui::Context) -> Option<(f32, f32, f32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::App, split::Side, storage::Paths};
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn system_file_drop_is_consumed_only_over_the_active_composer() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let project = root.join("project");
        std::fs::create_dir(&project).unwrap();
        let paths = Paths {
            agent: root.join("agent"),
            desktop: root.join("profile"),
        };
        let mut app = Harness::builder()
            .with_size(egui::vec2(1650., 900.))
            .build_eframe(|cc| {
                App::create(&cc.egui_ctx, paths, Some(project), None, None).unwrap()
            });
        app.run_steps(2);
        let first = app.state().selected.unwrap();
        let pane = app.state().workspace.layout.active;
        app.state_mut().open_pane(pane, Side::Right, None).unwrap();
        app.run_steps(3);
        let second = app.state().selected.unwrap();
        assert_ne!(first, second);
        let editor = app
            .get_by_role(egui::accesskit::Role::MultilineTextInput)
            .rect()
            .center();
        let path = root.join("dropped note.txt");
        let drop_file = |app: &mut Harness<'_, App>, pos| {
            app.event(egui::Event::PointerMoved(pos));
            app.input_mut().dropped_files.push(egui::DroppedFile {
                path: Some(path.clone()),
                ..Default::default()
            });
            app.step();
        };
        drop_file(&mut app, egui::pos2(editor.x, editor.y - 240.));
        drop_file(&mut app, egui::pos2(editor.x - 650., editor.y));
        assert!(
            app.state()
                .chats
                .iter()
                .all(|chat| chat.attachments.is_empty())
        );
        drop_file(&mut app, editor);
        assert_eq!(app.state().chats[second].attachments, [path]);
        assert!(app.state().chats[first].attachments.is_empty());
    }
}
