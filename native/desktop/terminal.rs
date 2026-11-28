use crate::terminal_grid::{CellPos, Grid};
use anyhow::Result;
use eframe::egui;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    thread,
};

pub struct Terminal {
    parser: Arc<Mutex<vt100::Parser>>,
    revision: Arc<AtomicU64>,
    shown: u64,
    grid: Grid,
    pub selection: Option<(CellPos, CellPos)>,
    pub finding: bool,
    pub query: String,
    pub found: Option<(usize, usize)>,
    found_line: Option<usize>,
    pub weight: f32,
    master: Box<dyn MasterPty + Send>,
    input: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    rows: u16,
    cols: u16,
}
impl Terminal {
    pub fn start(root: &Path, ctx: &egui::Context) -> Result<Self> {
        let rows = 20;
        let cols = 90;
        let pair = native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        #[cfg(windows)]
        let shell = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
        #[cfg(not(windows))]
        let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
        let mut cmd = CommandBuilder::new(shell);
        cmd.cwd(root);
        cmd.env("TERM", "xterm-256color");
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        let mut stream = pair.master.try_clone_reader()?;
        let input = pair.master.take_writer()?;
        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 3000)));
        let revision = Arc::new(AtomicU64::new(1));
        let edited = revision.clone();
        let p = parser.clone();
        let wake = ctx.clone();
        thread::spawn(move || {
            let mut bytes = [0u8; 8192];
            while let Ok(n) = stream.read(&mut bytes) {
                if n == 0 {
                    break;
                }
                p.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .process(&bytes[..n]);
                edited.fetch_add(1, Ordering::Release);
                wake.request_repaint();
            }
            wake.request_repaint();
        });
        Ok(Self {
            parser,
            revision,
            shown: 0,
            grid: Grid::default(),
            selection: None,
            finding: false,
            query: String::new(),
            found: None,
            found_line: None,
            weight: 1.,
            master: pair.master,
            input,
            child,
            cols,
            rows,
        })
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
    pub fn selected(&self) -> Option<(CellPos, CellPos)> {
        self.selection
            .map(|(a, b)| (a.min(b), a.max(b)))
            .filter(|(a, b)| a != b)
    }
    pub fn selected_text(&self) -> String {
        let Some((a, b)) = self.selected() else {
            return String::new();
        };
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
            self.selection = None;
        }
    }
    pub fn find(&mut self, reverse: bool, changed: bool) {
        let query = self.query.to_lowercase();
        if query.is_empty() {
            self.found = None;
            self.found_line = None;
            return;
        }
        let mut p = self.parser.lock().unwrap_or_else(|p| p.into_inner());
        let screen = p.screen_mut();
        let old = screen.scrollback();
        screen.set_scrollback(usize::MAX);
        let max = screen.scrollback();
        let (rows, cols) = screen.size();
        let height = usize::from(rows).max(1);
        let mut hits = vec![];
        for top in (0..max + height).step_by(height) {
            screen.set_scrollback(max.saturating_sub(top));
            let actual = max - screen.scrollback();
            for (index, line) in screen.rows(0, cols).enumerate() {
                let at = actual + index;
                if at >= top && line.to_lowercase().contains(&query) {
                    hits.push(at);
                }
            }
        }
        if hits.is_empty() {
            screen.set_scrollback(old);
            self.found = Some((0, 0));
            self.found_line = None;
            return;
        }
        let previous = if changed { None } else { self.found_line };
        let idx = match previous {
            None if reverse => hits.len() - 1,
            None => 0,
            Some(prev) if reverse => hits
                .iter()
                .rposition(|&l| l < prev)
                .unwrap_or(hits.len() - 1),
            Some(prev) => hits.iter().position(|&l| l > prev).unwrap_or(0),
        };
        let line = hits[idx];
        screen.set_scrollback(max.saturating_sub(line.saturating_sub(height / 2)));
        let row = (line - (max - screen.scrollback())) as u16;
        self.selection = Some(((row, 0), (row, cols)));
        self.found = Some((idx + 1, hits.len()));
        self.found_line = Some(line);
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
        self.input.write_all(bytes)?;
        self.input.flush()?;
        Ok(())
    }
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        let (rows, cols) = (rows.clamp(2, 300), cols.clamp(5, 500));
        if (rows, cols) == (self.rows, self.cols) {
            return Ok(());
        }
        self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        self.parser
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .screen_mut()
            .set_size(rows, cols);
        self.rows = rows;
        self.cols = cols;
        self.selection = None;
        self.revision.fetch_add(1, Ordering::Release);
        Ok(())
    }
    pub fn finished(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_some()
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
