//! Browser shortcuts from the focused native page or the desktop's browser controls.
use super::{BLANK, Browser, Event, Events, sleep::View};
use anyhow::Result;
use eframe::egui::{self, Key};
use wry::WebView;

#[cfg(target_os = "linux")]
#[path = "shortcuts/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "shortcuts/macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "shortcuts/windows.rs"]
mod platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Address,
    Find,
    New,
    Close,
    Reopen,
    Annotate,
    HideStage,
    Zoom(i8),
    Navigate(i8),
}

// The original browser uses a separate handler on its toolbar and inside web contents.
fn action(key: Key, command: bool, shift: bool, alt: bool, page: bool) -> Option<Action> {
    use Action::*;
    Some(match (command, shift, alt, key) {
        (true, false, false, Key::L) => Address,
        (true, false, false, Key::K) if !page => Address,
        (true, false, false, Key::F) => Find,
        (true, false, false, Key::T) => New,
        (true, false, false, Key::W) => Close,
        (true, true, false, Key::T) => Reopen,
        (true, true, false, Key::A) => Annotate,
        (true, _, false, Key::Plus | Key::Equals) => Zoom(1),
        (true, false, false, Key::Minus) => Zoom(-1),
        (true, false, false, Key::Num0) => Zoom(0),
        (true, true, false, Key::B) if page => HideStage,
        (true, false, false, Key::R) | (false, _, _, Key::F5) if page => Navigate(0),
        (false, _, true, Key::ArrowLeft) if page => Navigate(-1),
        (false, _, true, Key::ArrowRight) if page => Navigate(1),
        _ => return None,
    })
}

pub(super) struct Binding {
    pub(super) view: View,
    _listener: platform::Listener,
}

impl Binding {
    pub(super) fn attach(webview: &WebView, view: View, events: Events) -> Result<Self> {
        #[cfg(all(target_os = "macos", feature = "qa-input"))]
        super::qa_keys::target(webview);
        let listener = platform::Listener::attach(webview, move |key, command, shift, alt| {
            if let Some(action) = action(key, command, shift, alt, true) {
                events.emit(Event::Shortcut(view, action));
                true
            } else {
                false
            }
        })?;
        Ok(Self {
            view,
            _listener: listener,
        })
    }
}

impl Browser {
    pub(crate) fn dismiss_find(&mut self) {
        self.find_open = false;
        #[cfg(feature = "qa-input")]
        println!("PI_BROWSER_FIND_CLOSED");
        self.focus_find = false;
        if let Ok(tab) = self.selected_mut() {
            tab.find_request = tab.find_request.wrapping_add(1);
            tab.found = None;
            tab.find_query.clear();
            if let Some(view) = &tab.view {
                let _ = view.evaluate_script("window.getSelection()?.removeAllRanges()");
            }
        }
    }

    fn run_shortcut(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Address => self.edit_address = true,
            Action::Find => {
                if self.selected().is_some_and(|t| t.url != BLANK) {
                    self.find_open = true;
                    self.focus_find = true;
                }
            }
            Action::New => {
                self.open(BLANK, false)?;
            }
            Action::Close => {
                if let Some(id) = self.active {
                    self.close(id);
                }
            }
            Action::Reopen => {
                self.reopen_closed()?;
            }
            Action::Annotate => {
                if self.annotation_open() || self.selected().is_some_and(|t| t.visible) {
                    self.toggle_annotation()?;
                }
            }
            Action::HideStage => self.close_dock = true,
            Action::Zoom(dir) => self.zoom(dir)?,
            Action::Navigate(dir) => {
                if self.selected().is_some_and(|t| match dir {
                    -1 => t.back,
                    1 => t.forward,
                    _ => t.url != BLANK,
                }) {
                    self.nav(dir)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn page_shortcut(&mut self, from: View, action: Action, _ctx: &egui::Context) {
        let Some(tab) = self.selected().filter(|t| t.visible && t.accepts(from)) else {
            return;
        };
        if matches!(
            action,
            Action::Address
                | Action::Find
                | Action::New
                | Action::Close
                | Action::Annotate
                | Action::HideStage
        ) {
            if let Some(view) = &tab.view {
                if let Err(e) = view.focus_parent() {
                    self.error = e.to_string();
                    return;
                }
                #[cfg(target_os = "linux")]
                if self
                    .env
                    .as_ref()
                    .is_some_and(|env| env.gtk_window.is_some())
                {
                    _ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
            self.chrome_clicked = true;
        }
        if let Err(e) = self.run_shortcut(action) {
            self.error = e.to_string();
        }
    }

    // Called before application-wide shortcuts so the command palette and terminal
    // close command only handle keys that the focused browser controls did not use.
    pub(crate) fn host_shortcuts(&mut self, ctx: &egui::Context) {
        let Some(rect) = self.chrome_rect.take() else {
            self.chrome_clicked = false;
            return;
        };
        if let Some(pos) = ctx.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        }) {
            self.chrome_clicked = rect.contains(pos);
        }
        if !ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        }) {
            return;
        }
        if let Some(focused) = ctx
            .memory(|m| m.focused())
            .and_then(|id| ctx.read_response(id))
        {
            self.chrome_clicked = rect.contains(focused.interact_rect.center());
        }
        if !self.chrome_clicked {
            return;
        }
        let find = egui::Id::new("browser-find");
        // egui clears keyboard focus when Escape arrives, before App::update.
        if self.find_open
            && ctx.memory(|m| {
                m.has_focus(find) || m.focused().is_none() && m.had_focus_last_frame(find)
            })
        {
            let (close, previous, next) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, Key::Escape),
                    i.consume_key(egui::Modifiers::SHIFT, Key::Enter),
                    i.consume_key(egui::Modifiers::NONE, Key::Enter),
                )
            });
            if close {
                self.dismiss_find();
            } else if (previous || next)
                && let Err(e) = self.find_text(if previous { -1 } else { 1 })
            {
                self.error = e.to_string();
            }
        }
        let mut actions = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers: m,
                    ..
                } = e
                    && let Some(action) = action(*key, m.command, m.shift, m.alt, false)
                {
                    actions.push(action);
                    return false;
                }
                true
            })
        });
        for action in actions {
            if let Err(e) = self.run_shortcut(action) {
                self.error = e.to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_queued_for_a_hidden_or_replaced_webview_cannot_close_the_active_tab() {
        let ctx = egui::Context::default();
        let mut browser = Browser::default();
        let first = browser.open("https://example.org/first", false).unwrap();
        let original = browser.selected().unwrap().view_id();
        let second = browser.open("https://example.org/second", false).unwrap();
        browser.selected_mut().unwrap().visible = true;
        browser.page_shortcut(original, Action::Close, &ctx);
        assert_eq!(browser.active, Some(second));
        assert_eq!(browser.tabs.len(), 2);
        browser.focus(first);
        browser.page_shortcut(original, Action::Close, &ctx);
        assert_eq!(browser.tabs.len(), 2);
        let tab = browser.selected_mut().unwrap();
        tab.generation += 1;
        tab.visible = true;
        let replacement = tab.view_id();
        browser.page_shortcut(original, Action::Close, &ctx);
        assert_eq!(browser.tabs.len(), 2);
        browser.page_shortcut(replacement, Action::Close, &ctx);
        assert_eq!(browser.active, Some(second));
        assert_eq!(browser.tabs.len(), 1);
    }

    #[test]
    fn page_and_toolbar_match_the_original_shortcuts_and_leave_typing_to_the_document() {
        use Action::*;
        for page in [true, false] {
            for (key, shift, expected) in [
                (Key::L, false, Address),
                (Key::F, false, Find),
                (Key::T, false, New),
                (Key::W, false, Close),
                (Key::T, true, Reopen),
                (Key::A, true, Annotate),
                (Key::Plus, true, Zoom(1)),
                (Key::Equals, false, Zoom(1)),
                (Key::Minus, false, Zoom(-1)),
                (Key::Num0, false, Zoom(0)),
            ] {
                assert_eq!(action(key, true, shift, false, page), Some(expected));
                assert_eq!(action(key, true, shift, true, page), None);
                assert_eq!(action(key, false, shift, false, page), None);
            }
        }
        for (key, command, shift, alt, expected) in [
            (Key::B, true, true, false, HideStage),
            (Key::R, true, false, false, Navigate(0)),
            (Key::F5, false, false, false, Navigate(0)),
            (Key::ArrowLeft, false, false, true, Navigate(-1)),
            (Key::ArrowRight, false, false, true, Navigate(1)),
        ] {
            assert_eq!(action(key, command, shift, alt, true), Some(expected));
            assert_eq!(action(key, command, shift, alt, false), None);
        }
        assert_eq!(action(Key::K, true, false, false, false), Some(Address));
        assert_eq!(action(Key::K, true, false, false, true), None);
    }
}
