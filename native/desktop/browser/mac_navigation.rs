//! WebKit may restore a history entry from the page cache without a finish delegate call.
//! Observe the native loading flag so controls become available as soon as the page is ready.
use super::{Event, Events, sleep::View};
use objc2::{
    AllocAnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
};
use objc2_foundation::{
    NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions,
    NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSString, ns_string,
};
use objc2_web_kit::WKWebView;
use std::ffi::c_void;
use wry::{WebView, WebViewExtMacOS};

struct State {
    view: View,
    events: Events,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = State]
    #[name = "PiDesktopBrowserLoadObserver"]
    struct Observer;

    unsafe impl NSObjectProtocol for Observer {}
    impl Observer {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn changed(&self, _path: Option<&NSString>, object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>, _context: *mut c_void) {
            if object.and_then(|o| o.downcast_ref::<WKWebView>()).is_some_and(|v| !unsafe { v.isLoading() }) {
                self.ivars().events.emit(Event::NativeLoadFinished(self.ivars().view));
            }
        }
    }
);

pub(super) struct Watch {
    page: Retained<WKWebView>,
    observer: Retained<Observer>,
}

impl Watch {
    pub(super) fn attach(view: &WebView, id: View, events: Events) -> Self {
        let page: Retained<WKWebView> = view.webview().into_super();
        let observer = Observer::alloc().set_ivars(State { view: id, events });
        let observer: Retained<Observer> = unsafe { msg_send![super(observer), init] };
        unsafe {
            page.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("loading"),
                NSKeyValueObservingOptions::empty(),
                std::ptr::null_mut(),
            );
        }
        Self { page, observer }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            self.page
                .removeObserver_forKeyPath(&self.observer, ns_string!("loading"));
        }
    }
}
