#[cfg(all(feature = "qa-input", target_os = "macos"))]
mod qa_find;
use anyhow::Result;
use eframe::egui;
use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use wry::{
    Rect, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
    http::{Request, Response},
};

const SCHEME: &str = "pi-file-preview";
const RESOURCE: &str = "pi-file-preview://localhost/preview";
const START: &str = if cfg!(target_os = "windows") {
    "http://pi-file-preview.localhost/preview"
} else {
    RESOURCE
};
const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' https: data: blob:; style-src 'unsafe-inline' https:; img-src https: data: blob:; font-src https: data:; media-src https: data: blob:; connect-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'";
const CANVAS_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' data:; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; worker-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";
const ESCAPE: &str = "<script>addEventListener('keydown',e=>{if(e.key==='Escape'){e.preventDefault();parent.postMessage('pi-desktop:exit-file-preview','*')}},true)</script>";

fn navigation(url: &str) -> bool {
    let target = url.split('#').next().unwrap_or(url);
    matches!(target, "about:blank" | "about:srcdoc") || target == RESOURCE || target == START
}

fn attribute(out: &mut Vec<u8>, s: &str) {
    // Encoding the outer attribute prevents the document from becoming shell markup.
    // The HTML tokenizer decodes it once when feeding srcdoc to the sandbox.
    let mut start = 0;
    for (i, &b) in s.as_bytes().iter().enumerate() {
        let entity: &[u8] = match b {
            b'&' => b"&amp;",
            b'"' => b"&quot;",
            _ => continue,
        };
        out.extend_from_slice(&s.as_bytes()[start..i]);
        out.extend_from_slice(entity);
        start = i + 1;
    }
    out.extend_from_slice(&s.as_bytes()[start..]);
}

fn document(source: &str, canvas_scripts: Option<bool>) -> Vec<u8> {
    let mut out = Vec::with_capacity(source.len() + 1300);
    out.extend_from_slice(b"<!doctype html><meta charset=utf-8><meta name=referrer content=no-referrer><style>html,body,iframe{margin:0;width:100%;height:100%;border:0;display:block}body{overflow:hidden}</style><iframe id=preview title=html-preview ");
    if canvas_scripts == Some(false) {
        out.extend_from_slice(b"sandbox ");
    } else {
        out.extend_from_slice(b"sandbox=allow-scripts ");
    }
    out.extend_from_slice(b"referrerpolicy=no-referrer srcdoc=\"");
    attribute(
        &mut out,
        "<!doctype html><meta charset=utf-8><meta http-equiv=\"Content-Security-Policy\" content=\"",
    );
    attribute(
        &mut out,
        if canvas_scripts.is_some() {
            CANVAS_POLICY
        } else {
            POLICY
        },
    );
    attribute(&mut out, "\"><meta name=referrer content=no-referrer>");
    if canvas_scripts != Some(false) {
        attribute(&mut out, ESCAPE);
    }
    attribute(&mut out, source);
    out.extend_from_slice(b"\"></iframe><script>let count=0;addEventListener('message',e=>{if(e.source!==document.getElementById('preview').contentWindow||e.origin!=='null')return;if(e.data==='pi-desktop:exit-file-preview')document.title='collapse-'+(++count);");
    #[cfg(feature = "qa-input")]
    out.extend_from_slice(b"if(typeof e.data==='string'&&/^pi-qa-preview-[a-z]+$/.test(e.data))document.title=e.data;");
    out.extend_from_slice(b"})</script>");
    out
}

fn serve(
    request: Request<Vec<u8>>,
    source: &str,
    canvas_scripts: Option<bool>,
) -> Response<Cow<'static, [u8]>> {
    // No request path is ever mapped to a file on disk.
    if request.method() != "GET" || request.uri() != RESOURCE {
        return Response::builder()
            .status(404)
            .body(Cow::Borrowed(&[][..]))
            .unwrap();
    }
    #[cfg(feature = "qa-input")]
    println!("PI_FILE_PREVIEW_DOCUMENT");
    Response::builder()
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Referrer-Policy", "no-referrer")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(document(source, canvas_scripts)))
        .unwrap()
}

struct Live {
    #[cfg(all(feature = "qa-input", target_os = "macos"))]
    find: Option<qa_find::Find>,
    view: WebView,
    source: Arc<String>,
    bounds: Rect,
    visible: bool,
    #[cfg(target_os = "linux")]
    window: Option<Standalone>,
}

#[cfg(target_os = "linux")]
struct Standalone {
    window: gtk::Window,
    closed: Arc<AtomicBool>,
}

#[cfg(target_os = "linux")]
impl Drop for Standalone {
    fn drop(&mut self) {
        use gtk::prelude::*;
        if !self.closed.load(Ordering::Acquire) {
            self.window.close();
        }
    }
}

#[derive(Default)]
pub struct Preview {
    pub(crate) canvas_scripts: Option<bool>,
    area: Option<egui::Rect>,
    live: Option<Live>,
    failed: Option<Arc<String>>,
    collapse: Arc<AtomicBool>,
    pub error: String,
}

impl Preview {
    #[cfg(target_os = "linux")]
    pub fn standalone_closed(&self) -> bool {
        self.live
            .as_ref()
            .and_then(|live| live.window.as_ref())
            .is_some_and(|stage| stage.closed.load(Ordering::Acquire))
    }

    pub fn allocate(&mut self, ui: &mut egui::Ui) {
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        let r = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        if r.width() > 2. && r.height() > 2. {
            self.area = Some(r);
            ui.allocate_rect(r, egui::Sense::hover());
        }
    }
    pub fn collapse_requested(&self) -> bool {
        self.collapse.swap(false, Ordering::AcqRel)
    }
    pub fn present(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        source: Option<&Arc<String>>,
        overlay: bool,
    ) {
        let (Some(area), Some(source)) = (self.area.take(), source) else {
            if let Some(old) = self.live.take() {
                drop(old);
                #[cfg(feature = "qa-input")]
                println!("PI_FILE_PREVIEW_CLOSED");
            }
            self.failed = None;
            self.error.clear();
            return;
        };
        if self
            .live
            .as_ref()
            .is_some_and(|v| !Arc::ptr_eq(source, &v.source))
        {
            self.live = None;
        }
        if self.failed.as_ref().is_some_and(|v| Arc::ptr_eq(v, source)) {
            return;
        }
        let z = ctx.zoom_factor();
        let bounds = Rect {
            position: LogicalPosition::new(
                (area.min.x * z).round() as i32,
                (area.min.y * z).round() as i32,
            )
            .into(),
            size: LogicalSize::new(
                (area.width() * z).round() as u32,
                (area.height() * z).round() as u32,
            )
            .into(),
        };
        let result = self.apply(ctx, frame, source, bounds, overlay);
        if let Err(e) = result {
            self.live = None;
            self.failed = Some(source.clone());
            self.error = e.to_string();
            #[cfg(feature = "qa-input")]
            eprintln!("PI_FILE_PREVIEW_ERROR {e}");
            ctx.request_repaint();
        }
    }
    fn apply(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        source: &Arc<String>,
        bounds: Rect,
        overlay: bool,
    ) -> Result<()> {
        if let Some(live) = &mut self.live {
            #[cfg(all(feature = "qa-input", target_os = "macos"))]
            if let Some(find) = &mut live.find {
                find.poll(&live.view);
            }
            if live.visible == overlay {
                live.view.set_visible(!overlay)?;
                live.visible = !overlay;
                #[cfg(target_os = "linux")]
                if let Some(stage) = &live.window {
                    use gtk::prelude::*;
                    if overlay {
                        stage.window.hide();
                    } else {
                        stage.window.show();
                    }
                }
            }
            #[cfg(target_os = "linux")]
            let embedded = live.window.is_none();
            #[cfg(not(target_os = "linux"))]
            let embedded = true;
            if embedded && !overlay && live.bounds != bounds {
                live.view.set_bounds(bounds)?;
                live.bounds = bounds;
            }
            #[cfg(target_os = "linux")]
            {
                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }
                if !overlay {
                    ctx.request_repaint_after(std::time::Duration::from_millis(40));
                }
            }
            return Ok(());
        }
        if overlay {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        gtk::init().map_err(|e| anyhow::anyhow!("Cannot initialize the HTML preview: {e}"))?;
        let collapse = self.collapse.clone();
        let wake = ctx.clone();
        let html = source.clone();
        let canvas_scripts = self.canvas_scripts;
        let builder = WebViewBuilder::new()
            .with_incognito(true)
            .with_devtools(false)
            .with_url(RESOURCE)
            .with_bounds(bounds)
            .with_focused(false)
            .with_custom_protocol(SCHEME.into(), move |_, req| {
                serve(req, &html, canvas_scripts)
            })
            .with_navigation_handler(|s| navigation(&s))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_permission_handler(|_| wry::PermissionResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_document_title_changed_handler(move |s| {
                if s.strip_prefix("collapse-")
                    .is_some_and(|n| n.parse::<u64>().is_ok())
                {
                    collapse.store(true, Ordering::Release);
                    wake.request_repaint();
                }
                #[cfg(feature = "qa-input")]
                if let Some(status) = s.strip_prefix("pi-qa-preview-") {
                    println!("PI_FILE_PREVIEW_{}", status.to_ascii_uppercase());
                }
            });
        #[cfg(not(target_os = "linux"))]
        let view = builder.build_as_child(frame)?;
        #[cfg(target_os = "linux")]
        let (view, window) = {
            use gtk::prelude::*;
            use wry::{
                WebViewBuilderExtUnix,
                raw_window_handle::{HasWindowHandle, RawWindowHandle},
            };
            if matches!(frame.window_handle()?.as_raw(), RawWindowHandle::Xlib(_))
                && !gtk::gdk::Display::default().is_some_and(|d| d.backend().is_wayland())
            {
                (builder.build_as_child(frame)?, None)
            } else {
                let win = gtk::Window::new(gtk::WindowType::Toplevel);
                win.set_title("pi HTML preview");
                win.set_default_size(800, 640);
                let closed = Arc::new(AtomicBool::new(false));
                let notify = closed.clone();
                let wake = ctx.clone();
                win.connect_delete_event(move |_, _| {
                    notify.store(true, Ordering::Release);
                    wake.request_repaint();
                    gtk::glib::Propagation::Proceed
                });
                let view = builder.build_gtk(&win)?;
                win.show_all();
                (
                    view,
                    Some(Standalone {
                        window: win,
                        closed,
                    }),
                )
            }
        };
        self.live = Some(Live {
            #[cfg(all(feature = "qa-input", target_os = "macos"))]
            find: qa_find::Find::requested(),
            view,
            source: source.clone(),
            visible: true,
            bounds,
            #[cfg(target_os = "linux")]
            window,
        });
        self.error.clear();
        self.failed = None;
        ctx.request_repaint();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prototype_sandbox_applies_offline_policy_before_content_and_removes_script_permission() {
        for allow in [false, true] {
            let encoded =
                String::from_utf8(document("<main>prototype content</main>", Some(allow))).unwrap();
            assert_eq!(encoded.contains("sandbox=allow-scripts"), allow);
            assert_eq!(
                encoded.contains("pi-desktop:exit-file-preview','*')"),
                allow
            );
            assert!(
                encoded.find(CANVAS_POLICY).unwrap() < encoded.find("prototype content").unwrap()
            );
            assert!(!encoded.contains("https:") && !encoded.contains("allow-same-origin"));
        }
    }
    #[test]
    fn only_the_sandboxed_preview_document_is_served() {
        for path in [
            "/other.txt",
            "pi-file-preview://localhost/preview?other.txt",
            "pi-file-preview://other/preview",
            "pi-file-preview://localhost/../other.txt",
        ] {
            let response = serve(
                Request::builder().uri(path).body(vec![]).unwrap(),
                "visible file",
                None,
            );
            assert_eq!(response.status(), 404);
            assert!(response.body().is_empty());
        }
        let response = serve(
            Request::builder().uri(RESOURCE).body(vec![]).unwrap(),
            "a \"quotation\" &amp; text",
            None,
        );
        assert_eq!(response.status(), 200);
        let encoded = std::str::from_utf8(response.body()).unwrap();
        assert!(encoded.contains("sandbox=allow-scripts referrerpolicy=no-referrer srcdoc="));
        assert!(encoded.contains("a &quot;quotation&quot; &amp;amp; text"));
        for restricted in [
            "connect-src 'none'",
            "frame-src 'none'",
            "form-action 'none'",
            "base-uri 'none'",
        ] {
            assert!(encoded.contains(restricted));
        }
        assert!(
            !encoded.contains("allow-same-origin") && !encoded.contains("allow-top-navigation")
        );
        assert!(navigation(START) && navigation("about:srcdoc#section"));
        for url in [
            "file:///test.txt",
            "https://example.org/",
            "pi-file-preview://localhost/other.txt",
            "about:config",
            "data:text/html,hello",
        ] {
            assert!(!navigation(url));
        }
    }
}
