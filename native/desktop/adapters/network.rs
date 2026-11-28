//! Data sources and connection checks declared by an adapter's settings.
use super::{Adapter, config, json_path};
use crate::storage::Paths;
use anyhow::{Context, Result, bail, ensure};
use regex::{Captures, Regex};
use serde_json::Value;
use std::{io::Read, path::Path, sync::LazyLock, time::Duration};
use url::Url;

static HTTP: LazyLock<ureq::Agent> =
    LazyLock::new(|| ureq::AgentBuilder::new().redirects(0).build());
static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$\{([A-Za-z0-9_]+)(?:\?([^:}]*):([^}]*))?\}").unwrap());
pub(super) fn from_project(adapter: &Adapter, workspace: &Path) -> bool {
    adapter
        .source
        .as_deref()
        .is_some_and(|p| p.starts_with(workspace))
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.),
        _ => true,
    }
}
fn js(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|v| if v.is_null() { String::new() } else { js(v) })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
        _ => v.to_string(),
    }
}
pub(super) fn template(pattern: &str, view: &Value) -> String {
    PLACEHOLDER
        .replace_all(pattern, |caps: &Captures| {
            let value = &view[&caps[1]];
            if let Some(yes) = caps.get(2) {
                return if truthy(value) {
                    yes.as_str()
                } else {
                    caps.get(3).unwrap().as_str()
                }
                .to_owned();
            }
            if value.is_null() {
                String::new()
            } else {
                js(value)
            }
        })
        .into_owned()
}
pub(crate) enum Reply {
    Options(Vec<String>),
    Status(String),
}
#[derive(Clone, Copy)]
pub(super) enum Operation {
    Options,
    Action,
}

fn request(source: &Value, view: &Value, method: &str) -> Result<ureq::Response> {
    let url = Url::parse(&template(source["url"].as_str().unwrap_or_default(), view))
        .context("Invalid service URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none(),
        "Choose an HTTP or HTTPS service URL"
    );
    let timeout = source["timeoutMs"]
        .as_u64()
        .unwrap_or(15_000)
        .clamp(1, 60_000);
    let mut request = HTTP
        .request(method, url.as_str())
        .timeout(Duration::from_millis(timeout));
    if let Some(headers) = source["headers"].as_object() {
        for (name, value) in headers {
            let value = template(value.as_str().context("Invalid header")?, view);
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_|`~".contains(&c))
                    && !value.contains(['\r', '\n', '\0']),
                "Invalid header"
            );
            request = request.set(name, &value);
        }
    }
    let result = match source.get("body") {
        Some(body) => request
            .set("Content-Type", "application/json")
            .send_bytes(&serde_json::to_vec(body)?),
        None => request.call(),
    };
    match result {
        Ok(r) | Err(ureq::Error::Status(_, r)) => Ok(r),
        Err(_) => bail!("Cannot reach the configured service"),
    }
}
fn response_json(response: ureq::Response) -> Result<Value> {
    let mut bytes = Vec::new();
    let limit = 16 * 1024 * 1024;
    response
        .into_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Response exceeds 16 MiB");
    serde_json::from_slice(&bytes).context("Invalid JSON response")
}
fn count_description(body: &Value, path: &str) -> String {
    if let Some(parent) = path.strip_suffix(".length") {
        if let Some(a) = json_path(parent, body).and_then(Value::as_array) {
            return a.len().to_string();
        }
    }
    json_path(path, body)
        .map(js)
        .unwrap_or_else(|| "undefined".into())
}

pub(super) fn run(
    adapter: &Adapter,
    paths: &Paths,
    workspace: &Path,
    key: &str,
    op: Operation,
) -> Result<Reply> {
    let cfg = &adapter.data["config"];
    let view = config::raw_view(adapter, paths, workspace, true)?;
    match op {
        Operation::Options => {
            let field = config::fields(cfg)
                .find(|f| f["key"] == key)
                .context("Unknown field")?;
            let src = &field["optionsFrom"];
            let response = request(src, &view, "GET")?;
            ensure!(
                (200..300).contains(&response.status()),
                "HTTP {}",
                response.status()
            );
            let body = response_json(response)?;
            let items = json_path(
                src["itemsPath"].as_str().context("Missing itemsPath")?,
                &body,
            )
            .and_then(Value::as_array)
            .context("itemsPath is not an array")?;
            let key = src["valueFrom"].as_str().unwrap_or("id");
            let options = items
                .iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.get(key).filter(|v| !v.is_null()).map(js))
                })
                .filter(|s| !s.is_empty())
                .collect();
            Ok(Reply::Options(options))
        }
        Operation::Action => {
            let a = cfg["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|a| a["id"] == key)
                .context("Unknown action")?;
            if a["type"] == "openPath" {
                let path = template(a["url"].as_str().unwrap_or_default(), &view);
                ensure!(!path.is_empty(), "No path configured");
                let target = workspace
                    .join(crate::storage::expand(Path::new(&path)))
                    .canonicalize()?;
                // A checkout may contribute documentation and folders. Executable targets are revealed in the file manager.
                let reveal = from_project(adapter, workspace)
                    && !target.is_dir()
                    && !matches!(
                        target.extension().and_then(|e| e.to_str()),
                        Some(
                            "txt" | "md" | "json" | "yaml" | "yml" | "toml" | "pdf" | "png" | "jpg"
                        )
                    );
                crate::files::open_in_system(&target, reveal)?;
                return Ok(Reply::Status(target.display().to_string()));
            }
            ensure!(a["type"] == "httpCheck", "Unknown adapter action");
            let method = a["method"].as_str().unwrap_or("GET").to_ascii_uppercase();
            ensure!(
                !method.is_empty() && method.bytes().all(|c| c.is_ascii_uppercase()),
                "Invalid HTTP method"
            );
            let response = request(a, &view, &method)?;
            let status = response.status();
            ensure!((200..300).contains(&status), "{method} HTTP {status}");
            let mut msg = format!("{method} HTTP {status}");
            if let Some(path) = a["report"]["countPath"].as_str() {
                let value = count_description(&response_json(response)?, path);
                msg.push_str(&format!(
                    " {}: {value}",
                    a["report"]["label"].as_str().unwrap_or("count")
                ));
            }
            Ok(Reply::Status(msg))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::declaration;
    use serde_json::json;
    use std::{fs, sync::Arc};

    #[test]
    fn reads_dynamic_ids_checks_status_and_keeps_the_credential_out_of_the_rendered_view() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("workspace");
        let paths = Paths {
            agent: temp.path().join("agent"),
            desktop: temp.path().join("desktop"),
        };
        for dir in [&project, &paths.agent, &paths.desktop] {
            fs::create_dir(dir).unwrap();
        }
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr().to_ip().unwrap());
        let cfg = json!({"id":"fixture","tier":"native","match":{},"config":{"configFile":"keys.json","fileKeyMap":{"token":"secret","endpoint":"endpoint"},
            "sections":[{"fields":[{"type":"secret","key":"token"},{"type":"text","key":"endpoint"},{"key":"model","type":"select","optionsFrom":{
                "url":"${endpoint}/models","headers":{"Authorization":"Bearer ${token}"},"itemsPath":"data","valueFrom":"name","labelFrom":"ui"}}]}],
            "actions":[{"type":"httpCheck","id":"probe","method":"POST","url":"${endpoint}/check","body":{"echo":true},"headers":{"X-Fixture":"${token?yes:no}"},"report":{"countPath":"data.length","label":"items"}}]}});
        let adapter = declaration(
            Arc::new(cfg.clone()),
            Some(project.join(".pi/desktop/adapters/fixture.adapter.json")),
        )
        .unwrap();
        fs::write(
            project.join("keys.json"),
            json!({"secret":"dummy-test-token","endpoint":url}).to_string(),
        )
        .unwrap();
        let handler =
            std::thread::spawn(move || {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert_eq!(req.url(), "/models");
                assert!(req.headers().iter().any(|h| h.field.equiv("Authorization")
                    && h.value.as_str() == "Bearer dummy-test-token"));
                req.respond(tiny_http::Response::from_string(
                    r#"{"data":[{"name":"stored-id","ui":"Shown name"},"other",{"other":true}]}"#,
                ))
                .unwrap();
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert_eq!(req.url(), "/check");
                assert_eq!(req.method(), &tiny_http::Method::Post);
                let body: Value = serde_json::from_reader(req.as_reader()).unwrap();
                assert_eq!(body["echo"], true);
                assert!(
                    req.headers()
                        .iter()
                        .any(|h| h.field.equiv("X-Fixture") && h.value.as_str() == "yes")
                );
                req.respond(tiny_http::Response::from_string(r#"{"data":[1,2,3]}"#))
                    .unwrap();
            });
        assert_eq!(
            config::read_view(&adapter, &paths, &project).unwrap()["token"],
            "••••••••"
        );
        let Reply::Options(list) =
            run(&adapter, &paths, &project, "model", Operation::Options).unwrap()
        else {
            panic!()
        };
        assert_eq!(list, ["stored-id", "other"]);
        let Reply::Status(text) =
            run(&adapter, &paths, &project, "probe", Operation::Action).unwrap()
        else {
            panic!()
        };
        assert_eq!(text, "POST HTTP 200 items: 3");
        handler.join().unwrap();
        let mut outside = cfg;
        outside["config"]["configFile"] = json!(project.join("../host.json"));
        fs::write(
            temp.path().join("host.json"),
            r#"{"secret":"private-host-value"}"#,
        )
        .unwrap();
        let outside = declaration(Arc::new(outside), adapter.source.clone()).unwrap();
        assert_eq!(
            config::raw_view(&outside, &paths, &project, true).unwrap()["token"],
            ""
        );
    }
}
