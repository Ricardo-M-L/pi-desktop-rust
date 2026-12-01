use eframe::egui::{self, Ui};
use egui_commonmark::CommonMarkCache;
#[path = "../../../../native/desktop/markdown_blocks.rs"]
mod blocks;

pub(crate) fn show(ui: &mut Ui, cache: &mut CommonMarkCache, text: &str, chinese: bool) {
    let start = ui.output(|out| out.commands.len());
    let (code, copy) = if chinese {
        ("代码", "复制")
    } else {
        ("Code", "Copy")
    };
    blocks::show(ui, cache, text, code, copy);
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
