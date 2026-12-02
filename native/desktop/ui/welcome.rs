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
        let widget_height = self.chats[i].todos.height(area.height());
        let height = 61. + lines * 17. + attachments + crate::queue_ui::height(&self.chats[i], ui) + widget_height;
        let margin = (area.width() * 0.065).clamp(8., 40.);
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
        let show_mark = top - area.top() >= 125.;
        let heading = Rect::from_min_max(
            egui::pos2(area.left(), (top - if show_mark { 120. } else { 84. }).max(area.top())),
            egui::pos2(area.right(), top),
        );
        ui.scope_builder(UiBuilder::new().max_rect(heading).layout(Layout::top_down(Align::Center)), |ui| {
            if show_mark {
                let palette = crate::theme::current(ctx);
                crate::brand::mark(ui, 32., palette.ink, palette.chat);
                ui.add_space(8.);
            }
            if self.chats[i].home == Some(Welcome::Temporary) {
                ui.label(RichText::new(lang.t("New chat", "新对话", "Новый чат")).size(26.).strong());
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
                if widget_height > 0. { self.chats[i].todos.show(ui,lang,widget_height); }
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
        h.get_by_role_and_label(Role::Button, "New chat");
        h.get_by_role_and_label(Role::Button, "local");
        h.get_by_label("Conversations").click();
        h.run_steps(2);
        assert!(
            h.query_by_role_and_label(Role::Button, "New chat")
                .is_none()
        );
        h.get_by_label("Conversations").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "New chat");
        h.get_by_role_and_label(Role::Tab, "New tab");
        let editor = h.get_by_role(Role::MultilineTextInput).rect();
        assert!(
            editor.center().y > 240. && editor.center().y < 460.,
            "composer {editor:?}"
        );
        let count = h.state().chats.len();
        h.state_mut().temp_chat().unwrap();
        let app = h.state();
        assert_eq!(app.chats.len(),count);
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

    #[test]
    #[ignore = "requires the bundled pi-runtime and a private model endpoint; run native/qa/check.py"]
    fn choosing_a_draft_model_preserves_the_empty_disk_and_sends_with_that_model() {
        use serde_json::{Value, json};
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let (paths, _, server) = crate::tests::gui_fixture(&tmp.path().canonicalize().unwrap());
        crate::storage::edit_object(&paths.agent.join("models.json"), |map| {
            let rows = map["providers"]["fixture"]["models"]
                .as_array_mut()
                .unwrap();
            let mut other = rows[0].clone();
            other["id"] = json!("chosen");
            other["name"] = json!("chosen");
            rows.push(other);
        })
        .unwrap();
        let sessions = paths.agent.join("sessions");
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280., 800.))
            .build_eframe(move |cc| App::create(&cc.egui_ctx, paths, None, None, None).unwrap());
        let wait = |app: &mut Harness<'_, App>, test: &dyn Fn(&App) -> bool| {
            let limit = Instant::now() + Duration::from_secs(15);
            while !test(app.state()) {
                assert!(Instant::now() < limit, "GUI status: {}", app.state().error);
                std::thread::sleep(Duration::from_millis(15));
                app.step();
            }
        };
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "local").click();
        wait(&mut h, &|app| {
            !app.chats[app.selected.unwrap()].models.is_empty()
        });
        h.run_steps(2);
        h.get_by_label("fixture / chosen").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("fixture / chosen").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "chosen");
        let i = h.state().selected.unwrap();
        let root = h.state().chats[i].root.clone();
        assert!(h.state().chats[i].worker.is_none() && h.state().chats[i].file.is_none());
        assert!(!root.exists() && !sessions.exists());
        let response = std::thread::spawn(move || {
            let mut req = server
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .expect("model request");
            let mut body = String::new();
            req.as_reader().read_to_string(&mut body).unwrap();
            let payload: Value = serde_json::from_str(&body).unwrap();
            crate::tests::gui_reply(req, "chosen model replied");
            payload["model"].as_str().unwrap().to_owned()
        });
        h.get_by_role(Role::MultilineTextInput).focus();
        h.run_steps(2);
        h.get_by_role(Role::MultilineTextInput)
            .type_text("Test chosen model");
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        wait(&mut h, &|app| {
            !app.chats[i].busy && app.chats[i].file.as_ref().is_some_and(|p| p.is_file())
        });
        assert_eq!(response.join().unwrap(), "chosen");
        let metadata = crate::storage::read_object(&root.join(".pi-desktop-sandbox.json")).unwrap();
        assert_eq!(metadata["label"], "Test chosen model");
        assert!(
            h.query_by_role_and_label(Role::Button, "New chat")
                .is_none()
        );
        wait(&mut h, &|app| {
            app.chats[i]
                .history
                .rows
                .iter()
                .chain(&app.chats[i].tail)
                .any(|r| r.text.contains("chosen model replied"))
        });
    }

    #[test]
    #[ignore = "requires the bundled pi-runtime and a private model endpoint; run native/qa/check.py"]
    fn rejected_draft_model_keeps_the_input_and_never_sends_the_prompt_to_the_default() {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let (paths, _, server) = crate::tests::gui_fixture(&tmp.path().canonicalize().unwrap());
        let ctx = egui::Context::default();
        let mut app = App::create(&ctx, paths, None, None, None).unwrap();
        app.command(serde_json::json!({"type":"set_model","provider":"fixture","modelId":"removed-after-selection"}), &ctx).unwrap();
        let index = app.selected.unwrap();
        app.chats[index].draft = "Retain this draft".into();
        for _ in 0..2 {
            app.send(&ctx, false).unwrap();
            let limit = Instant::now() + Duration::from_secs(15);
            while app.chats[index].error.is_empty() {
                assert!(Instant::now() < limit, "waiting for SDK rejection");
                std::thread::sleep(Duration::from_millis(15));
                app.poll(&ctx);
            }
            assert!(!app.chats[index].busy);
            assert_eq!(app.chats[index].draft, "Retain this draft");
        }
        assert!(
            server
                .recv_timeout(Duration::from_millis(150))
                .unwrap()
                .is_none()
        );
    }
}
