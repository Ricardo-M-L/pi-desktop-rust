//! Full-screen working tree and per-turn review. Opening a file fetches its display lines.
use eframe::egui::{self, Align, Color32, FontId, Rect, RichText, Sense, Ui, vec2};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Deserialize)]
pub(crate) struct Diff {
    #[serde(rename = "isRepo")]
    repo: bool,
    #[serde(default)]
    branch: String,
    files: Vec<Entry>,
    file: Option<Patch>,
    message: Option<String>,
}
#[derive(Deserialize)]
struct Entry {
    path: String,
    add: u64,
    del: u64,
    status: String,
}
#[derive(Deserialize)]
struct Patch {
    path: String,
    lines: Vec<Line>,
    truncated: bool,
}
#[derive(Deserialize)]
struct Line {
    k: String,
    o: Option<u64>,
    n: Option<u64>,
    s: String,
}
pub(crate) struct Comment {
    path: String,
    from: usize,
    to: usize,
    label: String,
    quote: Vec<String>,
    text: String,
}
impl Comment {
    fn prompt(&self) -> String {
        let mut out = format!("- {}{}: {}", self.path, self.label, self.text.trim());
        for s in &self.quote {
            out.push_str("\n  > ");
            out.push_str(s)
        }
        out
    }
}
pub(crate) enum Action {
    Load(Value),
    Close,
    Insert(String),
    Commit,
}
pub(crate) struct Review {
    key: String,
    turn: Option<String>,
    scope: &'static str,
    path: Option<String>,
    direct: bool,
    files: Vec<Entry>,
    branch: String,
    message: Option<String>,
    cache: HashMap<String, (Patch, usize)>,
    waiting: bool,
    error: Option<String>,
    range: Option<(usize, usize)>,
    note: Option<String>,
}
fn tr(zh: bool, en: &'static str, cn: &'static str) -> &'static str {
    if zh { cn } else { en }
}
fn palette(ui: &Ui, added: bool) -> Color32 {
    match (ui.visuals().dark_mode, added) {
        (true, true) => Color32::from_rgb(105, 218, 156),
        (false, true) => Color32::from_rgb(21, 111, 67),
        (true, false) => Color32::from_rgb(255, 143, 146),
        (false, false) => Color32::from_rgb(165, 45, 52),
    }
}
impl Review {
    pub fn new(key: &str, turn: Option<&str>, path: Option<&str>, scope: &'static str) -> Self {
        Self {
            key: key.into(),
            turn: turn.map(str::to_owned),
            scope,
            path: path.map(str::to_owned),
            direct: path.is_some(),
            files: vec![],
            branch: String::new(),
            message: None,
            cache: HashMap::new(),
            waiting: true,
            error: None,
            range: None,
            note: None,
        }
    }
    pub fn request(&mut self) -> Value {
        self.waiting = true;
        self.error = None;
        let mut args = json!({"sessionKey":self.key,"scope":self.scope});
        if let Some(t) = &self.turn {
            args["turnId"] = t.clone().into()
        }
        if let Some(p) = &self.path {
            args["path"] = p.clone().into()
        }
        args
    }
    pub fn receive(&mut self, args: &Value, reply: Result<Diff, String>) {
        if args["sessionKey"] != self.key
            || args["scope"] != self.scope
            || args["turnId"].as_str() != self.turn.as_deref()
            || args["path"].as_str() != self.path.as_deref()
        {
            return;
        }
        self.waiting = false;
        match reply {
            Ok(mut result) => {
                self.message = if result.repo {
                    None
                } else {
                    Some(result.message.unwrap_or_default())
                };
                self.branch = result.branch;
                self.files = result.files;
                if let Some(file) = result.file.take() {
                    let width = file
                        .lines
                        .iter()
                        .map(|l| l.s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum())
                        .max()
                        .unwrap_or(0);
                    self.cache.insert(file.path.clone(), (file, width));
                }
            }
            Err(e) => self.error = Some(e),
        }
    }
    fn back(&mut self) -> Option<Action> {
        if self.range.take().is_some() {
            self.note = None;
            return None;
        }
        if !self.direct && self.path.take().is_some() {
            self.error = None;
            self.waiting = false;
            return None;
        }
        Some(Action::Close)
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        comments: &mut Vec<Comment>,
        operator: bool,
        zh: bool,
    ) -> Option<Action> {
        if !operator {
            self.range = None;
            self.note = None
        }
        if ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            return self.back();
        }
        let mut back = false;
        let mut refresh = false;
        ui.horizontal(|ui| {
            back = ui
                .add(egui::Button::new(tr(zh, "Back", "返回")).frame(false))
                .clicked();
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                refresh = ui
                    .add_enabled(
                        !self.waiting,
                        egui::Button::new(tr(zh, "Refresh", "刷新")).frame(false),
                    )
                    .clicked();
            });
        });
        if back {
            return self.back();
        }
        if refresh {
            self.cache.clear();
            self.range = None;
            self.note = None;
            return Some(Action::Load(self.request()));
        }
        let heading = self
            .path
            .as_deref()
            .and_then(|s| s.rsplit('/').next())
            .unwrap_or(tr(zh, "Review changes", "审查改动"));
        let sub = self.path.as_deref().map_or(self.branch.as_str(), |p| {
            p.rsplit_once('/').map_or("", |(d, _)| d)
        });
        let mut scope = self.scope;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if self.turn.is_some() && !self.direct {
                    ui.selectable_value(&mut scope, "git", "Git");
                    ui.selectable_value(&mut scope, "turn", tr(zh, "This turn", "本轮"));
                }
                ui.with_layout(egui::Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.add(egui::Label::new(RichText::new(heading).size(21.).strong()).truncate());
                    if !sub.is_empty() {
                        ui.add(egui::Label::new(RichText::new(sub).small().weak()).truncate());
                    }
                });
            });
        });
        if scope != self.scope {
            self.scope = scope;
            self.path = None;
            self.files.clear();
            self.branch.clear();
            self.cache.clear();
            self.range = None;
            self.note = None;
            return Some(Action::Load(self.request()));
        }
        ui.separator();
        if self.waiting {
            ui.spinner();
            return None;
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return None;
        }
        if self.message.is_some() {
            ui.weak(tr(zh, "Not a Git repository", "此目录不是 Git 仓库"));
            return None;
        }
        let mut action = None;
        if operator {
            let selected = self
                .path
                .as_deref()
                .and_then(|p| self.cache.get(p))
                .and_then(|(f, _)| {
                    let (from, to) = self.range?;
                    f.lines
                        .get(from.min(to)..=from.max(to))
                        .map(|lines| (from.min(to), from.max(to), lines))
                });
            if let Some((from, to, lines)) = selected {
                egui::TopBottomPanel::bottom("review-selection")
                    .resizable(false)
                    .show_inside(ui, |ui| {
                        let label = line_label(lines);
                        let selected = if label.is_empty() {
                            lines.iter().filter(|l| l.k != "gap").count().to_string()
                        } else {
                            label.trim_start_matches(':').to_owned()
                        };
                        ui.weak(format!(
                            "{} {}",
                            tr(zh, "Selected lines", "已选行"),
                            selected
                        ));
                        if let Some(note) = &mut self.note {
                            ui.add(
                                egui::TextEdit::multiline(note)
                                    .hint_text(tr(zh, "Review comment", "审查意见"))
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY),
                            );
                        }
                        ui.horizontal(|ui| {
                            if ui.button(tr(zh, "Cancel", "取消")).clicked() {
                                self.range = None;
                                self.note = None
                            } else if let Some(note) = &self.note {
                                if crate::appearance::message_action(
                                    ui,
                                    tr(zh, "Save comment", "保存意见"),
                                    !note.trim().is_empty(),
                                ) {
                                    comments.push(Comment {
                                        path: self.path.clone().unwrap(),
                                        from,
                                        to,
                                        label,
                                        quote: lines
                                            .iter()
                                            .filter(|l| l.k != "gap")
                                            .take(12)
                                            .map(|l| l.s.clone())
                                            .collect(),
                                        text: note.trim().into(),
                                    });
                                    self.range = None;
                                    self.note = None;
                                }
                            } else if ui.button(tr(zh, "Comment", "写意见")).clicked() {
                                self.note = Some(String::new())
                            }
                        });
                    });
            } else if !comments.is_empty() {
                egui::TopBottomPanel::bottom("review-comments")
                    .resizable(false)
                    .show_inside(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(format!(
                                "{} · {}",
                                tr(zh, "Comments", "审查意见"),
                                comments.len()
                            ));
                            if crate::appearance::message_action(
                                ui,
                                tr(zh, "Insert in message", "插入消息"),
                                true,
                            ) {
                                action = Some(Action::Insert(
                                    comments
                                        .iter()
                                        .map(Comment::prompt)
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                ));
                                comments.clear()
                            }
                        });
                    });
            } else if self.scope == "git" && self.path.is_none() && !self.files.is_empty() {
                egui::TopBottomPanel::bottom("review-commit")
                    .resizable(false)
                    .show_inside(ui, |ui| {
                        if ui.button(tr(zh, "Generate commit", "生成提交")).clicked() {
                            action = Some(Action::Commit)
                        }
                    });
            }
        }
        // A viewport shorter than one virtual row can still ask show_rows to paint it.
        // Reserve the fixed footer's physical space, including when the IME resizes it.
        ui.set_clip_rect(ui.clip_rect().intersect(ui.available_rect_before_wrap()));
        if let Some(path) = &self.path {
            if let Some((file, width)) = self.cache.get(path) {
                if file.lines.is_empty() {
                    let binary = self
                        .files
                        .iter()
                        .any(|f| f.path == *path && f.status == "binary");
                    ui.weak(if binary {
                        tr(zh, "Binary file", "二进制文件")
                    } else {
                        tr(zh, "No text changes", "没有可显示的文本改动")
                    });
                } else {
                    patch_view(
                        ui,
                        file,
                        *width,
                        &mut self.range,
                        comments,
                        operator && self.note.is_none(),
                        zh,
                    );
                }
            }
        } else if self.files.is_empty() {
            ui.weak(tr(zh, "No changes", "没有改动"));
        } else {
            let mut picked = None;
            egui::ScrollArea::vertical()
                .id_salt(("review-files", self.scope))
                .show_rows(ui, 52., self.files.len(), |ui, range| {
                    for f in &self.files[range] {
                        if file_row(
                            ui,
                            f,
                            comments.iter().filter(|c| c.path == f.path).count(),
                            zh,
                        ) {
                            picked = Some(f.path.clone());
                        }
                    }
                });
            if let Some(path) = picked {
                self.path = Some(path.clone());
                self.range = None;
                if !self.cache.contains_key(&path) {
                    return Some(Action::Load(self.request()));
                }
            }
        }
        action
    }
}
fn file_row(ui: &mut Ui, file: &Entry, comments: usize, zh: bool) -> bool {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::click());
    let (mark, status, ink) = match file.status.as_str() {
        "added" => ("A", tr(zh, "Added", "新增"), palette(ui, true)),
        "deleted" => ("D", tr(zh, "Deleted", "删除"), palette(ui, false)),
        "renamed" => (
            "R",
            tr(zh, "Renamed", "重命名"),
            ui.visuals().hyperlink_color,
        ),
        "binary" => (
            "B",
            tr(zh, "Binary", "二进制"),
            ui.visuals().weak_text_color(),
        ),
        _ => (
            "M",
            tr(zh, "Modified", "修改"),
            ui.visuals().hyperlink_color,
        ),
    };
    let painter = ui.painter_at(r);
    if response.hovered() || response.has_focus() {
        painter.rect_filled(r, 5., ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let badge = Rect::from_center_size(r.left_center() + vec2(14., 0.), vec2(25., 25.));
    painter.rect_filled(badge, 5., ink.gamma_multiply(0.12));
    painter.text(
        badge.center(),
        egui::Align2::CENTER_CENTER,
        mark,
        FontId::monospace(13.),
        ink,
    );
    let mut right = r.right() - 3.;
    for (count, sign, added) in [(file.del, "−", false), (file.add, "+", true)] {
        if count > 0 {
            let box_ = painter.text(
                egui::pos2(right, r.center().y),
                egui::Align2::RIGHT_CENTER,
                format!("{sign}{count}"),
                FontId::monospace(13.),
                palette(ui, added),
            );
            right = box_.left() - 6.;
        }
    }
    let (dir, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
    let mut meta = if dir.is_empty() {
        status.to_owned()
    } else {
        dir.to_owned()
    };
    if comments > 0 {
        meta.push_str(&format!("  ·  {} {comments}", tr(zh, "Comments", "批注")));
    }
    let x = badge.right() + 10.;
    let width = (right - x).max(0.);
    for (text, size, y, color) in [
        (name, 15., r.center().y - 10., ui.visuals().text_color()),
        (
            &meta,
            12.,
            r.center().y + 10.,
            ui.visuals().weak_text_color(),
        ),
    ] {
        let font = FontId::proportional(size);
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap.max_rows = 1;
        job.wrap.max_width = width;
        let galley = painter.layout_job(job);
        painter.galley(egui::pos2(x, y - galley.size().y * 0.5), galley, color);
    }
    painter.hline(
        r.x_range(),
        r.bottom(),
        ui.visuals().widgets.noninteractive.bg_stroke,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &file.path));
    response.clicked()
}

fn line_label(lines: &[Line]) -> String {
    let mut nums = lines.iter().filter_map(|l| l.n.or(l.o));
    let Some(a) = nums.next() else {
        return String::new();
    };
    match nums.next_back() {
        Some(b) if b != a => format!(":{a}-{b}"),
        _ => format!(":{a}"),
    }
}
fn patch_view(
    ui: &mut Ui,
    file: &Patch,
    width: usize,
    range: &mut Option<(usize, usize)>,
    comments: &mut Vec<Comment>,
    can_select: bool,
    zh: bool,
) {
    let available = ui.available_width();
    let h = 26.;
    let mut notes: Vec<_> = comments
        .iter()
        .enumerate()
        .filter(|(_, c)| c.path == file.path && c.to < file.lines.len())
        .map(|(idx, c)| (c.to, idx))
        .collect();
    notes.sort_by_key(|&(end, _)| end);
    // Convert each note's last source row to its position in the interleaved viewport.
    for (offset, (row, _)) in notes.iter_mut().enumerate() {
        *row += offset + 1;
    }
    let count = file.lines.len() + notes.len();
    let mut remove = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::both()
            .id_salt(("patch", &file.path))
            .auto_shrink([false, true])
            .show_viewport(ui, |ui, viewport| {
                let rows = count + usize::from(file.truncated);
                let w = available.max(91. + width as f32 * 7.7);
                let (body, response) =
                    ui.allocate_exact_size(vec2(w, h * rows as f32), Sense::click());
                let touched = response
                    .interact_pointer_pos()
                    .map(|p| ((p.y - body.top()) / h).floor() as usize);
                let start = (viewport.top() / h).floor().max(0.) as usize;
                let end = (viewport.bottom() / h).ceil() as usize;
                for row in start..end.min(rows) {
                    let r = Rect::from_min_size(body.min + vec2(0., row as f32 * h), vec2(w, h));
                    if row == count {
                        ui.painter().text(
                            r.left_center() + vec2(5., 0.),
                            egui::Align2::LEFT_CENTER,
                            tr(zh, "Diff truncated", "差异已截断"),
                            FontId::proportional(12.),
                            ui.visuals().weak_text_color(),
                        );
                        continue;
                    }
                    let before = notes.partition_point(|&(r, _)| r < row);
                    if let Some(&(_, idx)) = notes.get(before).filter(|&&(r, _)| r == row) {
                        let c = &comments[idx];
                        let r = Rect::from_min_size(r.min, vec2(available, h));
                        let p = ui.painter();
                        p.rect_filled(r, 3., ui.visuals().hyperlink_color.gamma_multiply(0.09));
                        let close = Rect::from_min_max(egui::pos2(r.right() - 44., r.top()), r.max);
                        let clip = Rect::from_min_max(r.min, egui::pos2(close.left(), r.bottom()));
                        p.with_clip_rect(clip.intersect(ui.clip_rect())).text(
                            r.left_center() + vec2(8., 0.),
                            egui::Align2::LEFT_CENTER,
                            format!(
                                "{}{}  ·  {}",
                                tr(zh, "Comment", "意见"),
                                c.label,
                                c.text.lines().next().unwrap_or_default()
                            ),
                            FontId::proportional(13.),
                            ui.visuals().text_color(),
                        );
                        if can_select {
                            let response = ui.interact(
                                close,
                                ui.id().with(("remove-note", idx)),
                                Sense::click(),
                            );
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    tr(zh, "Remove comment", "删除意见"),
                                )
                            });
                            p.text(
                                close.center(),
                                egui::Align2::CENTER_CENTER,
                                "×",
                                FontId::proportional(17.),
                                ui.visuals().weak_text_color(),
                            );
                            if response.clicked() {
                                remove = Some(idx);
                            }
                        }
                        continue;
                    }
                    let i = row - before;
                    let l = &file.lines[i];
                    let selected = range.is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&i));
                    let accent = match l.k.as_str() {
                        "add" => Some(palette(ui, true)),
                        "del" => Some(palette(ui, false)),
                        _ => None,
                    };
                    if selected {
                        ui.painter()
                            .rect_filled(r, 0., ui.visuals().selection.bg_fill);
                    } else if let Some(c) = accent {
                        ui.painter().rect_filled(r, 0., c.gamma_multiply(0.12));
                    }
                    let painter = ui.painter();
                    if notes
                        .iter()
                        .any(|&(_, idx)| (comments[idx].from..=comments[idx].to).contains(&i))
                    {
                        painter.rect_filled(
                            Rect::from_min_size(r.min, vec2(3., r.height())),
                            1.,
                            ui.visuals().hyperlink_color,
                        );
                    }
                    let ink = ui.visuals().text_color();
                    let muted = ui.visuals().weak_text_color();
                    let font = FontId::monospace(12.);
                    for (n, x) in [(l.o, 28.), (l.n, 56.)] {
                        if let Some(n) = n {
                            painter.text(
                                r.left_center() + vec2(x, 0.),
                                egui::Align2::RIGHT_CENTER,
                                n,
                                font.clone(),
                                muted,
                            );
                        }
                    }
                    let (mark, color) = match l.k.as_str() {
                        "add" => ("+", accent.unwrap()),
                        "del" => ("−", accent.unwrap()),
                        "gap" => ("⋯", muted),
                        _ => ("", muted),
                    };
                    painter.text(
                        r.left_center() + vec2(63., 0.),
                        egui::Align2::LEFT_CENTER,
                        mark,
                        font.clone(),
                        color,
                    );
                    painter.text(
                        r.left_center() + vec2(79., 0.),
                        egui::Align2::LEFT_CENTER,
                        &l.s,
                        font,
                        ink,
                    );
                    if can_select && touched == Some(row) && l.k != "gap" {
                        if response.secondary_clicked() {
                            *range = Some((i, i))
                        } else if response.clicked()
                            && let Some((_, to)) = range
                        {
                            *to = i
                        }
                    }
                }
            });
    });
    if let Some(idx) = remove {
        comments.remove(idx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_workspace_response_cannot_replace_a_turn_or_another_sessions_patch() {
        let mut view = Review::new("shared", Some("t-8"), Some("src/lib.rs"), "turn");
        let current = view.request();
        let result = || {
            serde_json::from_value(json!({"isRepo":true,"files":[],
            "file":{"path":"src/lib.rs","lines":[{"k":"add","n":1,"s":"新文件"}],"truncated":false}})).unwrap()
        };
        for (k, v) in [
            ("sessionKey", "other"),
            ("scope", "git"),
            ("turnId", "t-7"),
            ("path", "gone"),
        ] {
            let mut stale = current.clone();
            stale[k] = v.into();
            view.receive(&stale, Ok(result()));
            assert!(view.waiting && view.cache.is_empty());
        }
        view.receive(&current, Ok(result()));
        assert!(!view.waiting);
        assert_eq!(view.cache["src/lib.rs"].1, 6);
    }

    #[test]
    fn numbered_and_unnumbered_ranges_preserve_prompt_format() {
        let lines: Vec<Line> = serde_json::from_value(json!([
            {"k":"del","o":70,"s":"before"},
            {"k":"gap","s":""},
            {"k":"add","n":72,"s":"after"}
        ]))
        .unwrap();
        assert_eq!(line_label(&lines), ":70-72");
        assert_eq!(line_label(&lines[0..1]), ":70");
        assert_eq!(line_label(&lines[1..2]), "");
        let note = Comment {
            path: "src/lib.rs".into(),
            from: 0,
            to: 2,
            label: line_label(&lines),
            quote: vec!["before".into(), "after".into()],
            text: "  Rename it  ".into(),
        };
        assert_eq!(
            note.prompt(),
            "- src/lib.rs:70-72: Rename it\n  > before\n  > after"
        );
    }
}
