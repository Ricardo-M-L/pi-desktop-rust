// WKWebView's native Find inspects rendered text, including opaque script-disabled
// frames, without executing JavaScript or requiring permission to capture the screen.
use std::{
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wry::{WebView, WebViewExtMacOS};

pub(super) struct Find {
    text: String,
    next: Instant,
    matched: Arc<AtomicBool>,
}

impl Find {
    pub(super) fn requested() -> Option<Self> {
        let text = std::env::var("PI_DESKTOP_QA_PREVIEW_FIND").ok()?;
        Some(Self {
            text,
            next: Instant::now(),
            matched: Default::default(),
        })
    }

    pub(super) fn poll(&mut self, view: &WebView) {
        if self.matched.load(Ordering::Acquire) || Instant::now() < self.next {
            return;
        }
        self.next = Instant::now() + Duration::from_millis(250);
        let matched = self.matched.clone();
        let callback = block2::RcBlock::new(move |result: NonNull<objc2_web_kit::WKFindResult>| {
            // WebKit supplies the live result object and retains the completion block.
            if unsafe { result.as_ref().matchFound() } && !matched.swap(true, Ordering::AcqRel) {
                println!("PI_FILE_PREVIEW_MATCHED_TEXT");
            }
        });
        let text = objc2_foundation::NSString::from_str(&self.text);
        unsafe {
            view.webview()
                .findString_withConfiguration_completionHandler(&text, None, &callback)
        };
    }
}
