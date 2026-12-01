//! Search the authorized inbox locally, including sessions saved in other worktrees.
use crate::appearance;
use eframe::egui::{self, Ui};
use serde_json::Value;

#[derive(Default)]
pub(crate) struct Search {
    pub origin: Option<(String, String)>,
    query: String,
    focus: bool,
    dirty: bool,
    matches: Vec<(usize, usize)>,
}

pub(crate) enum Action {
    Close,
    Open { project: usize, session: usize },
}

impl Search {
    pub fn new(origin: Option<(String, String)>) -> Self {
        Self {
            origin,
            focus: true,
            dirty: true,
            ..Default::default()
        }
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    fn refresh(&mut self, projects: &[Value], sessions: &[Value]) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        self.matches.clear();
        let query = self.query.trim().to_lowercase();
        let visible: std::collections::HashMap<_, _> = projects
            .iter()
            .enumerate()
            .filter_map(|(index, item)| Some((item["id"].as_str()?, index)))
            .collect();
        for (index, row) in sessions.iter().enumerate() {
            let Some(id) = row["projectId"].as_str() else {
                continue;
            };
            let Some(&project) = visible.get(id) else {
                continue;
            };
            if query.is_empty() {
                if self.origin.as_ref().is_some_and(|(source, _)| source != id) {
                    continue;
                }
            } else {
                let folder = id.rsplit(['/', '\\']).next().unwrap_or(id);
                if ![row["title"].as_str(), row["preview"].as_str(), Some(folder)]
                    .into_iter()
                    .flatten()
                    .any(|s| s.to_lowercase().contains(&query))
                {
                    continue;
                }
            }
            if row["sessionKey"].is_string() {
                self.matches.push((project, index));
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        projects: &[Value],
        sessions: &[Value],
        zh: bool,
        ready: bool,
    ) -> Option<Action> {
        let hint = if zh {
            "搜索会话"
        } else {
            "Search sessions"
        };
        let mut query_changed = false;
        let close = ui
            .allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 44.),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let cancel =
                        ui.add(egui::Button::new(if zh { "取消" } else { "Cancel" }).frame(false));
                    egui::Frame::new()
                        .fill(ui.visuals().extreme_bg_color)
                        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(6, 1))
                        .show(ui, |ui| {
                            let clear = !self.query.is_empty()
                                && ui
                                    .add_sized([38., 42.], egui::Button::new("×").frame(false))
                                    .on_hover_text(if zh { "清除搜索" } else { "Clear search" })
                                    .clicked();
                            if clear {
                                self.query.clear();
                                self.focus = true;
                            }
                            let input = ui.add_sized(
                                [ui.available_width().max(1.), 42.],
                                egui::TextEdit::singleline(&mut self.query)
                                    .id_salt("inbox-search-query")
                                    .hint_text(hint)
                                    .frame(false)
                                    .margin(egui::Margin::symmetric(5, 10))
                                    .horizontal_align(egui::Align::Min),
                            );
                            if std::mem::take(&mut self.focus) {
                                input.request_focus();
                            }
                            query_changed = clear || input.changed();
                        });
                    cancel.clicked()
                },
            )
            .inner;
        self.dirty |= query_changed;
        if close || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            return Some(Action::Close);
        }
        ui.separator();
        self.refresh(projects, sessions);
        if self.matches.is_empty() && ready {
            ui.weak(if zh {
                "没有匹配的会话"
            } else {
                "No matching sessions"
            });
        }
        let now = chrono::Local::now();
        // Fixed-height rows keep off-screen previews out of text layout on long histories.
        let mut selected = None;
        let mut scroll = egui::ScrollArea::vertical().id_salt("inbox-search-list");
        if query_changed {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, 66., self.matches.len(), |ui, range| {
            for &(project, session) in &self.matches[range] {
                let row = &sessions[session];
                let project_name = projects[project]["name"].as_str().unwrap_or_default();
                let title = match row["title"].as_str() {
                    Some("New session") if zh => "新会话",
                    Some(name) if !name.is_empty() => name,
                    _ if zh => "会话",
                    _ => "Session",
                };
                let preview = row["preview"]
                    .as_str()
                    .filter(|s| !s.is_empty() && *s != title);
                let subtitle = preview.map_or_else(
                    || project_name.to_owned(),
                    |text| format!("{project_name} · {text}"),
                );
                let age = appearance::updated_at(row, now, zh);
                if appearance::row(ui, title, &subtitle, ready, age.as_deref(), None).clicked() {
                    selected = Some(Action::Open { project, session });
                }
            }
        });
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_titles_previews_and_both_path_styles_only_for_shared_projects() {
        let projects = vec![json!({"id":"/work/主项目"}), json!({"id":r"C:\work\Other"})];
        let sessions = vec![
            json!({"projectId":"/work/主项目","sessionKey":"a","title":"核对颜色","preview":"Check margins"}),
            json!({"projectId":r"C:\work\Other","sessionKey":"b","title":"Review Panel"}),
            json!({"projectId":"/private","sessionKey":"private","title":"Review Panel"}),
        ];
        let mut search = Search::new(Some(("/work/主项目".into(), "主项目".into())));
        for (query, expected) in [
            ("", vec![(0, 0)]),
            ("  颜色 ", vec![(0, 0)]),
            ("MARGINS", vec![(0, 0)]),
            ("主项目", vec![(0, 0)]),
            ("oThEr", vec![(1, 1)]),
            ("review panel", vec![(1, 1)]),
            ("no match", vec![]),
        ] {
            search.query = query.into();
            search.invalidate();
            search.refresh(&projects, &sessions);
            assert_eq!(search.matches, expected);
        }
        search.query = "review".into();
        search.invalidate();
        search.refresh(&projects[..1], &sessions);
        assert!(search.matches.is_empty());
    }
}
