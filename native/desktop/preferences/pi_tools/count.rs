//! Nullable, nonnegative safe integer fields used by the Pi settings form.
use crate::model_settings::target;
use eframe::egui::{self, Id, Ui};

pub(super) const MAX_SAFE: u64 = (1 << 53) - 1;

pub(super) fn count(value: f64) -> Option<u64> {
    (value.fract() == 0.0 && (0.0..=MAX_SAFE as f64).contains(&value)).then_some(value as u64)
}

// The original field accepts nonnegative integer Number inputs, including exponential notation.
// Empty or unsafe counts remove the stored override; invalid input reverts to the previous value.
pub(super) fn parse(text: &str) -> Result<Option<u64>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let prefix = text.get(..2);
    for (marker, radix) in [("0x", 16), ("0b", 2), ("0o", 8)] {
        if prefix.is_some_and(|s| s.eq_ignore_ascii_case(marker)) {
            let digits = &text[2..];
            if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                return Err(());
            }
            return Ok(u64::from_str_radix(digits, radix)
                .ok()
                .filter(|n| *n <= MAX_SAFE));
        }
    }
    let n: f64 = text.parse().map_err(|_| ())?;
    if !n.is_finite() || n < 0.0 || n.fract() != 0.0 {
        return Err(());
    }
    Ok(count(n))
}

pub(super) fn field(
    ui: &mut Ui,
    id: Id,
    value: Option<u64>,
    placeholder: &str,
    label: &str,
) -> Option<Option<u64>> {
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| value.map(|n| n.to_string()).unwrap_or_default());
    let response = ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(id)
            .hint_text(placeholder)
            .desired_width(68.),
    );
    target(ui, &response, label);
    if response.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
        parse(&text).ok()
    } else {
        if response.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, text));
        }
        None
    }
}
