use super::{
    Element, Export, Page, Target, Tool,
    render::{self, Item, Stroke},
};
use crate::app::Lang;
use anyhow::{Result, ensure};
use eframe::egui::{self, Color32, Pos2, Rect, Ui, Vec2};
use image::RgbaImage;

pub(super) enum Action {
    Close,
    Finish,
    Inspect(Pos2, bool, bool),
    Scroll(Pos2, f32),
}

pub(super) struct Editor {
    image: RgbaImage,
    texture: egui::TextureHandle,
    frame: u64,
    tool: Tool,
    pub depth: u8,
    hover: Option<Element>,
    last: Option<Pos2>,
    awaiting: bool,
    scrolling: bool,
    multi: Vec<Element>,
    start: Option<Pos2>,
    pending: Option<Target>,
    comment: String,
    focus_comment: bool,
    strokes: Vec<Stroke>,
    items: Vec<Item>,
    error: String,
}

const RED: Color32 = Color32::from_rgb(239, 68, 68);
fn qa(ui: &Ui, response: &egui::Response, label: &str) {
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, response, label);
    let _ = (ui, response, label);
}
fn normalized(rect: Rect, p: Pos2) -> Pos2 {
    ((p - rect.min) / rect.size())
        .clamp(Vec2::ZERO, Vec2::splat(1.))
        .to_pos2()
}
fn screen(rect: Rect, p: Pos2) -> Pos2 {
    rect.min + p.to_vec2() * rect.size()
}
fn box_rect(frame: Rect, r: Rect) -> Rect {
    Rect::from_two_pos(screen(frame, r.min), screen(frame, r.max))
}
fn outline(p: &egui::Painter, r: Rect, c: Color32) {
    p.rect_stroke(
        r,
        1.,
        egui::Stroke::new(2.0_f32, c),
        egui::StrokeKind::Inside,
    );
}

fn draw(p: &egui::Painter, rect: Rect, tool: Tool, a: Pos2, b: Pos2) {
    let (a, b) = (screen(rect, a), screen(rect, b));
    let bounds = Rect::from_two_pos(a, b);
    match tool {
        Tool::Select | Tool::Rect => outline(p, bounds, RED),
        Tool::Ellipse => {
            p.add(egui::Shape::ellipse_stroke(
                bounds.center(),
                bounds.size() * 0.5,
                egui::Stroke::new(2.5_f32, RED),
            ));
        }
        Tool::Arrow => {
            p.line_segment([a, b], (2.5, RED));
            p.add(egui::Shape::convex_polygon(
                render::arrow_head(a, b, 10.).to_vec(),
                RED,
                egui::Stroke::NONE,
            ));
        }
    }
}
fn texture(image: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    )
}

impl Editor {
    #[cfg(feature = "qa-input")]
    pub(super) fn status(&self) -> serde_json::Value {
        serde_json::json!({"size":self.image.dimensions(),"frame":self.frame,"hover":self.hover.as_ref().map(|e|&e.selector),
        "pending":self.pending.is_some(),"selected":self.multi.len(),"items":self.items.len(),"strokes":self.strokes.len(),"scrolling":self.scrolling,"error":self.error})
    }
    pub fn new(ctx: &egui::Context, image: RgbaImage, frame: u64) -> Self {
        let texture = ctx.load_texture(
            "browser annotation frame",
            texture(&image),
            egui::TextureOptions::LINEAR,
        );
        Self {
            image,
            texture,
            frame,
            tool: Tool::Select,
            depth: 0,
            hover: None,
            last: None,
            awaiting: false,
            scrolling: false,
            multi: vec![],
            start: None,
            pending: None,
            comment: String::new(),
            focus_comment: false,
            strokes: vec![],
            items: vec![],
            error: String::new(),
        }
    }
    pub fn set_frame(&mut self, image: RgbaImage, frame: u64) {
        self.texture
            .set(texture(&image), egui::TextureOptions::LINEAR);
        self.image = image;
        self.frame = frame;
        self.last = None;
        self.hover = None;
        self.multi.clear();
        self.start = None;
        self.scrolling = false;
    }
    fn begin_note(&mut self, t: Target) {
        self.pending = Some(t);
        self.hover = None;
        self.comment.clear();
        self.focus_comment = true;
    }
    pub fn picked(&mut self, el: Option<Element>, click: bool, multi: bool) {
        if click {
            self.awaiting = false;
        }
        if self.pending.is_some() || self.scrolling || self.tool != Tool::Select {
            return;
        }
        if !click {
            self.hover = el;
            return;
        }
        let Some(el) = el else { return };
        if !self.multi.iter().any(|p| p.selector == el.selector) {
            self.multi.push(el);
        }
        if !multi {
            let group = std::mem::take(&mut self.multi);
            self.begin_note(Target::Elements(group));
        }
    }
    fn commit(&mut self, logical: Vec2) -> Result<()> {
        let Some(target) = self.pending.as_ref() else {
            return Ok(());
        };
        let crop = render::crop(
            &self.image,
            logical,
            target,
            true,
            self.strokes
                .iter()
                .copied()
                .filter(|s| s.frame == self.frame),
        )?;
        let retained: usize = self.items.iter().map(|item| item.crop.as_raw().len()).sum();
        ensure!(
            crop.as_raw().len() <= crate::clipboard::MAX_BITMAP_BYTES.saturating_sub(retained),
            "These annotations exceed the image size limit. Add the current selection in a separate message."
        );
        self.items.push(Item {
            comment: render::comment(target, &self.comment),
            frame: self.frame,
            crop,
            target: self.pending.take().unwrap(),
        });
        self.comment.clear();
        self.last = None;
        Ok(())
    }
    fn has_marks(&self) -> bool {
        self.strokes.iter().any(|s| s.frame == self.frame)
    }
    pub fn export(&mut self, page: &Page, logical: Vec2, lang: Lang) -> Result<Export> {
        if self.items.is_empty() {
            let strokes: Vec<_> = self
                .strokes
                .iter()
                .copied()
                .filter(|s| s.frame == self.frame)
                .collect();
            ensure!(!strokes.is_empty(), "Add an annotation first");
            let bounds = strokes.iter().fold(Rect::NOTHING, |r, s| {
                r.union(Rect::from_two_pos(s.start, s.end))
            });
            let target = Target::Area(bounds);
            let crop = render::crop(&self.image, logical, &target, false, strokes.into_iter())?;
            self.items.push(Item {
                target,
                comment: lang.t("Selected area", "选中区域", "Выделенная область").into(),
                crop,
                frame: self.frame,
            });
        }
        Ok(Export::new(
            page,
            std::mem::take(&mut self.items),
            logical,
            lang,
        ))
    }
    fn undo(&mut self) {
        if self.strokes.pop().is_none() {
            self.items.pop();
        }
    }
    fn toolbar(&mut self, ui: &mut Ui, f: Rect, l: Lang) -> (Rect, Option<Action>) {
        let mut action = None;
        let top = f.bottom() - if f.width() < 430. { 65. } else { 43. };
        let margin = 5.;
        let location = Rect::from_min_max(
            egui::pos2(f.left() + margin, top.max(f.top())),
            f.max - Vec2::splat(margin),
        );
        let result = ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("annotation-tools")
                .max_rect(location),
            |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        ui.set_max_width(location.width() - 14.);
                        ui.horizontal_wrapped(|ui| {
                            for (tool, icon, title, key) in [
                                (
                                    Tool::Select,
                                    "⌖",
                                    l.t(
                                        "Select element or area",
                                        "选取元素或区域",
                                        "Выбрать элемент или область",
                                    ),
                                    "select",
                                ),
                                (Tool::Arrow, "↗", l.t("Arrow", "箭头", "Стрелка"), "arrow"),
                                (
                                    Tool::Rect,
                                    "□",
                                    l.t("Rectangle", "矩形", "Прямоугольник"),
                                    "rectangle",
                                ),
                                (
                                    Tool::Ellipse,
                                    "○",
                                    l.t("Ellipse", "椭圆", "Эллипс"),
                                    "ellipse",
                                ),
                            ] {
                                let button = ui
                                    .selectable_label(self.tool == tool, icon)
                                    .on_hover_text(title);
                                qa(ui, &button, &format!("Annotation tool {key}"));
                                if button.clicked() {
                                    self.tool = tool;
                                    self.hover = None;
                                    self.last = None;
                                    self.multi.clear();
                                    self.start = None;
                                }
                            }
                            let undo = ui
                                .add_enabled(
                                    !self.strokes.is_empty() || !self.items.is_empty(),
                                    egui::Button::new("↶"),
                                )
                                .on_hover_text(l.t("Undo", "撤销", "Отменить"));
                            qa(ui, &undo, "Undo browser annotation");
                            if undo.clicked() {
                                self.undo();
                            }
                            let cancel = ui.small_button(l.t("Cancel", "取消", "Отмена"));
                            qa(ui, &cancel, "Cancel browser annotations");
                            if cancel.clicked() {
                                action = Some(Action::Close);
                            }
                            let count = if self.items.is_empty() {
                                usize::from(self.has_marks())
                            } else {
                                self.items.len()
                            };
                            let title = l.t("Add to chat", "添加到对话", "Добавить в чат");
                            let add = ui.add_enabled(
                                count > 0 && !self.scrolling && self.pending.is_none(),
                                egui::Button::new(if count > 0 {
                                    format!("{title} ({count})")
                                } else {
                                    title.to_owned()
                                }),
                            );
                            qa(ui, &add, "Add browser annotations to chat");
                            if add.clicked() {
                                action = Some(Action::Finish);
                            }
                        });
                    })
                    .response
                    .rect
            },
        );
        (result.inner, action)
    }
    fn note(&mut self, ui: &mut Ui, frame: Rect, logical: Vec2, l: Lang) {
        let Some(t) = &self.pending else { return };
        let target = box_rect(frame, t.rect());
        let size = egui::vec2(265_f32.min(frame.width()), 112_f32.min(frame.height()));
        let x = target
            .left()
            .clamp(frame.left(), (frame.right() - size.x).max(frame.left()));
        let y = if target.bottom() + 8. + size.y <= frame.bottom() {
            target.bottom() + 8.
        } else {
            (target.top() - size.y - 8.).max(frame.top())
        };
        let pos = Rect::from_min_size(egui::pos2(x, y), size);
        let mut save = false;
        let mut cancel = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("browser-annotation-comment")
                .max_rect(pos),
            |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width((size.x - 18.).max(40.));
                    let edit = ui.add(
                        egui::TextEdit::multiline(&mut self.comment)
                            .desired_rows(2)
                            .return_key(Some(egui::KeyboardShortcut::new(
                                egui::Modifiers::SHIFT,
                                egui::Key::Enter,
                            )))
                            .desired_width(f32::INFINITY)
                            .hint_text(l.t("Add a comment…", "添加评论…", "Добавьте комментарий…")),
                    );
                    qa(ui, &edit, "Browser annotation comment");
                    if std::mem::take(&mut self.focus_comment) {
                        edit.request_focus();
                    }
                    if edit.has_focus() {
                        save |= ui
                            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                    }
                    ui.horizontal(|ui| {
                        cancel = ui.small_button(l.t("Cancel", "取消", "Отмена")).clicked();
                        let save_button =
                            ui.button(l.t("Save annotation", "保存批注", "Сохранить аннотацию"));
                        qa(ui, &save_button, "Save browser annotation");
                        save |= save_button.clicked();
                    });
                });
            },
        );
        save |= ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        if save {
            if let Err(e) = self.commit(logical) {
                self.error = e.to_string();
            }
        } else if cancel {
            self.pending = None;
            self.last = None;
        }
    }
    pub fn show(&mut self, ui: &mut Ui, space: Rect, logical: Vec2, l: Lang) -> Option<Action> {
        if space.width() < 1. || space.height() < 1. {
            return None;
        }
        let ratio = self.image.width() as f32 / self.image.height() as f32;
        let width = space.width().min(space.height() * ratio);
        let f = Rect::from_center_size(space.center(), egui::vec2(width, width / ratio));
        #[cfg(feature = "qa-input")]
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new("qa-browser-annotation-frame"), f));
        let response = ui.interact(
            f,
            ui.id().with("annotation-document"),
            egui::Sense::click_and_drag(),
        );
        qa(ui, &response, "Browser annotation surface");
        let painter = ui.painter().with_clip_rect(f);
        painter.image(
            self.texture.id(),
            f,
            Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );
        let accent = ui.visuals().hyperlink_color;
        for s in &self.strokes {
            if s.frame == self.frame {
                draw(&painter, f, s.tool, s.start, s.end);
            }
        }
        for (index, item) in self
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.frame == self.frame)
        {
            let rect = box_rect(f, item.target.rect());
            outline(&painter, rect, RED);
            painter.text(
                rect.left_top(),
                egui::Align2::LEFT_TOP,
                format!("#{}", index + 1),
                egui::FontId::proportional(14.),
                RED,
            );
        }
        for el in &self.multi {
            outline(&painter, box_rect(f, el.rect()), accent);
        }
        if let Some(el) = &self.hover {
            let rect = box_rect(f, el.rect());
            outline(&painter, rect, accent);
            if !el.tag.is_empty() {
                let description = if el.role.is_empty() {
                    el.tag.clone()
                } else {
                    format!("{} · {}", el.tag, el.role)
                };
                let label = if let Some(size) = el.styles.get("font-size") {
                    format!("{description}  {size}")
                } else {
                    description
                };
                let galley = painter.layout_no_wrap(
                    label,
                    egui::FontId::monospace(11.),
                    ui.visuals().text_color(),
                );
                let pos = egui::pos2(
                    rect.left().max(f.left()),
                    (rect.top() - galley.size().y - 3.).max(f.top()),
                );
                painter.rect_filled(
                    Rect::from_min_size(pos, galley.size()).expand(2.),
                    3.,
                    ui.visuals().window_fill(),
                );
                painter.galley(pos, galley, ui.visuals().text_color());
            }
        }
        let cursor = ui.input(|i| i.pointer.interact_pos());
        if let (Some(a), Some(p)) = (self.start, cursor) {
            draw(&painter, f, self.tool, a, normalized(f, p));
        }
        if let Some(t) = &self.pending {
            outline(&painter, box_rect(f, t.rect()), RED);
        }
        let (bar, action) = self.toolbar(ui, f, l);
        if !self.error.is_empty() {
            painter.text(
                f.left_top(),
                egui::Align2::LEFT_TOP,
                &self.error,
                egui::FontId::proportional(13.),
                ui.visuals().error_fg_color,
            );
        }
        if action.is_some() {
            return action;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if self.pending.take().is_some() {
                self.last = None;
            } else if !self.multi.is_empty() {
                self.multi.clear();
            } else {
                return Some(Action::Close);
            }
            return None;
        }
        if self.pending.is_some() {
            self.note(ui, f, logical, l);
            return None;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            self.undo();
        }
        let Some(cursor) = cursor else {
            self.last = None;
            self.hover = None;
            return None;
        };
        let inside = f.contains(cursor) && !bar.contains(cursor);
        if !inside && self.start.is_none() {
            self.last = None;
            self.hover = None;
            return None;
        }
        let at = normalized(f, cursor);
        let delta = ui.input(|i| i.raw_scroll_delta.y);
        if inside && delta != 0. && self.start.is_none() {
            self.scrolling = true;
            self.hover = None;
            self.awaiting = false;
            self.multi.clear();
            return Some(Action::Scroll(at, -delta * logical.y / f.height().max(1.)));
        }
        if self.awaiting || self.scrolling {
            return None;
        }
        if response.drag_started() || response.clicked() {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(cursor);
            if f.contains(origin) && !bar.contains(origin) {
                self.start = Some(normalized(f, origin));
            }
        }
        if (response.drag_stopped() || response.clicked())
            && let Some(a) = self.start.take()
        {
            let drag = ((at - a) * logical).length() >= 6.;
            if self.tool != Tool::Select {
                if drag {
                    self.strokes.push(Stroke {
                        tool: self.tool,
                        start: a,
                        end: at,
                        frame: self.frame,
                    });
                }
            } else if drag {
                self.begin_note(Target::Area(Rect::from_two_pos(a, at)));
            } else {
                self.awaiting = true;
                return Some(Action::Inspect(at, true, ui.input(|i| i.modifiers.shift)));
            }
            return None;
        }
        if self.tool == Tool::Select && self.start.is_none() && inside {
            let step = ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    1i8
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    -1
                } else {
                    0
                }
            });
            self.depth = self.depth.saturating_add_signed(step).min(12);
            if step != 0 || self.last != Some(at) {
                self.last = Some(at);
                return Some(Action::Inspect(at, false, false));
            }
        }
        None
    }
}
