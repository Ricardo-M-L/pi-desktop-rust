//! Resolution-independent Pi mark, using the strokes of the bundled Android launcher icon.
use eframe::egui::{Color32, Sense, Stroke, Ui, Vec2, pos2};

pub(crate) fn mark(ui: &mut Ui, size: f32, tile: Color32, ink: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = |x: f32, y: f32| pos2(rect.left() + x * size, rect.top() + y * size);
    let painter = ui.painter();
    painter.rect_filled(rect, (size * 0.24).round() as u8, tile);
    let stroke = Stroke::new((size * 0.066).max(1.), ink);
    painter.line_segment([p(0.24, 0.34), p(0.76, 0.34)], stroke);
    painter.line_segment([p(0.38, 0.34), p(0.38, 0.73)], stroke);
    painter.add(eframe::egui::Shape::line(
        vec![p(0.61, 0.34), p(0.61, 0.65), p(0.63, 0.70), p(0.69, 0.71)],
        stroke,
    ));
}
