use super::{Browser, Event, Events, Tab};
use crate::browser_downloads::{Handler, aria::Options};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

fn consume_retry(retries: &mut HashMap<String, usize>, url: &str) -> bool {
    let Some(remaining) = retries.get_mut(url) else {
        return false;
    };
    *remaining -= 1;
    if *remaining == 0 {
        retries.remove(url);
    }
    true
}

#[derive(Clone, Default)]
pub(super) struct TabDownloads {
    handler: Option<Handler>,
    transfers: Arc<()>,
    // A fallback for this tab is allowed through Wry once for each attempt.
    retries: Rc<RefCell<HashMap<String, usize>>>,
}
impl TabDownloads {
    pub(super) fn busy(&self) -> bool {
        Arc::strong_count(&self.transfers) > 1
            || !self.retries.borrow().is_empty()
            || self.handler.as_ref().is_some_and(Handler::is_receiving)
    }
    pub(super) fn handlers(
        &mut self,
        profile: &Path,
        tab: u64,
        private: bool,
        events: Events,
    ) -> (
        impl FnMut(String, &mut PathBuf) -> bool + 'static,
        impl Fn(String, Option<PathBuf>, bool) + 'static,
    ) {
        let notify = events.clone();
        let mut handler = Handler::new(private, move |e| notify.emit(Event::Download(e)));
        self.handler = Some(handler.clone());
        let completed = handler.clone();
        let profile = profile.to_path_buf();
        let retries = self.retries.clone();
        let transfers = Arc::downgrade(&self.transfers);
        (
            move |url, dest| {
                let fallback = consume_retry(&mut retries.borrow_mut(), &url);
                if !private
                    && !fallback
                    && let Some(options) = Options::from_file(&profile, &url)
                    && let Some(transfer) = transfers.upgrade()
                {
                    events.emit(Event::ChooseDownloader(
                        tab,
                        url,
                        dest.clone(),
                        options,
                        transfer,
                    ));
                    false
                } else {
                    handler.start(url, dest)
                }
            },
            move |url, path, ok| completed.finish(url, path, ok),
        )
    }
}
impl Tab {
    fn retry_download(&mut self, url: &str) -> anyhow::Result<()> {
        let view = self
            .view
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("The download tab is closed"))?;
        *self
            .download
            .retries
            .borrow_mut()
            .entry(url.to_owned())
            .or_default() += 1;
        if let Err(e) = view.load_url(url) {
            consume_retry(&mut self.download.retries.borrow_mut(), url);
            return Err(e.into());
        }
        Ok(())
    }
}
#[cfg(any(target_os = "macos", test))]
fn domain_applies(host: &str, domain: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    let domain = domain.trim_start_matches('.').trim_matches(['[', ']']);
    let Some((prefix, suffix)) = host
        .len()
        .checked_sub(domain.len())
        .and_then(|offset| host.split_at_checked(offset))
    else {
        return false;
    };
    !domain.is_empty()
        && (prefix.is_empty() || prefix.ends_with('.'))
        && suffix.eq_ignore_ascii_case(domain)
}

fn anonymous_download(view: &wry::WebView, url: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        // Wry 0.58's WK implementation compares Url::domain() literally. It misses
        // numeric hosts and parent-domain cookies. Inspect only cookie domains in
        // this app-owned store and keep any match in the WebView.
        let Ok(address) = url::Url::parse(url) else {
            return false;
        };
        let Some(host) = address.host_str() else {
            return false;
        };
        view.cookies().is_ok_and(|cookies| {
            !cookies.iter().any(|c| {
                c.domain()
                    .is_none_or(|domain| domain.is_empty() || domain_applies(host, domain))
            })
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        view.cookies_for_url(url)
            .is_ok_and(|cookies| cookies.is_empty())
    }
}

impl Browser {
    pub(super) fn choose_downloader(
        &mut self,
        tab_id: u64,
        url: String,
        dest: PathBuf,
        options: Options,
        transfer: Arc<()>,
    ) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .chain(&mut self.closed_with_downloads)
            .find(|t| t.id == tab_id)
        else {
            return;
        };
        let Some(events) = self.env.as_ref().map(|e| e.events.clone()) else {
            return;
        };
        // Keep signed-in downloads in WebKit/WebView2. The external downloader only
        // receives a URL. No cookie or authorization header is copied to its process.
        let can_accelerate = tab
            .view
            .as_ref()
            .is_some_and(|v| anonymous_download(v, &url));
        let fallback_url = url.clone();
        if can_accelerate
            && tab.download.handler.as_ref().is_some_and(|h| {
                h.accelerate(url.clone(), &dest, options, move |id, result, retry| {
                    if retry {
                        events.emit(Event::Download(crate::browser_downloads::Event::Replaced(
                            id,
                        )));
                        events.emit(Event::RetryDownload(tab_id, fallback_url, transfer));
                    } else {
                        drop(transfer);
                        events.emit(Event::Download(crate::browser_downloads::Event::End(
                            id, result,
                        )));
                    }
                })
            })
        {
            return;
        }
        if let Err(e) = tab.retry_download(&url) {
            self.downloads.error = e.to_string();
        }
    }
    pub(super) fn retry_download(&mut self, tab_id: u64, url: &str) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .chain(&mut self.closed_with_downloads)
            .find(|t| t.id == tab_id)
            && let Err(e) = tab.retry_download(url)
        {
            self.downloads.error = e.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_sleep_waits_for_every_transfer_and_refocusing_cancels_it() {
        let mut browser = Browser::default();
        let source = browser.open("https://example.org/a", false).unwrap();
        let first = browser.tabs[0].download.transfers.clone();
        let second = first.clone();
        let other = browser.open("about:blank", false).unwrap();
        browser.sleep_tab(source);
        assert!(browser.tabs[0].sleep_pending);
        drop(first);
        browser.finish_deferred_sleep();
        assert!(!browser.tabs[0].sleeping);

        browser.focus(source);
        drop(second);
        browser.finish_deferred_sleep();
        assert!(!browser.tabs[0].sleep_pending && !browser.tabs[0].sleeping);

        let lease = browser.tabs[0].download.transfers.clone();
        browser.focus(other);
        browser.sleep_tab(source);
        drop(lease);
        browser.finish_deferred_sleep();
        assert!(browser.tabs[0].sleeping && !browser.tabs[0].sleep_pending);
    }

    #[test]
    fn failed_fallback_only_releases_its_own_same_url_retry() {
        let mut retries = HashMap::from([("download".into(), 2)]);
        assert!(consume_retry(&mut retries, "download"));
        assert_eq!(retries.get("download"), Some(&1));
        assert!(consume_retry(&mut retries, "download"));
        assert!(retries.is_empty());
        assert!(!consume_retry(&mut retries, "download"));
    }

    #[test]
    fn domain_matches_ip_hosts_and_parent_domains_without_suffix_collisions() {
        for (host, domain, applies) in [
            ("127.0.0.1", "127.0.0.1", true),
            ("[::1]", "::1", true),
            ("cdn.example.org", ".Example.org", true),
            ("a.b.example.org", "example.org", true),
            ("example.org", "example.org", true),
            ("badexample.org", "example.org", false),
            ("example.org", "other.example.org", false),
        ] {
            assert_eq!(domain_applies(host, domain), applies);
        }
    }
}
