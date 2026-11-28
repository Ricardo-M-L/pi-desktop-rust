//! Passive QA observations. No UI frame is requested by this observer.
use eframe::egui;

#[derive(Default)]
pub(super) struct Trace {
    pub(super) enabled: bool,
    last: Option<(&'static str, String)>,
}

impl Trace {
    pub(super) fn record(&mut self, ui: &egui::Ui, status: &'static str, name: &str) {
        if !self.enabled
            || ui.is_sizing_pass()
            || self
                .last
                .as_ref()
                .is_some_and(|(s, n)| *s == status && n == name)
        {
            return;
        }
        self.last = Some((status, name.into()));
        println!(
            "PI_DOWNLOAD_MENU {}",
            serde_json::json!({
                "status":status,"name":name,"frame":ui.ctx().cumulative_frame_nr()
            })
        );
    }
}
