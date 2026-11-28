//! Query the running session only when its settings page needs effective project values.
use super::Settings;
use crate::{app::Lang, rpc::Worker};
use eframe::egui::Ui;
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) enum LivePiSettings {
    #[default]
    Unread,
    Waiting(String),
    Ready(Settings),
    Error(String),
}

impl LivePiSettings {
    pub(crate) fn request(&mut self, worker: &mut Worker) {
        if matches!(self, Self::Unread) {
            *self = match worker.send(json!({"type": "desktop_pi_settings"})) {
                Ok(id) => Self::Waiting(id),
                Err(error) => Self::Error(error.to_string()),
            };
        }
    }

    pub(crate) fn receive(&mut self, mut reply: Value) {
        if !matches!(self, Self::Waiting(id) if reply["id"].as_str() == Some(id.as_str())) {
            return;
        }
        *self = match reply["data"].take() {
            Value::Object(data) if reply["success"] == true => Self::Ready(data),
            _ => Self::Error(reply["error"].as_str().unwrap_or("Could not read Pi settings").into()),
        };
    }

    pub(super) fn show_status(&mut self, ui: &mut Ui, lang: Lang) {
        if let Self::Error(error) = self {
            ui.label(error.as_str());
            if ui.button(lang.t("Retry", "重试", "Повторить")).clicked() {
                *self = Self::Unread;
            }
        } else {
            ui.weak(lang.t("Loading…", "正在加载…", "Загрузка…"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_a_reply_for_the_previous_page_visit() {
        let mut view = LivePiSettings::Waiting("2".into());
        view.receive(json!({"id":"1","success":false,"error":"from previous visit"}));
        assert!(matches!(view, LivePiSettings::Waiting(_)));
        view.receive(json!({"id":"2","success":true,"data":{"retry":{"enabled":false}}}));
        assert!(matches!(view, LivePiSettings::Ready(v) if v["retry"]["enabled"] == false));
    }
}
