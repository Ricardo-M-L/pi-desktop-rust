//! Pending extension requests belong to one session. A replay restores unanswered cards and in-progress edits.
use eframe::egui::{self, RichText, Ui};
use serde_json::{Value, json};

struct Question {
    request: Value,
    form: Option<crate::questionnaire::Form>,
    review: Option<crate::image_review::Review>,
    text: String,
    selection: Option<usize>,
    deferred: bool,
    submitting: bool,
    error: String,
}
impl Question {
    fn id(&self) -> &str {
        self.request["id"].as_str().unwrap_or("")
    }
    fn new(request: Value) -> Self {
        let text = request["prefill"].as_str().unwrap_or("").to_owned();
        Self {
            form: crate::questionnaire::Form::new(&request),
            review: crate::image_review::Review::new(&request),
            request,
            text,
            selection: None,
            deferred: false,
            submitting: false,
            error: String::new(),
        }
    }
}
#[derive(Default)]
pub(crate) struct Questions {
    pending: Vec<Question>,
    notice: Option<String>,
}
pub(crate) enum Action {
    Answer(&'static str, Value),
    Composer,
}
impl Questions {
    pub fn open(&mut self, requests: Vec<Value>) {
        let mut previous = std::mem::take(&mut self.pending);
        for req in requests {
            if let Some(i) = previous.iter().position(|q| req["id"] == q.id()) {
                self.pending.push(previous.remove(i));
            } else {
                self.add(req)
            }
        }
    }
    pub fn add(&mut self, req: Value) {
        if req["method"] == "notify" {
            self.notice = req["message"].as_str().map(str::to_owned);
            return;
        }
        if req["id"]
            .as_str()
            .is_some_and(|id| !self.pending.iter().any(|q| q.id() == id))
        {
            self.pending.push(Question::new(req));
        }
    }
    pub fn dismiss(&mut self, id: &str) {
        self.pending.retain(|q| q.id() != id)
    }
    pub fn received(&mut self, id: &str, result: Result<bool, String>) {
        match result {
            Ok(_) => self.dismiss(id), // A different client may have answered first.
            Err(e) => {
                if let Some(q) = self.pending.iter_mut().find(|q| q.id() == id) {
                    q.error = e;
                    q.submitting = false;
                }
            }
        }
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        zh: bool,
        operator: bool,
        available_height: f32,
    ) -> Option<Action> {
        let t = |en, cn| if zh { cn } else { en };
        if let Some(notice) = &self.notice {
            let close = ui
                .horizontal_wrapped(|ui| {
                    ui.label(notice);
                    ui.small_button(t("Dismiss", "收起")).clicked()
                })
                .inner;
            if close {
                self.notice = None
            }
        }
        let Some(q) = self.pending.iter_mut().find(|q| !q.deferred) else {
            if !self.pending.is_empty()
                && ui
                    .button(t("Show pending question", "查看待答问题"))
                    .clicked()
            {
                self.pending[0].deferred = false;
                return None;
            }
            return Some(Action::Composer);
        };
        let enabled = operator && !q.submitting;
        let mut reply = None;
        let mut skip = false;
        let mut defer = false;
        let id = q.id().to_owned();
        let form_visible = q.form.is_some() || q.review.is_some();
        let share = if form_visible { 0.67 } else { 0.54 };
        let height = (ui.ctx().content_rect().height() * share)
            .clamp(108., 460.)
            .min((available_height - 24.).max(44.));
        let theme = ui.visuals();
        egui::Frame::new()
            .fill(theme.extreme_bg_color)
            .stroke(theme.widgets.noninteractive.bg_stroke)
            .corner_radius(14)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let mut contents = |ui: &mut Ui| {
                    ui.spacing_mut().item_spacing.y = 6.;
                    if q.form.is_none() && q.review.is_none() {
                        ui.label(
                            RichText::new(t("Extension question", "扩展提问"))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                    if q.review.is_none() && let Some(title) = q.request["title"].as_str() {
                        ui.label(RichText::new(title).size(18.).strong());
                    }
                    if !q.error.is_empty() {
                        ui.colored_label(ui.visuals().error_fg_color, &q.error);
                    }
                    if !operator {
                        ui.weak(t("Read-only access", "只读访问"));
                    }
                    if let Some(review) = &mut q.review {
                        use crate::image_review::Action;
                        let result = review.show(ui, &q.request, if zh { "zh" } else { "en" },
                            enabled, true, height, |source| {
                                let bytes = crate::image_review::inline_bytes(&source)?;
                                crate::ui::attachment_preview::raster(&bytes, 768)
                            });
                        match result {
                            Some(Action::Submit(v)) => reply = Some(v),
                            Some(Action::Later) if !q.submitting => defer = true,
                            Some(Action::Cancel) => skip = true,
                            _ => {}
                        }
                        return;
                    }
                    let method = q.request["method"].as_str().unwrap_or("");
                    match method {
                        "custom" if q.form.is_some() => {
                            if let Some(form) = &mut q.form {
                                reply = form.show(
                                    ui,
                                    &q.request,
                                    if zh { "zh" } else { "en" },
                                    enabled,
                                    None,
                                    (height - 92.).max(60.),
                                );
                            }
                        }
                        "confirm" => {
                            if let Some(message) = q.request["message"].as_str() {
                                ui.label(message);
                            }
                            ui.columns(2, |columns| {
                                if crate::appearance::primary(
                                    &mut columns[0],
                                    t("Confirm", "确认"),
                                    enabled,
                                ) {
                                    reply = Some(json!({"confirmed":true}));
                                }
                                let ui = &mut columns[1];
                                if ui
                                    .add_enabled_ui(enabled, |ui| {
                                        ui.add_sized(
                                            [ui.available_width(), 48.],
                                            egui::Button::new(t("Cancel", "取消")),
                                        )
                                    })
                                    .inner
                                    .clicked()
                                {
                                    reply = Some(json!({"confirmed":false}));
                                }
                            });
                        }
                        "select" => {
                            for (i, option) in q.request["options"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .enumerate()
                            {
                                if let Some(label) = option.as_str()
                                    && ui
                                        .add_enabled(
                                            enabled,
                                            egui::RadioButton::new(q.selection == Some(i), label),
                                        )
                                        .clicked()
                                {
                                    q.selection = Some(i);
                                }
                            }
                            if crate::appearance::primary(
                                ui,
                                t("Submit", "提交"),
                                enabled && q.selection.is_some(),
                            ) && let Some(i) = q.selection
                            {
                                reply = Some(json!({"value":q.request["options"][i]}))
                            }
                        }
                        "input" | "editor" => {
                            let edit = if method == "editor" {
                                egui::TextEdit::multiline(&mut q.text).desired_rows(3)
                            } else {
                                egui::TextEdit::singleline(&mut q.text)
                            };
                            ui.add_enabled(
                                enabled,
                                edit.id_salt(("answer", &id))
                                    .margin(egui::Margin::symmetric(9, 7))
                                    .min_size(egui::vec2(0., 40.))
                                    .desired_width(f32::INFINITY)
                                    .hint_text(
                                        q.request["placeholder"]
                                            .as_str()
                                            .unwrap_or(t("Your answer", "输入回答")),
                                    ),
                            );
                            if crate::appearance::primary(
                                ui,
                                t("Submit", "提交"),
                                enabled && (method == "editor" || !q.text.trim().is_empty()),
                            ) {
                                reply = Some(json!({"value":q.text}));
                            }
                        }
                        _ => {
                            ui.label(t(
                                "Open this question on the desktop.",
                                "请在桌面端打开此问题。",
                            ));
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 18.;
                        let secondary = ui.visuals().weak_text_color();
                        defer = ui
                            .add_enabled(
                                !q.submitting,
                                egui::Button::new(
                                    RichText::new(t("Answer on desktop", "在桌面回答"))
                                        .color(secondary),
                                )
                                .frame(false),
                            )
                            .clicked();
                        skip = ui
                            .add_enabled(
                                enabled,
                                egui::Button::new(
                                    RichText::new(t("Skip", "跳过")).color(secondary),
                                )
                                .frame(false),
                            )
                            .clicked();
                    });
                };
                if form_visible && height >= 124. {
                    contents(ui);
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("question", &id))
                        .max_height(height)
                        .min_scrolled_height(height)
                        .auto_shrink([false, true])
                        .show(ui, contents);
                }
            });
        if defer {
            q.deferred = true
        }
        let (method, mut args) = if skip {
            ("ui.cancel", json!({}))
        } else {
            ("ui.respond", reply?)
        };
        q.submitting = true;
        q.error.clear();
        args["id"] = id.into();
        Some(Action::Answer(method, args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn draft_and_selection_survive_snapshot_and_retry() {
        let mut questions = Questions::default();
        let edit = json!({"id":"edit","method":"editor","prefill":"initial"});
        let select = json!({"id":"choose","method":"select","options":["A","B"]});
        questions.open(vec![edit.clone(), select.clone()]);
        questions.pending[0].text = "local edit".into();
        questions.pending[0].submitting = true;
        questions.pending[1].selection = Some(1);
        questions.pending[1].deferred = true;
        questions.add(edit.clone());
        questions.open(vec![select, edit]);
        assert_eq!(questions.pending.len(), 2);
        assert!(questions.pending[0].deferred);
        assert_eq!(questions.pending[0].selection, Some(1));
        questions.received("edit", Err("Disconnected".into()));
        assert_eq!(questions.pending[1].error, "Disconnected");
        assert_eq!(questions.pending[1].text, "local edit");
        assert!(!questions.pending[1].submitting);
        questions.received("edit", Ok(false));
        assert_eq!(questions.pending.len(), 1);
    }

    #[test]
    fn compact_composer_expands_to_show_enabled_choices_in_both_languages() {
        for zh in [false, true] {
            let state = (Questions::default(), false, None);
            let mut h = Harness::builder()
                .with_size(egui::vec2(320., 560.))
                .build_ui_state(
                    |ui, state| {
                        let (q, operator, answered): &mut (Questions, bool, Option<Value>) = state;
                        egui::TopBottomPanel::bottom("test-composer")
                            .frame(egui::Frame::NONE)
                            .show_inside(ui, |ui| {
                                if let Some(Action::Answer(_, p)) = q.show(ui, zh, *operator, 440.)
                                {
                                    *answered = Some(p);
                                }
                            });
                    },
                    state,
                );
            h.state_mut().0.add(json!({"method":"select","id":"q","title":"Workspace","options":["Preview","Release"]}));
            h.run_steps(3);
            h.get_by_label(if zh {
                "只读访问"
            } else {
                "Read-only access"
            });
            h.get_by_label("Release").click();
            h.run_steps(2);
            assert!(h.state().0.pending[0].selection.is_none());
            h.state_mut().1 = true;
            h.run_steps(2);
            h.get_by_label("Release").click();
            h.run_steps(2);
            h.get_by_label(if zh { "提交" } else { "Submit" }).click();
            h.run_steps(2);
            assert_eq!(h.state().2, Some(json!({"id":"q","value":"Release"})));
        }
    }
}

#[cfg(test)]
mod questionnaire_tests {
    use super::*;
    use eframe::egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn paged_answers_survive_reconnect_and_an_operator_role_change() {
        let request = json!({"method":"custom","kind":"ask_user_question","id":"q","questions":[
            {"header":"Target","question":"Which workspace?","options":[{"label":"Preview","description":"Validate first"},{"label":"Live"}]},
            {"question":"Which checks?","multiSelect":true,"options":[{"label":"Build"},{"label":"Test"}]},
            {"question":"When?","options":[]}]});
        let mut questions = Questions::default();
        questions.add(request.clone());
        let mut h = Harness::builder()
            .with_size(egui::vec2(330., 640.))
            .build_ui_state(
                |ui, state| {
                    let (q, op, reply): &mut (Questions, bool, Option<Value>) = state;
                    if let Some(Action::Answer(_, a)) = q.show(ui, false, *op, 600.) {
                        *reply = Some(a);
                    }
                },
                (questions, false, None),
            );
        h.run_steps(3);
        h.get_by_role_and_label(Role::RadioButton, "Live").click();
        h.run_steps(2);
        h.get_by_label("Which workspace?");
        h.state_mut().1 = true;
        h.run_steps(2);
        h.get_by_role_and_label(Role::RadioButton, "Live").click();
        h.run_steps(2);
        for label in ["Test", "Build"] {
            h.get_by_role_and_label(Role::CheckBox, label).click();
            h.run_steps(2);
        }
        h.state_mut().0.open(vec![request.clone()]);
        h.run_steps(2);
        h.get_by_label("Next").click();
        h.run_steps(2);
        h.get_by_role(Role::MultilineTextInput).focus();
        h.get_by_role(Role::MultilineTextInput)
            .type_text("  Friday ");
        h.run_steps(2);
        h.get_by_label("Submit answers").click();
        h.run_steps(2);
        let reply = h.state().2.as_ref().unwrap();
        assert!(pi_remote_protocol::questionnaire::accepts(
            &request,
            &reply["result"]
        ));
        assert_eq!(
            reply["result"]["answers"][1]["selected"],
            json!(["Build", "Test"])
        );
        assert_eq!(reply["result"]["answers"][2]["answer"], "Friday");
    }
}

#[cfg(test)]
mod image_review_tests {
    use super::*;
    use eframe::egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn pending_review_keeps_selection_across_snapshot_and_enforces_viewer_access() {
        let req = json!({"id":"proof","method":"custom","kind":"image_review","title":"Cover",
            "question":"Publish?","image":"","allowFeedback":false,"options":["Accept","Recolor"]});
        let mut pending = Questions::default();
        pending.add(req.clone());
        let mut h = Harness::builder().with_size(egui::vec2(330.,640.)).build_ui_state(
            |ui,state| {
                let (q,operator,result): &mut (Questions,bool,Option<Value>) = state;
                if let Some(Action::Answer("ui.respond",reply)) = q.show(ui,false,*operator,580.) {
                    *result = Some(reply);
                }
            }, (pending,false,None));
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Recolor").click();
        h.run_steps(2);
        h.state_mut().1 = true;
        h.run_steps(2);
        h.get_by_label("Submit").click();
        h.run_steps(2);
        assert!(h.state().2.is_none());
        h.get_by_label("Recolor").click();
        h.run_steps(2);
        h.get_by_label("Answer later").click();
        h.run_steps(2);
        h.state_mut().0.open(vec![req.clone()]);
        h.get_by_label("Show pending question").click();
        h.run_steps(2);
        h.get_by_label("Submit").click();
        h.run_steps(2);
        let reply = h.state().2.as_ref().unwrap();
        assert_eq!(reply["id"], "proof");
        assert_eq!(reply["result"], json!({"choice":"revise","label":"Recolor"}));
    }
}
