//! Send keyboard events through AppKit without making the egui test driver draw an extra frame.
use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Weak};
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventModifierFlags as Flags, NSEventType, NSView, NSWindow,
};
use objc2_foundation::{NSOperationQueue, NSPoint, NSString};
use objc2_web_kit::WKWebView;
use serde::Deserialize;
use std::cell::RefCell;
use wry::{WebView, WebViewExtMacOS};

thread_local! {
    static TARGET: RefCell<Option<(Weak<NSWindow>,Weak<WKWebView>)>> = const { RefCell::new(None) };
}

pub(super) fn target(view: &WebView) {
    let page = view.webview();
    if let Some(window) = page.window() {
        TARGET.with_borrow_mut(|target| *target = Some((Weak::new(&window), Weak::new(&page))));
    }
}

pub(crate) fn enqueue(request: String) {
    let callback = RcBlock::new(move || {
        if let Err(error) = post(&request) {
            eprintln!("Browser key: {error}");
        }
    });
    // Only the main queue reads the window and its first responder.
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&callback);
    }
}

#[derive(Deserialize)]
struct Key {
    code: u16,
    text: String,
    #[serde(default)]
    page: bool,
    #[serde(default)]
    command: bool,
    #[serde(default)]
    shift: bool,
    #[serde(default)]
    alt: bool,
}

fn post(json: &str) -> Result<()> {
    let key: Key = serde_json::from_str(json)?;
    let mtm = MainThreadMarker::new().context("Expected AppKit thread")?;
    let (window, page) = TARGET
        .with_borrow(|t| {
            let (window, page) = t.as_ref()?;
            Some((window.load()?, page.load()))
        })
        .context("Missing application window")?;
    if key.page {
        let view = page
            .filter(|v| !v.isHiddenOrHasHiddenAncestor())
            .context("No visible browser page")?;
        if !window
            .firstResponder()
            .and_then(|r| r.downcast::<NSView>().ok())
            .is_some_and(|v| v.isDescendantOf(&view))
        {
            ensure!(
                window.makeFirstResponder(Some(&view)),
                "The page did not receive native keyboard focus"
            );
        }
    }
    let mut flags = Flags::empty();
    flags.set(Flags::Command, key.command);
    flags.set(Flags::Shift, key.shift);
    flags.set(Flags::Option, key.alt);
    let text = NSString::from_str(&key.text);
    let app = NSApplication::sharedApplication(mtm);
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind, NSPoint::ZERO, flags, 0., window.windowNumber(), None, &text, &text, false, key.code,
        ).context("Cannot construct the keyboard event")?;
        app.postEvent_atStart(&event, false);
    }
    Ok(())
}
