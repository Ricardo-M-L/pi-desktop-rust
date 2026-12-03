//! One-shot worker requests keep SDK discovery and validation outside the UI process.
use super::document::Document;
use crate::latest::Latest;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

pub enum FileOperation {
    Read(PathBuf),
    Save(PathBuf, Document),
}
pub enum Query {
    Catalog,
    Discover { provider: String, config: Value },
}
pub enum QueryResult {
    Catalog(Vec<Provider>),
    Discovered { provider: String, ids: Vec<String> },
}
pub struct Provider {
    pub id: String,
    pub name: String,
    pub auth: String,
    pub models: Vec<Model>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: Option<String>,
    pub available: bool,
    pub context_window: Option<u64>,
    pub max_output: Option<u64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogRow {
    provider: String,
    provider_name: Option<String>,
    auth: Option<Auth>,
    #[serde(flatten)]
    model: Model,
}
#[derive(Deserialize)]
struct Auth {
    configured: bool,
    #[serde(rename = "type")]
    kind: Option<String>,
    source: Option<String>,
}
#[derive(Deserialize)]
struct CatalogReply {
    models: Vec<CatalogRow>,
}

pub fn file_worker(
    ctx: &egui::Context,
    paths: crate::storage::Paths,
) -> Latest<FileOperation, Document> {
    Latest::start(ctx, move |op, cancelled| match op {
        FileOperation::Read(path) => Document::load(&path),
        FileOperation::Save(path, doc) => doc.save(&path, |merged| {
            let response: Value = invoke(
                &paths,
                &json!({"operation":"validate","content":serde_json::to_string(merged)?}),
                cancelled,
            )?;
            if response["valid"] != true {
                let errors = response["errors"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| {
                        Some(format!(
                            "{} {}",
                            e["path"].as_str().unwrap_or(""),
                            e["message"].as_str()?
                        ))
                    })
                    .collect::<Vec<_>>();
                bail!("Invalid models.json\n{}", errors.join("\n"));
            }
            ensure!(!cancelled(), "Save cancelled");
            Ok(())
        }),
    })
}

pub fn query_worker(
    ctx: &egui::Context,
    paths: crate::storage::Paths,
) -> Latest<Query, QueryResult> {
    Latest::start(ctx, move |query, cancelled| match query {
        Query::Catalog => {
            let response: CatalogReply = invoke(
                &paths,
                &json!({"operation":"list","scope":"settings"}),
                cancelled,
            )?;
            let mut groups = std::collections::BTreeMap::new();
            for row in response.models {
                let entry = groups.entry(row.provider.clone()).or_insert_with(|| {
                    let auth = row
                        .auth
                        .filter(|auth| auth.configured)
                        .map(|auth| {
                            [auth.kind, auth.source]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join(" · ")
                        })
                        .unwrap_or_default();
                    Provider {
                        name: row.provider_name.unwrap_or_else(|| row.provider.clone()),
                        id: row.provider,
                        auth,
                        models: Vec::new(),
                    }
                });
                entry.models.push(row.model);
            }
            for provider in groups.values_mut() {
                provider.models.sort_by(|a, b| a.id.cmp(&b.id));
                provider.models.dedup_by(|a, b| a.id == b.id);
            }
            Ok(QueryResult::Catalog(groups.into_values().collect()))
        }
        Query::Discover {
            provider,
            mut config,
        } => {
            config["operation"] = "discover".into();
            let response: Value = invoke(&paths, &config, cancelled)?;
            if let Some(error) = response["error"].as_str() {
                bail!("{error}");
            }
            let ids = response["ids"]
                .as_array()
                .context("Missing remote model list")?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            Ok(QueryResult::Discovered { provider, ids })
        }
    })
}

pub(crate) fn invoke<T: DeserializeOwned + Send>(
    paths: &crate::storage::Paths,
    request: &Value,
    cancelled: &dyn Fn() -> bool,
) -> Result<T> {
    let wsl = crate::wsl::Runtime::current(paths)?;
    let mut translated;
    let (mut command, request) = if let Some(runtime) = wsl {
        translated = request.clone();
        runtime.outgoing(&mut translated)?;
        (
            runtime.command(
                std::path::Path::new("/"),
                &paths.agent,
                &["--desktop-model-settings".into()],
            )?,
            &translated,
        )
    } else {
        let mut command = crate::child_process::command(crate::rpc::runtime_path()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        command
            .arg("--desktop-model-settings")
            .env("PI_CODING_AGENT_DIR", &paths.agent);
        (command, request)
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdin = child.stdin.take().context("Missing worker input")?;
    let stdout = child.stdout.take().context("Missing worker output")?;
    thread::scope(|scope| {
        let writer = scope.spawn(move || serde_json::to_writer(stdin, request));
        let reader = scope.spawn(move || serde_json::from_reader(stdout));
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(
                    status.success(),
                    "Model settings worker exited with {status}"
                );
                break;
            }
            if cancelled() || started.elapsed() > Duration::from_secs(120) {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Model settings request cancelled or timed out");
            }
            thread::sleep(Duration::from_millis(25));
        }
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("Cannot send model settings request"))??;
        reader
            .join()
            .map_err(|_| anyhow::anyhow!("Cannot read model settings response"))?
            .context("Invalid model settings response")
    })
}

use eframe::egui;
