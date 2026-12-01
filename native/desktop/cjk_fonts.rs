//! Shared fallback order for Chinese desktop and Android text.
use eframe::egui::{FontData, FontDefinitions, FontFamily};

pub(crate) fn register(fonts: &mut FontDefinitions, name: &str, data: FontData) {
    fonts.font_data.insert(name.into(), data.into());
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        let chain = fonts.families.entry(family).or_default();
        // The legacy icon font maps fullwidth ？ and ！ to pictographs. Use the
        // system text face first, while preserving egui's dedicated emoji face.
        let position = chain
            .iter()
            .position(|f| f == "emoji-icon-font")
            .unwrap_or(chain.len());
        chain.insert(position, name.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_uses_system_text_faces_before_legacy_pictographs() {
        let mut fonts = FontDefinitions::default();
        for name in ["cjk-main", "cjk-fallback"] {
            register(&mut fonts, name, FontData::from_static(&[]));
        }
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            let chain = &fonts.families[&family];
            let index = |name: &str| chain.iter().position(|font| font == name).unwrap();
            assert!(index("NotoEmoji-Regular") < index("cjk-main"));
            assert!(index("cjk-main") < index("cjk-fallback"));
            assert!(index("cjk-fallback") < index("emoji-icon-font"));
        }
    }
}
