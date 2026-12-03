use crate::terminal_grid::{CellPos, Grid};
use anyhow::{Context, Result};
use eframe::egui;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
};

mod paste;
pub(crate) mod profiles;
use profiles::ShellProfile;
mod search;
mod selection;

type ShellChild = Box<dyn Child + Send + Sync>;

pub(crate) fn working_directory(project: Option<&Path>) -> Result<PathBuf> {
    project
        .filter(|path| path.is_dir())
        .map(Path::to_owned)
        .or_else(dirs::home_dir)
        .context("Cannot locate a terminal working directory")
}

struct Process {
    child: Arc<Mutex<ShellChild>>,
    master: Box<dyn MasterPty + Send>,
    input: Box<dyn Write + Send>,
}

impl Drop for Process {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub struct Terminal {
    pub(crate) ui_id: egui::Id,
    parser: Arc<Mutex<vt100::Parser>>,
    revision: Arc<AtomicU64>,
    shown: u64,
    grid: Grid,
    pub(crate) font_fit: crate::terminal_grid::FontFit,
    pub(crate) pointer: crate::terminal_ui::PanePointer,
    pub(crate) viewport_id: Option<egui::Id>,
    focus_events: Arc<AtomicU64>,
    reported_focus: Option<(u64, bool)>,
    caret_phase: Option<(CellPos, std::time::Instant)>,
    pub selection: Option<(CellPos, CellPos)>,
    pub finding: bool,
    pub query: String,
    pub found: Option<(usize, usize)>,
    found_anchor: Option<search::Anchor>,
    overflow_selection: Option<String>,
    pub focus_find: bool,
    pub weight: f32,
    pub(crate) active_in_tab: bool,
    pub(crate) follower: Option<crate::background_jobs::Follower>,
    process: Option<Process>,
    exit: Arc<OnceLock<u32>>,
    pub(crate) profile: ShellProfile,
    agent_dir: PathBuf,
    paste: paste::PasteQueue,
    rows: u16,
    cols: u16,
}
impl Terminal {
    #[cfg(all(test, unix))]
    pub fn start(root: &Path, ctx: &egui::Context) -> Result<Self> {
        Self::start_shell(root, "/bin/sh".into(), ctx)
    }

    #[cfg(all(test, unix))]
    fn start_shell(root: &Path, shell: std::ffi::OsString, ctx: &egui::Context) -> Result<Self> {
        Self::launch(root, root, ShellProfile::fixture(shell), ctx)
    }

    pub(crate) fn launch(
        root: &Path,
        agent_dir: &Path,
        profile: ShellProfile,
        ctx: &egui::Context,
    ) -> Result<Self> {
        let rows = 20;
        let cols = 90;
        let pair = native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut cmd = CommandBuilder::new(&profile.path);
        #[cfg(target_os = "linux")]
        crate::child_process::linux::terminal(&mut cmd);
        cmd.args(&profile.args);
        let bin = agent_dir.join("bin");
        let path = std::env::var_os("PATH").unwrap_or_default();
        if !std::env::split_paths(&path).any(|p| p == bin) {
            let path = std::iter::once(bin)
                .chain(std::env::split_paths(&path).filter(|p| !p.as_os_str().is_empty()));
            cmd.env(
                "PATH",
                std::env::join_paths(path).context("Invalid agent bin directory")?,
            );
        }
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "pi-desktop");
        cmd.cwd(root);
        cmd.env("TERM", "xterm-256color");
        let mut stream = pair.master.try_clone_reader()?;
        let input = pair.master.take_writer()?;
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        let process = Process {
            child: Arc::new(Mutex::new(child)),
            master: pair.master,
            input,
        };
        let mut pane = Self::empty(profile, agent_dir.into(), rows, cols);
        pane.exit = watch_exit(&process.child, ctx)?;
        pane.process = Some(process);
        let focus_mode = pane.focus_events.clone();
        let edited = pane.revision.clone();
        let p = pane.parser.clone();
        let wake = ctx.clone();
        thread::spawn(move || {
            let mut bytes = [0u8; 8192];
            while let Ok(n) = stream.read(&mut bytes) {
                if n == 0 {
                    break;
                }
                {
                    let mut parser = p.lock().unwrap_or_else(|e| e.into_inner());
                    parser.process(&bytes[..n]);
                    focus_mode.store(parser.screen().focus_request(), Ordering::Release);
                }
                edited.fetch_add(1, Ordering::Release);
                wake.request_repaint();
            }
            wake.request_repaint();
        });
        Ok(pane)
    }

    fn empty(profile: ShellProfile, agent_dir: PathBuf, rows: u16, cols: u16) -> Self {
        static NEXT_PANE: AtomicU64 = AtomicU64::new(0);
        Self {
            ui_id: egui::Id::new(("terminal-pane", NEXT_PANE.fetch_add(1, Ordering::Relaxed))),
            parser: Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 10_000))),
            revision: Arc::new(AtomicU64::new(1)),
            shown: 0,
            grid: Grid::default(),
            font_fit: Default::default(),
            pointer: Default::default(),
            viewport_id: None,
            focus_events: Arc::new(AtomicU64::new(0)),
            reported_focus: None,
            caret_phase: None,
            selection: None,
            finding: false,
            query: String::new(),
            found: None,
            found_anchor: None,
            overflow_selection: None,
            focus_find: false,
            weight: 1.,
            active_in_tab: true,
            follower: None,
            process: None,
            exit: Default::default(),
            profile,
            agent_dir,
            paste: Default::default(),
            cols,
            rows,
        }
    }
    pub(crate) fn job_log(owner: u64, task: &crate::background_jobs::Task, path: Option<PathBuf>, lang: crate::app::Lang, ctx: &egui::Context) -> Result<Self> {
        let mut pane = Self::empty(task.profile(), PathBuf::new(), 20, 90);
        pane.follower = Some(crate::background_jobs::Follower::start(owner, task, path, lang, pane.parser.clone(), pane.revision.clone(), ctx.clone())?);
        Ok(pane)
    }
    pub fn view(&mut self) -> &Grid {
        let current = self.revision.load(Ordering::Acquire);
        if current != self.shown {
            let p = self.parser.lock().unwrap_or_else(|p| p.into_inner());
            self.grid.read(p.screen());
            self.shown = current;
        }
        &self.grid
    }
    pub(crate) fn sync_focus(&mut self, focused: bool) -> Result<()> {
        let request = self.focus_events.load(Ordering::Acquire);
        if request == 0 {
            self.reported_focus = None;
        } else if self.reported_focus != Some((request, focused)) {
            self.send(if focused { b"\x1b[I" } else { b"\x1b[O" })?;
            self.reported_focus = Some((request, focused));
        }
        Ok(())
    }

    pub(crate) fn cursor_visible(&mut self, ctx: &egui::Context, focused: bool) -> bool {
        if self.follower.is_some() { return false; }
        use std::time::{Duration, Instant};
        let Some(pos) = self.view().cursor else {
            self.caret_phase = None;
            return false;
        };
        if !focused {
            self.caret_phase = None;
            return true;
        }
        let now = Instant::now();
        let (previous, since) = self.caret_phase.get_or_insert((pos, now));
        if *previous != pos {
            *previous = pos;
            *since = now;
        }
        let elapsed = now.duration_since(*since).as_millis() as u64;
        ctx.request_repaint_after(Duration::from_millis(600 - elapsed % 600));
        (elapsed / 600).is_multiple_of(2)
    }
    pub fn selected(&self) -> Option<(CellPos, CellPos)> {
        self.selection
            .map(|(a, b)| (a.min(b), a.max(b)))
            .filter(|(a, b)| a != b)
    }
    pub fn selected_text(&self) -> String {
        let Some((a, b)) = self.selected() else {
            return String::new();
        };
        if let Some(text) = &self.overflow_selection {
            return text.clone();
        }
        self.parser
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .screen()
            .contents_between(a.0, a.1, b.0, b.1)
    }
    pub fn scroll(&mut self, by: isize) {
        let mut p = self.parser.lock().unwrap_or_else(|p| p.into_inner());
        let s = p.screen_mut();
        let old = s.scrollback();
        s.set_scrollback(old.saturating_add_signed(by));
        if old != s.scrollback() {
            self.revision.fetch_add(1, Ordering::Release);
            drop(p);
            self.clear_selection();
        }
    }
    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.overflow_selection = None;
        self.found_anchor = None;
        self.found = None;
    }
    pub fn find(&mut self, reverse: bool, changed: bool) {
        let previous = if changed { None } else { self.found_anchor };
        let selected = {
            let mut parser = self.parser.lock().unwrap_or_else(|p| p.into_inner());
            search::select(parser.screen_mut(), &self.query, reverse, previous)
        };
        self.clear_selection();
        if let Some(result) = selected {
            self.found_anchor = Some(result.anchor);
            self.found = Some((result.index, result.total));
            self.selection = Some(result.cells);
            self.overflow_selection = result.overflow_text;
        } else if !self.query.is_empty() {
            self.found = Some((0, 0));
        }
        self.revision.fetch_add(1, Ordering::Release);
    }
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.parser
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .screen()
            .contents()
    }
    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        if let Some(process) = &mut self.process
            && self.exit.get().is_none()
        {
            process.input.write_all(bytes)?;
            process.input.flush()?;
        }
        Ok(())
    }
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        let (rows, cols) = (rows.clamp(2, 300), cols.clamp(5, 500));
        if (rows, cols) == (self.rows, self.cols) {
            return Ok(());
        }
        if let Some(process) = &self.process {
            process.master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })?;
        }
        self.parser
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .screen_mut()
            .set_size(rows, cols);
        // Growing a same-width vt100 grid appends blank rows. Existing cells keep
        // their coordinates when the terminal search box closes.
        if rows < self.rows || cols != self.cols || self.overflow_selection.is_some() {
            self.clear_selection();
        }
        self.rows = rows;
        self.cols = cols;
        self.revision.fetch_add(1, Ordering::Release);
        Ok(())
    }
    pub fn exit_code(&mut self) -> Option<u32> {
        let code = *self.exit.get()?;
        self.process.take();
        Some(code)
    }
    pub(crate) fn exited(&self) -> bool {
        self.exit.get().is_some()
    }

    pub fn restart(&mut self, root: &Path, ctx: &egui::Context) -> Result<()> {
        let mut replacement = Self::launch(root, &self.agent_dir, self.profile.clone(), ctx)?;
        replacement.weight = self.weight;
        replacement.active_in_tab = self.active_in_tab;
        replacement.ui_id = self.ui_id;
        *self = replacement;
        Ok(())
    }
}

// A descendant can retain the PTY after its parent shell exits. Wait for the
// process independently of PTY output. Leave it waitable until we hold the
// same lock as explicit pane closure, so a reaped PID is never signalled.
fn watch_exit(child: &Arc<Mutex<ShellChild>>, ctx: &egui::Context) -> Result<Arc<OnceLock<u32>>> {
    let shell = child.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(unix)]
    let wait = {
        use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
        let pid = shell
            .process_id()
            .and_then(|n| Pid::from_raw(n as i32))
            .context("Missing shell PID")?;
        move || loop {
            match waitid(
                WaitId::Pid(pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            ) {
                Err(rustix::io::Errno::INTR) => continue,
                result => break result.is_ok(),
            }
        }
    };
    #[cfg(windows)]
    let wait = {
        use std::os::windows::io::{AsRawHandle, BorrowedHandle};
        use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
        let handle = shell
            .as_raw_handle()
            .context("Missing shell process handle")?;
        // The child owns this handle while locked. The waiter owns its duplicate.
        let handle = unsafe { BorrowedHandle::borrow_raw(handle) }.try_clone_to_owned()?;
        move || unsafe {
            WaitForSingleObject(handle.as_raw_handle(), INFINITE)
                == windows_sys::Win32::Foundation::WAIT_OBJECT_0
        }
    };
    drop(shell);
    let result = Arc::new(OnceLock::new());
    let published = result.clone();
    let child = child.clone();
    let ctx = ctx.clone();
    thread::Builder::new()
        .name("terminal-exit".into())
        .stack_size(96 * 1024)
        .spawn(move || {
            if !wait() {
                return;
            }
            let mut shell = child.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(status) = shell.wait() {
                // node-pty reports a separate Unix signal and an exitCode of
                // zero for signal termination. The drawer displays exitCode.
                let code = if status.signal().is_some() {
                    0
                } else {
                    status.exit_code()
                };
                let _ = published.set(code);
                ctx.request_repaint();
            }
        })?;
    Ok(result)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn closing_search_preserves_visible_selection_across_vertical_expansion() {
        let dir = tempfile::tempdir().unwrap();
        let mut terminal =
            Terminal::start_shell(dir.path(), "/bin/cat".into(), &egui::Context::default())
                .unwrap();
        terminal.parser.lock().unwrap().process(b"Selected result");
        terminal.query = "result".into();
        terminal.find(false, true);
        let cells = terminal.selected().unwrap();
        terminal.resize(terminal.rows + 2, terminal.cols).unwrap();
        assert_eq!(terminal.selected(), Some(cells));
        assert_eq!(terminal.selected_text(), "result");
        assert_eq!(terminal.found, Some((1, 1)));
        terminal.resize(terminal.rows, terminal.cols - 1).unwrap();
        assert!(terminal.selected().is_none());
    }

    #[test]
    fn signalled_shell_displays_the_node_pty_exit_code() {
        let cwd = tempfile::tempdir().unwrap();
        let mut terminal =
            Terminal::start_shell(cwd.path(), "/bin/sh".into(), &egui::Context::default()).unwrap();
        terminal.send(b"exec /bin/sh -c 'kill -TERM $$'\r").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while terminal.exit_code().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(terminal.exit_code(), Some(0));
    }

    #[test]
    fn exited_shell_releases_process_keeps_output_and_restarts_in_the_current_project() {
        let cwd = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let profile = cwd.path().join("fixture-shell");
        std::os::unix::fs::symlink("/bin/sh", &profile).unwrap();
        let mut t =
            Terminal::start_shell(cwd.path(), profile.clone().into_os_string(), &ctx).unwrap();
        t.weight = 0.72;
        // Keep the slave open beyond parent exit. Output EOF must not gate the notice.
        t.send(b"(trap '' HUP; sleep 3) & printf 'RETAINED_%s\\n' 37; exit 37\r")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while t.exit_code().is_none() || !t.text().contains("RETAINED_37") {
            assert!(
                Instant::now() < deadline,
                "missing shell exit or final output"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(t.exit_code(), Some(37));
        assert!(t.process.is_none());
        t.send(b"touch should-not-exist\r").unwrap();
        assert!(!cwd.path().join("should-not-exist").exists());
        std::fs::remove_file(&profile).unwrap();
        assert!(t.restart(other.path(), &ctx).is_err());
        assert_eq!(t.exit_code(), Some(37));
        std::os::unix::fs::symlink("/bin/sh", &profile).unwrap();
        t.restart(other.path(), &ctx).unwrap();
        assert_eq!(t.weight, 0.72);
        assert_eq!(t.exit_code(), None);
        assert!(!t.text().contains("RETAINED_37"));
        t.send(b"printf ok > restarted-here; exit 0\r").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while t.exit_code().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(t.exit_code(), Some(0));
        assert_eq!(
            std::fs::read(other.path().join("restarted-here")).unwrap(),
            b"ok"
        );
    }
}
