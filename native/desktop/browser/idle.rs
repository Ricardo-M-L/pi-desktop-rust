//! Schedule eligibility checks only for inactive pages with a concrete deadline.
use super::{Browser, Event, Events, Tab, sleep::View};
use eframe::egui;
use std::time::{Duration, SystemTime};

const IDLE: Duration = Duration::from_secs(15 * 60);
// A playing page can become quiet without changing focus. Recheck only that
// page at the upstream sweep interval. Also bounds retries of a lost OS reply.
const MEDIA_RECHECK: Duration = Duration::from_secs(2 * 60);

#[derive(Default)]
pub(super) struct Idle {
    since: Option<SystemTime>,
    check_at: Option<SystemTime>,
    request: u64,
    pub(super) waiting_download: bool,
}
impl Idle {
    pub(super) fn reset(&mut self, since: Option<SystemTime>) {
        self.since = since;
        self.check_at = since.map(|when| when + IDLE);
        self.waiting_download = false;
        self.request = self.request.wrapping_add(1);
    }
}

#[derive(Default)]
// The reference uses Date.now(): elapsed background time includes system sleep.
// eframe receives only the duration to the next wall-clock deadline.
pub(super) struct Clock {
    #[cfg(feature = "qa-input")]
    frozen: Option<(SystemTime, u64)>,
}
impl Clock {
    pub(super) fn now(&self) -> SystemTime {
        #[cfg(feature = "qa-input")]
        if let Some((origin, seconds)) = self.frozen {
            return origin + Duration::from_secs(seconds);
        }
        SystemTime::now()
    }
    #[cfg(feature = "qa-input")]
    fn command(&mut self, ctx: &egui::Context) {
        if let Some(seconds) =
            ctx.data_mut(|d| d.remove_temp::<u64>(egui::Id::new("qa-browser-clock")))
        {
            let origin = self
                .frozen
                .map(|(origin, _)| origin)
                .unwrap_or_else(SystemTime::now);
            let previous = self.frozen.map_or(0, |(_, n)| n);
            self.frozen = Some((origin, seconds.clamp(previous, 7 * 24 * 60 * 60)));
        }
    }
}

impl Tab {
    fn due(&self, active: Option<u64>) -> Option<SystemTime> {
        if active == Some(self.id)
            || self.sleeping
            || self.pinned
            || self.url == super::BLANK
            || self.sleep_pending
        {
            return None;
        }
        self.idle.check_at
    }

    fn idle_sleep(&mut self, now: SystemTime) -> anyhow::Result<()> {
        #[cfg(feature = "qa-input")]
        let elapsed = self
            .idle
            .since
            .map(|since| now.duration_since(since).unwrap_or_default().as_secs_f64());
        let _ = now;
        self.sleep()?;
        if self.sleeping {
            self.idle.reset(None);
            #[cfg(feature = "qa-input")]
            if std::env::var_os("PI_DESKTOP_QA_IDLE_EVENTS").is_some() {
                println!(
                    "PI_BROWSER_IDLE {}",
                    serde_json::json!({"id":self.id,"idleSeconds":elapsed})
                );
            }
        }
        Ok(())
    }
}

impl Browser {
    pub(super) fn idle_deadlines(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "qa-input")]
        self.idle_clock.command(ctx);
        if self.tabs.len() < 2 {
            return;
        }
        let now = self.idle_clock.now();
        if let Some(deadline) = self.next_idle_deadline(now) {
            ctx.request_repaint_after(deadline.duration_since(now).unwrap_or_default());
        }
    }

    fn next_idle_deadline(&mut self, now: SystemTime) -> Option<SystemTime> {
        let mut earliest: Option<SystemTime> = None;
        let events = self.env.as_ref().map(|env| &env.events);
        for tab in &mut self.tabs {
            let Some(mut due) = tab.due(self.active) else {
                continue;
            };
            if due <= now {
                if tab.download.busy() {
                    tab.idle.waiting_download = true;
                    // A real transfer callback will wake the UI at completion.
                    continue;
                }
                if tab.idle.waiting_download {
                    tab.restore_displayed_url();
                    tab.idle.waiting_download = false;
                }
                tab.idle.request = tab.idle.request.wrapping_add(1);
                due = now + MEDIA_RECHECK;
                tab.idle.check_at = Some(due);
                if let (Some(view), Some(events)) = (&tab.view, events) {
                    media(view, events, tab.view_id(), tab.idle.request);
                } else if let Err(e) = tab.idle_sleep(now) {
                    self.error = e.to_string();
                } else {
                    continue;
                }
            }
            earliest = Some(earliest.map_or(due, |previous| previous.min(due)));
        }
        earliest
    }

    pub(super) fn idle_media(&mut self, view: View, request: u64, quiet: Option<bool>) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.accepts(view)) else {
            return;
        };
        if tab.due(self.active).is_none() || tab.idle.request != request {
            return;
        }
        #[cfg(feature = "qa-input")]
        if std::env::var_os("PI_DESKTOP_QA_IDLE_EVENTS").is_some() {
            println!(
                "PI_BROWSER_IDLE_MEDIA {}",
                serde_json::json!({"id":tab.id,"quiet":quiet})
            );
        }
        match quiet {
            Some(false) => return,
            None => {
                tab.idle.check_at = None;
                return;
            }
            Some(true) => {}
        }
        if tab.download.busy() {
            tab.idle.waiting_download = true;
            tab.idle.check_at = Some(self.idle_clock.now());
            return;
        }
        if let Err(e) = tab.idle_sleep(self.idle_clock.now()) {
            self.error = e.to_string();
        }
    }
}

#[cfg(target_os = "macos")]
fn media(view: &wry::WebView, events: &Events, id: View, request: u64) {
    use objc2_web_kit::WKMediaPlaybackState as State;
    use wry::WebViewExtMacOS;
    let notify = events.clone();
    let callback = block2::RcBlock::new(move |state: State| {
        let quiet = matches!(state, State::None | State::Paused | State::Suspended);
        notify.emit(Event::IdleMedia(id, request, Some(quiet)));
    });
    // Both selectors are main-thread WebKit APIs. Unknown playback state
    // leaves the page awake. WKWebView retains the completion block itself.
    unsafe {
        if objc2::available!(macos = 12.0) {
            view.webview()
                .requestMediaPlaybackStateWithCompletionHandler(&callback);
        } else if objc2::available!(macos = 11.3) {
            #[allow(deprecated)]
            view.webview().requestMediaPlaybackState(&callback);
        } else {
            events.emit(Event::IdleMedia(id, request, None));
        }
    }
}

#[cfg(target_os = "linux")]
fn media(view: &wry::WebView, events: &Events, id: View, request: u64) {
    use gtk::prelude::ObjectExt;
    use wry::WebViewExtUnix;
    let quiet = !view.webview().property::<bool>("is-playing-audio");
    events.emit(Event::IdleMedia(id, request, Some(quiet)));
}

#[cfg(target_os = "windows")]
fn media(view: &wry::WebView, events: &Events, id: View, request: u64) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows_core::{BOOL, Interface};
    use wry::WebViewExtWindows;
    // Query the owning WebView2 controller on its UI thread. Older runtimes
    // which lack this interface keep the page awake.
    let state = (|| -> windows_core::Result<bool> {
        let core: ICoreWebView2_8 = unsafe { view.controller().CoreWebView2()? }.cast()?;
        let mut playing = BOOL::default();
        unsafe {
            core.IsDocumentPlayingAudio(&mut playing)?;
        }
        Ok(!playing.as_bool())
    })();
    events.emit(Event::IdleMedia(id, request, state.ok()));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_next_eligible_deadline_is_armed_and_empty_work_has_no_timer() {
        let mut b = Browser::default();
        for suffix in ["first", "second", "active"] {
            b.open(&format!("https://example.org/{suffix}"), false)
                .unwrap();
        }
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(10000);
        b.tabs[0].idle.reset(Some(base));
        b.tabs[1].idle.reset(Some(base + Duration::from_secs(60)));
        let at = |seconds| base + Duration::from_secs(seconds);
        assert_eq!(b.next_idle_deadline(at(899)), Some(at(900)));
        assert!(!b.tabs[0].sleeping && !b.tabs[1].sleeping);
        assert_eq!(b.next_idle_deadline(at(900)), Some(at(960)));
        assert!(b.tabs[0].sleeping && !b.tabs[1].sleeping);
        b.tabs[1].pinned = true;
        assert_eq!(b.next_idle_deadline(at(959)), None);
        b.tabs[1].pinned = false;
        assert_eq!(b.next_idle_deadline(at(960)), None);
        assert!(b.tabs[1].sleeping && !b.tabs[2].sleeping);
    }

    #[test]
    fn the_deadline_follows_background_focus_and_ignores_a_reply_from_an_earlier_visit() {
        let mut b = Browser::default();
        let a = b.open("https://example.org/a", false).unwrap();
        let other = b.open("about:blank", false).unwrap();
        let now = b.tabs[0].idle.since.unwrap();
        let request = b.tabs[0].idle.request;
        let view = b.tabs[0].view_id();
        assert_eq!(
            b.tabs[0].due(b.active),
            Some(now + Duration::from_secs(900))
        );
        b.tabs[0].pinned = true;
        b.idle_media(view, request, Some(true));
        assert!(!b.tabs[0].sleeping);
        b.tabs[0].pinned = false;
        b.focus(a);
        b.focus(other);
        b.idle_media(view, request, Some(true));
        assert!(!b.tabs[0].sleeping);
        let current = b.tabs[0].idle.request;
        b.idle_media(view, current, Some(false));
        assert!(!b.tabs[0].sleeping);
        b.idle_media(view, current, None);
        assert!(b.tabs[0].due(b.active).is_none());
        b.focus(a);
        b.focus(other);
        assert!(b.tabs[0].due(b.active).is_some());
        b.close(a);
        b.idle_media(view, current, Some(true));
        assert_eq!(b.tabs.len(), 1);
        assert!(b.tabs[0].due(b.active).is_none());
    }
}
