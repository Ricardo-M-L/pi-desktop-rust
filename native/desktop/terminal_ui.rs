use crate::{app::App, ui::attempt};
use eframe::egui::{self, Color32, Event, FontId, Key, Sense};
impl App {
    pub fn terminal_ui(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        let mut close = false;
        egui::TopBottomPanel::bottom("terminals")
            .default_height(210.)
            .height_range(95.0..=640.0)
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for i in 0..self.terminals.len() {
                        if ui
                            .selectable_label(
                                i == self.term_tab,
                                format!("{} {}", l.t("Terminal", "终端", "Терминал"), i + 1),
                            )
                            .clicked()
                        {
                            self.term_tab = i;
                            self.term_pane = 0;
                            self.term_focus = true;
                        }
                    }
                    if ui.small_button("+").clicked() {
                        attempt!(self, self.terminal(ctx, false));
                    }
                    if ui.small_button("◫").on_hover_text("Split right").clicked() {
                        attempt!(self, self.terminal(ctx, true));
                    }
                    if ui.small_button("×").on_hover_text("Close pane").clicked() {
                        close = true;
                    }
                    if ui.small_button("⌄").on_hover_text("Hide").clicked() {
                        self.term_show = false;
                        self.term_focus = false;
                    }
                });
                let Some(tab) = self.terminals.get_mut(self.term_tab) else {
                    return;
                };
                let mut focus = None;
                let gaps = ui.spacing().item_spacing.x;
                let width = (ui.available_width() - gaps * (tab.len().saturating_sub(1) as f32))
                    / tab.len().max(1) as f32;
                ui.horizontal_top(|ui| {
                    for (k, t) in tab.iter_mut().enumerate() {
                        let size = egui::vec2(width.max(10.), ui.available_height().max(24.));
                        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                        if resp.clicked() {
                            focus = Some(k);
                            resp.request_focus();
                        }
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(rect, 3, Color32::from_rgb(25, 27, 30));
                        let font = FontId::monospace(13.);
                        let unit = ui.fonts_mut(|f| f.glyph_width(&font, 'M'));
                        let row_height = ui.fonts_mut(|f| f.row_height(&font));
                        let _ = t.resize(
                            ((size.y - 8.) / row_height) as u16,
                            ((size.x - 10.) / unit) as u16,
                        );
                        painter.text(
                            rect.left_top() + egui::vec2(5., 4.),
                            egui::Align2::LEFT_TOP,
                            t.text(),
                            font,
                            Color32::from_rgb(223, 224, 226),
                        );
                        if t.finished() && self.term_pane == k {
                            close = true;
                        }
                    }
                });
                if let Some(k) = focus {
                    self.term_pane = k;
                    self.term_focus = true;
                }
                if self.term_focus {
                    if let Some(t) = tab.get_mut(self.term_pane) {
                        for event in ctx.input(|i| i.events.clone()) {
                            let bytes = match event {
                                Event::Text(s) | Event::Paste(s) => s.into_bytes(),
                                Event::Key {
                                    pressed: true,
                                    key,
                                    modifiers: m,
                                    ..
                                } => {
                                    if m.command && !m.ctrl {
                                        continue;
                                    }
                                    if m.ctrl && key == Key::Backtick
                                        || m.shift && (m.ctrl || m.command) && key == Key::W
                                    {
                                        continue;
                                    }
                                    if m.ctrl {
                                        let key = key.name().as_bytes();
                                        if key.len() == 1 && key[0].is_ascii_alphabetic() {
                                            vec![key[0].to_ascii_uppercase() - 64]
                                        } else {
                                            continue;
                                        }
                                    } else {
                                        match key {
                                            Key::Enter => b"\r".to_vec(),
                                            Key::Backspace => vec![127],
                                            Key::Tab => b"\t".to_vec(),
                                            Key::Escape => vec![27],
                                            Key::ArrowUp => b"\x1b[A".to_vec(),
                                            Key::ArrowDown => b"\x1b[B".to_vec(),
                                            Key::ArrowLeft => b"\x1b[D".to_vec(),
                                            Key::ArrowRight => b"\x1b[C".to_vec(),
                                            Key::Home => b"\x1b[H".to_vec(),
                                            Key::End => b"\x1b[F".to_vec(),
                                            Key::Delete => b"\x1b[3~".to_vec(),
                                            _ => continue,
                                        }
                                    }
                                }
                                _ => continue,
                            };
                            if let Err(e) = t.send(&bytes) {
                                self.error = e.to_string();
                            }
                        }
                    }
                }
            });
        if close && !self.terminals.is_empty() {
            self.close_pane();
        }
    }
}
