//! Release-optimized test builds can feed the normal egui input path over stdin.
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2};
use std::{
    collections::VecDeque,
    io::{self, BufRead},
    sync::mpsc::{self, Receiver},
};

pub struct Driver {
    input: Receiver<String>,
    frames: VecDeque<Vec<Event>>,
    pub composer: Option<Pos2>,
    pub watch_terminal: bool,
}
impl Driver {
    pub fn start(ctx: &egui::Context) -> Option<Self> {
        if std::env::var_os("PI_DESKTOP_QA_INPUT").is_none() {
            return None;
        }
        let (send, input) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
                wake.request_repaint();
            }
        });
        Some(Self {
            input,
            frames: VecDeque::new(),
            composer: None,
            watch_terminal: false,
        })
    }
    pub fn input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.frames.is_empty() {
            let Some(pos) = self.composer else { return };
            let Ok(text) = self.input.try_recv() else {
                return;
            };
            if let Some(command) = text.strip_prefix("TERMINAL ") {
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
                for pressed in [true, false] {
                    self.frames.push_back(vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ]);
                }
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
