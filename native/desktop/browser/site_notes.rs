//! Read the upstream per-profile Markdown notes without loading unrelated note bodies.
use crate::{app::App, latest::Latest};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Ui};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};
const CHUNK: u64 = 64 * 1024;
#[derive(Debug)]
struct Site {
    host: String,
    bytes: u64,
    modified: SystemTime,
}
enum Task {
    List,
    Read(String, u64),
    Delete(String),
}
enum State {
    List(Vec<Site>),
    Page {
        host: String,
        text: String,
        next: Option<u64>,
    },
}
#[derive(Default)]
pub(super) struct Notes {
    worker: Option<Latest<(PathBuf, Task), State>>,
    sites: Vec<Site>,
    opened: Option<(String, String, Option<u64>)>,
    error: String,
    loaded: bool,
    last_frame: Option<u64>,
}
fn valid(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && host
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'.' || c == b'-')
}
fn directory(profile: &Path) -> Result<Option<PathBuf>> {
    let p = profile.join("browser-site-notes");
    match fs::symlink_metadata(&p) {
        Ok(m) => {
            ensure!(m.is_dir(), "Invalid site notes directory");
            Ok(Some(p))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn list(dir: Option<&Path>) -> Result<Vec<Site>> {
    let mut result = Vec::new();
    if let Some(dir) = dir {
        for entry in dir.read_dir()? {
            let entry = entry?;
            let Some(filename) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(host) = filename.strip_suffix(".md").filter(|h| valid(h)) else {
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.is_file() {
                result.push(Site {
                    host: host.into(),
                    bytes: meta.len(),
                    modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                });
            }
        }
    }
    result.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.host.cmp(&b.host))
    });
    Ok(result)
}
fn path(dir: &Path, host: &str) -> Result<PathBuf> {
    ensure!(valid(host), "Invalid site hostname");
    Ok(dir.join(format!("{host}.md")))
}
fn read_page(dir: &Path, host: String, offset: u64) -> Result<State> {
    let path = path(dir, &host)?;
    ensure!(fs::symlink_metadata(&path)?.is_file(), "Invalid site note");
    let mut file = fs::File::open(&path)?;
    ensure!(file.metadata()?.is_file(), "Invalid site note");
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(CHUNK + 1).read_to_end(&mut bytes)?;
    let mut more = bytes.len() as u64 > CHUNK;
    if more {
        bytes.truncate(CHUNK as usize);
    }
    // Leave a split UTF-8 code point for the next page. Invalid legacy bytes are displayed lossily.
    if more
        && let Err(e) = std::str::from_utf8(&bytes)
        && e.error_len().is_none()
    {
        bytes.truncate(e.valid_up_to());
    }
    if bytes.is_empty() {
        more = false;
    }
    let next = more.then_some(offset + bytes.len() as u64);
    let text = String::from_utf8_lossy(&bytes);
    let text = if next.is_none() {
        text.trim_end()
    } else {
        &text
    };
    Ok(State::Page {
        host,
        text: if offset == 0 { text.trim_start() } else { text }.into(),
        next,
    })
}
fn execute(profile: &Path, task: Task) -> Result<State> {
    let dir = directory(profile)?;
    match task {
        Task::List => Ok(State::List(list(dir.as_deref())?)),
        Task::Read(host, offset) => {
            read_page(&dir.context("Site note no longer exists")?, host, offset)
        }
        Task::Delete(host) => {
            if let Some(dir) = &dir {
                let p = path(dir, &host)?;
                match fs::symlink_metadata(&p) {
                    Ok(meta) => {
                        ensure!(meta.is_file(), "Invalid site note");
                        fs::remove_file(p)?;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(State::List(list(dir.as_deref())?))
        }
    }
}
impl Notes {
    fn request(&mut self, ui: &Ui, profile: &Path, task: Task) {
        if self.worker.is_some() {
            return;
        }
        let worker = Latest::start(ui.ctx(), |(p, task): (PathBuf, Task), _| execute(&p, task));
        self.error.clear();
        match worker.submit((profile.to_owned(), task)) {
            Ok(()) => {
                self.loaded = true;
                self.worker = Some(worker);
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    fn poll(&mut self) {
        let Some(result) = self.worker.as_ref().and_then(Latest::take) else {
            return;
        };
        self.worker = None;
        match result {
            Ok(State::List(sites)) => {
                if self
                    .opened
                    .as_ref()
                    .is_some_and(|(host, _, _)| !sites.iter().any(|s| s.host == *host))
                {
                    self.opened = None;
                }
                self.sites = sites;
            }
            Ok(State::Page { host, text, next }) => {
                if let Some((old, body, n)) = &mut self.opened
                    && *old == host
                    && n.is_some()
                {
                    body.push_str(&text);
                    *n = next;
                } else {
                    self.opened = Some((host, text, next));
                }
            }
            Err(e) => {
                self.error = e.to_string();
            }
        }
    }
}
fn action(ui: &mut Ui, label: &str, id: &str, enabled: bool) -> bool {
    let r = ui.add_enabled(enabled, egui::Button::new(label));
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, &r, id);
    let _ = id;
    r.clicked()
}
impl App {
    pub(crate) fn site_notes_settings(&mut self, ui: &mut Ui) {
        let lang = self.lang;
        let notes = &mut self.browser.notes;
        let frame = ui.ctx().cumulative_frame_nr();
        let mount = notes
            .last_frame
            .is_none_or(|last| last.saturating_add(1) < frame);
        notes.last_frame = Some(frame);
        notes.poll();
        if mount {
            notes.loaded = false;
            notes.opened = None;
        }
        if !notes.loaded {
            notes.request(ui, &self.paths.desktop, Task::List);
        }
        ui.separator();
        let idle = notes.worker.is_none();
        let mut task = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong(lang.t("Site notes", "站点笔记", "Заметки сайтов"));
            if action(
                ui,
                lang.t("Refresh", "刷新", "Обновить"),
                "Refresh site notes",
                idle,
            ) {
                task = Some(Task::List);
            }
        });
        if !notes.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &notes.error);
        }
        if notes.sites.is_empty() && idle && notes.error.is_empty() {
            ui.weak(lang.t("No saved site notes", "暂无站点笔记", "Нет заметок сайтов"));
        }
        for site in &notes.sites {
            let open = notes
                .opened
                .as_ref()
                .is_some_and(|(host, _, _)| host == &site.host);
            ui.push_id(("site-note", &site.host), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.monospace(&site.host);
                    ui.small(format!(
                        "{} KB",
                        ((site.bytes.saturating_add(512)) / 1024).max(1)
                    ));
                    let view = if open {
                        lang.t("Hide", "收起", "Скрыть")
                    } else {
                        lang.t("View", "查看", "Открыть")
                    };
                    if action(ui, view, &format!("View site note {}", site.host), idle) {
                        notes.opened = None;
                        if !open {
                            task = Some(Task::Read(site.host.clone(), 0));
                        }
                    }
                    if action(
                        ui,
                        lang.t("Delete", "删除", "Удалить"),
                        &format!("Delete site note {}", site.host),
                        idle,
                    ) {
                        task = Some(Task::Delete(site.host.clone()));
                    }
                });
                if let Some((host, text, next)) = &notes.opened
                    && host == &site.host
                {
                    let body = egui::ScrollArea::vertical()
                        .max_height(192.)
                        .id_salt("site-body")
                        .show(ui, |ui| ui.monospace(text));
                    #[cfg(feature = "qa-input")]
                    {
                        let visible_text = body.inner.rect.intersect(body.inner_rect);
                        let response = ui.interact(
                            visible_text,
                            ui.id().with("rendered-note"),
                            egui::Sense::hover(),
                        );
                        crate::qa_input::target_widget(
                            ui,
                            &response,
                            &format!("Site note visible {host}"),
                        );
                    }
                    let _ = body;
                    if let Some(offset) = next
                        && action(
                            ui,
                            lang.t("Show more", "显示更多", "Показать ещё"),
                            "More site note text",
                            idle,
                        )
                    {
                        task = Some(Task::Read(site.host.clone(), *offset));
                    }
                }
            });
        }
        if let Some(t) = task {
            notes.request(ui, &self.paths.desktop, t);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_and_removes_only_regular_notes_in_the_chosen_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        let d = p.join("browser-site-notes");
        let State::List(v) = execute(p, Task::List).unwrap() else {
            panic!()
        };
        assert!(v.is_empty());
        fs::create_dir(&d).unwrap();
        fs::write(d.join("docs.test.md"), "\n- 2026-11-28: 示例\n").unwrap();
        fs::write(d.join("other.test.md"), "kept").unwrap();
        fs::write(d.join("ignored.txt"), "hidden").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.join("other.test.md"), d.join("alias.test.md")).unwrap();
        let State::List(v) = execute(p, Task::List).unwrap() else {
            panic!()
        };
        assert_eq!(v.len(), 2);
        let State::Page { text, next, .. } = execute(p, Task::Read("docs.test".into(), 0)).unwrap()
        else {
            panic!()
        };
        assert_eq!(text, "- 2026-11-28: 示例");
        assert_eq!(next, None);
        assert!(execute(p, Task::Delete("../outside".into())).is_err());
        let State::List(v) = execute(p, Task::Delete("docs.test".into())).unwrap() else {
            panic!()
        };
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].host, "other.test");
        assert!(!d.join("docs.test.md").exists());
        #[cfg(unix)]
        assert!(execute(p, Task::Read("alias.test".into(), 0)).is_err());
    }
    #[test]
    fn existing_long_unicode_notes_continue_at_a_character_boundary() {
        let t = tempfile::tempdir().unwrap();
        let text = "😀".repeat(CHUNK as usize / 4);
        let expected = format!("a{text}xyz");
        fs::write(t.path().join("site.test.md"), &expected).unwrap();
        let State::Page {
            text: first,
            next: Some(offset),
            ..
        } = read_page(t.path(), "site.test".into(), 0).unwrap()
        else {
            panic!()
        };
        let State::Page {
            text: last,
            next: None,
            ..
        } = read_page(t.path(), "site.test".into(), offset).unwrap()
        else {
            panic!()
        };
        assert_eq!(first + &last, expected);
    }
}
