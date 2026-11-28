use super::*;

impl App {
    pub(crate) fn live_theme_studio(&mut self, ctx: &egui::Context) {
        if !self.themes.live_open {
            return;
        }
        if self.settings || self.themes.disabled {
            self.themes.live_open = false;
            return;
        }
        let l = self.lang;
        let studio = &mut self.themes;
        let Some(draft) = studio.draft.as_mut() else {
            studio.live_open = false;
            return;
        };
        let mode = ctx.theme();
        let mut open = true;
        let mut preview = false;
        let mut choice = None;
        let mut save = false;
        let mut cancel = false;
        let mut revert = false;
        egui::Window::new(l.t("Live theme studio", "实时主题编辑器", "Редактор темы"))
            .id(egui::Id::new("pi-live-theme-studio"))
            .open(&mut open)
            .collapsible(false)
            .default_width(350.)
            .default_pos(egui::pos2((ctx.content_rect().right() - 385.).max(0.), 52.))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (target, label) in [
                        (Theme::Light, l.t("Light", "浅色", "Светлая")),
                        (Theme::Dark, l.t("Dark", "深色", "Тёмная")),
                    ] {
                        let r = ui.selectable_label(target == mode, label);
                        mark(ui, &r, &format!("Studio mode {}", theme::key(target)));
                        if r.clicked() && target != mode {
                            choice = Some(target);
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for (tab, name) in [
                        (LiveTab::Shell, l.t("Shell", "外壳", "Оболочка")),
                        (
                            LiveTab::Workbench,
                            l.t("Workbench", "工作区", "Рабочая область"),
                        ),
                        (LiveTab::Theme, l.t("Theme", "主题", "Тема")),
                        (LiveTab::Css, "CSS"),
                    ] {
                        let r = ui.selectable_value(&mut studio.tab, tab, name);
                        mark(ui, &r, &format!("Studio tab {name}"));
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("studio-controls")
                    .max_height((ctx.content_rect().height() - 250.).clamp(100., 455.))
                    .show(ui, |ui| {
                        ui.set_max_width(360.);
                        let key = theme::key(mode);
                        match studio.tab {
                            LiveTab::Theme => {
                                preview |= presets(ui, l, &mut draft.variants, mode);
                                let mut v = draft.variants[key].clone();
                                preview |= material_controls(ui, l, &mut v, mode);
                                ui.separator();
                                preview |= colors(ui, l, &mut v, mode);
                                if !v.is_null() {
                                    draft.variants[key] = v;
                                }
                            }
                            LiveTab::Shell => {
                                ui.strong(l.t("Dock launcher", "面板启动台", "Панель запуска"));
                                for (key, label, default) in [
                                    (
                                        "shellLaunchpadShowSearch",
                                        l.t("Show search", "显示搜索", "Показывать поиск"),
                                        true,
                                    ),
                                    (
                                        "shellLaunchpadCompact",
                                        l.t("Compact layout", "紧凑布局", "Компактный вид"),
                                        false,
                                    ),
                                ] {
                                    let mut value = draft.shell[key].as_bool().unwrap_or(default);
                                    if ui.checkbox(&mut value, label).changed() {
                                        draft.shell[key] = json!(value);
                                    }
                                }
                            }
                            LiveTab::Workbench => {
                                for (field, label, default, options) in [
                                    (
                                        "density",
                                        l.t("Spacing density", "间距密度", "Плотность"),
                                        "default",
                                        ["compact", "default", "relaxed"],
                                    ),
                                    (
                                        "messageStyle",
                                        l.t("Message style", "消息样式", "Стиль сообщений"),
                                        "bubble",
                                        ["bubble", "editorial", "card"],
                                    ),
                                ] {
                                    ui.label(label);
                                    ui.horizontal(|ui| {
                                        for opt in options {
                                            let selected = draft.variants[key][field]
                                                .as_str()
                                                .unwrap_or(default)
                                                == opt;
                                            if ui.selectable_label(selected, opt).clicked()
                                                && !selected
                                            {
                                                if !draft.variants[key].is_object() {
                                                    draft.variants[key] = theme::base_variant(mode);
                                                }
                                                draft.variants[key][field] = json!(opt);
                                                draft.variants[key]["preset"] = Value::Null;
                                                preview = true;
                                            }
                                        }
                                    });
                                }
                            }
                            LiveTab::Css => {
                                preview |= css_controls(ui, l, draft);
                            }
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    let r = ui.button(l.t("Save", "保存", "Сохранить"));
                    mark(ui, &r, "Studio Save");
                    save = r.clicked();
                    let r = ui.button(l.t("Revert", "还原", "Восстановить"));
                    mark(ui, &r, "Studio Revert");
                    revert = r.clicked();
                    let r = ui.button(l.t("Cancel", "取消", "Отмена"));
                    mark(ui, &r, "Studio Cancel");
                    cancel = r.clicked();
                });
                if !studio.status.is_empty() {
                    ui.label(&studio.status);
                }
            });
        if let Some(target) = choice {
            let key = theme::key(target);
            match storage::try_edit_object(&self.paths.config(), |m| {
                ensure!(
                    m.get("theme") == draft.original_mode.as_ref(),
                    "Appearance changed on disk. Reopen settings to load it."
                );
                m.insert("theme".into(), json!(key));
                Ok(())
            }) {
                Ok(config) => {
                    self.config = config;
                    draft.original_mode = Some(json!(key));
                    draft.mode = key.to_owned();
                    preview = true;
                }
                Err(err) => studio.status = err.to_string(),
            }
        }
        if save {
            match draft.save(&self.paths.config()) {
                Ok(config) => {
                    self.config = config;
                    studio.live_open = false;
                }
                Err(err) => studio.status = err.to_string(),
            }
        } else if revert {
            *draft = Draft::from(&self.config);
            preview = true;
        } else if cancel || !open {
            studio.live_open = false;
        }
        if preview {
            self.apply_style(ctx);
            ctx.request_repaint();
        }
    }
}
