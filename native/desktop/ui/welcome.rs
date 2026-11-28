use super::{App, Ui};
use crate::conversation::{Welcome, file_label};
use eframe::egui::{self, Align, Layout, Rect, RichText, UiBuilder, Vec2};

impl App {
    pub(super) fn welcome_ui(&mut self, ui: &mut Ui, ctx: &egui::Context, i: usize) {
        let lang = self.lang;
        let area = ui.available_rect_before_wrap();
        let lines = self.chats[i].draft.lines().count().clamp(2, 7) as f32;
        let attachments = if self.chats[i].attachments.is_empty() {
            0.
        } else {
            30.
        };
        let height = 61. + lines * 17. + attachments + crate::queue_ui::height(&self.chats[i], ui);
        let margin = if area.width() < 350. { 8. } else { 12. };
        let width = (area.width() - margin * 2.)
            .max(1.)
            .min(crate::theme::current(ctx).composer_width.unwrap_or(820.));
        let top = (area.center().y - 32. - height * 0.5)
            .max(area.top() + 55.)
            .min((area.bottom() - height).max(area.top()));
        let composer = Rect::from_min_size(
            egui::pos2(area.center().x - width * 0.5, top),
            Vec2::new(width, height),
        );
        let heading = Rect::from_min_max(
            egui::pos2(area.left(), (top - 84.).max(area.top())),
            egui::pos2(area.right(), top),
        );
        ui.scope_builder(UiBuilder::new().max_rect(heading).layout(Layout::top_down(Align::Center)), |ui| {
            if self.chats[i].home == Some(Welcome::Temporary) {
                ui.label(RichText::new(lang.t("New chat", "新对话", "Новый чат")).size(22.).strong());
                ui.add_space(5.);
                ui.weak(lang.t("First message becomes the chat title", "首条消息即对话标题", "Первое сообщение станет названием чата"));
            } else {
                let project = self.chats[i].root.clone();
                let name = self.config.get("projectDisplayNames")
                    .and_then(|names| names.get(project.to_string_lossy().as_ref()))
                    .and_then(|display| display.as_str()).map(str::to_owned).unwrap_or_else(|| file_label(&project));
                let prompt = match lang {
                    crate::app::Lang::En => format!("What would you like to do in {name}?"),
                    crate::app::Lang::Zh => format!("要在 {name} 中做什么？"),
                    crate::app::Lang::Ru => format!("Что вы хотите сделать в {name}?"),
                };
                let mut switch = None;
                let mut browse = false;
                ui.menu_button(RichText::new(prompt).size(21.).strong(), |ui| {
                    for root in &self.recent {
                        if root.starts_with(self.paths.desktop.join("sandbox-workspaces")) { continue; }
                        if ui.selectable_label(root == &project, file_label(root)).clicked() {
                            switch = Some(root.clone());
                            ui.close();
                        }
                    }
                    if ui.button(lang.t("Open another folder…", "打开其他文件夹…", "Открыть другую папку…")).clicked() {
                        browse = true;
                        ui.close();
                    }
                });
                ui.add_space(5.);
                ui.weak(lang.t("Type a message to start, or pick a past chat from the sidebar", "输入消息开始新对话，或从左侧选择历史会话", "Напишите сообщение, чтобы начать, или выберите прошлый чат в боковой панели"));
                if let Some(root) = switch {
                    super::attempt!(self, self.open_project(&root, true));
                } else if browse {
                    self.pick_folder();
                }
            }
        });
        if self.selected == Some(i) {
            ui.scope_builder(UiBuilder::new().max_rect(composer), |ui| {
                self.composer_ui(ui, ctx, i)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn fresh_home_draws_a_centered_composer_and_launchpad_without_starting_a_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, stale_project, _server) = crate::tests::gui_fixture(tmp.path());
        crate::storage::edit_object(&paths.config(), |map| {
            map.insert("currentProject".into(), serde_json::json!(stale_project));
        })
        .unwrap();
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280., 800.))
            .build_eframe(move |cc| App::create(&cc.egui_ctx, paths, None, None, None).unwrap());
        h.run_steps(3);
        h.get_by_label("First message becomes the chat title");
        h.get_by_role_and_label(Role::Tab, "New tab");
        let editor = h.get_by_role(Role::MultilineTextInput).rect();
        assert!(
            editor.center().y > 240. && editor.center().y < 460.,
            "composer {editor:?}"
        );
        let app = h.state();
        let chat = &app.chats[app.selected.unwrap()];
        assert_eq!(chat.welcome(), Some(Welcome::Temporary));
        assert!(app.project.is_none() && chat.worker.is_none() && !chat.root.exists());
    }

    #[test]
    fn older_native_layout_still_reopens_its_selected_project() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, project, _server) = crate::tests::gui_fixture(tmp.path());
        crate::storage::edit_object(&paths.config(), |map| {
            map.insert("currentProject".into(), serde_json::json!(project));
        })
        .unwrap();
        crate::storage::edit_object(&paths.desktop.join("native-pane-layout.json"), |map| {
            map.insert("rightDock".into(), serde_json::json!({"visible":false}));
        })
        .unwrap();
        let app = App::create(&egui::Context::default(), paths, None, None, None).unwrap();
        assert_eq!(app.project.as_ref(), Some(&project.canonicalize().unwrap()));
        assert_eq!(
            app.chats[app.selected.unwrap()].welcome(),
            Some(Welcome::Project)
        );
        assert!(!app.dock.shown());
    }

    #[test]
    fn fresh_project_home_and_existing_sessions_preserve_their_distinct_layouts() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, project, _server) = crate::tests::gui_fixture(tmp.path());
        let ctx = egui::Context::default();
        let mut app = App::create(&ctx, paths.clone(), Some(project.clone()), None, None).unwrap();
        assert_eq!(
            app.chats[app.selected.unwrap()].welcome(),
            Some(Welcome::Project)
        );
        app.new_chat().unwrap();
        assert_eq!(app.chats[app.selected.unwrap()].welcome(), None);
        app.dock.collapse();
        app.save_workspace().unwrap();
        let file = project.join("existing.jsonl");
        std::fs::write(
            &file,
            format!(
                "{}\n",
                serde_json::json!({"type":"session","version":3,"id":"existing","cwd":project})
            ),
        )
        .unwrap();
        let mut existing =
            App::create(&ctx, paths.clone(), None, Some(file.clone()), None).unwrap();
        assert!(!existing.dock.shown());
        assert_eq!(
            existing.chats[existing.selected.unwrap()].file.as_ref(),
            Some(&file)
        );
        assert_eq!(existing.chats[existing.selected.unwrap()].welcome(), None);
        existing.temp_chat().unwrap();
        existing.save_workspace().unwrap();
        let restored = App::create(&ctx, paths, None, None, None).unwrap();
        assert!(restored.project.is_none());
        assert_eq!(
            restored.chats[restored.selected.unwrap()].welcome(),
            Some(Welcome::Temporary)
        );
        assert!(!restored.dock.shown());
    }
}
