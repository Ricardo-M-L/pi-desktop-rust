mod audio;
mod config;
#[cfg(feature = "qa-input")]
mod fixture;
mod provider;
mod settings;

use crate::{app::App, completions::editor_id, model_settings::target};
use anyhow::Result;
use config::Config;
use eframe::egui;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

enum Event {
    Recording,
    Transcribing,
    Done(Result<Option<String>>),
}
struct Active {
    chat: usize,
    root: PathBuf,
    stop: Sender<audio::Control>,
    events: Receiver<Event>,
    stage: Stage,
}
impl Drop for Active {
    fn drop(&mut self) {
        let _ = self.stop.send(audio::Control::Cancel);
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Starting,
    Recording,
    Transcribing,
}
#[derive(Default)]
pub(crate) struct Voice {
    active: Option<Active>,
    pressed: Option<(usize, Instant)>,
    held: bool,
    draft: Option<Config>,
    forget: bool,
    feedback: String,
    check: Option<Receiver<Result<settings::SettingResult>>>,
}
impl App {
    pub(crate) fn voice_busy(&self, id: usize) -> bool {
        self.preferences
            .voice
            .active
            .as_ref()
            .is_some_and(|a| a.chat == id)
    }
    pub(crate) fn voice_primary(&self, id: usize) -> bool {
        let chat = &self.chats[id];
        self.voice_busy(id)
            || (!chat.busy
                && chat.draft.trim().is_empty()
                && chat.attachments.is_empty()
                && self
                    .config
                    .get("uiCustomization")
                    .and_then(|c| c["composerVoiceVisible"].as_bool())
                    .unwrap_or(true))
    }
    fn start_voice(&mut self, id: usize, ctx: &egui::Context) {
        if self.preferences.voice.active.is_some() || self.chats[id].preview_parent.is_some() {
            return;
        }
        let mut config = self
            .preferences
            .voice
            .draft
            .clone()
            .unwrap_or_else(|| Config::load(self.config.get("asrConfig")));
        if let Err(e) = config.validate() {
            self.error = e.to_string();
            return;
        }
        let profile = self.paths.desktop.clone();
        let (stop, control) = mpsc::channel();
        let (events, result) = mpsc::channel();
        let wake = ctx.clone();
        self.preferences.voice.active = Some(Active {
            chat: id,
            root: self.chats[id].root.clone(),
            stage: Stage::Starting,
            stop: stop.clone(),
            events: result,
        });
        std::thread::spawn(move || {
            let notify = |event| {
                let _ = events.send(event);
                wake.request_repaint();
            };
            let result = (|| {
                if config.provider == "codex-asr-builtin" {
                    config.codex_access_token = config.token(&profile)?;
                }
                if control.try_recv().is_ok() {
                    return Ok(None);
                }
                let recording = audio::record(control, stop, || notify(Event::Recording))?;
                let Some(wav) = recording else {
                    return Ok(None);
                };
                notify(Event::Transcribing);
                provider::transcribe(&config, &profile, wav).map(Some)
            })();
            notify(Event::Done(result));
        });
    }
    fn stop_voice(&mut self) {
        if let Some(active) = &mut self.preferences.voice.active
            && active.stage != Stage::Transcribing
        {
            active.stage = Stage::Transcribing;
            let _ = active.stop.send(audio::Control::Stop);
        }
    }
    pub(crate) fn voice_button(&mut self, ui: &mut egui::Ui, id: usize) {
        let l = self.lang;
        let ctx = ui.ctx().clone();
        let state = &mut self.preferences.voice;
        let active = state
            .active
            .as_ref()
            .filter(|a| a.chat == id)
            .map(|a| a.stage);
        let label = match active {
            Some(Stage::Transcribing) => l.t("Transcribing…", "转写中…", "Распознавание…"),
            Some(Stage::Recording | Stage::Starting) => {
                l.t("Stop recording", "停止录音", "Остановить запись")
            }
            None => l.t("Dictate", "语音输入", "Диктовка"),
        };
        let button = ui.add_enabled(
            active != Some(Stage::Transcribing) && (active.is_some() || state.active.is_none()),
            egui::Button::new(label).small(),
        );
        target(ui, &button, "Composer Dictate");
        let now = Instant::now();
        let mut start = false;
        if button.is_pointer_button_down_on() && active.is_none() {
            let (_, down) = state.pressed.get_or_insert((id, now));
            if now.duration_since(*down) >= Duration::from_millis(350) {
                state.held = true;
                start = true;
            } else {
                ctx.request_repaint_after(
                    Duration::from_millis(350).saturating_sub(now.duration_since(*down)),
                );
            }
        }
        if ui.input(|i| i.pointer.any_released()) || button.clicked() {
            state.pressed = None;
            if std::mem::take(&mut state.held) || button.clicked() && active.is_some() {
                self.stop_voice();
            } else if button.clicked() {
                start = true;
            }
        }
        if start {
            self.start_voice(id, &ctx);
        }
    }
    pub(crate) fn poll_voice(&mut self, ctx: &egui::Context) {
        let state = &mut self.preferences.voice;
        #[cfg(feature = "qa-input")]
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-voice-status")))
            .unwrap_or(false)
        {
            let stage = state
                .active
                .as_ref()
                .map(|a| match a.stage {
                    Stage::Starting => "starting",
                    Stage::Recording => "recording",
                    Stage::Transcribing => "transcribing",
                })
                .unwrap_or("idle");
            println!(
                "PI_VOICE {}",
                serde_json::json!({"state":stage,"draft":self.selected.map(|i|&self.chats[i].draft),"feedback":state.feedback,"check":state.check.is_some(),"error":self.error})
            );
        }
        if !self.settings {
            state.draft = None;
            state.forget = false;
        }
        if let Some(check) = &state.check
            && let Ok(result) = check.try_recv()
        {
            use settings::SettingResult::*;
            state.check = None;
            match result {
                Ok(Status(text)) => state.feedback = text,
                Ok(Detected(path)) => {
                    if let Some(cfg) = &mut state.draft {
                        cfg.cli_binary_path = path;
                    }
                }
                Ok(Imported(token)) => {
                    if let Some(cfg) = &mut state.draft {
                        cfg.codex_access_token = token;
                        state.forget = false;
                        state.feedback = self.lang.t("Imported", "已导入", "Импортировано").into();
                    }
                }
                Ok(Saved(value)) => {
                    self.config.insert("asrConfig".into(), value);
                    state.draft = None;
                    state.forget = false;
                    state.feedback = self.lang.t("Saved", "已保存", "Сохранено").into();
                }
                Err(e) => state.feedback = e.to_string(),
            }
        }
        let Some(active) = state.active.as_mut() else {
            return;
        };
        if (self.selected != Some(active.chat)
            || (state.held && active.stage == Stage::Recording && !ctx.input(|i| i.focused)))
            && active.stage != Stage::Transcribing
        {
            let _ = active.stop.send(audio::Control::Cancel);
            state.pressed = None;
            state.held = false;
            active.stage = Stage::Transcribing;
        }
        loop {
            let event = match active.events.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Event::Done(Err(anyhow::anyhow!("Voice capture stopped unexpectedly")))
                }
            };
            match event {
                Event::Recording if active.stage == Stage::Starting => {
                    active.stage = Stage::Recording
                }
                Event::Recording => (),
                Event::Transcribing => active.stage = Stage::Transcribing,
                Event::Done(result) => {
                    let id = active.chat;
                    if let Some(chat) = self
                        .chats
                        .get_mut(id)
                        .filter(|chat| chat.root == active.root)
                    {
                        match result {
                            Ok(Some(text)) if !text.is_empty() => {
                                chat.insert_dictation(ctx, editor_id(id), &text)
                            }
                            Err(e) => {
                                chat.error = e.to_string();
                                self.error = e.to_string();
                            }
                            _ => (),
                        }
                    }
                    state.active = None;
                    state.pressed = None;
                    state.held = false;
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
