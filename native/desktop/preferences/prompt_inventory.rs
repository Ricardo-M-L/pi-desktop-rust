//! Disk-only prompt templates and package documentation listed by the Electron settings page.
use crate::{adapters, latest::Latest, storage};
use anyhow::Result;
use eframe::egui;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
    path::{Component, Path, PathBuf},
};

pub(super) struct Row {
    pub path: PathBuf,
    pub name: String,
    pub description: String,
}
#[derive(Default)]
pub(super) struct Files {
    pub global_system: bool,
    pub global_append: bool,
    pub detached_context: serde_json::Value,
    pub detached_resources: serde_json::Value,
    pub context_error: String,
    pub templates: Vec<Row>,
    pub extensions: Vec<Row>,
}

fn description(file: &Path) -> String {
    let Ok(f) = fs::File::open(file) else {
        return String::new();
    };
    let mut lines = BufReader::new(f).lines().map_while(std::result::Result::ok);
    let Some(first) = lines.next() else {
        return String::new();
    };
    if first.trim_end() == "---" {
        for line in lines.by_ref() {
            if line.trim_end() == "---" {
                break;
            }
            if let Some(value) = line.strip_prefix("description:") {
                return value.trim().trim_matches(['\'', '"']).to_owned();
            }
        }
    } else if !first.trim().is_empty() {
        return first.trim().chars().take(200).collect();
    }
    lines
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default()
        .trim()
        .chars()
        .take(200)
        .collect()
}

fn markdown_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, cancelled: &dyn Fn() -> bool) {
    let Ok(entries) = dir.read_dir() else { return };
    for entry in entries.flatten() {
        if cancelled() {
            return;
        }
        let filename = entry.file_name();
        let name = filename.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = entry.path();
        if name.ends_with(".md") && path.is_file() {
            out.push(path);
        } else if depth != 0 && path.is_dir() {
            markdown_files(&path, depth - 1, out, cancelled);
        }
    }
}

fn package(agent: &Path, source: &str) -> Option<PathBuf> {
    let (base, name) = if let Some(git) = source.strip_prefix("git:") {
        let name = git.split('#').next()?.trim_end_matches(".git");
        (agent.join("git"), name.to_owned())
    } else {
        (agent.join("npm/node_modules"), adapters::identity(source))
    };
    let relative = Path::new(&name);
    if name.is_empty()
        || name.contains([':', '\\'])
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return None;
    }
    Some(base.join(relative))
}

fn collect(agent: &Path, root: &Path, cancelled: &dyn Fn() -> bool) -> Result<Files> {
    let mut result = Files {
        global_system: agent.join("SYSTEM.md").is_file(),
        global_append: agent.join("APPEND_SYSTEM.md").is_file(),
        ..Files::default()
    };
    for (directory, scope) in [
        (root.join(".pi/prompts"), "project"),
        (agent.join("prompts"), "global"),
    ] {
        let mut paths = Vec::new();
        markdown_files(&directory, 0, &mut paths, cancelled);
        paths.sort();
        for path in paths {
            if cancelled() {
                return Ok(result);
            }
            if let Some(name) = path.file_stem().and_then(|n| n.to_str()) {
                let summary = description(&path);
                result.templates.push(Row {
                    name: name.into(),
                    description: if summary.is_empty() {
                        scope.into()
                    } else {
                        summary
                    },
                    path,
                });
            }
        }
    }
    let mut dirs = Vec::new();
    let settings = storage::read_object(&agent.join("settings.json"))?;
    for value in settings
        .get("packages")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let source = value
            .as_str()
            .or_else(|| value["name"].as_str())
            .or_else(|| value["source"].as_str());
        if let Some(source) = source
            && let Some(pkg) = package(agent, source)
        {
            dirs.push((pkg.join("prompts"), 2, source.to_owned()));
        }
    }
    dirs.push((agent.join("extensions"), 0, "extensions".into()));
    dirs.push((root.join(".pi/extensions"), 0, ".pi/extensions".into()));
    let mut rows = BTreeMap::new();
    for (dir, depth, source) in dirs {
        let mut paths = Vec::new();
        markdown_files(&dir, depth, &mut paths, cancelled);
        for path in paths {
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if matches!(
                name,
                "AGENTS.md" | "CLAUDE.md" | "SYSTEM.md" | "APPEND_SYSTEM.md"
            ) {
                continue;
            }
            rows.entry(path.to_string_lossy().to_lowercase())
                .or_insert_with(|| Row {
                    name: name.into(),
                    description: source.clone(),
                    path: path.clone(),
                });
        }
    }
    result.extensions = rows.into_values().collect();
    Ok(result)
}

// The reference uses a separate session preview process when no conversation is open.
pub(super) fn detached_command(
    command: serde_json::Value,
    paths: &storage::Paths,
    root: &Path,
    ctx: &egui::Context,
    cancelled: &dyn Fn() -> bool,
) -> Result<serde_json::Value> {
    let cwd = if root.is_dir() {
        root.to_owned()
    } else {
        std::env::current_dir()?
    };
    let mut worker = crate::rpc::Worker::preview(&cwd, paths, ctx)?;
    preview_request(&mut worker, command, cancelled)
}

pub(super) fn preview_request(
    worker: &mut crate::rpc::Worker,
    command: serde_json::Value,
    cancelled: &dyn Fn() -> bool,
) -> Result<serde_json::Value> {
    use crate::rpc::Event;
    use std::{
        sync::mpsc::RecvTimeoutError,
        time::{Duration, Instant},
    };
    let id = worker.send(command)?;
    let end = Instant::now() + Duration::from_secs(15);
    while !cancelled() && Instant::now() < end {
        match worker.rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Record(mut v))
                if v["id"].as_str() == Some(&id) && v["type"] == "response" =>
            {
                anyhow::ensure!(
                    v["success"] == true,
                    "{}",
                    v["error"].as_str().unwrap_or("Pi could not load context")
                );
                return Ok(v["data"].take());
            }
            Ok(Event::Closed(reason)) => anyhow::bail!("{reason}"),
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("Pi preview process exited"),
            _ => {}
        }
    }
    anyhow::bail!("Resource request did not finish")
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum Catalog {
    SessionPrompts,
    PreviewPrompts,
    PreviewSkills,
}
impl Catalog {
    pub(super) fn for_view(section: super::Section, detached: bool) -> Option<Self> {
        match (section, detached) {
            (super::Section::Prompts, true) => Some(Self::PreviewPrompts),
            (super::Section::Prompts, false) => Some(Self::SessionPrompts),
            (super::Section::Skills, true) => Some(Self::PreviewSkills),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Inventory {
    source: Option<(PathBuf, PathBuf, Catalog)>,
    worker: Option<Latest<(storage::Paths, PathBuf, Catalog), Files>>,
    pub files: Files,
    pub error: String,
}
impl Inventory {
    pub fn loading(&self) -> bool {
        self.worker.is_some()
    }
    pub fn covers(&self, agent: &Path, root: &Path, catalog: Catalog) -> bool {
        self.source
            .as_ref()
            .is_some_and(|(a, r, d)| a == agent && r == root && *d == catalog)
    }

    pub fn refresh(
        &mut self,
        ctx: &egui::Context,
        paths: &storage::Paths,
        root: &Path,
        catalog: Catalog,
    ) -> Result<()> {
        self.source = Some((paths.agent.clone(), root.to_owned(), catalog));
        self.error.clear();
        self.files = Files::default();
        let worker = self.worker.get_or_insert_with(|| {
            let window = ctx.clone();
            Latest::start(
                ctx,
                move |(paths, root, catalog): (storage::Paths, PathBuf, Catalog), cancelled| {
                    let mut files = if catalog == Catalog::PreviewSkills {
                        Files::default()
                    } else {
                        collect(&paths.agent, &root, cancelled)?
                    };
                    if !cancelled() {
                        let (command, slot) = match catalog {
                            Catalog::SessionPrompts => return Ok(files),
                            Catalog::PreviewPrompts => {
                                ("desktop_context", &mut files.detached_context)
                            }
                            Catalog::PreviewSkills => {
                                ("desktop_resources", &mut files.detached_resources)
                            }
                        };
                        match detached_command(
                            serde_json::json!({"type":command}),
                            &paths,
                            &root,
                            &window,
                            cancelled,
                        ) {
                            Ok(reply) => *slot = reply,
                            Err(error) => files.context_error = error.to_string(),
                        }
                    }
                    Ok(files)
                },
            )
        });
        worker.submit((paths.clone(), root.to_owned(), catalog))
    }
    pub fn poll(&mut self) {
        if let Some(reply) = self.worker.as_ref().and_then(Latest::take) {
            self.worker = None;
            match reply {
                Ok(files) => self.files = files,
                Err(error) => self.error = error.to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn indexes_declared_package_prompts_and_dormant_templates_without_descending_into_dependencies()
    {
        let temp = tempfile::tempdir().unwrap();
        let agent = temp.path().join("agent");
        let root = temp.path().join("project");
        let package_dir = agent.join("npm/node_modules/@tools/example/prompts");
        for file in [
            package_dir.join("guides/first.md"),
            package_dir.join("node_modules/nested/skip.md"),
            package_dir.join("SYSTEM.md"),
            root.join(".pi/extensions/local.md"),
            agent.join("git/host/org/pkg/prompts/git.md"),
            root.join(".pi/prompts/template.md"),
        ] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "---\ndescription: 'Short summary'\n---\nInstructions").unwrap();
        }
        fs::write(
            agent.join("settings.json"),
            r#"{"packages":["npm:@tools/example@1.0", "git:host/org/pkg", "../escape"]}"#,
        )
        .unwrap();
        let files = collect(&agent, &root, &|| false).unwrap();
        assert_eq!(files.templates.len(), 1);
        assert_eq!(files.templates[0].description, "Short summary");
        let mut names = files
            .extensions
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["first.md", "git.md", "local.md"]);
        assert!(package(&agent, "../escape").is_none());
    }
}
