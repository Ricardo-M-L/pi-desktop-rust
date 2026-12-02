//! The phone can inspect commands before a worker starts. Read declarations and markdown only.
mod extensions;
use super::{Answer, DENIED, Grant, workspace_files};
use crate::{adapters::Catalog, storage::Paths, ui::collation::COLLATOR};
use cap_std::fs::Dir;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    sync::Arc,
};

struct Source {
    root: PathBuf,
    physical: PathBuf,
    dir: Dir,
}
impl Source {
    fn open(root: &Path) -> Option<Self> {
        let physical = root.canonicalize().ok()?;
        Some(Self {
            dir: workspace_files::open_root(&physical).ok()?,
            root: root.into(),
            physical,
        })
    }
    fn scoped<T>(&self, path: &Path, op: impl Fn(&Path) -> io::Result<T>) -> io::Result<T> {
        match op(path) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                // Absolute links inside a granted tree must still be opened relative to its directory handle.
                let relative = workspace_files::resolve(&self.physical, path).map_err(|_| error)?;
                op(&relative)
            }
            result => result,
        }
    }
    fn metadata(&self, path: impl AsRef<Path>) -> io::Result<cap_std::fs::Metadata> {
        self.scoped(path.as_ref(), |p| self.dir.metadata(p))
    }
    fn entries(&self, folder: &Path) -> Vec<PathBuf> {
        let mut items: Vec<_> = self
            .scoped(folder, |p| self.dir.read_dir(p))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| folder.join(entry.file_name()))
            .collect();
        items.sort();
        items
    }
    fn file(&self, path: &Path) -> Option<std::fs::File> {
        if !self.metadata(path).ok()?.is_file() {
            return None;
        }
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
        }
        let f = self
            .scoped(path, |p| self.dir.open_with(p, &options))
            .ok()?
            .into_std();
        f.metadata().ok()?.is_file().then_some(f)
    }
    fn json(&self, path: &Path) -> Option<Value> {
        serde_json::from_reader(BufReader::new(self.file(path)?)).ok()
    }
}

fn clipped(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > limit {
            return &text[..i];
        }
    }
    text
}

fn markdown(source: &Source, path: &Path) -> Option<(String, String)> {
    let mut lines = BufReader::new(source.file(path)?)
        .lines()
        .map_while(Result::ok);
    let first = lines.next().unwrap_or_default();
    let (mut name, mut description) = (String::new(), String::new());
    if first == "---" {
        let mut closed = false;
        for line in lines.by_ref() {
            if line == "---" {
                closed = true;
                break;
            }
            if let Some((key, value)) = line.split_once(':') {
                let value = value.trim();
                let value = value
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                    .unwrap_or(value);
                match key.trim() {
                    "name" => name = value.into(),
                    "description" => description = value.into(),
                    _ => {}
                }
            }
        }
        if !closed {
            return Some((String::new(), "---".into()));
        }
    } else if !first.trim().is_empty() {
        description = clipped(first.trim(), 200).into();
    }
    if description.is_empty()
        && let Some(line) = lines.find(|l| !l.trim().is_empty())
    {
        description = clipped(line.trim(), 200).into();
    }
    Some((name, description))
}

#[derive(Default)]
struct Commands {
    rows: HashMap<String, Value>,
}
impl Commands {
    fn add(&mut self, name: &str, description: &str, category: &str) {
        let name = name.strip_prefix('/').unwrap_or(name);
        if name.is_empty() {
            return;
        }
        let name = format!("/{name}");
        self.rows.entry(name.to_lowercase()).or_insert_with(|| {
            let mut row = json!({"name":name,"category":category});
            if !description.is_empty() {
                row["description"] = clipped(description, 400).into();
            }
            row
        });
    }
    fn prompts(&mut self, source: &Source, dir: &Path, cancelled: &dyn Fn() -> bool) {
        for path in source.entries(dir) {
            if cancelled() {
                break;
            }
            if path.extension().is_some_and(|e| e == "md")
                && let Some(name) = path.file_stem().and_then(|s| s.to_str())
                && !name.starts_with('.')
                && let Some((_, desc)) = markdown(source, &path)
            {
                self.add(name, &desc, "prompt")
            }
        }
    }
    fn skills(
        &mut self,
        source: &Source,
        start: &Path,
        settings: &Value,
        seen: &mut HashSet<String>,
        cancelled: &dyn Fn() -> bool,
    ) {
        let mut visited = HashSet::new();
        if let Ok(root) = source.scoped(start, |p| source.dir.canonicalize(p)) {
            visited.insert(root);
        }
        let mut stack: Vec<_> = source.entries(start).into_iter().rev().collect();
        while let Some(entry) = stack.pop() {
            if cancelled() {
                return;
            }
            let Some(base) = entry
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.starts_with('.'))
            else {
                continue;
            };
            let Ok(meta) = source.metadata(&entry) else {
                continue;
            };
            let (path, fallback) = if meta.is_dir() {
                let path = entry.join("SKILL.md");
                if !source.metadata(&path).is_ok_and(|m| m.is_file()) {
                    if let Ok(physical) = source.scoped(&entry, |p| source.dir.canonicalize(p))
                        && visited.insert(physical)
                    {
                        stack.extend(source.entries(&entry).into_iter().rev());
                    }
                    continue;
                }
                (path, base)
            } else if entry.parent() == Some(start)
                && meta.is_file()
                && let Some(stem) = base.strip_suffix(".md")
            {
                (entry.clone(), stem)
            } else {
                continue;
            };
            let Some((name, desc)) = markdown(source, &path) else {
                continue;
            };
            let name = if name.is_empty() { fallback } else { &name };
            let command = if name.starts_with("skill:") {
                name.to_owned()
            } else {
                format!("skill:{name}")
            };
            // Upstream resolves the winning path before applying disabled-skill overrides.
            if !seen.insert(command.to_lowercase()) {
                continue;
            }
            let path = source.root.join(&path);
            let original = path.to_string_lossy();
            let native = crate::wsl::path::unc(&original)
                .and_then(|(d, _)| crate::wsl::path::guest(d, &original).ok())
                .unwrap_or_else(|| original.to_string());
            if [&*original, &native, &native.replace('\\', "/")]
                .into_iter()
                .any(|p| settings["desktopSkillOverrides"][format!("path:{p}")] == false)
            {
                continue;
            }
            self.add(&command, &desc, "skill");
        }
    }
}

pub(super) fn list(paths: &Paths, grant: &Grant, cancelled: &dyn Fn() -> bool) -> Answer {
    let project = Source {
        root: grant.root.clone(),
        physical: grant.physical.clone(),
        dir: workspace_files::open_root(&grant.physical).map_err(|_| DENIED)?,
    };
    let agent = Source::open(&paths.agent);
    let settings = agent
        .as_ref()
        .and_then(|s| s.json(Path::new("settings.json")))
        .unwrap_or(Value::Null);
    let mut commands = Commands::default();
    commands.prompts(&project, Path::new(".pi/prompts"), cancelled);
    if let Some(agent) = &agent {
        commands.prompts(agent, Path::new("prompts"), cancelled);
    }
    let mut seen = HashSet::new();
    for folder in [".pi/skills", ".agents/skills"] {
        commands.skills(&project, Path::new(folder), &settings, &mut seen, cancelled);
    }
    if let Some(agent) = &agent {
        commands.skills(agent, Path::new("skills"), &settings, &mut seen, cancelled);
    }
    if let Some(global) = paths
        .agent
        .parent()
        .and_then(|p| Source::open(&p.join("skills")))
    {
        commands.skills(&global, Path::new("."), &settings, &mut seen, cancelled);
    }
    let global_adapters = paths
        .agent
        .parent()
        .unwrap_or(&paths.agent)
        .join("desktop/adapters");
    let mut adapters = Catalog::load(&global_adapters, None);
    adapters.layer(
        project
            .entries(Path::new(".pi/desktop/adapters"))
            .into_iter()
            .filter(|p| p.extension().is_some_and(|s| s == "json"))
            .filter_map(|p| Some((Arc::new(project.json(&p)?), Some(project.root.join(p))))),
    );
    extensions::scan(
        &mut commands,
        &project,
        agent.as_ref(),
        &settings,
        &adapters,
        cancelled,
    );
    if cancelled() {
        return Err(DENIED);
    }
    let mut rows: Vec<_> = commands.rows.into_values().collect();
    rows.sort_by(|a, b| COLLATOR.compare(a["name"].as_str().unwrap(), b["name"].as_str().unwrap()));
    Ok(json!({"commands":rows}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn scoped_resources_keep_precedence_privacy_and_worker_free_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("work");
        let paths = Paths {
            agent: dir.path().join("agent"),
            desktop: dir.path().join("profile"),
        };
        let put = |file: PathBuf, body: &str| {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, body).unwrap()
        };
        put(
            root.join(".pi/prompts/review.md"),
            "---\ndescription: Project prompt\n---\nprivate body",
        );
        put(paths.agent.join("prompts/Review.md"), "Losing prompt");
        put(
            root.join(".pi/skills/team/pdf/SKILL.md"),
            "---\nname: pdf\ndescription: Decode a PDF\n---",
        );
        let disabled = root.join(".agents/skills/secret.md");
        put(disabled.clone(), "Hidden skill");
        put(paths.agent.join("settings.json"), &json!({"desktopSkillOverrides":{format!("path:{}",disabled.display()):false},"packages":["npm:extra@1"]}).to_string());
        put(
            root.join(".pi/extensions/my-tool.ts"),
            "export default pi => pi.registerCommand('fixture:ping', {})",
        );
        put(
            paths.agent.join("npm/node_modules/extra/package.json"),
            r#"{"description":"Example","main":"entry.js"}"#,
        );
        put(
            paths.agent.join("npm/node_modules/extra/entry.js"),
            "pi.registerCommand({name:'custom-entry'})",
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            put(dir.path().join("private.md"), "UNSHARED");
            symlink(
                dir.path().join("private.md"),
                root.join(".pi/prompts/foreign.md"),
            )
            .unwrap();
            symlink("..", root.join(".pi/skills/team/loop")).unwrap();
            symlink(
                root.join(".pi/prompts/review.md"),
                root.join(".pi/prompts/alias.md"),
            )
            .unwrap();
        }
        let grant = Grant::for_root(&root).unwrap();
        let result = list(&paths, &grant, &|| false).ok().unwrap();
        let rows = result["commands"].as_array().unwrap();
        for (n, desc, cat) in [
            ("/review", "Project prompt", "prompt"),
            ("/skill:pdf", "Decode a PDF", "skill"),
            ("/fixture:ping", "my-tool", "extension"),
            ("/custom-entry", "Example", "extension"),
        ] {
            assert_eq!(
                rows.iter().find(|r| r["name"] == n),
                Some(&json!({"name":n,"description":desc,"category":cat}))
            );
        }
        #[cfg(unix)]
        assert!(
            rows.iter()
                .any(|r| r["name"] == "/alias" && r["description"] == "Project prompt")
        );
        assert!(!rows.iter().any(|r| r["name"] == "/foreign"
            || r["name"] == "/skill:secret"
            || r["name"] == "/Review"));
        assert!(list(&paths, &grant, &|| true).is_err());
        assert_eq!(clipped("a🎨b", 2), "a");
    }
}
