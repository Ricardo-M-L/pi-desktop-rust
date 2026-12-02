//! Render fenced samples with an explicit language and copy action on both Rust clients.
use eframe::egui::{self, RichText, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

pub(crate) fn show(
    ui: &mut Ui,
    cache: &mut CommonMarkCache,
    text: &str,
    unnamed: &str,
    copy: &str,
) {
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
                            ui.push_id(range.start, |ui| {
                                if lang.trim() != "pi-ui" || !rich_block(ui, &code, copy) {
                                    code_block(ui, &lang, &code, unnamed, copy);
                                }
                            });
                            consumed = range.end;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    standard(ui, cache, &text[consumed..]);
}

#[derive(Default)]
struct ParseBlock;

impl egui::cache::ComputerMut<&str, Option<std::sync::Arc<serde_json::Value>>> for ParseBlock {
    fn compute(&mut self, raw: &str) -> Option<std::sync::Arc<serde_json::Value>> {
        let block: serde_json::Value = serde_json::from_str(raw).ok()?;
        (block["component"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
            && block["props"].is_object())
        .then(|| std::sync::Arc::new(block))
    }
}

fn rich_block(ui: &mut Ui, raw: &str, copy: &str) -> bool {
    let Some(block) = ui.memory_mut(|m| {
        m.caches
        .cache::<egui::cache::FrameCache<Option<std::sync::Arc<serde_json::Value>>, ParseBlock>>()
        .get(raw)
    }) else {
        return false;
    };
    let name = block["id"]
        .as_str()
        .unwrap_or_else(|| block["component"].as_str().unwrap());
    let state = ui.id().with(("pi-ui", name, block["component"].as_str()));
    let previous = ui.data(|data| data.get_temp::<std::sync::Arc<serde_json::Value>>(state));
    let visuals = ui.visuals();
    let patch = egui::Frame::new()
        .fill(visuals.faint_bg_color)
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(12)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width().max(0.));
            crate::pi_ui_blocks::show(ui, name, &block, previous.as_deref(), copy)
        })
        .inner;
    if let Some(serde_json::Value::Object(patch)) = patch {
        let mut data = previous.unwrap_or_else(|| std::sync::Arc::new(serde_json::json!({})));
        std::sync::Arc::make_mut(&mut data)
            .as_object_mut()
            .unwrap()
            .extend(patch);
        ui.data_mut(|store| store.insert_temp(state, data));
    }
    true
}

fn standard(ui: &mut Ui, cache: &mut CommonMarkCache, text: &str) {
    if !text.trim().is_empty() {
        ui.scope(|ui| {
            ui.spacing_mut().button_padding.y = 2.;
            CommonMarkViewer::new().show(ui, cache, text);
        });
    }
}

fn code_block(ui: &mut Ui, info: &str, code: &str, unnamed: &str, copy: &str) {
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
                let language = info.split_whitespace().next().unwrap_or(unnamed);
                ui.label(
                    RichText::new(language)
                        .small()
                        .monospace()
                        .color(ui.visuals().weak_text_color()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new(RichText::new(copy).size(13.)).frame(false))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_renders_visual_answers_and_keeps_invalid_source_copyable() {
        use egui_kittest::{Harness, kittest::Queryable};
        let text = concat!(
            "Results\n\n```pi-ui\n",
            r#"{"component":"data-table","id":"values","props":{"title":"Timings","columns":[{"key":"ms","label":"Latency","type":"number"}],"rows":[{"ms":20},{"ms":10}]}}"#,
            "\n```\n\n```pi-ui\n{invalid\n```"
        );
        let mut h = Harness::builder()
            .with_size(egui::vec2(350., 650.))
            .build_ui_state(
                |ui, cache| show(ui, cache, text, "Code", "Copy"),
                CommonMarkCache::default(),
            );
        h.get_by_label("Timings");
        h.get_by_label("{invalid");
        h.get_by_label("Latency").click();
        h.run_steps(3);
        h.get_by_label("Latency ↑");
    }

    #[test]
    fn copy_uses_the_contents_of_the_selected_fence_including_blank_lines() {
        let ctx = egui::Context::default();
        let mut cache = CommonMarkCache::default();
        let mut frame = |events| {
            ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                    show(ui, &mut cache,
                        "First\n\n```sh\necho one\n```\n\nSecond\n\n~~~rust\nfn main() {\n\n}\n~~~",
                        "代码", "复制");
                });
                },
            )
        };
        let mut buttons: Vec<_> = frame(vec![])
            .shapes
            .iter()
            .filter_map(|entry| {
                if let egui::Shape::Text(t) = &entry.shape
                    && t.galley.text() == "复制"
                {
                    Some(t.pos + t.galley.size() / 2.)
                } else {
                    None
                }
            })
            .collect();
        buttons.sort_by(|a, b| a.y.total_cmp(&b.y));
        assert_eq!(buttons.len(), 2);
        for (pos, expected) in buttons.into_iter().zip(["echo one", "fn main() {\n\n}"]) {
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(pos), click(true)]);
            let result = frame(vec![click(false)]);
            assert!(result.platform_output.commands.iter().any(|command|
                matches!(command, egui::OutputCommand::CopyText(value) if value == expected)));
        }
    }
}
