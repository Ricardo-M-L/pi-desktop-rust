use super::{Gallery, Input};
use crate::{
    files::{self, Mode, Page},
    sessions::{Part, Row},
    storage::checked_path,
    theme::Palette,
};
use anyhow::{Result, ensure};
use eframe::egui::{self, Id, Ui};
use regex::Regex;
use std::{ops::Range, path::Path, sync::LazyLock};

#[derive(Clone, Debug)]
pub(crate) struct Reference {
    span: Range<usize>,
    path: String,
}

fn local_path(path: &str) -> Option<&str> {
    // std::fs::canonicalize returns verbatim drive paths on Windows.
    let drive = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"));
    if let Some(drive) = drive {
        let b = drive.as_bytes();
        return (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
        .then_some(drive);
    }
    (!path.contains("://") && !path.starts_with("//") && !path.starts_with(r"\\")).then_some(path)
}

impl Reference {
    pub(crate) fn parse(text: &str) -> Box<[Self]> {
        if !text.contains('@') && !text.contains("pi-clipboard-") {
            return Box::default();
        }
        // Pi Desktop writes paste paths without quoting, including macOS Application Support.
        // Ordinary workspace attachments use @path or @"path with spaces".
        static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?m)(?:^|\s)(?P<token>@?"(?:\\"|[^"\r\n])+"|@[^\s"]+|(?:[A-Za-z]:[/\\]|/)(?:[^\s"/\\]+(?:[ \t]+[^\s"/\\]+)*[/\\])*pi-clipboard-[^\s"/\\]+)"#).unwrap()
        });
        TOKEN
            .captures_iter(text)
            .filter_map(|capture| {
                let token = capture.name("token")?;
                let raw = token.as_str();
                let path = raw.strip_prefix('@').unwrap_or(raw);
                let path = path
                    .strip_prefix('"')
                    .and_then(|p| p.strip_suffix('"'))
                    .unwrap_or(path);
                let path = local_path(path)?;
                if path.contains('\0') {
                    return None;
                }
                let path = path.replace(r#"\""#, "\"").replace('\\', "/");
                let name = path.rsplit('/').next()?;
                if (!raw.starts_with('@') && !name.starts_with("pi-clipboard-"))
                    || files::mode(Path::new(name)) != Mode::Image
                {
                    return None;
                }
                Some(Self {
                    span: token.range(),
                    path,
                })
            })
            .collect()
    }

    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// The worker only reads regular images in this workspace or the application's paste directory.
pub(super) fn load(root: &Path, desktop: &Path, path: &Path) -> Result<egui::ColorImage> {
    // A WSL transcript keeps mounted Windows attachment paths in their Linux spelling.
    #[cfg(windows)]
    let translated = crate::wsl::path::metadata_path(root, path);
    #[cfg(windows)]
    let path = translated.as_path();
    ensure!(
        local_path(&path.to_string_lossy()).is_some(),
        "Local image required"
    );
    let clipboard = desktop.join("clipboard-images");
    let in_clipboard = path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("pi-clipboard-"))
        && path.parent().is_some_and(|p| {
            p.file_name().is_some_and(|n| n == "clipboard-images")
                && local_path(&desktop.to_string_lossy()).is_some()
                && (p == clipboard
                    || (p.is_absolute()
                        && p.canonicalize().is_ok_and(|real| {
                            clipboard.canonicalize().is_ok_and(|dir| dir == real)
                        })))
        });
    let bound = if in_clipboard {
        clipboard.as_path()
    } else {
        root
    };
    ensure!(
        local_path(&bound.to_string_lossy()).is_some(),
        "Local image required"
    );
    let candidate = checked_path(bound, path)?;
    if in_clipboard {
        ensure!(
            candidate.parent() == Some(clipboard.canonicalize()?.as_path())
                && candidate
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("pi-clipboard-")),
            "Image is outside the paste directory"
        );
    }
    ensure!(
        candidate.is_file() && files::mode(&candidate) == Mode::Image,
        "Image file unavailable"
    );
    match files::load_with_image_size(bound, &candidate, files::FULL_LIMIT, 1024)? {
        Page::Image(pixels) => Ok(pixels),
        _ => anyhow::bail!("Image file unavailable"),
    }
}

impl Gallery {
    pub(crate) fn user_message(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        row: &Row,
        root: &Path,
        desktop: &Path,
        file: Option<&Path>,
    ) -> egui::Response {
        let refs = &row.image_references;
        let images = || {
            row.parts.iter().filter_map(|p| {
                if let Part::Image(im) = p {
                    Some(im)
                } else {
                    None
                }
            })
        };
        let mut embedded = images().peekable();
        // Older desktop clients sent both a trailing paste path and the same embedded image.
        // Embedded CLI images can be independent of arbitrary workspace references.
        let paired = !refs.is_empty()
            && refs.iter().all(|r| r.name().starts_with("pi-clipboard-"))
            && row.text[refs.last().unwrap().span.end..].trim().is_empty()
            && refs.windows(2).all(|pair| {
                row.text[pair[0].span.end..pair[1].span.start]
                    .trim()
                    .is_empty()
            })
            && refs.len() == images().count()
            && refs
                .iter()
                .zip(images())
                .all(|(r, im)| im.matches_path(Path::new(&r.path)));
        let lead = refs
            .first()
            .map_or(row.text.as_str(), |r| row.text[..r.span.start].trim_end());
        palette.user_message(
            ui,
            lead,
            !refs.is_empty() || embedded.peek().is_some(),
            |ui| {
                for (i, r) in refs.iter().enumerate() {
                    if paired {
                        let im = embedded.next().unwrap();
                        let key = im.key(file, &row.id);
                        self.show_thumbnail(ui, key, r.name(), || {
                            Input::embedded(im, file, &row.id)
                        });
                    } else {
                        let key = Id::new(("local-message-image", root, desktop, &r.path));
                        self.show_thumbnail(ui, key, r.name(), || Input::Reference {
                            root: root.into(),
                            desktop: desktop.into(),
                            path: Path::new(&r.path).into(),
                        });
                    }
                    let end = refs
                        .get(i + 1)
                        .map_or(row.text.len(), |next| next.span.start);
                    let text = row.text[r.span.end..end].trim();
                    if !text.is_empty() {
                        ui.label(text);
                    }
                }
                for im in embedded {
                    self.thumbnail(ui, file, &row.id, im);
                }
            },
        )
    }
}

#[cfg(test)]
mod tests;
