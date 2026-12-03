//! Reuse the exact pixels of unchanged egui frames on X11 software OpenGL.
use eframe::{
    egui::{self, Color32, FullOutput, Rect, Shape, TextureId, epaint::ClippedShape},
    egui_glow::CallbackFn,
    glow::{self, HasContext},
};
use std::sync::{Arc, Mutex};
use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[derive(Default)]
struct Buffer {
    fbo: Option<glow::Framebuffer>,
    color: Option<glow::Renderbuffer>,
    size: [i32; 2],
    ready: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Buffers(Arc<Mutex<[Buffer; 2]>>);

impl Buffers {
    pub(crate) fn install(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let gl = cc.gl.as_deref()?;
        let window = cc.window_handle().ok()?;
        if !matches!(
            window.as_raw(),
            RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)
        ) || gl.version().major < 3
            || gl.version().is_embedded
        {
            return None;
        }
        // The root window's GL context is current while eframe creates the app.
        let renderer = unsafe { gl.get_parameter_string(glow::RENDERER) }.to_ascii_lowercase();
        if ![
            "llvmpipe",
            "softpipe",
            "software rasterizer",
            "swrast",
            "swiftshader",
        ]
        .iter()
        .any(|name| renderer.contains(name))
        {
            return None;
        }
        let buffers = Self::default();
        cc.egui_ctx.add_plugin(Frames {
            buffers: buffers.clone(),
            frames: Default::default(),
            candidate: None,
            newest: 0,
            surface: None,
        });
        Some(buffers)
    }

    pub(crate) fn destroy(&self, gl: &glow::Context) {
        for buffer in self.0.lock().unwrap().iter_mut() {
            // Called while eframe still owns a current context.
            unsafe {
                if let Some(fbo) = buffer.fbo.take() {
                    gl.delete_framebuffer(fbo);
                }
                if let Some(color) = buffer.color.take() {
                    gl.delete_renderbuffer(color);
                }
            }
            buffer.ready = false;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Surface {
    rect: Rect,
    scale: f32,
    clear: Color32,
}

struct Frame {
    surface: Surface,
    shapes: Vec<ClippedShape>,
}

struct Frames {
    buffers: Buffers,
    frames: [Option<Frame>; 2],
    candidate: Option<Frame>,
    newest: usize,
    surface: Option<Surface>,
}

fn managed(shape: &Shape) -> bool {
    match shape {
        Shape::Callback(_) => false,
        Shape::Vec(children) => children.iter().all(managed),
        _ => matches!(shape.texture_id(), TextureId::Managed(_)),
    }
}

impl egui::Plugin for Frames {
    fn debug_name(&self) -> &'static str {
        "X11 software frame reuse"
    }

    fn on_end_pass(&mut self, ctx: &egui::Context) {
        self.surface = (ctx.viewport_id() == egui::ViewportId::ROOT).then(|| Surface {
            rect: ctx.viewport_rect(),
            scale: ctx.pixels_per_point(),
            clear: ctx.style().visuals.panel_fill.to_opaque(),
        });
    }

    fn output_hook(&mut self, output: &mut FullOutput) {
        // The font atlas and managed images are shared by all viewports.
        if !output.textures_delta.is_empty() {
            self.frames = Default::default();
            self.candidate = None;
            return;
        }
        let Some(surface) = self.surface else { return };
        let size = (surface.rect.size() * surface.scale).round();
        // Two RGBA8 buffers together use at most 32 MiB.
        if size.x <= 0.
            || size.y <= 0.
            || size.x * size.y > 4_194_304.
            || output.shapes.is_empty()
            || !output.shapes.iter().all(|s| managed(&s.shape))
        {
            return;
        }
        let expected = [size.x as i32, size.y as i32];
        let matches = |frame: &Frame| frame.surface == surface && frame.shapes == output.shapes;
        let hit = self
            .frames
            .iter()
            .position(|entry| entry.as_ref().is_some_and(matches));
        // Delay the pixel copy until an output repeats. Scrolling, video and one-off hover
        // animations can render normally without copying each transient frame or evicting a stable one.
        if hit.is_none() && !self.candidate.as_ref().is_some_and(matches) {
            self.candidate = Some(Frame {
                surface,
                shapes: output.shapes.clone(),
            });
            return;
        }
        let slot = hit.unwrap_or(1 - self.newest);
        self.newest = slot;
        let mut buffers = self.buffers.0.lock().unwrap();
        let restore = hit.is_some() && buffers[slot].ready && buffers[slot].size == expected;
        if restore {
            output.shapes.clear();
        } else {
            buffers[slot].ready = false;
            if hit.is_none() {
                self.frames[slot] = self.candidate.take();
            }
        }
        self.candidate = None;
        drop(buffers);
        let buffers = self.buffers.clone();
        let callback = CallbackFn::new(move |info, painter| {
            let size = info.screen_size_px.map(|n| n as i32);
            if !restore && size != expected {
                return;
            }
            let mut buffers = buffers.0.lock().unwrap();
            buffers[slot].transfer(painter.gl(), size, restore);
        });
        output.shapes.push(ClippedShape {
            clip_rect: surface.rect,
            shape: Shape::Callback(egui::PaintCallback {
                rect: surface.rect,
                callback: Arc::new(callback),
            }),
        });
    }
}

impl Buffer {
    fn transfer(&mut self, gl: &glow::Context, size: [i32; 2], restore: bool) {
        // A callback runs after the original geometry or in place of matching geometry. Preserve
        // both framebuffer bindings so expose, screenshots and secondary viewports use their own surfaces.
        unsafe {
            let read = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            let draw = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            if self.fbo.is_none() {
                self.fbo = gl.create_framebuffer().ok();
            }
            if self.color.is_none() {
                self.color = gl.create_renderbuffer().ok();
            }
            let (Some(fbo), Some(color)) = (self.fbo, self.color) else {
                return;
            };
            if !restore && self.size != size {
                let old = gl.get_parameter_renderbuffer(glow::RENDERBUFFER_BINDING);
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, size[0], size[1]);
                let allocated = [
                    gl.get_renderbuffer_parameter_i32(glow::RENDERBUFFER, glow::RENDERBUFFER_WIDTH),
                    gl.get_renderbuffer_parameter_i32(
                        glow::RENDERBUFFER,
                        glow::RENDERBUFFER_HEIGHT,
                    ),
                ];
                gl.bind_renderbuffer(glow::RENDERBUFFER, old);
                if allocated != size {
                    return;
                }
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
                gl.framebuffer_renderbuffer(
                    glow::DRAW_FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::RENDERBUFFER,
                    Some(color),
                );
                let valid = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER)
                    == glow::FRAMEBUFFER_COMPLETE;
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
                if !valid {
                    return;
                }
                self.size = size;
            }
            if restore {
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
            } else {
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, draw);
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
            }
            gl.blit_framebuffer(
                0,
                0,
                self.size[0],
                self.size[1],
                0,
                0,
                size[0],
                size[1],
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
            self.ready = true;
        }
    }
}
