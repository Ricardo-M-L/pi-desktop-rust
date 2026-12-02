use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use resvg::usvg::fontdb;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    sync::{Arc, LazyLock},
};

#[path = "cjk_fonts.rs"]
mod cjk_fonts;

static BASE: LazyLock<FontDefinitions> = LazyLock::new(|| {
    let mut fonts = FontDefinitions::default();
    #[cfg(target_os = "macos")]
    {
        // Both files live on the sealed system volume. Keeping the mappings alive
        // lets the font parser borrow them and page in only the glyphs it uses.
        static SYSTEM: LazyLock<Vec<(&'static str, memmap2::Mmap)>> = LazyLock::new(|| {
            [
                (
                    "system-cjk-ui",
                    "/System/Library/Fonts/Hiragino Sans GB.ttc",
                ),
                (
                    "system-cjk-fallback",
                    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
                ),
            ]
            .into_iter()
            .filter_map(|(name, path)| {
                let file = fs::File::open(path).ok()?;
                let bytes = unsafe { memmap2::Mmap::map(&file).ok()? };
                Some((name, bytes))
            })
            .collect()
        });
        for (name, bytes) in SYSTEM.iter() {
            cjk_fonts::register(&mut fonts, name, FontData::from_static(bytes));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let candidates = [
            "C:/Windows/Fonts/msyh.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        ];
        if let Some(bytes) = candidates.iter().find_map(|p| fs::read(p).ok()) {
            cjk_fonts::register(
                &mut fonts,
                "system-cjk-fallback",
                FontData::from_owned(bytes),
            );
        }
    }
    #[cfg(any(windows, target_os = "linux"))]
    add_toolbar_symbols(&mut fonts);
    let name = "pi-terminal-geist-mono".to_owned();
    fonts.font_data.insert(name.clone(), Arc::new(FontData::from_static(
        include_bytes!("fonts/GeistMono-Regular.ttf"),
    )));
    let mut terminal = fonts.families[&FontFamily::Monospace].clone();
    terminal.insert(0, name);
    fonts.families.insert(TERMINAL_FONT.family.clone(), terminal);
    fonts
});

pub(crate) static TERMINAL_FONT: LazyLock<egui::FontId> = LazyLock::new(|| {
    egui::FontId::new(12.5, FontFamily::Name("pi-terminal".into()))
});

/// Vector labels on exported pages use the same small set of faces as the UI.
pub(crate) fn annotation_label_fonts() -> Arc<fontdb::Database> {
    static FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
        let mut database = fontdb::Database::new();
        let mut default_family = None;
        for name in &BASE.families[&FontFamily::Proportional] {
            let data: &'static [u8] = BASE.font_data[name].font.as_ref();
            let ids = database.load_font_source(fontdb::Source::Binary(Arc::new(data)));
            if default_family.is_none() {
                default_family = ids.first().and_then(|id| database.face(*id))
                    .and_then(|face| face.families.first()).map(|(name, _)| name.clone());
            }
        }
        if let Some(family) = default_family { database.set_sans_serif_family(family); }
        Arc::new(database)
    });
    Arc::clone(&FONTS)
}

#[cfg(any(windows, target_os = "linux", test))]
fn add_toolbar_symbols(fonts: &mut FontDefinitions) {
    for (name, bytes) in [
        (
            "pi-toolbar-technical",
            include_bytes!("fonts/pi-toolbar-technical.ttf").as_slice(),
        ),
        (
            "pi-toolbar-symbols",
            include_bytes!("fonts/pi-toolbar-symbols.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(name.into());
        }
    }
}
pub fn initial(ctx: &egui::Context) {
    ctx.set_fonts(BASE.clone());
}

#[derive(Default)]
pub struct Fonts {
    pub pending: bool,
    names: BTreeSet<String>,
    families: BTreeMap<String, FontFamily>,
    database: Option<fontdb::Database>,
}
impl Fonts {
    fn face(&mut self, name: &str) -> Option<FontData> {
        if name == "serif" {
            for file in [
                "/System/Library/Fonts/Supplemental/Iowan Old Style.ttc",
                "/System/Library/Fonts/Supplemental/Georgia.ttf",
                "C:/Windows/Fonts/georgia.ttf",
                "/usr/share/fonts/truetype/noto/NotoSerif-Regular.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
            ] {
                if let Ok(bytes) = fs::read(Path::new(file)) {
                    return Some(FontData::from_owned(bytes));
                }
            }
        }
        let db = self.database.get_or_insert_with(|| {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            db
        });
        let family = if name == "serif" {
            fontdb::Family::Serif
        } else {
            fontdb::Family::Name(name)
        };
        let id = db.query(&fontdb::Query {
            families: &[family],
            ..Default::default()
        })?;
        db.with_face_data(id, |bytes, index| {
            let mut data = FontData::from_owned(bytes.to_vec());
            data.index = index;
            data
        })
    }
    pub fn refresh(&mut self, ctx: &egui::Context, variants: &Value) -> bool {
        let names: BTreeSet<String> = ["light", "dark"]
            .into_iter()
            .flat_map(|mode| {
                ["fontUi", "fontCode", "fontDisplay"]
                    .into_iter()
                    .filter_map(move |key| variants[mode][key].as_str())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().count() <= 100)
            .map(str::to_owned)
            .collect();
        if self.names == names {
            return false;
        }
        let mut defs = BASE.clone();
        self.families.clear();
        for name in &names {
            let Some(data) = self.face(name) else {
                continue;
            };
            let id = format!("pi-family-{name}");
            let family = FontFamily::Name(id.as_str().into());
            let mut stack = defs.families[&FontFamily::Proportional].clone();
            stack.insert(0, id.clone());
            defs.font_data.insert(id, Arc::new(data));
            defs.families.insert(family.clone(), stack);
            self.families.insert(name.clone(), family);
        }
        self.names = names;
        ctx.set_fonts(defs);
        self.pending = true;
        ctx.request_repaint();
        true
    }
    pub fn family(&self, name: Option<&str>, mono: bool) -> FontFamily {
        name.and_then(|n| self.families.get(n.trim()))
            .cloned()
            .unwrap_or(if mono {
                FontFamily::Monospace
            } else {
                FontFamily::Proportional
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_icons_have_glyphs_without_system_fonts() {
        #[cfg(any(windows, target_os = "linux"))]
        let mut fonts = BASE.clone();
        #[cfg(not(any(windows, target_os = "linux")))]
        let mut fonts = {
            let mut definitions = FontDefinitions::default();
            add_toolbar_symbols(&mut definitions);
            definitions
        };
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            let names = fonts.families.get_mut(&family).unwrap();
            names.retain(|name| name.starts_with("pi-toolbar-"));
            assert_eq!(names.len(), 2);
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts_mut(|fonts| {
                for family in [FontFamily::Proportional, FontFamily::Monospace] {
                    let id = egui::FontId::new(14., family);
                    for icon in "▣▤◈◎◫☰☷".chars() {
                        assert!(fonts.has_glyph(&id, icon), "missing toolbar glyph {icon}");
                    }
                }
            });
        });
    }
}
