use crate::{app::Lang, model_settings::target, storage};
use anyhow::{Context, Result, ensure};
use chrono::{Local, TimeZone, Utc};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Revision {
    id: String,
    at: i64,
    label: String,
    hash: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Edit,
    Split,
    Preview,
}

pub(super) struct Document {
    mode: Mode,
    path: PathBuf,
    directory: PathBuf,
    original: String,
    new_file: bool,
    draft: String,
    revisions: Vec<Revision>,
}

fn digest(text: &str, length: usize) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))[..length].to_owned()
}

// Keep the markdown body, frontmatter order, BOM and line endings byte-for-byte.
fn replace_description(raw: &str, description: &str) -> Result<String> {
    let unsupported = "Use the full editor to edit this skill's frontmatter";
    ensure!(!raw.bytes().any(|byte| byte <= 8), "{unsupported}");
    let body = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut lines = body.split_inclusive('\n');
    let header = lines.next().context(unsupported)?;
    ensure!(
        header.trim_end_matches(['\r', '\n']) == "---",
        "{unsupported}"
    );
    let mut offset = raw.len() - body.len() + header.len();
    let mut field = None;
    let mut after_description = false;
    for line in lines {
        let content = line.trim_end_matches(['\r', '\n']);
        if content == "---" {
            let (start, end) = field.context(unsupported)?;
            let safe = description.replace("\r\n", " ").replace(['\n', '\r'], " ");
            let replacement = format!("description: {}", serde_json::to_string(safe.trim())?);
            let mut next = raw.to_owned();
            next.replace_range(start..end, &replacement);
            return Ok(next);
        }
        if let Some(value) = content.strip_prefix("description:") {
            let value = value.trim();
            ensure!(
                field.is_none() && !value.starts_with(['|', '>', '[', '{', '&', '*', '!']),
                "{unsupported}"
            );
            field = Some((offset, offset + content.len()));
            after_description = true;
        } else if !content.trim().is_empty() && !content.trim_start().starts_with('#') {
            ensure!(
                !(after_description && content.starts_with(char::is_whitespace)),
                "{unsupported}"
            );
            after_description = false;
        }
        offset += line.len();
    }
    anyhow::bail!("{unsupported}")
}

impl Document {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn open(agent: &Path, path: &Path) -> Result<Self> {
        Self::load(agent, path, None)
    }

    pub(super) fn global_system(agent: &Path, seed: &str) -> Result<Self> {
        Self::load(agent, &agent.join("SYSTEM.md"), Some(seed))
    }

    fn load(agent: &Path, path: &Path, seed: Option<&str>) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let directory = agent
            .join("desktop-revisions")
            .join(digest(&path.to_string_lossy(), 24));
        let (original, new_file) = match fs::read_to_string(&path) {
            Ok(text) => (text, false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && seed.is_some() => {
                (seed.unwrap_or_default().to_owned(), true)
            }
            Err(error) => return Err(error.into()),
        };
        let mut revisions: Vec<Revision> = if new_file {
            Vec::new()
        } else {
            storage::read_json(&directory.join("meta.json"))?
        };
        revisions.sort_by_key(|entry| std::cmp::Reverse(entry.at));
        Ok(Self {
            mode: Mode::Split,
            new_file,
            path,
            directory,
            draft: original.clone(),
            original,
            revisions,
        })
    }

    pub(super) fn save_skill_description(&mut self, description: &str) -> Result<()> {
        self.draft = replace_description(&self.original, description)?;
        self.replace(None, "Before editing Skill description")
    }

    fn revision_text(&self, revision: &Revision) -> Result<String> {
        let (stamp, hash) = revision.id.split_once('-').context("Invalid revision ID")?;
        ensure!(
            !stamp.is_empty()
                && stamp.bytes().all(|b| b.is_ascii_digit())
                && hash.len() == 12
                && hash.bytes().all(|b| b.is_ascii_hexdigit())
                && hash == revision.hash,
            "Invalid revision ID"
        );
        let file = self.directory.join(format!("{}.md", revision.id));
        ensure!(
            fs::symlink_metadata(&file)?.is_file(),
            "Invalid revision file"
        );
        let text = fs::read_to_string(file)?;
        ensure!(digest(&text, 12) == hash, "Revision content changed");
        Ok(text)
    }

    // Write the backup and its index before replacing the resource. A failed
    // write can leave a redundant backup, but cannot lose the previous text.
    fn replace(&mut self, restore: Option<&Revision>, label: &str) -> Result<()> {
        let new_text = match restore {
            Some(revision) => self.revision_text(revision)?,
            None => self.draft.clone(),
        };
        if self.new_file {
            let parent = self.path.parent().context("Missing agent directory")?;
            fs::create_dir_all(parent)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            temp.write_all(new_text.as_bytes())?;
            temp.as_file().sync_all()?;
            temp.persist_noclobber(&self.path)
                .context("Could not create SYSTEM.md; reopen it if another editor created it")?;
            self.original.clone_from(&new_text);
            self.draft = new_text;
            self.new_file = false;
            return Ok(());
        }
        let destination = fs::canonicalize(&self.path)?;
        let parent = destination.parent().context("Missing resource directory")?;
        let mut replacement = tempfile::NamedTempFile::new_in(parent)?;
        replacement
            .as_file()
            .set_permissions(fs::metadata(&destination)?.permissions())?;
        replacement.write_all(new_text.as_bytes())?;
        replacement.as_file().sync_all()?;
        let hash = digest(&self.original, 12);
        // Hold the resource-specific lock across the backup and the replacement.
        fs::create_dir_all(&self.directory)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .read(true)
            .open(self.directory.join("resource.native.lock"))?;
        lock.lock()?;
        ensure!(
            fs::read_to_string(&destination)? == self.original,
            "File changed on disk; reopen it to review changes"
        );
        let index = self.directory.join("meta.json");
        self.revisions = storage::edit_json(&index, |entries: &mut Vec<Revision>| {
            let mut at = Utc::now().timestamp_millis();
            let mut snapshot = tempfile::NamedTempFile::new_in(&self.directory)?;
            snapshot.write_all(self.original.as_bytes())?;
            snapshot.as_file().sync_all()?;
            let id = loop {
                let id = format!("{at}-{hash}");
                match snapshot.persist_noclobber(self.directory.join(format!("{id}.md"))) {
                    Ok(_) => break id,
                    Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                        snapshot = error.file;
                        at += 1;
                    }
                    Err(error) => return Err(error.error.into()),
                }
            };
            entries.sort_by_key(|entry| std::cmp::Reverse(entry.at));
            entries.insert(
                0,
                Revision {
                    id,
                    at,
                    label: label.into(),
                    hash: hash.clone(),
                },
            );
            entries.truncate(40);
            Ok(())
        })?;
        replacement.persist(destination)?;
        self.original.clone_from(&new_text);
        self.draft = new_text;
        Ok(())
    }

    fn edit(&mut self, ui: &mut Ui) {
        let pane = egui::ScrollArea::vertical()
            .id_salt("resource-editor-input")
            .max_height(220.)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.draft)
                        .code_editor()
                        .desired_rows(8)
                        .desired_width(f32::INFINITY),
                )
            });
        // The TextEdit can be taller than the native viewport for a system prompt.
        // Keep the accessibility identity on the real input and focus its visible portion.
        let mut input = pane.inner;
        input.rect = input.rect.intersect(pane.inner_rect);
        target(ui, &input, "Resource editor text");
    }

    fn preview(
        &self,
        ui: &mut Ui,
        cache: &mut egui_commonmark::CommonMarkCache,
        workspace: Option<&Path>,
    ) {
        egui::ScrollArea::vertical()
            .id_salt("resource-preview")
            .max_height(220.)
            .show(ui, |ui| {
                crate::file_view::markdown_at(
                    ui,
                    cache,
                    &self.draft,
                    workspace,
                    self.path.parent(),
                );
            });
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        cache: &mut egui_commonmark::CommonMarkCache,
        workspace: Option<&Path>,
    ) -> Result<bool> {
        ui.label(self.path.display().to_string());
        ui.horizontal(|ui| {
            for (mode, title, id) in [
                (
                    Mode::Edit,
                    l.t("Edit", "编辑", "Правка"),
                    "Edit resource mode",
                ),
                (
                    Mode::Split,
                    l.t("Split", "分栏", "Рядом"),
                    "Split resource mode",
                ),
                (
                    Mode::Preview,
                    l.t("Preview", "预览", "Просмотр"),
                    "Preview resource mode",
                ),
            ] {
                let button = ui.selectable_value(&mut self.mode, mode, title);
                target(ui, &button, id);
            }
        });
        match self.mode {
            Mode::Edit => self.edit(ui),
            Mode::Preview => self.preview(ui, cache, workspace),
            Mode::Split => ui.columns(2, |columns| {
                self.edit(&mut columns[0]);
                self.preview(&mut columns[1], cache, workspace);
            }),
        }
        let mut restore = None;
        let mut save = false;
        ui.horizontal(|ui| {
            let button = ui.add_enabled(
                self.draft != self.original,
                egui::Button::new(l.t("Save file", "保存文件", "Сохранить файл")),
            );
            target(ui, &button, "Save resource file");
            save = button.clicked();
            if !self.revisions.is_empty() {
                let menu = ui.menu_button(
                    format!(
                        "{} ({})",
                        l.t("History", "修订历史", "История"),
                        self.revisions.len()
                    ),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(240.)
                            .show(ui, |ui| {
                                for entry in &self.revisions {
                                    let stamp = Local
                                        .timestamp_millis_opt(entry.at)
                                        .single()
                                        .map(|time| time.format("%Y-%m-%d %H:%M").to_string())
                                        .unwrap_or_default();
                                    let choice = ui.button(format!(
                                        "{} · {stamp} · {}",
                                        entry.label, entry.hash
                                    ));
                                    target(
                                        ui,
                                        &choice,
                                        &format!("Restore resource revision {}", entry.id),
                                    );
                                    if choice.clicked() {
                                        restore = Some(entry.clone());
                                        ui.close();
                                    }
                                }
                            });
                    },
                );
                target(ui, &menu.response, "Resource revision history");
            }
        });
        if let Some(entry) = restore {
            self.replace(
                Some(&entry),
                l.t("Before restore", "回退前", "Перед откатом"),
            )?;
        } else if save {
            self.replace(None, l.t("Before save", "保存前", "Перед сохранением"))?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_prompt_seed_remains_virtual_until_saved_and_never_overwrites_a_concurrent_create() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("agent");
        let path = agent.join("SYSTEM.md");
        let mut first = Document::global_system(&agent, "live default").unwrap();
        let mut second = Document::global_system(&agent, "live default").unwrap();
        assert_eq!(first.draft, "live default");
        assert!(!path.exists());
        first.draft = "Intended global instructions".into();
        first.replace(None, "Before save").unwrap();
        assert!(first.revisions.is_empty());
        assert!(second.replace(None, "Before save").is_err());
        let mut reopened = Document::global_system(&agent, "unused seed").unwrap();
        assert_eq!(reopened.original, "Intended global instructions");
        reopened.draft = "Updated instructions".into();
        reopened.replace(None, "Before save").unwrap();
        assert_eq!(
            reopened.revision_text(&reopened.revisions[0]).unwrap(),
            "Intended global instructions"
        );
    }

    #[test]
    fn replaces_only_the_simple_frontmatter_field_and_preserves_crlf_and_bom() {
        let text = "\u{feff}---\r\nname: Docs\r\ndescription: old\r\n---\r\ndescription: body\r\n";
        let updated = replace_description(text, "a \"quote\"\nnext").unwrap();
        assert_eq!(
            updated,
            text.replacen("description: old", r#"description: "a \"quote\" next""#, 1)
        );
        for invalid in [
            "---\ndescription: |\n  two lines\n---\n",
            "---\n---\ndescription: body\n",
            "---\ndescription: inline\n  continuation\n---\n",
        ] {
            assert!(replace_description(invalid, "new").is_err());
        }
    }
    #[test]
    fn opens_an_electron_snapshot_and_restores_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("研讨.md");
        fs::write(&path, "current").unwrap();
        let mut doc = Document::open(dir.path(), &path).unwrap();
        fs::create_dir_all(&doc.directory).unwrap();
        // Node createHash('sha256').update('hello').digest('hex').slice(0,12).
        let id = "1700000000000-2cf24dba5fb0";
        fs::write(doc.directory.join(format!("{id}.md")), "hello").unwrap();
        fs::write(
            doc.directory.join("meta.json"),
            format!(
                r#"[{{"id":"{id}","at":1700000000000,"label":"保存前","hash":"2cf24dba5fb0"}}]"#
            ),
        )
        .unwrap();
        doc = Document::open(dir.path(), &path).unwrap();
        assert_eq!(doc.revisions[0].id, id);
        doc.replace(Some(&doc.revisions[0].clone()), "Before restore")
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");
        let mut reopened = Document::open(dir.path(), &path).unwrap();
        assert_eq!(reopened.revisions[0].label, "Before restore");
        reopened
            .replace(Some(&reopened.revisions[0].clone()), "Before restore")
            .unwrap();
        assert_eq!(reopened.original, "current");
    }

    #[test]
    fn edits_with_a_stale_baseline_or_damaged_snapshot_cannot_replace_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prompt.md");
        fs::write(&path, "original").unwrap();
        let mut a = Document::open(dir.path(), &path).unwrap();
        let mut b = Document::open(dir.path(), &path).unwrap();
        a.draft = "first edit".into();
        a.replace(None, "Before save").unwrap();
        b.draft = "stale".into();
        assert!(b.replace(None, "Before save").is_err());
        let first = a.revisions[0].clone();
        fs::write(a.directory.join(format!("{}.md", first.id)), "damaged").unwrap();
        assert!(a.replace(Some(&first), "Before restore").is_err());
        let mut bad = first;
        bad.id = "../x".into();
        assert!(a.revision_text(&bad).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "first edit");
        assert_eq!(
            Document::open(dir.path(), &path).unwrap().revisions.len(),
            1
        );
    }

    #[test]
    fn caps_the_shared_index_at_forty_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prompt.md");
        fs::write(&path, "0").unwrap();
        let mut doc = Document::open(dir.path(), &path).unwrap();
        for n in 1..=42 {
            doc.draft = n.to_string();
            doc.replace(None, "Before save").unwrap();
        }
        let doc = Document::open(dir.path(), &path).unwrap();
        assert_eq!(doc.revisions.len(), 40);
        assert_eq!(doc.revision_text(&doc.revisions[0]).unwrap(), "41");
        assert_eq!(doc.revision_text(&doc.revisions[39]).unwrap(), "2");
    }
}
