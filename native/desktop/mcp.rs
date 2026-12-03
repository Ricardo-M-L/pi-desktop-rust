use crate::storage;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

pub const EXPOSURE: &[&str] = &["codemode", "deferred", "direct", "hidden"];
const OVERRIDES: &[&str] = &["enabled", "exposure", "toolExposure"];
#[derive(Clone)]
pub struct Row {
    pub name: String,
    pub source: PathBuf,
    pub base: Value,
    pub config: Value,
    pub overrides: Option<Value>,
}
pub struct Config {
    pub global: PathBuf,
    pub project: Option<PathBuf>,
    pub trusted: bool,
    pub auto: bool,
    pub rows: BTreeMap<String, Row>,
    pub errors: Vec<String>,
}
fn is_override(v: &Value) -> bool {
    v.is_object()
        && ["command", "url", "type"]
            .iter()
            .all(|k| v.get(k).is_none())
}
impl Config {
    pub fn read(agent: &Path, project: Option<&Path>) -> Self {
        let global = agent.join("mcp.json");
        let project_file = project.map(|p| p.join(".pi/mcp.json"));
        let mut out = Self {
            global: global.clone(),
            project: project_file.clone(),
            trusted: false,
            auto: true,
            rows: BTreeMap::new(),
            errors: vec![],
        };
        if let Some(p) = project {
            match storage::read_object(&agent.join("trust.json")) {
                Ok(map) => {
                    out.trusted = p
                        .ancestors()
                        .find_map(|a| {
                            map.get(a.to_string_lossy().as_ref())
                                .and_then(Value::as_bool)
                        })
                        .unwrap_or(false)
                }
                Err(e) => out.errors.push(e.to_string()),
            }
        }
        for path in std::iter::once(&global).chain(project_file.iter().filter(|_| out.trusted)) {
            let data = match storage::read_object(path) {
                Ok(data) => data,
                Err(e) => {
                    out.errors.push(e.to_string());
                    continue;
                }
            };
            if let Some(auto) = data.get("autoEnableCodemode").and_then(Value::as_bool) {
                out.auto = auto
            }
            let Some(servers) = data.get("mcpServers") else {
                continue;
            };
            let Some(servers) = servers.as_object() else {
                out.errors.push(format!(
                    "{} has an invalid mcpServers object",
                    path.display()
                ));
                continue;
            };
            for (name, val) in servers {
                if !val.is_object() {
                    continue;
                }
                if *path != global && is_override(val) {
                    if let Some(existing) = out.rows.get_mut(name) {
                        for (k, v) in val.as_object().unwrap() {
                            existing.config[k] = v.clone();
                        }
                        existing.overrides = Some(val.clone());
                    }
                } else {
                    out.rows.insert(
                        name.clone(),
                        Row {
                            name: name.clone(),
                            source: path.clone(),
                            base: val.clone(),
                            config: val.clone(),
                            overrides: None,
                        },
                    );
                }
            }
        }
        out
    }
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
pub fn validate(name: &str, v: &Value) -> Result<()> {
    ensure!(
        valid_name(name),
        "Use letters, digits, underscores or hyphens for the server name"
    );
    ensure!(v.is_object(), "Server definition must be an object");
    let command = v["command"].as_str().filter(|s| !s.trim().is_empty());
    let url = v["url"].as_str().filter(|s| !s.trim().is_empty());
    ensure!(
        command.is_some() ^ url.is_some(),
        "Choose either a command or an HTTP URL"
    );
    if let Some(url) = url {
        let lower = url.to_ascii_lowercase();
        ensure!(
            lower.starts_with("https://") || lower.starts_with("http://"),
            "Use an http or https URL"
        );
    }
    ensure!(v["type"] != "sse", "Use the streamable HTTP transport");
    if let Some(args) = v.get("args") {
        ensure!(
            args.as_array()
                .is_some_and(|a| a.iter().all(Value::is_string)),
            "Arguments must be a list of strings"
        );
    }
    for key in ["headers", "env"] {
        if let Some(v) = v.get(key) {
            ensure!(
                v.as_object()
                    .is_some_and(|m| m.values().all(Value::is_string)),
                "{key} requires string values"
            );
        }
    }
    if let Some(exp) = v.get("exposure") {
        ensure!(
            exp.as_str().is_some_and(|s| EXPOSURE.contains(&s)),
            "Unknown tool exposure"
        );
    }
    if let Some(t) = v.get("timeout") {
        ensure!(
            t.as_f64().is_some_and(|n| n > 0.),
            "Timeout must be positive"
        );
    }
    Ok(())
}
fn edit(path: &Path, f: impl FnOnce(&mut Map<String, Value>) -> Result<()>) -> Result<()> {
    storage::try_edit_object(path, |m| {
        let servers = m
            .entry("mcpServers".to_owned())
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("mcpServers must be an object")?;
        f(servers)
    })?;
    Ok(())
}
pub fn save(path: &Path, name: &str, value: Value, previous: Option<(&str, &Value)>) -> Result<()> {
    validate(name, &value)?;
    edit(path, |servers| {
        if let Some((old, expected)) = previous {
            ensure!(
                servers.get(old) == Some(expected),
                "Server changed on disk. Reopen its definition before saving"
            );
            if old != name {
                ensure!(
                    !servers.contains_key(name),
                    "A server already uses this name"
                );
                servers.remove(old);
            }
        } else {
            ensure!(
                !servers.contains_key(name),
                "A server already uses this name"
            );
        }
        servers.insert(name.into(), value);
        Ok(())
    })
}
pub fn patch(
    path: &Path,
    name: &str,
    field: &str,
    value: Option<Value>,
    overrides: bool,
) -> Result<()> {
    ensure!(
        valid_name(name) && OVERRIDES.contains(&field),
        "Unknown server or setting"
    );
    if let Some(value) = &value {
        match field {
            "enabled" => ensure!(value.is_boolean(), "Expected an enabled flag"),
            "exposure" => ensure!(
                value.as_str().is_some_and(|s| EXPOSURE.contains(&s)),
                "Unknown exposure"
            ),
            "toolExposure" => ensure!(
                value.as_object().is_some_and(|m| m
                    .values()
                    .all(|v| v.as_str().is_some_and(|s| EXPOSURE.contains(&s)))),
                "Use a tool name to exposure map"
            ),
            _ => (),
        }
    }
    edit(path, |servers| {
        if overrides && servers.get(name).is_some_and(|v| !is_override(v)) {
            bail!("This project already defines the server")
        }
        let config = if overrides {
            servers.entry(name.to_owned()).or_insert_with(|| json!({}))
        } else {
            servers
                .get_mut(name)
                .context("Server definition is missing")?
        };
        let m = config
            .as_object_mut()
            .context("Invalid server definition")?;
        let default = !overrides
            && (field == "enabled" && value == Some(json!(true))
                || field == "exposure" && value == Some(json!("codemode")));
        if let Some(v) = value.filter(|_| !default) {
            m.insert(field.into(), v);
        } else {
            m.remove(field);
        }
        if overrides && m.is_empty() {
            servers.remove(name);
        }
        Ok(())
    })
}
pub fn remove(path: &Path, name: &str) -> Result<()> {
    edit(path, |m| {
        m.remove(name);
        Ok(())
    })
}
pub fn import(path: &Path, raw: &str) -> Result<(usize, Vec<String>)> {
    let source: Value = serde_json::from_str(raw)?;
    let map = source
        .get("mcpServers")
        .or_else(|| source.get("servers"))
        .unwrap_or(&source)
        .as_object()
        .context("Expected a map of MCP servers")?;
    let mut valid = Vec::new();
    let mut problems = Vec::new();
    for (name, config) in map {
        let mut config = config.clone();
        if matches!(
            config["type"].as_str(),
            Some("stdio" | "http" | "streamable-http")
        ) {
            config.as_object_mut().unwrap().remove("type");
        }
        match validate(name, &config) {
            Ok(()) => valid.push((name.clone(), config)),
            Err(e) => problems.push(format!("{name}: {e}")),
        }
    }
    let n = valid.len();
    if n > 0 {
        edit(path, |m| {
            m.extend(valid);
            Ok(())
        })?;
    }
    Ok((n, problems))
}
pub fn auto(path: &Path, enabled: bool) -> Result<()> {
    storage::edit_object(path, |m| {
        if enabled {
            m.remove("autoEnableCodemode");
        } else {
            m.insert("autoEnableCodemode".into(), json!(false));
        }
    })?;
    Ok(())
}
#[derive(Clone)]
pub enum Operation {
    Status,
    Login(String),
    Logout(String),
}
pub struct Request {
    pub agent: PathBuf,
    pub project: PathBuf,
    pub operation: Operation,
}
pub struct Report {
    pub servers: BTreeMap<String, Value>,
    pub errors: Vec<String>,
}
fn bounded_output(mut pipe: impl Read) -> Result<Vec<u8>> {
    let mut payload = Vec::new();
    let mut buf = [0_u8; 8192];
    loop {
        let n = pipe.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let add = n.min((2 * 1024 * 1024_usize).saturating_sub(payload.len()));
        payload.extend_from_slice(&buf[..add]);
    }
    Ok(payload)
}
pub fn run(req: Request, cancelled: &dyn Fn() -> bool) -> Result<Report> {
    let mut cmd = crate::child_process::command(crate::rpc::runtime_path()?);
    cmd.arg("mcp")
        .env("PI_CODING_AGENT_DIR", &req.agent)
        .env("NO_COLOR", "1")
        .current_dir(&req.project);
    let timeout = match &req.operation {
        Operation::Status => {
            cmd.args(["list", "--json"]);
            90
        }
        Operation::Login(name) | Operation::Logout(name) => {
            ensure!(valid_name(name), "Invalid server name");
            let login = matches!(req.operation, Operation::Login(_));
            cmd.arg(if login { "login" } else { "logout" }).arg(name);
            if login { 320 } else { 65 }
        }
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().context("Missing output pipe")?;
    let stderr = child.stderr.take().context("Missing error pipe")?;
    let out = std::thread::spawn(move || bounded_output(stdout));
    let err = std::thread::spawn(move || bounded_output(stderr));
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if cancelled() || start.elapsed() > Duration::from_secs(timeout) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("MCP operation cancelled or timed out")
        }
        std::thread::sleep(Duration::from_millis(75));
    };
    let stdout = out
        .join()
        .map_err(|_| anyhow::anyhow!("MCP output reader stopped"))??;
    let stderr = err
        .join()
        .map_err(|_| anyhow::anyhow!("MCP error reader stopped"))??;
    if matches!(req.operation, Operation::Status) {
        if let Some(start) = stdout.iter().position(|&b| b == b'{')
            && let Ok(v) = serde_json::from_slice::<Value>(&stdout[start..])
            && v["servers"].is_array()
        {
            let servers = v["servers"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|s| Some((s["name"].as_str()?.to_owned(), s.clone())))
                .collect();
            let errors = v["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect();
            return Ok(Report { servers, errors });
        }
    } else if status.success() {
        return run(
            Request {
                operation: Operation::Status,
                ..req
            },
            cancelled,
        );
    }
    let errors = String::from_utf8_lossy(&stderr);
    bail!("{}", errors.lines().last().unwrap_or("MCP command failed"))
}
