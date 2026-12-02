//! Translate viewport input using the mode selected by the PTY application.
use crate::terminal::Terminal;
use eframe::egui::{
    self, Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Response, Ui, Vec2,
};
use std::io::Write;
use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Tracking, Screen};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PointerModes {
    tracking: Tracking,
    encoding: Encoding,
    alternate: bool,
    cursor_keys: bool,
}
impl From<&Screen> for PointerModes {
    fn from(screen: &Screen) -> Self {
        Self {
            tracking: screen.mouse_protocol_mode(),
            encoding: screen.mouse_protocol_encoding(),
            alternate: screen.alternate_screen(),
            cursor_keys: screen.application_cursor(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Down(u8),
    Up(u8),
    Move(u8),
    Wheel(bool),
}

#[derive(Default)]
pub(crate) struct PanePointer {
    previous: PointerModes,
    held: u8,
    last_motion: Option<(u8, u16, u16)>,
    wheel_remainder: f32,
    local_drag: bool,
    processed_frame: Option<u64>,
    last_button_pos: Option<(Coordinates, Modifiers)>,
    thumb_grab: Option<f32>,
}

#[derive(Clone, Copy)]
struct Coordinates {
    column: u16,
    row: u16,
    x: u16,
    y: u16,
}
struct GridArea {
    bounds: Rect,
    cell: Vec2,
    rows: u16,
    cols: u16,
}
impl GridArea {
    fn at(&self, pos: Pos2) -> Coordinates {
        let offset = pos - self.bounds.min;
        let x = offset.x.clamp(0., (self.bounds.width() - 1.).max(0.));
        let y = offset.y.clamp(0., (self.bounds.height() - 1.).max(0.));
        Coordinates {
            column: (x / self.cell.x).floor() as u16 + 1,
            row: (y / self.cell.y).floor() as u16 + 1,
            x: x as u16,
            y: y as u16,
        }
    }
    fn selection(&self, pos: Pos2) -> (u16, u16) {
        let offset = pos - self.bounds.min;
        (
            ((offset.y / self.cell.y).floor() as u16).min(self.rows - 1),
            ((offset.x / self.cell.x).round() as u16).min(self.cols),
        )
    }
}
fn button_id(b: PointerButton) -> Option<u8> {
    match b {
        PointerButton::Primary => Some(0),
        PointerButton::Middle => Some(1),
        PointerButton::Secondary => Some(2),
        _ => None,
    }
}

impl PanePointer {
    fn cancel(&mut self, bytes: &mut Vec<u8>) {
        if let Some((pos, mods)) = self.last_button_pos.take() {
            for id in 0..3 {
                if self.held & (1 << id) != 0 {
                    self.report(self.previous, Action::Up(id), pos, mods, bytes);
                }
            }
        }
        self.held = 0;
        self.local_drag = false;
        self.last_motion = None;
        self.thumb_grab = None;
    }

    fn report(
        &mut self,
        modes: PointerModes,
        action: Action,
        pos: Coordinates,
        mods: Modifiers,
        bytes: &mut Vec<u8>,
    ) {
        match (modes.tracking, action) {
            (Tracking::None, _) => return,
            (Tracking::Press, Action::Down(_)) => (),
            (Tracking::Press, _)
            | (Tracking::PressRelease, Action::Move(_))
            | (Tracking::ButtonMotion, Action::Move(3)) => return,
            _ => (),
        }
        let sgr = matches!(modes.encoding, Encoding::Sgr | Encoding::SgrPixels);
        let mut code = match action {
            Action::Up(_) if !sgr => 3,
            Action::Down(button) | Action::Up(button) => button,
            Action::Move(button) => 32 + button,
            Action::Wheel(up) => {
                if up {
                    64
                } else {
                    65
                }
            }
        };
        if modes.tracking != Tracking::Press {
            code |= (u8::from(mods.shift) << 2)
                | (u8::from(mods.alt) << 3)
                | (u8::from(mods.ctrl) << 4);
        }
        let (x, y) = if modes.encoding == Encoding::SgrPixels {
            (pos.x, pos.y)
        } else {
            (pos.column, pos.row)
        };
        let motion = matches!(action, Action::Move(_)).then_some((code, x, y));
        if motion.is_some() && self.last_motion == motion {
            return;
        }
        self.last_motion = motion;
        if sgr {
            let suffix = if matches!(action, Action::Up(_)) {
                'm'
            } else {
                'M'
            };
            let _ = write!(bytes, "\x1b[<{code};{x};{y}{suffix}");
        } else if x <= 223 && y <= 223 {
            bytes.extend_from_slice(&[27, b'[', b'M', 32 + code, 32 + x as u8, 32 + y as u8]);
        }
    }

    fn wheel(
        &mut self,
        unit: MouseWheelUnit,
        delta: f32,
        cell: f32,
        rows: u16,
        application: bool,
        mods: Modifiers,
    ) -> isize {
        if delta == 0. || (application && mods.shift) {
            return 0;
        }
        let speed = if application && (mods.alt || mods.ctrl) {
            5.
        } else {
            1.
        };
        let amount = match unit {
            MouseWheelUnit::Point if application && delta.abs() < 50. => delta * 0.3 / cell,
            MouseWheelUnit::Point => delta / cell,
            MouseWheelUnit::Line => delta,
            MouseWheelUnit::Page => delta * f32::from(rows),
        };
        let amount = amount * speed;
        if unit != MouseWheelUnit::Point {
            return if application {
                amount.signum() as isize
            } else {
                amount.round() as isize
            };
        }
        self.wheel_remainder += amount;
        let lines = self.wheel_remainder.trunc();
        self.wheel_remainder -= lines;
        lines as isize
    }
}

#[derive(Clone, Copy)]
enum Input {
    Move(Pos2),
    Button(Pos2, PointerButton, bool, Modifiers),
    Wheel(MouseWheelUnit, f32, Modifiers),
    Gone,
    Blur,
}
pub(super) fn interact(
    ui: &Ui,
    response: &Response,
    t: &mut Terminal,
    cell: Vec2,
    live: bool,
) -> anyhow::Result<bool> {
    let frame = ui.ctx().cumulative_frame_nr();
    if t.pointer.processed_frame == Some(frame) {
        return Ok(false);
    }
    t.pointer.processed_frame = Some(frame);
    let grid = t.view();
    let (rows, cols) = grid.size;
    let modes = if live {
        grid.pointer_modes
    } else {
        PointerModes::default()
    };
    let start = crate::terminal_grid::grid_origin(response.rect);
    let area = GridArea {
        bounds: Rect::from_min_size(start, cell * egui::vec2(f32::from(cols), f32::from(rows))),
        cell,
        rows,
        cols,
    };
    if t.pointer.previous.tracking == Tracking::None && modes.tracking != Tracking::None {
        t.clear_selection();
    }
    let state = &mut t.pointer;
    if state.previous != modes {
        state.wheel_remainder = 0.;
        state.last_motion = None;
        if state.previous.tracking != modes.tracking {
            state.held = 0;
            state.local_drag = false;
        }
        state.previous = modes;
    }
    let (events, mut pos, modifiers, pointer_down) = ui.input(|input| {
        let events: Vec<_> = input
            .events
            .iter()
            .filter_map(|event| match *event {
                Event::PointerMoved(p) => Some(Input::Move(p)),
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => Some(Input::Button(pos, button, pressed, modifiers)),
                Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                } => Some(Input::Wheel(unit, delta.y, modifiers)),
                Event::PointerGone => Some(Input::Gone),
                Event::WindowFocused(false) => Some(Input::Blur),
                _ => None,
            })
            .collect();
        (
            events,
            input.pointer.hover_pos(),
            input.modifiers,
            input.pointer.any_down(),
        )
    });
    let accepts = |p: Pos2| {
        area.bounds.contains(p)
            && response.rect.contains(p)
            && ui.ctx().layer_id_at(p) == Some(response.layer_id)
    };
    let mut focus = false;
    let mut local = modes.tracking == Tracking::None || state.local_drag;
    let mut bytes = Vec::new();
    let mut scroll = 0;
    for event in events {
        match event {
            Input::Button(p, button, pressed, mods) => {
                pos = Some(p);
                let Some(id) = button_id(button) else {
                    continue;
                };
                if pressed {
                    if !accepts(p) {
                        continue;
                    }
                    focus = true;
                    if modes.tracking == Tracking::None
                        || (!cfg!(target_os = "macos") && mods.shift)
                    {
                        if id == 0 {
                            state.local_drag = true;
                            local = true;
                        }
                        continue;
                    }
                    state.held |= 1 << id;
                    state.last_button_pos = Some((area.at(p), mods));
                    state.report(modes, Action::Down(id), area.at(p), mods, &mut bytes);
                } else {
                    if id == 0 {
                        local |= state.local_drag;
                        state.local_drag = false;
                    }
                    if state.held & (1 << id) != 0 {
                        state.held &= !(1 << id);
                        state.report(modes, Action::Up(id), area.at(p), mods, &mut bytes);
                    }
                }
            }
            Input::Move(p) => {
                pos = Some(p);
                if modes.tracking == Tracking::None || state.local_drag {
                    continue;
                }
                if state.held != 0 || (!pointer_down && accepts(p)) {
                    let button = state.held.trailing_zeros().min(3) as u8;
                    if state.held != 0 {
                        state.last_button_pos = Some((area.at(p), modifiers));
                    }
                    state.report(
                        modes,
                        Action::Move(button),
                        area.at(p),
                        modifiers,
                        &mut bytes,
                    );
                }
            }
            Input::Wheel(unit, delta, mods) => {
                let Some(p) = pos.filter(|p| accepts(*p)) else {
                    continue;
                };
                let report = matches!(
                    modes.tracking,
                    Tracking::PressRelease | Tracking::ButtonMotion | Tracking::AnyMotion
                );
                let lines = state.wheel(unit, delta, cell.y, rows, report || modes.alternate, mods);
                if lines == 0 {
                    continue;
                }
                if report {
                    state.report(
                        modes,
                        Action::Wheel(lines > 0),
                        area.at(p),
                        mods,
                        &mut bytes,
                    );
                } else if modes.alternate {
                    bytes.extend_from_slice(&[
                        27,
                        if modes.cursor_keys { b'O' } else { b'[' },
                        if lines > 0 { b'A' } else { b'B' },
                    ]);
                } else {
                    scroll += lines;
                }
            }
            Input::Gone => {
                pos = None;
                state.last_motion = None;
            }
            Input::Blur => state.cancel(&mut bytes),
        }
    }
    if !bytes.is_empty() {
        t.input_bytes(bytes)?;
    }
    if scroll != 0 {
        t.scroll(scroll);
    }
    if local {
        if response.drag_started_by(PointerButton::Primary)
            && let Some(p) = ui
                .input(|i| i.pointer.press_origin())
                .filter(|p| accepts(*p))
        {
            let start = area.selection(p);
            t.clear_selection();
            t.selection = Some((start, start));
        }
        if (response.dragged_by(PointerButton::Primary)
            || response.drag_stopped_by(PointerButton::Primary))
            && let Some(p) = response.interact_pointer_pos()
            && let Some((_, end)) = &mut t.selection
        {
            *end = area.selection(p);
        }
        if let Some(p) = response.interact_pointer_pos().filter(|p| accepts(*p)) {
            let cell = area.at(p);
            let at = (cell.row - 1, cell.column - 1);
            if response.triple_clicked() {
                t.select_at(at, true);
            } else if response.double_clicked() {
                t.select_at(at, false);
            } else if response.secondary_clicked() {
                if !t.selected().is_some_and(|(a, b)| a <= at && at < b) {
                    t.select_at(at, false);
                }
            } else if response.clicked() {
                t.clear_selection();
            }
        }
    }
    Ok(focus)
}

pub(super) fn scrollbar(ui: &mut Ui, pane: &Response, t: &mut Terminal) {
    let grid = t.view();
    let history = grid.history_rows;
    if history == 0 {
        t.pointer.thumb_grab = None;
        return;
    }
    let rows = usize::from(grid.size.0);
    let offset = grid.scrollback;
    let area = pane.rect.shrink2(egui::vec2(2., 4.));
    let track = Rect::from_min_max(egui::pos2(area.right() - 12., area.top()), area.max);
    let height = (track.height() * rows as f32 / (rows + history) as f32)
        .max(18.)
        .min(track.height());
    let travel = track.height() - height;
    if travel < 1. {
        return;
    }
    let thumb_y = track.top() + travel * (1. - offset as f32 / history as f32);
    let thumb = Rect::from_min_size(
        egui::pos2(track.left(), thumb_y),
        egui::vec2(track.width(), height),
    );
    let response = ui.interact(
        track,
        pane.id.with("scrollbar"),
        egui::Sense::click_and_drag(),
    );
    if (response.is_pointer_button_down_on() || response.clicked())
        && let Some(p) = response.interact_pointer_pos()
    {
        let grab = t.pointer.thumb_grab.get_or_insert_with(|| {
            if thumb.contains(p) {
                p.y - thumb.top()
            } else {
                height * 0.5
            }
        });
        let fraction = ((p.y - *grab - track.top()) / travel).clamp(0., 1.);
        let wanted = ((1. - fraction) * history as f32).round() as isize;
        t.scroll(wanted - offset as isize);
    } else {
        t.pointer.thumb_grab = None;
    }
    let alpha = if response.hovered() { 56 } else { 31 };
    let color = if response.is_pointer_button_down_on() {
        ui.visuals().hyperlink_color
    } else if ui.visuals().dark_mode {
        egui::Color32::from_white_alpha(alpha)
    } else {
        egui::Color32::from_black_alpha(alpha)
    };
    ui.painter_at(track)
        .rect_filled(thumb.shrink2(egui::vec2(2., 0.)), 4, color);
}

impl Terminal {
    pub(crate) fn hide_pointer(&mut self) -> anyhow::Result<()> {
        if self.pointer.held != 0 || self.pointer.local_drag || self.pointer.thumb_grab.is_some() {
            let mut bytes = Vec::new();
            self.pointer.cancel(&mut bytes);
            if !bytes.is_empty() {
                self.input_bytes(bytes)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_coordinates_do_not_wrap_and_x10_only_sends_unmodified_presses() {
        let mut parser = vt100::Parser::default();
        parser.process(b"\x1b[?9h");
        let mut mouse = PanePointer::default();
        let mode = PointerModes::from(parser.screen());
        let pos = Coordinates {
            column: 223,
            row: 2,
            x: 700,
            y: 34,
        };
        let mut bytes = Vec::new();
        for action in [
            Action::Down(2),
            Action::Up(2),
            Action::Move(2),
            Action::Wheel(true),
        ] {
            mouse.report(mode, action, pos, Modifiers::CTRL, &mut bytes);
        }
        mouse.report(
            mode,
            Action::Down(2),
            Coordinates { column: 224, ..pos },
            Modifiers::NONE,
            &mut bytes,
        );
        assert_eq!(bytes, [27, 91, 77, 34, 255, 34]);
    }
    #[test]
    fn a_partial_trackpad_scroll_accumulates_per_pane() {
        let mut mouse = PanePointer::default();
        for _ in 0..3 {
            assert_eq!(
                mouse.wheel(MouseWheelUnit::Point, 16., 16., 20, true, Modifiers::NONE),
                0
            );
        }
        assert_eq!(
            mouse.wheel(MouseWheelUnit::Point, 16., 16., 20, true, Modifiers::NONE),
            1
        );
        assert_eq!(
            mouse.wheel(MouseWheelUnit::Line, 1., 16., 20, true, Modifiers::SHIFT),
            0
        );
        assert_eq!(
            mouse.wheel(MouseWheelUnit::Page, -1., 16., 20, false, Modifiers::NONE),
            -20
        );
    }
    #[test]
    fn xterm_mode_switches_preserve_sgr_and_report_each_focus_request() {
        let mut parser = vt100::Parser::default();
        parser.process(b"\x1b[?1003h\x1b[?1004h\x1b[?1006h\x1b[?1005h");
        assert_eq!(parser.screen().mouse_protocol_encoding(), Encoding::Sgr);
        let first = parser.screen().focus_request();
        parser.process(b"\x1b[?1000l\x1b[?1004l\x1b[?1004h\x1b[?1016h");
        assert_eq!(parser.screen().mouse_protocol_mode(), Tracking::None);
        assert_eq!(
            parser.screen().mouse_protocol_encoding(),
            Encoding::SgrPixels
        );
        assert_ne!(parser.screen().focus_request(), first);
        let mut copy = vt100::Parser::default();
        copy.process(&parser.screen().input_mode_formatted());
        assert!(copy.screen().focus_reporting());
        assert_eq!(copy.screen().mouse_protocol_encoding(), Encoding::SgrPixels);
        let previous = parser.screen().focus_request();
        parser.process(b"\x1bc\x1b[?1004h");
        assert_ne!(parser.screen().focus_request(), previous);
        assert_ne!(parser.screen().focus_request(), first);
    }
}
