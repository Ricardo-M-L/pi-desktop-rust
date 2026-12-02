use super::{Status, Task};
use crate::app::Lang;
use eframe::egui;
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const WINDOW: u64 = 128 * 1024;
const CHUNK: usize = 64 * 1024;

fn regular_file(path: &Path) -> io::Result<File> {
    if !path
        .parent()
        .and_then(|p| fs::symlink_metadata(p).ok())
        .is_some_and(|m| m.is_dir())
    {
        return Err(io::Error::other("Log directory unavailable"));
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        File::from(open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?)
    };
    #[cfg(not(unix))]
    let file = {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(io::Error::other("Log is not a regular file"));
        }
        File::open(path)?
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Log is not a regular file"));
    }
    Ok(file)
}

pub(super) fn preview(path: &Path) -> io::Result<String> {
    let mut file = regular_file(path)?;
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(16 * 1024)))?;
    let mut bytes = Vec::new();
    file.take(16 * 1024).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn open_in_system(path: &Path) -> anyhow::Result<()> {
    regular_file(path)?;
    crate::files::open_in_system(path, false)
}

fn file_identity(meta: &Metadata) -> (u64, u64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        (
            meta.created()
                .ok()
                .and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |t| t.as_nanos() as u64),
            0,
        )
    }
}

#[derive(Default)]
struct Reader {
    cursor: Option<((u64, u64), u64)>,
    previous_cr: bool,
    fallback: String,
}

impl Reader {
    fn write(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        for &byte in bytes {
            if byte == b'\n' && !self.previous_cr {
                out.push(b'\r');
            }
            out.push(byte);
            self.previous_cr = byte == b'\r';
        }
    }

    fn disk(
        &mut self,
        path: &Path,
        out: &mut Vec<u8>,
        header: &[u8],
        lang: Lang,
    ) -> io::Result<bool> {
        let mut file = regular_file(path)?;
        let meta = file.metadata()?;
        let ident = file_identity(&meta);
        let offset = match self.cursor {
            Some((previous, pos)) if previous == ident && pos <= meta.len() => pos,
            _ => {
                if self.cursor.is_some() || !self.fallback.is_empty() {
                    out.extend_from_slice(b"\x1bc");
                    out.extend_from_slice(header);
                }
                self.previous_cr = false;
                self.fallback.clear();
                let start = meta.len().saturating_sub(WINDOW);
                if start > 0 {
                    let message = lang.t(
                        "Earlier output omitted · latest 128 KiB",
                        "仅显示最近 128 KiB 输出",
                        "Показаны последние 128 КиБ",
                    );
                    out.extend_from_slice(format!("\x1b[2m[{message}]\x1b[0m\r\n").as_bytes());
                }
                start
            }
        };
        let mut position = offset;
        if position < meta.len() {
            file.seek(SeekFrom::Start(position))?;
            let mut chunk = [0_u8; CHUNK];
            for _ in 0..6 {
                let count = file.read(&mut chunk)?;
                if count == 0 {
                    break;
                }
                self.write(&chunk[..count], out);
                position += count as u64;
                if position >= meta.len() {
                    break;
                }
            }
        }
        self.cursor = Some((ident, position));
        Ok(position >= meta.len())
    }

    fn snapshot(&mut self, task: &Task, out: &mut Vec<u8>, header: &[u8]) {
        if self.cursor.is_some() || self.fallback == task.tail {
            return;
        }
        if let Some(more) = task.tail.strip_prefix(&self.fallback) {
            self.write(more.as_bytes(), out);
        } else {
            out.extend_from_slice(b"\x1bc");
            out.extend_from_slice(header);
            self.previous_cr = false;
            self.write(task.tail.as_bytes(), out);
        }
        self.fallback.clone_from(&task.tail);
    }
}

pub(crate) struct Follower {
    pub(super) owner: u64,
    pub(super) id: String,
    stamp: (i64, Status, u64),
    updates: Option<mpsc::Sender<Task>>,
}

impl Follower {
    pub(crate) fn start(
        owner: u64,
        task: &Task,
        path: Option<PathBuf>,
        lang: Lang,
        parser: Arc<Mutex<vt100::Parser>>,
        revision: Arc<AtomicU64>,
        ctx: egui::Context,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Task>();
        let mut current = task.clone();
        let initial_path = current.path.clone();
        let header = format!(
            "\x1b[1m$ {}\x1b[0m\r\n\x1b[2m{}  {}\x1b[0m\r\n\r\n",
            current.command, current.id, current.cwd
        )
        .into_bytes();
        thread::Builder::new()
            .name("pi-job-log".into())
            .spawn(move || {
                let mut reader = Reader::default();
                let mut output = header.clone();
                loop {
                    let file = if current.path == initial_path {
                        path.as_deref()
                    } else {
                        current.path.as_deref()
                    };
                    let drained =
                        match file.and_then(|p| reader.disk(p, &mut output, &header, lang).ok()) {
                            Some(done) => done,
                            None => {
                                reader.snapshot(&current, &mut output, &header);
                                true
                            }
                        };
                    let finished = !current.running() && drained;
                    if finished {
                        let label = current.label(lang);
                        let detail = if current.error.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", current.error)
                        };
                        output.extend_from_slice(
                            format!("\r\n\x1b[2m[{label}{detail}]\x1b[0m\r\n").as_bytes(),
                        );
                    }
                    if !output.is_empty() {
                        parser
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .process(&output);
                        revision.fetch_add(1, Ordering::Release);
                        ctx.request_repaint();
                        output.clear();
                    }
                    if finished {
                        break;
                    }
                    let interval = if drained {
                        Duration::from_millis(650)
                    } else {
                        Duration::ZERO
                    };
                    match rx.recv_timeout(interval) {
                        Ok(task) => {
                            current = rx.try_iter().last().unwrap_or(task);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self {
            owner,
            id: task.id.clone(),
            stamp: (task.updated, task.status, task.lines),
            updates: Some(tx),
        })
    }

    pub(crate) fn sync(&mut self, current: Option<&Task>) {
        let Some(task) = current else {
            self.updates.take();
            return;
        };
        let stamp = (task.updated, task.status, task.lines);
        if self.stamp != stamp {
            self.stamp = stamp;
            if let Some(tx) = &self.updates
                && tx.send(task.clone()).is_err()
            {
                self.updates.take();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn follower_bounds_the_first_read_normalizes_split_crlf_and_resets_on_rotation() {
        let home = tempfile::tempdir().unwrap();
        let log = home.path().join("bg_abc.log");
        let mut bytes = vec![b'x'; WINDOW as usize + 24];
        bytes.extend_from_slice(b"\nlast\r");
        fs::write(&log, &bytes).unwrap();
        let mut stream = Reader::default();
        let mut out = Vec::new();
        assert!(stream.disk(&log, &mut out, b"header", Lang::En).unwrap());
        assert!(out.starts_with(b"\x1b[2m[Earlier output omitted"));
        assert!(out.ends_with(b"\r\nlast\r"));
        out.clear();
        fs::OpenOptions::new()
            .append(true)
            .open(&log)
            .unwrap()
            .write_all(b"\nnext\n")
            .unwrap();
        stream.disk(&log, &mut out, b"header", Lang::En).unwrap();
        assert_eq!(&out, b"\nnext\r\n");
        assert_eq!(preview(&log).unwrap().len(), 16 * 1024);
        fs::rename(&log, home.path().join("previous")).unwrap();
        fs::write(&log, b"fresh\n").unwrap();
        out.clear();
        stream.disk(&log, &mut out, b"header", Lang::En).unwrap();
        assert_eq!(&out, b"\x1bcheaderfresh\r\n");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinks_and_fifos_without_blocking_the_reader() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("source");
        fs::write(&target, "fixture").unwrap();
        let log = home.path().join("bg_abc.log");
        std::os::unix::fs::symlink(&target, &log).unwrap();
        assert!(regular_file(&log).is_err());
        fs::remove_file(&log).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&log)
                .status()
                .unwrap()
                .success()
        );
        assert!(regular_file(&log).is_err());
    }
}
