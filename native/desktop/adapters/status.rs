use super::{Adapter, panel::ConfigPanel};
use crate::{
    app::{App, Dock, Lang},
    preferences::Section,
};
use anyhow::Result;
use eframe::egui::{self, Align2, FontId, Sense, Ui, WidgetInfo, WidgetType};
use regex::Regex;
use std::{borrow::Cow, sync::OnceLock};

pub(crate) fn plain_text(input: &str) -> Cow<'_, str> {
    if !input.as_bytes().contains(&0x1b) {
        return Cow::Borrowed(input);
    }
    static SGR: OnceLock<Regex> = OnceLock::new();
    SGR.get_or_init(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap())
        .replace_all(input, "")
}

#[derive(Default)]
pub(crate) struct Messages(Vec<(String, String)>);

impl Messages {
    pub(crate) fn set(&mut self, key: &str, text: Option<&str>) {
        let key = key.trim();
        if key.is_empty() {
            return;
        }
        self.0.retain(|(old, _)| old != key);
        let text = plain_text(text.unwrap_or_default());
        if !text.trim().is_empty() {
            self.0.push((key.to_owned(), text.trim().to_owned()));
        }
    }
    pub(crate) fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(key, _)| key.as_str())
    }
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

impl Adapter {
    fn status_title(&self, lang: Lang) -> &str {
        self.data["i18n"][lang.code()]["statusBar"]["title"]
            .as_str()
            .or_else(|| self.data["statusBar"]["title"].as_str())
            .unwrap_or_else(|| self.label(lang, "displayName"))
    }
}

fn pill(
    ui: &mut Ui,
    icon: egui::Image<'_>,
    text: &str,
    title: &str,
    clickable: bool,
) -> egui::Response {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        FontId::proportional(12.),
        ui.visuals().text_color(),
    );
    job.wrap.max_width = (ui.available_width() - 20.).clamp(1., 160.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 21., 18.),
        if clickable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let tip = format!("{title} · {text}");
    response.widget_info(|| {
        WidgetInfo::labeled(
            if clickable {
                WidgetType::Button
            } else {
                WidgetType::Label
            },
            true,
            &tip,
        )
    });
    let color = if clickable && (response.hovered() || response.has_focus()) {
        let style = ui.style().interact(&response);
        ui.painter().rect(
            rect,
            3.,
            style.weak_bg_fill,
            style.bg_stroke,
            egui::StrokeKind::Inside,
        );
        style.fg_stroke.color
    } else {
        ui.visuals().text_color()
    };
    let icon_rect = Align2::LEFT_CENTER
        .align_size_within_rect(egui::Vec2::splat(12.), rect.shrink2(egui::vec2(3., 0.)));
    icon.tint(color).paint_at(ui, icon_rect);
    ui.painter().galley_with_override_text_color(
        egui::pos2(
            icon_rect.right() + 4.,
            rect.center().y - galley.size().y / 2.,
        ),
        galley,
        color,
    );
    if clickable {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip)
    } else {
        response.on_hover_text(tip)
    }
}

impl App {
    pub(crate) fn show_adapter_config(&mut self, chat: usize, adapter: Adapter) {
        self.preferences.adapter = Some(ConfigPanel::open(
            adapter,
            &self.paths,
            &self.chats[chat].root,
        ));
        self.preferences.section = Section::Adapters;
        self.settings = true;
    }

    pub(crate) fn show_adapter_panel(&mut self, panel: &str) -> Result<()> {
        match Dock::from_panel_id(panel) {
            Dock::Adapter(_) => self.open_adapter_panel(panel),
            dock => self.open_dock(dock),
        }
    }

    pub(crate) fn adapter_status_bar(&mut self, ui: &mut Ui) {
        let Some(i) = self.selected else { return };
        let chat = &self.chats[i];
        if chat.file.is_none() {
            return;
        }
        let mut clicked = None;
        let catalog = self
            .project_adapters
            .get(&chat.root)
            .unwrap_or(&self.adapters);
        for (key, text) in &chat.status.0 {
            let Some(index) = catalog.status_keys.get(key) else {
                continue;
            };
            let adapter = &catalog.items[*index];
            let status = &adapter.data["statusBar"];
            let action = &status["clickAction"];
            let icon = match status["icon"].as_str() {
                Some(
                    name @ ("Activity" | "Terminal" | "Target" | "Brain" | "GitBranch"
                    | "CheckCircle2" | "Layers" | "Cpu" | "Sparkles"),
                ) => name,
                Some("ListTodo") => "CheckCircle2",
                _ => "Activity",
            };
            let image = self.preferences.panels.navigation_icon(
                ui.ctx(),
                self.config.get("iconTheme").and_then(|v| v.as_str()),
                icon,
                12.,
            );
            let clickable = matches!(
                action["type"].as_str(),
                Some("slash" | "open-panel" | "config-page")
            );
            let response = ui
                .push_id(("adapter-status", i, key), |ui| {
                    pill(ui, image, text, adapter.status_title(self.lang), clickable)
                })
                .inner;
            #[cfg(feature = "qa-input")]
            crate::qa_input::target_widget(ui, &response, &format!("Adapter status {key}"));
            if clickable && response.clicked() {
                clicked = Some(adapter.clone());
            }
        }
        let Some(adapter) = clicked else { return };
        let action = &adapter.data["statusBar"]["clickAction"];
        let result = match action["type"].as_str() {
            Some("slash") => {
                if let Some(command) = action["command"].as_str().filter(|s| !s.trim().is_empty()) {
                    let caps = self.active_capabilities(i);
                    self.chats[i].send_status_command(command, caps)
                } else {
                    Ok(())
                }
            }
            Some("open-panel") => {
                let id = action["panelId"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("adapter:{}", adapter.id()));
                self.show_adapter_panel(&id)
            }
            Some("config-page") => {
                self.show_adapter_config(i, adapter);
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = result {
            self.error = e.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_updates_reorder_and_clear_even_when_they_contain_only_styles() {
        let mut state = Messages::default();
        state.set("first", Some("old"));
        state.set("second", Some("2"));
        state.set(" first ", Some("\x1b[1;31m new \x1b[0m"));
        assert_eq!(
            state.0,
            [
                ("second".into(), "2".into()),
                ("first".into(), "new".into())
            ]
        );
        state.set("second", Some("\x1b[2m \x1b[m"));
        assert_eq!(state.keys().collect::<Vec<_>>(), ["first"]);
        state.set("first", None);
        assert!(state.0.is_empty());
    }
}
