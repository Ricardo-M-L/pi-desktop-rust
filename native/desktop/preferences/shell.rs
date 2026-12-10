//! The upstream Settings view replaces the workspace and keeps its own scroll positions.
use super::Section;
use crate::{
    app::{App, Lang},
    ui,
};
use eframe::egui::{self, Align, Align2, FontId, Layout, RichText, Sense, Ui, Vec2};

struct Page {
    lang: &'static str,
    key: &'static str,
    label: &'static str,
    title: &'static str,
    description: &'static str,
    terms: &'static str,
}
const SEARCH: &[Page] = include!(concat!(env!("OUT_DIR"), "/settings-search.rs"));
const APP: &[Section] = &[
    Section::General,
    Section::Appearance,
    Section::RightPanels,
    Section::Notifications,
    Section::Mobile,
    Section::Usage,
];
const AGENT: &[Section] = &[
    Section::Runtime,
    Section::Models,
    Section::Routing,
    Section::Tools,
    Section::Voice,
];
const RESOURCES: &[Section] = &[
    Section::Skills,
    Section::Prompts,
    Section::Extensions,
    Section::Mcp,
    Section::Adapters,
];

impl Section {
    fn item(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::General => ("general", "SlidersHorizontal", "Settings General"),
            Self::Appearance => ("appearance", "Palette", "Settings Appearance"),
            Self::RightPanels => ("rightPanels", "LayoutPanelLeft", "Settings Right panels"),
            Self::Notifications => ("notifications", "Bell", "Settings Alerts"),
            Self::Mobile => ("mobile", "Smartphone", "Settings Mobile"),
            Self::Usage => ("usage", "Activity", "Settings Usage"),
            Self::Runtime => ("pi", "Cpu", "Settings Runtime"),
            Self::Models => ("models", "Boxes", "Settings Models"),
            Self::Routing => ("routing", "Network", "Settings Model routing"),
            Self::Tools => ("tools", "Wrench", "Settings Tools"),
            Self::Voice => ("voice", "Mic", "Settings Voice"),
            Self::Skills => ("skills", "Zap", "Settings Skills"),
            Self::Prompts => ("prompts", "MessageSquareText", "Settings Prompts"),
            Self::Extensions => ("extensions", "Puzzle", "Settings Extensions"),
            Self::Mcp => ("mcp", "Plug", "Settings MCP"),
            Self::Adapters => ("adapters", "Cable", "Settings Adapters"),
        }
    }
    fn strings(self, l: Lang) -> (&'static str, &'static str) {
        let key = self.item().0;
        if let Some(page) = SEARCH
            .iter()
            .find(|page| page.lang == l.code() && page.key == key)
        {
            return (page.label, page.terms);
        }
        match self {
            Self::Notifications => (
                l.t("Alerts", "提醒", "Оповещения"),
                "alerts notifications quiet hours inbox sound 提醒 通知 免打扰 声音 оповещения уведомления звук",
            ),
            Self::Tools => (
                l.t("Tools", "工具", "Инструменты"),
                "tools read write edit enable disable 工具 启用 禁用 инструменты включить отключить",
            ),
            _ => (key, key),
        }
    }
    fn matches(self, query: &str, l: Lang) -> bool {
        query.is_empty() || self.strings(l).1.contains(query)
    }
}

impl App {
    pub(crate) fn settings_page(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        egui::TopBottomPanel::top("settings-topbar")
            .exact_height(40.)
            .frame(ui::frame(ctx).fill(ui::chrome_color(ctx)))
            .show(ctx, |ui| {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let back = ui.add(
                        egui::Button::image_and_text(
                            self.preferences.panels.navigation_icon(
                                ctx,
                                self.config.get("iconTheme").and_then(|v| v.as_str()),
                                "ChevronLeft",
                                14.,
                            ),
                            l.t("Back", "返回", "Назад"),
                        )
                        .frame(false)
                        .image_tint_follows_text_color(true),
                    );
                    crate::model_settings::target(ui, &back, "Back from settings");
                    if back.clicked() {
                        self.settings = false;
                        self.preferences.search.clear();
                        ctx.request_repaint();
                    }
                    ui.separator();
                    ui.strong(l.t("Settings", "设置", "Настройки"));
                });
            });
        let width = (if ctx.content_rect().width() >= 1024. {
            228.0_f32
        } else {
            212.0_f32
        })
        .min(ctx.content_rect().width() * 0.42);
        let mut count = 0;
        let mut current_visible = false;
        let mut first = None;
        let mut chosen = None;
        let navigation = egui::SidePanel::left("settings-navigation")
            .resizable(false)
            .exact_width(width)
            .frame(
                egui::Frame::new()
                    .fill(ui::chrome_color(ctx))
                    .inner_margin(10),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("settings-navigation-scroll")
                    .show(ui, |ui| {
                        let title = l.t("Search settings", "搜索设置", "Поиск по настройкам");
                        ui.horizontal(|ui| {
                            let reserve = if self.preferences.search.is_empty() {
                                0.
                            } else {
                                24. + ui.spacing().item_spacing.x
                            };
                            let field_width = (ui.available_width() - reserve).max(55.);
                            let input = ui.add_sized(
                                [field_width, 30.],
                                egui::TextEdit::singleline(&mut self.preferences.search)
                                    .hint_text(title)
                                    .desired_width((field_width - 12.).max(30.)),
                            );
                            crate::model_settings::target(ui, &input, "Search settings");
                            if !self.preferences.search.is_empty()
                                && ui
                                    .add_sized([24., 28.], egui::Button::new("×").frame(false))
                                    .on_hover_text(l.t(
                                        "Clear search",
                                        "清除搜索",
                                        "Очистить поиск",
                                    ))
                                    .clicked()
                            {
                                self.preferences.search.clear();
                            }
                        });
                        let terms = self.preferences.search.trim().to_lowercase();
                        for (heading, sections) in [
                            (l.t("App", "应用", "Приложение"), APP),
                            (l.t("Agent", "Agent", "Агент"), AGENT),
                            (l.t("Resources", "资源", "Ресурсы"), RESOURCES),
                        ] {
                            let mut visible = sections
                                .iter()
                                .copied()
                                .filter(|section| section.matches(&terms, l))
                                .peekable();
                            if visible.peek().is_none() {
                                continue;
                            }
                            ui.add_space(12.);
                            ui.label(RichText::new(heading).size(11.5).weak());
                            for section in visible {
                                count += 1;
                                first.get_or_insert(section);
                                let active = self.preferences.section == section;
                                current_visible |= active;
                                if self.settings_nav_item(ui, section, active) {
                                    chosen = Some(section);
                                }
                            }
                        }
                    })
            });
        #[cfg(feature = "qa-input")]
        {
            crate::qa_input::target(
                ctx,
                "Settings navigation left",
                navigation.response.rect.left_top(),
            );
            crate::qa_input::target(
                ctx,
                "Settings navigation right",
                navigation.response.rect.right_top(),
            );
        }
        let _ = navigation;
        if !current_visible && chosen.is_none() {
            chosen = first;
        }
        if let Some(section) = chosen {
            self.choose_settings_section(section, ctx);
        }
        if matches!(self.preferences.section, Section::General | Section::Runtime) && self.preferences.adapter.is_none() {
            self.worker_settings_footer(ctx);
        }
        egui::CentralPanel::default()
            .frame(ui::frame(ctx).inner_margin(0))
            .show(ctx, |ui| {
                if !self.preferences.search.trim().is_empty() {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(20, 7))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.weak(match l {
                                    Lang::En if count == 1 => "1 matching category".into(),
                                    Lang::En => format!("{count} matching categories"),
                                    Lang::Zh => format!("找到 {count} 个相关分类"),
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .button(l.t("Clear search", "清除搜索", "Очистить поиск"))
                                        .clicked()
                                    {
                                        self.preferences.search.clear();
                                    }
                                });
                            });
                        });
                    ui.separator();
                }
                if count == 0 {
                    ui.centered_and_justified(|ui| {
                        let response = ui.weak(l.t(
                            "No matching settings",
                            "没有找到相关设置",
                            "Подходящих настроек нет",
                        ));
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &response, "No matching settings");
                        let _ = response;
                    });
                    return;
                }
                let section = self.preferences.section;
                egui::ScrollArea::vertical()
                    .id_salt(("settings-page-content", section.item().0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let gutter: f32 = if ui.available_width() >= 800. { 40. }
                            else if ui.available_width() >= 520. { 24. } else { 12. };
                        let max_column = if matches!(section, Section::General | Section::Models | Section::Mobile) {
                            760.
                        } else {
                            1100.
                        };
                        let pad = gutter.max((ui.available_width() - max_column) / 2.);
                        let width = (ui.available_width() - 2. * pad).max(120.);
                        ui.horizontal_top(|ui| {
                            ui.add_space((pad - ui.spacing().item_spacing.x).max(0.));
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                ui.add_space(20.);
                                if self.preferences.adapter.is_none() {
                                    let page = SEARCH.iter().find(|page| {
                                        page.lang == l.code() && page.key == section.item().0
                                    });
                                    let title =
                                        page.map_or_else(|| section.strings(l).0, |p| p.title);
                                    let heading = ui
                                        .horizontal(|ui| {
                                            let label =
                                                ui.label(RichText::new(title).size(19.).strong());
                                            if section == Section::Prompts {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        let icon = self
                                                            .preferences
                                                            .panels
                                                            .navigation_icon(
                                                                ctx,
                                                                self.config
                                                                    .get("iconTheme")
                                                                    .and_then(|v| v.as_str()),
                                                                "RefreshCw",
                                                                16.,
                                                            );
                                                        let btn = ui
                                                            .add(
                                                                egui::Button::image(icon)
                                                                    .frame(false)
                                                                    .image_tint_follows_text_color(
                                                                        true,
                                                                    ),
                                                            )
                                                            .on_hover_text(l.t(
                                                                "Refresh",
                                                                "刷新",
                                                                "Обновить",
                                                            ));
                                                        crate::model_settings::target(
                                                            ui,
                                                            &btn,
                                                            "Refresh prompt catalog",
                                                        );
                                                        if btn.clicked() {
                                                            self.refresh_settings_resources(ctx);
                                                        }
                                                    },
                                                );
                                            }
                                            label
                                        })
                                        .inner;
                                    #[cfg(feature = "qa-input")]
                                    crate::qa_input::target_widget(
                                        ui,
                                        &heading,
                                        &format!("Settings page {}", section.item().0),
                                    );
                                    let _ = heading;
                                    if let Some(description) =
                                        page.map(|page| page.description).filter(|s| !s.is_empty())
                                    {
                                        ui.weak(match section {
                                            Section::Models => self.lang.t("Configure providers and models shared with the Pi CLI.", "管理与 Pi 命令行共用的供应商和模型。", ""),
                                            Section::General => self.lang.t("Choose your language and adjust conversation settings.", "选择界面语言，调整对话显示和并发设置。", ""),
                                            _ => description,
                                        });
                                    }
                                    ui.add_space(16.);
                                }
                                if self.preferences_contents(ui, ctx) {
                                    self.general_settings(ui);
                                }
                            });
                        });
                    });
            });
    }

    fn settings_nav_item(&mut self, ui: &mut Ui, section: Section, active: bool) -> bool {
        let title = section.strings(self.lang).0;
        let (_, icon, target) = section.item();
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                active,
                title,
            )
        });
        if ui.is_rect_visible(rect) {
            let color = ui.visuals().text_color();
            if active || response.hovered() || response.has_focus() {
                ui.painter().rect_filled(
                    rect,
                    7.,
                    color.gamma_multiply(if active { 0.075 } else { 0.045 }),
                );
            }
            let pos = egui::pos2(rect.left() + 18., rect.center().y);
            self.preferences
                .panels
                .navigation_icon(
                    ui.ctx(),
                    self.config.get("iconTheme").and_then(|v| v.as_str()),
                    icon,
                    15.,
                )
                .tint(color)
                .paint_at(ui, egui::Rect::from_center_size(pos, Vec2::splat(15.)));
            ui.painter().text(
                pos + egui::vec2(18., 0.),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(13.),
                color,
            );
        }
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(ui, &response, target);
        let _ = target;
        response.clicked()
    }
}
