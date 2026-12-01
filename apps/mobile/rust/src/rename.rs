use eframe::egui::{self, Ui};

pub(crate) struct Rename {
    pub key: String,
    text: String,
    focus: bool,
    pub saving: bool,
    pub error: String,
}

pub(crate) enum Action {
    Cancel,
    Save(String),
}

impl Rename {
    pub fn new(key: &str, title: &str) -> Self {
        Self {
            key: key.into(),
            text: title.into(),
            focus: true,
            saving: false,
            error: String::new(),
        }
    }

    pub fn show(&mut self, ui: &Ui, zh: bool) -> Option<Action> {
        let frame = egui::Frame::new()
            .fill(ui.visuals().window_fill)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(18)
            .inner_margin(16);
        let modal = egui::Modal::new(ui.id().with("rename-session"))
            .frame(frame)
            .show(ui.ctx(), |ui| {
                ui.set_width((ui.ctx().content_rect().width() - 60.).clamp(100., 390.));
                ui.heading(
                    egui::RichText::new(if zh {
                        "重命名会话"
                    } else {
                        "Rename session"
                    })
                    .size(19.)
                    .strong(),
                );
                ui.add_space(3.);
                let input = ui
                    .add_enabled_ui(!self.saving, |ui| {
                        egui::TextEdit::singleline(&mut self.text)
                            .id_salt(("session-title", &self.key))
                            .hint_text(if zh { "会话名称" } else { "Session name" })
                            .desired_width(f32::INFINITY)
                            .min_size(egui::vec2(0., 44.))
                            .margin(egui::Margin::symmetric(10, 10))
                            .show(ui)
                    })
                    .inner;
                if std::mem::take(&mut self.focus) {
                    input.response.request_focus();
                    let mut state = input.state;
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::default(),
                            egui::text::CCursor::new(self.text.chars().count()),
                        )));
                    state.store(ui.ctx(), input.response.id);
                }
                let name = self.text.trim();
                let too_long = name.encode_utf16().count() > 200;
                if too_long {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        if zh {
                            "名称过长，请缩短后保存。"
                        } else {
                            "This name is too long. Shorten it to save."
                        },
                    );
                } else if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.error);
                }
                let ready = !self.saving && !name.is_empty() && !too_long;
                let enter =
                    input.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 44.),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let save = crate::appearance::message_action(
                            ui,
                            if zh { "保存" } else { "Save" },
                            ready,
                        );
                        if ready && (save || enter) {
                            self.saving = true;
                            self.error.clear();
                            return Some(Action::Save(name.to_owned()));
                        }
                        ui.add_enabled(
                            !self.saving,
                            egui::Button::new(if zh { "取消" } else { "Cancel" }).frame(false),
                        )
                        .clicked()
                        .then_some(Action::Cancel)
                    },
                )
                .inner
            });
        if modal.should_close() && !self.saving {
            Some(Action::Cancel)
        } else {
            modal.inner
        }
    }
}
