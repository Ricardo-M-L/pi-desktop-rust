//! Session-scoped workspace picker, preview and composer references.
mod preview;
use eframe::egui::{self, Align, Button, Color32, FontId, Rect, RichText, Sense, Ui, vec2};
pub(super) use preview::Target;
use preview::{Document, Preview};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

fn tr(zh: bool, en: &'static str, cn: &'static str) -> &'static str {
    if zh { cn } else { en }
}
fn size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.)
    } else {
        format!("{:.1} MB", n as f64 / 1048576.)
    }
}

#[derive(Deserialize)]
struct Row {
    name: String,
    path: String,
    dir: bool,
    size: Option<u64>,
}
#[derive(Deserialize)]
pub(super) struct Listing {
    entries: Vec<Row>,
    #[serde(default)]
    truncated: bool,
}
pub(super) enum Reply {
    List(Listing),
    Read(Document),
}
impl Reply {
    pub(super) fn parse(method: &str, v: Value) -> anyhow::Result<Self> {
        if method == "file.read" {
            Ok(Self::Read(Document::new(serde_json::from_value(v)?)))
        } else {
            Ok(Self::List(serde_json::from_value(v)?))
        }
    }
}
pub(super) enum Action {
    Load(&'static str, Value),
    Close,
    Insert(Vec<String>),
    Append(String),
}

pub(super) struct Browser {
    key: String,
    folder: String,
    query: String,
    picked: Vec<String>,
    cache: HashMap<String, Listing>,
    results: Option<Listing>,
    changed: Option<Instant>,
    pending: Option<(&'static str, Value)>,
    error: Option<String>,
    preview: Option<Preview>,
    direct: bool,
}
impl Browser {
    pub(super) fn new(key: &str, target: Option<Target>) -> Self {
        let direct = target.is_some();
        Self {
            key: key.into(),
            folder: ".".into(),
            query: String::new(),
            picked: Vec::new(),
            cache: HashMap::new(),
            results: None,
            changed: None,
            pending: None,
            error: None,
            preview: target.map(Preview::new),
            direct,
        }
    }
    pub(super) fn request(&mut self) -> Action {
        let (method, mut args) = if let Some(p) = &self.preview {
            ("file.read", json!({"path":p.path()}))
        } else if !self.query.trim().is_empty() {
            ("file.search", json!({"query":self.query.trim()}))
        } else {
            ("file.list", json!({"path":self.folder}))
        };
        args["sessionKey"] = self.key.clone().into();
        self.pending = Some((method, args.clone()));
        self.error = None;
        Action::Load(method, args)
    }
    pub(super) fn receive(&mut self, method: &str, args: &Value, value: Result<Reply, String>) {
        if !self
            .pending
            .as_ref()
            .is_some_and(|(m, r)| *m == method && r == args)
        {
            return;
        }
        self.pending = None;
        match value {
            Err(e) => self.error = Some(e),
            Ok(Reply::Read(doc)) => {
                if let Some(p) = &mut self.preview {
                    p.load(doc)
                }
            }
            Ok(Reply::List(v)) if method == "file.search" => self.results = Some(v),
            Ok(Reply::List(v)) => {
                self.cache.insert(self.folder.clone(), v);
            }
        }
    }
    fn switch(&mut self, path: String) -> Option<Action> {
        self.folder = path;
        self.query.clear();
        self.pending = None;
        self.results = None;
        self.changed = None;
        self.error = None;
        (!self.cache.contains_key(&self.folder)).then(|| self.request())
    }
    fn back(&mut self) -> Option<Action> {
        if let Some(p) = &mut self.preview {
            if p.cancel_selection() {
                return None;
            }
            self.preview = None;
            self.pending = None;
            self.error = None;
            if self.direct {
                return Some(Action::Close);
            }
            return None;
        }
        if !self.query.is_empty() {
            return self.switch(self.folder.clone());
        }
        if self.folder != "." {
            let up = self
                .folder
                .rsplit_once('/')
                .map_or(".", |(dir, _)| dir)
                .to_string();
            return self.switch(up);
        }
        Some(Action::Close)
    }
    pub(super) fn show(&mut self, ui: &mut Ui, operator: bool, zh: bool) -> Option<Action> {
        let key_back = ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut back = false;
        let mut reload = false;
        ui.horizontal(|ui| {
            back = ui
                .add(Button::new(tr(zh, "Back", "返回")).frame(false))
                .clicked();
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if let Some(p) = &self.preview {
                    if p.can_copy()
                        && ui
                            .add(Button::new(tr(zh, "Copy", "复制")).frame(false))
                            .clicked()
                    {
                        p.copy(ui)
                    }
                } else {
                    reload = ui
                        .add_enabled(
                            self.pending.is_none(),
                            Button::new(tr(zh, "Refresh", "刷新")).frame(false),
                        )
                        .clicked();
                }
            });
        });
        if key_back || back {
            return self.back();
        }
        if reload {
            return Some(self.request());
        }
        if let Some(p) = &mut self.preview {
            if let Some(err) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, err);
                return ui
                    .button(tr(zh, "Retry", "重试"))
                    .clicked()
                    .then(|| self.request());
            }
            return p.show(ui, operator, zh);
        }
        let title = if self.folder == "." {
            tr(zh, "Project files", "项目文件")
        } else {
            self.folder.rsplit('/').next().unwrap_or(&self.folder)
        };
        ui.add(egui::Label::new(RichText::new(title).size(22.).strong()).truncate());
        if self.folder.contains('/') {
            ui.add(egui::Label::new(RichText::new(&self.folder).small().weak()).truncate());
        }
        let response = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text(tr(zh, "Search project files", "搜索项目文件"))
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(10, 9)),
        );
        if response.changed() {
            self.results = None;
            self.pending = None;
            self.error = None;
            self.changed = Some(Instant::now());
        }
        if let Some(changed) = self.changed {
            if self.query.trim().is_empty() {
                self.changed = None;
                if !self.cache.contains_key(&self.folder) {
                    return Some(self.request());
                }
            } else if changed.elapsed() >= Duration::from_millis(180) {
                self.changed = None;
                return Some(self.request());
            } else {
                ui.ctx().request_repaint_after(
                    Duration::from_millis(180).saturating_sub(changed.elapsed()),
                );
            }
        }
        if operator && !self.picked.is_empty() {
            let mut insert = false;
            egui::TopBottomPanel::bottom("workspace-picks")
                .resizable(false)
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            insert = crate::appearance::message_action(
                                ui,
                                tr(zh, "Insert", "插入"),
                                true,
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "{} · {}",
                                        tr(zh, "Selected", "已选择"),
                                        self.picked.len()
                                    ))
                                    .small(),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
            if insert {
                return Some(Action::Insert(std::mem::take(&mut self.picked)));
            }
        }
        if let Some(err) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
            return None;
        }
        let searching = !self.query.trim().is_empty();
        let listing = if searching {
            self.results.as_ref()
        } else {
            self.cache.get(&self.folder)
        };
        let Some(listing) = listing else {
            ui.spinner();
            return None;
        };
        if listing.entries.is_empty() {
            ui.weak(if searching {
                tr(zh, "No matching files", "没有匹配文件")
            } else {
                tr(zh, "Empty folder", "空文件夹")
            });
            return None;
        }
        let mut pick = None;
        ui.set_clip_rect(ui.clip_rect().intersect(ui.available_rect_before_wrap()));
        egui::ScrollArea::vertical()
            .id_salt(("workspace-folder", &self.folder, &self.query))
            .show_rows(
                ui,
                48.,
                listing.entries.len() + usize::from(listing.truncated),
                |ui, range| {
                    for i in range {
                        let Some(row) = listing.entries.get(i) else {
                            ui.weak(tr(
                                zh,
                                "More entries are available. Use search to narrow the list.",
                                "目录较大，可通过搜索查找其余条目。",
                            ));
                            continue;
                        };
                        if let Some(action) = entry(
                            ui,
                            row,
                            self.picked.contains(&row.path),
                            searching,
                            operator,
                            zh,
                        ) {
                            pick = Some((row.path.clone(), action))
                        }
                    }
                },
            );
        if let Some((path, action)) = pick {
            match action {
                Pick::Open => return self.switch(path),
                Pick::Preview => {
                    self.preview = Some(Preview::new(Target::file(path)));
                    return Some(self.request());
                }
                Pick::Toggle => {
                    if let Some(i) = self.picked.iter().position(|x| x == &path) {
                        self.picked.remove(i);
                    } else {
                        self.picked.push(path);
                    }
                }
            }
        }
        None
    }
}
enum Pick {
    Open,
    Toggle,
    Preview,
}
fn entry(
    ui: &mut Ui,
    item: &Row,
    selected: bool,
    search: bool,
    operator: bool,
    zh: bool,
) -> Option<Pick> {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.), Sense::hover());
    let action_width = if item.dir || !operator { 0. } else { 48. };
    let main = Rect::from_min_max(r.min, egui::pos2(r.right() - action_width, r.bottom()));
    let row = ui.interact(main, ui.id().with(("file", &item.path)), Sense::click());
    row.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &item.path));
    let p = ui.painter_at(r);
    let accent = ui.visuals().hyperlink_color;
    if selected {
        p.rect_filled(r, 5., accent.gamma_multiply(0.12));
    }
    let center = r.left_center() + vec2(15., 0.);
    let ink = if selected || item.dir {
        accent
    } else {
        ui.visuals().weak_text_color()
    };
    let stroke = egui::Stroke::new(1.4_f32, ink);
    let point = |x, y| center + vec2(x, y);
    if selected {
        p.circle_filled(center, 9., accent);
        p.add(egui::Shape::line(
            vec![point(-4., 0.), point(-1., 3.), point(5., -4.)],
            egui::Stroke::new(1.6_f32, ui.visuals().panel_fill),
        ));
    } else if item.dir {
        let outline = vec![
            point(-9., -5.),
            point(-7., -7.),
            point(-2., -7.),
            point(1., -4.),
            point(8., -4.),
            point(9., -3.),
            point(9., 6.),
            point(8., 7.),
            point(-8., 7.),
            point(-9., 6.),
        ];
        p.add(egui::Shape::closed_line(outline, stroke));
        p.line_segment([point(-8., -2.), point(8., -2.)], stroke);
    } else {
        p.add(egui::Shape::closed_line(
            vec![
                point(-6., -8.),
                point(2., -8.),
                point(7., -3.),
                point(7., 8.),
                point(-6., 8.),
            ],
            stroke,
        ));
        p.add(egui::Shape::line(
            vec![point(2., -7.), point(2., -3.), point(6., -3.)],
            stroke,
        ));
        p.line_segment([point(-3., 2.), point(3., 2.)], stroke);
    }
    let x = r.left() + 35.;
    let width = (main.right() - x - 6.).max(0.);
    let meta = if search {
        item.path.clone()
    } else if let Some(n) = item.size {
        size(n)
    } else {
        String::new()
    };
    let paint = |label: &str, font: FontId, color: Color32, y: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(label.into(), font, color);
        job.wrap.max_rows = 1;
        job.wrap.max_width = width;
        let g = p.layout_job(job);
        p.galley(egui::pos2(x, y - g.size().y / 2.), g, color);
    };
    paint(
        &item.name,
        FontId::proportional(15.),
        ui.visuals().text_color(),
        r.center().y - if meta.is_empty() { 0. } else { 8. },
    );
    if !meta.is_empty() {
        paint(
            &meta,
            FontId::proportional(12.),
            ui.visuals().weak_text_color(),
            r.center().y + 10.,
        );
    }
    p.hline(
        r.x_range(),
        r.bottom(),
        ui.visuals().widgets.noninteractive.bg_stroke,
    );
    if action_width > 0. {
        let end = Rect::from_min_max(egui::pos2(main.right(), r.top()), r.max);
        let open = ui.interact(end, ui.id().with(("preview", &item.path)), Sense::click());
        let text = tr(zh, "View", "预览");
        open.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("{text} {}", item.name),
            )
        });
        p.text(
            end.center(),
            egui::Align2::CENTER_CENTER,
            text,
            FontId::proportional(13.),
            accent,
        );
        if open.clicked() {
            return Some(Pick::Preview);
        }
    }
    if operator && row.secondary_clicked() {
        return Some(Pick::Toggle);
    }
    row.clicked().then(|| {
        if item.dir {
            Pick::Open
        } else if operator {
            Pick::Toggle
        } else {
            Pick::Preview
        }
    })
}

pub(super) fn mention(path: &str) -> String {
    let path = path.replace('\\', "/");
    if path.contains(char::is_whitespace) {
        format!("@\"{}\"", path.replace('"', "\\\""))
    } else {
        format!("@{path}")
    }
}
pub(super) fn insert_paths(draft: &mut String, cursor: usize, paths: &[String]) -> usize {
    if paths.is_empty() {
        return cursor;
    }
    let at = draft
        .char_indices()
        .nth(cursor)
        .map_or(draft.len(), |(n, _)| n);
    let mut addition = String::new();
    if draft[..at]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        addition.push(' ')
    }
    addition.push_str(
        &paths
            .iter()
            .map(|p| mention(p))
            .collect::<Vec<_>>()
            .join(" "),
    );
    if !draft[at..].starts_with(char::is_whitespace) {
        addition.push(' ')
    }
    let next = draft[..at].chars().count() + addition.chars().count();
    draft.insert_str(at, &addition);
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inserting_files_uses_the_unicode_cursor_and_quotes_paths_with_spaces() {
        let mut text = "看这里".to_string();
        let cursor = insert_paths(&mut text, 1, &["项目/a b.rs".into(), "src/lib.rs".into()]);
        assert_eq!(text, "看 @\"项目/a b.rs\" @src/lib.rs 这里");
        assert_eq!(text.chars().nth(cursor), Some('这'));
    }

    #[test]
    fn late_results_do_not_replace_the_active_folder_or_search() {
        let mut browser = Browser::new("chat", None);
        let Action::Load(root_method, root_args) = browser.request() else {
            panic!()
        };
        let Some(Action::Load(method, args)) = browser.switch("src".into()) else {
            panic!()
        };
        browser.receive(root_method, &root_args, Err("stale".into()));
        assert!(browser.error.is_none() && browser.pending.is_some());
        browser.receive(
            method,
            &args,
            Reply::parse(method, json!({"entries":[]})).map_err(|e| e.to_string()),
        );
        assert!(browser.cache.contains_key("src"));
        assert!(browser.pending.is_none());
    }
}
