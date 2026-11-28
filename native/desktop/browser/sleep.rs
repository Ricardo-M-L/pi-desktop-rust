//! Release an inactive page and keep the tab available for explicit focus.
use super::{Browser, Tab, browser_store::BLANK};
use anyhow::Result;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct View {
    tab: u64,
    generation: u64,
}
impl Tab {
    pub(super) fn view_id(&self) -> View {
        View {
            tab: self.id,
            generation: self.generation,
        }
    }
    pub(super) fn accepts(&self, view: View) -> bool {
        !self.sleeping && self.view_id() == view
    }
    fn sleep(&mut self) -> Result<()> {
        if self.download.busy() {
            self.sleep_pending = true;
            return Ok(());
        }
        // Address-bar navigations to attachments can leave their provisional URL in the
        // tab while the WebView continues displaying the previous document.
        if (self.sleep_pending || !self.loading)
            && let Some(url) = self.view.as_ref().and_then(|view| view.url().ok())
            && super::browser_store::allowed(&url)
            && self.url != url
        {
            self.address = if url == BLANK {
                String::new()
            } else {
                url.clone()
            };
            self.url = url;
        }
        #[cfg(target_os = "macos")]
        if self.private
            && let Some(view) = &self.view
        {
            use wry::WebViewExtMacOS;
            // The UI thread owns this view and its configuration. Retain only
            // the nonpersistent store so the page and renderer can be released.
            self.private_store = Some(unsafe { view.webview().configuration().websiteDataStore() });
        }
        if self.private && !cfg!(target_os = "macos") {
            // Wry creates a fresh nonpersistent website store when rebuilding an
            // incognito view. Unload the document inside its existing private
            // store so timers and page data go away without signing the user out.
            if let Some(view) = &self.view {
                view.load_url(BLANK)?;
            }
        } else {
            self.generation = self.generation.wrapping_add(1);
            self.view = None;
            self.download = Default::default();
            self.visible = false;
            self.bounds = None;
        }
        self.sleeping = true;
        self.loading = false;
        self.failed = false;
        self.sleep_pending = false;
        self.back = false;
        self.forward = false;
        self.found = None;
        self.find_query.clear();
        self.find_request = self.find_request.wrapping_add(1);
        Ok(())
    }
    pub(super) fn wake(&mut self) -> Result<()> {
        self.sleep_pending = false;
        if !self.sleeping {
            return Ok(());
        }
        if self.private
            && self.url != BLANK
            && let Some(view) = &self.view
        {
            view.load_url(&self.url)?;
            self.restoring_private = true;
        }
        self.sleeping = false;
        Ok(())
    }
}
impl Browser {
    pub(crate) fn sleep_tab(&mut self, id: u64) {
        if self.active == Some(id) {
            return;
        }
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id && !t.sleeping)
            && let Err(error) = t.sleep()
        {
            t.sleep_pending = false;
            self.error = error.to_string();
        }
    }
    pub(super) fn finish_deferred_sleep(&mut self) {
        for tab in &mut self.tabs {
            if tab.sleep_pending
                && self.active != Some(tab.id)
                && !tab.download.busy()
                && let Err(error) = tab.sleep()
            {
                tab.sleep_pending = false;
                self.error = error.to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_inactive_tabs_sleep_and_late_events_cannot_write_to_recreated_views() {
        let mut browser = Browser::default();
        let page = browser.open("https://example.org/a", false).unwrap();
        let old = browser.selected().unwrap().view_id();
        browser.sleep_tab(page);
        assert!(!browser.selected().unwrap().sleeping);
        let current = browser.open("about:blank", false).unwrap();
        browser.sleep_tab(page);
        assert_eq!(browser.active, Some(current));
        assert!(browser.tabs[0].sleeping);
        assert!(!browser.tabs[0].accepts(old));
        browser.focus(page);
        let restored = browser.selected().unwrap();
        assert_eq!(restored.id, page);
        assert_eq!(restored.url, "https://example.org/a");
        assert!(!restored.sleeping);
        assert!(!restored.accepts(old));
        assert!(restored.accepts(restored.view_id()));
    }
}
