//! Keyboard navigation shared by the activity rail, composer, and settings.
mod bindings;
mod palette;
mod tree;

use crate::{
    app::{App, Lang},
    storage,
};
use bindings::{Bindings, SHORTCUTS, Shortcut};
use eframe::egui::{self, Key, Modifiers, Ui};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn tr(language: Lang, key: &'static str) -> &'static str {
    let language = language.code();
    include!(concat!(env!("OUT_DIR"), "/navigation-labels.rs"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Overlay {
    Palette,
    Help,
    Tree,
    Fork,
}

#[derive(Default)]
pub(crate) struct Navigation {
    overlay: Option<Overlay>,
    bindings: Bindings,
    listening: Option<Shortcut>,
    focus_pending: bool,
    animate_open: bool,
    previous: Option<egui::Id>,
    previous_terminal: bool,
    last_escape: Option<Instant>,
    query: String,
    selected: usize,
    keys: Vec<Key>,
    tree: tree::Tree,
}
impl Navigation {
    pub(crate) fn load(profile: &Path) -> Self {
        let bindings = Bindings::load(profile).unwrap_or_else(|e| {
            eprintln!("Could not read keyboard shortcuts: {e:#}");
            Bindings::default()
        });
        Self {
            bindings,
            ..Self::default()
        }
    }
    pub(crate) fn open(&self) -> bool {
        self.overlay.is_some()
    }
    fn focus_search(&mut self, search: &egui::Response) {
        if std::mem::take(&mut self.focus_pending) {
            search.request_focus();
        }
        search.ctx.memory_mut(|m| {
            m.set_focus_lock_filter(
                search.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                    ..Default::default()
                },
            )
        });
    }
}

impl App {
    pub(crate) fn show_navigation(&mut self, ctx: &egui::Context, overlay: Overlay) {
        if !self.navigation.open() {
            self.navigation.previous = ctx.memory(|m| m.focused());
            self.navigation.previous_terminal = self.term_focus;
        }
        self.term_focus = false;
        self.navigation.listening = None;
        self.navigation.overlay = Some(overlay);
        // Key commands are ready to act on immediately, including between consecutive shortcuts.
        self.navigation.animate_open = ctx.input(|i| i.pointer.any_click());
        self.navigation.focus_pending = true;
        self.navigation.query.clear();
        self.navigation.selected = 0;
        self.navigation.keys.clear();
        self.navigation.last_escape = None;
        self.navigation.tree = Default::default();
        if matches!(overlay, Overlay::Tree | Overlay::Palette) {
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("navigation-search")));
        }
        if matches!(overlay, Overlay::Tree | Overlay::Fork)
            && let Some(i) = self.selected
            && self.chats[i].file.is_some()
        {
            self.read(i);
        }
        ctx.request_repaint();
    }
    fn dismiss_navigation(&mut self, ctx: &egui::Context, restore: bool) {
        self.navigation.overlay = None;
        self.navigation.keys.clear();
        self.navigation.last_escape = None;
        if let Some(id) = self.navigation.previous.take()
            && restore
        {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        self.term_focus = restore && self.navigation.previous_terminal;
        ctx.request_repaint();
    }
    /// Consume navigation keystrokes before the editor or the terminal can act on them.
    pub(crate) fn navigation_keys(&mut self, ctx: &egui::Context) -> bool {
        let focus_change = ctx.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::WindowFocused(focused) => Some(*focused),
                _ => None,
            })
        });
        if focus_change == Some(true)
            && let Ok(b) = Bindings::load(&self.paths.desktop)
        {
            self.navigation.bindings = b;
        }
        if !self.settings
            || self.preferences.section != crate::preferences::Section::General
            || focus_change == Some(false)
        {
            self.navigation.listening = None;
        }
        if let Some(which) = self.navigation.listening {
            if let Some(press) = bindings::take(ctx, false, |_, _, _| true) {
                if press.key != Key::Escape {
                    match Bindings::save(&self.paths.desktop, which, &press.text, press.mods) {
                        Ok(b) => self.navigation.bindings = b,
                        Err(e) => self.error = e.to_string(),
                    }
                }
                self.navigation.listening = None;
            }
            return true;
        }
        if let Some(overlay) = self.navigation.overlay {
            let search_id = egui::Id::new("navigation-search");
            let searching = ctx.memory(|m| {
                m.has_focus(search_id)
                    || (m.focused().is_none() && m.had_focus_last_frame(search_id))
            });
            while let Some(p) = bindings::take(ctx, true, |text, key, mods| {
                let unmodified = mods.is_none();
                key == Key::Escape
                    || (unmodified && matches!(key, Key::ArrowUp | Key::ArrowDown | Key::Enter))
                    || (unmodified
                        && overlay == Overlay::Tree
                        && !searching
                        && matches!(key, Key::ArrowLeft | Key::ArrowRight))
                    || (unmodified
                        && overlay == Overlay::Palette
                        && self.navigation.query.is_empty()
                        && matches!(text, "1" | "2" | "3" | "4" | "5" | "6"))
            }) {
                if p.key == Key::Escape {
                    if overlay == Overlay::Tree && searching && !self.navigation.query.is_empty() {
                        self.navigation.query.clear();
                        self.navigation.focus_pending = true;
                    } else {
                        self.dismiss_navigation(ctx, true);
                    }
                    break;
                }
                self.navigation.keys.push(p.key);
            }
            return true;
        }
        let b = &self.navigation.bindings;
        if let Some(p) = bindings::take(ctx, false, |text, key, mods| {
            bindings::shortcut(b, text, key, mods).is_some()
        }) && let Some(which) = bindings::shortcut(b, &p.text, p.key, p.mods)
        {
            match which {
                Shortcut::Palette => self.show_navigation(ctx, Overlay::Palette),
                Shortcut::Help => self.show_navigation(ctx, Overlay::Help),
                Shortcut::Notification => {
                    if let Some(card) = self.notifications.inbox.cards.front().cloned() {
                        if let Err(e) = self.open_notice(ctx, &card) {
                            self.error = e.to_string();
                        }
                    } else {
                        self.notifications.open = true;
                    }
                }
            }
            return true;
        }
        if !self.settings
            && !self.term_focus
            && !self.window_overlay(ctx)
            && (self.project.is_some() || self.selected.is_some())
            && ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key {
                            key: Key::Escape,
                            pressed: true,
                            repeat: false,
                            ..
                        }
                    )
                })
            })
        {
            if self.selected.is_some_and(|i| {
                let c = &self.chats[i];
                !c.draft.trim().is_empty()
                    || !c.attachments.is_empty()
                    || !c.pending_images.is_empty()
                    || c.inline.count() > 0
            }) {
                self.navigation.last_escape = None;
                return false;
            }
            let now = Instant::now();
            let gap = self
                .navigation
                .last_escape
                .replace(now)
                .map(|last| now - last);
            if gap.is_some_and(|d| {
                (Duration::from_millis(40)..=Duration::from_millis(500)).contains(&d)
            }) {
                let settings = storage::read_object(&self.paths.settings()).unwrap_or_default();
                let overlay = match settings.get("doubleEscapeAction").and_then(|v| v.as_str()) {
                    Some("none") => return false,
                    Some("fork") => Overlay::Fork,
                    _ => Overlay::Tree,
                };
                ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                self.show_navigation(ctx, overlay);
                return true;
            }
        }
        false
    }
    pub(crate) fn navigation_ui(&mut self, ctx: &egui::Context) {
        match self.navigation.overlay {
            Some(Overlay::Palette) => self.palette_ui(ctx),
            Some(Overlay::Help) => self.shortcut_sheet(ctx),
            Some(overlay) => self.tree_overlay(ctx, overlay),
            None => {}
        }
        #[cfg(feature = "qa-input")]
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-navigation-status")))
            .unwrap_or(false)
        {
            let chat = self.selected.map(|i| &self.chats[i]);
            println!(
                "PI_NAVIGATION {}",
                serde_json::json!({"overlay":self.navigation.overlay.map(|o|format!("{o:?}").to_lowercase()),
                "settings":self.settings,"general":self.preferences.section==crate::preferences::Section::General,"listening":self.navigation.listening.map(|s|s.field_id()),
                "draft":chat.map(|c|&c.draft),"session":chat.and_then(|c|c.file.as_ref()),"workers":self.chats.iter().filter(|c|c.worker.is_some()).count(),
                "composerFocus":self.selected.is_some_and(|i|ctx.memory(|m|m.has_focus(crate::completions::editor_id(i)))),
                "run":self.dock.shows(crate::app::Dock::Run),"files":self.dock.shows(crate::app::Dock::Files),
                "context":self.dock.shows(crate::app::Dock::Context),"branch":self.branch_panel.open,"inbox":self.notifications.open,
                "treeRows":self.navigation.tree.len(),"query":self.navigation.query})
            );
        }
    }
    pub(crate) fn shortcut_settings(&mut self, ui: &mut Ui) {
        let l = self.lang;
        ui.separator();
        ui.strong(tr(l, "shortcuts.title"));
        for which in SHORTCUTS {
            let focus = egui::Id::new(("shortcut-binding", which.field_id()));
            let listening = self.navigation.listening == Some(which);
            ui.horizontal(|ui| {
                ui.label(which.label(l));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let text = if listening {
                        tr(l, "shortcuts.listen").to_string()
                    } else {
                        self.navigation.bindings.get(which).display()
                    };
                    let button = ui
                        .push_id(focus, |ui| {
                            ui.add(egui::Button::new(text).selected(listening))
                        })
                        .inner;
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, which.label(l))
                    });
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(
                        ui,
                        &button,
                        &format!("Record shortcut {}", which.field_id()),
                    );
                    if button.clicked() {
                        self.navigation.listening = Some(which);
                        button.request_focus();
                    } else if listening && button.clicked_elsewhere() {
                        self.navigation.listening = None;
                    }
                });
            });
        }
    }
    fn shortcut_sheet(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        let id = egui::Id::new("shortcut-sheet");
        let area = egui::Modal::default_area(id).fade_in(self.navigation.animate_open);
        let modal = egui::Modal::new(id).area(area).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 52.).clamp(120., 420.));
            let mut done = false;
            ui.horizontal(|ui| {
                ui.heading(tr(l, "shortcuts.title"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let close = ui.button(tr(l, "commandPalette.close"));
                    if std::mem::take(&mut self.navigation.focus_pending) {
                        close.request_focus();
                    }
                    done = close.clicked();
                });
            });
            ui.add_space(4.);
            let mut row = |title: &str, keys: &str| {
                ui.horizontal(|ui| {
                    ui.label(title);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.monospace(keys)
                    });
                });
            };
            for which in SHORTCUTS {
                row(
                    which.label(l),
                    &self.navigation.bindings.get(which).display(),
                );
            }
            for (name, keys) in [
                ("shortcuts.sessionTree", "Esc Esc"),
                ("shortcuts.restoreQueue", "Alt ↑"),
                ("shortcuts.stopOrDismiss", "Esc"),
            ] {
                row(tr(l, name), keys);
            }
            done
        });
        if modal.inner
            || modal.backdrop_response.clicked()
            || self.navigation.keys.contains(&Key::Enter)
        {
            self.dismiss_navigation(ctx, true);
        }
        self.navigation.keys.clear();
    }
}
