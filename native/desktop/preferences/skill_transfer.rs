//! Copy a live catalog entry and its companion files into a writable Pi skill directory.
use super::prompt_inventory::preview_request;
use crate::{rpc::Worker, storage::Paths};
use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use serde_json::json;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Scope {
    Global,
    Project,
}
impl Scope {
    pub fn key(self) -> &'static str {
        match self {
            Self::Global => "user",
            Self::Project => "project",
        }
    }
}

pub(super) struct Transfer {
    pub file: PathBuf,
    pub source: String,
    pub destination: Scope,
}
impl Transfer {
    pub fn run(&self, paths: &Paths, cwd: &Path, ctx: &egui::Context) -> Result<()> {
        let mut worker = Worker::preview(cwd, paths, ctx)?;
        let data = preview_request(&mut worker, json!({"type":"desktop_resources"}), &|| false)?;
        let catalog = &data["skills"];
        ensure!(
            catalog["complete"] == true,
            "Wait for the skill catalog to finish loading"
        );
        let candidate = ["skills", "disabled", "shadowed"]
            .into_iter()
            .flat_map(|group| catalog[group].as_array().into_iter().flatten())
            .find(|row| {
                row["filePath"]
                    .as_str()
                    .is_some_and(|p| Path::new(p) == self.file)
                    && row["sourceInfo"]["source"].as_str().unwrap_or("unknown") == self.source
            })
            .context("The skill is no longer in the active catalog")?;
        ensure!(
            candidate["sourceInfo"]["scope"] != self.destination.key(),
            "Skill is already in the selected scope"
        );
        let destination = match self.destination {
            Scope::Global => paths.agent.join("skills"),
            Scope::Project => {
                let context =
                    preview_request(&mut worker, json!({"type":"desktop_context"}), &|| false)?;
                ensure!(
                    context["projectTrusted"] == true,
                    "Trust this project before copying a skill into it"
                );
                cwd.join(".pi/skills")
            }
        };
        drop(worker);
        copy_skill(&self.file, &destination)
    }
}

fn copy_skill(file: &Path, directory: &Path) -> Result<()> {
    let source = if file
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
    {
        file.parent().context("Skill has no parent directory")?
    } else {
        file
    };
    ensure!(file.is_file(), "Skill source is missing");
    let name = source.file_name().context("Skill source has no filename")?;
    let dest = directory.join(name);
    ensure!(
        !dest.try_exists()? && !dest.is_symlink(),
        "Skill already exists at {}",
        dest.display()
    );
    let parent = directory
        .ancestors()
        .find(|p| p.exists())
        .context("Missing destination root")?;
    ensure!(
        !fs::canonicalize(parent)?.starts_with(fs::canonicalize(source)?),
        "The destination is inside the source skill"
    );
    fs::create_dir_all(directory)?;
    // The catalog skips dot directories. Both complete bundles and standalone files become
    // visible in one rename, including when multiple windows try to copy the same item.
    let staged = tempfile::Builder::new()
        .prefix(".pi-skill-")
        .tempdir_in(directory)?;
    let content = staged.path().join(name);
    copy_entry(source, &content)?;
    publish(&content, &dest).with_context(|| format!("Could not add skill at {}", dest.display()))
}

fn copy_entry(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(from)?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        // Node's cp resolves a relative link against its original parent. This also
        // keeps links that point outside the bundle valid in the new scope.
        let link = from
            .parent()
            .context("Link has no parent")?
            .join(fs::read_link(from)?);
        #[cfg(unix)]
        std::os::unix::fs::symlink(link, to)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
            if kind.is_symlink_dir() {
                symlink_dir(link, to)?;
            } else {
                symlink_file(link, to)?;
            }
        }
    } else if meta.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_entry(&entry.path(), &to.join(entry.file_name()))?;
        }
        fs::set_permissions(to, meta.permissions())?;
    } else if meta.is_file() {
        fs::copy(from, to)?;
    } else {
        bail!("Unsupported file type in skill at {}", from.display());
    }
    Ok(())
}

#[cfg(unix)]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

#[cfg(windows)]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let (old, new) = (wide(from), wide(to));
    // No MOVEFILE_REPLACE_EXISTING flag: a competing writer's destination always wins.
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_simultaneous_bundle_copy_wins_and_the_other_leaves_no_partial_tree() {
        let area = tempfile::tempdir().unwrap();
        let file = area.path().join("source/guide/SKILL.md");
        let dest = area.path().join("target");
        fs::create_dir_all(file.parent().unwrap().join("examples")).unwrap();
        fs::write(&file, "guide").unwrap();
        fs::write(file.with_file_name("examples").join("demo.txt"), "demo").unwrap();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let attempt = || {
                start.wait();
                copy_skill(&file, &dest).is_ok()
            };
            let one = scope.spawn(attempt);
            let two = scope.spawn(attempt);
            assert_ne!(one.join().unwrap(), two.join().unwrap());
        });
        assert_eq!(
            fs::read_to_string(dest.join("guide/examples/demo.txt")).unwrap(),
            "demo"
        );
        assert_eq!(fs::read_dir(dest).unwrap().count(), 1);
    }

    #[test]
    fn a_standalone_markdown_skill_copies_only_its_file() {
        let area = tempfile::tempdir().unwrap();
        let file = area.path().join("standalone.md");
        let dest = area.path().join("other");
        fs::write(&file, "one").unwrap();
        copy_skill(&file, &dest).unwrap();
        fs::write(&file, "two").unwrap();
        assert!(copy_skill(&file, &dest).is_err());
        assert_eq!(
            fs::read_to_string(dest.join("standalone.md")).unwrap(),
            "one"
        );
    }
}
