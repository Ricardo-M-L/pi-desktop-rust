//! Session command catalog and editing rules shared by the full picker and inline suggestions.
use crate::appearance;
use eframe::egui::{self, RichText};
use serde::Deserialize;
use std::{
    ops::Range,
    time::{Duration, Instant},
};

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Category {
    #[serde(skip)]
    App,
    Prompt,
    Skill,
    Extension,
}
impl Category {
    fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::App, false) => "App",
            (Self::App, true) => "应用",
            (Self::Prompt, false) => "Prompts",
            (Self::Prompt, true) => "提示词",
            (Self::Skill, false) => "Skills",
            (Self::Skill, true) => "技能",
            (Self::Extension, false) => "Extensions",
            (Self::Extension, true) => "扩展",
        }
    }
}
#[derive(Deserialize)]
pub(super) struct Entry {
    name: String,
    description: Option<String>,
    category: Category,
}
#[derive(Deserialize)]
pub(super) struct Reply {
    commands: Vec<Entry>,
}

pub(super) fn builtin(name: &str) -> bool {
    matches!(name, "/model" | "/thinking" | "/tools" | "/new")
}
fn app_entries(zh: bool, create: bool) -> impl Iterator<Item = Entry> {
    [
        ("/model", "Choose a model", "选择模型"),
        ("/thinking", "Adjust reasoning level", "调整思考级别"),
        ("/tools", "Tools and capabilities", "工具与会话能力"),
        ("/new", "Start a new session", "新建会话"),
    ]
    .into_iter()
    .filter(move |(name, ..)| *name != "/new" || create)
    .map(move |(name, en, cn)| Entry {
        name: name.into(),
        description: Some(if zh { cn } else { en }.into()),
        category: Category::App,
    })
}

/// egui cursors count characters; byte ranges are used only for editing the UTF-8 buffer.
pub(super) fn caret(state: &egui::text_edit::TextEditState, text: &str) -> Range<usize> {
    state.cursor.char_range().map_or_else(
        || {
            let end = text.chars().count();
            end..end
        },
        |r| r.primary.index.min(r.secondary.index)..r.primary.index.max(r.secondary.index),
    )
}

pub(super) fn token(text: &str, caret: Range<usize>) -> Option<Range<usize>> {
    if !caret.is_empty() {
        return None;
    }
    let end = text
        .char_indices()
        .nth(caret.end)
        .map_or(text.len(), |(i, _)| i);
    let line = &text[..end];
    let start = line.rfind('\n').map_or(0, |i| i + 1);
    let word = text[start..end].strip_prefix('/')?;
    (!word.contains(char::is_whitespace) && !word.contains('/')).then_some(start..end)
}
pub(super) fn edit(text: &mut String, caret: Range<usize>, name: &str, run: bool) -> usize {
    if let Some(range) = token(text, caret.clone()) {
        let cursor = text[..range.start].chars().count();
        if run {
            text.replace_range(range, "");
            cursor
        } else {
            text.replace_range(range, &format!("{name} "));
            cursor + name.chars().count() + 1
        }
    } else if run {
        caret.end.min(text.chars().count())
    } else {
        *text = format!("{name} {}", text.trim_start());
        name.chars().count() + 1
    }
}
struct Item {
    entry: Entry,
    name: String,
    description: String,
}
impl From<Entry> for Item {
    fn from(entry: Entry) -> Self {
        Self {
            name: entry.name.trim_start_matches('/').to_lowercase(),
            description: entry.description.as_deref().unwrap_or("").to_lowercase(),
            entry,
        }
    }
}
enum Row {
    Heading(Category, usize),
    Command(usize),
}
pub(super) enum Action {
    Close,
    Retry,
    Pick(String),
}
#[derive(Default)]
pub(super) struct Menu {
    pub open: bool,
    loading: bool,
    loaded: Option<Instant>,
    error: String,
    query: String,
    items: Vec<Item>,
    matches: Vec<usize>,
    sections: Vec<Row>,
    offsets: Vec<f32>,
    filter: Option<String>,
    expanded: bool,
}
impl Menu {
    pub fn needs_initial(&self) -> bool {
        self.loaded.is_none() && !self.loading && self.error.is_empty()
    }
    pub fn should_fetch(&mut self, force: bool) -> bool {
        if self.loading
            || (!force
                && (!self.error.is_empty()
                    || self
                        .loaded
                        .is_some_and(|t| t.elapsed() < Duration::from_secs(3))))
        {
            return false;
        }
        self.loading = true;
        self.error.clear();
        true
    }
    pub fn open(&mut self) {
        self.open = true;
        self.expanded = false;
        self.query.clear();
        self.filter = None;
    }
    pub fn receive(&mut self, result: Result<Reply, String>, zh: bool, create: bool) {
        self.loading = false;
        let previous = self.items.len();
        match result {
            Ok(reply) => {
                self.loaded = Some(Instant::now());
                self.items = app_entries(zh, create)
                    .chain(reply.commands.into_iter().filter(|e| !builtin(&e.name)))
                    .map(Item::from)
                    .collect();
                self.error.clear();
            }
            Err(e) => {
                self.error = e;
                if previous == 0 {
                    self.items = app_entries(zh, create).map(Item::from).collect();
                }
            }
        }
        self.filter = None;
    }
    fn filter(&mut self, query: &str) {
        let q = query
            .trim()
            .strip_prefix('/')
            .unwrap_or(query.trim())
            .to_lowercase();
        if self.filter.as_deref() == Some(&q) {
            return;
        }
        self.filter = Some(q.clone());
        let mut ranked = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for (i, item) in self.items.iter().enumerate() {
            let rank = if item.name.starts_with(&q) {
                0
            } else if item
                .name
                .split_once(':')
                .is_some_and(|(_, s)| s.starts_with(&q))
            {
                1
            } else if item.name.contains(&q) {
                2
            } else if item.description.contains(&q) {
                3
            } else {
                continue;
            };
            ranked[rank].push(i);
        }
        self.matches.clear();
        for group in ranked {
            self.matches.extend(group)
        }
        self.sections.clear();
        for category in [
            Category::App,
            Category::Prompt,
            Category::Extension,
            Category::Skill,
        ] {
            let hits = self
                .matches
                .iter()
                .filter(|&&i| self.items[i].entry.category == category);
            let count = hits.clone().count();
            if count == 0 {
                continue;
            }
            self.sections.push(Row::Heading(category, count));
            if category != Category::Skill || self.expanded || !q.is_empty() {
                self.sections.extend(hits.map(|&i| Row::Command(i)));
            }
        }
        self.offsets.clear();
        self.offsets.push(0.);
        let mut y = 0.;
        for row in &self.sections {
            y += match row {
                Row::Heading(Category::Skill, _) => 44.,
                Row::Heading(..) => 32.,
                Row::Command(i)
                    if self.items[*i]
                        .entry
                        .description
                        .as_deref()
                        .unwrap_or("")
                        .is_empty() =>
                {
                    48.
                }
                Row::Command(_) => 66.,
            };
            self.offsets.push(y);
        }
    }
    pub fn inline(&mut self, ui: &mut egui::Ui, query: &str, zh: bool) -> Option<String> {
        self.filter(query);
        let mut pick = None;
        let max_height = (ui.ctx().content_rect().height() * 0.23).clamp(44., 248.);
        egui::ScrollArea::vertical()
            .id_salt("inline-commands")
            .max_height(max_height)
            .auto_shrink([false, true])
            .show_rows(ui, 48., self.matches.len().min(40), |ui, visible| {
                for i in &self.matches[visible] {
                    let item = &self.items[*i].entry;
                    if appearance::row(
                        ui,
                        &item.name,
                        "",
                        true,
                        Some(item.category.label(zh)),
                        None,
                    )
                    .clicked()
                    {
                        pick = Some(item.name.clone());
                    }
                }
            });
        pick
    }
    pub fn screen(&mut self, ui: &mut egui::Ui, zh: bool, operator: bool) -> Option<Action> {
        let t = |en, cn| if zh { cn } else { en };
        let back = ui
            .horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let back = ui.add(egui::Button::new(t("Back", "返回")).frame(false));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.heading(t("Commands", "命令"));
                        if self.loading {
                            ui.spinner();
                        }
                    });
                    back.clicked()
                })
                .inner
            })
            .inner;
        if back || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Some(Action::Close);
        }
        ui.add_space(4.);
        ui.scope(|ui| {
            ui.visuals_mut().text_cursor.blink = false;
            let search = egui::TextEdit::singleline(&mut self.query)
                .hint_text(t("Search commands", "搜索命令"))
                .vertical_align(egui::Align::Center)
                .margin(egui::Margin::symmetric(12, 0))
                .desired_width(f32::INFINITY);
            ui.add_sized([ui.available_width(), 44.], search);
        });
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
            if ui.button(t("Retry", "重试")).clicked() {
                return Some(Action::Retry);
            }
        }
        let query = std::mem::take(&mut self.query);
        self.filter(&query);
        self.query = query;
        if self.sections.is_empty() && !self.loading {
            ui.weak(t("No matching commands", "没有匹配的命令"));
        }
        let mut pick = None;
        let mut toggle = false;
        egui::ScrollArea::vertical()
            .id_salt("command-browser")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let height = self.offsets.last().copied().unwrap_or(0.);
                let (area, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), height),
                    egui::Sense::hover(),
                );
                let first = self
                    .offsets
                    .partition_point(|&y| y <= viewport.top())
                    .saturating_sub(1);
                let last = self
                    .offsets
                    .partition_point(|&y| y < viewport.bottom())
                    .min(self.sections.len());
                for n in first..last {
                    let rect = egui::Rect::from_min_max(
                        area.min + egui::vec2(0., self.offsets[n]),
                        egui::pos2(area.right(), area.top() + self.offsets[n + 1]),
                    );
                    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(n).max_rect(rect));
                    let ui = &mut child;
                    match self.sections[n] {
                        Row::Heading(c, n) => {
                            ui.allocate_ui_with_layout(
                                rect.size(),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    if c == Category::Skill && self.query.trim().is_empty() {
                                        let arrow = if self.expanded { "▾" } else { "▸" };
                                        toggle |= ui
                                            .add(
                                                egui::Button::new(format!(
                                                    "{arrow}  {}  ·  {n}",
                                                    c.label(zh)
                                                ))
                                                .frame(false),
                                            )
                                            .clicked();
                                    } else {
                                        ui.label(
                                            RichText::new(c.label(zh))
                                                .strong()
                                                .small()
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                    }
                                },
                            );
                        }
                        Row::Command(i) => {
                            let item = &self.items[i].entry;
                            if appearance::row(
                                ui,
                                &item.name,
                                item.description.as_deref().unwrap_or(""),
                                operator,
                                None,
                                None,
                            )
                            .clicked()
                                && operator
                            {
                                pick = Some(Action::Pick(item.name.clone()));
                            }
                        }
                    }
                }
            });
        if toggle {
            self.expanded = !self.expanded;
            self.filter = None;
        }
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_cursors_preserve_the_rest_of_the_line_and_selected_text() {
        let mut v = "示例\n/re后续".to_owned();
        assert_eq!(edit(&mut v, 6..6, "/review", false), 11);
        assert_eq!(v, "示例\n/review 后续");
        assert_eq!(edit(&mut v, 10..10, "/model", true), 3);
        assert_eq!(v, "示例\n 后续");
        let mut v = "  调整一下".to_owned();
        assert_eq!(edit(&mut v, 2..4, "/brief", false), 7);
        assert_eq!(v, "/brief 调整一下");
        for s in ["x /r", "/x y", "see/a", "/a/b"] {
            let n = s.chars().count();
            assert_eq!(token(s, n..n), None);
        }
    }
    #[test]
    fn ranking_and_collapsed_skills_follow_the_original_picker() {
        let mut m = Menu::default();
        m.receive(Ok(serde_json::from_value(serde_json::json!({"commands":[{"name":"/notes","description":"PDF export","category":"extension"},{"name":"/skill:pdf","category":"skill"},{"name":"/pdf","category":"prompt"}]})).unwrap()),true,true);
        m.filter("/PDF");
        assert_eq!(
            m.matches
                .iter()
                .map(|i| m.items[*i].entry.name.as_str())
                .collect::<Vec<_>>(),
            ["/pdf", "/skill:pdf", "/notes"]
        );
        m.filter("");
        assert!(
            !m.sections.iter().any(
                |r| matches!(r,Row::Command(i) if m.items[*i].entry.category==Category::Skill)
            )
        );
        assert!(m.should_fetch(true));
        assert!(!m.should_fetch(true));
    }
}
