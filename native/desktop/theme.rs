use anyhow::{Context, Result, bail, ensure};
use eframe::egui::{self, Color32, FontFamily, FontId, TextStyle, Theme};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

#[derive(Deserialize)]
pub struct Preset {
    pub id: String,
    pub labels: [String; 3],
    #[serde(default)]
    pub light: Value,
    #[serde(default)]
    pub dark: Value,
}
pub static PRESETS: LazyLock<Vec<Preset>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("theme-presets.json")).expect("Bundled theme presets")
});
impl Preset {
    pub fn variant(&self, mode: Theme) -> &Value {
        match mode {
            Theme::Dark => &self.dark,
            Theme::Light => &self.light,
        }
    }
}
pub fn key(mode: Theme) -> &'static str {
    match mode {
        Theme::Light => "light",
        Theme::Dark => "dark",
    }
}
pub(crate) fn from_hex(x: u32) -> Color32 {
    Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8)
}
pub fn hex(s: &str) -> Option<Color32> {
    let s = s.trim().strip_prefix('#')?;
    if !s.is_ascii() || !s.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let n = match s.len() {
        3 => {
            let n = u32::from_str_radix(s, 16).ok()?;
            ((n >> 8) * 17) << 16 | (((n >> 4) & 15) * 17) << 8 | (n & 15) * 17
        }
        6 | 8 => u32::from_str_radix(&s[..6], 16).ok()?,
        _ => return None,
    };
    Some(from_hex(n))
}
pub fn format_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

fn linear(value: u8) -> f32 {
    let c = f32::from(value) / 255.;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
fn gamma(c: f32) -> u8 {
    let value = if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    };
    (255. * value.clamp(0., 1.)).round() as u8
}
fn lab(c: Color32) -> [f32; 3] {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(linear);
    let l = (0.41222147 * r + 0.53633255 * g + 0.05144599 * b).cbrt();
    let m = (0.21190350 * r + 0.68069955 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171884 * g + 0.62997870 * b).cbrt();
    [
        0.21045426 * l + 0.79361779 * m - 0.00407205 * s,
        1.97799850 * l - 2.42859221 * m + 0.45059371 * s,
        0.02590404 * l + 0.78277177 * m - 0.80867577 * s,
    ]
}
// Upstream derives its chrome and control colors by interpolating in OKLab.
pub fn mix(a: Color32, b: Color32, weight: f32) -> Color32 {
    let a = lab(a);
    let b = lab(b);
    let [light, x, y] = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * weight.clamp(0., 1.));
    let l = (light + 0.39633778 * x + 0.21580376 * y).powi(3);
    let m = (light - 0.10556135 * x - 0.06385417 * y).powi(3);
    let s = (light - 0.08948418 * x - 1.29148555 * y).powi(3);
    Color32::from_rgb(
        gamma(4.07674166 * l - 3.30771159 * m + 0.23096993 * s),
        gamma(-1.268438 * l + 2.6097574 * m - 0.3413194 * s),
        gamma(-0.00419609 * l - 0.70341861 * m + 1.70761470 * s),
    )
}
pub fn base_variant(mode: Theme) -> Value {
    let (accent, surface, ink, k) = match mode {
        Theme::Dark => ("#8b93b0", "#1f1f1f", "#cccccc", 60),
        Theme::Light => ("#7583b2", "#ffffff", "#12141a", 45),
    };
    json!({"preset":null,"accent":accent,"surface":surface,"ink":ink,"contrast":k,"fontUi":null,"fontCode":null,"translucentSidebar":true})
}
pub fn normalized(raw: &Value, mode: Theme) -> Result<Value> {
    let mut v = raw.clone();
    ensure!(v.is_object(), "Expected a theme object");
    for k in ["accent", "surface", "ink"] {
        let c = v[k]
            .as_str()
            .and_then(hex)
            .with_context(|| format!("Invalid theme color: {k}"))?;
        v[k] = json!(format_hex(c));
    }
    let default = base_variant(mode);
    let contrast = v["contrast"].as_f64().filter(|n| n.is_finite());
    v["contrast"] = contrast
        .map(|n| json!(n.clamp(0., 100.)))
        .unwrap_or_else(|| default["contrast"].clone());
    for k in ["fontUi", "fontCode"] {
        ensure!(v[k].is_null() || v[k].is_string(), "Invalid font: {k}");
        let clean: String = v[k]
            .as_str()
            .unwrap_or("")
            .chars()
            .filter(|c| {
                (c.is_whitespace() || !c.is_control())
                    && !matches!(c, '"' | '\'' | '\\' | ';' | '{' | '}' | '<' | '>')
            })
            .collect();
        let clean = clean
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect::<String>();
        v[k] = if clean.is_empty() {
            Value::Null
        } else {
            json!(clean)
        };
    }
    ensure!(
        v["preset"].is_null() || v["preset"].is_string(),
        "Invalid preset"
    );
    if !v.as_object().unwrap().contains_key("preset") {
        v["preset"] = Value::Null;
    }
    v["translucentSidebar"] = json!(v["translucentSidebar"].as_bool().unwrap_or(true));
    Ok(v)
}
pub fn from_string(text: &str, fallback: Theme) -> Result<(Theme, Value)> {
    let (_, body) = text
        .trim()
        .split_once(':')
        .filter(|(p, _)| matches!(*p, "pi-theme-v1" | "codex-theme-v1"))
        .context("Expected a pi-theme-v1 or codex-theme-v1 string")?;
    let payload: Value = serde_json::from_str(body)?;
    let data = payload["theme"].as_object().context("Missing theme")?;
    let mode = match data.get("variant") {
        None => fallback,
        Some(v) if v == "light" => Theme::Light,
        Some(v) if v == "dark" => Theme::Dark,
        _ => bail!("Unknown theme variant"),
    };
    let mut v = Value::Object(
        data.get("pi")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    );
    for k in ["accent", "surface", "ink", "preset", "contrast"] {
        if let Some(value) = data.get(k) {
            v[k] = value.clone();
        }
    }
    if let Some(f) = data.get("fonts") {
        ensure!(f.is_object(), "Invalid fonts");
        for (k, src) in [("fontUi", "ui"), ("fontCode", "code")] {
            v[k] = f[src].clone();
        }
    }
    if let Some(colors) = data.get("semanticColors") {
        ensure!(colors.is_object(), "Invalid semantic colors");
        for k in ["diffAdded", "diffRemoved"] {
            if let Some(color) = colors.get(k) {
                v[k] = json!(format_hex(
                    color.as_str().and_then(hex).context("Invalid diff color")?
                ));
            }
        }
    }
    let opaque = data
        .get("opaqueWindows")
        .map(Value::as_bool)
        .unwrap_or(Some(false))
        .context("Invalid opaqueWindows")?;
    v["translucentSidebar"] = json!(!opaque);
    Ok((mode, normalized(&v, mode)?))
}
pub fn as_string(raw: &Value, mode: Theme) -> Result<String> {
    let v = normalized(raw, mode)?;
    let mut extra = v.as_object().unwrap().clone();
    for k in [
        "preset",
        "accent",
        "surface",
        "ink",
        "contrast",
        "fontUi",
        "fontCode",
        "translucentSidebar",
        "diffAdded",
        "diffRemoved",
    ] {
        extra.remove(k);
    }
    let mut sem = json!({});
    for k in ["diffAdded", "diffRemoved"] {
        if let Some(c) = v.get(k) {
            sem[k] = c.clone();
        }
    }
    let mut data = json!({"preset":v["preset"],"accent":v["accent"],"surface":v["surface"],"ink":v["ink"],"contrast":v["contrast"],"fonts":{"ui":v["fontUi"],"code":v["fontCode"]},"semanticColors":sem,"opaqueWindows":v["translucentSidebar"]!=true,"variant":key(mode)});
    if !extra.is_empty() {
        data["pi"] = Value::Object(extra);
    }
    Ok(format!("pi-theme-v1:{}", json!({"theme":data})))
}
pub fn read_json(path: &Path) -> Result<Value> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(2 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 2 * 1024 * 1024, "Theme pack is too large");
    Ok(serde_json::from_slice(&bytes)?)
}
pub fn pack(raw: &Value, name: &str) -> Result<Value> {
    let source = raw.get("theme").unwrap_or(raw);
    let mut variants = json!({});
    for mode in [Theme::Light, Theme::Dark] {
        if let Some(v) = source.get(key(mode))
            && !v.is_null()
        {
            variants[key(mode)] = normalized(v, mode)?;
        }
    }
    ensure!(
        variants.as_object().is_some_and(|m| !m.is_empty()),
        "The pack needs a light or dark theme"
    );
    let name = raw["name"]
        .as_str()
        .unwrap_or(name)
        .trim()
        .chars()
        .take(60)
        .collect::<String>();
    let mut result = json!({"theme":variants,"name":if name.is_empty() {"Custom Theme"}else{&name},"updatedAt":chrono::Utc::now().timestamp_millis()});
    if let Some(css) = raw["customCss"].as_str().filter(|s| !s.trim().is_empty()) {
        result["customCss"] = json!(css.chars().take(50000).collect::<String>());
    }
    Ok(result)
}
pub fn valid_id(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub fn write_pack(path: &Path, mut value: Value, exclusive: bool) -> Result<()> {
    let dir = path.parent().context("Missing theme directory")?;
    fs::create_dir_all(dir)?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    if exclusive {
        value["id"] = json!(
            path.file_stem()
                .and_then(|s| s.to_str())
                .context("Invalid theme name")?
        );
    }
    serde_json::to_writer_pretty(&mut f, &value)?;
    f.write_all(b"\n")?;
    f.as_file().sync_all()?;
    if exclusive {
        f.persist_noclobber(path)?;
    } else {
        f.persist(path)?;
    }
    Ok(())
}
pub fn save_new(dir: &Path, value: &Value) -> Result<PathBuf> {
    let slug = value["name"]
        .as_str()
        .unwrap_or("theme")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(38)
        .collect::<String>();
    let slug = slug.trim_matches('-');
    let stamp = chrono::Utc::now().timestamp_micros();
    for i in 0..32 {
        let name = format!(
            "{}-{stamp:x}-{i}.json",
            if slug.is_empty() { "theme" } else { slug }
        );
        let path = dir.join(name);
        match write_pack(&path, value.clone(), true) {
            Ok(()) => return Ok(path),
            Err(e)
                if e.downcast_ref::<tempfile::PersistError>()
                    .is_some_and(|e| e.error.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    bail!("Could not allocate a theme name")
}
pub fn list(dir: &Path) -> Result<Vec<(PathBuf, Value)>> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for item in fs::read_dir(dir)? {
        let entry = item?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path.extension().is_some_and(|s| s == "json")
            && let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| valid_id(s))
            && let Ok(v) = read_json(&path)
            && let Ok(mut checked) = pack(&v, id)
        {
            checked["updatedAt"] = v["updatedAt"].clone();
            out.push((path, checked));
        }
    }
    out.sort_by_key(|(_, v)| std::cmp::Reverse(v["updatedAt"].as_i64().unwrap_or(0)));
    Ok(out)
}

pub struct Palette {
    pub window_material: crate::window_material::Material,
    pub surface: Color32,
    pub chat: Color32,
    pub sidebar: Color32,
    pub frame: Color32,
    pub ink: Color32,
    pub accent: Color32,
    pub bubble: Color32,
    pub code: Color32,
    pub border: Color32,
    pub hover: Color32,
    pub active: Color32,
    pub muted: Color32,
    pub added: Color32,
    pub removed: Color32,
    pub radius: u8,
    pub size: f32,
    pub line: f32,
    pub width: Option<f32>,
    pub composer_width: Option<f32>,
    pub bubble_style: crate::theme_css::BoxStyle,
    pub composer_style: crate::theme_css::BoxStyle,
    pub message: String,
    pub density: f32,
    pub display: FontFamily,
    pub prose: FontFamily,
    pub ui: FontFamily,
    pub mono: FontFamily,
}
impl Palette {
    pub fn new(mode: Theme, raw: &Value, fonts: &crate::theme_fonts::Fonts) -> Self {
        let dark = mode == Theme::Dark;
        let base = base_variant(mode);
        let custom = raw["surface"].as_str().and_then(hex).is_some();
        let value = if custom { raw } else { &base };
        let color = |name: &str| {
            value[name]
                .as_str()
                .and_then(hex)
                .unwrap_or_else(|| hex(base[name].as_str().unwrap()).unwrap())
        };
        let accent = color("accent");
        let surface = color("surface");
        let ink = color("ink");
        let scale = 0.6
            + value["contrast"]
                .as_f64()
                .unwrap_or(if dark { 60. } else { 45. })
                .clamp(0., 100.) as f32
                * 0.008;
        let towards = |k| mix(surface, ink, k * scale);
        let pick = |key: &str, light: u32, dark_color: u32, derived: Color32| {
            value["colors"][key]
                .as_str()
                .and_then(hex)
                .unwrap_or_else(|| {
                    if custom {
                        derived
                    } else {
                        from_hex(if dark { dark_color } else { light })
                    }
                })
        };
        let sidebar = pick(
            "sidebar",
            0xf8f8f9,
            0x161618,
            mix(surface, Color32::BLACK, 0.045),
        );
        let ui = fonts.family(value["fontUi"].as_str(), false);
        let display = if value["fontDisplay"].is_string() {
            fonts.family(value["fontDisplay"].as_str(), false)
        } else {
            ui.clone()
        };
        let prose = if value["proseFont"] == "display" {
            display.clone()
        } else {
            ui.clone()
        };
        let num = |k: &str, def: f64, min: f64, max: f64| {
            value[k]
                .as_f64()
                .filter(|n| n.is_finite())
                .unwrap_or(def)
                .clamp(min, max) as f32
        };
        let width = value["contentWidth"].as_f64().map(|n| {
            if n <= 0. {
                f32::INFINITY
            } else {
                n.clamp(640., 1400.) as f32
            }
        });
        Self {
            window_material: crate::window_material::Material::from_variant(raw),
            surface,
            chat: pick("chat", 0xffffff, 0x1f1f1f, surface),
            sidebar,
            frame: pick("frame", 0xf8f8f9, 0x161618, sidebar),
            ink,
            accent,
            bubble: pick("userBubble", 0xf6f6f7, 0x2b2b2b, towards(0.035)),
            code: pick("codeBg", 0xf2f3f5, 0x252526, towards(0.045)),
            border: pick("border", 0xdfe0e6, 0x2b2b2b, towards(0.11)),
            hover: towards(0.045),
            active: towards(0.09),
            muted: if custom {
                mix(ink, surface, 0.38 - 0.1 * (scale - 1.))
            } else {
                from_hex(if dark { 0x9d9d9d } else { 0x454d5f })
            },
            added: value["diffAdded"]
                .as_str()
                .and_then(hex)
                .unwrap_or_else(|| from_hex(if dark { 0x34d399 } else { 0x059669 })),
            removed: value["diffRemoved"]
                .as_str()
                .and_then(hex)
                .unwrap_or_else(|| from_hex(if dark { 0xfb7185 } else { 0xe11d48 })),
            radius: num("radius", 8., 0., 20.).round() as u8,
            size: num("chatFontSize", 14., 12., 18.),
            line: num("chatLineHeight", 1.66, 1.3, 2.),
            width,
            composer_width: width,
            bubble_style: Default::default(),
            composer_style: Default::default(),
            density: match value["density"].as_str() {
                Some("compact") => 0.8,
                Some("relaxed") => 1.2,
                _ => 1.,
            },
            message: value["messageStyle"].as_str().unwrap_or("bubble").into(),
            mono: fonts.family(value["fontCode"].as_str(), true),
            ui,
            display,
            prose,
        }
    }
    pub fn style(&self, mode: Theme, style: &mut egui::Style) {
        style.visuals = if mode == Theme::Dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let v = &mut style.visuals;
        v.text_cursor.blink = false;
        v.text_cursor.stroke.color = self.accent;
        v.panel_fill = self.chat;
        v.window_fill = self.surface;
        v.override_text_color = Some(self.ink);
        v.weak_text_color = Some(self.muted);
        v.code_bg_color = self.code;
        v.faint_bg_color = self.bubble;
        v.extreme_bg_color = self.surface;
        v.hyperlink_color = self.accent;
        v.window_stroke.color = self.border;
        v.window_corner_radius = egui::CornerRadius::same(self.radius);
        v.selection.bg_fill = mix(self.accent, self.surface, 0.68);
        v.selection.stroke.color = self.accent;
        for (w, bg) in [
            (&mut v.widgets.noninteractive, self.surface),
            (&mut v.widgets.inactive, self.frame),
            (&mut v.widgets.hovered, self.hover),
            (&mut v.widgets.active, self.active),
            (&mut v.widgets.open, self.active),
        ] {
            w.bg_fill = bg;
            w.weak_bg_fill = bg;
            w.bg_stroke.color = self.border;
            w.fg_stroke.color = self.ink;
            w.corner_radius = egui::CornerRadius::same(self.radius.min(6));
        }
        style.spacing.item_spacing = egui::vec2(7., 7.) * self.density;
        style.spacing.button_padding = egui::vec2(8., 5.) * self.density;
        style.spacing.interact_size = egui::vec2(28., 27.) * self.density;
        for (text, font) in &mut style.text_styles {
            font.family = if *text == TextStyle::Monospace {
                self.mono.clone()
            } else if *text == TextStyle::Heading {
                self.display.clone()
            } else {
                self.ui.clone()
            };
        }
    }
    pub fn user_message(
        &self,
        ui: &mut egui::Ui,
        text: &str,
        with_images: bool,
        images: impl FnOnce(&mut egui::Ui),
    ) -> egui::Response {
        let available = ui.available_rect_before_wrap();
        let bubble = self.message == "bubble";
        let max_width = ((if bubble {
            available.width() * 0.82
        } else {
            available.width()
        }) - 20.)
            .max(1.);
        let galley = (!text.is_empty()).then(|| {
            egui::WidgetText::from(text).into_galley(
                ui,
                Some(egui::TextWrapMode::Wrap),
                max_width,
                TextStyle::Body,
            )
        });
        let width = if bubble {
            galley
                .as_ref()
                .map_or(0., |g| g.size().x.ceil())
                .max(if with_images { 300. } else { 1. })
                .min(max_width)
        } else {
            max_width
        };
        let left = if bubble {
            (available.right() - width - 20.).max(available.left())
        } else {
            available.left()
        };
        let mut rect = available;
        rect.min.x = left;
        let mut frame = egui::Frame::new()
            .corner_radius(self.radius)
            .inner_margin(10);
        if self.message == "editorial" {
            frame = frame.inner_margin(egui::Margin {
                left: 12,
                right: 4,
                top: 3,
                bottom: 3,
            });
        } else {
            frame = frame.fill(self.bubble);
            if self.message == "card" {
                frame = frame.stroke(egui::Stroke::new(1_f32, self.border));
            }
        }
        let frame = self.bubble_style.frame(frame);
        let response = ui
            .scope_builder(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    frame
                        .show(ui, |ui| {
                            ui.set_width(width);
                            if let Some(g) = galley {
                                ui.add(egui::Label::new(g));
                            }
                            images(ui);
                        })
                        .response
                },
            )
            .inner;
        if self.message == "editorial" {
            ui.painter().vline(
                response.rect.left() + 1.,
                response.rect.y_range(),
                egui::Stroke::new(3_f32, self.accent),
            );
        }
        response
    }
    pub fn prose_style(&self, ui: &mut egui::Ui) {
        let s = ui.style_mut();
        s.text_styles
            .insert(TextStyle::Body, FontId::new(self.size, self.prose.clone()));
        s.text_styles.insert(
            TextStyle::Heading,
            FontId::new(self.size * 1.38, self.display.clone()),
        );
        s.spacing.item_spacing.y = (self.line - 1.) * self.size;
    }
}
pub fn install(
    ctx: &egui::Context,
    preference: &str,
    variants: &Value,
    css: &Value,
    snippets: Option<&crate::snippets::Active>,
    fonts: &mut crate::theme_fonts::Fonts,
) {
    if fonts.refresh(ctx, variants) {
        return;
    }
    let css = css
        .get("css")
        .and_then(Value::as_str)
        .filter(|s| css["enabled"] == true && !s.is_empty() && s.len() <= 256_000);
    let combined = snippets.filter(|s| !s.css.is_empty()).map(|s| format!("{}\n{}",css.unwrap_or_default(),s.css));
    let source = combined.as_deref().or(css);
    ctx.set_theme(match preference {
        "dark" => egui::ThemePreference::Dark,
        "light" => egui::ThemePreference::Light,
        _ => egui::ThemePreference::System,
    });
    for mode in [Theme::Light, Theme::Dark] {
        let mut p = Palette::new(mode, &variants[key(mode)], fonts);
        if let Some(source) = source {
            crate::theme_css::apply(&mut p, mode, source, snippets.map(|s| &s.classes));
        }
        let p = Arc::new(p);
        ctx.style_mut_of(mode, |s| p.style(mode, s));
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(("pi-theme", key(mode))), p));
    }
}
pub fn current(ctx: &egui::Context) -> Arc<Palette> {
    let mode = ctx.theme();
    ctx.data(|d| d.get_temp::<Arc<Palette>>(egui::Id::new(("pi-theme", key(mode)))))
        .unwrap_or_else(|| Arc::new(Palette::new(mode, &Value::Null, &Default::default())))
}
