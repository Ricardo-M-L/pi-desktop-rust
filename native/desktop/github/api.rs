//! Read repository lists, branch associations and detailed CI status from the GitHub GraphQL API.
use crate::git::output;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Read,
    path::Path,
    process::Stdio,
    sync::{Condvar, LazyLock, Mutex},
    time::{Duration, Instant},
};
use url::Url;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Repo {
    host: String,
    full_name: String,
}

impl Repo {
    fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let (host, path) = if let Ok(url) = Url::parse(raw) {
            (url.host_str()?.to_ascii_lowercase(), url.path().to_owned())
        } else {
            let (_, remote) = raw.split_once('@')?;
            let (host, path) = remote.split_once(':')?;
            (host.to_ascii_lowercase(), path.to_owned())
        };
        let path = path.trim_matches('/');
        let (owner, repo) = path.split_once('/')?;
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        let valid = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        };
        if !valid(owner) || !valid(repo) || !valid(&host) {
            return None;
        }
        Some(Self {
            host,
            full_name: format!("{owner}/{repo}"),
        })
    }

    fn resolve(root: &Path) -> Result<Self> {
        output(root, &["rev-parse", "--git-dir"]).context("Open a Git repository")?;
        let remote = match output(root, &["remote", "get-url", "origin"]) {
            Ok(url) => url,
            Err(_) => {
                let names = output(root, &["remote"])?;
                let name = names.lines().next().context("No Git remote configured")?;
                output(root, &["remote", "get-url", name])?
            }
        };
        let repo = Self::parse(&remote).context("Remote is not a GitHub repository")?;
        ensure!(
            repo.host == "github.com"
                || repo.host.ends_with(".ghe.com")
                || repo.host.contains("github"),
            "Remote is not a GitHub repository"
        );
        Ok(repo)
    }
}

const TTL: Duration = Duration::from_secs(45);
const PR: &str = include_str!("pr_detail.graphql");
const COMPACT: &str = include_str!("pr_summary.graphql");
const ISSUE: &str = "number title url state updatedAt body author {login avatarUrl} assignees(first:4) {nodes {login avatarUrl}} comments {totalCount} labels(first:6) {nodes {name color}}";

#[derive(Default)]
struct Cache<T>(HashMap<String, (Instant, T)>);

impl<T: Clone> Cache<T> {
    fn get(&self, key: &str) -> Option<T> {
        self.0
            .get(key)
            .filter(|(until, _)| *until > Instant::now())
            .map(|(_, v)| v.clone())
    }
    fn put(&mut self, key: String, item: T, ttl: Duration) {
        self.0.retain(|_, (until, _)| *until > Instant::now());
        if self.0.len() >= 120
            && let Some(oldest) = self
                .0
                .iter()
                .min_by_key(|(_, v)| v.0)
                .map(|(key, _)| key.clone())
        {
            self.0.remove(&oldest);
        }
        self.0.insert(key, (Instant::now() + ttl, item));
    }
}
static TOKENS: LazyLock<Mutex<Cache<Option<String>>>> = LazyLock::new(Default::default);
static DATA: LazyLock<Mutex<Cache<Value>>> = LazyLock::new(Default::default);
static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(12))
        .redirects(0)
        .build()
});
static SLOTS: (Mutex<u8>, Condvar) = (Mutex::new(0), Condvar::new());
struct Slot;
impl Slot {
    fn take() -> Self {
        let mut n = SLOTS
            .1
            .wait_while(SLOTS.0.lock().unwrap(), |n| *n >= 4)
            .unwrap();
        *n += 1;
        Self
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        *SLOTS.0.lock().unwrap() -= 1;
        SLOTS.1.notify_one();
    }
}
fn gh_token(host: &str) -> Option<String> {
    let mut child = crate::child_process::command("gh")
        .args(["auth", "token", "--hostname", host])
        .env("GH_PROMPT_DISABLED", "1")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let result = child.wait_with_output().ok()?;
    let token = String::from_utf8(result.stdout).ok()?.trim().to_owned();
    (result.status.success() && !token.is_empty()).then_some(token)
}
fn credential(host: &str) -> Result<String> {
    if host == "github.com" {
        for key in ["GH_TOKEN", "GITHUB_TOKEN"] {
            if let Ok(token) = std::env::var(key)
                && !token.trim().is_empty()
            {
                return Ok(token.trim().to_owned());
            }
        }
    }
    let cached = TOKENS.lock().unwrap().get(host);
    let token = cached.unwrap_or_else(|| {
        let value = gh_token(host);
        TOKENS.lock().unwrap().put(
            host.to_owned(),
            value.clone(),
            Duration::from_secs(if value.is_some() { 300 } else { 15 }),
        );
        value
    });
    token.context("Sign in with gh auth login for this host or configure a GitHub token")
}

fn query(repo: &Repo, query: &str, vars: Value) -> Result<Value> {
    let _slot = Slot::take();
    let endpoint = if repo.host == "github.com" {
        "https://api.github.com/graphql".to_owned()
    } else {
        format!("https://{}/api/graphql", repo.host)
    };
    #[cfg(any(test, feature = "qa-input"))]
    let fixture = std::env::var("PI_DESKTOP_QA_GITHUB_URL")
        .ok()
        .and_then(|s| Url::parse(&s).ok())
        .filter(|u| {
            repo.host == "github.fixture.invalid"
                && u.host_str() == Some("127.0.0.1")
                && u.scheme() == "http"
        });
    #[cfg(any(test, feature = "qa-input"))]
    let (endpoint, token) = match fixture {
        Some(u) => (u.to_string(), "qa-fixture".to_owned()),
        None => (endpoint, credential(&repo.host)?),
    };
    #[cfg(not(any(test, feature = "qa-input")))]
    let token = credential(&repo.host)?;
    let body = serde_json::to_vec(&json!({"query":query,"variables":vars}))?;
    let response = HTTP
        .post(&endpoint)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Content-Type", "application/json")
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", "pi-desktop")
        .send_bytes(&body);
    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(status, _)) => {
            if matches!(status, 401 | 403) {
                TOKENS.lock().unwrap().0.remove(&repo.host);
            }
            bail!("GitHub API HTTP {status}")
        }
        Err(error) => bail!("GitHub request failed: {error}"),
    };
    // Parse a bounded response and never cache an API error as an empty search result.
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "GitHub response is too large"
    );
    let mut json: Value = serde_json::from_slice(&bytes)?;
    if json["data"].is_null() {
        bail!(
            "{}",
            json["errors"][0]["message"]
                .as_str()
                .unwrap_or("Empty GitHub response")
        );
    }
    Ok(json["data"].take())
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Filter {
    pub issues: bool,
    pub state: usize,
    pub involvement: usize,
    pub search: String,
}
fn cached(key: String, force: bool, fetch: impl FnOnce() -> Result<Value>) -> Result<Value> {
    if !force && let Some(v) = DATA.lock().unwrap().get(&key) {
        return Ok(v);
    }
    let v = fetch()?;
    DATA.lock().unwrap().put(key, v.clone(), TTL);
    Ok(v)
}
pub(super) fn list(root: &Path, filter: &Filter, force: bool) -> Result<(String, Value)> {
    let repo = Repo::resolve(root)?;
    let mut parts = vec![
        format!("repo:{}", repo.full_name),
        if filter.issues { "is:issue" } else { "is:pr" }.into(),
    ];
    if let Some(state) = ["is:open", "is:closed"].get(filter.state) {
        parts.push((*state).to_owned());
    }
    if let Some(op) = ["", "involves", "author", "assignee"]
        .get(filter.involvement)
        .filter(|op| !op.is_empty())
    {
        let key = format!("viewer:{}", repo.host);
        let viewer = cached(key, false, || {
            let data = query(&repo, "query { viewer { login } }", json!({}))?;
            Ok(data["viewer"]["login"].clone())
        });
        if let Ok(Value::String(login)) = viewer
            && !login.is_empty()
        {
            parts.push(format!("{op}:{login}"));
        }
    }
    if !filter.search.trim().is_empty() {
        parts.push(filter.search.trim().into());
    }
    parts.push("sort:updated-desc".into());
    let q = parts.join(" ");
    let fields = if filter.issues { ISSUE } else { COMPACT };
    let kind = if filter.issues {
        "Issue"
    } else {
        "PullRequest"
    };
    let result = cached(format!("{}:{q}", repo.host), force, || {
        let query_text = format!(
            "query($q:String!) {{ search(query:$q,type:ISSUE,first:40) {{ nodes {{ ... on {kind} {{ {fields} }} }} }} }}"
        );
        let mut data = query(&repo, &query_text, json!({"q":q}))?;
        let rows = data["search"]["nodes"]
            .as_array_mut()
            .context("Missing GitHub search results")?;
        rows.retain(|row| row["number"].is_u64());
        Ok(Value::Array(std::mem::take(rows)))
    })?;
    Ok((repo.full_name, result))
}
pub(super) fn detail(root: &Path, number: u32, force: bool) -> Result<Value> {
    let repo = Repo::resolve(root)?;
    let (owner, name) = repo.full_name.split_once('/').unwrap();
    let key = format!("detail:{}:{owner}/{name}/{number}", repo.host);
    cached(key, force, || {
        let gql = format!(
            "query($owner:String!,$repo:String!,$number:Int!) {{ repository(owner:$owner,name:$repo) {{pullRequest(number:$number){{{PR}}}}} }}"
        );
        let mut data = query(
            &repo,
            &gql,
            json!({"owner":owner,"repo":name,"number":number}),
        )?;
        let pr = data["repository"]["pullRequest"].take();
        ensure!(
            pr["number"].as_u64() == Some(u64::from(number)),
            "Pull request #{number} was not found"
        );
        Ok(pr)
    })
}
fn match_pr<'a>(
    rows: &'a [Value],
    branch: &str,
    default: &str,
    full_name: &str,
    expected: &str,
) -> Option<&'a Value> {
    if branch == default
        || branch.is_empty()
        || default.is_empty() && matches!(branch, "main" | "master")
    {
        return None;
    }
    let cross = !expected.eq_ignore_ascii_case(full_name);
    let matches = |pr: &&Value| {
        if pr["headRefName"] != branch {
            return false;
        }
        let head = pr["headRepository"]["nameWithOwner"].as_str();
        let owner = pr["headRepositoryOwner"]["login"].as_str();
        if head.is_some_and(|h| !expected.eq_ignore_ascii_case(h))
            || head.is_none()
                && owner.is_some_and(|o| {
                    !o.eq_ignore_ascii_case(expected.split('/').next().unwrap_or_default())
                })
        {
            return false;
        }
        match pr["isCrossRepository"].as_bool() {
            Some(false) if cross => false,
            Some(true) if !cross => head.is_some_and(|h| h.eq_ignore_ascii_case(expected)),
            _ => true,
        }
    };
    ["OPEN", "MERGED"]
        .into_iter()
        .find_map(|state| rows.iter().filter(matches).find(|pr| pr["state"] == state))
}
pub(crate) fn linked_pr(root: &Path, branch: &str) -> Result<Option<Value>> {
    let repo = Repo::resolve(root)?;
    let (owner, name) = repo.full_name.split_once('/').unwrap();
    let expected = output(
        root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .ok()
    .and_then(|s| s.trim().split_once('/').map(|(r, _)| r.to_owned()))
    .filter(|r| r != "origin")
    .and_then(|r| output(root, &["remote", "get-url", &r]).ok())
    .and_then(|url| Repo::parse(&url))
    .map(|r| r.full_name)
    .unwrap_or_else(|| repo.full_name.clone());
    let result = cached(
        format!("branch:{}:{owner}/{name}:{expected}:{branch}", repo.host),
        false,
        || {
            let gql = format!(
                "query($owner:String!,$repo:String!,$head:String!) {{ repository(owner:$owner,name:$repo) {{ defaultBranchRef {{name}} pullRequests(headRefName:$head,first:10,states:[OPEN,MERGED],orderBy:{{field:UPDATED_AT,direction:DESC}}) {{ nodes {{{PR}}} }} }} }}"
            );
            let data = query(
                &repo,
                &gql,
                json!({"owner":owner,"repo":name,"head":branch}),
            )?;
            let r = &data["repository"];
            Ok(match_pr(
                r["pullRequests"]["nodes"]
                    .as_array()
                    .context("Missing GitHub branches")?,
                branch,
                r["defaultBranchRef"]["name"].as_str().unwrap_or_default(),
                &repo.full_name,
                &expected,
            )
            .cloned()
            .unwrap_or(Value::Null))
        },
    )?;
    Ok((!result.is_null()).then_some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_https_ssh_and_rejects_invalid_remotes() {
        let https = Repo::parse("https://github.com/pi-lab/example.git").unwrap();
        assert_eq!(
            Repo::parse("git@GitHub.com:pi-lab/example.git/").unwrap(),
            https
        );
        assert_eq!(
            Repo::parse("ssh://git@github.com/pi-lab/example").unwrap(),
            https
        );
        assert!(Repo::parse("https://github.com/pi-lab/example/other").is_none());
        assert!(Repo::parse("git@invalid host:pi-lab/example.git").is_none());
        let root = tempfile::tempdir().unwrap();
        assert!(Repo::resolve(root.path()).is_err());
        output(root.path(), &["init", "-q"]).unwrap();
        output(
            root.path(),
            &[
                "remote",
                "add",
                "upstream",
                "https://github.com/pi-lab/example.git",
            ],
        )
        .unwrap();
        assert_eq!(Repo::resolve(root.path()).unwrap(), https);
        output(
            root.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://example.com/pi-lab/example.git",
            ],
        )
        .unwrap();
        assert!(Repo::resolve(root.path()).is_err());
    }
    #[test]
    fn branch_association_prefers_open_and_requires_the_correct_source() {
        let pr = |n, state, head, repo, cross| json!({"number":n,"state":state,"headRefName":head,"headRepository":{"nameWithOwner":repo},"isCrossRepository":cross});
        let rows = [
            pr(1, "MERGED", "topic", "pi-lab/app", false),
            pr(2, "OPEN", "topic", "outside/app", true),
            pr(3, "OPEN", "topic", "pi-lab/app", false),
        ];
        let find = |branch, default, expected| {
            match_pr(&rows, branch, default, "pi-lab/app", expected)
                .map(|v| v["number"].as_u64().unwrap())
        };
        assert_eq!(find("topic", "main", "pi-lab/app"), Some(3));
        assert_eq!(find("topic", "main", "OUTSIDE/App"), Some(2));
        assert_eq!(find("topic", "topic", "pi-lab/app"), None);
        assert_eq!(find("topic", "main", "missing/repo"), None);
        assert_eq!(find("main", "", "pi-lab/app"), None);
    }
}
