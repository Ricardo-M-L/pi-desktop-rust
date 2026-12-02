use crate::{
    app::{App, Lang},
    terminal::Terminal,
};
use eframe::egui::{self, Event, FontId, Key, Modifiers, Sense, Ui};

mod controls;
mod height;
mod keys;
mod profile_menu;
mod pointer;
pub(crate) use pointer::{PanePointer, PointerModes};
mod search_box;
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

fn pane(
    ui: &mut Ui,
    t: &mut Terminal,
    rect: egui::Rect,
    font_used: &mut bool,
    focused: bool,
    exit: Option<&str>,
    error: &mut String,
) -> (egui::Response, egui::Vec2, bool) {
    let font = &*crate::theme_fonts::TERMINAL_FONT;
    let advance = ui.fonts_mut(|fonts| fonts.glyph_width(font, 'M'));
    let size = rect.size();
    let response = ui.interact(rect, t.ui_id.with("grid"), Sense::click_and_drag());
    let (cell, (rows, cols)) = t.font_fit.fit(size, advance, font.size, ui.ctx().pixels_per_point(), font_used);
    let _ = t.resize(rows, cols);
    t.viewport_id = Some(response.id);
    let wants_focus = pointer::interact(ui, &response, t, cell, exit.is_none()).unwrap_or_else(|e| {
        *error = format!("{e:#}");
        false
    });
    if wants_focus {
        response.request_focus();
    }
    let selection = t.selected();
    let surface = ui.visuals().window_fill;
    let focused = (focused || wants_focus) && response.has_focus() && ui.input(|i| i.focused);
    let cursor = exit.is_none() && t.cursor_visible(ui.ctx(), focused);
    ui.painter_at(rect).rect_filled(rect, 0, surface);
    t.view().paint(ui, rect, cell, font, selection, focused, cursor);
    pointer::scrollbar(ui, &response, t);
    if let Some(message) = exit {
        let painter = ui.painter_at(rect);
        let text = painter.layout(
            message.to_owned(),
            FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
            (rect.width() - 12.).max(1.),
        );
        let pos = rect.right_bottom() - text.size() - egui::vec2(6., 3.);
        painter.rect_filled(
            egui::Rect::from_min_size(pos, text.size()).expand(2.0),
            2.0,
            surface,
        );
        painter.galley(pos, text, ui.visuals().weak_text_color());
    }
    (response, cell, wants_focus)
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
        if t.follower.is_some() { continue; }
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
        let mut close = None;
        let mut quoted = None;
        egui::TopBottomPanel::bottom("terminals")
            .frame(crate::ui::frame(ctx).inner_margin(0))
            .exact_height(self.terminal_height.value())
            .resizable(false)
            .show(ctx, |ui| {
                crate::background::content(ui);
                if self.terminal_height.resize(ui)
                    && let Err(error) = self.terminal_height.save(&self.paths.desktop)
                {
                    self.error = error.to_string();
                }
                ui.spacing_mut().item_spacing.y = 1.;
                let menu_open = self.terminal_toolbar(ui, &mut quoted);
                if !self.term_show { return; }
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
                let mut focus = None;
                let mut active_pane = None;
                let mut dragged = None;
                #[cfg(feature = "qa-input")]
                let inspect = ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::new("qa-terminal-status")));
                #[cfg(feature = "qa-input")]
                let mut views = Vec::new();
                let total: f32 = tab.iter().map(|t| t.weight).sum();
                let width = ui.available_width().max(1.);
                let split_tab = tab.len() > 1;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    for (k, t) in tab.iter_mut().enumerate() {
                        t.active_in_tab = k == self.term_pane;
                        let size = egui::vec2((width * t.weight / total).max(1.), ui.available_height().max(24.));
                        let (_, mut rect) = ui.allocate_space(size);
                        let column = rect;
                        if k > 0 { rect.min.x += 1.; }
                        let mut header_focused = false;
                        if split_tab {
                            let mut header = rect;
                            header.max.y = (rect.top() + 24.).min(rect.bottom());
                            let (select, clicked_close) = controls::pane_header(ui, l, t, header, k == self.term_pane, k);
                            header_focused = select;
                            if clicked_close { close = Some(k); }
                            rect.min.y = header.bottom();
                        }
                        let exit = t.exit_code().map(|code| exit_message(l, code));
                        let (r, _cell, wants_focus) = pane(
                            ui,
                            t,
                            rect,
                            &mut self.terminal_font_used,
                            k == self.term_pane && self.term_focus,
                            exit.as_deref(),
                            &mut self.error,
                        );
                        if t.finding {
                            let search = search_box::show(ctx, l, t, r.rect, (self.term_tab, k));
                            if k == self.term_pane {
                                search_owns_keys = search;
                                if !t.finding {
                                    r.request_focus();
                                    self.term_focus = true;
                                }
                            }
                        }
                        #[cfg(feature = "qa-input")]
                        {
                            crate::qa_input::target_widget(ui, &r, &format!("Terminal pane {}", k + 1));
                            if let Some(needle) = &inspect {
                                let rect = r.rect;
                                let cell = _cell;
                                let (rows, columns) = t.view().size;
                                let history_rows = t.view().history_rows;
                                let scrollback = t.view().scrollback;
                                views.push(serde_json::json!({"historyRows":history_rows,"scrollback":scrollback,"geometry":{"rect":[rect.left(),rect.top(),rect.width(),rect.height()],"cell":[cell.x,cell.y],"rows":rows,"columns":columns},"exit":exit,"visibleText": t.view().contains_text(needle), "selection":t.selected_text(),"match":t.found,"query":t.query,"finding":t.finding,"profile":t.profile.id}));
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
                        if header_focused || wants_focus || r.clicked() || r.drag_started() { focus = Some((k, r)); }
                        if k > 0 {
                            let edge = egui::Rect::from_center_size(column.left_center(), egui::vec2(6., column.height()));
                            let divider = ui.interact(edge, t.ui_id.with("split-divider"), Sense::drag())
                                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                            ui.painter().vline(column.left() + 0.5, column.y_range(), ui.visuals().widgets.noninteractive.bg_stroke);
                            if divider.hovered() || divider.dragged() {
                                ui.painter().rect_filled(edge, 0, ui.visuals().selection.stroke.color.gamma_multiply(0.45));
                            }
                            #[cfg(feature = "qa-input")]
                            crate::qa_input::target_widget(ui, &divider, &format!("Resize terminal split {k}"));
                            if divider.dragged() {
                                dragged = Some((k, ui.input(|i| i.pointer.delta().x) * total / width));
                            }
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
                if let Some((k, response)) = focus {
                    self.term_pane = k;
                    for (i, pane) in tab.iter_mut().enumerate() { pane.active_in_tab = i == k; }
                    self.term_focus = true;
                    response.request_focus();
                    active_pane = Some(response);
                }
                if self.term_focus
                    && let Some(t) = tab.get_mut(self.term_pane)
                    && !search_owns_keys
                    && !menu_open
                    && close.is_none()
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
                    if t.follower.is_none() { keys::prepare_events(ctx, t); }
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
        if let Some(index) = close {
            self.close_terminal_pane(ctx, index);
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
