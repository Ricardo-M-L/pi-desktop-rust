//! Global per-level token overrides. A blank cell restores the built-in budget.
use super::{Settings, limits};
use crate::{app::Lang, model_settings::target};
use eframe::egui::{self, Ui};
use serde_json::Value;
use std::collections::BTreeMap;

const LEVELS: [&str; 4] = ["minimal", "low", "medium", "high"];
const MAX_SAFE: u64 = (1 << 53) - 1;

fn count(value: f64) -> Option<u64> {
    (value.fract() == 0.0 && (0.0..=MAX_SAFE as f64).contains(&value)).then_some(value as u64)
}

fn stored(doc: &Settings, level: &str) -> Option<u64> {
    doc.get("thinkingBudgets")?
        .get(level)?
        .as_f64()
        .and_then(count)
}

// The original field accepts nonnegative integer Number inputs, including exponential notation.
// Empty or unsafe counts remove the stored override; invalid input reverts to the previous value.
fn parse(text: &str) -> Result<Option<u64>, ()> {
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

#[derive(Default, Clone)]
pub(super) struct Budgets(BTreeMap<&'static str, Option<u64>>);

impl Budgets {
    pub(super) fn dirty(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn apply(&self, doc: &mut Settings) {
        if !self.dirty() {
            return;
        }
        let mut result = Settings::new();
        for level in LEVELS {
            if let Some(value) = self
                .0
                .get(level)
                .copied()
                .unwrap_or_else(|| stored(doc, level))
            {
                result.insert(level.into(), value.into());
            }
        }
        if result.is_empty() {
            doc.remove("thinkingBudgets");
        } else {
            doc.insert("thinkingBudgets".into(), Value::Object(result));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, lang: Lang, doc: &Settings) {
        ui.label(limits::label(lang, "thinkingBudgets"))
            .on_hover_text(limits::label(lang, "thinkingBudgetsDesc"));
        ui.horizontal_wrapped(|ui| {
            for level in LEVELS {
                ui.vertical(|ui| {
                    ui.small(level);
                    let original = stored(doc, level);
                    let current = self.0.get(level).copied().unwrap_or(original);
                    let id = ui.make_persistent_id(("pi-thinking-budget", level));
                    let mut text = ui
                        .data(|d| d.get_temp::<String>(id))
                        .unwrap_or_else(|| current.map(|n| n.to_string()).unwrap_or_default());
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut text)
                            .id(id)
                            .hint_text("—")
                            .desired_width(68.),
                    );
                    target(ui, &field, &format!("Pi thinkingBudgets.{level}"));
                    if field.lost_focus() {
                        ui.data_mut(|d| d.remove::<String>(id));
                        if let Ok(next) = parse(&text) {
                            if next == original {
                                self.0.remove(level);
                            } else {
                                self.0.insert(level, next);
                            }
                        }
                    } else if field.has_focus() {
                        ui.data_mut(|d| d.insert_temp(id, text));
                    }
                });
            }
        });
        ui.add_space(6.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_number_input_and_removes_the_last_override() {
        for input in ["-1", "2.5", "NaN", "Inf", "abc", "0x-2"] {
            assert_eq!(parse(input), Err(()));
        }
        for input in ["0", "-0", "0.0"] {
            assert_eq!(parse(input), Ok(Some(0)));
        }
        for input in ["2000", "2e3", "0x7d0"] {
            assert_eq!(parse(input), Ok(Some(2000)));
        }
        assert_eq!(parse("9007199254740991"), Ok(Some(MAX_SAFE)));
        assert_eq!(parse("9007199254740992"), Ok(None));
        assert_eq!(parse(" "), Ok(None));
        let mut doc =
            json!({"thinkingBudgets":{"low":15,"medium":33,"unsupported":2}, "other":true})
                .as_object()
                .unwrap()
                .clone();
        let mut draft = Budgets::default();
        draft.0.insert("low", None);
        draft.apply(&mut doc);
        assert_eq!(doc["thinkingBudgets"], json!({"medium":33}));
        draft.0.insert("medium", None);
        draft.apply(&mut doc);
        assert_eq!(Value::Object(doc), json!({"other":true}));
    }
}
