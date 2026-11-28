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
    let mut result = Files::default();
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

#[derive(Default)]
pub(super) struct Inventory {
    source: Option<(PathBuf, PathBuf)>,
    worker: Option<Latest<(PathBuf, PathBuf), Files>>,
    pub files: Files,
    pub error: String,
}
impl Inventory {
    pub fn covers(&self, agent: &Path, root: &Path) -> bool {
        self.source
            .as_ref()
            .is_some_and(|(a, r)| a == agent && r == root)
    }

    pub fn refresh(&mut self, ctx: &egui::Context, agent: &Path, root: &Path) -> Result<()> {
        self.source = Some((agent.to_owned(), root.to_owned()));
        self.error.clear();
        self.files = Files::default();
        let worker = self.worker.get_or_insert_with(|| {
            Latest::start(ctx, |(agent, root): (PathBuf, PathBuf), cancelled| {
                collect(&agent, &root, cancelled)
            })
        });
        worker.submit((agent.to_owned(), root.to_owned()))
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
