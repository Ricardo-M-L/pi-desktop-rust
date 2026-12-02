use crate::storage;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{fmt::Write, path::Path, sync::LazyLock};
use url::Url;
use uuid::Uuid;

pub const BLANK: &str = "about:blank";
static LOCAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:localhost|\[::1\]|\d{1,3}(?:\.\d{1,3}){3})(?::\d+)?(?:/|$)").unwrap()
});
static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,}(?::\d+)?(?:/|$)").unwrap()
});

pub(crate) fn looks_like_url(input: &str) -> bool {
    allowed(input) || LOCAL.is_match(input) || DOMAIN.is_match(input)
}

pub fn allowed(link: &str) -> bool {
    link == BLANK
        || (link.len() <= 8192
            && Url::parse(link)
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host()))
}

pub fn address(input: &str, engine: Option<&str>) -> Result<String> {
    let input = input.trim();
    ensure!(input.len() <= 8192, "Address is too long");
    if input.is_empty() || input.eq_ignore_ascii_case(BLANK) {
        return Ok(BLANK.into());
    }
    let prefix = input.get(..8).unwrap_or(input).to_ascii_lowercase();
    if prefix.starts_with("http://") || prefix.starts_with("https://") {
        ensure!(allowed(input), "Invalid web address");
        return Ok(Url::parse(input)?.to_string());
    }
    if !input.chars().any(char::is_whitespace) && (LOCAL.is_match(input) || DOMAIN.is_match(input))
    {
        let scheme = if LOCAL.is_match(input) {
            "http"
        } else {
            "https"
        };
        return Ok(Url::parse(&format!("{scheme}://{input}"))?.to_string());
    }
    let mut query = search_url(engine).to_owned();
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            query.push(b as char);
        } else {
            write!(query, "%{b:02X}")?;
        }
    }
    Ok(query)
}

pub(crate) fn search_url(engine: Option<&str>) -> &'static str {
    match engine {
        Some("duckduckgo") => "https://duckduckgo.com/?q=",
        Some("google") => "https://www.google.com/search?q=",
        Some("baidu") => "https://www.baidu.com/s?wd=",
        _ => "https://www.bing.com/search?q=",
    }
}

pub fn bookmarks(dir: &Path) -> Result<Vec<Value>> {
    storage::read_json(&dir.join("browser-bookmarks.json"))
}

pub fn put_bookmark(dir: &Path, url: &str, title: &str, folder: &str) -> Result<Vec<Value>> {
    ensure!(
        url != BLANK && allowed(url),
        "Choose a web page to bookmark"
    );
    let title = if title.trim().is_empty() {
        url
    } else {
        title.trim()
    };
    storage::edit_json(
        &dir.join("browser-bookmarks.json"),
        |items: &mut Vec<Value>| {
            if let Some(item) = items.iter_mut().find(|b| b["url"] == url) {
                item["title"] = json!(title);
                item["folder"] = json!(folder.trim());
            } else {
                items.push(json!({"id":Uuid::new_v4().to_string(),"url":url,"title":title,"folder":folder.trim(),"createdAt":chrono::Utc::now().timestamp_millis()}));
            }
            Ok(())
        },
    )
}

pub fn remove_bookmark(dir: &Path, id: &str) -> Result<Vec<Value>> {
    storage::edit_json(
        &dir.join("browser-bookmarks.json"),
        |items: &mut Vec<Value>| {
            items.retain(|b| b["id"] != id);
            Ok(())
        },
    )
}

pub fn edit_bookmark(
    dir: &Path,
    id: &str,
    title: &str,
    url: &str,
    folder: &str,
) -> Result<Vec<Value>> {
    ensure!(
        allowed(url) && url != BLANK,
        "Enter an HTTP or HTTPS address"
    );
    storage::edit_json(
        &dir.join("browser-bookmarks.json"),
        |items: &mut Vec<Value>| {
            let item = items
                .iter_mut()
                .find(|v| v["id"] == id)
                .context("This bookmark was removed")?;
            item["url"] = json!(url);
            item["title"] = json!(if title.trim().is_empty() {
                url
            } else {
                title.trim()
            });
            item["folder"] = json!(folder.trim());
            Ok(())
        },
    )
}

pub fn import_bookmarks(dir: &Path, source: &Path) -> Result<Vec<Value>> {
    use std::{collections::HashSet, io::Read};
    let mut bytes = Vec::new();
    std::fs::File::open(source)?
        .take(8_000_001)
        .read_to_end(&mut bytes)?;
    let html = std::str::from_utf8(&bytes)?;
    ensure!(
        bytes.len() <= 8_000_000 && html.encode_utf16().take(2_000_001).count() <= 2_000_000,
        "Bookmark HTML is too large"
    );
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<h3\b[^>]*>([^<]+)</h3>|<a\s+[^>]*?\bhref\s*=\s*(?:"([^"]+)"|'([^']+)')[^>]*>([^<]*)</a>"#).unwrap()
    });
    fn decode(s: &str) -> String {
        s.trim()
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
    }
    storage::edit_json(
        &dir.join("browser-bookmarks.json"),
        |items: &mut Vec<Value>| {
            let mut seen = items
                .iter()
                .filter_map(|v| v["url"].as_str().map(str::to_owned))
                .collect::<HashSet<_>>();
            let mut folder = String::new();
            let before = items.len();
            for m in TOKEN.captures_iter(html) {
                if let Some(h) = m.get(1) {
                    folder = decode(h.as_str()).chars().take(60).collect();
                    continue;
                }
                let Some(href) = m.get(2).or_else(|| m.get(3)) else {
                    continue;
                };
                let url = decode(href.as_str());
                if !allowed(&url) || url == BLANK || !seen.insert(url.clone()) {
                    continue;
                }
                let title = decode(m.get(4).map_or("", |s| s.as_str()));
                let title = if title.is_empty() {
                    url.trim_start_matches("https://")
                        .trim_start_matches("http://")
                } else {
                    title.as_str()
                };
                items.push(json!({"id":Uuid::new_v4().to_string(),"url":url,"folder":folder,
                "title":title.chars().take(140).collect::<String>(),"createdAt":chrono::Utc::now().timestamp_millis()}));
                if items.len() - before >= 500 {
                    break;
                }
            }
            Ok(())
        },
    )
}

// WKWebView on macOS uses an OS-managed UUID for each data store. Allocate it once per
// Pi profile so two profiles can log into different accounts on the same website.
#[cfg(any(target_os = "macos", test))]
pub fn identity(dir: &Path) -> Result<Uuid> {
    let file = dir.join("native-webview.json");
    if let Some(raw) = storage::read_object(&file)?
        .get("dataStore")
        .and_then(Value::as_str)
    {
        return Ok(Uuid::parse_str(raw).context("Invalid browser data store identifier")?);
    }
    let profile = storage::try_edit_object(&file, |v| {
        v.entry("dataStore")
            .or_insert_with(|| json!(Uuid::new_v4().to_string()));
        Ok(())
    })?;
    Ok(Uuid::parse_str(
        profile["dataStore"]
            .as_str()
            .context("Invalid browser data store identifier")?,
    )?)
}
