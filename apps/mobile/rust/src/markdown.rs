use eframe::egui::{self, Ui};
use egui_commonmark::CommonMarkCache;
#[path = "../../../../native/desktop/markdown_blocks.rs"]
mod blocks;

#[derive(Default)]
struct References;
impl egui::cache::ComputerMut<&str, Option<std::sync::Arc<str>>> for References {
    fn compute(&mut self, text: &str) -> Option<std::sync::Arc<str>> {
        use pulldown_cmark::{Event, Parser, Tag, TagEnd};
        let mut inside = false;
        let mut out = String::new();
        let mut last = 0;
        for (event, r) in Parser::new(text).into_offset_iter() {
            match event {
                Event::Start(Tag::Link { .. } | Tag::Image { .. }) => inside = true,
                Event::End(TagEnd::Link | TagEnd::Image) => inside = false,
                Event::Code(s)
                    if !inside
                        && crate::workspace_files::Target::link(&s, "").is_some()
                        && !s.contains(['<', '>', '[', ']', '(', ')', '\\']) =>
                {
                    out.push_str(&text[last..r.start]);
                    out.push('[');
                    out.push_str(&text[r.clone()]);
                    out.push_str("](<");
                    out.push_str(&s);
                    out.push_str(">)");
                    last = r.end;
                }
                _ => {}
            }
        }
        if last == 0 {
            return None;
        }
        out.push_str(&text[last..]);
        Some(out.into())
    }
}
pub(crate) fn take_file_link(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| d.remove_temp(egui::Id::new("project-file-link")))
}
pub(crate) fn show(ui: &mut Ui, cache: &mut CommonMarkCache, text: &str, chinese: bool) {
    let start = ui.output(|out| out.commands.len());
    let (code, copy) = if chinese {
        ("代码", "复制")
    } else {
        ("Code", "Copy")
    };
    let linked = if text.contains('`') {
        ui.ctx().memory_mut(|m| {
            m.caches
                .cache::<egui::cache::FrameCache<Option<std::sync::Arc<str>>, References>>()
                .get(text)
        })
    } else {
        None
    };
    blocks::show(ui, cache, linked.as_deref().unwrap_or(text), code, copy);
    let mut local = None;
    ui.output_mut(|out| {
        if out.commands.len() == start {
            return;
        }
        // Relative links belong to the remote desktop workspace.
        let mut suffix = out.commands.split_off(start);
        suffix.retain(|cmd| match cmd {
            egui::OutputCommand::OpenUrl(link) => {
                let external = link.url.split_once(':').is_some_and(|(scheme, _)| {
                    ["http", "https", "mailto"]
                        .iter()
                        .any(|s| scheme.eq_ignore_ascii_case(s))
                });
                if !external {
                    local = Some(link.url.clone())
                }
                external
            }
            _ => true,
        });
        out.commands.append(&mut suffix);
    });
    if let Some(path) = local {
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new("project-file-link"), path));
    }
}
