//! Only the active theme's atlas is decoded, when a panel icon is first drawn.
use crate::app::Dock;
use eframe::egui::{self, TextureHandle};

const INDICES: &[(&str, usize)] = include!("icons/indices.rs");
#[used]
static ICON_NOTICES: &[u8] = include_bytes!("icons/LICENSES.txt");

pub(super) struct Atlas {
    theme: &'static str,
    texture: TextureHandle,
}
impl Atlas {
    pub(super) fn for_theme<'a>(
        slot: &'a mut Option<Self>,
        ctx: &egui::Context,
        choice: Option<&str>,
    ) -> &'a Self {
        let (theme, bytes): (&str, &[u8]) = match choice {
            Some("lucide") => ("lucide", include_bytes!("icons/lucide.png")),
            Some("fluent") => ("fluent", include_bytes!("icons/fluent.png")),
            Some("hugeicons") => ("hugeicons", include_bytes!("icons/hugeicons.png")),
            Some("iconoir") => ("iconoir", include_bytes!("icons/iconoir.png")),
            _ => ("phosphor", include_bytes!("icons/phosphor.png")),
        };
        if slot.as_ref().is_none_or(|s| s.theme != theme) {
            let png = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
                .expect("Bundled right panel glyphs")
                .into_rgba8();
            let size = [png.width() as usize, png.height() as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, png.as_raw());
            *slot = Some(Self {
                theme,
                texture: ctx.load_texture(theme, image, egui::TextureOptions::LINEAR),
            });
        }
        slot.as_ref().unwrap()
    }

    pub(super) fn image(&self, name: &str, size: f32) -> egui::Image<'static> {
        let lookup = |key: &str| {
            INDICES
                .binary_search_by(|(alias, _)| {
                    alias
                        .bytes()
                        .cmp(key.trim().bytes().map(|b| b.to_ascii_lowercase()))
                })
                .ok()
                .map(|i| INDICES[i].1)
        };
        let index = lookup(name).or_else(|| lookup("PanelRight")).unwrap_or(0);
        let size_px = self.texture.size_vec2();
        let cell = 32.;
        let columns = (size_px.x / cell) as usize;
        let x = (index % columns) as f32 * cell;
        let y = (index / columns) as f32 * cell;
        let uv = egui::Rect::from_min_max(
            egui::pos2(x / size_px.x, y / size_px.y),
            egui::pos2((x + cell) / size_px.x, (y + cell) / size_px.y),
        );
        egui::Image::new((self.texture.id(), egui::Vec2::splat(size))).uv(uv)
    }
}
pub(super) fn core_name(dock: &Dock) -> &'static str {
    match dock {
        Dock::Review => "GitBranch",
        Dock::Run => "Activity",
        Dock::Context => "FileSearch",
        Dock::Tree => "ListTree",
        Dock::Files => "FolderTree",
        Dock::Canvas => "Layers",
        Dock::Browser => "Globe",
        Dock::Worktrees => "FolderGit2",
        Dock::Github => "GitFork",
        Dock::Adapter(_) => "PanelRight",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_built_in_themes_cover_the_semantic_icon_set_and_replace_the_previous_texture() {
        let ctx = egui::Context::default();
        let mut atlas = None;
        let mut ids = Vec::new();
        for theme in ["phosphor", "lucide", "fluent", "hugeicons", "iconoir"] {
            let loaded = Atlas::for_theme(&mut atlas, &ctx, Some(theme));
            assert_eq!(loaded.theme, theme);
            assert_eq!(loaded.texture.size(), [384, 320]);
            assert!(!ids.contains(&loaded.texture.id()));
            ids.push(loaded.texture.id());
            assert_eq!(
                Atlas::for_theme(&mut atlas, &ctx, Some(theme)).texture.id(),
                *ids.last().unwrap()
            );
        }
        assert!(INDICES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for name in super::super::CORE.iter().map(core_name).chain([
            "PanelRight",
            "GripVertical",
            "PanelRightOpen",
        ]) {
            assert!(
                INDICES
                    .iter()
                    .any(|(alias, index)| alias.eq_ignore_ascii_case(name) && *index < 120)
            );
        }
        assert_eq!(
            Atlas::for_theme(&mut atlas, &ctx, Some("unknown")).theme,
            "phosphor"
        );
    }
}
