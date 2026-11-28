//! Pending steering messages arrive before follow-ups, irrespective of submission order.
use crate::{app::Lang, conversation::Chat};
use eframe::egui::{self, RichText, TextStyle, Ui};

fn visible_height(chat: &Chat, ui: &Ui) -> f32 {
    let spacing = ui.spacing().item_spacing.y;
    (ui.text_style_height(&TextStyle::Monospace) + spacing) * chat.queued.len().min(3) as f32
        - spacing
}

pub fn height(chat: &Chat, ui: &Ui) -> f32 {
    if chat.queued.is_empty() {
        return 0.;
    }
    visible_height(chat, ui)
        + 2. * ui.text_style_height(&TextStyle::Small)
        + 3. * ui.spacing().item_spacing.y
}

fn preview(text: &str) -> String {
    let mut line = String::new();
    let mut characters = 0;
    for (index, word) in text.split_whitespace().enumerate() {
        for c in (index > 0).then_some(' ').into_iter().chain(word.chars()) {
            if characters == 120 {
                line.push('…');
                return line;
            }
            line.push(c);
            characters += 1;
        }
    }
    line
}

pub fn show(ui: &mut Ui, chat: &Chat, l: Lang) {
    let total = chat.queued.len();
    if total == 0 {
        return;
    }
    ui.small(format!("{total} {}", l.t("queued", "条排队", "в очереди")));
    let row_height = ui.text_style_height(&TextStyle::Monospace);
    egui::ScrollArea::vertical()
        .id_salt(("queued-messages", &chat.root, &chat.file))
        .max_height(visible_height(chat, ui))
        .show_rows(ui, row_height, total, |ui, range| {
            for index in range {
                let kind = if index < chat.steering_count {
                    l.t("steer", "转向", "уточнение")
                } else {
                    l.t("queued", "排队", "в очереди")
                };
                let label = format!("{kind} · {}", preview(&chat.queued[index]));
                ui.add(egui::Label::new(RichText::new(label).monospace()).truncate());
            }
        });
    ui.add(
        egui::Label::new(
            RichText::new(l.t(
                "Alt+↑ to edit queued messages · Esc to restore and stop",
                "Alt+↑ 拉回输入框 · Esc 拉回并停止",
                "Alt+↑ вернуть в поле ввода · Esc вернуть и остановить",
            ))
            .small()
            .weak(),
        )
        .truncate(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_preview_collapses_whitespace_and_keeps_unicode_whole() {
        assert_eq!(preview("  三\n 条 \t消息 "), "三 条 消息");
        assert_eq!(preview(&"β".repeat(120)), "β".repeat(120));
        assert_eq!(preview(&"啊".repeat(123)), format!("{}…", "啊".repeat(120)));
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod queue_tests;
