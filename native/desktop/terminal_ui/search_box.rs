use crate::{app::Lang, terminal::Terminal};
use eframe::egui::{self, Key, Modifiers};

/// Show the search controls over this pane without reallocating any PTY cells.
pub(super) fn show(
    ctx: &egui::Context,
    lang: Lang,
    terminal: &mut Terminal,
    pane: egui::Rect,
    location: (usize, usize),
) -> bool {
    let id = egui::Id::new(("terminal-find", location));
    let anchor = pane.right_top() + egui::vec2(-12., 8.);
    egui::Area::new(id.with("overlay"))
        .order(egui::Order::Foreground)
        .movable(false)
        .fade_in(false)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(anchor)
        .constrain_to(pane)
        .default_size(egui::vec2(248., 26.))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let active = ui.memory(|memory| memory.has_focus(id));
                        // egui may already have surrendered the input's focus on Escape.
                        let escape = (active
                            || ui.memory(|memory| memory.had_focus_last_frame(id)))
                            && ui
                                .input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
                        let (back, next) = if active {
                            ui.input_mut(|input| {
                                (
                                    input.consume_key(Modifiers::SHIFT, Key::Enter),
                                    input.consume_key(Modifiers::NONE, Key::Enter),
                                )
                            })
                        } else {
                            (false, false)
                        };
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut terminal.query)
                                .id(id)
                                .desired_width((pane.width() - 112.).clamp(24., 176.))
                                .hint_text(lang.t(
                                    "Find in terminal",
                                    "在终端查找",
                                    "Найти в терминале",
                                )),
                        );
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &field, "Terminal search query");
                        if std::mem::take(&mut terminal.focus_find) {
                            field.request_focus();
                        }
                        let owns_keys = active || field.has_focus() || escape;
                        if field.changed() {
                            terminal.clear_selection();
                        }
                        let previous = ui.small_button("↑").clicked() || back;
                        let forward = ui.small_button("↓").clicked() || next;
                        if previous || forward {
                            terminal.find(previous, false);
                            field.request_focus();
                        }
                        if let Some((index, total)) = terminal.found {
                            ui.label(format!("{index}/{total}"));
                        }
                        if ui.small_button("×").clicked() || escape {
                            terminal.finding = false;
                            field.surrender_focus();
                        }
                        owns_keys
                    })
                    .inner
                })
                .inner
        })
        .inner
}
