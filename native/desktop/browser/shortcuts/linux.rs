use anyhow::Result;
use eframe::egui::Key;
use gtk::{
    gdk::{ModifierType, keys::constants},
    glib::{Propagation, SignalHandlerId},
    prelude::*,
};
use wry::{WebView, WebViewExtUnix};

pub(super) struct Listener {
    page: webkit2gtk::WebView,
    handler: Option<SignalHandlerId>,
}

impl Listener {
    pub(super) fn attach(
        view: &WebView,
        dispatch: impl Fn(Key, bool, bool, bool) -> bool + 'static,
    ) -> Result<Self> {
        let page = view.webview();
        let handler = page.connect_key_press_event(move |_, event| {
            let flags = event.state();
            let ctrl = flags.contains(ModifierType::CONTROL_MASK);
            let alt = flags.contains(ModifierType::MOD1_MASK);
            let key = match event.keyval() {
                constants::F5 => Some(Key::F5),
                constants::Left => Some(Key::ArrowLeft),
                constants::Right => Some(Key::ArrowRight),
                symbol if ctrl => symbol
                    .to_unicode()
                    .and_then(|c| Key::from_name(c.encode_utf8(&mut [0; 4]))),
                _ => None,
            };
            if key.is_some_and(|k| dispatch(k, ctrl, flags.contains(ModifierType::SHIFT_MASK), alt))
            {
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
        Ok(Self {
            page,
            handler: Some(handler),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(handler) = self.handler.take() {
            self.page.disconnect(handler);
        }
    }
}
