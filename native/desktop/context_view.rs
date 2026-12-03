//! The Context and Run panels share one projection of the selected SDK session.
use crate::{
    app::{App, Dock},
    conversation::Chat,
    latest::Latest,
    sessions,
    storage::Paths,
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::HashSet,
    path::PathBuf,
    process::Stdio,
    sync::mpsc,
    time::{Duration, Instant},
};

mod render;
mod run;
pub(crate) use run::RunMetrics;

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    session_file: Option<PathBuf>,
    message_count: usize,
    estimated_chars: u64,
    segments: Vec<Segment>,
    role_breakdown: Vec<Role>,
    context_usage: Option<Usage>,
    #[serde(default)]
    desktop_run: SavedRun,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct SavedRun {
    provider: String,
    model: String,
    thinking: String,
    context_window: Option<u64>,
    usage: Option<serde_json::Value>,
}
#[derive(Deserialize, Serialize)]
struct Segment {
    index: usize,
    role: String,
    label: Option<String>,
    chars: u64,
    preview: String,
}
#[derive(Deserialize, Serialize)]
struct Role {
    role: String,
    chars: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Usage {
    tokens: Option<u64>,
    context_window: u64,
    percent: Option<f64>,
}

impl Preview {
    fn window(&self) -> Option<u64> {
        self.context_usage
            .as_ref()
            .map(|u| u.context_window)
            .or(self.desktop_run.context_window)
            .filter(|n| *n > 0)
    }
    fn percent(&self) -> Option<f64> {
        if let Some(u) = &self.context_usage {
            return u.percent;
        }
        Some((100.0 * self.tokens()? as f64 / self.window()? as f64).min(100.0))
    }
    fn tokens(&self) -> Option<u64> {
        match &self.context_usage {
            Some(usage) => usage.tokens,
            None => Some(render::estimate(self.estimated_chars)),
        }
    }
}

struct DiskRequest {
    paths: Paths,
    project: PathBuf,
    file: PathBuf,
    leaf: Option<Option<String>>,
}
fn read_saved(request: DiskRequest, cancelled: &dyn Fn() -> bool) -> Result<Preview> {
    sessions::verify_workspace(&mut std::fs::File::open(&request.file)?, &request.project)?;
    let runtime = crate::wsl::Runtime::current(&request.paths)?;
    let file = match &runtime {
        Some(rt) => rt.attachment_path(&request.file)?,
        None => request.file.clone(),
    };
    let mut args = vec![
        "--desktop-context-preview".into(),
        file.to_str().context("Invalid session path")?.to_owned(),
    ];
    if let Some(leaf) = request.leaf {
        args.push(serde_json::to_string(&leaf)?);
    }
    ensure!(!cancelled(), "Session changed");
    let output = crate::rpc::one_shot_command(
        runtime.as_ref(),
        &request.project,
        &request.paths.agent,
        &args,
    )?
    .stdin(Stdio::null())
    .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let mut preview: Preview = serde_json::from_slice(&output.stdout)?;
    if let (Some(rt), Some(path)) = (runtime, &preview.session_file) {
        preview.session_file = Some(rt.local_log(path));
    }
    Ok(preview)
}

enum Pending {
    Disk,
    Live(mpsc::Receiver<Result<Preview>>),
}
#[derive(Default)]
pub(crate) struct Inspector {
    selection: Option<usize>,
    file: Option<PathBuf>,
    project: PathBuf,
    leaf: Option<Option<String>>,
    generation: u64,
    revision: u64,
    busy: bool,
    live: bool,
    last_frame: Option<u64>,
    focused: bool,
    last_fetch: Option<Instant>,
    dirty: bool,
    disk: Option<Latest<DiskRequest, Preview>>,
    pending: Option<Pending>,
    preview: Option<Preview>,
    error: String,
    rows: crate::virtual_rows::VirtualRows,
    expanded: HashSet<usize>,
    #[cfg(feature = "qa-input")]
    drawn: Vec<usize>,
}
impl Inspector {
    pub(crate) fn refresh(&mut self) {
        self.dirty = true;
    }
    fn disk(&mut self, chat: &Chat, paths: &Paths, ctx: &egui::Context) -> Result<()> {
        if let Some(file) = &chat.file {
            self.disk
                .get_or_insert_with(|| Latest::start(ctx, read_saved))
                .submit(DiskRequest {
                    paths: paths.clone(),
                    project: chat.root.clone(),
                    file: file.clone(),
                    leaf: chat.leaf.clone(),
                })?;
            self.pending = Some(Pending::Disk);
        } else {
            self.preview = None;
            self.pending = None;
        }
        Ok(())
    }
    fn update(&mut self, index: usize, chat: &mut Chat, paths: &Paths, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        let reopened = self.last_frame.is_none_or(|f| frame.saturating_sub(f) > 1);
        self.last_frame = Some(frame);
        let focused = ctx.input(|i| i.focused);
        let refocused = !self.focused && focused;
        self.focused = focused;
        let switched = self.selection != Some(index)
            || self.project != chat.root
            || self.file != chat.file
            || self.leaf != chat.leaf
            || self.generation != chat.generation;
        let live = chat.worker.is_some();
        if switched || live != self.live {
            self.pending = None;
            self.dirty = true;
            if switched {
                self.selection = Some(index);
                self.project.clone_from(&chat.root);
                self.file.clone_from(&chat.file);
                self.leaf.clone_from(&chat.leaf);
                self.generation = chat.generation;
                self.preview = None;
                self.rows = Default::default();
                self.expanded.clear();
            }
        }
        let age = self
            .last_fetch
            .map(|t| t.elapsed())
            .unwrap_or(Duration::MAX);
        self.dirty |= self.busy != chat.busy
            || (!live && self.revision != chat.revision)
            || ((reopened || refocused) && age >= Duration::from_secs(2))
            || (chat.busy && age >= Duration::from_secs(8));
        self.live = live;
        self.busy = chat.busy;
        self.revision = chat.revision;
        let result = match &self.pending {
            Some(Pending::Live(rx)) => match rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Worker closed")))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            },
            Some(Pending::Disk) => self.disk.as_ref().and_then(Latest::take),
            None => None,
        };
        if let Some(result) = result {
            let was_live = matches!(self.pending.take(), Some(Pending::Live(_)));
            let result = result.and_then(|preview| {
                if let Some(file) = &self.file {
                    ensure!(
                        preview
                            .session_file
                            .as_ref()
                            .is_some_and(|p| sessions::same_project(file, p)),
                        "Session changed"
                    );
                }
                self.expanded.retain(|i| *i < preview.segments.len());
                self.preview = Some(preview);
                Ok(())
            });
            if let Err(mut error) = result {
                if was_live && chat.file.is_some() {
                    if let Err(cause) = self.disk(chat, paths, ctx) {
                        error = cause;
                    }
                }
                if self.pending.is_none() {
                    self.error = error.to_string();
                }
            }
        }
        if self.dirty && self.pending.is_none() {
            self.dirty = false;
            self.last_fetch = Some(Instant::now());
            self.error.clear();
            let live_request = chat
                .worker
                .as_mut()
                .and_then(|w| w.send(json!({"type":"desktop_context_preview"})).ok());
            if let Some(id) = live_request {
                let (tx, rx) = mpsc::channel();
                chat.preview_reply = Some((id, tx));
                self.pending = Some(Pending::Live(rx));
            } else if let Err(error) = self.disk(chat, paths, ctx) {
                self.error = error.to_string();
            }
        }
        if chat.busy {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
}

impl App {
    pub(crate) fn inspector_ui(&mut self, ui: &mut egui::Ui, dock: Dock) {
        let l = self.lang;
        let Some(i) = self.selected else {
            ui.weak(l.t(
                "Open a project to inspect its session.",
                "打开项目即可查看会话。",
                "Откройте проект для просмотра сессии.",
            ));
            return;
        };
        self.context_view
            .update(i, &mut self.chats[i], &self.paths, ui.ctx());
        let action = if dock == Dock::Context {
            self.context_view.messages(ui, l, &self.chats[i])
        } else {
            self.context_view.run(ui, l, &self.chats[i])
        };
        #[cfg(feature = "qa-input")]
        if ui
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-context-status")))
            .unwrap_or(false)
        {
            println!(
                "PI_CONTEXT {}",
                json!({"panel":dock.id(),"loading":self.context_view.pending.is_some(),
                "error":self.context_view.error,"worker":self.chats[i].worker.is_some(),"preview":self.context_view.preview,
                "expanded":self.context_view.expanded,"drawn":self.context_view.drawn})
            );
        }
        if let Some(kind) = action {
            if kind == "desktop_context" {
                self.chats[i].context_requested = true;
            }
            if let Err(error) = self.command(json!({"type":kind}), ui.ctx()) {
                self.error = error.to_string();
            }
        }
    }
}
