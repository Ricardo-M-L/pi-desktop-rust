//! External multi-connection downloads. Browser credentials stay with the native WebView.
use crate::storage;
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) fn executable(configured: &str) -> Option<PathBuf> {
    fn usable(path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            meta.is_file()
        }
    }
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        return usable(&path).then_some(path);
    }
    let exe = if cfg!(windows) {
        "aria2c.exe"
    } else {
        "aria2c"
    };
    env::split_paths(&env::var_os("PATH")?)
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join(exe))
        .find(|p| usable(p))
}
fn command(binary: &Path) -> Command {
    let mut command = crate::child_process::command(binary);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}
pub(crate) fn status(configured: &str) -> Result<Option<(PathBuf, Option<String>)>> {
    let Some(path) = executable(configured) else {
        return Ok(None);
    };
    let mut child = command(&path)
        .arg("--version")
        .stdout(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Some((path, None)));
        }
        thread::sleep(Duration::from_millis(25));
    }
    let mut bytes = Vec::new();
    if let Some(out) = child.stdout.take() {
        out.take(8192).read_to_end(&mut bytes)?;
    }
    let text = String::from_utf8_lossy(&bytes);
    let version = text
        .lines()
        .find_map(|line| line.strip_prefix("aria2 version "))
        .map(|v| {
            v.chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect::<String>()
        })
        .filter(|v| !v.is_empty());
    Ok(Some((path, version)))
}

#[derive(Clone)]
pub(crate) struct Options {
    program: PathBuf,
    connections: u64,
}
impl Options {
    pub(crate) fn from_file(profile: &Path, url: &str) -> Option<Self> {
        let parsed = url::Url::parse(url).ok()?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return None;
        }
        let config = storage::read_object(&profile.join("pi-desktop.json")).ok()?;
        Self::read(&config)
    }
    fn read(config: &Map<String, Value>) -> Option<Self> {
        if config.get("browserDownloader").and_then(Value::as_str) == Some("electron") {
            return None;
        }
        let program = executable(
            config
                .get("browserAria2Path")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )?;
        let connections = config
            .get("browserDownloadConnections")
            .and_then(Value::as_i64)
            .unwrap_or(16)
            .clamp(1, 16) as u64;
        Some(Self {
            program,
            connections,
        })
    }

    pub(super) fn download(&self, url: &str, dir: &Path, control: &Control) -> Result<()> {
        let directory = dir
            .to_str()
            .context("aria2 requires a UTF-8 staging directory")?;
        ensure!(
            !url.contains(['\r', '\n']) && !directory.contains(['\r', '\n']),
            "Invalid download address or directory"
        );
        let mut cmd = command(&self.program);
        cmd.args([
            "--no-conf",
            "--input-file=-",
            &format!("--max-connection-per-server={}", self.connections),
            &format!("--split={}", self.connections),
            "--min-split-size=1M",
            "--file-allocation=none",
            "--auto-file-renaming=false",
            "--allow-overwrite=false",
            "--console-log-level=error",
            "--download-result=hide",
            "--show-console-readout=false",
            "--max-tries=3",
            "--retry-wait=2",
        ])
        .stdin(Stdio::piped());
        let stdin = {
            let mut slot = control.child.lock().unwrap_or_else(|e| e.into_inner());
            ensure!(!control.is_cancelled(), "Download cancelled");
            let mut child = cmd.spawn()?;
            let stdin = child.stdin.take().context("Missing aria2 input")?;
            *slot = Some(child);
            stdin
        };
        let written = {
            let mut stdin = stdin;
            writeln!(stdin, "{url}\n  dir={}\n  out=payload", directory)
        };
        if let Err(error) = written {
            control.cancel();
            control.wait();
            return Err(error.into());
        }
        loop {
            let status = {
                let mut slot = control.child.lock().unwrap_or_else(|e| e.into_inner());
                let status = slot.as_mut().context("Missing aria2 process")?.try_wait()?;
                if status.is_some() {
                    slot.take();
                }
                status
            };
            if let Some(status) = status {
                ensure!(!control.is_cancelled(), "Download cancelled");
                ensure!(status.success(), "aria2 exited with {status}");
                return Ok(());
            }
            thread::sleep(Duration::from_millis(200));
        }
    }
}

#[derive(Default)]
pub(crate) struct Control {
    cancelled: AtomicBool,
    child: Mutex<Option<Child>>,
}
impl Control {
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(child) = self
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            let _ = child.kill();
        }
    }
    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    fn wait(&self) {
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.wait();
        }
    }
}
impl Drop for Control {
    fn drop(&mut self) {
        self.cancel();
        self.wait();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    fn script(dir: &Path, body: &str) -> PathBuf {
        let executable = dir.join("aria2c");
        fs::write(&executable, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        executable
    }
    #[test]
    fn selection_matches_configured_path_and_rejects_non_web_and_embedded_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "printf 'aria2 version 1.37.0\\n'");
        let file = dir.path().join("pi-desktop.json");
        for (connections, expected) in [(-5, 1), (7, 7), (40, 16)] {
            fs::write(&file,json!({"browserDownloader":"auto","browserAria2Path":bin,"browserDownloadConnections":connections}).to_string()).unwrap();
            assert_eq!(
                Options::from_file(dir.path(), "https://example.com/file")
                    .unwrap()
                    .connections,
                expected
            );
        }
        for bad in [
            "file:///tmp/report",
            "blob:https://example.com/id",
            "https://user:password@example.com",
            "not a URL",
        ] {
            assert!(Options::from_file(dir.path(), bad).is_none());
        }
        fs::write(
            &file,
            json!({"browserDownloader":"electron","browserAria2Path":bin}).to_string(),
        )
        .unwrap();
        assert!(Options::from_file(dir.path(), "https://example.com/file").is_none());
        assert_eq!(
            status(bin.to_str().unwrap()).unwrap().unwrap().1.as_deref(),
            Some("1.37.0")
        );
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(executable(bin.to_str().unwrap()).is_none());
    }

    #[test]
    fn cancelling_a_running_external_download_terminates_the_actual_child() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "exec sleep 120");
        let options = Options {
            program: bin,
            connections: 1,
        };
        let control = Arc::new(Control::default());
        let path = dir.path().to_owned();
        let task = control.clone();
        let thread =
            thread::spawn(move || options.download("http://127.0.0.1/report", &path, &task));
        let until = Instant::now() + Duration::from_secs(3);
        while control.child.lock().unwrap().is_none() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        control.cancel();
        assert!(
            thread
                .join()
                .unwrap()
                .unwrap_err()
                .to_string()
                .contains("cancelled")
        );
        assert!(control.child.lock().unwrap().is_none());
    }
}
