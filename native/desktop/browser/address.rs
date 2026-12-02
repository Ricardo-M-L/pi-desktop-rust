use super::{Tab, history::Visit};
use crate::browser_store::{self, BLANK};
use eframe::egui;
use serde_json::Value;
use std::{
    net::{Ipv4Addr, SocketAddr, TcpStream},
    sync::mpsc,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Open,
    Search,
    Tab(u64),
    Bookmark,
    DevServer,
    History,
}

#[derive(Clone, Debug)]
pub(crate) struct Suggestion {
    pub kind: Kind,
    pub title: String,
    pub url: String,
}

fn score(title: &str, url: &str, query: &str) -> u8 {
    let url = url.to_lowercase();
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(&url);
    let host = host
        .strip_prefix("www.")
        .unwrap_or(host)
        .trim_end_matches('/');
    if host.starts_with(query) {
        3
    } else if host
        .split(['.', '/', ':'])
        .any(|part| part.starts_with(query))
    {
        2
    } else if host.contains(query) || title.to_lowercase().contains(query) {
        1
    } else {
        0
    }
}

pub(crate) fn suggestions(
    input: &str,
    engine: Option<&str>,
    tabs: &[Tab],
    active: u64,
    bookmarks: &[Value],
    servers: &[Suggestion],
    history: &[Visit],
) -> Vec<Suggestion> {
    const LIMIT: usize = 8;
    let query = input.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let Ok(url) = browser_store::address(query, engine) else {
        return Vec::new();
    };
    let kind = if url.starts_with(browser_store::search_url(engine)) {
        Kind::Search
    } else {
        Kind::Open
    };
    let mut rows = vec![Suggestion {
        kind,
        title: query.into(),
        url,
    }];
    let q = query.to_lowercase();
    let private = tabs.iter().any(|t| t.id == active && t.private);
    for t in tabs
        .iter()
        .filter(|t| {
            t.id != active
                && (private || !t.private)
                && t.url != BLANK
                && score(&t.title, &t.url, &q) > 0
        })
        .take(3)
    {
        rows.push(Suggestion {
            kind: Kind::Tab(t.id),
            url: t.url.clone(),
            title: t.title.clone(),
        });
    }
    for b in bookmarks {
        if rows.len() >= LIMIT {
            return rows;
        }
        let Some(url) = b["url"].as_str() else {
            continue;
        };
        let title = b["title"].as_str().unwrap_or("");
        if !rows.iter().any(|r| r.url == url) && score(title, url, &q) > 0 {
            rows.push(Suggestion {
                kind: Kind::Bookmark,
                title: title.into(),
                url: url.into(),
            });
        }
    }
    for s in servers {
        if rows.len() >= LIMIT {
            return rows;
        }
        if !rows.iter().any(|r| r.url == s.url) && score(&s.title, &s.url, &q) > 0 {
            rows.push(s.clone());
        }
    }
    let mut ranked: Vec<_> = history
        .iter()
        .filter_map(|v| {
            let rank = score(&v.title, &v.url, &q);
            (rank > 0 && !rows.iter().any(|r| r.url == v.url)).then_some((rank, v))
        })
        .collect();
    ranked.sort_by_key(|(rank, v)| std::cmp::Reverse((*rank, v.visits, v.last_at)));
    for (_, v) in ranked.into_iter().take(LIMIT - rows.len()) {
        rows.push(Suggestion {
            kind: Kind::History,
            title: v.title.clone(),
            url: v.url.clone(),
        });
    }
    rows
}

#[derive(Default)]
pub(crate) struct AddressBox {
    pub owner: Option<u64>,
    pub rows: Vec<Suggestion>,
    pub selected: usize,
    pub dirty: bool,
    pub bounds: Option<egui::Rect>,
    pub new_tab_input: String,
    pub servers: Vec<Suggestion>,
    server_reply: Option<mpsc::Receiver<Vec<Suggestion>>>,
    last_probe: Option<u64>,
}

impl AddressBox {
    pub fn dismiss(&mut self) {
        self.owner = None;
        self.rows.clear();
        self.bounds = None;
        self.selected = 0;
    }

    pub fn covers(&self, area: egui::Rect) -> bool {
        self.bounds.is_some_and(|popup| popup.intersects(area))
    }

    pub fn local_servers(&mut self, ctx: &egui::Context, tab: u64, blank: bool) {
        if let Some(reply) = &self.server_reply
            && let Ok(servers) = reply.try_recv()
        {
            self.servers = servers;
            self.server_reply = None;
            self.dirty = true;
        }
        if self.server_reply.is_some()
            || self.last_probe.is_some() && (!blank || self.last_probe == Some(tab))
        {
            return;
        }
        self.last_probe = Some(tab);
        let (tx, rx) = mpsc::channel();
        self.server_reply = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Same fixed loopback development endpoints as the desktop reference. No page requests.
            let ports = [
                (5173, "Vite"),
                (5174, "Vite"),
                (3000, "Local 3000"),
                (3001, "Local 3001"),
                (4173, "Preview"),
                (4321, "Astro"),
                (8000, "Local 8000"),
                (8080, "Local 8080"),
            ];
            let servers = ports
                .into_iter()
                .filter_map(|(port, label)| {
                    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                    TcpStream::connect_timeout(&address, Duration::from_millis(130)).ok()?;
                    Some(Suggestion {
                        kind: Kind::DevServer,
                        title: format!("{label} (:{port})"),
                        url: format!("http://localhost:{port}"),
                    })
                })
                .collect();
            if tx.send(servers).is_ok() {
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::Browser;
    use serde_json::json;

    #[test]
    fn address_results_order_open_tabs_bookmarks_servers_and_ranked_history() {
        let mut browser = Browser::default();
        let other = browser.open("https://gitlab.example/", false).unwrap();
        browser.open("https://git-private.example/", true).unwrap();
        let id = browser.open("https://git-active.example/", false).unwrap();
        let bookmark = "https://example.org/guide";
        let items = vec![
            json!({"title":"Git notes","url":bookmark}),
            json!({"title":"GitLab","url":"https://gitlab.example/"}),
        ];
        let servers = vec![Suggestion {
            kind: Kind::DevServer,
            title: "Git (:3000)".into(),
            url: "http://localhost:3000".into(),
        }];
        let mut history = Vec::new();
        for (url, visits, at) in [
            ("https://misc.example/", 999, 9),
            ("https://docs.git.example/", 10, 3),
            ("https://git.example/older", 5, 1),
            ("https://git.example/newer", 5, 6),
            ("https://git.example/popular", 7, 1),
            (bookmark, 500, 0),
        ] {
            history.push(Visit {
                url: url.into(),
                title: "Git Guide".into(),
                visits,
                last_at: at,
            });
        }
        let rows = suggestions(
            " git ",
            Some("duckduckgo"),
            &browser.tabs,
            id,
            &items,
            &servers,
            &history,
        );
        assert_eq!(
            rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
            [
                Kind::Search,
                Kind::Tab(other),
                Kind::Bookmark,
                Kind::DevServer,
                Kind::History,
                Kind::History,
                Kind::History,
                Kind::History
            ]
        );
        assert_eq!(rows[0].url, "https://duckduckgo.com/?q=git");
        assert_eq!(
            rows[4..].iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
            [
                "https://git.example/popular",
                "https://git.example/newer",
                "https://git.example/older",
                "https://docs.git.example/"
            ]
        );
        assert!(suggestions("  ", None, &[], 1, &[], &[], &[]).is_empty());
        assert_eq!(
            suggestions("localhost:5173", None, &[], 1, &[], &[], &[])[0].kind,
            Kind::Open
        );
    }
}
