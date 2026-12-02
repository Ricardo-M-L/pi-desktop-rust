mod capture;
mod editor;
mod render;
#[cfg(test)]
mod tests;

use super::{Browser, Event, sleep::View};
use crate::app::Lang;
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Rect, Ui, Vec2};
use image::RgbaImage;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use editor::{Action, Editor};
pub(crate) use render::Export;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tool {
    #[default]
    Select,
    Arrow,
    Rect,
    Ellipse,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Element {
    tag: String,
    id: String,
    classes: Vec<String>,
    role: String,
    name: String,
    text: String,
    selector: String,
    bounds: [f32; 4],
    source_hints: Vec<String>,
    components: Vec<String>,
    styles: BTreeMap<String, String>,
}
impl Element {
    fn rect(&self) -> Rect {
        let [x, y, w, h] = self.bounds;
        Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
    }
}

#[derive(Clone)]
enum Target {
    Area(Rect),
    Elements(Vec<Element>),
}
impl Target {
    fn rect(&self) -> Rect {
        match self {
            Self::Area(rect) => *rect,
            Self::Elements(es) => es.iter().fold(Rect::NOTHING, |r, e| r.union(e.rect())),
        }
    }
}

struct Page {
    title: String,
    url: String,
}

#[derive(Clone, Copy, PartialEq)]
struct Ticket {
    session: u64,
    frame: u64,
}

pub(super) enum Reply {
    Frame(u64, u64, Result<RgbaImage, String>),
    Pick(u64, u64, u64, Option<Element>, bool, bool),
    Scrolled(u64, u64),
}
pub(super) struct Session {
    pub(super) view: View,
    ticket: Ticket,
    logical: Vec2,
    page: Page,
    editor: Option<Editor>,
    inspection: u64,
    capture_after: Option<Instant>,
}
impl Browser {
    #[cfg(feature = "qa-input")]
    pub(super) fn annotation_status(&self, ctx: &egui::Context) -> serde_json::Value {
        let Some(s) = &self.annotation else {
            return serde_json::Value::Null;
        };
        let f = ctx.data(|d| d.get_temp::<Rect>(egui::Id::new("qa-browser-annotation-frame")));
        serde_json::json!({"ticket":[s.ticket.session,s.ticket.frame],"logical":[s.logical.x,s.logical.y],
            "surface":f.map(|r|[r.min.x,r.min.y,r.width(),r.height()]),"editor":s.editor.as_ref().map(Editor::status)})
    }
    pub(crate) fn annotation_open(&self) -> bool {
        self.annotation.is_some()
    }
    pub(super) fn annotation_frozen(&self) -> bool {
        self.annotation.as_ref().is_some_and(|s| s.editor.is_some())
    }
    pub(super) fn annotation_navigation(&mut self, view: View) {
        if self.annotation.as_ref().is_some_and(|s| s.view == view) {
            self.annotation = None;
        }
    }

    pub(crate) fn toggle_annotation(&mut self) -> Result<()> {
        if self.annotation.take().is_some() {
            return Ok(());
        }
        let tab = self.selected().context("Open a page to annotate")?;
        ensure!(
            !tab.loading && tab.url != crate::browser_store::BLANK,
            "Wait for the page to finish loading"
        );
        let view = tab.view_id();
        let page = Page {
            title: tab.title.clone(),
            url: tab.url.clone(),
        };
        let bounds = tab
            .bounds
            .context("The page is not visible")?
            .size
            .to_logical::<f32>(1.);
        let logical = egui::vec2(bounds.width, bounds.height);
        self.annotation_serial = self.annotation_serial.wrapping_add(1);
        self.annotation = Some(Session {
            view,
            ticket: Ticket {
                session: self.annotation_serial,
                frame: 0,
            },
            logical,
            page,
            editor: None,
            inspection: 0,
            capture_after: None,
        });
        if let Err(e) = self.capture_annotations() {
            self.annotation = None;
            return Err(e);
        }
        Ok(())
    }

    fn capture_annotations(&self) -> Result<()> {
        let session = self.annotation.as_ref().context("Annotation closed")?;
        let view = self
            .selected()
            .filter(|t| t.accepts(session.view))
            .and_then(|t| t.view.as_ref())
            .context("The page changed")?;
        let events = self
            .env
            .as_ref()
            .context("Browser is not ready")?
            .events
            .clone();
        let ticket = session.ticket;
        capture::capture(view, move |result| {
            let notify = events.clone();
            let job = std::thread::Builder::new()
                .name("pi-browser-snapshot".into())
                .spawn(move || {
                    let image = result.and_then(|bytes| {
                        let image = image::load_from_memory(&bytes)?.into_rgba8();
                        ensure!(
                            image.width() > 0 && image.height() > 0,
                            "Empty browser screenshot"
                        );
                        Ok(image)
                    });
                    notify.emit(Event::Annotation(Reply::Frame(
                        ticket.session,
                        ticket.frame,
                        image.map_err(|e| e.to_string()),
                    )));
                });
            if let Err(e) = job {
                events.emit(Event::Annotation(Reply::Frame(
                    ticket.session,
                    ticket.frame,
                    Err(e.to_string()),
                )));
            }
        })
    }

    pub(super) fn receive_annotation(&mut self, reply: Reply, ctx: &egui::Context) {
        let Some(s) = &mut self.annotation else {
            return;
        };
        match reply {
            Reply::Frame(id, frame, result) if s.ticket == (Ticket { session: id, frame }) => {
                match result {
                    Ok(image) => {
                        if let Some(editor) = &mut s.editor {
                            editor.set_frame(image, frame);
                        } else {
                            s.editor = Some(Editor::new(ctx, image, frame));
                        }
                    }
                    Err(error) => {
                        self.error = error;
                        self.annotation = None;
                    }
                }
            }
            Reply::Pick(id, frame, request, pick, clicked, multi)
                if s.ticket == (Ticket { session: id, frame }) && s.inspection == request =>
            {
                if let Some(e) = &mut s.editor {
                    e.picked(pick, clicked, multi);
                }
            }
            Reply::Scrolled(id, frame) if s.ticket == (Ticket { session: id, frame }) => {
                let delay = Duration::from_millis(120);
                s.capture_after = Some(Instant::now() + delay);
                ctx.request_repaint_after(delay);
            }
            _ => {}
        }
    }

    pub(crate) fn annotation_ui(&mut self, ui: &mut Ui, rect: Rect, lang: Lang) {
        let Some(s) = &mut self.annotation else {
            return;
        };
        if s.capture_after.is_some_and(|at| at <= Instant::now()) {
            s.capture_after = None;
            if let Err(e) = self.capture_annotations() {
                self.error = e.to_string();
                self.annotation = None;
            }
            return;
        }
        let Some(editor) = &mut s.editor else { return };
        let action = editor.show(ui, rect, s.logical, lang);
        match action {
            Some(Action::Close) => self.annotation = None,
            Some(Action::Finish) => match editor.export(&s.page, s.logical, lang) {
                Ok(output) => {
                    self.annotation_export = Some(output);
                    self.annotation = None;
                }
                Err(error) => self.error = error.to_string(),
            },
            Some(Action::Inspect(at, click, multi)) => {
                s.inspection = s.inspection.wrapping_add(1);
                let (ticket, request, depth) = (s.ticket, s.inspection, editor.depth);
                let js = format!(
                    "({})({},{},{},{})",
                    include_str!("annotations/inspect.js"),
                    at.x,
                    at.y,
                    depth,
                    click
                );
                if let (Some(view), Some(events)) = (
                    self.selected().and_then(|t| t.view.as_ref()),
                    self.env.as_ref().map(|e| e.events.clone()),
                ) {
                    let done = move |value: String| {
                        let element = serde_json::from_str::<Element>(&value).ok().filter(|e| {
                            e.bounds.iter().all(|n| n.is_finite()) && !e.selector.is_empty()
                        });
                        events.emit(Event::Annotation(Reply::Pick(
                            ticket.session,
                            ticket.frame,
                            request,
                            element,
                            click,
                            multi,
                        )));
                    };
                    if let Err(error) = view.evaluate_script_with_callback(&js, done) {
                        self.error = error.to_string();
                        if let Some(e) = self.annotation.as_mut().and_then(|s| s.editor.as_mut()) {
                            e.picked(None, click, multi);
                        }
                    }
                }
            }
            Some(Action::Scroll(point, delta)) => {
                s.ticket.frame = s.ticket.frame.wrapping_add(1);
                s.capture_after = None;
                s.inspection = s.inspection.wrapping_add(1);
                let ticket = s.ticket;
                let js = format!(
                    "(()=>{{let n=document.elementFromPoint({}*innerWidth,{}*innerHeight);for(;n&&n!==document.body;n=n.parentElement){{if(n.scrollHeight>n.clientHeight+1 && /auto|scroll/.test(getComputedStyle(n).overflowY)){{n.scrollBy(0,{});return true}}}}window.scrollBy(0,{});return true}})()",
                    point.x, point.y, delta, delta
                );
                if let (Some(view), Some(events)) = (
                    self.selected().and_then(|t| t.view.as_ref()),
                    self.env.as_ref().map(|e| e.events.clone()),
                ) {
                    if let Err(error) = view.evaluate_script_with_callback(&js, move |_| {
                        events.emit(Event::Annotation(Reply::Scrolled(
                            ticket.session,
                            ticket.frame,
                        )))
                    }) {
                        self.error = error.to_string();
                        self.annotation = None;
                    }
                }
            }
            None => {}
        }
    }
}
