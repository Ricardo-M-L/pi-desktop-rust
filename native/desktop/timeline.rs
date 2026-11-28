use crate::{
    app::Lang,
    sessions::{Row, Transcript},
};
use eframe::egui::{self, Align2, EventFilter, Key, Modifiers, Sense, Stroke, Ui};
use std::ops::Range;

#[derive(Default)]
pub struct View {
    signature: Option<(u64, usize, usize, usize)>,
    marks: Vec<usize>,
    superseded_replies: Option<Vec<usize>>,
    end: Option<usize>,
    extra: usize,
    pub active: usize,
    pub pending: Option<usize>,
    pub pinned: bool,
    pub epoch: u64,
}

pub fn row_at<'a>(history: &'a Transcript, tail: &'a [Row], offset: usize) -> Option<&'a Row> {
    if let Some(&index) = history.active.get(offset) {
        history.rows.get(index)
    } else {
        tail.get(offset.checked_sub(history.active.len())?)
    }
}

impl View {
    pub fn index(&mut self, history: &Transcript, tail: &[Row], revision: u64, floor: usize) {
        let signature = (revision, history.active.len(), tail.len(), floor);
        if self.signature == Some(signature) {
            return;
        }
        self.signature = Some(signature);
        self.superseded_replies = None;
        self.marks.clear();
        self.marks.extend(
            history
                .turns
                .iter()
                .copied()
                .filter(|&i| i >= floor && !history.rows[history.active[i]].text.trim().is_empty()),
        );
        self.marks
            .extend(tail.iter().enumerate().filter_map(|(i, r)| {
                let i = i + history.active.len();
                (i >= floor && r.role == "user" && !r.text.trim().is_empty()).then_some(i)
            }));
        self.active = self.active.min(self.marks.len().saturating_sub(1));
        self.end = self.end.filter(|&i| i < self.marks.len());
    }
    pub fn reply_superseded(&mut self, history: &Transcript, tail: &[Row], ordinal: usize) -> bool {
        self.superseded_replies
            .get_or_insert_with(|| crate::reply_status::superseded(history, tail))
            .binary_search(&ordinal)
            .is_ok()
    }

    pub fn reset_page(&mut self) {
        self.end = None;
        self.extra = 0;
        self.pending = None;
        self.pinned = false;
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn count(&self) -> usize {
        self.marks.len()
    }
    fn mark_bounds(&self, size: usize) -> Range<usize> {
        let end = self.end.unwrap_or(self.count()).min(self.count());
        end.saturating_sub(size.saturating_add(self.extra))..end
    }
    pub fn rows(&self, size: usize, floor: usize, total: usize) -> Range<usize> {
        let b = self.mark_bounds(size);
        let start = if b.start == 0 {
            floor.min(total)
        } else {
            self.marks[b.start]
        };
        start..self.marks.get(b.end).copied().unwrap_or(total)
    }
    pub fn seek(&mut self, row: usize, size: usize, floor: usize, total: usize) {
        if self.marks.is_empty() || row >= total {
            return;
        }
        let i = self.marks.partition_point(|&m| m <= row).saturating_sub(1);
        self.active = i;
        self.pinned = true;
        if !self.rows(size, floor, total).contains(&row) {
            let start = i
                .saturating_sub(size / 3)
                .min(self.count().saturating_sub(size));
            let end = start.saturating_add(size);
            self.end = (end < self.count()).then_some(end);
            self.extra = 0;
        }
    }
    pub fn older(&mut self, size: usize, current: usize) {
        self.extra = self.extra.saturating_add(size);
        self.pending = Some(current);
    }
    pub fn newer(&mut self, size: usize) {
        let b = self.mark_bounds(size);
        if let Some(&row) = self.marks.get(b.end) {
            self.pending = Some(row);
        }
    }
    pub fn observed(&mut self, row: Option<usize>, bottom: bool) {
        if self.pinned || self.marks.is_empty() {
            return;
        }
        if bottom {
            self.active = self
                .end
                .unwrap_or(self.count())
                .min(self.count())
                .saturating_sub(1);
        } else if let Some(row) = row {
            self.active = self.marks.partition_point(|&r| r <= row).saturating_sub(1);
        }
    }
    fn step(&mut self, key: Key) {
        let last = self.count().saturating_sub(1);
        let index = match key {
            Key::ArrowUp => self.active.saturating_sub(1),
            Key::ArrowDown => (self.active + 1).min(last),
            Key::Home => 0,
            Key::End => last,
            _ => return,
        };
        if let Some(&row) = self.marks.get(index) {
            self.pending = Some(row);
        }
    }
    pub fn global_keys(&mut self, ctx: &egui::Context) {
        if self.count() < 2 {
            return;
        }
        for key in [Key::ArrowUp, Key::ArrowDown] {
            if ctx
                .input_mut(|i| i.modifiers == Modifiers::ALT && i.consume_key(Modifiers::ALT, key))
            {
                self.step(key);
            }
        }
    }
    pub fn rail(&mut self, ui: &mut Ui, id: usize, l: Lang, history: &Transcript, tail: &[Row]) {
        let n = self.count();
        if n < 2 {
            return;
        }
        let rect = ui.available_rect_before_wrap().shrink2(egui::vec2(1., 2.));
        if rect.height() < 14. || rect.width() < 2. {
            return;
        }
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("timeline-rail", id)),
            Sense::click_and_drag(),
        );
        let gap = ((rect.height() - 12.) / (n - 1) as f32).min(12.);
        let first = rect.center().y - (n - 1) as f32 * gap * 0.5;
        let nearest = |y: f32| (((y - first) / gap).round().max(0.) as usize).min(n - 1);
        let pointer = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos());
        let hovered = pointer.map(|p| nearest(p.y));
        if response.is_pointer_button_down_on() || response.clicked() {
            response.request_focus();
            if let Some(i) = hovered
                && (i != self.active || !self.pinned)
            {
                self.pending = Some(self.marks[i]);
            }
        }
        if response.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    EventFilter {
                        vertical_arrows: true,
                        ..Default::default()
                    },
                )
            });
            for key in [Key::ArrowUp, Key::ArrowDown, Key::Home, Key::End] {
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                    self.step(key);
                }
            }
        }
        let preview = |i: usize| {
            row_at(history, tail, self.marks[i])
                .map(|r| preview(&r.text))
                .unwrap_or_default()
        };
        let label = l.t(
            "Conversation timeline",
            "对话时间线",
            "Навигация по сообщениям",
        );
        response.widget_info(|| {
            egui::WidgetInfo::slider(ui.is_enabled(), (self.active + 1) as f64, label)
        });
        use egui::accesskit::{Action, ActionData, Orientation};
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_orientation(Orientation::Vertical);
            node.set_min_numeric_value(1.);
            node.set_max_numeric_value(n as f64);
            node.set_numeric_value_step(1.);
            node.set_value(preview(self.active));
            for action in [Action::Increment, Action::Decrement, Action::SetValue] {
                node.add_action(action);
            }
        });
        let access = ui.input(|i| {
            if i.num_accesskit_action_requests(response.id, Action::Increment) > 0 {
                return Some((self.active + 1).min(n - 1));
            }
            if i.num_accesskit_action_requests(response.id, Action::Decrement) > 0 {
                return Some(self.active.saturating_sub(1));
            }
            i.accesskit_action_requests(response.id, Action::SetValue)
                .find_map(|r| match r.data {
                    Some(ActionData::NumericValue(v)) if v.is_finite() => {
                        Some((v.round().clamp(1., n as f64) as usize) - 1)
                    }
                    _ => None,
                })
        });
        if let Some(i) = access {
            self.pending = Some(self.marks[i]);
        }
        let fg = ui.visuals().text_color();
        let paint = |i: usize| {
            let y = first + i as f32 * gap;
            let lift = if Some(i) == hovered {
                1.
            } else {
                pointer.map_or(0., |p| {
                    let distance = ((p.y - y).abs() / 22.).min(1.);
                    (distance * std::f32::consts::FRAC_PI_2).cos().powi(2) * 0.6
                })
            };
            let current = self.active == i;
            let width = if current { 10. } else { 7. } + 8. * lift;
            let alpha = (if current { 0.44 } else { 0.19 }) + 0.3 * lift;
            let point = egui::pos2(rect.right() - 1., y);
            ui.painter().line_segment(
                [point - egui::vec2(width, 0.), point],
                Stroke::new(2.0_f32, fg.gamma_multiply(alpha)),
            );
        };
        // Past pixel density, extra ticks occupy the same scanlines. Every index stays selectable.
        let stride = (2. / gap).ceil().max(1.) as usize;
        for i in (0..n).step_by(stride) {
            paint(i);
        }
        if self.active % stride != 0 {
            paint(self.active);
        }
        if let Some(i) = hovered
            && i != self.active
            && i % stride != 0
        {
            paint(i);
        }
        if let Some(i) = hovered.or_else(|| response.has_focus().then_some(self.active)) {
            let pos = egui::pos2(rect.left() - 5., first + i as f32 * gap);
            egui::Area::new(response.id.with("preview"))
                .order(egui::Order::Tooltip)
                .pivot(Align2::RIGHT_CENTER)
                .fixed_pos(pos)
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(260.);
                        ui.weak(format!("{} / {n}", i + 1));
                        ui.label(preview(i));
                    });
                });
        }
    }
}

fn preview(s: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in s.split_whitespace() {
        for ch in (!out.is_empty())
            .then_some(' ')
            .into_iter()
            .chain(word.chars())
        {
            if count == 80 {
                out.pop();
                out.push('…');
                return out;
            }
            out.push(ch);
            count += 1;
        }
    }
    out
}
