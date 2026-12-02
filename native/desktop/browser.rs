pub(crate) mod address;
pub(crate) mod annotations;
pub(crate) mod history;
mod download;
mod idle;
#[cfg(target_os = "macos")]
mod mac_navigation;
mod preview;
#[cfg(all(target_os = "macos", feature = "qa-input"))]
pub(crate) mod qa_keys;
mod settings;
pub(crate) mod share;
mod shortcuts;
mod snapshot;
mod site_notes;
mod sleep;
mod tab_actions;
pub(crate) use tab_actions::CloseTabs;
pub(crate) mod viewport;
use crate::browser_store::{self, BLANK};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::Value;
use std::{
    fs,
    path::Path,
    sync::mpsc::{self, Receiver, Sender},
};
#[cfg(target_os = "macos")]
use uuid::Uuid;
use wry::{
    PageLoadEvent, WebContext, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize},
};

const ZOOM: &[f64] = &[0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2.];

#[derive(Clone)]
struct Events {
    tx: Sender<Event>,
    ctx: egui::Context,
}
impl Events {
    fn emit(&self, e: Event) {
        if self.tx.send(e).is_ok() {
            self.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}
enum Event {
    #[cfg(target_os = "macos")]
    NativeLoadFinished(sleep::View),
    Shortcut(sleep::View, shortcuts::Action),
    Annotation(annotations::Reply),
    #[cfg(target_os = "linux")]
    CloseStage,
    IdleMedia(sleep::View, u64, Option<bool>),
    Page(sleep::View, bool, String),
    Title(sleep::View, String),
    Open(sleep::View, String),
    Found(u64, u64, usize, usize),
    Download(crate::browser_downloads::Event),
    ChooseDownloader(
        u64,
        String,
        std::path::PathBuf,
        crate::browser_downloads::aria::Options,
        std::sync::Arc<()>,
    ),
    RetryDownload(u64, String, std::sync::Arc<()>),
}
pub struct Tab {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub address: String,
    recorded: Option<(String, String)>,
    history_ready: bool,
    pub pinned: bool,
    pub sleeping: bool,
    pub sleep_pending: bool,
    idle: idle::Idle,
    restoring_private: bool,
    #[cfg(target_os = "macos")]
    private_store: Option<objc2::rc::Retained<objc2_web_kit::WKWebsiteDataStore>>,
    generation: u64,
    document: share::PageDocument,
    pub private: bool,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
    pub zoom: f64,
    applied_zoom: f64,
    pub found: Option<(usize, usize)>,
    find_request: u64,
    find_query: String,
    #[cfg(target_os = "macos")]
    load_watch: Option<mac_navigation::Watch>,
    view: Option<WebView>,
    download: download::TabDownloads,
    visible: bool,
    bounds: Option<wry::Rect>,
    failed: bool,
}
struct Environment {
    ctx: WebContext,
    #[cfg(target_os = "macos")]
    identity: Uuid,
    events: Events,
    rx: Receiver<Event>,
    #[cfg(target_os = "linux")]
    gtk_window: Option<gtk::Window>,
    #[cfg(target_os = "linux")]
    gtk_stage: Option<gtk::Fixed>,
    #[cfg(target_os = "linux")]
    gtk_viewport: std::rc::Rc<std::cell::Cell<(viewport::Mode, f64)>>,
}
#[derive(Default)]
pub struct Browser {
    pub(crate) address_box: address::AddressBox,
    pub(crate) history: history::History,
    key_binding: Option<shortcuts::Binding>,
    pub(crate) chrome_rect: Option<egui::Rect>,
    chrome_clicked: bool,
    annotation: Option<annotations::Session>,
    annotation_serial: u64,
    share_choice: Option<share::Choice>,
    preview: Option<preview::Preview>,
    #[cfg(feature = "qa-input")]
    preview_captures: u64,
    pub(crate) annotation_export: Option<annotations::Export>,
    notes: site_notes::Notes,
    settings: settings::Settings,
    pub tabs: Vec<Tab>,
    pub active: Option<u64>,
    pub close_dock: bool,
    pub(crate) expanded: bool,
    pub(crate) resizing: bool,
    next: u64,
    recently_closed: std::collections::VecDeque<String>,
    closed_with_downloads: Vec<Tab>,
    idle_clock: idle::Clock,
    // Webviews must be dropped before their shared WebContext.
    env: Option<Environment>,
    pub area: Option<egui::Rect>,
    pub error: String,
    pub edit_address: bool,
    pub viewport: viewport::Settings,
    pub find_open: bool,
    pub(crate) focus_find: bool,
    pub find: String,
    pub library: bool,
    pub bookmark_edit: Option<crate::browser_ui::BookmarkEditor>,
    pub bookmarks: Option<Vec<Value>>,
    pub downloads: crate::browser_downloads::Downloads,
}
impl Browser {
    pub fn selected(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| Some(t.id) == self.active)
    }
    fn selected_mut(&mut self) -> Result<&mut Tab> {
        self.tabs
            .iter_mut()
            .find(|t| Some(t.id) == self.active)
            .context("No active browser tab")
    }
    pub fn focus(&mut self, id: u64) {
        let now = self.idle_clock.now();
        if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
            if let Err(error) = self.tabs[index].wake() {
                self.error = error.to_string();
                return;
            }
            if self.active != Some(id) { self.annotation = None; self.preview = None; }
            if self.active != Some(id)
                && let Ok(previous) = self.selected_mut()
            {
                previous.idle.reset(Some(now));
            }
            self.tabs[index].idle.reset(None);
            self.address_box.dismiss();
            self.address_box.new_tab_input.clear();
            self.active = Some(id);
            self.find.clear();
            self.find_open = false;
            self.focus_find = false;
            self.edit_address = false;
            self.error.clear();
        }
    }
    pub fn open(&mut self, url: &str, private: bool) -> Result<u64> {
        ensure!(browser_store::allowed(url), "Unsupported browser URL");
        self.next += 1;
        let id = self.next;
        self.tabs.push(Tab {
            id,
            title: String::new(),
            recorded: None,
            history_ready: false,
            url: url.into(),
            address: if url == BLANK {
                String::new()
            } else {
                url.into()
            },
            pinned: false,
            sleeping: false,
            sleep_pending: false,
            idle: Default::default(),
            restoring_private: false,
            #[cfg(target_os = "macos")]
            private_store: None,
            generation: 0,
            document: Default::default(),
            private,
            loading: false,
            back: false,
            forward: false,
            zoom: 1.,
            applied_zoom: 1.,
            found: None,
            find_request: 0,
            find_query: String::new(),
            #[cfg(target_os = "macos")]
            load_watch: None,
            view: None,
            download: Default::default(),
            visible: false,
            bounds: None,
            failed: false,
        });
        self.focus(id);
        self.edit_address = url == BLANK;
        Ok(id)
    }
    pub fn navigate(&mut self, url: &str) -> Result<()> {
        ensure!(browser_store::allowed(url), "Unsupported browser URL");
        let t = self.selected_mut()?;
        if let Some(v) = &t.view {
            v.load_url(url)?;
        }
        t.url = url.into();
        t.address = if url == BLANK {
            String::new()
        } else {
            url.into()
        };
        t.failed = false;
        t.loading = url != BLANK;
        t.history_ready = false;
        t.found = None;
        self.error.clear();
        Ok(())
    }
    pub fn nav(&mut self, dir: i8) -> Result<()> {
        let t = self.selected_mut()?;
        if let Some(v) = &t.view {
            match dir {
                -1 => v.go_back()?,
                1 => v.go_forward()?,
                _ => v.reload()?,
            };
        } else if dir == 0 {
            t.failed = false;
        }
        Ok(())
    }
    pub fn zoom(&mut self, dir: i8) -> Result<()> {
        let t = self.selected_mut()?;
        let z = match dir {
            -1 => ZOOM
                .iter()
                .rev()
                .find(|z| **z < t.zoom - 0.001)
                .copied()
                .unwrap_or(ZOOM[0]),
            1 => ZOOM
                .iter()
                .find(|z| **z > t.zoom + 0.001)
                .copied()
                .unwrap_or(2.),
            _ => 1.,
        };
        t.zoom = z;
        Ok(())
    }
    pub fn find_text(&mut self, direction: i8) -> Result<()> {
        let query = self.find.clone();
        let Some(events) = self.env.as_ref().map(|e| e.events.clone()) else {
            return Ok(());
        };
        let t = self.selected_mut()?;
        let Some(view) = &t.view else {
            return Ok(());
        };
        let request = t.find_request.wrapping_add(1);
        t.find_request = request;
        let id = t.id;
        if query.is_empty() {
            view.evaluate_script("window.getSelection()?.removeAllRanges()")?;
            t.find_query.clear();
            t.found = None;
            return Ok(());
        }
        let reset = t.find_query != query || direction == 0;
        let displayed = t.found;
        let previous = if reset {
            0
        } else {
            t.found.map_or(0, |(index, _)| index)
        };
        t.find_query = query.clone();
        let needle = serde_json::to_string(&query)?;
        let escaped: String = query
            .chars()
            .flat_map(|c| {
                let special = "^$.*+?()[]{}|\\".contains(c);
                special
                    .then_some('\\')
                    .into_iter()
                    .chain(std::iter::once(c))
            })
            .collect();
        let pattern = serde_json::to_string(&escaped)?;
        // Let the browser select and scroll its document. Only a hit flag and a
        // count cross the webview boundary, even for a multi-megabyte page.
        let reset = if reset {
            "window.getSelection()?.collapse(document.body,0);"
        } else {
            ""
        };
        let js = format!(
            "(()=>{{{reset}return [window.find({needle},false,{},true),(document.body?.innerText.match(new RegExp({pattern},'giu'))||[]).length]}})()",
            direction < 0
        );
        view.evaluate_script_with_callback(&js, move |s| {
            if let Ok((found, count)) = serde_json::from_str::<(bool, usize)>(&s) {
                let index = if !found || count == 0 {
                    0
                } else if direction < 0 {
                    if previous <= 1 {
                        count
                    } else {
                        (previous - 2) % count + 1
                    }
                } else {
                    previous % count + 1
                };
                if displayed != Some((index, count)) {
                    events.emit(Event::Found(id, request, index, count));
                } else {
                    #[cfg(feature = "qa-input")]
                    println!("PI_BROWSER_FIND {}",serde_json::json!([query,index,count]));
                }
            }
        })?;
        Ok(())
    }
    pub fn toggle_bookmark(&mut self, dir: &Path) -> Result<()> {
        let t = self.selected().context("No active browser tab")?;
        let url = t.url.clone();
        let title = t.title.clone();
        let saved = browser_store::bookmarks(dir)?;
        let matching = saved
            .iter()
            .find(|v| v["url"] == url)
            .and_then(|v| v["id"].as_str());
        self.bookmarks = Some(match matching {
            Some(id) => browser_store::remove_bookmark(dir, id)?,
            None => browser_store::put_bookmark(dir, &url, &title, "")?,
        });
        Ok(())
    }
    pub fn poll(&mut self) {
        let Some(env) = &self.env else {
            return;
        };
        let ctx = env.events.ctx.clone();
        let events: Vec<_> = env.rx.try_iter().collect();
        if events.is_empty() {
            return;
        }
        for event in events {
            match event {
                #[cfg(target_os = "macos")]
                Event::NativeLoadFinished(from) => {
                    use wry::WebViewExtMacOS;
                    if let Some(t) = self.tabs.iter_mut().find(|t| t.accepts(from) && t.loading)
                        && let Some(view) = &t.view
                        && !unsafe { view.webview().isLoading() }
                        && view.url().ok().as_deref() == Some(t.url.as_str()) {
                        t.loading = false;
                        t.history_ready = true;
                    }
                }
                Event::Shortcut(view, action) => self.page_shortcut(view, action, &ctx),
                Event::Annotation(reply) => self.receive_annotation(reply, &ctx),
                #[cfg(target_os = "linux")]
                Event::CloseStage => {
                    self.close_dock = true;
                }
                Event::IdleMedia(view, request, quiet) => self.idle_media(view, request, quiet),
                Event::Download(e) => self.downloads.event(e),
                Event::ChooseDownloader(id, url, dest, options, lease) => {
                    self.choose_downloader(id, url, dest, options, lease);
                }
                Event::RetryDownload(id, url, _lease) => self.retry_download(id, &url),
                Event::Open(view, url) => {
                    if let Some(tab) = self
                        .tabs
                        .iter()
                        .find(|t| t.accepts(view) && !t.restoring_private)
                    {
                        let private = tab.private;
                        if let Err(e) = self.open(&url, private) {
                            self.error = e.to_string();
                        }
                    }
                }
                Event::Title(view, title) => {
                    if let Some(t) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.accepts(view) && !t.restoring_private)
                    {
                        t.title = title
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(512)
                            .collect();
                        self.address_box.dirty = true;
                    }
                }
                Event::Found(id, request, index, count) => {
                    if let Some(t) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == id && t.find_request == request)
                    {
                        t.found = Some((index, count));
                        #[cfg(feature = "qa-input")]
                        println!("PI_BROWSER_FIND {}", serde_json::json!([t.find_query,index,count]));
                    }
                }
                Event::Page(view, loading, url) => {
                    if loading { self.annotation_navigation(view); }
                    if let Some(t) = self.tabs.iter_mut().find(|t| t.accepts(view)) {
                        if t.restoring_private && url == BLANK {
                            continue;
                        }
                        t.restoring_private = false;
                        t.loading = loading;
                        #[cfg(target_os = "macos")]
                        if loading && let Some(view) = &t.view {
                            use wry::WebViewExtMacOS;
                            // A cached history entry can already be fully restored at commit.
                            t.loading = unsafe { view.webview().isLoading() };
                        }
                        if browser_store::allowed(&url) {
                            t.history_ready = !t.loading;
                            self.address_box.dirty = true;
                            let was_display = t.address == t.url || t.address.is_empty();
                            t.url = url.clone();
                            if was_display {
                                t.address = if url == BLANK { String::new() } else { url };
                            }
                        }
                        if let Some(v) = &t.view {
                            t.back = v.can_go_back().unwrap_or(false);
                            t.forward = v.can_go_forward().unwrap_or(false);
                        }
                    }
                }
            }
        }
        self.finish_deferred_sleep();
        self.closed_with_downloads.retain(|tab| tab.download.busy());
    }
    fn environment(&mut self, ctx: &egui::Context, dir: &Path) -> Result<()> {
        if self.env.is_some() {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        gtk::init().map_err(|e| anyhow::anyhow!("Cannot initialize the browser: {e}"))?;
        let directory = dir.join("native-browser/default");
        fs::create_dir_all(&directory)?;
        #[cfg(target_os = "macos")]
        let identity = browser_store::identity(dir)?;
        let (tx, rx) = mpsc::channel();
        self.env = Some(Environment {
            ctx: WebContext::new(Some(directory)),
            #[cfg(target_os = "macos")]
            identity,
            events: Events {
                tx,
                ctx: ctx.clone(),
            },
            rx,
            #[cfg(target_os = "linux")]
            gtk_window: None,
            #[cfg(target_os = "linux")]
            gtk_stage: None,
            #[cfg(target_os = "linux")]
            gtk_viewport: std::rc::Rc::new(std::cell::Cell::new((self.viewport.mode, 1.))),
        });
        Ok(())
    }
    pub fn present(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        dir: &Path,
        overlaid: bool,
    ) -> Result<()> {
        self.idle_deadlines(ctx);
        #[cfg(feature = "qa-input")]
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-browser-status-request")))
            .unwrap_or(false)
        {
            let state = self.selected().filter(|_| self.area.is_some()).map(|t| {
                use crate::browser_downloads::DownloadState;
                let downloads = self.downloads.items.iter().map(|item| match item.data.state {
                    DownloadState::Progressing => Value::Null,
                    DownloadState::Completed => serde_json::json!({"Ok":item.data.save_path}),
                    _ => serde_json::json!({"Err":item.data.error}),
                }).collect::<Vec<_>>();
                let mut state = serde_json::json!({
                    "title": t.title, "url": t.url, "back": t.back, "forward": t.forward,
                    "zoom": t.zoom, "matches": t.found, "id": t.id, "viewport": self.viewport.mode,
                    "tabs": self.tabs.len(), "closedTabs": self.recently_closed.len(), "closedTransfers": self.closed_with_downloads.len(), "loaded": !t.loading, "bookmarks": self.bookmarks.as_ref().map(Vec::len),
                    "error": self.error, "downloads": downloads, "annotation": self.annotation_status(ctx),
                    "resizing": self.resizing, "childVisible": t.visible,
                    "resizePreview": self.resizing && self.preview.as_ref().is_some_and(preview::Preview::ready),
                    "expanded": self.expanded, "panelRect": self.area.map(|r| [r.left(),r.top(),r.width(),r.height()]),
                    "menuPreviewCaptures": self.preview_captures, "pageVisualRevision": t.document.visual_revision(),
                    "menuPreview": self.preview.as_ref().is_some_and(preview::Preview::ready) && egui::Popup::is_any_open(ctx),
                    "tabStates":self.tabs.iter().map(|t| serde_json::json!({"id":t.id,"url":t.url,"title":t.title,
                    "sleeping":t.sleeping,"pinned":t.pinned,"autoWaiting":t.idle.waiting_download,"waiting":t.sleep_pending,"webview":t.view.is_some(),"private":t.private})).collect::<Vec<_>>(),
                });
                let keyboard = serde_json::json!({
                    "address": t.address, "findOpen": self.find_open, "findText": self.find,
                    "addressFocused": ctx.memory(|m|m.has_focus(egui::Id::new(("browser-address",t.id)))),
                    "addressSelection": egui::TextEdit::load_state(ctx,egui::Id::new(("browser-address",t.id)))
                        .and_then(|s|s.cursor.char_range()).map(|c|{let r=c.as_sorted_char_range();[r.start,r.end]}),
                    "hostZoom":ctx.zoom_factor(),
                    "findFocused": ctx.memory(|m|m.has_focus(egui::Id::new("browser-find"))),
                });
                if let Value::Object(fields) = keyboard { state.as_object_mut().unwrap().extend(fields); }
                state["addressList"] = serde_json::json!({
                    "open":self.address_box.bounds.is_some(),"highlight":self.address_box.selected,
                    "choices":self.address_box.rows.iter().map(|s|serde_json::json!({"kind":format!("{:?}",s.kind),"url":s.url,"title":s.title})).collect::<Vec<_>>(),
                    "visits":self.history.entries.len(), "servers":self.address_box.servers.iter().map(|s| &s.url).collect::<Vec<_>>(),
                    "preview": self.preview.as_ref().is_some_and(preview::Preview::ready),
                });
                state
            });
            println!("PI_BROWSER {}", state.unwrap_or(Value::Null));
        }
        self.process_clear(ctx, frame, dir);
        let active = self.active;
        if self.area.is_none() { self.preview = None; self.address_box.dismiss(); }
        if self.area.is_none() || self.annotation.as_ref().is_some_and(|s|!self.selected().is_some_and(|t|t.accepts(s.view))) {
            self.annotation = None;
        }
        let frozen = self.annotation_frozen();
        let area = self
            .area
            .take()
            .filter(|r| !overlaid && !self.address_box.covers(*r) && !frozen && !self.resizing && r.width() > 2. && r.height() > 2.);
        let visible_view = area.and_then(|_| self.selected().map(Tab::view_id));
        if self.key_binding.as_ref().is_some_and(|b| Some(b.view) != visible_view) {
            self.key_binding = None;
        }
        for tab in &mut self.tabs {
            if tab.visible && (Some(tab.id) != active || area.is_none()) {
                if let Some(v) = &tab.view {
                    v.set_visible(false)?;
                }
                tab.visible = false;
            }
        }
        #[cfg(target_os = "linux")]
        if self.env.is_some() {
            if let Some(win) = self.env.as_ref().and_then(|e| e.gtk_window.as_ref()) {
                use gtk::prelude::*;
                if area.is_none() && win.is_visible() {
                    win.hide();
                } else if area.is_some() && !win.is_visible() {
                    win.show();
                }
            }
        }
        let Some(area) = area else {
            return Ok(());
        };
        let Some(i) = self.tabs.iter().position(|t| Some(t.id) == active) else {
            return Ok(());
        };
        if self.tabs[i].view.is_none() && (self.tabs[i].url == BLANK || self.tabs[i].failed) {
            return Ok(());
        }
        // Convert UI points to the child window's logical pixels. The platform
        // backing scale is handled by Wry and must not enter CSS viewport math.
        let ui_zoom = ctx.zoom_factor();
        let panel = egui::Rect::from_min_max(
            (area.min.to_vec2() * ui_zoom).to_pos2(),
            (area.max.to_vec2() * ui_zoom).to_pos2(),
        );
        #[cfg(target_os = "linux")]
        let panel = if let Some(win) = self.env.as_ref().and_then(|env| env.gtk_window.as_ref()) {
            use gtk::prelude::*;
            egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(win.allocated_width() as f32, win.allocated_height() as f32),
            )
        } else {
            panel
        };
        #[cfg(target_os = "linux")]
        if let Some(env) = &self.env {
            env.gtk_viewport
                .set((self.viewport.mode, self.tabs[i].zoom));
        }
        let (page, scale) = self.viewport.mode.fit(panel);
        let page_zoom = self.tabs[i].zoom * scale;
        let bounds = wry::Rect {
            position: LogicalPosition::new(page.left().round() as i32, page.top().round() as i32)
                .into(),
            size: LogicalSize::new(
                page.width().round().max(1.) as u32,
                page.height().round().max(1.) as u32,
            )
            .into(),
        };
        if self.tabs[i].view.is_none() {
            self.tabs[i].failed = true;
            self.environment(ctx, dir)?;
            let env = self.env.as_mut().unwrap();
            let t = &mut self.tabs[i];
            let id = t.id;
            let view_id = t.view_id();
            let hook = env.events.clone();
            let on_title = hook.clone();
            let on_popup = hook.clone();
            // Each webview owns its log, including private tabs. No browser message can invoke app commands.
            t.document = Default::default();
            let logs = t.document.clone();
            let navigation = t.document.clone();
            let (download_started, download_completed) =
                t.download.handlers(dir, id, t.private, hook.clone());
            let builder = WebViewBuilder::new_with_web_context(&mut env.ctx)
                .with_url(&t.url)
                .with_bounds(bounds)
                .with_focused(false)
                .with_incognito(t.private)
                .with_initialization_script_for_main_only(include_str!("browser/share/diagnostics.js"), false)
                .with_ipc_handler(move |request| logs.record(request.body()))
                .with_permission_handler(|_| wry::PermissionResponse::Deny)
                .with_navigation_handler(|url| browser_store::allowed(&url))
                .with_on_page_load_handler(move |state, url| {
                    if matches!(state, PageLoadEvent::Started) { navigation.begin(); }
                    hook.emit(Event::Page(
                        view_id,
                        matches!(state, PageLoadEvent::Started),
                        url,
                    ))
                })
                .with_document_title_changed_handler(move |title| {
                    on_title.emit(Event::Title(view_id, title))
                })
                .with_new_window_req_handler(move |url, _| {
                    if browser_store::allowed(&url) {
                        on_popup.emit(Event::Open(view_id, url));
                    }
                    wry::NewWindowResponse::Deny
                })
                .with_download_started_handler(download_started)
                .with_download_completed_handler(download_completed);
            #[cfg(target_os = "macos")]
            let builder = {
                use wry::{WebViewBuilderExtDarwin, WebViewBuilderExtMacos};
                if let Some(store) = &t.private_store {
                    let main =
                        objc2::MainThreadMarker::new().context("WebView needs the UI thread")?;
                    // A fresh configuration avoids retaining the old view's delegates
                    // or user-content controller. Only its ephemeral storage is reused.
                    let config = unsafe { objc2_web_kit::WKWebViewConfiguration::new(main) };
                    unsafe { config.setWebsiteDataStore(store) };
                    builder.with_webview_configuration(config)
                } else {
                    builder.with_data_store_identifier(*env.identity.as_bytes())
                }
            };
            #[cfg(not(target_os = "linux"))]
            let view = builder.build_as_child(frame)?;
            #[cfg(target_os = "linux")]
            let view = {
                use gtk::prelude::*;
                use wry::{
                    WebViewBuilderExtUnix,
                    raw_window_handle::{HasWindowHandle, RawWindowHandle},
                };
                if !matches!(frame.window_handle()?.as_raw(), RawWindowHandle::Xlib(_))
                    || gtk::gdk::Display::default()
                        .is_some_and(|display| display.backend().is_wayland())
                {
                    // Wayland prohibits foreign child surfaces. WebKitGTK uses its native
                    // window while the shared browser address bar and tab controls stay in Pi.
                    let closed = env.events.clone();
                    let win = env.gtk_window.get_or_insert_with(|| {
                        let win = gtk::Window::new(gtk::WindowType::Toplevel);
                        win.set_title("pi Browser");
                        win.set_default_size(800, 640);
                        win.connect_delete_event(move |w, _| {
                            w.hide();
                            closed.emit(Event::CloseStage);
                            gtk::glib::Propagation::Stop
                        });
                        win
                    });
                    env.gtk_viewport.set((self.viewport.mode, t.zoom));
                    let current_mode = env.gtk_viewport.clone();
                    let container = env.gtk_stage.get_or_insert_with(|| {
                        let fixed = gtk::Fixed::new();
                        // Keep the stage shrinkable even when its previous webview
                        // size request exceeds the new Wayland window allocation.
                        let scroll = gtk::ScrolledWindow::new(
                            None::<&gtk::Adjustment>,
                            None::<&gtk::Adjustment>,
                        );
                        scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::External);
                        // The compositor can resize/maximize the stage while the desktop
                        // window is occluded. GTK still owns the webview allocations.
                        let children = fixed.clone();
                        let last = std::cell::Cell::new(None);
                        scroll.connect_size_allocate(move |_, size| {
                            let (mode, user_zoom) = current_mode.get();
                            let layout = (size.width(), size.height(), mode, user_zoom);
                            if last.replace(Some(layout)) == Some(layout) {
                                return;
                            }
                            let (page, scale) = mode.fit(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(size.width() as f32, size.height() as f32),
                            ));
                            for child in children
                                .children()
                                .into_iter()
                                .filter(|view| view.is_visible())
                            {
                                child.set_size_request(
                                    page.width().round().max(1.) as i32,
                                    page.height().round().max(1.) as i32,
                                );
                                children.move_(
                                    &child,
                                    page.min.x.round() as i32,
                                    page.min.y.round() as i32,
                                );
                                let zoom = scale * user_zoom;
                                if (child.property::<f64>("zoom-level") - zoom).abs() > f64::EPSILON
                                {
                                    child.set_property("zoom-level", zoom);
                                }
                            }
                        });
                        scroll.add(&fixed);
                        win.add(&scroll);
                        scroll.show_all();
                        fixed
                    });
                    let view = builder.build_gtk(container)?;
                    win.show();
                    view
                } else {
                    builder.build_as_child(frame)?
                }
            };
            if page_zoom != 1. {
                view.zoom(page_zoom)?;
            }
            #[cfg(target_os = "macos")]
            {
                t.load_watch = Some(mac_navigation::Watch::attach(&view, view_id, env.events.clone()));
            }
            t.applied_zoom = page_zoom;
            t.view = Some(view);
            t.visible = true;
            t.bounds = Some(bounds);
            t.failed = false;
        } else {
            let t = &mut self.tabs[i];
            let v = t.view.as_ref().unwrap();
            if t.bounds != Some(bounds) {
                v.set_bounds(bounds)?;
                t.bounds = Some(bounds);
            }
            if (t.applied_zoom - page_zoom).abs() > f64::EPSILON {
                v.zoom(page_zoom)?;
                t.applied_zoom = page_zoom;
            }
            if !t.visible {
                v.set_visible(true)?;
                t.visible = true;
            }
        }
        if self.key_binding.is_none() {
            let tab = &self.tabs[i];
            if let (Some(view), Some(env)) = (&tab.view, &self.env) {
                self.key_binding = Some(shortcuts::Binding::attach(view, tab.view_id(), env.events.clone())?);
            }
        }
        Ok(())
    }
}
