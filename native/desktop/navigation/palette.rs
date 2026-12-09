use super::{Overlay, bindings::Shortcut, tr};
use crate::{
    app::{App, Dock, Lang},
    notifications::Card,
    preferences::Section,
};
use eframe::egui::{self, Align2, FontId, Key, Sense};
use std::collections::HashSet;

enum Action {
    Settings,
    Composer,
    Dock(Dock),
    Branches,
    Tree,
    Help,
    Waiting(usize),
    Done(Card),
}
struct Item {
    key: String,
    label: String,
    hint: String,
    words: String,
    icon: &'static str,
    action: Action,
}
fn item(
    key: &str,
    label: &str,
    hint: &str,
    words: &str,
    icon: &'static str,
    action: Action,
) -> Item {
    Item {
        key: key.into(),
        label: label.into(),
        hint: hint.into(),
        words: words.into(),
        icon,
        action,
    }
}
fn panel(l: Lang, d: Dock, label: &'static str, words: &str, icon: &'static str) -> Item {
    let name = if l == Lang::Zh {
        format!("打开{}面板", crate::ui::tab_name(&d, l))
    } else {
        tr(l, "commandPalette.openPanel").replace("{{panel}}", tr(l, label))
    };
    item(
        &format!("panel-{}", d.id()),
        &name,
        "",
        words,
        icon,
        Action::Dock(d),
    )
}
impl App {
    fn palette_items(&self) -> Vec<Item> {
        let l = self.lang;
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for (id, c) in self
            .chats
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.dialog.is_empty())
        {
            if out.len() == 6 {
                break;
            }
            if let Some(file) = &c.file {
                if !seen.insert(file) {
                    continue;
                }
                let first = c
                    .history
                    .rows
                    .iter()
                    .find(|r| r.role == "user")
                    .map(|r| r.text.chars().take(180).collect::<String>())
                    .unwrap_or_default();
                out.push(item(
                    &format!("attention-{id}"),
                    c.display_title(l),
                    tr(l, "attention.needsYou"),
                    &format!("{first} {}", out.len() + 1),
                    "MessageSquare",
                    Action::Waiting(id),
                ));
            }
        }
        for card in self.notifications.inbox.cards.iter().filter(|c| c.unread) {
            if out.len() == 6 {
                break;
            }
            if let Some(file) = &card.file
                && seen.insert(file)
            {
                let first = card
                    .chat
                    .and_then(|i| self.chats.get(i))
                    .and_then(|c| c.history.rows.iter().find(|r| r.role == "user"))
                    .map(|r| r.text.chars().take(180).collect::<String>())
                    .unwrap_or_default();
                out.push(item(
                    &format!("notice-{}", card.id),
                    &card.title,
                    tr(l, "attention.done"),
                    &format!("{first} {}", out.len() + 1),
                    "MessageSquare",
                    Action::Done(card.clone()),
                ));
            }
        }
        out.extend([
            item(
                "settings",
                tr(l, "commandPalette.settings"),
                tr(l, "sidebar.settings"),
                tr(l, "commandPalette.keywords.settings"),
                "Settings",
                Action::Settings,
            ),
            item(
                "composer",
                tr(l, "commandPalette.focusComposer"),
                "",
                tr(l, "commandPalette.keywords.composer"),
                "MessageSquare",
                Action::Composer,
            ),
            panel(
                l,
                Dock::Files,
                "panel.files",
                tr(l, "commandPalette.keywords.files"),
                "FolderTree",
            ),
            panel(
                l,
                Dock::Run,
                "panel.run",
                tr(l, "commandPalette.keywords.run"),
                "Activity",
            ),
            panel(
                l,
                Dock::Review,
                "panel.review",
                "review diff git",
                "GitBranch",
            ),
            item(
                "git-switch-branch",
                tr(l, "branches.palette"),
                "",
                tr(l, "commandPalette.keywords.git"),
                "GitBranch",
                Action::Branches,
            ),
            panel(
                l,
                Dock::Tree,
                "panel.tree",
                "tree rewind session",
                "ListTree",
            ),
            panel(l, Dock::Context, "panel.context", "context", "FileSearch"),
        ]);
        if !self.settings && (self.project.is_some() || self.selected.is_some()) {
            out.push(item(
                "session-tree",
                tr(l, "commandPalette.sessionTree"),
                "Esc Esc",
                "tree overlay rewind fork",
                "ListTree",
                Action::Tree,
            ));
        }
        out.push(item(
            "shortcuts",
            tr(l, "commandPalette.shortcuts"),
            &self.navigation.bindings.get(Shortcut::Help).display(),
            tr(l, "commandPalette.keywords.shortcuts"),
            "Keyboard",
            Action::Help,
        ));
        // These two shortcuts were already available in the native activity rail's search.
        out.push(panel(
            l,
            Dock::Browser,
            "panel.browser",
            "browser web",
            "Globe",
        ));
        out.push(panel(
            l,
            Dock::Canvas,
            "panel.canvas",
            "canvas",
            "PanelsTopLeft",
        ));
        out
    }
    fn invoke_palette(&mut self, ctx: &egui::Context, action: Action) -> anyhow::Result<()> {
        match action {
            Action::Tree => {
                self.show_navigation(ctx, Overlay::Tree);
                return Ok(());
            }
            Action::Help => {
                self.show_navigation(ctx, Overlay::Help);
                return Ok(());
            }
            _ => {}
        }
        self.dismiss_navigation(ctx, false);
        match action {
            Action::Settings => {
                self.settings = true;
                self.preferences.section = Section::General;
            }
            Action::Composer => {
                self.settings = false;
                self.editor_focus = true;
            }
            Action::Dock(d) => {
                self.settings = false;
                if !self.dock.shows(d.clone()) {
                    self.open_dock(d)?;
                }
            }
            Action::Branches => {
                self.settings = false;
                self.show_branches();
            }
            Action::Waiting(i) => {
                if let Some(c) = self.chats.get(i) {
                    let root = c.root.clone();
                    self.settings = false;
                    if self.project.as_ref() != Some(&root) {
                        self.activate_project(&root, true)?;
                    }
                    self.select_chat(i);
                    if let Some(dialog) = self.chats[i].dialog.front_mut() {
                        dialog.deferred = false;
                    }
                }
            }
            Action::Done(card) => {
                self.settings = false;
                self.open_notice(ctx, &card)?;
            }
            Action::Tree | Action::Help => unreachable!(),
        }
        Ok(())
    }
    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        let mut items = self.palette_items();
        let area = egui::Modal::default_area(egui::Id::new("command-palette"))
            .fade_in(self.navigation.animate_open)
            .anchor(
                Align2::CENTER_TOP,
                egui::vec2(0., (ctx.content_rect().height() * 0.12).clamp(12., 105.)),
            );
        let mut pick = None;
        let modal = egui::Modal::new(egui::Id::new("command-palette"))
            .area(area)
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 52.).clamp(120., 496.));
                ui.spacing_mut().item_spacing.y = 3.;
                let search_id = egui::Id::new("navigation-search");
                let mut changed = false;
                let icon_theme = self.config.get("iconTheme").and_then(|v| v.as_str());
                ui.horizontal(|ui| {
                    ui.add(
                        self.preferences
                            .panels
                            .navigation_icon(ctx, icon_theme, "Search", 17.)
                            .tint(ui.visuals().weak_text_color()),
                    );
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.navigation.query)
                            .id(search_id)
                            .hint_text(tr(l, "commandPalette.placeholder"))
                            .frame(false)
                            .desired_width(f32::INFINITY),
                    );
                    self.navigation.focus_search(&response);
                    changed = response.changed();
                    ctx.accesskit_node_builder(response.id, |n| {
                        n.set_label(tr(l, "commandPalette.title"));
                        n.set_role(egui::accesskit::Role::EditableComboBox);
                        n.set_expanded(true);
                    });
                    #[cfg(feature = "qa-input")]
                    crate::qa_input::target_widget(ui, &response, "Command palette search");
                });
                ui.separator();
                let query = self.navigation.query.trim().to_lowercase();
                if !query.is_empty() {
                    items.retain(|a| {
                        format!("{} {} {}", a.label, a.hint, a.words)
                            .to_lowercase()
                            .contains(&query)
                    });
                }
                if changed {
                    self.navigation.selected = 0;
                }
                let last = items.len().saturating_sub(1);
                self.navigation.selected = self.navigation.selected.min(last);
                let mut reveal = changed;
                for key in self.navigation.keys.drain(..) {
                    match key {
                        Key::ArrowUp => {
                            self.navigation.selected = self.navigation.selected.saturating_sub(1);
                            reveal = true;
                        }
                        Key::ArrowDown => {
                            self.navigation.selected = (self.navigation.selected + 1).min(last);
                            reveal = true;
                        }
                        Key::Enter if !items.is_empty() => {
                            pick = Some(self.navigation.selected);
                            break;
                        }
                        k if query.is_empty() => {
                            if let Some(n) = [
                                Key::Num1,
                                Key::Num2,
                                Key::Num3,
                                Key::Num4,
                                Key::Num5,
                                Key::Num6,
                            ]
                            .iter()
                            .position(|v| *v == k)
                            .filter(|n| *n < items.len())
                            {
                                pick = Some(n);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                if items.is_empty() {
                    ui.add_space(9.);
                    ui.weak(tr(l, "commandPalette.empty"));
                    ui.add_space(9.);
                } else {
                    let list = ui.scope(|ui| {
                        ctx.accesskit_node_builder(ui.unique_id(), |n| {
                            n.set_role(egui::accesskit::Role::ListBox)
                        });
                        // The modal remembers its last size. Let a longer result list grow
                        // again after a short or empty query result shrank the modal.
                        let list_height = 286_f32.min(ctx.content_rect().height() * 0.46);
                        egui::ScrollArea::vertical()
                            .min_scrolled_height(list_height)
                            .max_height(list_height)
                            .id_salt("palette-results")
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                let moving = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                                for (index, a) in items.iter().enumerate() {
                                    let (_, rect) =
                                        ui.allocate_space(egui::vec2(ui.available_width(), 29.));
                                    let r = ui.interact(
                                        rect,
                                        ui.make_persistent_id(("command", &a.key)),
                                        Sense::click(),
                                    );
                                    if r.hovered() && moving && !reveal {
                                        self.navigation.selected = index;
                                    }
                                    let selected = self.navigation.selected == index;
                                    r.widget_info(|| {
                                        egui::WidgetInfo::selected(
                                            egui::WidgetType::SelectableLabel,
                                            true,
                                            selected,
                                            &a.label,
                                        )
                                    });
                                    ctx.accesskit_node_builder(r.id, |n| {
                                        n.set_role(egui::accesskit::Role::ListBoxOption);
                                        n.set_selected(selected);
                                    });
                                    if selected {
                                        ui.painter().rect_filled(
                                            rect,
                                            4.,
                                            ui.visuals().widgets.hovered.weak_bg_fill,
                                        );
                                        ctx.accesskit_node_builder(search_id, |n| {
                                            n.set_active_descendant(r.id.value().into())
                                        });
                                        if reveal {
                                            r.scroll_to_me_animation(
                                                None,
                                                egui::style::ScrollAnimation::none(),
                                            );
                                        }
                                    }
                                    let fg = ui.visuals().text_color();
                                    let muted = ui.visuals().weak_text_color();
                                    let center = rect.left_center();
                                    self.preferences
                                        .panels
                                        .navigation_icon(ctx, icon_theme, a.icon, 15.)
                                        .tint(muted)
                                        .paint_at(
                                            ui,
                                            egui::Rect::from_center_size(
                                                center + egui::vec2(14., 0.),
                                                egui::vec2(15., 15.),
                                            ),
                                        );
                                    let hint = ui.painter().text(
                                        rect.right_center() - egui::vec2(8., 0.),
                                        Align2::RIGHT_CENTER,
                                        &a.hint,
                                        FontId::proportional(11.),
                                        muted,
                                    );
                                    let title_rect = egui::Rect::from_min_max(
                                        rect.left_top() + egui::vec2(30., 0.),
                                        egui::pos2(hint.left() - 5., rect.bottom()),
                                    );
                                    if title_rect.is_positive() {
                                        ui.painter()
                                            .with_clip_rect(title_rect.intersect(ui.clip_rect()))
                                            .text(
                                                title_rect.left_center(),
                                                Align2::LEFT_CENTER,
                                                &a.label,
                                                FontId::proportional(13.),
                                                fg,
                                            );
                                    }
                                    #[cfg(feature = "qa-input")]
                                    crate::qa_input::target_widget(
                                        ui,
                                        &r,
                                        &format!("Palette {}", a.key),
                                    );
                                    if r.clicked() {
                                        pick = Some(index);
                                    }
                                }
                            });
                    });
                    ctx.accesskit_node_builder(search_id, |n| {
                        n.set_controls([list.response.id.value().into()])
                    });
                }
                ui.separator();
                ui.weak(tr(l, "commandPalette.footer"));
            });
        ctx.accesskit_node_builder(modal.response.id, |n| {
            n.set_role(egui::accesskit::Role::Dialog);
            n.set_label(tr(l, "commandPalette.title"));
        });
        #[cfg(feature = "qa-input")]
        if ctx.memory(|m|m.has_focus(egui::Id::new("navigation-search"))) {
            crate::qa_input::navigation_frame(ctx, "palette", &self.navigation.query, items.first().map_or("", |i|&i.key));
        }
        #[cfg(feature = "qa-input")]
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-navigation-status")))
            .unwrap_or(false)
        {
            println!(
                "PI_NAVIGATION {}",
                serde_json::json!({"overlay":"palette","query":self.navigation.query,
                "selected":self.navigation.selected,"actions":items.iter().map(|i|&i.key).collect::<Vec<_>>(),
                "labels":items.iter().map(|i|&i.label).collect::<Vec<_>>(),"focused":ctx.memory(|m|m.has_focus(egui::Id::new("navigation-search")))})
            );
        }
        if let Some(i) = pick {
            if let Err(e) = self.invoke_palette(ctx, items.remove(i).action) {
                self.error = e.to_string();
            }
        } else if modal.backdrop_response.clicked() {
            self.dismiss_navigation(ctx, true);
        }
    }
}
