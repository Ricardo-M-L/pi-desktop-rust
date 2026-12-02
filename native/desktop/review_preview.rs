use crate::{
    files,
    image_review::{BYTE_LIMIT, inline_bytes},
};
use anyhow::{Result, ensure};
use eframe::egui::ColorImage;
use std::{io::Read, path::Path, time::Duration};

fn bounded(reader: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take((BYTE_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= BYTE_LIMIT, "Image exceeds 8 MiB");
    Ok(bytes)
}

fn workspace_image(root: &Path, source: &str) -> Result<Vec<u8>> {
    use cap_std::fs::{Dir, OpenOptions};
    let root = root.canonicalize()?;
    let path = root.join(source).canonicalize()?;
    let relative = path.strip_prefix(&root)?;
    let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = dir.open_with(relative, &options)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= BYTE_LIMIT as u64,
        "Invalid review image"
    );
    bounded(file)
}

pub fn load(root: &Path, source: &str) -> Result<ColorImage> {
    let bytes = if source.starts_with("data:") {
        inline_bytes(source)?
    } else if source.starts_with("https://") || source.starts_with("http://") {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(12))
            .build();
        bounded(agent.get(source).call()?.into_reader())?
    } else if source.len() <= 4096 {
        workspace_image(root, source).or_else(|_| inline_bytes(source))?
    } else {
        inline_bytes(source)?
    };
    if bytes
        .iter()
        .copied()
        .skip_while(u8::is_ascii_whitespace)
        .next()
        == Some(b'<')
    {
        files::decode_svg(&bytes, 1024)
    } else {
        files::decode_image(&bytes, 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::fs;

    #[test]
    fn workspace_and_inline_images_render_identical_pixels() {
        let temp = tempfile::tempdir().unwrap();
        let sample = include_bytes!("../../e2e/fixtures/background.jpg");
        fs::write(temp.path().join("cover.jpg"), sample).unwrap();
        let from_file = load(temp.path(), "cover.jpg").unwrap();
        let from_inline = load(
            temp.path(),
            &format!("data:image/jpeg;base64,{}", STANDARD.encode(sample)),
        )
        .unwrap();
        assert_eq!(from_file.size, [1024, 640]);
        assert_eq!(from_file.pixels, from_inline.pixels);
    }

    #[test]
    fn rejects_external_files_and_oversized_inputs() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("work");
        fs::create_dir(&workspace).unwrap();
        fs::write(temp.path().join("private.jpg"), b"private").unwrap();
        assert!(workspace_image(&workspace, "../private.jpg").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path(), workspace.join("alias")).unwrap();
            assert!(workspace_image(&workspace, "alias/private.jpg").is_err());
        }
        assert!(inline_bytes("data:text/plain;base64,YQ==").is_err());
        assert!(bounded(std::io::repeat(0).take(BYTE_LIMIT as u64 + 1)).is_err());
        assert!(load(&workspace, "").is_err());
    }
}
