//! Observe the XDG desktop appearance on the existing GLib event loop.
//! Winit 0.30 does not supply a system theme for X11 or Wayland.
use eframe::egui::{Context, Theme};
use gtk::gio::{self, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const OBJECT: &str = "/org/freedesktop/portal/desktop";
const APPEARANCE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME: &str = "color-scheme";

pub(crate) struct Appearance {
    state: Rc<State>,
    _desktop_settings: Option<gio::Settings>,
}

struct State {
    ctx: Context,
    portal: Cell<Option<Theme>>,
    desktop: Cell<Option<Theme>>,
    change: Cell<u64>,
    signal: RefCell<Option<gio::SignalSubscription>>,
    owner: RefCell<Option<gio::WatcherId>>,
}

impl Appearance {
    pub(crate) fn new(ctx: &Context) -> Self {
        let state = Rc::new(State {
            ctx: ctx.clone(),
            portal: Cell::new(None),
            desktop: Cell::new(None),
            change: Cell::new(0),
            signal: RefCell::default(),
            owner: RefCell::default(),
        });
        let desktop_settings = watch_desktop_settings(&state);
        let weak = Rc::downgrade(&state);
        gio::bus_get(
            gio::BusType::Session,
            None::<&gio::Cancellable>,
            move |result| {
                if let (Some(state), Ok(bus)) = (weak.upgrade(), result) {
                    let appearing = Rc::downgrade(&state);
                    let disappearing = Rc::downgrade(&state);
                    let owner = gio::bus_watch_name_on_connection(
                        &bus,
                        PORTAL,
                        gio::BusNameWatcherFlags::AUTO_START,
                        move |bus, _, owner| {
                            if let Some(state) = appearing.upgrade() {
                                state.attach(&bus, owner);
                            }
                        },
                        move |_, _| {
                            if let Some(state) = disappearing.upgrade() {
                                state.signal.borrow_mut().take();
                                state.portal_changed(None);
                            }
                        },
                    );
                    state.owner.replace(Some(owner));
                }
            },
        );
        Self {
            state,
            _desktop_settings: desktop_settings,
        }
    }

    pub(crate) fn apply(&self, raw: &mut eframe::egui::RawInput) {
        if let Some(theme) = self.state.effective_theme() {
            raw.system_theme = Some(theme);
        }
    }
}

impl State {
    fn effective_theme(&self) -> Option<Theme> {
        self.portal.get().or(self.desktop.get())
    }

    fn update(&self, source: &Cell<Option<Theme>>, theme: Option<Theme>) {
        let before = self.effective_theme();
        source.set(theme);
        if before != self.effective_theme() {
            self.ctx.request_repaint();
        }
    }

    fn portal_changed(&self, theme: Option<Theme>) {
        self.change.set(self.change.get().wrapping_add(1));
        self.update(&self.portal, theme);
    }

    fn attach(self: &Rc<Self>, bus: &gio::DBusConnection, owner: &str) {
        let weak = Rc::downgrade(self);
        let subscription = bus.subscribe_to_signal(
            Some(owner),
            Some(SETTINGS),
            Some("SettingChanged"),
            Some(OBJECT),
            Some(APPEARANCE),
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let Some((_, key, value)) =
                    signal.parameters.get::<(String, String, glib::Variant)>()
                else {
                    return;
                };
                if key == COLOR_SCHEME
                    && let Some(state) = weak.upgrade()
                {
                    state.portal_changed(portal_theme(&value));
                }
            },
        );
        self.signal.replace(Some(subscription));
        // A signal or a replacement portal can arrive while the initial read is in flight.
        let version = self.change.get().wrapping_add(1);
        self.change.set(version);
        let weak = Rc::downgrade(self);
        bus.call(
            Some(owner),
            OBJECT,
            SETTINGS,
            "Read",
            Some(&(APPEARANCE, COLOR_SCHEME).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            3000,
            None::<&gio::Cancellable>,
            move |reply| {
                if let Some(state) = weak.upgrade()
                    && state.change.get() == version
                    && let Some((value,)) = reply.ok().and_then(|v| v.get::<(glib::Variant,)>())
                {
                    state.portal_changed(portal_theme(&value));
                }
            },
        );
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.get_mut().take() {
            gio::bus_unwatch_name(owner);
        }
    }
}

fn portal_theme(value: &glib::Variant) -> Option<Theme> {
    // Legacy Read adds a variant wrapper. A SettingChanged signal does not.
    let inner = if value.type_() == glib::VariantTy::VARIANT {
        value.as_variant()
    } else {
        None
    };
    match inner.as_ref().unwrap_or(value).get::<u32>() {
        Some(1) => Some(Theme::Dark),
        Some(2) => Some(Theme::Light),
        _ => None,
    }
}

fn watch_desktop_settings(state: &Rc<State>) -> Option<gio::Settings> {
    let schema =
        gio::SettingsSchemaSource::default()?.lookup("org.gnome.desktop.interface", true)?;
    let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
    let weak = Rc::downgrade(state);
    let refresh = move |settings: &gio::Settings| {
        let scheme = schema
            .has_key(COLOR_SCHEME)
            .then(|| settings.string(COLOR_SCHEME));
        let theme = match scheme.as_deref() {
            Some("prefer-dark") => Some(Theme::Dark),
            Some("prefer-light") => Some(Theme::Light),
            _ if schema.has_key("gtk-theme") => {
                let name = settings.string("gtk-theme");
                if name.is_empty() {
                    None
                } else if name.to_ascii_lowercase().contains("dark") {
                    Some(Theme::Dark)
                } else {
                    Some(Theme::Light)
                }
            }
            _ => None,
        };
        if let Some(state) = weak.upgrade() {
            state.update(&state.desktop, theme);
        }
    };
    refresh(&settings);
    settings.connect_changed(None, move |settings, key| {
        if matches!(key, COLOR_SCHEME | "gtk-theme") {
            refresh(settings);
        }
    });
    Some(settings)
}

#[cfg(test)]
#[path = "linux_appearance/tests.rs"]
mod tests;
