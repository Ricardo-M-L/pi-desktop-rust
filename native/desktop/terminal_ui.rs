use crate::{
    app::{App, Lang},
    terminal::Terminal,
    terminal_grid::{BG, CellPos},
    ui::attempt,
};
use eframe::egui::{self, Event, FontId, Key, Modifiers, Sense, Ui};

fn bytes(event: Event, application_cursor: bool, bracketed_paste: bool) -> Option<Vec<u8>> {
    match event {
        Event::Text(s) => Some(s.into_bytes()),
        Event::Paste(s) if !s.is_empty() => {
            let s = s.replace("\r\n", "\n");
            if bracketed_paste {
                Some(format!("\x1b[200~{}\x1b[201~", s.replace("\x1b[201~", "")).into_bytes())
            } else {
                Some(s.replace('\n', "\r").into_bytes())
            }
        }
        Event::Key {
            pressed: true,
            key,
            modifiers: m,
            ..
        } => {
            if m.mac_cmd
                || m.ctrl && key == Key::Backtick
                || m.ctrl && m.shift && matches!(key, Key::F | Key::W | Key::C | Key::V)
            {
                return None;
            }
            if m.ctrl {
                let k = key.name().as_bytes();
                if k.len() == 1 && k[0].is_ascii_alphabetic() {
                    return Some(vec![k[0].to_ascii_uppercase() - 64]);
                }
                if key == Key::Space {
                    return Some(vec![0]);
                }
            }
            let cursor = match key {
                Key::ArrowUp => "A",
                Key::ArrowDown => "B",
                Key::ArrowRight => "C",
                Key::ArrowLeft => "D",
                Key::Home => "H",
                Key::End => "F",
                _ => "",
            };
            if !cursor.is_empty() {
                let flags = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
                let prefix = if flags > 1 {
                    format!("\x1b[1;{flags}")
                } else if application_cursor {
                    "\x1bO".into()
                } else {
                    "\x1b[".into()
                };
                return Some(format!("{prefix}{cursor}").into_bytes());
            }
            let key: &[u8] = match key {
                Key::Enter => b"\r",
                Key::Tab if m.shift => b"\x1b[Z",
                Key::Tab => b"\t",
                Key::Backspace if m.alt => b"\x1b\x7f",
                Key::Backspace => b"\x7f",
                Key::Escape => b"\x1b",
                Key::Delete => b"\x1b[3~",
                Key::Insert => b"\x1b[2~",
                Key::PageUp => b"\x1b[5~",
                Key::PageDown => b"\x1b[6~",
                Key::F1 => b"\x1bOP",
                Key::F2 => b"\x1bOQ",
                Key::F3 => b"\x1bOR",
                Key::F4 => b"\x1bOS",
                Key::F5 => b"\x1b[15~",
                Key::F6 => b"\x1b[17~",
                Key::F7 => b"\x1b[18~",
                Key::F8 => b"\x1b[19~",
                Key::F9 => b"\x1b[20~",
                Key::F10 => b"\x1b[21~",
                Key::F11 => b"\x1b[23~",
                Key::F12 => b"\x1b[24~",
                _ => return None,
            };
            Some(key.to_vec())
        }
        _ => None,
    }
}
fn exit_message(lang: Lang, code: u32) -> String {
    match lang {
        Lang::En => format!("Process exited ({code}) · Press Enter to restart"),
        Lang::Zh => format!("进程已退出（{code}） · 按 Enter 重新启动"),
        Lang::Ru => format!("Процесс завершился ({code}) · Нажмите Enter, чтобы перезапустить"),
    }
}

fn pane(
    ui: &mut Ui,
    t: &mut Terminal,
    width: f32,
    focused: bool,
    exit: Option<&str>,
) -> egui::Response {
    let font = FontId::monospace(13.);
    let cell = ui.fonts_mut(|f| egui::vec2(f.glyph_width(&font, 'M'), f.row_height(&font)));
    let size = egui::vec2(width.max(10.), ui.available_height().max(24.));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let rows = (((size.y - 8.) / cell.y) as u16).clamp(2, 300);
    let cols = (((size.x - 10.) / cell.x) as u16).clamp(5, 500);
    let _ = t.resize(rows, cols);
    let origin = rect.min + egui::vec2(5., 4.);
    let position = |p: egui::Pos2| -> CellPos {
        (
            (((p.y - origin.y) / cell.y).floor() as u16).min(rows - 1),
            (((p.x - origin.x) / cell.x).round() as u16).min(cols),
        )
    };
    if response.drag_started() {
        if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
            let start = position(p);
            t.clear_selection();
            t.selection = Some((start, start));
        }
    }
    if response.dragged()
        && let Some(p) = response.interact_pointer_pos()
        && let Some((_, end)) = &mut t.selection
    {
        *end = position(p);
    }
    if response.clicked() {
        t.clear_selection();
        response.request_focus();
    }
    if response.hovered() {
        let wheel = ui.input(|i| i.raw_scroll_delta.y);
        if wheel != 0. {
            t.scroll((wheel / cell.y).round() as isize);
        }
    }
    let selection = t.selected();
    ui.painter_at(rect).rect_filled(rect, 3, BG);
    t.view()
        .paint(ui, rect, cell, &font, selection, focused && exit.is_none());
    if let Some(message) = exit {
        let painter = ui.painter_at(rect);
        let text = painter.layout(
            message.to_owned(),
            FontId::proportional(11.0),
            egui::Color32::LIGHT_GRAY,
            (rect.width() - 12.).max(1.),
        );
        let pos = rect.right_bottom() - text.size() - egui::vec2(6., 3.);
        painter.rect_filled(
            egui::Rect::from_min_size(pos, text.size()).expand(2.0),
            2.0,
            BG,
        );
        painter.galley(pos, text, egui::Color32::LIGHT_GRAY);
    }
    response
}

impl App {
    pub fn terminal_ui(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        let mut close = false;
        let mut quoted = None;
        egui::TopBottomPanel::bottom("terminals")
            .frame(crate::ui::frame(ctx))
            .default_height(210.)
            .height_range(95.0..=640.)
            .resizable(true)
            .show(ctx, |ui| {
                crate::background::content(ui);
                ui.horizontal(|ui| {
                    for i in 0..self.terminals.len() {
                        if ui
                            .selectable_label(
                                self.term_tab == i,
                                format!("{} {}", l.t("Terminal", "终端", "Терминал"), i + 1),
                            )
                            .clicked()
                        {
                            self.term_tab = i;
                            self.term_pane = 0;
                            self.term_focus = true;
                        }
                    }
                    if ui
                        .small_button("+")
                        .on_hover_text(l.t("New terminal", "新终端", "Новый терминал"))
                        .clicked()
                    {
                        attempt!(self, self.terminal(ctx, false));
                    }
                    let split = ui.small_button("◫").on_hover_text(l.t("Split right", "向右分屏", "Разделить"));
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &split, "Split terminal right");
                    if split.clicked() {
                        attempt!(self, self.terminal(ctx, true));
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text(l.t("Close pane", "关闭分屏", "Закрыть панель"))
                        .clicked()
                    {
                        close = true;
                    }
                    if ui
                        .small_button("⌄")
                        .on_hover_text(l.t("Hide", "隐藏", "Скрыть"))
                        .clicked()
                    {
                        self.term_show = false;
                        self.term_focus = false;
                    }
                    if let Some(t) = self
                        .terminals
                        .get_mut(self.term_tab)
                        .and_then(|t| t.get_mut(self.term_pane))
                    {
                        let find = ui.small_button(l.t("Find", "查找", "Поиск"));
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &find, "Find in terminal");
                        if find.clicked() {
                            t.finding = !t.finding;
                            t.focus_find = t.finding;
                        }
                        if t.selected().is_some() {
                            if ui.small_button(l.t("Copy", "复制", "Копировать")).clicked()
                            {
                                ctx.copy_text(t.selected_text());
                            }
                            let add = ui.small_button(l.t("Add to chat", "添加到对话", "Добавить в чат"));
                            #[cfg(feature = "qa-input")]
                            crate::qa_input::target_widget(ui, &add, "Add terminal selection to chat");
                            if add.clicked() {
                                quoted = Some(t.selected_text());
                            }
                        }
                    }
                });
                let Some(tab) = self.terminals.get_mut(self.term_tab) else {
                    return;
                };
                let Some(current) = tab.get_mut(self.term_pane) else {
                    return;
                };
                if self.term_focus
                    && ctx.input_mut(|i| {
                        i.consume_key(Modifiers::MAC_CMD, Key::F)
                            || i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::F)
                    })
                {
                    current.finding = true;
                    current.focus_find = true;
                }
                let mut search_owns_keys = false;
                if current.finding {
                    ui.horizontal(|ui| {
                        let id = ui.make_persistent_id(("terminal-find",self.term_tab,self.term_pane));
                        let active = ui.memory(|m| m.has_focus(id));
                        let (back, next, escape) = if active {
                            ui.input_mut(|i| (
                                i.consume_key(Modifiers::SHIFT, Key::Enter),
                                i.consume_key(Modifiers::NONE, Key::Enter),
                                i.consume_key(Modifiers::NONE, Key::Escape),
                            ))
                        } else { (false,false,false) };
                        let field = ui.add(egui::TextEdit::singleline(&mut current.query)
                            .id(id).hint_text(l.t("Find in terminal", "在终端查找", "Найти в терминале")));
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &field, "Terminal search query");
                        if std::mem::take(&mut current.focus_find) { field.request_focus(); }
                        search_owns_keys = active || field.has_focus();
                        if field.changed() { current.clear_selection(); }
                        let previous = ui.small_button("↑").clicked() || back;
                        let forward = ui.small_button("↓").clicked() || next;
                        if previous || forward {
                            current.find(previous, false);
                            field.request_focus();
                        }
                        if let Some((i, n)) = current.found { ui.label(format!("{i}/{n}")); }
                        if ui.small_button("×").clicked() || escape {
                            current.finding = false;
                            field.surrender_focus();
                            self.term_focus = true;
                        }
                    });
                }
                let mut focus = None;
                let mut dragged = None;
                #[cfg(feature = "qa-input")]
                let inspect = ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::new("qa-terminal-status")));
                #[cfg(feature = "qa-input")]
                let mut views = Vec::new();
                let total: f32 = tab.iter().map(|t| t.weight).sum();
                let width =
                    (ui.available_width() - 5. * tab.len().saturating_sub(1) as f32).max(1.);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    for (k, t) in tab.iter_mut().enumerate() {
                        if k > 0 {
                            let (r, split) = ui.allocate_exact_size(
                                egui::vec2(5., ui.available_height()),
                                Sense::drag(),
                            );
                            if split.hovered() || split.dragged() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                                ui.painter().line_segment(
                                    [r.center_top(), r.center_bottom()],
                                    ui.visuals().widgets.hovered.bg_stroke,
                                );
                            }
                            if split.dragged() {
                                dragged =
                                    Some((k, ui.input(|i| i.pointer.delta().x) * total / width));
                            }
                        }
                        let exit = t.exit_code().map(|code| exit_message(l, code));
                        let r = pane(
                            ui,
                            t,
                            width * t.weight / total,
                            k == self.term_pane && self.term_focus,
                            exit.as_deref(),
                        );
                        #[cfg(feature = "qa-input")]
                        {
                            crate::qa_input::target_widget(ui, &r, &format!("Terminal pane {}", k + 1));
                            if let Some(needle) = &inspect {
                                views.push(serde_json::json!({"exit":exit,"visibleText": t.view().contains_text(needle), "selection":t.selected_text(),"match":t.found}));
                            }
                        }
                        #[cfg(feature = "qa-input")]
                        if let Some(driver) = &mut self.qa_input
                            && driver.watch_terminal
                            && t.view().contains_text("PI_TERMINAL_FRAME_2048")
                        {
                            driver.watch_terminal = false;
                            println!("PI_QA_TERMINAL_VISIBLE");
                        }
                        if r.clicked() || r.drag_started() {
                            focus = Some(k);
                        }
                    }
                });
                #[cfg(feature = "qa-input")]
                if let Some(needle) = &inspect {
                    let draft = self.selected.and_then(|i| self.chats.get(i)).map(|c| c.draft.as_str());
                    println!("PI_TERMINAL_STATE {}", serde_json::json!({"needle":needle, "panes":views, "focused":self.term_pane, "draft":draft}));
                }
                if let Some((k, delta)) = dragged {
                    let delta = delta.clamp(0.12 - tab[k - 1].weight, tab[k].weight - 0.12);
                    tab[k - 1].weight += delta;
                    tab[k].weight -= delta;
                }
                if let Some(k) = focus {
                    self.term_pane = k;
                    self.term_focus = true;
                }
                if self.term_focus
                    && let Some(t) = tab.get_mut(self.term_pane)
                    && !search_owns_keys
                {
                    if t.exit_code().is_some() {
                        let restart = ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key {
                            key: Key::Enter, pressed: true, repeat: false, ..
                        })));
                        if restart && let Some(root) = self.project.as_deref() {
                            if let Err(e) = t.restart(root, ctx) {
                                self.error = e.to_string();
                            }
                            ctx.request_repaint();
                        }
                        return;
                    }
                    let (app_cursor, paste) = {
                        let s = t.view();
                        (s.app_cursor, s.bracketed)
                    };
                    for event in ctx.input(|i| i.events.clone()) {
                        if matches!(event, Event::Copy) {
                            let text = t.selected_text();
                            if !text.is_empty() {
                                ctx.copy_text(text);
                                continue;
                            }
                        }
                        if let Some(b) = bytes(event, app_cursor, paste) {
                            if let Err(e) = t.send(&b) {
                                self.error = e.to_string();
                            }
                        }
                    }
                }

            });
        if close && !self.terminals.is_empty() {
            self.close_pane();
        }
        if let Some(text) = quoted
            && let Some(i) = self.selected
        {
            if !self.chats[i].draft.is_empty() {
                self.chats[i].draft.push('\n');
            }
            let fence = char::from(96).to_string().repeat(3);
            self.chats[i]
                .draft
                .push_str(&format!("{fence}\n{}\n{fence}", text.trim_end()));
            self.editor_focus = true;
            self.term_focus = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_events_respect_cursor_and_paste_modes() {
        let key = Event::Key {
            key: Key::ArrowUp,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(bytes(key.clone(), true, false).unwrap(), b"\x1bOA");
        assert_eq!(bytes(key, false, false).unwrap(), b"\x1b[A");
        assert_eq!(bytes(Event::Paste(String::new()), false, true), None);
        assert_eq!(
            bytes(Event::Paste("hello\nworld".into()), false, true).unwrap(),
            b"\x1b[200~hello\nworld\x1b[201~"
        );
    }
}
