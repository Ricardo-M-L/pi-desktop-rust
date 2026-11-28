use crate::{
    app::{App, Lang},
    terminal::Terminal,
    terminal_grid::{BG, CellPos},
};
use eframe::egui::{self, Event, FontId, Key, Modifiers, Sense, Ui};

mod height;
mod keys;
mod profile_menu;
pub(crate) use profile_menu::ProfileMenu;
pub(crate) use height::DrawerHeight;
use keys::bytes;

fn exit_message(lang: Lang, code: u32) -> String {
    match lang {
        Lang::En => format!("Process exited ({code}) · Press Enter to restart"),
        Lang::Zh => format!("进程已退出（{code}） · 按 Enter 重新启动"),
        Lang::Ru => format!("Процесс завершился ({code}) · Нажмите Enter, чтобы перезапустить"),
    }
}

fn cell_size(ui: &Ui, font: &FontId) -> egui::Vec2 {
    let scale = ui.ctx().pixels_per_point();
    // xterm measures the initial monospace cell before its webfont swaps in.
    // Its 12.5-point terminal uses a 15-point character box and 1.25 line spacing.
    let char_height = (font.size * 6.0 / 5.0 * scale).ceil();
    let width = ui.fonts_mut(|fonts| fonts.glyph_width(font, 'M'));
    egui::vec2(width, (char_height * 1.25).floor() / scale)
}

fn pane(
    ui: &mut Ui,
    t: &mut Terminal,
    width: f32,
    focused: bool,
    exit: Option<&str>,
) -> egui::Response {
    let font = &*crate::theme_fonts::TERMINAL_FONT;
    let cell = cell_size(ui, font);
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
        .paint(ui, rect, cell, font, selection, focused && exit.is_none());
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

fn terminal_input(
    ctx: &egui::Context,
    t: &mut Terminal,
    desktop: &std::path::Path,
) -> anyhow::Result<()> {
    let (app_cursor, paste) = {
        let grid = t.view();
        (grid.app_cursor, grid.bracketed)
    };
    for event in ctx.input(|i| i.events.clone()) {
        if !cfg!(target_os = "macos") && matches!(&event, Event::Key {
            key: Key::C, pressed: true, modifiers, ..
        } if modifiers.ctrl && !modifiers.shift && !modifiers.alt)
            && t.selected().is_some()
        {
            ctx.copy_text(t.selected_text());
            t.clear_selection();
            continue;
        }
        if matches!(event, Event::Copy) {
            let text = t.selected_text();
            if !text.is_empty() {
                ctx.copy_text(text);
                continue;
            }
        }
        if let Event::Paste(text) = &event
            && let Some(image) = crate::clipboard::terminal_image(ctx, desktop, !text.is_empty())?
        {
            t.enqueue_image(image, paste);
            continue;
        }
        if let Some(b) = bytes(event, app_cursor, paste) {
            t.input_bytes(b)?;
        }
    }
    t.flush_paste()
}

impl App {
    pub fn terminal_ui(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        let mut close = false;
        let mut quoted = None;
        egui::TopBottomPanel::bottom("terminals")
            .frame(crate::ui::frame(ctx))
            .exact_height(self.terminal_height.value())
            .resizable(false)
            .show(ctx, |ui| {
                crate::background::content(ui);
                if self.terminal_height.resize(ui)
                    && let Err(error) = self.terminal_height.save(&self.paths.desktop)
                {
                    self.error = error.to_string();
                }
                let mut requested = None;
                let mut menu_open = false;
                ui.horizontal(|ui| {
                    for i in 0..self.terminals.len() {
                        let tab = &self.terminals[i];
                        let active = if i == self.term_tab { self.term_pane } else {
                            tab.iter().position(|p| p.active_in_tab).unwrap_or(0)
                        };
                        let Some(pane) = tab.get(active) else { continue; };
                        let title = if tab.len() == 1 { pane.profile.name.clone() } else {
                            format!("{} +{}", pane.profile.name, tab.len() - 1)
                        };
                        let label = ui.selectable_label(self.term_tab == i, title);
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &label, &format!("Terminal tab {}", i + 1));
                        if label.clicked() {
                            self.term_tab = i;
                            self.term_pane = active;
                            self.focus_terminal(ctx);
                        }
                    }
                    for split in [false, true] {
                        if split && self.terminals.get(self.term_tab).is_none_or(|tab| tab.len() >= 4) {
                            continue;
                        }
                        let (open, selected) = self.term_profiles.button(ui, l, &self.preferences.runtime.host_agent, split);
                        menu_open |= open;
                        if let Some(profile) = selected { requested = Some((split, profile)); }
                    }
                    let close_button = ui.small_button("×")
                        .on_hover_text(l.t("Close pane", "关闭分屏", "Закрыть панель"));
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &close_button, "Close terminal pane");
                    if close_button.clicked() {
                        close = true;
                    }
                    let hide_button = ui.small_button("⌄")
                        .on_hover_text(l.t("Hide", "隐藏", "Скрыть"));
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &hide_button, "Hide terminal drawer");
                    if hide_button.clicked() {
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
                if let Some((split, profile)) = requested {
                    let launched = crate::terminal::working_directory(self.project.as_deref())
                        .and_then(|root| self.terminal_profile(ctx, split, &root, profile));
                    if let Err(error) = launched { self.error = error.to_string(); }
                }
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
                        let (back, next) = if active {
                            ui.input_mut(|i| (
                                i.consume_key(Modifiers::SHIFT, Key::Enter),
                                i.consume_key(Modifiers::NONE, Key::Enter),
                            ))
                        } else { (false, false) };
                        // egui surrenders TextEdit focus on Escape before the widgets draw.
                        let escape = (active || ui.memory(|m| m.had_focus_last_frame(id)))
                            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                        let field = ui.add(egui::TextEdit::singleline(&mut current.query)
                            .id(id).hint_text(l.t("Find in terminal", "在终端查找", "Найти в терминале")));
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &field, "Terminal search query");
                        if std::mem::take(&mut current.focus_find) { field.request_focus(); }
                        search_owns_keys = active || field.has_focus() || escape;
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
                let mut active_pane = None;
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
                        t.active_in_tab = k == self.term_pane;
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
                                let rect = r.rect;
                                let cell = cell_size(ui, &crate::theme_fonts::TERMINAL_FONT);
                                let (rows, columns) = t.view().size;
                                views.push(serde_json::json!({"geometry":{"rect":[rect.left(),rect.top(),rect.width(),rect.height()],"cell":[cell.x,cell.y],"rows":rows,"columns":columns},"exit":exit,"visibleText": t.view().contains_text(needle), "selection":t.selected_text(),"match":t.found,"query":t.query,"finding":t.finding,"profile":t.profile.id}));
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
                        if k == self.term_pane { active_pane = Some(r.clone()); }
                        if r.clicked() || r.drag_started() { focus = Some((k, r)); }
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
                if let Some((k, response)) = focus {
                    self.term_pane = k;
                    self.term_focus = true;
                    response.request_focus();
                    active_pane = Some(response);
                }
                if self.term_focus
                    && let Some(t) = tab.get_mut(self.term_pane)
                    && !search_owns_keys
                    && !menu_open
                    && !close
                    && self.term_show
                {
                    let Some(response) = active_pane else { return; };
                    if ctx.memory(|m| m.focused().is_none()) { response.request_focus(); }
                    if !response.has_focus() || !ctx.memory(|m| m.allows_interaction(response.layer_id)) { return; }
                    ctx.memory_mut(|m| m.set_focus_lock_filter(response.id, egui::EventFilter {
                        tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true,
                    }));
                    #[cfg(not(target_os = "macos"))]
                    egui_winit::register_terminal_input(&response);
                    if !t.begin_input_frame(ctx.cumulative_frame_nr()) {
                        return;
                    }
                    keys::prepare_events(ctx, t);
                    if t.exit_code().is_some() {
                        let restart = ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key {
                            key: Key::Enter, pressed: true, repeat: false, ..
                        })));
                        if restart {
                            let restarted = crate::terminal::working_directory(self.project.as_deref())
                                .and_then(|root| t.restart(&root, ctx));
                            if let Err(e) = restarted { self.error = e.to_string(); }
                            ctx.request_repaint();
                        }
                        return;
                    }
                    if let Err(e) = terminal_input(ctx, t, &self.paths.desktop) {
                        t.cancel_paste();
                        self.error = format!("{e:#}");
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
