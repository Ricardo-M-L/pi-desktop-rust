use super::{Action, mention, size, tr};
use eframe::egui::{self, Align2, FontId, Rect, RichText, Sense, Ui, vec2};
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};
use unicode_width::UnicodeWidthChar;

pub(crate) struct Target {
    path: String,
    start: Option<usize>,
    end: Option<usize>,
}
impl Target {
    pub(crate) fn file(path: String) -> Self {
        Self {
            path,
            start: None,
            end: None,
        }
    }
    pub(crate) fn link(raw: &str, project: &str) -> Option<Self> {
        static LINES: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i-u)#L(\d+)(?:C\d+)?(?:-L?(\d+)(?:C\d+)?)?$|:(\d+)(?::\d+)?(?:-(\d+)(?::\d+)?)?$|\((\d+)(?:,\d+)?(?:-(\d+)(?:,\d+)?)?\)$").unwrap()
        });
        let raw = raw.trim().trim_matches(['\'', '"', '`']);
        if raw.is_empty() || raw.len() > 1600 || raw.contains(char::is_whitespace) {
            return None;
        }
        let mut text = raw.replace('\\', "/");
        if text
            .get(..7)
            .is_some_and(|s| s.eq_ignore_ascii_case("file://"))
        {
            text.drain(..7);
            if text.starts_with('/') && text.as_bytes().get(2) == Some(&b':') {
                text.remove(0);
            }
        }
        if text.contains("://") || text.starts_with("www.") || text.starts_with(['@', '-']) {
            return None;
        }
        let mut start = None;
        let mut end = None;
        if let Some(c) = LINES.captures(&text) {
            let n = c.get(0)?.start();
            let group = [1, 3, 5].into_iter().find(|&i| c.get(i).is_some())?;
            start = c
                .get(group)?
                .as_str()
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0);
            end = c
                .get(group + 1)
                .and_then(|m| m.as_str().parse().ok())
                .filter(|n| start.is_some_and(|s| *n >= s));
            text.truncate(n);
        }
        let project = project.replace('\\', "/");
        let prefix = project.trim_end_matches('/');
        if !prefix.is_empty()
            && text
                .get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            && text.as_bytes().get(prefix.len()) == Some(&b'/')
        {
            text.drain(..prefix.len() + 1);
        }
        let path = text.strip_prefix("./").unwrap_or(&text);
        if path.is_empty()
            || path.contains("..")
            || path.contains(['#', ':'])
            || path.starts_with('/')
        {
            return None;
        }
        let name = path.rsplit('/').next()?;
        let ext = name
            .rsplit_once('.')
            .map(|(_, x)| x.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(
            ext.as_str(),
            "kt" | "kts"
                | "java"
                | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "json"
                | "jsonc"
                | "md"
                | "mdx"
                | "py"
                | "rs"
                | "go"
                | "c"
                | "cc"
                | "cpp"
                | "h"
                | "hpp"
                | "cs"
                | "swift"
                | "rb"
                | "php"
                | "lua"
                | "zig"
                | "sh"
                | "bash"
                | "zsh"
                | "ps1"
                | "bat"
                | "yaml"
                | "yml"
                | "toml"
                | "xml"
                | "html"
                | "htm"
                | "css"
                | "scss"
                | "sql"
                | "graphql"
                | "gql"
                | "proto"
                | "gradle"
                | "properties"
                | "txt"
                | "vue"
                | "svelte"
        ) && !matches!(name, "Dockerfile" | "Makefile")
        {
            return None;
        }
        if let Some((first, _)) = path.split_once('/')
            && first.rsplit_once('.').is_some_and(|(_, x)| {
                matches!(x, "com" | "org" | "net" | "io" | "dev" | "gg" | "ai" | "uk")
            })
        {
            return None;
        }
        Some(Self {
            path: path.into(),
            start,
            end,
        })
    }
}

#[derive(Deserialize)]
pub(super) struct Text {
    path: String,
    content: String,
    size: u64,
    truncated: bool,
    #[serde(default)]
    binary: bool,
}
const STRIDE: usize = 64;
pub(crate) struct Document {
    text: Text,
    blocks: Vec<usize>,
    columns: usize,
    count: usize,
    // Only long lines need a horizontal index. The common case stores no checkpoints.
    wide: HashMap<usize, Vec<(usize, usize)>>,
}
fn logical_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    std::iter::from_fn(move || {
        let tail = text.get(start..)?;
        let here = start;
        if let Some(n) = tail.find(['\n', '\r']) {
            start += n + 1 + usize::from(tail[n..].starts_with("\r\n"));
            Some((here, &tail[..n]))
        } else {
            start = text.len() + 1;
            Some((here, tail))
        }
    })
}
fn width(c: char, col: usize) -> usize {
    if c == '\t' {
        4 - col % 4
    } else {
        c.width().unwrap_or(0)
    }
}
impl Document {
    pub(super) fn new(text: Text) -> Self {
        let mut blocks = Vec::new();
        let mut columns = 0;
        let mut count = 0;
        let mut wide = HashMap::new();
        for (i, (start, line)) in logical_lines(&text.content).enumerate() {
            if i % STRIDE == 0 {
                blocks.push(start)
            }
            let mut col = 0;
            let mut next = 256;
            for (byte, c) in line.char_indices() {
                if col >= next {
                    wide.entry(i).or_insert_with(Vec::new).push((col, byte));
                    next = col + 256
                }
                col += width(c, col);
            }
            columns = columns.max(col);
            count = i + 1;
        }
        Self {
            text,
            blocks,
            columns,
            count,
            wide,
        }
    }
    fn lines(&self, start: usize) -> impl Iterator<Item = &str> {
        let block = self.blocks[start / STRIDE];
        logical_lines(&self.text.content[block..])
            .skip(start % STRIDE)
            .map(|(_, line)| line)
    }
    fn visible<'a>(
        &self,
        row: usize,
        line: &'a str,
        left: usize,
        right: usize,
    ) -> (usize, std::borrow::Cow<'a, str>) {
        if left == 0 && line.len() <= right && !line.contains('\t') {
            return (0, std::borrow::Cow::Borrowed(line));
        }
        let (mut col, mut byte) = self
            .wide
            .get(&row)
            .and_then(|v| {
                v.partition_point(|x| x.0 <= left)
                    .checked_sub(1)
                    .map(|i| v[i])
            })
            .unwrap_or((0, 0));
        for c in line[byte..].chars() {
            let w = width(c, col);
            if col + w > left {
                break;
            }
            byte += c.len_utf8();
            col += w;
        }
        let start = col;
        let mut end = byte;
        for c in line[byte..].chars() {
            if col > right {
                break;
            }
            col += width(c, col);
            end += c.len_utf8();
        }
        let raw = &line[byte..end];
        let s = if raw.contains('\t') {
            let mut s = String::new();
            let mut col = start;
            for c in raw.chars() {
                let w = width(c, col);
                if c == '\t' {
                    s.extend(std::iter::repeat_n(' ', w))
                } else {
                    s.push(c)
                }
                col += w;
            }
            s.into()
        } else {
            raw.into()
        };
        (start, s)
    }
}

pub(super) struct Preview {
    target: Target,
    doc: Option<Document>,
    sel: Option<(usize, usize)>,
    comment: Option<String>,
    jump: Option<usize>,
}
impl Preview {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            doc: None,
            sel: None,
            comment: None,
            jump: None,
        }
    }
    pub fn path(&self) -> &str {
        &self.target.path
    }
    pub fn load(&mut self, doc: Document) {
        if doc.text.path != self.target.path {
            return;
        }
        if let Some(start) = self.target.start {
            let a = start.saturating_sub(1).min(doc.count - 1);
            let b = self
                .target
                .end
                .unwrap_or(start)
                .saturating_sub(1)
                .clamp(a, doc.count - 1);
            self.jump = Some(a.saturating_sub(4));
            self.sel = Some((a, b))
        }
        self.doc = Some(doc)
    }
    pub fn cancel_selection(&mut self) -> bool {
        self.comment.take().is_some() || (self.target.start.is_none() && self.sel.take().is_some())
    }
    pub fn can_copy(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|d| !d.text.content.is_empty() && !d.text.binary)
    }
    pub fn copy(&self, ui: &Ui) {
        if let Some(doc) = &self.doc {
            ui.ctx().copy_text(doc.text.content.clone())
        }
    }
    pub fn show(&mut self, ui: &mut Ui, operator: bool, zh: bool) -> Option<Action> {
        let (dir, name) = self
            .target
            .path
            .rsplit_once('/')
            .unwrap_or(("", &self.target.path));
        ui.add(egui::Label::new(RichText::new(name).strong().size(21.)).truncate());
        let Some(doc) = &self.doc else {
            ui.spinner();
            return None;
        };
        let meta = match (dir.is_empty(), doc.text.binary) {
            (true, false) => size(doc.text.size),
            (false, false) => format!("{dir}  ·  {}", size(doc.text.size)),
            _ => dir.into(),
        };
        if !meta.is_empty() {
            ui.add(egui::Label::new(RichText::new(meta).small().weak()).truncate());
        }
        ui.separator();
        if doc.text.binary {
            ui.weak(tr(zh, "Binary file", "二进制文件"));
            return None;
        }
        if !operator {
            self.comment = None;
        }
        let mut action = None;
        if operator && let Some((a, b)) = self.sel {
            let (lo, hi) = (a.min(b), a.max(b));
            let label = if lo == hi {
                (lo + 1).to_string()
            } else {
                format!("{}-{}", lo + 1, hi + 1)
            };
            egui::TopBottomPanel::bottom("file-selection")
                .resizable(false)
                .show_inside(ui, |ui| {
                    ui.weak(if zh {
                        format!("第 {label} 行")
                    } else {
                        format!("Lines {label}")
                    });
                    if let Some(s) = &mut self.comment {
                        ui.add(
                            egui::TextEdit::multiline(s)
                                .hint_text(tr(zh, "What should change?", "写下修改意见"))
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr(zh, "Cancel", "取消")).clicked() {
                            if self.comment.take().is_none() {
                                self.sel = None;
                            }
                        } else if let Some(s) = &self.comment {
                            if crate::appearance::message_action(
                                ui,
                                tr(zh, "Insert", "插入"),
                                !s.trim().is_empty(),
                            ) {
                                let mut text = format!("- {}:{label}: {}", doc.text.path, s.trim());
                                for line in doc.lines(lo).take((hi - lo + 1).min(12)) {
                                    text.push_str("\n  > ");
                                    text.push_str(line)
                                }
                                action = Some(Action::Append(text));
                            }
                        } else {
                            if ui.button(tr(zh, "Cite", "引用")).clicked() {
                                let suffix = if lo == hi {
                                    format!("#L{}", lo + 1)
                                } else {
                                    format!("#L{}-L{}", lo + 1, hi + 1)
                                };
                                action = Some(Action::Append(format!(
                                    "{}{suffix}",
                                    mention(&doc.text.path)
                                )));
                            }
                            if ui.button(tr(zh, "Comment", "批注")).clicked() {
                                self.comment = Some(String::new())
                            }
                        }
                    });
                });
        }
        let viewport = ui.available_rect_before_wrap();
        ui.set_clip_rect(ui.clip_rect().intersect(viewport));
        let height = 23.;
        let font = FontId::monospace(12.);
        let cell = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let gutter = 16. + (doc.count.to_string().len() as f32) * cell;
        let mut scroll = egui::ScrollArea::both()
            .auto_shrink([false, true])
            .id_salt(("source", &self.target.path));
        if let Some(jump) = self.jump.take() {
            scroll = scroll.vertical_scroll_offset(height * jump as f32)
        }
        let lang = self.target.path.rsplit_once('.').map_or("", |(_, e)| e);
        let theme = (!lang.is_empty() && !lang.eq_ignore_ascii_case("txt"))
            .then(|| egui_extras::syntax_highlighting::CodeTheme::from_style(ui.style()));
        scroll.show_viewport(ui, |ui, view| {
            let n = doc.count;
            let (body, resp) = ui.allocate_exact_size(
                vec2(
                    viewport
                        .width()
                        .max(gutter + cell * doc.columns as f32 + 12.),
                    height * (n + usize::from(doc.text.truncated)) as f32,
                ),
                Sense::click(),
            );
            let start = (view.min.y / height).floor().max(0.) as usize;
            if start >= n && !doc.text.truncated {
                return;
            }
            let end = ((view.max.y / height).ceil() as usize).min(n);
            let touched = resp
                .interact_pointer_pos()
                .map(|p| ((p.y - body.top()) / height) as usize);
            if operator
                && self.comment.is_none()
                && let Some(i) = touched.filter(|&i| i < n)
            {
                if resp.secondary_clicked() {
                    self.sel = Some((i, i))
                } else if resp.clicked()
                    && let Some((_, to)) = &mut self.sel
                {
                    *to = i
                }
            }
            let p = ui.painter();
            let fixed_x = body.left() + view.left();
            p.rect_filled(
                Rect::from_min_max(
                    egui::pos2(fixed_x, body.top()),
                    egui::pos2(fixed_x + gutter - 3., body.bottom()),
                ),
                0.,
                ui.visuals().extreme_bg_color,
            );
            p.vline(
                fixed_x + gutter - 3.,
                body.y_range(),
                ui.visuals().widgets.noninteractive.bg_stroke,
            );
            let first_col = (view.min.x / cell).floor().max(0.) as usize;
            let last_col = (view.max.x / cell).ceil() as usize + 1;
            if start < end {
                if let Some((a, b)) = self.sel {
                    let first = start.max(a.min(b));
                    let after = end.min(a.max(b) + 1);
                    if first < after {
                        p.rect_filled(
                            Rect::from_min_size(
                                egui::pos2(body.left(), body.top() + first as f32 * height),
                                vec2(body.width(), (after - first) as f32 * height),
                            ),
                            0.,
                            ui.visuals().selection.bg_fill,
                        );
                    }
                }
                // Keep the gutter and source in separate batches. Alternating clips for
                // each row forces the renderer to switch scissor rectangles twice per line.
                for i in start..end {
                    p.text(
                        egui::pos2(
                            fixed_x + gutter - 8.,
                            body.top() + (i as f32 + 0.5) * height,
                        ),
                        Align2::RIGHT_CENTER,
                        i + 1,
                        font.clone(),
                        ui.visuals().weak_text_color(),
                    );
                }
                let source = p.with_clip_rect(Rect::from_min_max(
                    egui::pos2(fixed_x + gutter, body.top()),
                    body.max,
                ));
                let ink = ui.visuals().text_color();
                for (off, line) in doc.lines(start).take(end - start).enumerate() {
                    let i = start + off;
                    let y = body.top() + i as f32 * height;
                    let (col, text) = doc.visible(i, line, first_col, last_col);
                    let galley = if let Some(theme) = &theme {
                        let mut job = egui_extras::syntax_highlighting::highlight(
                            ui.ctx(),
                            ui.style(),
                            theme,
                            &text,
                            lang,
                        );
                        for section in &mut job.sections {
                            section.format.font_id = font.clone();
                        }
                        source.layout_job(job)
                    } else {
                        source.layout_no_wrap(text.into_owned(), font.clone(), ink)
                    };
                    source.galley(
                        egui::pos2(
                            body.left() + gutter + col as f32 * cell,
                            y + (height - galley.size().y) * 0.5,
                        ),
                        galley,
                        ink,
                    );
                }
            }
            if doc.text.truncated && end == n {
                p.text(
                    egui::pos2(fixed_x, body.top() + n as f32 * height),
                    Align2::LEFT_TOP,
                    tr(zh, "Preview truncated", "预览已截断"),
                    FontId::proportional(13.),
                    ui.visuals().weak_text_color(),
                );
            }
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_line_and_column_indices_preserve_text_and_tab_widths() {
        let prefix = "x\r\ny\r".repeat(35);
        let long = format!("{}\t中Z", "a".repeat(270));
        let doc = Document::new(Text {
            path: "x".into(),
            content: format!("{prefix}{long}\n"),
            size: 0,
            truncated: false,
            binary: false,
        });
        assert_eq!(doc.count, 72);
        assert_eq!(doc.lines(70).collect::<Vec<_>>(), [long.as_str(), ""]);
        let (col, part) = doc.visible(70, &long, 271, 274);
        assert_eq!((col, part.as_ref()), (270, "  中Z"));
    }
    #[test]
    fn references_open_local_files_at_the_requested_lines() {
        let target = Target::link("/project/src/ui.rs#L23-L28", "/project").unwrap();
        assert_eq!(
            (target.path.as_str(), target.start, target.end),
            ("src/ui.rs", Some(23), Some(28))
        );
        assert!(Target::link("https://example.org/ui.rs", "/project").is_none());
        assert!(Target::link("../other/ui.rs", "/project").is_none());
    }
}
