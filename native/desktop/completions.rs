use crate::{
    app::{App, Dock},
    file_view::FileSearch,
    files,
    preferences::Section,
    ui::attempt,
};
use anyhow::{Result, bail};
use eframe::egui::{self, Id, Key, Modifiers, Ui};
use serde_json::json;
use std::{ops::Range, path::PathBuf};

const BUILTINS: &[&str] = &[
    "model", "thinking", "clear", "compact", "new", "fork", "clone", "tree", "review", "run",
    "settings", "skills", "prompts", "help",
];
const LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh"];
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Command,
    Model,
    Thinking,
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Token {
    pub kind: Kind,
    pub range: Range<usize>,
    pub query: String,
}
pub fn token_at(text: &str, caret: usize) -> Option<Token> {
    let end = text
        .char_indices()
        .nth(caret)
        .map_or(text.len(), |(i, _)| i);
    let before = &text[..end];
    let from = before.rfind('\n').map_or(0, |n| n + 1);
    let line = &before[from..];
    if let Some(s) = line.strip_prefix('/') {
        if let Some((cmd, arg)) = s.split_once(char::is_whitespace) {
            if !arg.contains(char::is_whitespace) {
                let kind = match cmd {
                    "model" => Kind::Model,
                    "thinking" => Kind::Thinking,
                    _ => return None,
                };
                return Some(Token {
                    kind,
                    range: end - arg.len()..end,
                    query: arg.to_owned(),
                });
            }
        } else {
            return Some(Token {
                kind: Kind::Command,
                range: from..end,
                query: s.to_owned(),
            });
        }
    }
    let at = before.rfind('@')?;
    if at > 0 && !before[..at].ends_with(char::is_whitespace) {
        return None;
    }
    let suffix = &before[at + 1..];
    let query = if let Some(quoted) = suffix.strip_prefix('"') {
        if quoted.contains(['\n', '"']) {
            return None;
        }
        quoted
    } else {
        if suffix.contains(char::is_whitespace) || suffix.contains('"') {
            return None;
        }
        suffix
    };
    Some(Token {
        kind: Kind::File,
        range: at..end,
        query: query.replace('\\', "/"),
    })
}
#[derive(Clone)]
enum Pick {
    Insert(String),
    Builtin(String),
    Image(PathBuf),
}
#[derive(Clone)]
struct Entry {
    label: String,
    pick: Pick,
}
#[derive(Default)]
pub struct Completions {
    chat: Option<usize>,
    token: Option<Token>,
    suppressed: Option<Token>,
    rows: Vec<Entry>,
    selected: usize,
    files: FileSearch,
    requested: Option<usize>,
    pub picker: Option<(usize, Kind, String)>,
}
impl Completions {
    pub fn open(&self, id: usize) -> bool {
        self.chat == Some(id)
            && self.token.is_some()
            && self.token != self.suppressed
            && (self.token.as_ref().is_some_and(|t| t.kind == Kind::File) || !self.rows.is_empty())
    }
    pub fn dismiss(&mut self) {
        self.suppressed = self.token.clone();
        self.rows.clear();
    }
}
pub fn editor_id(i: usize) -> Id {
    Id::new(("pi-message-editor", i))
}
impl App {
    fn suggestion_key(&mut self, ctx: &egui::Context, id: usize) -> Option<(Token, Pick)> {
        let state = &mut self.completions;
        if !state.open(id) || self.term_focus || !ctx.memory(|m| m.has_focus(editor_id(id))) {
            return None;
        }
        let key = |k| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, k));
        let n = state.rows.len();
        if key(Key::ArrowDown) {
            if n > 0 {
                state.selected = (state.selected + 1) % n;
            }
        } else if key(Key::ArrowUp) {
            if n > 0 {
                state.selected = (state.selected + n - 1) % n;
            }
        } else if key(Key::Tab) || key(Key::Enter) {
            if let (Some(t), Some(r)) = (&state.token, state.rows.get(state.selected)) {
                return Some((t.clone(), r.pick.clone()));
            }
        }
        None
    }
    fn update_suggestions(&mut self, ctx: &egui::Context, id: usize, token: Option<Token>) {
        if self.completions.chat != Some(id) {
            self.completions.chat = Some(id);
            self.completions.requested = None;
            self.completions.suppressed = None;
        }
        if self.completions.token != token {
            self.completions.selected = 0;
            self.completions.suppressed = None;
        }
        self.completions.token = token.clone();
        self.completions.rows.clear();
        let Some(t) = token else { return };
        if self.completions.suppressed.as_ref() == Some(&t) {
            return;
        }
        let q = t.query.to_lowercase();
        let c = &self.chats[id];
        if t.kind == Kind::Command
            && !q.is_empty()
            && !BUILTINS.iter().any(|name| name.starts_with(&q))
            && self.completions.requested != Some(id)
            && c.worker.is_none()
        {
            self.completions.requested = Some(id);
            attempt!(self, self.command(json!({"type":"get_commands"}), ctx));
        }
        let c = &self.chats[id];
        let state = &mut self.completions;
        match t.kind {
            Kind::File => {
                state.files.refresh(ctx, &c.root, &t.query);
                for row in &state.files.rows {
                    let relative = row.path.strip_prefix(&c.root).unwrap_or(&row.path);
                    let label = relative.to_string_lossy().replace('\\', "/");
                    let pick = if row.dir {
                        let folder = if label.contains(char::is_whitespace) {
                            format!("@\"{label}/")
                        } else {
                            format!("@{label}/")
                        };
                        Pick::Insert(folder)
                    } else if matches!(
                        relative
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(str::to_ascii_lowercase)
                            .as_deref(),
                        Some("png" | "jpeg" | "jpg" | "webp" | "gif")
                    ) {
                        Pick::Image(row.path.clone())
                    } else {
                        Pick::Insert(format!("{} ", files::reference(relative, None)))
                    };
                    state.rows.push(Entry {
                        label: if row.dir { format!("{label}/") } else { label },
                        pick,
                    });
                }
            }
            Kind::Command => {
                for name in BUILTINS
                    .iter()
                    .copied()
                    .chain(c.commands.iter().map(|s| s.trim_start_matches('/')))
                {
                    if !name.to_lowercase().contains(&q) {
                        continue;
                    }
                    let label = format!("/{name}");
                    if state.rows.iter().any(|r| r.label == label) {
                        continue;
                    }
                    let pick = if BUILTINS.contains(&name) {
                        Pick::Builtin(label.clone())
                    } else {
                        Pick::Insert(format!("{label} "))
                    };
                    state.rows.push(Entry { label, pick });
                }
            }
            Kind::Model => {
                for (p, m) in &c.models {
                    let label = format!("{p}/{m}");
                    if label.to_lowercase().contains(&q) {
                        state.rows.push(Entry {
                            pick: Pick::Insert(format!("{label} ")),
                            label,
                        });
                    }
                }
            }
            Kind::Thinking => {
                for level in LEVELS.iter().filter(|s| {
                    s.starts_with(&q) && (c.levels.is_empty() || c.levels.iter().any(|v| v == **s))
                }) {
                    state.rows.push(Entry {
                        label: (*level).into(),
                        pick: Pick::Insert(format!("{level} ")),
                    });
                }
            }
        }
        state.selected = state.selected.min(state.rows.len().saturating_sub(1));
    }

    fn apply_pick(&mut self, ctx: &egui::Context, id: usize, t: Token, pick: Pick) -> Result<()> {
        if self.selected != Some(id) {
            return Ok(());
        }
        let draft = &mut self.chats[id].draft;
        if !draft.is_char_boundary(t.range.start) || !draft.is_char_boundary(t.range.end) {
            return Ok(());
        }
        if let Pick::Builtin(command) = pick {
            self.builtin(id, &command, ctx)?;
            self.chats[id].draft.replace_range(t.range, "");
            self.completions.dismiss();
            return Ok(());
        }
        let (replacement, image) = match pick {
            Pick::Insert(text) => (text, None),
            Pick::Image(file) => (String::new(), Some(file)),
            Pick::Builtin(_) => unreachable!(),
        };
        let cursor = draft[..t.range.start].chars().count() + replacement.chars().count();
        draft.replace_range(t.range, &replacement);
        if let Some(file) = image {
            self.chats[id].attachments.push(file);
        }
        let c = &mut self.chats[id];
        let cursor = c.inline.editor_caret(&c.draft, cursor);
        let editor = editor_id(id);
        if let Some(mut state) = egui::TextEdit::load_state(ctx, editor) {
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(cursor),
                )));
            egui::TextEdit::store_state(ctx, editor, state);
        }
        self.completions.dismiss();
        ctx.memory_mut(|m| m.request_focus(editor));
        ctx.request_repaint();
        Ok(())
    }

    pub(crate) fn editor(&mut self, ui: &mut Ui, ctx: &egui::Context, id: usize) -> egui::Response {
        if self.selected == Some(id)
            && !self.term_focus
            && self.chats[id].preview_parent.is_none()
            && !self.settings
            && !self.palette
            && !self.sidebar_data.dialog_open()
            && self.chats[id].dialog.is_empty()
            && !self.chats[id].navigating()
        {
            crate::clipboard::paste(ctx, editor_id(id), &mut self.chats[id], &self.paths.desktop);
        }
        let pending = self.suggestion_key(ctx, id);
        if let Some((token, pick)) = pending {
            attempt!(self, self.apply_pick(ctx, id, token, pick));
        }
        let l = self.lang;
        let hint = if self.chats[id].welcome() == Some(crate::conversation::Welcome::Temporary) {
            l.t("First message becomes the title", "首条消息即对话标题", "Первое сообщение станет названием")
        } else {
            l.t("Message or / command", "输入消息或 / 命令", "Сообщение или /команда")
        };
        let (text, cursor) = self.chats[id].show_draft(ui, editor_id(id), hint);
        let response = text.response;
        if !self.term_focus && self.selected == Some(id) {
            let token = cursor.and_then(|n| token_at(&self.chats[id].draft, n));
            self.update_suggestions(ctx, id, token);
            let state = &mut self.completions;
            let show = state.open(id)
                && !state.rows.is_empty()
                && (response.has_focus() || ctx.memory(|m| m.focused().is_none()));
            let mut clicked = None;
            if show {
                ctx.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        editor_id(id),
                        egui::EventFilter {
                            tab: true,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            escape: true,
                            ..Default::default()
                        },
                    )
                });
                egui::Popup::from_response(&response)
                    .id(editor_id(id).with("completions"))
                    .align(egui::RectAlign::TOP_START)
                    .open(true)
                    .width(response.rect.width().min(480.))
                    .show(|ui| {
                        egui::ScrollArea::vertical()
                            .max_height(230.)
                            .show(ui, |ui| {
                                for (n, r) in state.rows.iter().enumerate() {
                                    if ui.selectable_label(n == state.selected, &r.label).clicked()
                                    {
                                        clicked = Some(r.pick.clone());
                                    }
                                }
                            });
                    });
            }
            if let (Some(t), Some(pick)) = (state.token.clone(), clicked) {
                attempt!(self, self.apply_pick(ctx, id, t, pick));
            }
        }
        response
    }
    pub(crate) fn builtin(&mut self, id: usize, input: &str, ctx: &egui::Context) -> Result<bool> {
        let Some(cmd) = input.strip_prefix('/') else {
            return Ok(false);
        };
        let (name, arg) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
        let arg = arg.trim();
        if !BUILTINS.contains(&name) {
            return self.adapter_slash(id,input,ctx);
        }
        match name {
            "new" => self.new_chat()?,
            "clear" => {
                let c = &mut self.chats[id];
                c.timeline_start = c.history.active.len() + c.tail.len();
                c.notice.clear();
                c.error.clear();
            }
            "fork" | "tree" => {
                self.chats[id].tree_users_only = name == "fork";
                self.open_dock(Dock::Tree)?;
            }
            "clone" => self.command(json!({"type":"clone"}), ctx)?,
            "compact" => {
                if self.chats[id].file.is_none() {
                    bail!("Open a saved session to compact")
                }
                self.command(
                    json!({"type":"compact","customInstructions":(!arg.is_empty()).then_some(arg)}),
                    ctx,
                )?;
            }
            "review" => self.open_dock(Dock::Review)?,
            "run" => self.open_dock(Dock::Run)?,
            "help" => {
                self.palette = true;
                self.palette_filter.clear();
            }
            "settings" | "skills" | "prompts" => {
                self.settings = true;
                self.preferences.section = if name == "settings" {
                    Section::General
                } else {
                    let section = if name == "skills" { Section::Skills } else { Section::Prompts };
                    self.load_resource_settings(section, ctx)?;
                    section
                };
            }
            "model" if !arg.is_empty() => {
                let (provider, model) = if let Some(pair) = arg.split_once('/') {
                    (pair.0.to_owned(), pair.1.to_owned())
                } else if let Some(pair) = self.chats[id].models.iter().find(|(_, m)| m == arg) {
                    pair.clone()
                } else {
                    self.completions.picker = Some((id, Kind::Model, arg.into()));
                    self.command(crate::rpc::available_models(), ctx)?;
                    return Ok(true);
                };
                self.command(
                    json!({"type":"set_model","provider":provider,"modelId":model}),
                    ctx,
                )?;
            }
            "thinking" if !arg.is_empty() => {
                if !LEVELS.contains(&arg) {
                    bail!("Unknown thinking level: {arg}")
                }
                self.command(json!({"type":"set_thinking_level","level":arg}), ctx)?;
            }
            "model" | "thinking" => {
                let models = name == "model";
                self.completions.picker = Some((
                    id,
                    if models { Kind::Model } else { Kind::Thinking },
                    String::new(),
                ));
                self.command(
                    if models {
                        crate::rpc::available_models()
                    } else {
                        json!({"type":"get_available_thinking_levels"})
                    },
                    ctx,
                )?;
            }
            _ => (),
        }
        Ok(true)
    }
    pub(crate) fn model_picker(&mut self, ctx: &egui::Context) {
        let Some((id, kind, filter)) = &mut self.completions.picker else {
            return;
        };
        if Some(*id) != self.selected {
            self.completions.picker = None;
            return;
        }
        let c = &self.chats[*id];
        let models = *kind == Kind::Model;
        let l = self.lang;
        let mut open = true;
        let mut cmd = None;
        egui::Window::new(if models {
            l.t("Select model", "选择模型", "Выбрать модель")
        } else {
            l.t("Thinking level", "思考级别", "Уровень мышления")
        })
        .id(Id::new("model-picker"))
        .open(&mut open)
        .resizable(true)
        .default_width(420.)
        .show(ctx, |ui| {
            if models {
                ui.add(
                    egui::TextEdit::singleline(filter)
                        .hint_text(l.t("Search models", "搜索模型", "Поиск моделей"))
                        .desired_width(f32::INFINITY),
                );
                let query = filter.to_lowercase();
                egui::ScrollArea::vertical()
                    .max_height(360.)
                    .show(ui, |ui| {
                        for (p, m) in &c.models {
                            if !query.is_empty()
                                && !m.to_lowercase().contains(&query)
                                && !p.to_lowercase().contains(&query)
                            {
                                continue;
                            }
                            if ui
                                .selectable_label(
                                    p == &c.provider && m == &c.model,
                                    format!("{p} / {m}"),
                                )
                                .clicked()
                            {
                                cmd = Some(json!({"type":"set_model","provider":p,"modelId":m}));
                            }
                        }
                    });
            } else {
                for &level in LEVELS {
                    if (c.levels.is_empty() || c.levels.iter().any(|s| s == level))
                        && ui.selectable_label(level == c.thinking, level).clicked()
                    {
                        cmd = Some(json!({"type":"set_thinking_level","level":level}));
                    }
                }
            }
        });
        if let Some(v) = cmd {
            open = false;
            attempt!(self, self.command(v, ctx));
        }
        if !open {
            self.completions.picker = None;
        }
    }
}
