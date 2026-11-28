#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod adapters;
mod app;
mod branch_ui;
mod branches;
mod completions;
mod conversation;
mod file_view;
mod files;
mod git;
mod latest;
mod mcp;
mod mcp_ui;
mod media;
mod notification_sound;
mod notification_ui;
mod notifications;
mod panels;
mod preferences;
#[cfg(feature = "qa-input")]
mod qa_input;
mod review;
mod rpc;
mod sessions;
mod split;
mod split_ui;
mod storage;
mod terminal;
mod terminal_grid;
mod terminal_ui;
#[cfg(test)]
mod tests;
mod timeline;
mod ui;
mod usage;
mod usage_ui;

use anyhow::{Context, Result, bail};
use app::App;
use eframe::egui;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (mut project, mut session, mut agent, mut desktop) = (None, None, None, None);
    while let Some(arg) = args.next() {
        let value = match arg.to_str() {
            Some("--project") => &mut project,
            Some("--session") => &mut session,
            Some("--agent-dir") => &mut agent,
            Some("--data-dir") => &mut desktop,
            Some("--version") => {
                println!("pi Desktop {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!(
                    "pi-desktop [--project PATH] [--session FILE] [--agent-dir PATH] [--data-dir PATH]"
                );
                return Ok(());
            }
            _ => bail!("Unknown argument: {}", arg.to_string_lossy()),
        };
        *value = Some(PathBuf::from(
            args.next().context("Missing path after option")?,
        ));
    }
    let paths = storage::Paths::discover(agent, desktop)?;
    let config = storage::read_object(&paths.config())?;
    let size = config.get("windowBounds");
    let w = size.and_then(|v| v["width"].as_f64()).unwrap_or(1280.) as f32;
    let h = size.and_then(|v| v["height"].as_f64()).unwrap_or(800.) as f32;
    let snapshot = std::env::var_os("PI_DESKTOP_SCREENSHOT").map(PathBuf::from);
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("pi Desktop")
            .with_app_id("com.pi.desktop")
            .with_inner_size([w.clamp(680., 6000.), h.clamp(420., 4000.)])
            .with_min_inner_size([680., 420.]),
        renderer: eframe::Renderer::Glow,
        multisampling: 0,
        vsync: true,
        ..Default::default()
    };
    eframe::run_native(
        "pi Desktop",
        opts,
        Box::new(move |cc| {
            set_fonts(&cc.egui_ctx);
            Ok(Box::new(App::create(
                &cc.egui_ctx,
                paths,
                project,
                session,
                snapshot,
            )?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

fn set_fonts(ctx: &egui::Context) {
    let candidates = &[
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "C:/Windows/Fonts/msyh.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    ];
    if let Some(data) = candidates
        .iter()
        .map(Path::new)
        .find_map(|p| fs::read(p).ok())
    {
        let mut f = egui::FontDefinitions::default();
        let id = "system-cjk-fallback".to_owned();
        f.font_data
            .insert(id.clone(), egui::FontData::from_owned(data).into());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            f.families.entry(family).or_default().push(id.clone());
        }
        ctx.set_fonts(f);
    }
}
impl App {
    fn qa_frame(&mut self, ctx: &egui::Context) {
        let Some(path) = self.snapshot.as_ref() else {
            return;
        };
        // Wait until the requested session has been read and laid out before capturing its real window.
        if self.selected.is_some_and(|i| {
            self.chats[i].file.is_some()
                && !self.chats[i].history.loaded
                && self.chats[i].error.is_empty()
        }) && self.snapshot_frame < 4
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if self.snapshot_frame < 3 {
            self.snapshot_frame += 1;
            ctx.request_repaint();
            return;
        }
        if self.snapshot_frame == 3 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            self.snapshot_frame += 1;
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                if let egui::Event::Screenshot { image, .. } = e {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(im) = image {
            let pixels = im
                .pixels
                .iter()
                .flat_map(|c| c.to_array())
                .collect::<Vec<_>>();
            if let Err(e) = image::save_buffer(
                path,
                &pixels,
                im.width() as u32,
                im.height() as u32,
                image::ColorType::Rgba8,
            ) {
                self.error = e.to_string();
            }
            self.snapshot = None;
        }
    }
}
