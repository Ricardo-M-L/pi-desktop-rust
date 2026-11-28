//! A pending image and any immediately following input belong to one PTY.
use super::{Terminal, profiles::ShellProfile};
use crate::clipboard::Pending;
use anyhow::{Context, Result, bail, ensure};
use std::{collections::VecDeque, path::Path};

enum Input {
    Image(Pending, bool),
    Bytes(Vec<u8>),
}

#[derive(Default)]
pub(super) struct PasteQueue {
    inputs: VecDeque<Input>,
    last_frame: Option<u64>,
}

impl Terminal {
    pub(crate) fn begin_input_frame(&mut self, frame: u64) -> bool {
        if let Some(previous) = self.paste.last_frame {
            if previous == frame {
                return false;
            }
            if frame != previous + 1 {
                self.cancel_paste();
            }
        }
        self.paste.last_frame = Some(frame);
        true
    }

    pub(crate) fn cancel_paste(&mut self) {
        self.paste.inputs.clear();
    }

    pub(crate) fn enqueue_image(&mut self, image: Pending, bracketed: bool) {
        self.paste.inputs.push_back(Input::Image(image, bracketed));
    }

    pub(crate) fn input_bytes(&mut self, bytes: Vec<u8>) -> Result<()> {
        if self.paste.inputs.is_empty() {
            self.send(&bytes)
        } else {
            if let Some(Input::Bytes(last)) = self.paste.inputs.back_mut() {
                last.extend_from_slice(&bytes);
            } else {
                self.paste.inputs.push_back(Input::Bytes(bytes));
            }
            Ok(())
        }
    }

    pub(crate) fn flush_paste(&mut self) -> Result<()> {
        while let Some(input) = self.paste.inputs.pop_front() {
            let bytes = match input {
                Input::Image(image, bracketed) => {
                    let Some(path) = image.ready_path()? else {
                        self.paste.inputs.push_front(Input::Image(image, bracketed));
                        return Ok(());
                    };
                    let token = shell_token(&self.profile, path)?;
                    if bracketed {
                        format!("\x1b[200~{token} \x1b[201~").into_bytes()
                    } else {
                        format!("{token} ").into_bytes()
                    }
                }
                Input::Bytes(bytes) => bytes,
            };
            self.send(&bytes)?;
        }
        Ok(())
    }
}

fn shell_token(profile: &ShellProfile, path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .context("Terminal cannot paste a non-Unicode image path")?;
    ensure!(
        !path.chars().any(char::is_control),
        "Terminal cannot paste control characters in an image path"
    );
    match profile.kind {
        "cmd" => cmd_token(path),
        // PowerShell recognizes the Unicode quotation marks as single quotes too.
        "pwsh" | "powershell" => {
            let mut token = String::from("'");
            for c in path.chars() {
                if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                    token.push(c);
                }
                token.push(c);
            }
            token.push('\'');
            Ok(token)
        }
        "fish" => Ok(format!(
            "'{}'",
            path.replace('\\', "\\\\").replace('\'', "\\'")
        )),
        "wsl" => {
            let distro = profile
                .args
                .windows(2)
                .find(|pair| pair[0] == "-d")
                .and_then(|pair| pair[1].to_str())
                .unwrap_or_default();
            let path = crate::wsl::path::terminal_guest(distro, path)?;
            Ok(posix_token(&path))
        }
        _ => Ok(posix_token(path)),
    }
}

fn posix_token(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

fn cmd_token(path: &str) -> Result<String> {
    ensure!(
        !path.contains('"'),
        "Invalid quotation mark in Windows image path"
    );
    if !path.contains(['%', '!']) {
        return Ok(format!("\"{path}\""));
    }
    // Even inside quotes cmd expands %variables% and, when enabled, !variables!.
    // Prefer the same file's short alias if the volume supports one.
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let source: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let needed = unsafe { GetShortPathNameW(source.as_ptr(), std::ptr::null_mut(), 0) };
        if needed > 0 {
            let mut buf = vec![0; needed as usize];
            let count = unsafe { GetShortPathNameW(source.as_ptr(), buf.as_mut_ptr(), needed) };
            if count > 0
                && count < needed
                && let Ok(alias) = String::from_utf16(&buf[..count as usize])
                && !alias.contains(['%', '!', '"'])
                && !alias.chars().any(char::is_control)
            {
                return Ok(format!("\"{alias}\""));
            }
        }
    }
    bail!("cmd cannot paste this image path literally: no safe short filename is available")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(shell: &str, path: &str) -> Result<String> {
        shell_token(&ShellProfile::fixture(shell.into()), Path::new(path))
    }

    #[test]
    fn wsl_terminal_unc_accepts_only_the_selected_installed_distribution() {
        let mut pane = ShellProfile::fixture("wsl.exe".into());
        pane.args = ["-d", "本地 QA", "--cd", "~"].map(Into::into).into();
        let home = r"\\wsl.localhost\本地 QA\home\O'Brien\my image.png";
        assert_eq!(
            shell_token(&pane, Path::new(home)).unwrap(),
            r"'/home/O'\''Brien/my image.png'"
        );
        let other = r"\\?\UNC\wsl$\别的 QA\home\foo.png";
        assert!(shell_token(&pane, Path::new(other)).is_err());
        assert!(shell_token(&ShellProfile::fixture("wsl.exe".into()), Path::new(home)).is_err());
        assert!(crate::wsl::path::unc(home).is_none());
        assert!(crate::wsl::path::guest("本地 QA", home).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn focused_pty_waits_for_a_complete_image_and_discards_input_after_leaving_the_pane() {
        use std::{
            fs, thread,
            time::{Duration, Instant},
        };
        let dir = tempfile::tempdir().unwrap();
        let ctx = eframe::egui::Context::default();
        let mut terminal = Terminal::start_shell(dir.path(), "/bin/sh".into(), &ctx).unwrap();
        let path = dir.path().join("a b'$c.png");
        terminal.begin_input_frame(5);
        terminal.send(b"printf '%s' ").unwrap();
        let (image, ready) = Pending::fixture(path.clone());
        terminal.enqueue_image(image, false);
        terminal.input_bytes(b" > received\r".to_vec()).unwrap();
        terminal.flush_paste().unwrap();
        assert!(!dir.path().join("received").exists());
        assert!(!terminal.begin_input_frame(5));
        ready.send(Ok(())).unwrap();
        assert!(terminal.begin_input_frame(6));
        terminal.flush_paste().unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while fs::read_to_string(dir.path().join("received"))
            .ok()
            .as_deref()
            != path.to_str()
        {
            assert!(
                Instant::now() < until,
                "PTY did not receive one quoted path"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let (stale, delayed) = Pending::fixture(path.clone());
        terminal.enqueue_image(stale, false);
        terminal.input_bytes(b" > stale\r".to_vec()).unwrap();
        assert!(terminal.begin_input_frame(8)); // drawer or pane was inactive on frame 7
        assert!(delayed.send(Ok(())).is_err());
        terminal.flush_paste().unwrap();
        assert!(!dir.path().join("stale").exists());
        let (closed, delayed) = Pending::fixture(path);
        terminal.enqueue_image(closed, true);
        drop(terminal);
        assert!(delayed.send(Ok(())).is_err());
    }

    #[test]
    fn shell_image_tokens_are_one_literal_and_never_submit_a_line() {
        let path = "/Users/O'Brien/space $a; b ` (dir)/pic.png";
        assert_eq!(
            quote("/bin/zsh", path).unwrap(),
            "'/Users/O'\\''Brien/space $a; b ` (dir)/pic.png'"
        );
        assert_eq!(
            quote("pwsh.exe", path).unwrap(),
            "'/Users/O''Brien/space $a; b ` (dir)/pic.png'"
        );
        assert_eq!(quote("PowerShell", "a’b.png").unwrap(), "'a’’b.png'");
        assert_eq!(quote("fish", r"/a\b'c.png").unwrap(), r"'/a\\b\'c.png'");
        assert_eq!(
            quote("WSL.EXE", r"C:\my files\pic.png").unwrap(),
            "'/mnt/c/my files/pic.png'"
        );
        assert_eq!(
            quote(r"C:\Windows\System32\cmd.exe", r"C:\x & y^(z)\im.png").unwrap(),
            r#""C:\x & y^(z)\im.png""#
        );
        let mut distro = ShellProfile::fixture("wsl.exe".into());
        distro.args = ["-d", "Debian", "--cd", "~"].map(Into::into).into();
        assert_eq!(
            shell_token(&distro, Path::new(r"\\wsl$\Debian\home\photo.png")).unwrap(),
            "'/home/photo.png'"
        );
        assert!(shell_token(&distro, Path::new(r"\\wsl$\Other\home\photo.png")).is_err());
        for shell in ["zsh", "cmd", "pwsh", "fish", "wsl"] {
            for unsafe_path in ["a\nb.png", "a\rb.png", "before\x1bafter", "a\tb"] {
                assert!(quote(shell, unsafe_path).is_err());
            }
        }
        assert!(quote("cmd", "C:\\bad%variable%path!.png").is_err());
    }
}
