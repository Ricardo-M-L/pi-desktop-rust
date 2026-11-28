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
pub(crate) use editor::settings;
pub(crate) use render::{Canvas, content, surface};

const MAX_BYTES: u64 = 20 * 1024 * 1024;
const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "avif"];

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Layer {
    ui_opacity: f32,
    pane_blur: u8,
    material: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Picture {
    file: String,
    opacity: f32,
    blur: u8,
    brightness: f32,
    saturation: f32,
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
fn number(v: &Value, min: f32, max: f32, default: f32) -> f32 {
    v.as_f64()
        .or_else(|| v.as_str()?.trim().parse().ok())
        .map(|v| v as f32)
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
