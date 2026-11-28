//! Global per-level token overrides. A blank cell restores the built-in budget.
use super::{Settings, count, limits};
use crate::app::Lang;
use eframe::egui::Ui;
use serde_json::Value;
use std::collections::BTreeMap;

const LEVELS: [&str; 4] = ["minimal", "low", "medium", "high"];
fn stored(doc: &Settings, level: &str) -> Option<u64> {
    doc.get("thinkingBudgets")?
        .get(level)?
        .as_f64()
        .and_then(count::count)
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
                    if let Some(next) =
                        count::field(ui, id, current, "—", &format!("Pi thinkingBudgets.{level}"))
                    {
                        if next == original {
                            self.0.remove(level);
                        } else {
                            self.0.insert(level, next);
                        }
                    }
                });
            }
        });
        ui.add_space(6.);
    }
}

#[cfg(test)]
mod tests {
    use super::count::{MAX_SAFE, parse};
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
