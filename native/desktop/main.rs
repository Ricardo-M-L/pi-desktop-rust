#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod adapter_panels;
mod adapters;
mod app;
mod background;
mod background_jobs;
mod brand;
mod branch_ui;
mod branches;
mod browser;
mod browser_downloads;
mod browser_store;
#[cfg(test)]
mod browser_tests;
mod browser_ui;
mod canvas;
mod capabilities;
mod child_process;
mod clipboard;
mod clipboard_html;
#[cfg(target_os = "macos")]
mod clipboard_mac;
#[cfg(test)]
mod clipboard_tests;
mod completions;
mod conversation;
mod context_view;
mod file_view;
mod files;
mod git;
mod github;
mod html_preview;
mod home_state;
mod inline_attachments;
mod latest;
mod markdown_blocks;
use canvas::{blocks as pi_ui_blocks, table_export as pi_table_export};
mod mcp;
mod mcp_ui;
mod media;
mod mobile;
mod model_settings;
mod model_routing;
mod message_actions;
mod navigation;
mod notification_sound;
mod notification_ui;
mod notifications;
mod panels;
mod preferences;
#[cfg(feature = "qa-input")]
mod qa_input;
mod queue_ui;
mod reply_status;
mod review;
mod right_dock;
mod rpc;
mod canvas_bridge;
mod sessions;
mod shell_dividers;
mod sidebar;
mod snippets;
mod split;
mod split_ui;
mod storage;
mod terminal;
mod terminal_grid;
mod terminal_ui;
#[cfg(test)]
mod tests;
mod theme;
mod theme_css;
mod theme_fonts;
#[cfg(test)]
mod theme_tests;
mod theme_ui;
mod timeline;
mod review_preview;
#[path = "../shared/image_review.rs"]
mod image_review;
#[path = "../shared/questionnaire.rs"]
mod questionnaire;
mod ui;
mod virtual_rows;
mod usage;
mod usage_ui;
mod window_bounds;
mod window_material;
mod worktrees;
mod wsl;
mod voice;

#[cfg(target_os = "linux")]
mod linux_appearance;
#[cfg(target_os = "linux")]
mod linux_software_frames;
#[cfg(target_os = "linux")]
mod linux_event_loop;
#[cfg(not(target_os = "linux"))]
use eframe::run_native;
#[cfg(target_os = "linux")]
use linux_event_loop::run as run_native;

use anyhow::{Context, Result, bail};
use app::App;
use eframe::egui;
use std::path::PathBuf;

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (mut project, mut session, mut agent, mut desktop) = (None, None, None, None);
    while let Some(arg) = args.next() {
        let value = match arg.to_str() {
            Some("--project") => &mut project,
            Some("--session") => &mut session,
            Some("--agent-dir") => &mut agent,
            Some("--data-dir") => &mut desktop,
            Some("--disable-custom-theme") => continue,
            Some("--version") => {
                println!("pi Desktop {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!(
                    "pi-desktop [--project PATH] [--session FILE] [--agent-dir PATH] [--data-dir PATH] [--disable-custom-theme]"
                );
                return Ok(());
            }
            _ => bail!("Unknown argument: {}", arg.to_string_lossy()),
        };
        *value = Some(PathBuf::from(
            args.next().context("Missing path after option")?,
        ));
    }
    #[cfg(target_os = "linux")]
    child_process::linux::configure_software_x11();
    let paths = storage::Paths::discover(agent, desktop)?;
    let config = storage::read_object(&paths.config())?;
    let bounds = window_bounds::WindowBounds::new(config.get("windowBounds"));
    let snapshot = std::env::var_os("PI_DESKTOP_SCREENSHOT").map(PathBuf::from);
    let opts = eframe::NativeOptions {
        viewport: window_material::viewport(bounds.viewport()),
        persist_window: false,
        renderer: eframe::Renderer::Glow,
        multisampling: 0,
        vsync: true,
        ..Default::default()
    };
    run_native(
        "pi Desktop",
        opts,
        Box::new(move |cc| {
            let mut app = App::create(
                &cc.egui_ctx,
                paths,
                project,
                session,
                snapshot,
            )?;
            app.window_bounds = Some(bounds);
            #[cfg(target_os = "linux")]
            {
                app.system_appearance = Some(linux_appearance::Appearance::new(&cc.egui_ctx));
                app.software_frames = linux_software_frames::Buffers::install(cc);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

impl App {
    fn qa_frame(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "qa-input")]
        if self.qa_input.is_some()
            && ctx.data_mut(|data| data.remove_temp::<bool>(egui::Id::new("qa-capture-window"))) == Some(true)
            && let Some(path) = std::env::var_os("PI_DESKTOP_QA_WINDOW_CAPTURE")
        {
            self.snapshot = Some(PathBuf::from(path));
            self.snapshot_frame = 0;
        }
        let Some(path) = self.snapshot.as_ref() else {
            return;
        };
        if self.themes.background_loading() || self.themes.snippets.loading {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
            return;
        }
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
