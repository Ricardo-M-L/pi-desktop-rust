use super::{BLANK, Browser, Tab};
use anyhow::Result;

const MAX_CLOSED_TABS: usize = 20;

#[derive(Clone, Copy)]
pub(crate) enum CloseTabs {
    Others,
    ToRight,
}

impl Tab {
    pub(super) fn restore_displayed_url(&mut self) {
        if let Some(url) = self.displayed_url()
            && self.url != url
        {
            self.address = if url == BLANK {
                String::new()
            } else {
                url.clone()
            };
            self.url = url;
        }
    }

    pub(super) fn displayed_url(&self) -> Option<String> {
        // Wry can start an attachment without leaving the current document.
        // Keep a sleeping tab's saved URL even when a private view is parked.
        if self.sleeping
            || self.restoring_private
            || (self.loading
                && !self.sleep_pending
                && !self.idle.waiting_download
                && !self.download.busy())
        {
            return None;
        }
        self.view
            .as_ref()?
            .url()
            .ok()
            .filter(|url| super::browser_store::allowed(url))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn incognito_store(
        &self,
    ) -> Option<objc2::rc::Retained<objc2_web_kit::WKWebsiteDataStore>> {
        use wry::WebViewExtMacOS;
        if !self.private {
            return None;
        }
        self.private_store.clone().or_else(|| {
            // The main thread owns these WebViews. Keep only the ephemeral store,
            // allowing the caller to close the page with all of its delegates.
            self.view
                .as_ref()
                .map(|view| unsafe { view.webview().configuration().websiteDataStore() })
        })
    }
}

impl Browser {
    pub fn duplicate_tab(&mut self, id: u64) -> Result<()> {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            return Ok(());
        };
        let url = tab.displayed_url().unwrap_or_else(|| tab.url.clone());
        let private = tab.private;
        #[cfg(target_os = "macos")]
        let store = tab.incognito_store();
        self.open(&url, private)?;
        #[cfg(target_os = "macos")]
        {
            self.selected_mut()?.private_store = store;
        }
        Ok(())
    }

    fn remove_closed(&mut self, mut tab: Tab) {
        // Recently closed is shared with ordinary tabs. Private URLs do not enter it.
        if !tab.private {
            let url = tab.displayed_url().unwrap_or_else(|| tab.url.clone());
            if url != BLANK && super::browser_store::allowed(&url) {
                if self.recently_closed.len() == MAX_CLOSED_TABS {
                    self.recently_closed.pop_front();
                }
                self.recently_closed.push_back(url);
            }
        }
        // Native transfers still have their download delegates on this view.
        // Hide and release it when the last transfer (including fallback) ends.
        if tab.download.busy() {
            if tab.visible
                && let Some(view) = &tab.view
                && let Err(error) = view.set_visible(false)
            {
                self.error = error.to_string();
            }
            tab.visible = false;
            self.closed_with_downloads.push(tab);
        }
    }

    pub fn can_reopen(&self) -> bool {
        !self.recently_closed.is_empty()
    }

    pub fn reopen_closed(&mut self) -> Result<()> {
        if let Some(url) = self.recently_closed.pop_back() {
            self.open(&url, false)?;
        }
        Ok(())
    }

    pub fn close(&mut self, id: u64) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            let closed = self.tabs.remove(index);
            self.remove_closed(closed);
            if self.active == Some(id) {
                self.active = None;
                if let Some(id) = self.tabs.last().map(|tab| tab.id) {
                    self.focus(id);
                }
            }
        }
    }

    pub fn close_siblings(&mut self, id: u64, scope: CloseTabs) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        // Preserve strip order in the same LIFO history as individual closes.
        // Delay focus until removal is complete to avoid waking discarded pages.
        let remaining = match scope {
            CloseTabs::Others => 1,
            CloseTabs::ToRight => index + 1,
        };
        if remaining == self.tabs.len() {
            return;
        }
        let mut keep = Vec::with_capacity(remaining);
        for (i, tab) in std::mem::take(&mut self.tabs).into_iter().enumerate() {
            if i == index || (matches!(scope, CloseTabs::ToRight) && i < index) {
                keep.push(tab);
            } else {
                self.remove_closed(tab);
            }
        }
        self.tabs = keep;
        if !self.tabs.iter().any(|tab| Some(tab.id) == self.active) {
            self.active = None;
            self.focus(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_in_strip_order_and_reopens_eligible_urls_without_retaining_views() {
        let mut b = Browser::default();
        let first = b.open("https://example.org/a", false).unwrap();
        let kept = b.open("https://example.org/b", false).unwrap();
        let c = b.open("https://example.org/c", false).unwrap();
        b.open("https://example.org/d", true).unwrap();
        b.open(BLANK, false).unwrap();
        b.close_siblings(kept, CloseTabs::ToRight);
        assert_eq!(
            b.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
            [first, kept]
        );
        assert_eq!(b.active, Some(kept));
        b.reopen_closed().unwrap();
        assert_ne!(b.active, Some(c));
        assert_eq!(b.selected().unwrap().url, "https://example.org/c");
        assert!(!b.can_reopen());
        b.close_siblings(first, CloseTabs::Others);
        b.reopen_closed().unwrap();
        assert_eq!(b.selected().unwrap().url, "https://example.org/c");
        b.reopen_closed().unwrap();
        assert_eq!(b.selected().unwrap().url, "https://example.org/b");
    }

    #[test]
    fn closing_more_than_twenty_only_keeps_the_recent_urls() {
        let mut b = Browser::default();
        for i in 0..23 {
            let id = b.open(&format!("https://example.org/{i}"), false).unwrap();
            b.close(id);
        }
        for i in (3..23).rev() {
            b.reopen_closed().unwrap();
            assert_eq!(
                b.selected().unwrap().url,
                format!("https://example.org/{i}")
            );
        }
        assert!(!b.can_reopen());
    }
}
