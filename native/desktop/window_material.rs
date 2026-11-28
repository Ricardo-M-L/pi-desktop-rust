//! Apply the active theme's compositor material to the existing desktop window.
use eframe::egui;
use serde_json::Value;

#[cfg(target_os = "macos")]
#[path = "window_material/macos.rs"]
mod macos;
#[cfg(windows)]
#[path = "window_material/windows.rs"]
mod windows;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Material {
    #[default]
    None,
    Mica,
    Acrylic,
    Tabbed,
}

impl Material {
    pub fn from_variant(variant: &Value) -> Self {
        match variant["windowMaterial"].as_str() {
            Some("mica") => Self::Mica,
            Some("acrylic") => Self::Acrylic,
            Some("tabbed") => Self::Tabbed,
            _ => Self::None,
        }
    }
}

// CGL chooses its alpha surface when it creates the context. DWM extends the normal
// Windows client frame dynamically, without requiring the optional WGL overlay format.
pub fn viewport(builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
    if cfg!(target_os = "macos") {
        builder.with_transparent(true)
    } else {
        builder
    }
}

#[derive(Default)]
pub struct Host {
    requested: Option<Material>,
    effective: Material,
    #[cfg(target_os = "macos")]
    mac: macos::Backdrop,
}

impl Host {
    pub fn effective(&self) -> Material {
        self.effective
    }

    pub fn sync(&mut self, frame: &eframe::Frame, requested: Material) -> Material {
        if self.requested == Some(requested) {
            return self.effective;
        }
        #[cfg(target_os = "macos")]
        let applied = self.mac.apply(frame, requested);
        #[cfg(windows)]
        let applied = windows::apply(frame, requested);
        #[cfg(not(any(target_os = "macos", windows)))]
        let applied = {
            let _ = frame;
            false
        };
        self.requested = Some(requested);
        self.effective = if applied { requested } else { Material::None };
        self.effective
    }
}
