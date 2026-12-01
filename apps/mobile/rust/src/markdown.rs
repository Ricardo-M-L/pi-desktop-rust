//! Keep CommonMark's document semantics while giving top-level code samples a touch-sized copy action.
use eframe::egui::{self, RichText, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

pub(crate) fn show(ui: &mut Ui, cache: &mut CommonMarkCache, text: &str, chinese: bool) {
    let start = ui.output(|out| out.commands.len());
    let mut consumed = 0;
    if text.contains("```") || text.contains("~~~") {
        let parser = Parser::new_ext(text, Options::all());
        // References and footnotes may resolve across a block boundary.
        if parser.reference_definitions().iter().next().is_none() && !text.contains("[^") {
            let mut depth = 0;
            let mut block = None;
            for (event, range) in parser.into_offset_iter() {
                match event {
                    Event::Start(tag) => {
                        if depth == 0
                            && let Tag::CodeBlock(CodeBlockKind::Fenced(lang)) = tag
                        {
                            standard(ui, cache, &text[consumed..range.start]);
                            block = Some((lang, String::new()));
                        }
                        depth += 1;
                    }
                    Event::Text(span) => {
                        if let Some((_, code)) = &mut block {
                            code.push_str(&span);
                        }
                    }
                    Event::End(end) => {
                        depth -= 1;
                        if end == TagEnd::CodeBlock
                            && let Some((lang, code)) = block.take()
                        {
                            code_block(ui, &lang, &code, chinese);
                            consumed = range.end;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    standard(ui, cache, &text[consumed..]);
    ui.output_mut(|out| {
        if out.commands.len() == start {
            return;
        }
        // Relative links belong to the remote desktop workspace.
        let mut suffix = out.commands.split_off(start);
        suffix.retain(|cmd| match cmd {
            egui::OutputCommand::OpenUrl(link) => {
                link.url.split_once(':').is_some_and(|(scheme, _)| {
                    ["http", "https", "mailto"]
                        .iter()
                        .any(|s| scheme.eq_ignore_ascii_case(s))
                })
            }
            _ => true,
        });
        out.commands.append(&mut suffix);
    });
}

fn standard(ui: &mut Ui, cache: &mut CommonMarkCache, text: &str) {
    if !text.trim().is_empty() {
        ui.scope(|ui| {
            ui.spacing_mut().button_padding.y = 2.;
            CommonMarkViewer::new().show(ui, cache, text);
        });
    }
}

fn code_block(ui: &mut Ui, info: &str, code: &str, chinese: bool) {
    let visuals = ui.visuals();
    let border = visuals.widgets.noninteractive.bg_stroke;
    egui::Frame::new()
        .fill(visuals.code_bg_color)
        .stroke(border)
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let language = info.split_whitespace().next().unwrap_or(if chinese {
                    "代码"
                } else {
                    "Code"
                });
                ui.label(
                    RichText::new(language)
                        .small()
                        .monospace()
                        .color(ui.visuals().weak_text_color()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if chinese { "复制" } else { "Copy" };
                    if ui
                        .add(egui::Button::new(RichText::new(label).size(13.)).frame(false))
                        .clicked()
                    {
                        ui.ctx()
                            .copy_text(code.strip_suffix('\n').unwrap_or(code).to_owned());
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::horizontal()
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(code.strip_suffix('\n').unwrap_or(code)).monospace(),
                        )
                        .extend()
                        .selectable(true),
                    );
                });
        });
}
