//! The public draft is plain text. In a focused TextEdit each attachment occupies one
//! character, so selection, backspace, undo and redo use the same editor as normal typing.
//! The temporary characters never enter a session, model request, or copied selection.
use crate::{conversation::Chat, files};
use eframe::egui::{self, Event, TextEdit, TextFormat, text::LayoutJob};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const START: u32 = 0xF0000;
const END: u32 = 0xFFFFD;
const LINE_PADDING: f32 = 4.;
const REMOVE_WIDTH: f32 = 16.;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Position {
    /// UTF-8 boundary in the ordinary text of the draft.
    at: usize,
    #[serde(flatten)]
    attachment: Attachment,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Attachment {
    path: PathBuf,
    #[serde(flatten)]
    line_ref: Option<LineRef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LineRef {
    line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end_line: Option<u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    snippet: String,
}

impl LineRef {
    fn suffix(&self) -> String {
        match self.end_line {
            Some(end) if end != self.line => format!(":{}-{end}", self.line),
            _ => format!(":{}", self.line),
        }
    }
}

impl Attachment {
    fn reference(&self, path: &Path) -> String {
        if let Some(line) = &self.line_ref {
            format!(
                "@{}{}",
                path.to_string_lossy().replace('\\', "/"),
                line.suffix()
            )
        } else {
            reference(path)
        }
    }

    fn line_name(&self) -> Option<String> {
        let line = self.line_ref.as_ref()?;
        let basename = self
            .path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy();
        Some(format!("{basename}{}", line.suffix()))
    }

    fn title(&self) -> String {
        let path = self.path.to_string_lossy();
        if let Some(line) = &self.line_ref {
            let mut title = format!("{path}{}", line.suffix());
            if !line.snippet.is_empty() {
                title.push('\n');
                title.push_str(&line.snippet);
            }
            title
        } else {
            path.into_owned()
        }
    }
}

#[derive(Debug)]
enum Atom {
    File(Attachment),
    Literal(char),
}

#[derive(Default)]
pub(crate) struct Inline {
    atoms: Vec<Atom>,
    active: Vec<(usize, char)>,
    plain: String,
    editor_text: String,
    dirty: bool,
    paste_checkpoint: bool,
    reset_undo: bool,
}

fn reserved(c: char) -> bool {
    (START..=END).contains(&(c as u32))
}
fn atom(atoms: &[Atom], c: char) -> Option<&Atom> {
    atoms.get((c as u32).checked_sub(START)? as usize)
}
fn allocate(atoms: &mut Vec<Atom>, value: Atom) -> Option<char> {
    let n = START.checked_add(u32::try_from(atoms.len()).ok()?)?;
    if n > END {
        return None;
    }
    atoms.push(value);
    char::from_u32(n)
}

fn encode_literals(atoms: &mut Vec<Atom>, text: &str) -> String {
    text.chars()
        .map(|c| {
            if !reserved(c) {
                return c;
            }
            if let Some(i) = atoms
                .iter()
                .position(|a| matches!(a, Atom::Literal(l) if *l == c))
            {
                return char::from_u32(START + i as u32).unwrap();
            }
            allocate(atoms, Atom::Literal(c)).unwrap_or(c)
        })
        .collect()
}

fn reference(path: &Path) -> String {
    if path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("pi-clipboard-"))
    {
        path.to_string_lossy().into_owned()
    } else {
        files::reference(path, None)
    }
}

fn expand(
    atoms: &[Atom],
    raw: &str,
    runtime: Option<&crate::wsl::Runtime>,
) -> anyhow::Result<String> {
    let mut out = String::new();
    let mut after_file = false;
    for c in raw.chars() {
        match atom(atoms, c) {
            Some(Atom::File(attachment)) => {
                if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                    out.push(' ');
                }
                let file = runtime
                    .map(|r| r.attachment_path(&attachment.path))
                    .transpose()?;
                out.push_str(&attachment.reference(file.as_deref().unwrap_or(&attachment.path)));
                after_file = true;
            }
            other => {
                let c = if let Some(Atom::Literal(l)) = other {
                    *l
                } else {
                    c
                };
                if after_file && !c.is_whitespace() {
                    out.push(' ');
                }
                out.push(c);
                after_file = false;
            }
        }
    }
    Ok(out)
}

impl Inline {
    /// Non-widget edits include queue recovery, rewind prefills and sidebar insertions.
    /// Keep markers in the unchanged prefix/suffix. A replaced range retains its files
    /// at the end of its replacement, matching the existing staged-file behavior.
    fn rebase(&mut self, draft: &str) {
        if self.atoms.is_empty() || self.plain == draft {
            return;
        }
        let prefix: usize = self
            .plain
            .chars()
            .zip(draft.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        let suffix: usize = self.plain[prefix..]
            .chars()
            .rev()
            .zip(draft[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        let old_end = self.plain.len() - suffix;
        let new_end = draft.len() - suffix;
        for (at, _) in &mut self.active {
            if *at >= old_end {
                *at = new_end + (*at - old_end);
            } else if *at > prefix {
                *at = new_end;
            }
        }
        self.dirty = true;
        self.plain.clear();
        self.plain.push_str(draft);
    }
    fn prepare(&mut self, draft: &str) {
        if !self.dirty && self.plain == draft {
            return;
        }
        self.rebase(draft);
        self.dirty = false;
        let mut out = std::mem::take(&mut self.editor_text);
        out.clear();
        let mut start = 0;
        for &(at, id) in &self.active {
            append_plain(&mut out, &mut self.atoms, &draft[start..at]);
            out.push(id);
            start = at;
        }
        append_plain(&mut out, &mut self.atoms, &draft[start..]);
        self.editor_text = out;
    }
    fn edited(&mut self, raw: &str, draft: &mut String, files: &mut Vec<PathBuf>) {
        draft.clear();
        let mut active_files = Vec::new();
        let mut positions = Vec::new();
        for c in raw.chars() {
            match atom(&self.atoms, c) {
                Some(Atom::File(path)) => {
                    positions.push((draft.len(), c));
                    active_files.push(path.path.clone());
                }
                Some(Atom::Literal(l)) => draft.push(*l),
                None => draft.push(c),
            }
        }
        files.splice(..self.active.len(), active_files);
        self.active = positions;
        self.plain.clone_from(draft);
    }
    pub(crate) fn editor_caret(&mut self, draft: &str, plain: usize) -> usize {
        self.rebase(draft);
        let byte = draft
            .char_indices()
            .nth(plain)
            .map_or(draft.len(), |(i, _)| i);
        plain + self.active.iter().take_while(|(at, _)| *at <= byte).count()
    }

    pub(crate) fn count(&self) -> usize {
        self.active.len()
    }
    pub(crate) fn line_chip(&self, index: usize) -> Option<(String, String)> {
        let (_, id) = self.active.get(index)?;
        let Atom::File(attachment) = atom(&self.atoms, *id)? else {
            return None;
        };
        Some((attachment.line_name()?, attachment.title()))
    }
    #[cfg(test)]
    pub(crate) fn payload(&mut self, draft: &str) -> String {
        self.worker_payload(draft, None)
            .expect("host references use their original paths")
    }
    pub(crate) fn worker_payload(
        &mut self,
        draft: &str,
        runtime: Option<&crate::wsl::Runtime>,
    ) -> anyhow::Result<String> {
        if self.active.is_empty() {
            return Ok(draft.trim().to_owned());
        }
        self.prepare(draft);
        Ok(expand(&self.atoms, &self.editor_text, runtime)?
            .trim()
            .to_owned())
    }
    pub(crate) fn positions(&mut self, draft: &str) -> Vec<Position> {
        self.rebase(draft);
        self.active
            .iter()
            .filter_map(|&(at, c)| match atom(&self.atoms, c) {
                Some(Atom::File(attachment)) => Some(Position {
                    at,
                    attachment: attachment.clone(),
                }),
                _ => None,
            })
            .collect()
    }
    pub(crate) fn take_for_fork(&mut self) -> Self {
        let source = std::mem::take(self);
        self.reset_undo = !source.atoms.is_empty() || source.reset_undo;
        source
    }
    pub(crate) fn reset(&mut self) {
        let reset_undo = self.reset_undo || !self.atoms.is_empty();
        *self = Self {
            reset_undo,
            ..Self::default()
        };
    }
    pub(crate) fn insert_events(
        &mut self,
        ctx: &egui::Context,
        pastes: Vec<(usize, Vec<PathBuf>, bool)>,
    ) {
        if pastes.is_empty() && self.atoms.is_empty() {
            return;
        }
        self.paste_checkpoint |= !pastes.is_empty();
        ctx.input_mut(|input| {
            for event in &mut input.events {
                if let Event::Text(s)
                | Event::Paste(s)
                | Event::Ime(egui::ImeEvent::Commit(s) | egui::ImeEvent::Preedit(s)) = event
                    && s.chars().any(reserved)
                {
                    *s = encode_literals(&mut self.atoms, s);
                }
            }
            for (index, paths, plain) in pastes {
                let mut insertion = String::new();
                for path in paths {
                    if let Some(c) = allocate(
                        &mut self.atoms,
                        Atom::File(Attachment {
                            path: path.clone(),
                            line_ref: None,
                        }),
                    ) {
                        insertion.push(c);
                    } else {
                        insertion.push_str(&reference(&path));
                    }
                }
                if plain && let Event::Paste(s) = &input.events[index] {
                    insertion.push_str(s);
                }
                input.events[index] = Event::Paste(insertion);
            }
        });
    }
}

fn append_plain(out: &mut String, atoms: &mut Vec<Atom>, text: &str) {
    if text.chars().any(reserved) {
        out.push_str(&encode_literals(atoms, text));
    } else {
        out.push_str(text);
    }
}

// Pasting a file is its own native undo operation, including when the next
// keystroke removes it before TextEdit's normal idle checkpoint is reached.
fn undo_checkpoint(state: &mut egui::text_edit::TextEditState, raw: &str) {
    if let Some(selection) = state.cursor.char_range() {
        let mut undoer = state.undoer();
        undoer.add_undo(&(selection, raw.to_owned()));
        state.set_undoer(undoer);
    }
}

fn layout(
    ui: &egui::Ui,
    buf: &dyn egui::TextBuffer,
    width: f32,
    atoms: &[Atom],
) -> Arc<egui::Galley> {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let normal = TextFormat::simple(
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    let chip = TextFormat {
        color: ui.visuals().hyperlink_color,
        background: ui.visuals().faint_bg_color,
        ..normal.clone()
    };
    let raw = buf.as_str();
    let mut start = 0;
    for (at, c) in raw.char_indices() {
        let Some(a) = atom(atoms, c) else { continue };
        job.append(&raw[start..at], 0., normal.clone());
        match a {
            Atom::File(attachment) if attachment.line_ref.is_some() => {
                // One invisible space reserves the measured width of the label while TextEdit
                // continues to see a single editable character for selections and undo.
                let mut format = normal.clone();
                let name = attachment.line_name().unwrap();
                let label = line_label(ui, name, &normal.font_id);
                ui.fonts_mut(|fonts| {
                    format.line_height = Some(fonts.row_height(&normal.font_id));
                    let space = fonts.glyph_width(&normal.font_id, ' ').max(1.);
                    format.font_id.size *= (label.size().x + LINE_PADDING + REMOVE_WIDTH) / space;
                });
                job.append(" ", 0., format);
            }
            Atom::File(_) => job.append("▣", 0., chip.clone()),
            Atom::Literal(l) => job.append(l.encode_utf8(&mut [0; 4]), 0., normal.clone()),
        }
        start = at + c.len_utf8();
    }
    job.append(&raw[start..], 0., normal);
    ui.fonts_mut(|f| f.layout_job(job))
}

fn line_label(ui: &egui::Ui, name: String, font: &egui::FontId) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(name, font.clone(), ui.visuals().hyperlink_color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(200.);
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

fn paint_line_refs(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    raw: &str,
    atoms: &[Atom],
) -> Option<char> {
    let mut remove = None;
    let painter = ui
        .painter()
        .with_clip_rect(output.text_clip_rect.intersect(ui.clip_rect()));
    let font = egui::TextStyle::Body.resolve(ui.style());
    let hover = output.response.hover_pos();
    let mut chars = raw.chars();
    for row in &output.galley.rows {
        let origin = output.galley_pos + row.pos.to_vec2();
        for glyph in &row.glyphs {
            let Some(c) = chars.next() else {
                return remove;
            };
            if glyph.chr != ' ' {
                continue;
            }
            let Some(Atom::File(attachment)) = atom(atoms, c) else {
                continue;
            };
            let Some(name) = attachment.line_name() else {
                continue;
            };
            let rect = egui::Rect::from_min_size(
                origin + egui::vec2(glyph.pos.x, 0.),
                egui::vec2(glyph.advance_width, row.height()),
            );
            if !painter.clip_rect().intersects(rect) {
                continue;
            }
            let remove_rect = egui::Rect::from_min_max(
                egui::pos2(rect.right() - REMOVE_WIDTH, rect.top()),
                rect.max,
            )
            .intersect(painter.clip_rect());
            let button = ui.interact(
                remove_rect,
                output.response.id.with(("remove-line", c)),
                egui::Sense::click(),
            );
            button.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("× {name}"))
            });
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(
                ui,
                &button,
                &format!(
                    "Remove inline line reference {}",
                    attachment.title().lines().next().unwrap_or_default()
                ),
            );
            if button.clicked() {
                remove = Some(c);
            }
            let label = line_label(ui, name, &font);
            painter.rect_filled(
                rect.shrink(0.5),
                3.,
                ui.visuals().hyperlink_color.gamma_multiply(0.14),
            );
            painter.galley(
                egui::pos2(
                    rect.left() + LINE_PADDING,
                    rect.center().y - label.size().y / 2.,
                ),
                label,
                ui.visuals().hyperlink_color,
            );
            painter.text(
                egui::pos2(rect.right() - REMOVE_WIDTH / 2., rect.center().y),
                egui::Align2::CENTER_CENTER,
                "×",
                font.clone(),
                if button.hovered() {
                    ui.visuals().strong_text_color()
                } else {
                    ui.visuals().weak_text_color()
                },
            );
            if hover.is_some_and(|p| rect.contains(p)) {
                output
                    .response
                    .clone()
                    .on_hover_text_at_pointer(attachment.title());
            }
        }
        if row.ends_with_newline {
            chars.next();
        }
    }
    remove
}

fn compact_snippet(content: &str) -> String {
    let mut snippet = String::new();
    let mut units = 0;
    for word in content.split_whitespace() {
        let space = (!snippet.is_empty()).then_some(' ');
        for c in space.into_iter().chain(word.chars()) {
            units += c.len_utf16();
            if units > 100 {
                snippet.push('…');
                return snippet;
            }
            snippet.push(c);
        }
    }
    snippet
}

impl Chat {
    pub(crate) fn insert_dictation(&mut self, ctx: &egui::Context, id: egui::Id, spoken: &str) {
        let mut insertion = String::new();
        append_plain(&mut insertion, &mut self.inline.atoms, spoken);
        self.replace_draft_selection(ctx, id, &insertion);
    }

    pub(crate) fn insert_line_ref(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        path: &Path,
        line: u32,
        end_line: Option<u32>,
        content: &str,
    ) {
        if line == 0 || path.as_os_str().is_empty() {
            return;
        }
        let raw = path.to_string_lossy().replace('\\', "/");
        let root = self.root.to_string_lossy().replace('\\', "/");
        let root = root.trim_end_matches('/');
        let raw = raw.trim();
        let relative = if raw
            .get(..root.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(root))
        {
            raw[root.len()..].strip_prefix('/').unwrap_or(raw)
        } else {
            raw
        };
        if relative.is_empty() {
            return;
        }
        let attachment = Attachment {
            path: relative.into(),
            line_ref: Some(LineRef {
                line,
                end_line,
                snippet: compact_snippet(content),
            }),
        };
        let Some(marker) = allocate(&mut self.inline.atoms, Atom::File(attachment)) else {
            return;
        };
        self.replace_draft_selection(ctx, id, marker.encode_utf8(&mut [0; 4]));
        ctx.memory_mut(|m| m.request_focus(id));
    }

    fn replace_draft_selection(&mut self, ctx: &egui::Context, id: egui::Id, insertion: &str) {
        let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
        let mut raw = if self.inline.atoms.is_empty() {
            std::mem::take(&mut self.draft)
        } else {
            self.inline.prepare(&self.draft);
            std::mem::take(&mut self.inline.editor_text)
        };
        let end = raw.chars().count();
        let range = state
            .cursor
            .char_range()
            .map(|r| r.as_sorted_char_range())
            .unwrap_or(end..end);
        let byte_at = |index| raw.char_indices().nth(index).map_or(raw.len(), |(i, _)| i);
        let bytes = byte_at(range.start)..byte_at(range.end);
        let caret = range.start.min(end) + insertion.chars().count();
        undo_checkpoint(&mut state, &raw);
        raw.replace_range(bytes, insertion);
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(caret),
            )));
        undo_checkpoint(&mut state, &raw);
        TextEdit::store_state(ctx, id, state);
        if self.inline.atoms.is_empty() {
            self.draft = raw;
        } else {
            self.inline
                .edited(&raw, &mut self.draft, &mut self.attachments);
            self.inline.editor_text = raw;
        }
    }
    pub(crate) fn remove_attachment(&mut self, index: usize) {
        if index < self.inline.count() {
            self.inline.active.remove(index);
            self.inline.dirty = true;
        }
        self.attachments.remove(index);
    }

    pub(crate) fn show_draft(
        &mut self,
        ui: &mut egui::Ui,
        id: egui::Id,
        hint: &str,
    ) -> (egui::text_edit::TextEditOutput, Option<usize>) {
        let build = |buffer| {
            TextEdit::multiline(buffer)
                .id(id)
                .frame(false)
                .desired_width(f32::INFINITY)
                .desired_rows(2)
                .return_key(Some(egui::KeyboardShortcut::new(
                    egui::Modifiers::SHIFT,
                    egui::Key::Enter,
                )))
                .hint_text(hint)
        };
        if std::mem::take(&mut self.inline.reset_undo)
            && let Some(mut state) = TextEdit::load_state(ui.ctx(), id)
        {
            state.clear_undoer();
            TextEdit::store_state(ui.ctx(), id, state);
        }
        if self.inline.atoms.is_empty() {
            let output = build(&mut self.draft).show(ui);
            let cursor = output
                .cursor_range
                .filter(|r| r.is_empty())
                .map(|r| r.primary.index);
            return (output, cursor);
        }
        self.inline.prepare(&self.draft);
        let mut raw = std::mem::take(&mut self.inline.editor_text);
        let pasted = std::mem::take(&mut self.inline.paste_checkpoint);
        if pasted && let Some(mut state) = TextEdit::load_state(ui.ctx(), id) {
            undo_checkpoint(&mut state, &raw);
        }
        let mut layouter =
            |ui: &egui::Ui, b: &dyn egui::TextBuffer, w| layout(ui, b, w, &self.inline.atoms);
        let mut output = build(&mut raw).layouter(&mut layouter).show(ui);
        if output.response.changed() {
            if pasted {
                undo_checkpoint(&mut output.state, &raw);
            }
            self.inline
                .edited(&raw, &mut self.draft, &mut self.attachments);
        }
        let has_line_refs = self.inline.active.iter().any(|&(_, marker)| {
            matches!(atom(&self.inline.atoms, marker), Some(Atom::File(a)) if a.line_ref.is_some())
        });
        if has_line_refs
            && let Some(marker) = paint_line_refs(ui, &output, &raw, &self.inline.atoms)
            && let Some(at) = raw.find(marker)
        {
            undo_checkpoint(&mut output.state, &raw);
            let caret =
                egui::text::CCursorRange::one(egui::text::CCursor::new(raw[..at].chars().count()));
            raw.remove(at);
            output.cursor_range = Some(caret);
            output.state.cursor.set_char_range(Some(caret));
            undo_checkpoint(&mut output.state, &raw);
            TextEdit::store_state(ui.ctx(), id, output.state.clone());
            self.inline
                .edited(&raw, &mut self.draft, &mut self.attachments);
            output.response.mark_changed();
            output.response.request_focus();
            ui.ctx().request_repaint();
        }
        if output.response.has_focus() {
            ui.ctx().output_mut(|o| {
                for cmd in &mut o.commands {
                    if let egui::OutputCommand::CopyText(s) = cmd
                        && s.chars().any(reserved)
                    {
                        *s = expand(&self.inline.atoms, s, None)
                            .expect("host references use their original paths");
                    }
                }
            });
        }
        let cursor = output.cursor_range.filter(|r| r.is_empty()).map(|r| {
            raw.chars()
                .take(r.primary.index)
                .filter(|&c| !matches!(atom(&self.inline.atoms, c), Some(Atom::File(_))))
                .count()
        });
        if let Some(pos) = output
            .response
            .hover_pos()
            .filter(|p| output.text_clip_rect.contains(*p))
        {
            let point = pos - output.galley_pos;
            let hovered = output
                .galley
                .rows
                .iter()
                .flat_map(|row| row.glyphs.iter().map(move |g| (row, g)))
                .find(|(row, g)| {
                    g.logical_rect()
                        .translate(row.pos.to_vec2())
                        .contains(point.to_pos2())
                });
            if let Some((row, glyph)) = hovered
                && glyph.chr == '▣'
            {
                let cursor = output
                    .galley
                    .cursor_from_pos(egui::vec2(row.pos.x + glyph.pos.x, point.y));
                if let Some(Atom::File(path)) = raw
                    .chars()
                    .nth(cursor.index)
                    .and_then(|c| atom(&self.inline.atoms, c))
                {
                    output
                        .response
                        .clone()
                        .on_hover_text_at_pointer(path.title());
                }
            }
        }
        self.inline.editor_text = raw;
        (output, cursor)
    }

    pub(crate) fn restore_prompt(&mut self, req: &serde_json::Value) {
        let Some(text) = req["text"].as_str() else {
            return;
        };
        let recovered: Vec<Position> =
            serde_json::from_value(req["inline"].clone()).unwrap_or_default();
        let files: Vec<PathBuf> = serde_json::from_value(req["files"].clone()).unwrap_or_default();
        self.inline.rebase(&self.draft);
        let prefix = if self.draft.is_empty() {
            text.to_owned()
        } else {
            format!("{text}\n")
        };
        for (at, _) in &mut self.inline.active {
            *at += prefix.len();
        }
        self.draft.insert_str(0, &prefix);
        let mut old_positions = Vec::new();
        let mut old_files = Vec::new();
        for pos in &recovered {
            if text.is_char_boundary(pos.at)
                && old_positions
                    .last()
                    .is_none_or(|&(previous, _)| previous <= pos.at)
                && let Some(c) =
                    allocate(&mut self.inline.atoms, Atom::File(pos.attachment.clone()))
            {
                old_positions.push((pos.at, c));
                old_files.push(pos.attachment.path.clone());
            }
        }
        self.inline.active.splice(..0, old_positions);
        self.attachments.splice(..0, old_files);
        self.attachments
            .extend(files.into_iter().skip(recovered.len()));
        self.inline.plain.clone_from(&self.draft);
        self.inline.dirty = true;
    }
}

#[cfg(test)]
mod line_ref_tests {
    use super::*;

    #[test]
    fn wrapped_line_reference_reserves_its_visible_name_as_one_cursor_stop() {
        let context = egui::Context::default();
        let mut atoms = Vec::new();
        let marker = allocate(
            &mut atoms,
            Atom::File(Attachment {
                path: "folder/code notes.ts".into(),
                line_ref: Some(LineRef {
                    line: 21,
                    end_line: None,
                    snippet: String::new(),
                }),
            }),
        )
        .unwrap();
        let _ = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let body = egui::TextStyle::Body.resolve(ui.style());
                let label = line_label(ui, "code notes.ts:21".into(), &body);
                let width = label.size().x + LINE_PADDING + REMOVE_WIDTH + 7.;
                let text = format!("before\n{marker}Z");
                let galley = layout(ui, &text, width, &atoms);
                let row = &galley.rows[1];
                assert_eq!(row.glyphs[0].chr, ' ');
                assert!(
                    (row.glyphs[0].advance_width - (label.size().x + LINE_PADDING + REMOVE_WIDTH))
                        .abs()
                        < 3.,
                    "marker width {} for label size {:?}",
                    row.glyphs[0].advance_width,
                    label.size()
                );
                assert!(row.height() < 1.5 * label.size().y);
                assert_eq!(
                    galley
                        .rows
                        .iter()
                        .map(|r| r.glyphs.len() + usize::from(r.ends_with_newline))
                        .sum::<usize>(),
                    text.chars().count()
                );
                assert_eq!(
                    galley
                        .cursor_from_pos(egui::vec2(
                            row.glyphs[0].advance_width * 0.8,
                            row.rect().center().y
                        ))
                        .index,
                    8
                );
            });
        });
    }
}
