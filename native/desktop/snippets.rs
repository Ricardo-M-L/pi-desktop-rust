//! Independent styles shared with the Electron desktop's snippets directory.
mod data;
use crate::app::Lang;
pub(crate) use data::Active;
use data::{Action, Control, Item, Kind, Update};
use eframe::egui::{self, Ui};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

struct Worker {
    send: Option<Sender<Action>>,
    receive: Receiver<anyhow::Result<Update>>,
    join: Option<thread::JoinHandle<()>>,
}
impl Worker {
    fn start(ctx: &egui::Context, dir: PathBuf) -> Self {
        let (send, jobs) = mpsc::channel();
        let (reply, receive) = mpsc::channel();
        let wake = ctx.clone();
        let join = thread::spawn(move || {
            while let Ok(first) = jobs.recv() {
                let mut actions = Vec::from([first]);
                for op in jobs.try_iter() {
                    // Consecutive keystrokes and slider drags only need the final value on disk.
                    match (actions.last_mut(), op) {
                        (
                            Some(Action::Edit { id, css, .. }),
                            Action::Edit {
                                id: next,
                                css: body,
                                ..
                            },
                        ) if *id == next => *css = body,
                        (Some(Action::Set(id, key, val)), Action::Set(next, k, v))
                            if *id == next && *key == k =>
                        {
                            *val = v
                        }
                        (_, op) => actions.push(op),
                    }
                }
                for op in actions {
                    if reply.send(data::run(&dir, op)).is_err() {
                        return;
                    }
                    wake.request_repaint();
                }
            }
        });
        Self {
            send: Some(send),
            receive,
            join: Some(join),
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.send.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct Editor {
    id: String,
    body: String,
    last_sent: String,
}
#[derive(Default)]
pub struct Library {
    worker: Option<Worker>,
    pub active: Active,
    items: Vec<Item>,
    editing: Option<Editor>,
    creating: bool,
    saving_new: bool,
    pub loading: bool,
    name: String,
    source: String,
    removing: Option<String>,
    pub error: String,
}
impl Library {
    pub fn hydrate(&mut self, ctx: &egui::Context, dir: &Path) {
        if dir.is_dir() {
            self.open(ctx, dir);
        }
    }
    fn open(&mut self, ctx: &egui::Context, dir: &Path) {
        if self.worker.is_none() {
            self.worker = Some(Worker::start(ctx, dir.into()));
            self.loading = true;
            self.send(Action::Read);
        }
    }
    fn send(&mut self, op: Action) {
        if self
            .worker
            .as_ref()
            .and_then(|w| w.send.as_ref())
            .is_none_or(|s| s.send(op).is_err())
        {
            self.error = "The snippet worker stopped".into();
        }
    }
    pub fn poll(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let mut changed = false;
        for result in worker.receive.try_iter() {
            self.loading = false;
            match result {
                Err(e) => {
                    self.saving_new = false;
                    self.error = e.to_string();
                    continue;
                }
                Ok(Update::Listed(items)) => {
                    self.items = items;
                    self.editing = None;
                }
                Ok(Update::Removed(id)) => {
                    self.items.retain(|i| i.id != id);
                    if self.editing.as_ref().is_some_and(|editor| editor.id == id) {
                        self.editing = None;
                    }
                }
                Ok(Update::Changed(item)) => {
                    if let Some(i) = self.items.iter().position(|i| i.id == item.id) {
                        self.items[i] = item;
                    } else {
                        if self.saving_new {
                            self.creating = false;
                            self.saving_new = false;
                            self.name.clear();
                            self.source.clear();
                        }
                        self.items.push(item);
                        data::sort(&mut self.items);
                    }
                }
            }
            self.error.clear();
            changed = true;
        }
        if !changed {
            return false;
        }
        let active = Active::new(&self.items);
        if active == self.active {
            return false;
        }
        self.active = active;
        true
    }
    pub fn show(&mut self, ui: &mut Ui, dir: &Path, l: Lang) {
        let pane = ui.collapsing(
            l.t("CSS snippets", "CSS 样式片段", "Фрагменты CSS"),
            |ui| {
                self.open(ui.ctx(), dir);
                let mut op = None;
                ui.horizontal_wrapped(|ui| {
                    if button(
                        ui,
                        l.t("New snippet", "新建样式片段", "Новый фрагмент"),
                        "New snippet",
                    ) {
                        self.creating = true;
                    }
                    if button(
                        ui,
                        l.t("Reload snippets", "重新加载片段", "Обновить фрагменты"),
                        "Reload snippets",
                    ) {
                        op = Some(Action::Read);
                    }
                });
                if self.creating {
                    let name = ui.add(egui::TextEdit::singleline(&mut self.name).hint_text(l.t(
                        "Name",
                        "名称",
                        "Название",
                    )));
                    target(ui, &name, "Snippet name");
                    let css = ui.add(
                        egui::TextEdit::multiline(&mut self.source)
                            .code_editor()
                            .desired_rows(5)
                            .desired_width(f32::INFINITY),
                    );
                    target(ui, &css, "New snippet CSS");
                    ui.horizontal_wrapped(|ui| {
                        if button(
                            ui,
                            l.t("Insert template", "插入模板", "Вставить шаблон"),
                            "Insert snippet template",
                        ) {
                            self.source = include_str!("snippets/template.css").to_owned();
                            if self.name.trim().is_empty() {
                                self.name = l
                                    .t("Glass bubbles", "玻璃气泡", "Стеклянные сообщения")
                                    .into();
                            }
                        }
                        let save = ui.add_enabled(
                            !self.source.trim().is_empty() && !self.saving_new,
                            egui::Button::new(l.t(
                                "Save snippet",
                                "保存片段",
                                "Сохранить фрагмент",
                            )),
                        );
                        target(ui, &save, "Save snippet");
                        if save.clicked() {
                            op = Some(Action::Create {
                                name: self.name.clone(),
                                css: self.source.clone(),
                            });
                            self.saving_new = true;
                        }
                        if ui.button(l.t("Cancel", "取消", "Отмена")).clicked() {
                            self.creating = false;
                        }
                    });
                }
                for row in &self.items {
                    ui.push_id(&row.id, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let mut enabled = row.enabled;
                            let toggle = ui.checkbox(&mut enabled, &row.name);
                            target(ui, &toggle, &format!("Toggle snippet {}", row.id));
                            if toggle.changed() {
                                op = Some(Action::Enable(row.id.clone(), enabled));
                            }
                            if button(
                                ui,
                                l.t("Edit CSS", "编辑 CSS", "Изменить CSS"),
                                &format!("Edit snippet {}", row.id),
                            ) {
                                self.editing = if self
                                    .editing
                                    .as_ref()
                                    .is_some_and(|editor| editor.id == row.id)
                                {
                                    None
                                } else {
                                    Some(Editor {
                                        id: row.id.clone(),
                                        body: row.css.clone(),
                                        last_sent: row.css.clone(),
                                    })
                                };
                            }
                            if button(
                                ui,
                                l.t("Delete", "删除", "Удалить"),
                                &format!("Delete snippet {}", row.id),
                            ) {
                                self.removing = Some(row.id.clone());
                            }
                        });
                        if row.enabled {
                            for c in &row.controls {
                                let v = row.values.get(&c.id).unwrap_or(&c.default);
                                if let Some(next) = control(ui, c, v) {
                                    op = Some(Action::Set(row.id.clone(), c.id.clone(), next));
                                }
                            }
                        }
                        if let Some(editor) = &mut self.editing
                            && editor.id == row.id
                        {
                            let resp = ui.add(
                                egui::TextEdit::multiline(&mut editor.body)
                                    .code_editor()
                                    .desired_rows(6)
                                    .desired_width(f32::INFINITY),
                            );
                            target(ui, &resp, &format!("Snippet CSS {}", row.id));
                            if resp.changed() {
                                editor.body = data::bounded(&editor.body, 50_000).to_owned();
                                let before =
                                    std::mem::replace(&mut editor.last_sent, editor.body.clone());
                                op = Some(Action::Edit {
                                    id: row.id.clone(),
                                    before,
                                    css: editor.body.clone(),
                                });
                            }
                        }
                        if self.removing.as_deref() == Some(&row.id) {
                            ui.horizontal(|ui| {
                                if button(
                                    ui,
                                    l.t("Confirm deletion", "确认删除", "Подтвердить удаление"),
                                    "Confirm snippet deletion",
                                ) {
                                    op = Some(Action::Remove(row.id.clone()));
                                    self.removing = None;
                                }
                                if ui.button(l.t("Cancel", "取消", "Отмена")).clicked() {
                                    self.removing = None;
                                }
                            });
                        }
                    });
                }
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.error);
                }
                if let Some(op) = op {
                    self.send(op);
                }
            },
        );
        target(ui, &pane.header_response, "CSS snippets");
    }
}
fn control(ui: &mut Ui, c: &Control, v: &Value) -> Option<Value> {
    let value = match &c.kind {
        Kind::Toggle => {
            let mut value = v.as_bool().unwrap_or(false);
            let r = ui.checkbox(&mut value, &c.title);
            target(ui, &r, &c.title);
            r.changed().then(|| json!(value))
        }
        Kind::Color => {
            let mut value = v
                .as_str()
                .and_then(crate::theme::hex)
                .or_else(|| c.default.as_str().and_then(crate::theme::hex))
                .unwrap_or(egui::Color32::GRAY);
            ui.horizontal(|ui| {
                ui.label(&c.title);
                let r = ui.color_edit_button_srgba(&mut value);
                target(ui, &r, &c.title);
                r.changed().then(|| json!(crate::theme::format_hex(value)))
            })
            .inner
        }
        Kind::Number {
            min,
            max,
            step,
            unit,
        } => {
            let mut value = v.as_f64().or(c.default.as_f64()).unwrap_or(*min);
            let r = ui.add(
                egui::Slider::new(&mut value, *min..=max.max(*min))
                    .step_by(*step)
                    .text(&c.title)
                    .suffix(unit),
            );
            target(ui, &r, &c.title);
            r.changed().then(|| json!(value))
        }
    };
    value
}
fn button(ui: &mut Ui, text: &str, label: &str) -> bool {
    let r = ui.button(text);
    target(ui, &r, label);
    r.clicked()
}
fn target(ui: &Ui, r: &egui::Response, label: &str) {
    ui.ctx()
        .accesskit_node_builder(r.id, |n| n.set_label(label));
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, r, label);
}

#[cfg(test)]
mod tests;
