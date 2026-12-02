use super::{Browser, Lang, target};
use crate::browser::address::{Kind, Suggestion, suggestions};
use crate::browser_store::BLANK;
use eframe::egui::{self, Color32, FontId, Key, Modifiers, Ui};
use std::sync::Arc;

pub(super) enum Pick {
    Tab(u64),
    Url(String),
}

pub(super) fn short_url(url: &str) -> &str {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
}

pub(super) fn text_line(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        FontId::proportional(size),
        color,
    );
    job.wrap.max_rows = 1;
    job.wrap.max_width = width.max(1.);
    job.wrap.break_anywhere = true;
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

fn title(row: &Suggestion, l: Lang) -> String {
    match row.kind {
        Kind::Open => format!("{} {}", l.t("Open", "打开", "Открыть"), short_url(&row.url)),
        Kind::Search => format!("{} “{}”", l.t("Search for", "搜索", "Найти"), row.title),
        _ if row.title.is_empty() => short_url(&row.url).to_owned(),
        _ => row.title.clone(),
    }
}

pub(super) fn search_icon(ui: &Ui, center: egui::Pos2, color: Color32) {
    let pen = egui::Stroke::new(1.2_f32, color);
    ui.painter()
        .circle_stroke(center - egui::vec2(1.3, 1.3), 3.8, pen);
    ui.painter().line_segment(
        [center + egui::vec2(1.4, 1.4), center + egui::vec2(5., 5.)],
        pen,
    );
}

fn option(ui: &mut Ui, row: &Suggestion, selected: bool, l: Lang) -> egui::Response {
    let name = title(row, l);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &name)
    });
    target(ui, &response, &name);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::ListBoxOption);
        node.clear_toggled();
        node.set_selected(selected);
    });
    let v = ui.visuals();
    if selected || response.hovered() {
        ui.painter().rect_filled(
            rect,
            4.,
            if selected {
                v.selection.bg_fill
            } else {
                v.widgets.hovered.weak_bg_fill
            },
        );
    }
    let text = v.text_color();
    let weak = v.weak_text_color();
    let (glyph, detail) = match row.kind {
        Kind::Search => ("", ""),
        Kind::Open => ("↗", ""),
        Kind::Tab(_) => ("▣", l.t("Switch to tab", "切换标签页", "К вкладке")),
        Kind::Bookmark => ("☆", l.t("Bookmark", "书签", "Закладка")),
        Kind::DevServer => (">_", l.t("Local server", "本地服务", "Локальный сервер")),
        Kind::History => ("", short_url(&row.url)),
    };
    let center = rect.left_center() + egui::vec2(13., 0.);
    match row.kind {
        Kind::Search => search_icon(ui, center, weak),
        Kind::History => {
            let pen = egui::Stroke::new(1.1_f32, weak);
            ui.painter().circle_stroke(center, 5., pen);
            ui.painter()
                .line_segment([center - egui::vec2(0., 3.), center], pen);
            ui.painter()
                .line_segment([center, center + egui::vec2(2.5, 1.5)], pen);
        }
        _ => {
            ui.painter().text(
                center,
                egui::Align2::CENTER_CENTER,
                glyph,
                FontId::proportional(13.),
                weak,
            );
        }
    }
    let detail = text_line(ui, detail, 11., weak, rect.width() * 0.39);
    let right = rect.right() - 8. - detail.size().x;
    let text_galley = text_line(ui, &name, 12.5, text, right - rect.left() - 36.);
    ui.painter().galley(
        egui::pos2(
            rect.left() + 27.,
            rect.center().y - text_galley.size().y * 0.5,
        ),
        text_galley,
        text,
    );
    ui.painter().galley(
        egui::pos2(right, rect.center().y - detail.size().y * 0.5),
        detail,
        weak,
    );
    response
        .on_hover_text(&row.url)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl Browser {
    pub(super) fn address_field(
        &mut self,
        ui: &mut Ui,
        index: usize,
        l: Lang,
        engine: Option<&str>,
    ) -> Option<Pick> {
        let tab = &mut self.tabs[index];
        let id = egui::Id::new(("browser-address", tab.id));
        let label = l.t("Address or search", "地址或搜索", "Адрес или поиск");
        let request = std::mem::take(&mut self.edit_address);
        let editing = self.address_box.owner == Some(tab.id);
        let owns_keys = ui.memory(|m| {
            m.has_focus(id) || editing && m.focused().is_none() && m.had_focus_last_frame(id)
        });
        let (mut enter, mut escape, mut step) = (false, false, 0isize);
        if owns_keys && editing {
            ui.input_mut(|i| {
                enter = i.consume_key(Modifiers::NONE, Key::Enter);
                escape = i.consume_key(Modifiers::NONE, Key::Escape);
                if !self.address_box.rows.is_empty() {
                    if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                        step = 1;
                    }
                    if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                        step = -1;
                    }
                }
            });
        }
        if request && !editing {
            tab.address = if tab.url == BLANK {
                String::new()
            } else {
                tab.url.clone()
            };
        }
        let mut display;
        let buffer = if editing || request || owns_keys {
            &mut tab.address
        } else {
            display = if tab.url == BLANK {
                String::new()
            } else {
                short_url(&tab.url).to_owned()
            };
            &mut display
        };
        let mut field = egui::TextEdit::singleline(buffer)
            .id(id)
            .hint_text(label)
            .background_color(ui.visuals().faint_bg_color)
            .desired_width((ui.available_width() - 35.).max(70.))
            .show(ui);
        let response = field.response.clone();
        target(ui, &response, label);
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(egui::accesskit::Role::EditableComboBox);
            node.set_auto_complete(egui::accesskit::AutoComplete::List);
            node.set_has_popup(egui::accesskit::HasPopup::Listbox);
            node.set_expanded(false);
        });
        let field_focused = ui.memory(|m| m.has_focus(id));
        if request || !editing && (response.gained_focus() || field_focused) {
            if !editing && !response.changed() {
                tab.address = if tab.url == BLANK {
                    String::new()
                } else {
                    tab.url.clone()
                };
            }
            response.request_focus();
            field
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(tab.address.chars().count()),
                )));
            field.state.store(ui.ctx(), id);
            self.address_box.owner = Some(tab.id);
            self.address_box.selected = 0;
            self.address_box.dirty = true;
            ui.ctx().request_repaint();
        }
        if self.address_box.owner != Some(tab.id) {
            return None;
        }
        if escape {
            tab.address = if tab.url == BLANK {
                String::new()
            } else {
                tab.url.clone()
            };
            self.address_box.dismiss();
            response.surrender_focus();
            return None;
        }
        let inside = ui.input(|i| i.pointer.interact_pos()).is_some_and(|pos| {
            self.address_box
                .bounds
                .is_some_and(|rect| rect.contains(pos))
        });
        if !request && !field_focused && !enter && !inside {
            self.address_box.dismiss();
            return None;
        }
        if !request
            && ui.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !response.rect.contains(p))
            })
            && !inside
        {
            self.address_box.dismiss();
            return None;
        }
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    vertical_arrows: true,
                    horizontal_arrows: true,
                    escape: true,
                    ..Default::default()
                },
            )
        });
        if response.changed() {
            self.address_box.selected = 0;
            self.address_box.dirty = true;
        }
        let refresh = std::mem::take(&mut self.address_box.dirty);
        if refresh {
            let tab = &self.tabs[index];
            self.address_box.rows = suggestions(
                &tab.address,
                engine,
                &self.tabs,
                tab.id,
                self.bookmarks.as_deref().unwrap_or_default(),
                &self.address_box.servers,
                &self.history.entries,
            );
        }
        let state = &mut self.address_box;
        let count = state.rows.len();
        let mut pick = None;
        if count > 0 {
            state.selected =
                (state.selected.min(count - 1) as isize + step).rem_euclid(count as isize) as usize;
            if enter {
                pick = Some(state.selected);
            }
            let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
            let popup = egui::Popup::from_response(&response)
                .id(id.with("options"))
                .open(true)
                .gap(3.)
                .width(response.rect.width())
                .show(|ui| {
                    ui.set_width((response.rect.width() - 12.).max(65.));
                    ui.spacing_mut().item_spacing.y = 0.;
                    let list = ui.unique_id();
                    ui.ctx().accesskit_node_builder(list, |node| {
                        node.set_role(egui::accesskit::Role::ListBox)
                    });
                    ui.ctx().accesskit_node_builder(id, |node| {
                        node.set_expanded(true);
                        node.push_controlled(list.value().into());
                    });
                    for (n, row) in state.rows.iter().enumerate() {
                        let r = option(ui, row, state.selected == n, l);
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(
                            ui,
                            &r,
                            &format!("Address suggestion {}", n + 1),
                        );
                        if r.hovered() && pointer_moved && state.selected != n {
                            state.selected = n;
                            ui.ctx().request_repaint();
                        }
                        if state.selected == n {
                            ui.ctx().accesskit_node_builder(id, |node| {
                                node.set_active_descendant(r.id.value().into())
                            });
                        }
                        if r.clicked()
                            || r.is_pointer_button_down_on()
                                && ui.input(|i| i.pointer.primary_pressed())
                        {
                            pick = Some(n);
                        }
                    }
                });
            state.bounds = popup.map(|p| p.response.rect);
            #[cfg(feature = "qa-input")]
            if refresh || step != 0 {
                println!(
                    "PI_ADDRESS_OPTIONS {}",
                    serde_json::json!({
                        "query":self.tabs[index].address, "highlight":state.selected,
                        "titles":state.rows.iter().map(|s|s.title.as_str()).collect::<Vec<_>>()
                    })
                );
            }
        } else {
            state.bounds = None;
        }
        let choice = pick
            .map(|n| match &state.rows[n] {
                Suggestion {
                    kind: Kind::Tab(id),
                    ..
                } => Pick::Tab(*id),
                row => Pick::Url(row.url.clone()),
            })
            .or_else(|| {
                let input = self.tabs[index].address.trim();
                (enter && !input.is_empty() && !input.eq_ignore_ascii_case(BLANK))
                    .then(|| Pick::Url(input.to_owned()))
            });
        if choice.is_some() {
            state.dismiss();
            response.surrender_focus();
        }
        choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    #[test]
    fn keyboard_selection_is_exposed_by_the_editable_combobox() {
        let mut browser = Browser::default();
        browser.open(BLANK, false).unwrap();
        browser.bookmarks = Some(vec![
            serde_json::json!({"title":"Coastal map","url":"https://coast.example/"}),
        ]);
        let mut h = Harness::builder()
            .with_size(egui::vec2(520., 300.))
            .build_ui_state(
                |ui, browser| {
                    browser.address_field(ui, 0, Lang::En, None);
                },
                browser,
            );
        h.run_steps(3);
        let field = Role::EditableComboBox;
        assert_eq!(
            h.get_by_role(field).accesskit_node().data().is_expanded(),
            Some(false)
        );
        h.event(egui::Event::Text("coast".into()));
        h.run_steps(3);
        let combo = h
            .get_by_role_and_label(field, "Address or search")
            .accesskit_node();
        let list = h.get_by_role(Role::ListBox);
        assert_eq!(combo.data().controls(), &[list.accesskit_node().id()]);
        assert_eq!(combo.data().is_expanded(), Some(true));
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
        let choice = h
            .get_by_role_and_label(Role::ListBoxOption, "Coastal map")
            .accesskit_node();
        assert_eq!(choice.is_selected(), Some(true));
        assert_eq!(
            h.get_by_role(field)
                .accesskit_node()
                .data()
                .active_descendant(),
            Some(choice.id())
        );
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(h.query_by_role(Role::ListBox).is_none());
        assert_eq!(
            h.get_by_role(field).accesskit_node().data().is_expanded(),
            Some(false)
        );
    }
}
