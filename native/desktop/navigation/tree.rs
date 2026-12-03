use super::{Overlay, tr};
use crate::{
    app::{App, Dock},
    conversation::Chat,
    sessions::Row,
};
use eframe::egui::{self, Align, Key};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

#[derive(Default, PartialEq, Copy, Clone)]
enum Filter {
    #[default]
    Default,
    User,
    All,
}
#[derive(Default)]
pub(super) struct Tree {
    stamp: Option<(usize, u64, u64, usize)>,
    filter: Filter,
    query: String,
    folded: HashSet<usize>,
    rows: Vec<Node>,
    selected: Option<usize>,
    truncated: usize,
    pending_view: Option<(usize, f64)>,
    dirty: bool,
}
#[derive(Clone, Copy)]
struct Node {
    row: usize,
    parent: Option<usize>,
    first_child: Option<usize>,
    fork: bool,
    depth: usize,
}
fn landable(row: &Row) -> bool {
    row.kind == "message" && matches!(row.role.as_str(), "user" | "assistant" | "system")
}
fn leaf(c: &Chat) -> Option<&str> {
    match &c.leaf {
        Some(leaf) => leaf.as_deref(),
        None => c.history.rows.last().map(|r| r.id.as_str()),
    }
}
impl Tree {
    #[cfg(feature = "qa-input")]
    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }
    fn index(&mut self, chat: usize, c: &Chat, query: &str, fork: bool) {
        let h = &c.history;
        let stamp = (chat, c.generation, c.revision, h.rows.len());
        if self.stamp == Some(stamp) && !self.dirty && self.query == query {
            return;
        }
        self.pending_view = None;
        if self
            .stamp
            .is_some_and(|s| s.0 != chat || s.1 != c.generation)
        {
            self.selected = None;
            self.folded.clear();
        }
        self.stamp = Some(stamp);
        self.dirty = false;
        self.query = query.into();
        self.rows.clear();
        self.truncated = 0;
        let active = leaf(c);
        if fork {
            for (i, _) in h
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| r.kind == "message" && r.role == "user" && !r.text.is_empty())
            {
                self.rows.push(Node {
                    row: i,
                    parent: None,
                    first_child: None,
                    fork: false,
                    depth: 0,
                });
            }
        } else {
            let words = query.to_lowercase();
            let tokens: Vec<_> = words.split_whitespace().collect();
            let by_id: HashMap<_, _> = h
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| (r.id.as_str(), i))
                .collect();
            let parents: Vec<_> = h
                .rows
                .iter()
                .map(|r| r.parent.as_deref().and_then(|p| by_id.get(p).copied()))
                .collect();
            let tool_parents: HashSet<_> = h
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| r.role == "toolResult")
                .filter_map(|(i, _)| parents[i])
                .collect();
            let show: Vec<_> = h
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| match self.filter {
                    Filter::All => true,
                    Filter::User => r.kind == "message" && r.role == "user",
                    Filter::Default => {
                        Some(r.id.as_str()) == active
                            || !r.label.is_empty()
                            || matches!(r.kind.as_str(), "compaction" | "branch_summary")
                            || (r.kind == "message"
                                && r.role != "toolResult"
                                && !(r.role == "assistant"
                                    && r.text.is_empty()
                                    && tool_parents.contains(&i)))
                    }
                })
                .collect();
            let mut keep = vec![tokens.is_empty(); h.rows.len()];
            if !tokens.is_empty() {
                for &(i, _) in &h.branches {
                    if !show[i] {
                        continue;
                    }
                    let r = &h.rows[i];
                    let hay = format!(
                        "{} {} {} {} {}",
                        r.id,
                        r.kind,
                        r.role,
                        r.label,
                        r.preview().chars().take(240).collect::<String>()
                    )
                    .to_lowercase();
                    if tokens.iter().all(|w| hay.contains(w)) {
                        let mut next = Some(i);
                        while let Some(n) = next {
                            if keep[n] {
                                break;
                            }
                            keep[n] = true;
                            next = parents[n];
                        }
                    }
                }
            }
            let count = h
                .branches
                .iter()
                .filter(|(i, _)| show[*i] && keep[*i])
                .count();
            self.truncated = count.saturating_sub(320);
            let mut skip = self.truncated;
            let mut nearest: Vec<Option<usize>> = vec![None; h.rows.len()];
            let mut candidates = Vec::with_capacity(count.min(320));
            let mut children = vec![0usize; count.min(320)];
            let mut roots = 0;
            for &(i, depth) in &h.branches {
                let p = parents[i];
                let parent = p.and_then(|v| nearest[v]);
                nearest[i] = parent;
                if !show[i] || !keep[i] {
                    continue;
                }
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                if let Some(parent) = parent {
                    children[parent] += 1;
                } else {
                    roots += 1;
                }
                nearest[i] = Some(candidates.len());
                candidates.push(Node {
                    row: i,
                    parent,
                    first_child: None,
                    fork: false,
                    depth,
                });
            }
            let min_depth = candidates.iter().map(|n| n.depth).min().unwrap_or(0);
            let mut visible = vec![None; candidates.len()];
            for (index, mut node) in candidates.into_iter().enumerate() {
                let siblings = node.parent.map_or(roots, |p| children[p]);
                node.fork = children[index] > 0 && (children[index] > 1 || siblings > 1);
                if let Some(parent) = node.parent {
                    let Some(p) = visible[parent] else { continue };
                    let next = self.rows.len();
                    let ancestor: &mut Node = &mut self.rows[p];
                    if tokens.is_empty() && ancestor.fork && self.folded.contains(&ancestor.row) {
                        continue;
                    }
                    ancestor.first_child.get_or_insert(next);
                    node.parent = Some(p);
                }
                node.depth -= min_depth;
                visible[index] = Some(self.rows.len());
                self.rows.push(node);
            }
        }
        if self
            .selected
            .is_none_or(|i| !self.rows.iter().any(|n| n.row == i))
        {
            self.selected = self
                .rows
                .iter()
                .rev()
                .find(|n| fork || active != Some(h.rows[n.row].id.as_str()))
                .or(self.rows.first())
                .map(|n| n.row);
        }
    }
    fn view_target(&self, c: &Chat, index: usize) -> usize {
        let i = self.rows[index].row;
        let r = &c.history.rows[i];
        if landable(r) {
            return i;
        }
        let prev = || {
            self.rows[..index]
                .iter()
                .rev()
                .map(|n| n.row)
                .find(|&j| landable(&c.history.rows[j]))
        };
        let next = || {
            self.rows[index + 1..]
                .iter()
                .map(|n| n.row)
                .find(|&j| landable(&c.history.rows[j]))
        };
        (if r.role == "toolResult" {
            prev().or_else(next)
        } else {
            next().or_else(prev)
        })
        .unwrap_or(i)
    }
}
enum Action {
    View(usize),
    Rewind(usize),
    Fork(usize),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(rows: &[(&str, Option<&str>, &str, &str)]) -> Chat {
        let mut c = Chat::new(Default::default(), None, String::new());
        for (i, &(id, parent, role, text)) in rows.iter().enumerate() {
            c.history.rows.push(Row {
                id: id.into(),
                parent: parent.map(str::to_owned),
                kind: "message".into(),
                role: role.into(),
                text: text.into(),
                ..Default::default()
            });
            c.history.branches.push((i, 0));
        }
        c
    }

    #[test]
    fn search_preserves_ancestry_and_disregards_collapsed_unrelated_branches() {
        let c = chat(&[
            ("root", None, "user", "start"),
            ("a", Some("root"), "assistant", "builder"),
            ("b", Some("a"), "user", "release notes"),
            ("c", Some("root"), "user", "unrelated"),
        ]);
        let mut tree = Tree::default();
        tree.index(0, &c, "", false);
        tree.folded.insert(0);
        tree.dirty = true;
        tree.index(0, &c, "", false);
        assert_eq!(tree.rows.len(), 1);
        tree.index(0, &c, "notes release", false);
        assert_eq!(
            tree.rows.iter().map(|n| n.row).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_eq!(tree.rows[2].parent, Some(1));
        tree.index(0, &c, "unrelated notes", false);
        assert!(tree.rows.is_empty());
    }

    #[test]
    fn tool_results_view_the_previous_message_but_nonmessage_records_prefer_the_next() {
        let mut c = chat(&[
            ("a", None, "assistant", "answer"),
            ("tool", Some("a"), "toolResult", "stdout"),
            ("meta", Some("tool"), "", "milestone"),
            ("b", Some("meta"), "user", "next"),
        ]);
        c.history.rows[2].kind = "session_info".into();
        let mut tree = Tree {
            filter: Filter::All,
            ..Default::default()
        };
        tree.index(0, &c, "", false);
        assert_eq!(tree.view_target(&c, 1), 0);
        assert_eq!(tree.view_target(&c, 2), 3);
        assert_eq!(tree.selected, Some(2));
    }

    #[test]
    fn tree_caps_visible_history_while_fork_includes_all_nonempty_user_entries() {
        let mut c = Chat::new(Default::default(), None, String::new());
        for i in 0..400 {
            c.history.rows.push(Row {
                id: i.to_string(),
                role: "user".into(),
                kind: "message".into(),
                text: if i == 0 { String::new() } else { i.to_string() },
                ..Default::default()
            });
            c.history.branches.push((i, 0));
        }
        let mut tree = Tree::default();
        tree.index(0, &c, "", false);
        assert_eq!(
            (tree.truncated, tree.rows.len(), tree.rows[0].row),
            (80, 320, 80)
        );
        let mut forks = Tree::default();
        forks.index(0, &c, "", true);
        assert_eq!(
            (forks.truncated, forks.rows.len(), forks.selected),
            (0, 399, Some(399))
        );
    }
}
impl App {
    pub(super) fn tree_overlay(&mut self, ctx: &egui::Context, overlay: Overlay) {
        let l = self.lang;
        let fork = overlay == Overlay::Fork;
        let mut action = None;
        let mut close = false;
        let mut refresh = false;
        let keys = std::mem::take(&mut self.navigation.keys);
        let id = egui::Id::new("navigation-tree");
        let area = egui::Modal::default_area(id).fade_in(self.navigation.animate_open);
        let modal = egui::Modal::new(id).area(area).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 50.).clamp(140., 620.));
            ui.horizontal(|ui| {
                ui.heading(tr(l, if fork { "forkTitle" } else { "treeTitle" }));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    close = ui.small_button(tr(l, "commandPalette.close")).clicked();
                    if !fork {
                        refresh = ui
                            .small_button(l.t("Refresh", "刷新", "Обновить"))
                            .clicked();
                    }
                });
            });
            if !fork {
                ui.weak(tr(l, "treeOverlayHint"));
            }
            let Some(i) = self.selected else {
                ui.weak(tr(l, "treeNoSession"));
                return;
            };
            let c = &self.chats[i];
            if !fork {
                let tree = &mut self.navigation.tree;
                ui.horizontal_wrapped(|ui| {
                    for (filter, label) in [
                        (Filter::Default, "treeFilterDefault"),
                        (Filter::User, "treeFilterUser"),
                        (Filter::All, "treeFilterAll"),
                    ] {
                        let button = ui.selectable_label(tree.filter == filter, tr(l, label));
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &button, label);
                        if button.clicked() && tree.filter != filter {
                            tree.filter = filter;
                            tree.folded.clear();
                            tree.dirty = true;
                        }
                    }
                });
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.navigation.query)
                        .id(egui::Id::new("navigation-search"))
                        .hint_text(tr(l, "treeSearchPlaceholder"))
                        .desired_width(f32::INFINITY),
                );
                self.navigation.focus_search(&search);
            }
            let tree = &mut self.navigation.tree;
            if !c.history.loaded && c.file.is_some() {
                ui.weak(tr(l, "treeLoading"));
                return;
            }
            let first_load = tree.stamp.is_none();
            tree.index(i, c, &self.navigation.query, fork);
            if tree.rows.is_empty() {
                ui.weak(tr(
                    l,
                    if fork {
                        "forkNoMessages"
                    } else if c.file.is_none() {
                        "treeNoSession"
                    } else {
                        "treeNoMatch"
                    },
                ));
                return;
            }
            if tree.truncated > 0 {
                ui.weak(
                    tr(l, "treeTruncated")
                        .replace("{{shown}}", "320")
                        .replace("{{hidden}}", &tree.truncated.to_string()),
                );
            }
            let mut index = tree
                .rows
                .iter()
                .position(|n| Some(n.row) == tree.selected)
                .unwrap_or(0);
            let mut reveal = first_load;
            let now = ctx.input(|i| i.time);
            for key in keys {
                let n = &tree.rows[index];
                match key {
                    Key::ArrowUp => index = index.saturating_sub(1),
                    Key::ArrowDown => index = (index + 1).min(tree.rows.len() - 1),
                    Key::ArrowLeft
                        if n.fork
                            && !tree.folded.contains(&n.row)
                            && self.navigation.query.is_empty() =>
                    {
                        tree.folded.insert(n.row);
                        tree.dirty = true;
                    }
                    Key::ArrowLeft => {
                        if let Some(parent) = n.parent {
                            index = parent;
                        }
                    }
                    Key::ArrowRight if n.fork && tree.folded.remove(&n.row) => tree.dirty = true,
                    Key::ArrowRight => {
                        if let Some(child) = n.first_child {
                            index = child;
                        }
                    }
                    Key::Enter => {
                        action = Some(if fork {
                            Action::Fork(n.row)
                        } else {
                            Action::View(tree.view_target(c, index))
                        });
                        break;
                    }
                    _ => {}
                }
                tree.selected = Some(tree.rows[index].row);
                reveal = true;
            }
            let height = 29_f32;
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("navigation-entries", fork))
                .max_height((ctx.content_rect().height() * 0.55).clamp(60., 420.))
                .auto_shrink([false, true]);
            if reveal {
                scroll = scroll.vertical_scroll_offset(
                    (index as f32 * (height + ui.spacing().item_spacing.y) - 110.).max(0.),
                );
            }
            scroll.show_rows(ui, height, tree.rows.len(), |ui, range| {
                for pos in range {
                    let n = tree.rows[pos];
                    let row = &c.history.rows[n.row];
                    let selected = tree.selected == Some(n.row);
                    ui.horizontal(|ui| {
                        ui.add_space((n.depth.min(8) * 9) as f32);
                        if !fork && n.fork && self.navigation.query.is_empty() {
                            let toggle = ui.small_button(if tree.folded.contains(&n.row) {
                                "▸"
                            } else {
                                "▾"
                            });
                            if toggle.clicked() {
                                if !tree.folded.remove(&n.row) {
                                    tree.folded.insert(n.row);
                                }
                                tree.dirty = true;
                            }
                        }
                        let name = if !row.label.is_empty() {
                            &row.label
                        } else {
                            row.preview()
                        };
                        let text = if name.is_empty() {
                            row.kind.clone()
                        } else {
                            name.chars()
                                .take(if fork { 160 } else { 120 })
                                .collect::<String>()
                                .split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ")
                        };
                        let remaining = ui.available_width();
                        let current = leaf(c) == Some(row.id.as_str());
                        let label = if current && !fork {
                            format!("{} · {text}", tr(l, "treeCurrentTag"))
                        } else {
                            text
                        };
                        let r = ui.add_sized(
                            [remaining, height],
                            egui::Button::selectable(selected, label).truncate(),
                        );
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(
                            ui,
                            &r,
                            &format!("Navigation entry {}", row.id),
                        );
                        if r.double_clicked() {
                            tree.pending_view = None;
                            action = Some(if fork {
                                Action::Fork(n.row)
                            } else {
                                Action::Rewind(n.row)
                            });
                        } else if r.clicked() {
                            tree.selected = Some(n.row);
                            if !fork && !current {
                                tree.pending_view = Some((tree.view_target(c, pos), now + 0.25));
                                ctx.request_repaint_after(Duration::from_millis(250));
                            }
                        }
                    });
                }
            });
            if tree.dirty {
                ctx.request_repaint();
            }
            if tree.pending_view.is_some_and(|(_, time)| time <= now)
                && let Some((row, _)) = tree.pending_view.take()
            {
                action = Some(Action::View(row));
            }
        });
        if refresh && let Some(i) = self.selected {
            self.read(i);
        }
        if modal.backdrop_response.clicked() || close {
            self.dismiss_navigation(ctx, true);
            return;
        }
        let Some(action) = action else {
            return;
        };
        let Some(i) = self.selected else {
            return;
        };
        let c = &self.chats[i];
        let idx = match action {
            Action::View(n) | Action::Rewind(n) | Action::Fork(n) => n,
        };
        let Some(row) = c.history.rows.get(idx) else {
            return;
        };
        let id = row.id.clone();
        let on_path = row.on_path;
        if !matches!(action, Action::Fork(_)) && leaf(c) == Some(&id) {
            self.chats[i].notice = tr(l, "treeAlreadyCurrent").into();
            return;
        }
        self.dismiss_navigation(ctx, false);
        let result = match action {
            Action::View(_) if on_path => {
                self.jump = Some(id);
                Ok(())
            }
            Action::View(_) => {
                self.chats[i].tree_preview = Some(id);
                self.open_dock(Dock::Tree)
            }
            Action::Fork(_) => {
                self.apply_message_action(i, crate::message_actions::Action::Fork(id), ctx)
            }
            Action::Rewind(_) => {
                self.apply_message_action(i, crate::message_actions::Action::Rewind(id), ctx)
            }
        };
        if let Err(e) = result {
            self.error = e.to_string();
        }
    }
}
