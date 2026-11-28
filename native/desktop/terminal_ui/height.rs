use crate::storage;
use anyhow::Result;
use eframe::egui::{self, Ui};
use serde_json::{Map, Value};
use std::path::Path;

const MIN: f32 = 120.;
const DEFAULT: u32 = 280;
const KEY: &str = "terminalHeight";

pub(crate) struct DrawerHeight {
    preferred: u32,
    saved: u32,
    drag_start: Option<(f32, u32)>,
}

impl DrawerHeight {
    pub(crate) fn restore(native: Option<f64>, legacy: Option<f64>) -> Self {
        let height = [native, legacy]
            .into_iter()
            .flatten()
            .find(|h| h.is_finite() && *h >= f64::from(MIN))
            .map_or(DEFAULT, |h| h.round() as u32);
        Self {
            preferred: height,
            saved: height,
            drag_start: None,
        }
    }

    pub(super) fn value(&self) -> f32 {
        self.preferred as f32
    }

    // Keep the user's preferred height even when a smaller viewport clips the panel.
    // The renderer applies the window-dependent upper bound only during a drag.
    pub(super) fn resize(&mut self, ui: &mut Ui) -> bool {
        let bounds = ui.clip_rect();
        let grip =
            egui::Rect::from_min_max(bounds.min, egui::pos2(bounds.right(), bounds.top() + 6.));
        let handle = ui
            .interact(grip, ui.id().with("terminal-height"), egui::Sense::drag())
            .on_hover_cursor(egui::CursorIcon::ResizeVertical);
        #[cfg(feature = "qa-input")]
        crate::qa_input::target_widget(ui, &handle, "Resize terminal drawer");
        if handle.drag_started()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag_start = Some((origin.y, self.preferred));
        }
        if let Some((origin_y, height)) = self.drag_start
            && let Some(current) = handle.interact_pointer_pos()
        {
            let maximum = (ui.ctx().content_rect().height() - 220.).max(MIN);
            self.preferred = (height as f32 + origin_y - current.y)
                .clamp(MIN, maximum)
                .round() as u32;
        }
        if handle.drag_stopped() {
            self.drag_start = None;
            return self.saved != self.preferred;
        }
        false
    }

    pub(crate) fn store_in_layout(&self, layout: &mut Map<String, Value>) {
        if self.preferred != self.saved {
            layout.insert(KEY.into(), self.preferred.into());
        } else {
            layout.entry(KEY).or_insert_with(|| self.preferred.into());
        }
    }

    pub(super) fn save(&mut self, desktop: &Path) -> Result<()> {
        storage::edit_object(&desktop.join("native-pane-layout.json"), |object| {
            object.insert(KEY.into(), self.preferred.into());
        })?;
        self.saved = self.preferred;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restored_heights_and_concurrent_layout_fields() {
        let mut h = DrawerHeight::restore(Some(119.), Some(402.6));
        assert_eq!(h.preferred, 403);
        assert_eq!(DrawerHeight::restore(Some(720.), Some(315.)).preferred, 720);
        assert_eq!(
            DrawerHeight::restore(None, Some(f64::INFINITY)).preferred,
            280
        );
        let mut other = Map::from_iter([(KEY.into(), 500.into()), ("sibling".into(), true.into())]);
        h.store_in_layout(&mut other);
        assert_eq!(other[KEY], 500);
        h.preferred = 350;
        h.store_in_layout(&mut other);
        assert_eq!(other[KEY], 350);
        assert_eq!(other["sibling"], true);
    }
}
