//! Release-optimized test builds can feed the normal egui input path over stdin.
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2};
use std::{
    collections::VecDeque,
    io::{self, BufRead},
    sync::mpsc::{self, Receiver},
};

fn keyboard_observer() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("PI_DESKTOP_QA_WATCH_KEYBOARD").is_some())
}

pub(crate) fn navigation_frame(ctx: &egui::Context, phase: &'static str, query: &str, first: &str) {
    if !keyboard_observer() {
        return;
    }
    let id = egui::Id::new("observed-navigation-frame");
    let changed = ctx.data_mut(|d| {
        let last = d.get_temp_mut_or_default::<(&'static str, String, String)>(id);
        if last.0 == phase && last.1 == query && last.2 == first {
            return false;
        }
        last.0 = phase;
        query.clone_into(&mut last.1);
        first.clone_into(&mut last.2);
        true
    });
    if changed {
        println!("PI_NAV_FRAME {}", serde_json::json!([phase, query, first]));
    }
}

pub fn target(ctx: &egui::Context, label: &str, point: Pos2) {
    if keyboard_observer() {
        return;
    }
    let id = egui::Id::new(("qa-click", label));
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        d.insert_temp(id, point);
        d.insert_temp(id.with("last-visible-frame"), frame);
    });
}

pub fn target_widget(ui: &egui::Ui, response: &egui::Response, label: &str) {
    if keyboard_observer() {
        return;
    }
    let target_id = egui::Id::new(("qa-click", label));
    let reveal_id = egui::Id::new("qa-reveal-control");
    let clip = ui.clip_rect();
    let center = response.rect.center();
    let frame = ui.ctx().cumulative_frame_nr();
    let visible = clip.contains(center);
    let reveal = ui.data_mut(|data| {
        if visible {
            data.insert_temp(target_id, center);
            data.insert_temp(target_id.with("last-visible-frame"), frame);
        } else {
            data.remove::<Pos2>(target_id);
        }
        let requested = data.get_temp::<String>(reveal_id).as_deref() == Some(label);
        if requested && visible {
            data.remove::<String>(reveal_id);
        }
        requested && !visible
    });
    if reveal {
        response.scroll_to_me_animation(
            Some(egui::Align::Center),
            egui::style::ScrollAnimation::none(),
        );
        ui.ctx().request_repaint();
    }
}
#[derive(Clone, Copy)]
enum HistoryStep {
    Last,
    Earlier(u16),
    BackAtLast,
}

pub struct Driver {
    input: Receiver<String>,
    popup_input: Receiver<()>,
    release_popup: Option<Pos2>,
    pending_popup: bool,
    frames: VecDeque<Vec<Event>>,
    pub composer: Option<Pos2>,
    pub watch_terminal: bool,
    pub history_session: Option<Pos2>,
    pub history_rail: Option<egui::Rect>,
    history_step: Option<HistoryStep>,
}
fn named_key(chord: &str) -> Option<(Key, Modifiers)> {
    let mut parts = chord.rsplit('+');
    let key = Key::from_name(parts.next()?)?;
    let mut modifiers = Modifiers::NONE;
    for part in parts {
        modifiers |= match part {
            "Shift" => Modifiers::SHIFT,
            "Control" => Modifiers::CTRL,
            "Alt" => Modifiers::ALT,
            "Meta" => Modifiers::MAC_CMD,
            _ => return None,
        };
    }
    Some((key, modifiers))
}

impl Driver {
    pub fn start(ctx: &egui::Context) -> Option<Self> {
        if std::env::var_os("PI_DESKTOP_QA_INPUT").is_none() {
            return None;
        }
        if let Some(path) = std::env::var_os("PI_DESKTOP_QA_PASTE_HTML") {
            let html = std::fs::read_to_string(path).expect("Cannot read QA paste fixture");
            ctx.data_mut(|m| m.insert_temp(egui::Id::new("qa-paste-html"), html));
        }
        let (send, input) = mpsc::channel();
        let (show, popup_input) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                #[cfg(target_os = "macos")]
                if let Some(key) = line.strip_prefix("MAC_BROWSER_KEY ") {
                    crate::browser::qa_keys::enqueue(key.to_owned());
                    continue;
                }
                if line == "OPEN_NOTICE" {
                    if show.send(()).is_err() {
                        break;
                    }
                    wake.request_repaint_of(crate::notification_ui::popup_id());
                } else {
                    if send.send(line).is_err() {
                        break;
                    }
                    wake.request_repaint_of(egui::ViewportId::ROOT);
                }
            }
        });
        Some(Self {
            input,
            popup_input,
            release_popup: None,
            pending_popup: false,
            frames: VecDeque::new(),
            composer: None,
            watch_terminal: false,
            history_session: None,
            history_rail: None,
            history_step: None,
        })
    }
    fn click_at(&mut self, pos: Pos2) {
        self.pointer_click(pos, PointerButton::Primary);
    }
    fn pointer_click(&mut self, pos: Pos2, button: PointerButton) {
        for pressed in [true, false] {
            self.frames.push_back(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
    }
    pub fn history_visible(&mut self, text: &str, active: usize, ctx: &egui::Context) {
        let (Some(step), Some(rect)) = (self.history_step, self.history_rail) else {
            return;
        };
        let expected = match step {
            HistoryStep::Earlier(i) => i,
            HistoryStep::Last | HistoryStep::BackAtLast => 1000,
        };
        if active + 1 != usize::from(expected) || text != format!("PI_HISTORY_{expected:04}") {
            return;
        }
        match step {
            HistoryStep::BackAtLast => {
                self.history_step = None;
                println!("PI_QA_HISTORY_VISIBLE");
            }
            HistoryStep::Earlier(993) => {
                self.history_step = Some(HistoryStep::BackAtLast);
                self.click_at(egui::pos2(rect.center().x, rect.bottom() - 4.));
            }
            _ => {
                self.history_step = Some(HistoryStep::Earlier(expected - 1));
                let gap = ((rect.height() - 12.) / 999.).min(12.);
                let first = rect.center().y - 999. * gap * 0.5;
                self.click_at(egui::pos2(
                    rect.center().x,
                    first + f32::from(expected - 2) * gap,
                ));
            }
        }
        ctx.request_repaint();
    }
    pub fn input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if raw.viewport_id != egui::ViewportId::ROOT {
            if raw.viewport_id == crate::notification_ui::popup_id() {
                self.pending_popup |= self.popup_input.try_recv().is_ok();
                let click = if let Some(pos) = self.release_popup.take() {
                    Some((pos, false))
                } else if self.pending_popup {
                    ctx.data(|d| d.get_temp::<Pos2>(egui::Id::new("qa-notice-button")))
                        .map(|pos| {
                            self.pending_popup = false;
                            self.release_popup = Some(pos);
                            (pos, true)
                        })
                } else {
                    None
                };
                if let Some((pos, pressed)) = click {
                    raw.events.push(Event::PointerMoved(pos));
                    raw.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                    ctx.request_repaint_of(raw.viewport_id);
                } else if self.pending_popup {
                    ctx.request_repaint_of(raw.viewport_id);
                }
            }
            return;
        }
        if self.frames.is_empty() {
            let Ok(text) = self.input.try_recv() else {
                return;
            };
            // Several stdin messages can share one OS wakeup. After taking a
            // message, schedule the next one even for read-only queries.
            ctx.request_repaint();
            if text == "VOICE_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-voice-status"), true));
                ctx.request_repaint();
                return;
            }
            #[cfg(target_os = "macos")]
            if let Some(mode) = text.strip_prefix("MAC_APPEARANCE ") {
                use objc2::MainThreadMarker;
                use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication};
                if let Some(mtm) = MainThreadMarker::new() {
                    let app = NSApplication::sharedApplication(mtm);
                    let name = match mode {
                        "dark" => Some(unsafe { NSAppearanceNameDarkAqua }),
                        "light" => Some(unsafe { NSAppearanceNameAqua }),
                        _ => None,
                    };
                    // Scope the OS appearance change to this QA process. AppKit sends the normal window event.
                    let appearance = name.and_then(NSAppearance::appearanceNamed);
                    app.setAppearance(appearance.as_deref());
                }
                return;
            }
            if text == "CAPTURE_WINDOW" {
                ctx.data_mut(|data| data.insert_temp(egui::Id::new("qa-capture-window"), true));
                ctx.request_repaint();
                return;
            }
            if text == "MOBILE_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-mobile-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "RUNTIME_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-runtime-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "WORKTREES_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-worktrees-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "ADAPTER_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-adapter-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "PI_SETTINGS_LIMITS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-pi-limits"), true));
                ctx.request_repaint();
                return;
            }
            if text == "SKILLS_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-skills-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "THEME_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-theme-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "REVIEW_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-review-status"), true));
                ctx.request_repaint();
                return;
            }
            if let Some(needle) = text.strip_prefix("TERMINAL_STATUS ") {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-terminal-status"), needle.to_owned()));
                ctx.request_repaint();
                return;
            }
            if text == "TRELLIS_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-trellis-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "NAVIGATION_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-navigation-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "PANEL_LAYOUT_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-panel-layout-request"), true));
                ctx.request_repaint();
                return;
            }
            if let Some(seconds) = text
                .strip_prefix("BROWSER_CLOCK ")
                .and_then(|value| value.parse::<u64>().ok())
            {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-browser-clock"), seconds));
                ctx.request_repaint();
                return;
            }
            if text == "CONTEXT_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-context-status"), true));
                ctx.request_repaint();
                return;
            }
            if text == "BROWSER_STATUS" {
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("qa-browser-status-request"), true));
                return;
            }
            if text == "WINDOW_CLOSE" {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            if let Some((command, values)) = text.split_once(' ')
                && matches!(command, "WINDOW_MOVE" | "WINDOW_RESIZE_BY")
            {
                if let Some((x, y)) = values.split_once(' ')
                    .and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)))
                    .filter(|(x, y)| x.is_finite() && y.is_finite())
                {
                    if command == "WINDOW_MOVE" {
                        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
                    } else if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(rect.size() + egui::vec2(x, y)));
                    }
                }
                return;
            }
            if let Some((label, amount)) = text.strip_prefix("WHEEL_AT ").and_then(|s| s.rsplit_once('\t')) {
                let point = ctx.data(|d| d.get_temp::<Pos2>(egui::Id::new(("qa-click", label))));
                if let (Some(pos), Some(dy)) = (point, amount.parse::<f32>().ok().filter(|dy| dy.is_finite())) {
                    self.frames.push_back(vec![
                        Event::PointerMoved(pos),
                        Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., dy), modifiers: Modifiers::NONE },
                    ]);
                    ctx.request_repaint();
                }
                return;
            }
            if let Some(command) = text.strip_prefix("POINTER ") {
                // Inject a platform-level egui event, without selecting a widget or PTY.
                let fields: Vec<_> = command.split_whitespace().collect();
                if let [kind, x, y, detail, bits] = fields.as_slice()
                    && let (Ok(x),Ok(y),Ok(bits)) = (x.parse::<f32>(),y.parse::<f32>(),bits.parse::<u8>()) {
                    let pos = egui::pos2(x,y);
                    let modifiers = Modifiers { shift: bits & 4 != 0, alt: bits & 8 != 0,
                        ctrl: bits & 16 != 0, ..Modifiers::NONE };
                    raw.modifiers = modifiers;
                    let event = match *kind {
                        "move" => Some(Event::PointerMoved(pos)),
                        "wheel" => detail.parse().ok().map(|dy| Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.,dy), modifiers,
                        }),
                        "up" | "down" => match *detail {
                            "left" => Some(PointerButton::Primary), "middle" => Some(PointerButton::Middle),
                            "right" => Some(PointerButton::Secondary), _ => None,
                        }.map(|button| Event::PointerButton {pos,button,pressed:*kind=="down",modifiers}),
                        _ => None,
                    };
                    raw.events.extend(event);
                    ctx.request_repaint();
                }
                return;
            }
            if let Some(coords) = text.strip_prefix("CLICK_AT ") {
                if let Some((x, y)) = coords.split_once(' ')
                    && let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>())
                    && ctx.content_rect().contains(egui::pos2(x, y))
                {
                    self.pointer_click(egui::pos2(x, y), PointerButton::Primary);
                    ctx.request_repaint();
                }
                return;
            }
            if let Some(label) = text.strip_prefix("TARGET_CURRENT ") {
                let id = egui::Id::new(("qa-click", label));
                // The raw-input hook runs before layout, so query the last completed frame.
                let previous = ctx.cumulative_frame_nr().checked_sub(1);
                let visible = ctx.data(|d| {
                    previous.is_some()
                        && d.get_temp::<u64>(id.with("last-visible-frame")) == previous
                        && d.get_temp::<Pos2>(id).is_some()
                });
                println!("PI_TARGET_CURRENT {label} {visible}");
                return;
            }
            if let Some(label) = text.strip_prefix("TARGET ") {
                if let Some(pos) =
                    ctx.data(|d| d.get_temp::<Pos2>(egui::Id::new(("qa-click", label))))
                {
                    println!("PI_TARGET {label} {} {}", pos.x, pos.y);
                }
                return;
            }
            if let Some(label) = text.strip_prefix("REVEAL ") {
                ctx.data_mut(|d| {
                    d.insert_temp(egui::Id::new("qa-reveal-control"), label.to_owned())
                });
                ctx.request_repaint();
                return;
            }
            if let Some(labels) = text.strip_prefix("DRAG ") {
                if let Some((source, destination)) = labels.split_once('\t') {
                    let points = ctx.data(|data| {
                        let point =
                            |label: &str| data.get_temp::<Pos2>(egui::Id::new(("qa-click", label)));
                        Some((point(source)?, point(destination)?))
                    });
                    if let Some((from, to)) = points {
                        let button = |pos, pressed| Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        };
                        self.frames
                            .push_back(vec![Event::PointerMoved(from), button(from, true)]);
                        self.frames
                            .push_back(vec![Event::PointerMoved(from + (to - from) * 0.3)]);
                        self.frames.push_back(vec![Event::PointerMoved(to)]);
                        self.frames.push_back(vec![button(to, false)]);
                        ctx.request_repaint();
                    }
                }
                return;
            }
            if let Some((label, button)) = text
                .strip_prefix("CLICK ")
                .map(|l| (l, PointerButton::Primary))
                .or_else(|| {
                    text.strip_prefix("CONTEXT ")
                        .map(|l| (l, PointerButton::Secondary))
                })
            {
                if let Some(pos) =
                    ctx.data(|d| d.get_temp::<Pos2>(egui::Id::new(("qa-click", label))))
                {
                    eprintln!("PI_CLICK {label} {} {}", pos.x, pos.y);
                    self.pointer_click(pos, button);
                }
                ctx.request_repaint();
                return;
            }
            if let Some(value) = text.strip_prefix("TYPE ") {
                self.frames.push_back(vec![Event::Text(value.into())]);
                ctx.request_repaint();
                return;
            }
            if let Some((key, mods)) = match text.as_str() {
                "ESCAPE" => Some((Key::Escape, Modifiers::NONE)),
                "ENTER" => Some((Key::Enter, Modifiers::NONE)),
                "SHIFT_ENTER" => Some((Key::Enter, Modifiers::SHIFT)),
                "SELECT_ALL" => Some((Key::A, Modifiers::COMMAND)),
                "ANNOTATE_PAGE" => Some((Key::A, Modifiers::COMMAND | Modifiers::SHIFT)),
                "UNDO" => Some((Key::Z, Modifiers::COMMAND)),
                "UP" => Some((Key::ArrowUp, Modifiers::NONE)),
                "DOWN" => Some((Key::ArrowDown, Modifiers::NONE)),
                "REOPEN_TAB" => Some((Key::T, Modifiers::COMMAND | Modifiers::SHIFT)),
                "BACKSPACE" => Some((Key::Backspace, Modifiers::NONE)),
                "LEFT" => Some((Key::ArrowLeft, Modifiers::NONE)),
                "END" => Some((Key::End, Modifiers::NONE)),
                _ => text.strip_prefix("KEY ").and_then(named_key),
            } {
                for pressed in [true, false] {
                    self.frames.push_back(vec![Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed,
                        repeat: false,
                        modifiers: mods,
                    }]);
                }
                ctx.request_repaint();
                return;
            }
            let Some(pos) = self.composer else {
                return;
            };
            if text == "FOCUS_PASTE_FIXTURE" {
                self.click_at(pos);
                println!("PI_PASTE_EDITOR_READY");
                ctx.request_repaint();
                return;
            }
            if let Some(caption) = text.strip_prefix("PASTE_FIXTURE ") {
                if std::env::var_os("PI_DESKTOP_QA_PASTE_HTML").is_none() {
                    return;
                }
                self.frames
                    .push_back(vec![Event::Paste(caption.to_owned())]);
                ctx.request_repaint();
                return;
            }
            if text == "MINIMIZE" {
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Minimized(true),
                );
                return;
            }
            if text == "HISTORY" {
                if let Some(row) = self.history_session {
                    self.history_step = Some(HistoryStep::Last);
                    self.click_at(row);
                    ctx.request_repaint();
                }
                return;
            } else if let Some(command) = text.strip_prefix("TERMINAL ") {
                self.watch_terminal = true;
                for pressed in [true, false] {
                    self.frames.push_back(vec![Event::Key {
                        key: Key::Backtick,
                        physical_key: Some(Key::Backtick),
                        pressed,
                        repeat: false,
                        modifiers: if pressed {
                            Modifiers::CTRL
                        } else {
                            Modifiers::NONE
                        },
                    }]);
                }
                self.frames.push_back(vec![Event::Text(command.to_owned())]);
            } else {
                self.click_at(pos);
                self.frames.push_back(vec![Event::Text(text)]);
            }
            for pressed in [true, false] {
                self.frames.push_back(vec![Event::Key {
                    key: Key::Enter,
                    physical_key: Some(Key::Enter),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }
        if let Some(events) = self.frames.pop_front() {
            raw.focused = true;
            raw.modifiers = events
                .iter()
                .find_map(|e| match e {
                    Event::Key { modifiers, .. } | Event::PointerButton { modifiers, .. } => {
                        Some(*modifiers)
                    }
                    _ => None,
                })
                .unwrap_or(Modifiers::NONE);
            raw.events.extend(events);
            ctx.request_repaint();
        }
    }
}
