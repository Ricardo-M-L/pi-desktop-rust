use super::path::valid_distro;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    ffi::OsStr,
    io::{Read, Write},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
#[derive(Clone)]
pub(super) struct Distro {
    pub name: String,
    pub default: bool,
    pub version: Option<u64>,
}
pub(super) fn decode(bytes: &[u8]) -> String {
    let little = bytes.starts_with(&[0xff, 0xfe]);
    let big = bytes.starts_with(&[0xfe, 0xff]);
    let pairs = bytes.chunks_exact(2).take(64);
    let n = pairs.clone().count();
    let order = if little {
        Some(true)
    } else if big {
        Some(false)
    } else if n > 0 && pairs.clone().filter(|p| p[1] == 0).count() * 2 >= n {
        Some(true)
    } else if n > 0 && pairs.filter(|p| p[0] == 0).count() * 2 >= n {
        Some(false)
    } else {
        None
    };
    if let Some(le) = order {
        let offset = if little || big { 2 } else { 0 };
        let words = bytes[offset..].chunks_exact(2).map(|b| {
            if le {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        });
        return char::decode_utf16(words)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
    }
    String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).into_owned()
}
pub(super) fn output(exe: &OsStr, args: &[&str], timeout: Duration) -> Result<String> {
    output_with_input(exe, args, timeout, None)
}
pub(super) fn output_with_input(
    exe: &OsStr,
    args: &[&str],
    timeout: Duration,
    input: Option<&[u8]>,
) -> Result<String> {
    let stdin = match input {
        Some(bytes) => {
            let mut file = tempfile::NamedTempFile::new()?;
            file.write_all(bytes)?;
            Stdio::from(file.reopen()?)
        }
        None => Stdio::null(),
    };
    let out = tempfile::NamedTempFile::new()?;
    let err = tempfile::NamedTempFile::new()?;
    let mut cmd = crate::child_process::command(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .args(args)
        .stdin(stdin)
        .stdout(out.reopen()?)
        .stderr(err.reopen()?)
        .spawn()
        .context("Cannot start wsl.exe")?;
    let deadline = Instant::now() + timeout;
    let result = (|| {
        loop {
            ensure!(
                out.as_file().metadata()?.len() <= 512 * 1024
                    && err.as_file().metadata()?.len() <= 512 * 1024,
                "WSL diagnostic output exceeds the limit"
            );
            if let Some(status) = child.try_wait()? {
                let read = |p: &Path| -> Result<String> {
                    let mut buf = Vec::new();
                    std::fs::File::open(p)?
                        .take(512 * 1024)
                        .read_to_end(&mut buf)?;
                    Ok(decode(&buf).trim().to_owned())
                };
                if !status.success() {
                    let mut detail = read(err.path())?;
                    if detail.is_empty() {
                        detail = read(out.path())?;
                    }
                    if detail.is_empty() {
                        bail!("WSL command failed ({status})");
                    }
                    bail!("{}", detail.chars().take(600).collect::<String>());
                }
                return read(out.path());
            }
            ensure!(Instant::now() < deadline, "WSL request timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
pub(super) fn list(exe: &OsStr) -> Result<Vec<Distro>> {
    let timeout = Duration::from_secs(15);
    if let Ok(s) = output(exe, &["--list", "--format", "json"], timeout)
        && let Ok(json) = serde_json::from_str::<Value>(&s)
        && let Some(rows) = json["distributions"].as_array()
    {
        return Ok(rows
            .iter()
            .filter_map(|r| {
                let name = r["name"].as_str()?.trim();
                valid_distro(name).then(|| Distro {
                    name: name.to_owned(),
                    default: r["default"].as_bool() == Some(true)
                        || json["default"].as_str() == Some(name),
                    version: r["version"].as_u64(),
                })
            })
            .collect());
    }
    Ok(output(exe, &["--list", "--quiet"], timeout)?
        .lines()
        .map(str::trim)
        .filter(|name| valid_distro(name) && !name.eq_ignore_ascii_case("name"))
        .map(|name| Distro {
            name: name.into(),
            default: false,
            version: None,
        })
        .collect())
}
