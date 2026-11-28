use anyhow::{Result, bail, ensure};

pub(super) fn valid_distro(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
// Terminal profiles come directly from the trusted wsl.exe distribution list.
// Their names are used only as an argv value and as one UNC share component.
pub(super) fn valid_terminal_distro(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.starts_with('-')
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn unc_parts(path: &str) -> Option<(&str, &str)> {
    let path = path
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix(r"\\"))
        .or_else(|| path.strip_prefix("//"))?;
    let (server, rest) = path.split_once(['\\', '/'])?;
    if !server.eq_ignore_ascii_case("wsl.localhost") && !server.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let (distro, tail) = rest.split_once(['\\', '/']).unwrap_or((rest, ""));
    Some((distro, tail))
}
pub(crate) fn unc(path: &str) -> Option<(&str, &str)> {
    unc_parts(path).filter(|(owner, _)| valid_distro(owner))
}

pub(crate) fn guest(distro: &str, path: &str) -> Result<String> {
    guest_path(distro, path, unc(path))
}

pub(crate) fn terminal_guest(distro: &str, path: &str) -> Result<String> {
    let share = unc_parts(path).filter(|(owner, _)| valid_terminal_distro(owner));
    guest_path(distro, path, share)
}

fn guest_path(distro: &str, path: &str, share: Option<(&str, &str)>) -> Result<String> {
    if let Some((owner, tail)) = share {
        ensure!(
            owner.eq_ignore_ascii_case(distro),
            "Workspace belongs to WSL distribution {owner}, not {distro}"
        );
        return Ok(format!("/{}", tail.replace('\\', "/")));
    }
    let p = path.strip_prefix(r"\\?\").unwrap_or(path);
    let bytes = p.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
    {
        let tail = p[3..].replace('\\', "/");
        let base = format!("/mnt/{}", (bytes[0] as char).to_ascii_lowercase());
        return Ok(if tail.is_empty() {
            base
        } else {
            format!("{base}/{tail}")
        });
    }
    if p.starts_with('/') && !p.starts_with("//") {
        return Ok(p.to_owned());
    }
    bail!("A WSL path must be an absolute Linux path, a mounted drive, or a WSL share")
}
pub(crate) fn host(distro: &str, p: &str) -> String {
    if !p.starts_with('/') || p.starts_with("//") {
        return p.to_owned();
    }
    if let Some(rest) = p.strip_prefix("/mnt/") {
        let (drive, tail) = rest.split_once('/').unwrap_or((rest, ""));
        if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() {
            return format!(
                "{}:\\{}",
                drive.to_ascii_uppercase(),
                tail.replace('/', r"\")
            );
        }
    }
    format!(
        r"\\wsl.localhost\{}\{}",
        distro,
        p.trim_start_matches('/').replace('/', r"\")
    )
}

/// JSONL records retain their Linux paths. Infer the distribution from the session's UNC
/// filename; mounted-drive paths also carry enough information on their own.
pub(crate) fn metadata_path(file: &std::path::Path, path: &std::path::Path) -> std::path::PathBuf {
    if cfg!(windows)
        && let Some(value) = path
            .to_str()
            .filter(|p| p.starts_with('/') && !p.starts_with("//"))
    {
        if let Some((distro, _)) = file.to_str().and_then(unc) {
            return host(distro, value).into();
        }
        if value.starts_with("/mnt/") {
            let drive = host("", value);
            if drive.as_bytes().get(1) == Some(&b':') {
                return drive.into();
            }
        }
    }
    path.to_owned()
}
