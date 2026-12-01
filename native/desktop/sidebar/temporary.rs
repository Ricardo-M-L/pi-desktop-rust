//! Temporary conversations live outside project groups. The active draft is in memory
//! until its first message, while existing Electron sandboxes supply their saved labels.
use super::{Action, Sidebar};
use crate::{
    app::Lang,
    conversation::{Chat, Welcome},
    storage,
};
use eframe::egui;
use std::path::{Path, PathBuf};

pub(crate) struct Saved {
    root: PathBuf,
    label: String,
    file: Option<PathBuf>,
    created: u64,
}

pub(crate) fn materialize(root: &Path, first_message: &str) -> anyhow::Result<()> {
    let mut label = String::new();
    let preview = crate::sessions::preview_text(first_message);
    let mut units = 0;
    for character in preview.chars() {
        units += character.len_utf16();
        if units > 48 {
            label.push('…');
            break;
        }
        label.push(character);
    }
    if label.is_empty() {
        label.push_str("New chat");
    }
    let id = root
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or_default();
    storage::edit_object(&root.join(".pi-desktop-sandbox.json"), |meta| {
        if meta.is_empty() {
            meta.insert("id".into(), serde_json::json!(id));
            meta.insert("kind".into(), serde_json::json!("sandbox"));
            meta.insert("label".into(), serde_json::json!(label));
            meta.insert(
                "createdAt".into(),
                serde_json::json!(chrono::Utc::now().timestamp_millis()),
            );
        }
    })?;
    Ok(())
}

pub(crate) fn list(base: &Path, recent: &[PathBuf]) -> Vec<Saved> {
    let mut saved = Vec::new();
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        if !entry.file_type().is_ok_and(|ty| ty.is_dir()) {
            continue;
        }
        let root = entry.path();
        let meta = storage::read_object(&root.join(".pi-desktop-sandbox.json")).unwrap_or_default();
        let label = meta
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let created = meta.get("createdAt").and_then(|v| v.as_u64());
        // Earlier native versions recorded sent temporary conversations in recentProjects.
        let old_time = root
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(|name| name.strip_prefix("chat-"))
            .and_then(|v| v.parse::<u64>().ok())
            .map(|micros| micros / 1000);
        if meta.is_empty() && !(old_time.is_some() && recent.contains(&root)) {
            continue;
        }
        let file = meta
            .get("sessionFile")
            .and_then(|v| v.as_str())
            .map(PathBuf::from)
            .filter(|p| p.is_file());
        saved.push(Saved {
            root,
            label: label.into(),
            file,
            created: created.or(old_time).unwrap_or_default(),
        });
    }
    saved.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.root.cmp(&a.root)));
    saved
}

#[derive(Default)]
pub(super) struct Section {
    pub(super) roots: Vec<Saved>,
    active: Option<bool>,
    open: bool,
}

impl Sidebar {
    pub(crate) fn sandbox_label(&self, root: &Path) -> Option<&str> {
        if !self.is_sandbox(root) {
            return None;
        }
        self.temporary.roots.iter()
            .find(|entry| entry.root == root)
            .map(|entry| entry.label.as_str())
            .filter(|label| !label.is_empty())
    }
}

impl Section {
    fn follow(&mut self, active: bool, remembered: bool) {
        if self.active != Some(active) {
            self.active = Some(active);
            self.open = active || remembered;
        }
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    sidebar: &mut Sidebar,
    chats: &[Chat],
    selected: Option<usize>,
    project: Option<&Path>,
    remembered: bool,
    lang: Lang,
    actions: &mut Vec<Action>,
) -> bool {
    let draft = selected
        .and_then(|i| chats.get(i))
        .is_some_and(|c| c.home == Some(Welcome::Temporary) && project.is_none());
    let active = draft || project.is_some_and(|p| sidebar.is_sandbox(p));
    let section = &mut sidebar.temporary;
    section.follow(active, remembered);
    let searching = !sidebar.query.is_empty();
    let mut has_rows = false;
    let row_list = |ui: &mut egui::Ui, actions: &mut Vec<Action>| {
        let mut matched = false;
        if draft && !searching {
            let title = lang.t("New chat", "新对话", "Новый чат");
            let row = ui.add_sized(
                [ui.available_width(), 32.],
                egui::Button::selectable(true, ""),
            );
            let left = row.rect.left_center();
            ui.painter().circle_filled(
                left + egui::vec2(10., 0.),
                3.,
                ui.visuals().hyperlink_color,
            );
            ui.painter().text(
                left + egui::vec2(21., 0.),
                egui::Align2::LEFT_CENTER,
                title,
                egui::TextStyle::Button.resolve(ui.style()),
                ui.visuals().text_color(),
            );
            ui.ctx()
                .accesskit_node_builder(row.id, |node| node.set_label(title));
            matched = true;
        }
        for entry in &section.roots {
            let live = chats.iter().enumerate().find(|(_, c)| {
                c.root == entry.root
                    && c.file.is_some()
                    && entry
                        .file
                        .as_ref()
                        .is_none_or(|file| c.file.as_ref() == Some(file))
            });
            let indexed = sidebar
                .projects
                .get(&entry.root)
                .and_then(|tree| tree.items.iter().find(|(_, s)| s.messages > 0));
            let label = if !entry.label.is_empty() {
                entry.label.as_str()
            } else if let Some((_, summary)) = indexed {
                summary.title()
            } else if let Some((_, c)) = live {
                c.sent.first().map(String::as_str).unwrap_or(&c.title)
            } else {
                lang.t("Temporary chat", "临时对话", "Временный чат")
            };
            if searching
                && ((!sidebar.all_projects && project != Some(&entry.root))
                    || !label.to_lowercase().contains(&sidebar.query))
            {
                continue;
            }
            matched = true;
            if entry.file.is_none()
                && indexed.is_none()
                && live.is_none()
                && !sidebar.projects.contains_key(&entry.root)
                && !sidebar.errors.contains_key(&entry.root)
                && !sidebar.requested.contains(&entry.root)
            {
                actions.push(Action::Index(entry.root.clone()));
            }
            let selected_row = project == Some(&entry.root);
            if ui
                .add(egui::Button::selectable(selected_row, label).truncate())
                .clicked()
            {
                if let Some((index, _)) = live {
                    actions.push(Action::Draft(index));
                } else if let Some(file) = entry.file.as_ref().or_else(|| indexed.map(|(p, _)| p)) {
                    actions.push(Action::Open(entry.root.clone(), file.clone(), label.into()));
                }
            }
        }
        matched
    };
    if searching {
        return row_list(ui, actions);
    }
    ui.add_space(10.);
    let mut toggle = false;
    ui.horizontal(|ui| {
        toggle = ui
            .selectable_label(section.open, lang.t("Conversations", "对话", "Диалоги"))
            .clicked();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("+")
                .on_hover_text(lang.t("New temp chat", "新建临时对话", "Новый временный чат"))
                .clicked()
            {
                actions.push(Action::Temporary);
            }
        });
    });
    if section.open {
        has_rows = row_list(ui, actions);
    }
    if toggle {
        section.open = !section.open;
        actions.push(Action::RememberTemporary(section.open));
    }
    has_rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_follow_focus_and_only_manual_expansion_survives_leaving() {
        let mut section = Section::default();
        section.follow(true, false);
        assert!(section.open);
        section.follow(true, false);
        assert!(section.open);
        section.follow(false, false);
        assert!(!section.open);
        section.follow(true, false);
        assert!(section.open);
        section.open = false;
        section.follow(true, false);
        assert!(!section.open);
        section.follow(false, true);
        assert!(section.open);
    }

    #[test]
    fn first_send_lists_existing_electron_and_legacy_native_conversations() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("sandbox-workspaces");
        let new = base.join("chat-1000");
        let old = base.join("chat-2000");
        let electron = base.join("abcd1234");
        let empty = base.join("no-metadata");
        for root in [&new, &old, &electron, &empty] {
            std::fs::create_dir_all(root).unwrap();
        }
        let existing = tmp.path().join("session.jsonl");
        std::fs::write(&existing, b"{}").unwrap();
        storage::edit_object(&electron.join(".pi-desktop-sandbox.json"), |m| {
            m.insert("label".into(), serde_json::json!("Electron label"));
            m.insert("createdAt".into(), serde_json::json!(1));
            m.insert("sessionFile".into(), serde_json::json!(existing));
        })
        .unwrap();
        let recent = std::slice::from_ref(&old);
        assert_eq!(list(&base, recent).len(), 2);
        materialize(&new, "  first\n  message  /tmp/app/attachment.png  ").unwrap();
        materialize(&new, "must retain first title").unwrap();
        let rows = list(&base, recent);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].label, "first message");
        assert_eq!(rows[2].file.as_ref(), Some(&existing));
    }
}
