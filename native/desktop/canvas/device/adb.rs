use super::Device;
use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use sha1::{Digest, Sha1};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

pub(super) struct Job<T> {
    rx: Receiver<Result<T>>,
    cancel: Arc<AtomicBool>,
}
impl<T: Send + 'static> Job<T> {
    pub fn new(
        ctx: &egui::Context,
        f: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("pi-canvas-adb".into())
            .spawn(move || {
                let r = f(&flag);
                if tx.send(r).is_ok() {
                    ctx.request_repaint();
                }
            });
        Self { rx, cancel }
    }
    pub fn take(&self) -> Option<Result<T>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("ADB worker stopped"))),
        }
    }
}
impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
pub(super) struct Adb {
    binary: PathBuf,
}
pub(super) enum Frame {
    Same,
    Image([u8; 20], egui::ColorImage),
}

fn serial_valid(serial: &str) -> bool {
    !serial.is_empty()
        && serial.len() <= 128
        && serial
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}
fn devices(stdout: &str) -> Vec<Device> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut words = line.split_ascii_whitespace();
            let serial = words.next()?;
            let state = words.next()?;
            if !serial_valid(serial)
                || !matches!(
                    state,
                    "device" | "offline" | "unauthorized" | "recovery" | "sideload" | "bootloader"
                )
            {
                return None;
            }
            let name = words
                .find_map(|w| w.strip_prefix("model:"))
                .unwrap_or(serial)
                .replace('_', " ");
            Some(Device {
                serial: serial.into(),
                name,
                state: state.into(),
            })
        })
        .collect()
}
impl Adb {
    pub fn locate() -> Result<Self> {
        let exe = if cfg!(windows) { "adb.exe" } else { "adb" };
        let mut dirs = Vec::new();
        for key in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
            if let Some(root) = std::env::var_os(key) {
                dirs.push(PathBuf::from(root).join("platform-tools"));
            }
        }
        if let Some(env) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&env));
        }
        if let Some(home) = dirs::home_dir() {
            dirs.extend(
                [
                    "Library/Android/sdk/platform-tools",
                    "Android/Sdk/platform-tools",
                    "AppData/Local/Android/Sdk/platform-tools",
                ]
                .map(|p| home.join(p)),
            );
        }
        Self::find(exe, dirs)
    }
    fn find(exe: &str, dirs: Vec<PathBuf>) -> Result<Self> {
        let binary = dirs
            .into_iter()
            .filter(|p| p.is_absolute())
            .map(|p| p.join(exe))
            .find(|p| {
                let Ok(meta) = p.metadata() else { return false };
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o111 == 0 {
                        return false;
                    }
                }
                meta.is_file()
            })
            .context(
                "ADB was not found. Install Android SDK Platform-Tools and reopen the device list.",
            )?;
        Ok(Self { binary })
    }
    pub fn list(&self, cancel: &AtomicBool) -> Result<Vec<Device>> {
        let data = run(&self.binary, &["devices", "-l"], 128 * 1024, cancel)?;
        Ok(devices(std::str::from_utf8(&data)?))
    }
    pub fn frame(
        &self,
        serial: &str,
        old: Option<[u8; 20]>,
        max_side: u32,
        cancel: &AtomicBool,
    ) -> Result<Frame> {
        ensure!(serial_valid(serial), "Invalid device serial");
        let data = run(
            &self.binary,
            &["-s", serial, "exec-out", "screencap", "-p"],
            25 * 1024 * 1024,
            cancel,
        )?;
        ensure!(
            data.starts_with(b"\x89PNG\r\n\x1a\n"),
            "ADB did not return a PNG frame"
        );
        let digest = Sha1::digest(&data).into();
        if Some(digest) == old {
            return Ok(Frame::Same);
        }
        let image = crate::files::decode_image(&data, max_side)?;
        Ok(Frame::Image(digest, image))
    }
}
fn run(binary: &Path, args: &[&str], limit: usize, cancel: &AtomicBool) -> Result<Vec<u8>> {
    ensure!(!cancel.load(Ordering::Acquire), "Device preview cancelled");
    let mut cmd = crate::child_process::command(binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Always use the machine's local ADB server, even if a shell profile points adb at a remote server.
    for key in [
        "ADB_SERVER_SOCKET",
        "ANDROID_ADB_SERVER_ADDRESS",
        "ANDROID_ADB_SERVER_PORT",
        "ANDROID_SERIAL",
    ] {
        cmd.env_remove(key);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().context("Unable to start local ADB")?;
    let stdout = child.stdout.take().context("Missing ADB output")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(6);
    let status = loop {
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Device preview stopped or timed out");
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        }
    };
    let output = reader
        .join()
        .map_err(|_| anyhow::anyhow!("ADB output reader stopped"))??;
    ensure!(
        output.len() <= limit,
        "ADB output exceeds the preview limit"
    );
    ensure!(
        status.success(),
        "ADB returned {status}. Check the device connection and authorization."
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adb_lists_only_known_device_states_and_never_selects_a_device() {
        let parsed = devices(
            "List of devices attached\n* daemon started successfully\nFAKE device usb:2 model:Test_Tablet\nOFF offline\nU unauthorized\n",
        );
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].name, "Test Tablet");
        assert_eq!(parsed[1].state, "offline");
        assert_eq!(parsed[2].state, "unauthorized");
        assert!(devices("List of devices attached\n\n").is_empty());
        let home = tempfile::tempdir().unwrap();
        assert!(Adb::find("adb", vec![home.path().into()]).is_err());
    }

    #[cfg(unix)]
    fn fixture(dir: &Path, script: &str) -> Adb {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("adb");
        std::fs::write(
            &path,
            format!("#!/bin/sh\ncd \"$(dirname \"$0\")\"\n{script}"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        Adb::find("adb", vec![dir.to_owned()]).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn adb_reads_a_real_png_and_skips_duplicate_decodes() {
        let root = tempfile::tempdir().unwrap();
        let adb = fixture(
            root.path(),
            r#"case "$*" in
            "devices -l") echo "LAB42 device model:Test_Tablet" ;;
            "-s LAB42 exec-out screencap -p") cat frame.png ;;
            *) exit 4 ;;
            esac"#,
        );
        image::RgbImage::from_pixel(31, 47, image::Rgb([12, 130, 55]))
            .save(root.path().join("frame.png"))
            .unwrap();
        let stop = AtomicBool::new(false);
        let chosen = adb.list(&stop).unwrap().pop().unwrap();
        let Frame::Image(hash, img) = adb.frame(&chosen.serial, None, 128, &stop).unwrap() else {
            panic!()
        };
        assert_eq!(img.size, [31, 47]);
        assert_eq!(img.pixels[3], egui::Color32::from_rgb(12, 130, 55));
        assert!(matches!(
            adb.frame(&chosen.serial, Some(hash), 128, &stop).unwrap(),
            Frame::Same
        ));
        std::fs::write(root.path().join("frame.png"), b"bad frame").unwrap();
        assert!(adb.frame(&chosen.serial, Some(hash), 128, &stop).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn adb_cancellation_reaps_the_inflight_process() {
        let root = tempfile::tempdir().unwrap();
        let adb = fixture(root.path(), "echo $$ > pid\nexec sleep 30");
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let run = std::thread::spawn(move || adb.frame("LAB42", None, 256, &flag));
        let start = Instant::now();
        let pid_file = root.path().join("pid");
        while !pid_file.exists() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid = std::fs::read_to_string(pid_file).unwrap();
        cancel.store(true, Ordering::Release);
        assert!(run.join().unwrap().is_err());
        assert!(
            !std::process::Command::new("kill")
                .args(["-0", pid.trim()])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
