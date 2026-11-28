//! An expanded diff shares the file list's vertical scrollbar. Only visible lines are laid out.
use super::expanded::FileView;
use crate::{
    app::Lang,
    git::{Change, Patch},
};
use eframe::egui::{self, RichText, Ui};

pub(crate) enum Action {
    StageFile,
    OpenInEditor,
    RevealInFolder,
    StageHunk(usize),
    AddLine { line: u32, content: String },
    SaveComment,
    QuoteComment,
}

pub(crate) fn show(
    ui: &mut Ui,
    row: &Change,
    staged: bool,
    file: &mut FileView,
    split: bool,
    lang: Lang,
) -> Option<Action> {
    let mut action = None;
    if !file.error.is_empty() {
        ui.weak(&file.error);
    }
    let Some(patch) = &file.patch else {
        if file.error.is_empty() {
            ui.weak(lang.t("Loading diff…", "正在加载差异…", "Загрузка различий…"));
        }
        return None;
    };
    if patch.hunks.is_empty() {
        if patch
            .text
            .lines()
            .any(|line| line.starts_with("Binary files "))
        {
            ui.weak(lang.t("Binary file", "二进制文件", "Двоичный файл"));
        } else if let Some(previous) = &row.previous {
            ui.weak(format!("{} → {}", previous.display(), row.path.display()));
        } else {
            ui.weak(lang.t("No text diff", "无文本差异", "Нет текстовых изменений"));
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            for k in 0..patch.hunks.len() {
                let what = if staged {
                    lang.t("Unstage hunk", "取消暂存块", "Убрать блок")
                } else {
                    lang.t("Stage hunk", "暂存块", "В индекс")
                };
                let label = format!("{what} {}", k + 1);
                let response = ui.add_enabled(file.fresh, egui::Button::new(&label).small());
                #[cfg(feature = "qa-input")]
                if response.enabled() && response.rect.intersects(ui.clip_rect()) {
                    crate::qa_input::target_widget(ui, &response, &label);
                    crate::qa_input::target_widget(
                        ui,
                        &response,
                        &format!(
                            "Review {} {} hunk {}",
                            group(staged),
                            row.path.display(),
                            k + 1
                        ),
                    );
                }
                if response.clicked() {
                    action = Some(Action::StageHunk(k));
                }
            }
        });
    }
    ui.add(
        egui::TextEdit::singleline(&mut file.note)
            .hint_text(lang.t("Review comment", "审查意见", "Комментарий"))
            .desired_width(f32::INFINITY),
    );
    if let Some((line, old, _)) = file.anchor {
        ui.small(format!(
            "{}:{line} {}",
            row.path.display(),
            if old { "(old)" } else { "" }
        ));
    }
    if !file.note.trim().is_empty() {
        ui.horizontal(|ui| {
            if ui
                .small_button(lang.t("Save comment", "保存意见", "Сохранить комментарий"))
                .clicked()
            {
                action = Some(Action::SaveComment);
            }
            if ui
                .small_button(lang.t("Add comment to chat", "将意见添加到对话", "Добавить в чат"))
                .clicked()
            {
                action = Some(Action::QuoteComment);
            }
        });
    }
    if !patch.hunks.is_empty() {
        action = lines(ui, row, staged, patch, split, &mut file.anchor, lang).or(action);
    }
    action
}

#[cfg(feature = "qa-input")]
fn group(staged: bool) -> &'static str {
    if staged { "Staged" } else { "Unstaged" }
}

fn lines(
    ui: &mut Ui,
    _row: &Change,
    _staged: bool,
    patch: &Patch,
    split: bool,
    anchor: &mut Option<(u32, bool, Option<usize>)>,
    lang: Lang,
) -> Option<Action> {
    let mut action = None;
    let palette = crate::theme::current(ui.ctx());
    let height = ui.fonts_mut(|f| f.row_height(&egui::FontId::monospace(12.)));
    let spacing = ui.spacing().item_spacing.y;
    let stride = height + spacing;
    let header = patch.lines.partition_point(|line| line.hunk.is_none());
    let start = if split {
        patch
            .sides
            .partition_point(|(a, b)| a.or(*b).is_some_and(|i| i < header))
    } else {
        header
    };
    let count = (if split {
        patch.sides.len()
    } else {
        patch.lines.len()
    }) - start;
    if count == 0 {
        return None;
    }
    egui::ScrollArea::horizontal()
        .id_salt("diff-lines")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let (_, area) = ui.allocate_space(egui::vec2(
                ui.available_width(),
                (stride * count as f32 - spacing).max(0.),
            ));
            let clip = area.intersect(ui.clip_rect());
            if !clip.is_positive() {
                return;
            }
            let first = (((clip.top() - area.top()) / stride).floor() as usize).min(count);
            let end = (((clip.bottom() - area.top()) / stride).ceil() as usize + 1).min(count);
            let mut bounds = area;
            bounds.min.y += stride * first as f32;
            let mut visible = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("visible-lines")
                    .max_rect(bounds),
            );
            visible.skip_ahead_auto_ids(first);
            let mut draw = |ui: &mut Ui, item: Option<usize>, prefer_old: bool| {
                let Some(i) = item else {
                    ui.label(RichText::new(" ").monospace().size(12.));
                    return;
                };
                let line = &patch.lines[i];
                let number = if prefer_old {
                    line.old.or(line.new)
                } else {
                    line.new.or(line.old)
                };
                let content = &patch.text[line.range.clone()];
                let label = match number {
                    Some(n) => format!("   {n:>4}  {content}"),
                    None => content.to_owned(),
                };
                let mut text = RichText::new(label).monospace().size(12.);
                if content.starts_with('+') {
                    text = text.color(palette.added);
                } else if content.starts_with('-') {
                    text = text.color(palette.removed);
                }
                let response = ui.add(egui::Label::new(text).extend().sense(egui::Sense::click()));
                #[cfg(feature = "qa-input")]
                if content.starts_with("+PI_") && response.rect.intersects(ui.clip_rect()) {
                    let point = response.rect.intersect(ui.clip_rect()).center();
                    crate::qa_input::target(
                        ui.ctx(),
                        &format!(
                            "Review {} {} line {content}",
                            group(_staged),
                            _row.path.display()
                        ),
                        point,
                    );
                    if content == "+PI_STAGE_A" {
                        crate::qa_input::target(
                            ui.ctx(),
                            &format!("Review {} PI_STAGE_A", group(_staged)),
                            point,
                        );
                    }
                }
                let old = (prefer_old && line.old.is_some()) || line.new.is_none();
                if let Some(line) = number {
                    // Use the leading cells of the existing diff row to keep row heights and
                    // the file list's virtual-scroll calculations identical in both layouts.
                    let rect =
                        egui::Rect::from_min_size(response.rect.min, egui::vec2(18., height));
                    let add = ui.interact(rect, response.id.with("add-line"), egui::Sense::click());
                    let hint = lang.t(
                        "Add line to chat",
                        "将此行添加到对话",
                        "Добавить строку в чат",
                    );
                    add.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, hint)
                    });
                    if response.contains_pointer() || add.contains_pointer() || add.has_focus() {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "+",
                            egui::FontId::monospace(12.),
                            ui.visuals().hyperlink_color,
                        );
                    }
                    #[cfg(feature = "qa-input")]
                    if rect.intersects(ui.clip_rect()) {
                        crate::qa_input::target_widget(
                            ui,
                            &add,
                            &format!(
                                "Review line reference {}:{line} {}",
                                _row.path.display(),
                                if old { "old" } else { "new" }
                            ),
                        );
                    }
                    if add.on_hover_text(hint).clicked() {
                        action = Some(Action::AddLine {
                            line,
                            content: content
                                .strip_prefix(['+', '-', ' '])
                                .unwrap_or(content)
                                .to_owned(),
                        });
                        return;
                    }
                }
                if response.clicked() {
                    *anchor = number.map(|n| (n, old, line.hunk));
                }
            };
            if split {
                egui::Grid::new(visible.id().with("compare"))
                    .min_row_height(height)
                    .striped(true)
                    .start_row(first)
                    .show(&mut visible, |ui| {
                        for &(left, right) in &patch.sides[start + first..start + end] {
                            draw(ui, left, true);
                            draw(ui, right, false);
                            ui.end_row();
                        }
                    });
            } else {
                for i in start + first..start + end {
                    draw(&mut visible, Some(i), false);
                }
            }
            ui.set_min_width(visible.min_rect().width());
        });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn line_ref_gutter_preserves_the_comment_anchor_in_inline_and_split_modes() {
        for split in [false, true] {
            let text = "@@ -2,2 +6,2 @@\n-common old\n+new note\n tail\n".to_owned();
            let lines = crate::review::annotate(&text);
            let sides = crate::review::split_lines(&lines);
            let patch = Patch {
                text,
                lines,
                sides,
                ..Default::default()
            };
            let row = Change {
                path: "a b.rs".into(),
                previous: None,
                index: b' ',
                work: b'M',
            };
            let mut harness = Harness::new_ui_state(
                move |ui, (anchor, reference)| {
                    if let Some(Action::AddLine { line, content }) =
                        super::lines(ui, &row, false, &patch, split, anchor, Lang::En)
                    {
                        *reference = Some((line, content));
                    }
                },
                (None, None),
            );
            harness.run_steps(3);
            harness.get_by_label("      6  +new note").click();
            harness.run_steps(2);
            assert_eq!(harness.state().0, Some((6, false, Some(0))));
            harness
                .get_all_by_label("Add line to chat")
                .next()
                .unwrap()
                .click();
            harness.run_steps(2);
            assert_eq!(harness.state().0, Some((6, false, Some(0))));
            assert_eq!(harness.state().1, Some((2, "common old".into())));
        }
    }
}
