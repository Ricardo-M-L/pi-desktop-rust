//! Variable-height rows, measured on demand as the user scrolls.
use eframe::egui::{Rect, TextStyle, Ui};

#[derive(Default)]
pub(crate) struct VirtualRows {
    offsets: Vec<f32>,
    layout: (f32, f32, f32),
}

impl VirtualRows {
    pub(crate) fn show<T>(
        &mut self,
        ui: &mut Ui,
        viewport: Rect,
        items: &[T],
        estimate: impl Fn(&T, f32, f32) -> f32,
        mut draw: impl FnMut(&mut Ui, usize, &T),
    ) {
        if items.is_empty() {
            return;
        }
        let line = ui.text_style_height(&TextStyle::Body);
        let gap = ui.spacing().item_spacing.y;
        let layout = (ui.available_width().round(), line, gap);
        if self.layout != layout || self.offsets.len() != items.len() + 1 {
            self.layout = layout;
            self.offsets.clear();
            self.offsets.push(0.);
            let mut total = 0.;
            self.offsets.extend(items.iter().map(|item| {
                total += estimate(item, line, gap);
                total
            }));
        }

        let first = self
            .offsets
            .partition_point(|y| *y <= viewport.top())
            .saturating_sub(1)
            .min(items.len() - 1);
        ui.set_min_height(self.offsets[items.len()]);
        let top = ui.cursor().top();
        ui.add_space(self.offsets[first]);
        let mut after = first;
        let mut shift = 0.;
        for (i, item) in items.iter().enumerate().skip(first) {
            if ui.cursor().top() - top > viewport.bottom() + line {
                break;
            }
            let begin = ui.cursor().top();
            let old_end = self.offsets[i + 1];
            draw(ui, i, item);
            self.offsets[i + 1] = self.offsets[i] + (ui.cursor().top() - begin);
            shift = self.offsets[i + 1] - old_end;
            after = i + 1;
        }
        if shift.abs() > f32::EPSILON {
            for offset in &mut self.offsets[after + 1..] {
                *offset += shift;
            }
            ui.ctx().request_repaint();
        }
    }
}
