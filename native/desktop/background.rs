use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Color32, Ui};
use serde::Serialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

#[path = "background_ui.rs"]
mod editor;
#[path = "background_render.rs"]
mod render;
pub(crate) use editor::{Thumbnails, settings};
pub(crate) use render::{Canvas, content, decode_avif, surface};

const MAX_BYTES: u64 = 20 * 1024 * 1024;
const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "avif"];

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Layer {
    ui_opacity: f64,
    pane_blur: u8,
    material: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Picture {
    file: String,
    opacity: f64,
    blur: u8,
    brightness: f64,
    saturation: f64,
    vignette: bool,
    full_cover: bool,
    fit: String,
    position: String,
    #[serde(flatten)]
    layer: Layer,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<Layer>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Settings {
    shared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    light: Option<Picture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dark: Option<Picture>,
}
fn number(v: &Value, min: f64, max: f64, default: f64) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str()?.trim().parse().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(default)
        .clamp(min, max)
}
fn choice(v: &Value, choices: &[&str]) -> String {
    v.as_str()
        .filter(|s| choices.contains(s))
        .unwrap_or(choices[0])
        .into()
}
impl Layer {
    fn from(v: &Value) -> Self {
        Self {
            ui_opacity: number(&v["uiOpacity"], 0.15, 1., 0.8),
            pane_blur: number(&v["paneBlur"], 0., 40., 16.).round() as u8,
            material: choice(&v["material"], &["frosted", "glass", "clear"]),
        }
    }
}
impl Picture {
    fn new(file: String, v: &Value) -> Self {
        Self {
            file,
            opacity: number(&v["opacity"], 0.05, 1., 0.6),
            blur: number(&v["blur"], 0., 24., 0.).round() as u8,
            brightness: number(&v["brightness"], 0.4, 1.3, 1.),
            saturation: number(&v["saturation"], 0., 1.6, 1.),
            vignette: v["vignette"] == true,
            full_cover: v["fullCover"] == true,
            fit: choice(&v["fit"], &["cover", "contain", "center", "tile"]),
            position: choice(&v["position"], &["center", "top", "bottom"]),
            layer: Layer::from(v),
            content: v["content"].is_object().then(|| Layer::from(&v["content"])),
        }
    }
    fn from(v: &Value) -> Option<Self> {
        let file = v["file"].as_str().filter(|s| safe(s))?;
        Some(Self::new(file.into(), v))
    }
}
impl Settings {
    pub(crate) fn from(v: Option<&Value>) -> Self {
        let v = v.unwrap_or(&Value::Null);
        Self {
            shared: v["shared"] != false,
            light: Picture::from(&v["light"]),
            dark: Picture::from(&v["dark"]),
        }
    }
    pub(crate) fn active(&self, dark: bool) -> Option<&Picture> {
        if self.shared || !dark {
            self.light.as_ref()
        } else {
            self.dark.as_ref()
        }
    }
}
fn safe(name: &str) -> bool {
    name.split_once('.').is_some_and(|(hash, ext)| {
        (16..=64).contains(&hash.len())
            && hash
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            && EXTENSIONS.contains(&ext)
    })
}
fn read_limited(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path).context("Cannot open the background image")?;
    let size = file.metadata()?;
    ensure!(
        size.is_file() && size.len() <= MAX_BYTES,
        "Choose an image of at most 20 MiB"
    );
    let mut data = Vec::with_capacity(size.len() as usize);
    file.take(MAX_BYTES + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_BYTES,
        "Choose an image of at most 20 MiB"
    );
    Ok(data)
}
fn import(dir: &Path, source: &Path) -> Result<String> {
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_lowercase();
    ensure!(
        EXTENSIONS.contains(&ext.as_str()),
        "Unsupported background image format"
    );
    let data = read_limited(source)?;
    let digest = format!("{:x}", Sha1::digest(&data));
    let name = format!(
        "{}.{}",
        &digest[..24],
        if ext == "jpeg" { "jpg" } else { &ext }
    );
    fs::create_dir_all(dir)?;
    let target = dir.join(&name);
    if !target.exists() {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&data)?;
        if let Err(e) = tmp.persist_noclobber(&target)
            && e.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.error.into());
        }
    }
    Ok(name)
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;

/// While an appearance draft is open in another native process, its newly picked file is
/// not in pi-desktop.json yet. Only prune when this process can hold the asset lock alone.
#[derive(Default)]
pub(crate) struct Assets {
    lock: Option<fs::File>,
}
impl Drop for Assets {
    fn drop(&mut self) {
        // A forked child can briefly hold this same file description before exec.
        // Release our settings window's lock as soon as its draft is dropped.
        if let Some(file) = self.lock.take() {
            let _ = file.unlock();
        }
    }
}
impl Assets {
    pub(crate) fn open(&mut self, dir: &Path, keep: Option<&Settings>) -> Result<()> {
        if self.lock.is_some() || !dir.is_dir() {
            return Ok(());
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(".native-asset-lock"))?;
        if let Some(keep) = keep
            && lock.try_lock().is_ok()
        {
            // Read the current settings inside the lock in case another app saved at startup.
            let file = dir
                .parent()
                .context("Missing profile directory")?
                .join("pi-desktop.json");
            let config = crate::storage::read_object(&file)?;
            let current = Settings::from(config.get("background"));
            let keep = [&current.light, &current.dark, &keep.light, &keep.dark];
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                if safe(name)
                    && !keep
                        .iter()
                        .any(|s| s.as_ref().is_some_and(|p| p.file == name))
                    && entry.file_type()?.is_file()
                {
                    fs::remove_file(entry.path())?;
                }
            }
            lock.unlock()?;
        }
        lock.lock_shared()?;
        self.lock = Some(lock);
        Ok(())
    }
}
