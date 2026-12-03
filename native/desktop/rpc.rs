use anyhow::{Context, Result, bail};
use eframe::egui;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};

pub enum Event {
    Record(Value),
    Delta { thinking: bool, text: String },
    Closed(String),
}

pub struct Worker {
    tx: Option<SyncSender<Value>>,
    pub rx: Receiver<Event>,
    child: Option<Child>,
    next: u64,
    wsl: Option<crate::wsl::Runtime>,
    adapter_bindings: Arc<Value>,
    adapter_request: Option<(String, Arc<Value>)>,
    rejected_bindings: Option<Arc<Value>>,
    extension_request: Option<String>,
    extensions: Option<Result<crate::preferences::LiveExtensions, String>>,
    pub(crate) active_caps: crate::capabilities::Active,
    pub(crate) canvas_calls: std::collections::HashSet<String>,
}

pub fn available_models() -> Value {
    json!({"type":"desktop_models","scope":"available"})
}

pub(crate) fn one_shot_command(
    runtime: Option<&crate::wsl::Runtime>,
    cwd: &Path,
    agent: &Path,
    args: &[String],
) -> Result<Command> {
    if let Some(rt) = runtime {
        rt.command(cwd, agent, args)
    } else {
        let mut cmd = crate::child_process::command(runtime_path()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.args(args)
            .current_dir(cwd)
            .env("PI_CODING_AGENT_DIR", agent)
            .env("NO_COLOR", "1");
        Ok(cmd)
    }
}

pub fn runtime_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("PI_DESKTOP_RUNTIME") {
        return Ok(PathBuf::from(p));
    }
    let dir = std::env::current_exe()?
        .parent()
        .context("Missing executable directory")?
        .to_owned();
    let name = if cfg!(windows) {
        "pi-runtime.exe"
    } else {
        "pi-runtime"
    };
    for candidate in [dir.join(name), dir.join("../Resources").join(name)] {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    bail!("Bundled Pi runtime is missing. Build the desktop and runtime together.")
}
impl Worker {
    pub fn start(
        project: &Path,
        paths: &crate::storage::Paths,
        session: Option<&Path>,
        ctx: &egui::Context,
    ) -> Result<Self> {
        Self::launch(project, paths, session, ctx, false)
    }

    pub fn preview(
        project: &Path,
        paths: &crate::storage::Paths,
        ctx: &egui::Context,
    ) -> Result<Self> {
        Self::launch(project, paths, None, ctx, true)
    }

    fn launch(
        project: &Path,
        paths: &crate::storage::Paths,
        session: Option<&Path>,
        ctx: &egui::Context,
        ephemeral: bool,
    ) -> Result<Self> {
        let wsl = crate::wsl::Runtime::current(paths)?;
        let (mut cmd, label) = if let Some(rt) = &wsl {
            (
                rt.rpc_command(paths, project, session)?,
                format!("WSL {}", rt.distro.as_deref().unwrap_or("")),
            )
        } else {
            let runtime = runtime_path()?;
            let mut cmd = crate::child_process::command(&runtime);
            cmd.args(["--mode", "rpc"])
                .env("PI_CODING_AGENT_DIR", &paths.agent)
                .current_dir(project);
            if let Some(file) = session {
                cmd.arg("--session").arg(file);
            }
            (cmd, runtime.display().to_string())
        };
        let adapters = paths.agent.parent().unwrap_or(&paths.agent).join("desktop/adapters");
        let catalog = crate::adapters::Catalog::load(&adapters, Some(project));
        let adapter_bindings = catalog.worker_bindings;
        cmd.env("PI_DESKTOP_QUESTION_TOOLS", adapter_bindings["questionnaireTools"].to_string());
        cmd.env("PI_DESKTOP_REVIEW_TOOLS", adapter_bindings["reviewTools"].to_string());
        cmd.env("PI_DESKTOP_WIDGET_KEYS", adapter_bindings["widgetKeys"].to_string());
        if session.is_some() {
            cmd.env("PI_DESKTOP_RESUME", "1");
        } else {
            cmd.env_remove("PI_DESKTOP_RESUME");
        }
        if wsl.is_some() {
            let mut shared = std::env::var("WSLENV").unwrap_or_default();
            if !shared.is_empty() { shared.push(':'); }
            shared.push_str("PI_DESKTOP_QUESTION_TOOLS:PI_DESKTOP_REVIEW_TOOLS:PI_DESKTOP_WIDGET_KEYS:PI_DESKTOP_RESUME");
            cmd.env("WSLENV", shared);
        }
        if ephemeral {
            cmd.arg("--no-session");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Cannot start Pi at {label}"))?;
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let errors = child.stderr.take().unwrap();
        let (tx, cmds) = mpsc::sync_channel::<Value>(64);
        let (events, rx) = mpsc::sync_channel(128);
        let diagnostic = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let err_tail = diagnostic.clone();
        thread::spawn(move || {
            for line in BufReader::new(errors).lines().map_while(Result::ok) {
                let tail: String = line.chars().take(1400).collect();
                if !tail.is_empty() {
                    *err_tail.lock().unwrap_or_else(|e| e.into_inner()) = tail;
                }
            }
        });
        let wake = ctx.clone();
        let failed = events.clone();
        thread::spawn(move || {
            for record in cmds {
                let mut bytes = match serde_json::to_vec(&record) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                bytes.push(b'\n');
                if let Err(e) = input.write_all(&bytes).and_then(|_| input.flush()) {
                    let _ = failed.send(Event::Closed(format!("Pi command pipe closed: {e}")));
                    wake.request_repaint();
                    break;
                }
            }
        });
        let wake = ctx.clone();
        let transport = wsl.clone();
        thread::spawn(move || {
            let mut r = BufReader::new(output);
            let mut line = Vec::new();
            loop {
                line.clear();
                match r.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    _ => {}
                }
                let Ok(mut v) = serde_json::from_slice::<Value>(&line) else {
                    continue;
                };
                let evt = if v["type"] == "message_update" {
                    let part = &v["assistantMessageEvent"];
                    match part["type"].as_str() {
                        Some("text_delta" | "thinking_delta") => Event::Delta {
                            thinking: part["type"] == "thinking_delta",
                            text: part["delta"].as_str().unwrap_or_default().to_owned(),
                        },
                        _ => continue,
                    }
                } else {
                    if let Some(runtime) = &transport {
                        runtime.incoming(&mut v);
                    }
                    Event::Record(v)
                };
                if events.send(evt).is_err() {
                    return;
                }
                wake.request_repaint();
            }
            let tail = diagnostic.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let _ = events.send(Event::Closed(if tail.is_empty() {
                "Pi runtime exited".into()
            } else {
                tail
            }));
            wake.request_repaint();
        });
        Ok(Self {
            tx: Some(tx),
            rx,
            child: Some(child),
            next: 0,
            adapter_bindings,
            adapter_request: None,
            rejected_bindings: None,
            extension_request: None,
            extensions: None,
            wsl,
            active_caps: Default::default(),
            canvas_calls: Default::default(),
        })
    }
    pub fn stop_and_wait(&mut self) -> Result<()> {
        self.tx.take();
        if let Some(child) = &mut self.child {
            if child.try_wait()?.is_none() {
                child.kill()?;
            }
            child.wait()?;
        }
        self.child = None;
        Ok(())
    }
    pub(crate) fn sync_adapters(&mut self, bindings: &Arc<Value>, busy: bool) -> Result<bool> {
        if self.adapter_request.is_some() {
            return Ok(false);
        }
        if Arc::ptr_eq(&self.adapter_bindings, bindings) {
            return Ok(true);
        }
        if busy || self.rejected_bindings.as_ref().is_some_and(|old| Arc::ptr_eq(old, bindings)) {
            return Ok(false);
        }
        if *self.adapter_bindings == **bindings {
            self.adapter_bindings = bindings.clone();
            return Ok(true);
        }
        let id = self.send(json!({"type":"desktop_refresh_adapters","catalog":**bindings}))?;
        self.adapter_request = Some((id, bindings.clone()));
        Ok(false)
    }

    pub(crate) fn invalidate_extension_state(&mut self) {
        self.extension_request = None;
        self.extensions = None;
    }

    pub(crate) fn extension_state(&mut self) -> Option<&Result<crate::preferences::LiveExtensions, String>> {
        if self.extensions.is_none() && self.extension_request.is_none() {
            match self.send(json!({"type":"desktop_extension_state"})) {
                Ok(id) => self.extension_request = Some(id),
                Err(error) => self.extensions = Some(Err(error.to_string())),
            }
        }
        self.extensions.as_ref()
    }

    pub(crate) fn receive_extension_state(&mut self, reply: &Value) {
        let Some(id) = &self.extension_request else { return };
        if reply["id"].as_str() != Some(id) { return; }
        self.extension_request = None;
        self.extensions = Some(if reply["success"] == true {
            crate::preferences::LiveExtensions::parse(&reply["data"]).map_err(|e| e.to_string())
        } else {
            Err(reply["error"].as_str().unwrap_or("Cannot read running extensions").into())
        });
    }

    pub(crate) fn retry_adapter_sync(&mut self) {
        self.rejected_bindings = None;
    }

    pub(crate) fn finish_adapter_sync(&mut self, reply: &Value) -> Result<()> {
        if !self.adapter_request.as_ref().is_some_and(|(id, _)| reply["id"].as_str() == Some(id)) {
            return Ok(());
        }
        let (_, bindings) = self.adapter_request.take().unwrap();
        if reply["success"] != true {
            self.rejected_bindings = Some(bindings);
            anyhow::bail!("{}", reply["error"].as_str().unwrap_or("Cannot refresh extension adapters"));
        }
        if reply["data"]["applied"] == true {
            self.rejected_bindings = None;
            self.adapter_bindings = bindings;
        }
        Ok(())
    }

    pub fn send(&mut self, mut command: Value) -> Result<String> {
        if let Some(runtime) = &self.wsl {
            runtime.outgoing(&mut command)?;
        }
        self.next += 1;
        let id = command["id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| self.next.to_string());
        command["id"] = json!(id);
        self.tx
            .as_ref()
            .context("Pi is closed")?
            .try_send(command)
            .context("Cannot send command to Pi")?;
        Ok(id)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(mut child) = self.child.take() {
            thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(2);
                loop {
                    if child.try_wait().ok().flatten().is_some() {
                        break;
                    }
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    thread::sleep(Duration::from_millis(35));
                }
            });
        }
    }
}
