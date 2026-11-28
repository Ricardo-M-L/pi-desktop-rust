use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use resvg::usvg::fontdb;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    sync::{Arc, LazyLock},
};

static BASE: LazyLock<FontDefinitions> = LazyLock::new(|| {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "C:/Windows/Fonts/msyh.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    ];
    if let Some(bytes) = candidates.iter().find_map(|p| fs::read(p).ok()) {
        let id = "system-cjk-fallback".to_owned();
        fonts
            .font_data
            .insert(id.clone(), Arc::new(FontData::from_owned(bytes)));
        for f in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(f).or_default().push(id.clone());
        }
    }
    #[cfg(target_os = "linux")]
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
    fonts
});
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
