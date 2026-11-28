use super::{Layout, RAIL_KEY, icons};
use crate::{
    adapter_panels::Panels,
    app::{App, Dock, Lang},
    ui::attempt,
};
use eframe::egui::{self, Ui};
use serde_json::{Value, json};

#[cfg(feature = "qa-input")]
fn target(ui: &Ui, response: &egui::Response, name: &str) {
    crate::qa_input::target_widget(ui, response, name);
}

fn description<'a>(dock: &Dock, panels: &'a Panels, lang: Lang) -> &'a str {
    if let Some(adapter) = panels.definition(dock.id()) {
        let desc = adapter.data["i18n"][lang.code()]["sidePanel"]["description"]
            .as_str()
            .or_else(|| adapter.data["sidePanel"]["description"].as_str())
            .unwrap_or_else(|| adapter.label(lang, "description"));
        if matches!(dock, Dock::Adapter(_)) {
            return desc;
        }
    }
    match dock {
        Dock::Review => lang.t(
            "Git changes & diff (read-only)",
            "Git 变更与 diff（只读）",
            "Изменения Git и diff (только чтение)",
        ),
        Dock::Run => lang.t(
            "Current turn status & usage",
            "当前轮次状态与用量",
            "Статус текущего хода и расход",
        ),
        Dock::Context => lang.t(
            "Session context preview",
            "会话上下文预览",
            "Предпросмотр контекста сессии",
        ),
        Dock::Tree => lang.t(
            "Session tree / rewind (like /tree)",
            "会话树 / 回退（同 /tree）",
            "Дерево сессий и откат (как /tree)",
        ),
        Dock::Files => lang.t(
            "Workspace file preview & explorer",
            "工作区文件预览与浏览",
            "Просмотр и проводник файлов проекта",
        ),
        Dock::Canvas => lang.t(
            "Interactive AI canvas for live previews, ADB device screens & delegation graphs",
            "AI 实时投射画布（ADB 手机投屏、委派树状图、组件与交互原型）",
            "Интерактивный AI-холст для превью, экрана ADB и графа делегирования",
        ),
        Dock::Browser => lang.t(
            "Built-in web browser, inspector, and element annotations",
            "内置网页浏览、页面检查与元素标注",
            "Встроенный браузер, инспектор страниц и пометки элементов",
        ),
        Dock::Worktrees => lang.t(
            "Manage and dispatch parallel isolated Git worktrees",
            "管理并后台派发多个隔离 Git Worktree 并行任务",
            "Управление и параллельный запуск изолированных Git worktree",
        ),
        Dock::Github => lang.t(
            "Inspect repo PRs, Issues, CI Checks, and launch local or Worktree chats",
            "查看仓库 PR / Issues 状态、CI Checks 并一键拉起会话或 Worktree",
            "Просмотр PR, Issues, CI-проверок и запуск задач в локальной папке или Worktree",
        ),
        Dock::Adapter(_) => "",
    }
}

#[derive(Clone)]
struct Drag(Dock);

impl App {
    pub(crate) fn panel_preferences(&mut self, ui: &mut Ui) {
        let l = self.lang;
        ui.heading(l.t("Right panels", "右侧面板", "Правые панели"));
        let mut reset = false;
        let mut refresh = false;
        let mut save = false;
        let mut discard = false;
        let mut rail = self
            .config
            .get(RAIL_KEY)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            let reset_btn = ui.button(l.t("Reset to default", "恢复默认", "Сбросить настройки"));
            let refresh_btn = ui.button(l.t("Refresh catalog", "刷新目录", "Обновить каталог"));
            reset = reset_btn.clicked();
            refresh = refresh_btn.clicked();
            #[cfg(feature = "qa-input")]
            {
                target(ui, &reset_btn, "Reset panel layout");
                target(ui, &refresh_btn, "Refresh panel catalog");
            }
        });
        let toggle = ui.checkbox(
            &mut rail,
            l.t(
                "Show panel icons when collapsed",
                "收起时保留面板图标",
                "Показывать значки свёрнутых панелей",
            ),
        );
        #[cfg(feature = "qa-input")]
        target(ui, &toggle, "Panel rail icons");
        if toggle.changed() {
            attempt!(self, self.setting(RAIL_KEY, json!(rail)));
        }
        if refresh {
            self.reload_adapters();
        }
        let state = &mut self.preferences.panels;
        let atlas = icons::Atlas::for_theme(
            &mut state.atlas,
            ui.ctx(),
            self.config.get("iconTheme").and_then(Value::as_str),
        );
        if reset {
            state.draft = Some(Layout::reset(&state.catalog));
        }
        let draft = state.draft.get_or_insert_with(|| state.saved.clone());
        let enabled_count = draft.order.iter().filter(|d| draft.enabled(d)).count();
        ui.label(format!(
            "{}   {enabled_count}/{}",
            l.t(
                "Registered panels",
                "已注册面板",
                "Зарегистрированные панели"
            ),
            draft.order.len()
        ));
        ui.weak(l.t(
            "Drag to reorder panels.",
            "拖动面板可调整顺序。",
            "Перетащите панель, чтобы изменить порядок.",
        ));
        let mut moved = None;
        egui::ScrollArea::vertical()
            .id_salt("settings-panel-list")
            .max_height((ui.ctx().content_rect().height() - 350.).clamp(100., 425.))
            .show(ui, |ui| {
                for (index, dock) in draft.order.iter().enumerate() {
                    let id = dock.id();
                    let mut enabled = draft.prefs.get(id).copied().unwrap_or(false);
                    let label = self.adapter_panels.label(dock, l);
                    let desc = description(dock, &self.adapter_panels, l);
                    let row = ui
                        .push_id(id, |ui| {
                            ui.horizontal(|ui| {
                                let grip = ui
                                    .add(
                                        atlas
                                            .image("GripVertical", 16.)
                                            .tint(ui.visuals().weak_text_color())
                                            .sense(egui::Sense::drag()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::Grab);
                                if grip.drag_started() {
                                    grip.dnd_set_drag_payload(Drag(dock.clone()));
                                }
                                #[cfg(feature = "qa-input")]
                                target(ui, &grip, &format!("Panel grip {id}"));
                                let last = enabled && enabled_count == 1;
                                let toggle =
                                    ui.add_enabled(!last, egui::Checkbox::new(&mut enabled, label));
                                #[cfg(feature = "qa-input")]
                                target(ui, &toggle, &format!("Panel pref {id}"));
                                if toggle.changed() {
                                    draft.prefs.insert(id.to_owned(), enabled);
                                }
                                if last {
                                    toggle.on_disabled_hover_text(l.t(
                                        "Keep at least one panel",
                                        "至少保留一个栏目",
                                        "Оставьте хотя бы одну панель",
                                    ));
                                }
                                if matches!(dock, Dock::Canvas | Dock::Browser) {
                                    ui.weak(l.t("Stage", "舞台", "Сцена"));
                                }
                                if matches!(dock, Dock::Adapter(_)) {
                                    ui.weak(l.t("Adapter", "适配器", "Адаптер"));
                                }
                            })
                        })
                        .inner;
                    let details = ui.indent(("panel-info", id), |ui| {
                        ui.small(desc);
                        if let Some(adapter) = self.adapter_panels.definition(id) {
                            ui.weak(format!("{id} · {}", adapter.id()));
                        } else {
                            ui.weak(id);
                        }
                    });
                    let drag = ui
                        .interact(
                            details.response.rect,
                            ui.id().with(("panel-details-drag", id)),
                            egui::Sense::drag(),
                        )
                        .on_hover_cursor(egui::CursorIcon::Grab);
                    if drag.drag_started() {
                        drag.dnd_set_drag_payload(Drag(dock.clone()));
                    }
                    let bounds = egui::Rect::from_min_max(
                        row.response.rect.left_top(),
                        egui::pos2(ui.max_rect().right(), ui.cursor().top()),
                    );
                    let zone = ui.interact(
                        bounds,
                        ui.id().with(("panel-drop", id)),
                        egui::Sense::hover(),
                    );
                    if zone.dnd_hover_payload::<Drag>().is_some() {
                        ui.painter().hline(
                            bounds.x_range(),
                            bounds.top(),
                            ui.visuals().selection.stroke,
                        );
                    }
                    if let Some(source) = zone.dnd_release_payload::<Drag>() {
                        moved = Some((source.0.clone(), index));
                    }
                    ui.separator();
                }
                let end = ui
                    .allocate_response(egui::vec2(ui.available_width(), 8.), egui::Sense::hover());
                if let Some(source) = end.dnd_release_payload::<Drag>() {
                    moved = Some((source.0.clone(), draft.order.len()));
                }
                if egui::DragAndDrop::has_payload_of_type::<Drag>(ui.ctx())
                    && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
                    && ui.clip_rect().contains(pointer)
                {
                    let viewport = ui.clip_rect();
                    let delta = (18. - (pointer.y - viewport.top())).max(0.)
                        - (18. - (viewport.bottom() - pointer.y)).max(0.);
                    if delta != 0. {
                        ui.scroll_with_delta_animation(
                            egui::vec2(0., delta),
                            egui::style::ScrollAnimation::none(),
                        );
                        ui.ctx().request_repaint();
                    }
                }
            });
        if let Some((from, to)) = moved {
            draft.reorder(&from, to);
        }
        let browser_enabled = draft.enabled(&Dock::Browser);
        let dirty = draft != &state.saved;
        ui.horizontal(|ui| {
            let save_btn =
                ui.add_enabled(dirty, egui::Button::new(l.t("Save", "保存", "Сохранить")));
            #[cfg(feature = "qa-input")]
            target(ui, &save_btn, "Save panel layout");
            save = save_btn.clicked();
            discard = ui
                .add_enabled(
                    dirty,
                    egui::Button::new(l.t("Discard", "放弃更改", "Отменить изменения")),
                )
                .clicked();
        });
        if discard {
            state.draft = None;
        }
        if save {
            attempt!(self, self.save_panel_layout());
        }
        if browser_enabled {
            let current = self
                .config
                .get("browserSearchEngine")
                .and_then(Value::as_str)
                .unwrap_or("bing");
            let engines = [
                ("bing", "Bing"),
                ("google", "Google"),
                ("duckduckgo", "DuckDuckGo"),
                ("baidu", "Baidu"),
            ];
            let mut next = current;
            egui::ComboBox::from_label(l.t(
                "Browser search engine",
                "浏览器搜索引擎",
                "Поисковая система браузера",
            ))
            .selected_text(
                engines
                    .iter()
                    .find(|(id, _)| *id == current)
                    .map_or("Bing", |(_, name)| name),
            )
            .show_ui(ui, |ui| {
                for (id, name) in engines {
                    ui.selectable_value(&mut next, id, name);
                }
            });
            if next != current {
                let value = json!(next);
                attempt!(self, self.setting("browserSearchEngine", value));
            }
        }
    }
}
