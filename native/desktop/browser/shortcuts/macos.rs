use anyhow::{Context, Result};
use block2::RcBlock;
use eframe::egui::Key;
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags as Flags, NSView};
use std::ptr::{self, NonNull};
use wry::{WebView, WebViewExtMacOS};

pub(super) struct Listener(Retained<AnyObject>);

impl Listener {
    pub(super) fn attach(
        view: &WebView,
        dispatch: impl Fn(Key, bool, bool, bool) -> bool + 'static,
    ) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("Browser shortcuts require the window thread")?;
        let page = view.webview();
        let handler = RcBlock::new(move |raw: NonNull<NSEvent>| {
            // AppKit owns this event for the duration of its local monitor callback.
            let event = unsafe { raw.as_ref() };
            let flags = event.modifierFlags();
            let command = flags.contains(Flags::Command);
            let alt = flags.contains(Flags::Option);
            let code = event.keyCode();
            if !command && !alt && code != 96 {
                return raw.as_ptr();
            }
            let Some(window) = event.window(mtm) else {
                return raw.as_ptr();
            };
            if page.window().as_deref() != Some(&window)
                || !window
                    .firstResponder()
                    .and_then(|r| r.downcast::<NSView>().ok())
                    .is_some_and(|r| r.isDescendantOf(&page))
            {
                return raw.as_ptr();
            }
            let key = match code {
                96 => Some(Key::F5),
                123 => Some(Key::ArrowLeft),
                124 => Some(Key::ArrowRight),
                _ => event
                    .charactersIgnoringModifiers()
                    .and_then(|s| Key::from_name(&s.to_string())),
            };
            if key.is_some_and(|k| dispatch(k, command, flags.contains(Flags::Shift), alt)) {
                ptr::null_mut()
            } else {
                raw.as_ptr()
            }
        });
        // Returning the original event forwards it. A null event consumes this accelerator.
        let monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
        };
        Ok(Self(monitor.context(
            "Cannot register the browser shortcut listener",
        )?))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        unsafe { NSEvent::removeMonitor(&self.0) };
    }
}
