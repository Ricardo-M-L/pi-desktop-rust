use crate::theme::Palette;
use cssparser::{Delimiter, ParseError, Parser, ParserInput, Token};
use eframe::egui::{Color32, Theme};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct BoxStyle {
    pub fill: Option<Color32>,
    pub radius: Option<u8>,
    pub border_color: Option<Color32>,
    pub border_width: Option<f32>,
}
impl BoxStyle {
    pub fn frame(&self, mut frame: eframe::egui::Frame) -> eframe::egui::Frame {
        if let Some(v) = self.fill {
            frame.fill = v;
        }
        if let Some(v) = self.radius {
            frame = frame.corner_radius(v);
        }
        if let Some(v) = self.border_width {
            frame.stroke.width = v;
        }
        if let Some(v) = self.border_color {
            frame.stroke.color = v;
        }
        frame
    }
}

fn root_weight(s: &str, dark: bool, classes: Option<&BTreeSet<String>>) -> Option<u16> {
    if s == "*" {
        return Some(0);
    }
    if s == "html:not(.dark)" || s == ":root:not(.dark)" {
        return (!dark).then_some(if s.starts_with("html") { 11 } else { 20 });
    }
    let (mut weight, rest) = if let Some(r) = s.strip_prefix("html") {
        (1, r)
    } else if let Some(r) = s.strip_prefix(":root") {
        (10, r)
    } else {
        (0, s)
    };
    if rest.is_empty() {
        return (weight > 0).then_some(weight);
    }
    for class in rest.strip_prefix('.')?.split('.') {
        if !(match class {
            "dark" => dark,
            "light" => !dark,
            _ => classes.is_some_and(|c| c.contains(class)),
        }) {
            return None;
        }
        weight += 10;
    }
    Some(weight)
}

fn specificity(
    selector: &str,
    dark: bool,
    classes: Option<&BTreeSet<String>>,
    slot: Option<&str>,
) -> Option<u16> {
    let s = selector.trim();
    let Some(slot) = slot else {
        return root_weight(s, dark, classes);
    };
    let mut parts = s.rsplitn(2, char::is_whitespace);
    let target = parts.next()?;
    let class = target.strip_prefix('.').or_else(|| {
        target
            .strip_prefix("[data-pi-slot=")
            .and_then(|t| t.strip_suffix(']'))
            .map(|t| t.trim_matches(['"', '\'']))
    })?;
    if class != slot && !(slot == "composer-shell" && class == "composer-surface") {
        return None;
    }
    Some(
        10 + match parts.next() {
            Some(root) => root_weight(root.trim(), dark, classes)?,
            None => 0,
        },
    )
}

#[derive(Default)]
struct Variables<'a>(BTreeMap<String, ((bool, u16), &'a str)>);

impl<'a> Variables<'a> {
    fn parse(
        source: &'a str,
        dark: bool,
        classes: Option<&BTreeSet<String>>,
        slot: Option<&str>,
    ) -> Self {
        let mut vars = Self::default();
        let mut input = ParserInput::new(source);
        let mut parser = Parser::new(&mut input);
        let mut start = parser.position();
        loop {
            let end = parser.position();
            match parser.next_including_whitespace_and_comments() {
                Ok(Token::CurlyBracketBlock) => {
                    let selector = parser.slice(start..end);
                    // CSS comments preceding a rule are not part of its selector.
                    let selector = selector.rsplit("*/").next().unwrap_or(selector);
                    let weight = selector
                        .split(',')
                        .filter_map(|s| specificity(s, dark, classes, slot))
                        .max();
                    let _: Result<(), ParseError<'_, ()>> = parser.parse_nested_block(|rule| {
                        if let Some(weight) = weight {
                            while !rule.is_exhausted() {
                                let _: Result<(), ParseError<'_, ()>> =
                                    rule.parse_until_after(Delimiter::Semicolon, |decl| {
                                        let name = decl.expect_ident_cloned()?;
                                        decl.expect_colon()?;
                                        let start = decl.position();
                                        while decl.next_including_whitespace_and_comments().is_ok()
                                        {
                                        }
                                        if name.starts_with("--") || slot.is_some() {
                                            let raw = decl.slice_from(start).trim();
                                            let (value, important) = match raw.rsplit_once('!') {
                                                Some((v, flag))
                                                    if flag
                                                        .trim()
                                                        .eq_ignore_ascii_case("important") =>
                                                {
                                                    (v.trim_end(), true)
                                                }
                                                _ => (raw, false),
                                            };
                                            let rank = (important, weight);
                                            if vars
                                                .0
                                                .get(name.as_ref())
                                                .is_none_or(|(old, _)| *old <= rank)
                                            {
                                                vars.0.insert(name.to_string(), (rank, value));
                                            }
                                        }
                                        Ok(())
                                    });
                            }
                        } else {
                            while rule.next_including_whitespace_and_comments().is_ok() {}
                        }
                        Ok(())
                    });
                    start = parser.position();
                }
                Ok(Token::Semicolon) => start = parser.position(),
                Err(_) => break,
                _ => {}
            }
        }
        vars
    }

    fn resolve(&self, value: &'a str, depth: usize) -> Option<&'a str> {
        if depth > 16 {
            return None;
        }
        if let Some(args) = value.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
            let (name, fallback) = args
                .split_once(',')
                .map_or((args, None), |(k, v)| (k, Some(v.trim())));
            return self
                .0
                .get(name.trim())
                .and_then(|(_, v)| self.resolve(v, depth + 1))
                .or_else(|| self.resolve(fallback?, depth + 1));
        }
        Some(value)
    }

    fn color(&self, text: &'a str, brand: Color32, depth: usize) -> Option<Color32> {
        if depth > 12 {
            return None;
        }
        let text = text.trim();
        if text == "var(--brand)" && self.0.get("--brand").is_none() {
            return Some(brand);
        }
        if let Some(args) = text.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
            let (name, fallback) = args
                .split_once(',')
                .map_or((args, None), |(n, f)| (n, Some(f)));
            return self
                .0
                .get(name.trim())
                .and_then(|(_, v)| self.color(v, brand, depth + 1))
                .or_else(|| fallback.and_then(|v| self.color(v, brand, depth + 1)));
        }
        if let Some(args) = text
            .strip_prefix("color-mix(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let body = args.strip_prefix("in srgb,")?.trim();
            let mut balance = 0;
            let idx = body.char_indices().find_map(|(i, c)| {
                match c {
                    '(' => balance += 1,
                    ')' => balance -= 1,
                    ',' if balance == 0 => return Some(i),
                    _ => {}
                }
                None
            })?;
            let first = body[..idx].trim();
            let second = body[idx + 1..].trim();
            let part = |s: &'a str| {
                if let Some((c, pc)) = s.rsplit_once(' ')
                    && let Some(w) = pc.strip_suffix('%').and_then(|n| n.parse::<f32>().ok())
                {
                    (c, Some(w / 100.))
                } else {
                    (s, None)
                }
            };
            let (a, wa) = part(first);
            let (b, wb) = part(second);
            let a = self.color(a, brand, depth + 1)?.to_srgba_unmultiplied();
            let b = self.color(b, brand, depth + 1)?.to_srgba_unmultiplied();
            let wa = wa.unwrap_or(1. - wb.unwrap_or(0.5));
            let wb = wb.unwrap_or(1. - wa);
            if wa < 0. || wb < 0. || wa + wb <= 0. {
                return None;
            }
            let alpha = wa * a[3] as f32 + wb * b[3] as f32;
            if alpha <= 0. {
                return Some(Color32::TRANSPARENT);
            }
            let mix = |i: usize| {
                ((wa * a[3] as f32 * a[i] as f32 + wb * b[3] as f32 * b[i] as f32) / alpha).round()
                    as u8
            };
            return Some(Color32::from_rgba_unmultiplied(
                mix(0),
                mix(1),
                mix(2),
                (alpha / (wa + wb).max(1.)).round() as u8,
            ));
        }
        let c = text.parse::<svgtypes::Color>().ok()?;
        Some(Color32::from_rgba_unmultiplied(
            c.red, c.green, c.blue, c.alpha,
        ))
    }
    fn get(&self, name: &str) -> Option<&'a str> {
        self.resolve(self.0.get(name)?.1, 0)
    }
    fn number(&self, name: &str, low: f32, high: f32) -> Option<f32> {
        let v = self.get(name)?;
        let n = v
            .strip_suffix("px")
            .unwrap_or(v)
            .trim()
            .parse::<f32>()
            .ok()?;
        n.is_finite().then(|| n.clamp(low, high))
    }
    fn width(&self, name: &str) -> Option<f32> {
        if self.get(name)? == "100%" {
            Some(f32::INFINITY)
        } else {
            self.number(name, 100., 4096.)
        }
    }
}

pub fn apply(p: &mut Palette, mode: Theme, source: &str, classes: Option<&BTreeSet<String>>) {
    let dark = mode == Theme::Dark;
    let vars = Variables::parse(source, dark, classes, None);
    for (name, dest) in [
        ("--bg-base", &mut p.surface),
        ("--chat-bg", &mut p.chat),
        ("--surface-sidebar", &mut p.sidebar),
        ("--surface-frame", &mut p.frame),
        ("--text-primary", &mut p.ink),
        ("--text-secondary", &mut p.muted),
        ("--brand", &mut p.accent),
        ("--message-user-bg", &mut p.bubble),
        ("--code-bg", &mut p.code),
        ("--border-base", &mut p.border),
        ("--bg-hover", &mut p.hover),
        ("--bg-active", &mut p.active),
        ("--diff-added", &mut p.added),
        ("--diff-removed", &mut p.removed),
    ] {
        if let Some(c) = vars
            .get(name)
            .and_then(|s| s.parse::<svgtypes::Color>().ok())
        {
            *dest = Color32::from_rgba_unmultiplied(c.red, c.green, c.blue, c.alpha);
        }
    }
    if let Some(v) = vars.number("--radius", 0., 40.) {
        p.radius = v.round() as u8;
    }
    if let Some(v) = vars.number("--chat-font-size", 8., 64.) {
        p.size = v;
    }
    if let Some(v) = vars.number("--chat-line-height", 1., 4.) {
        p.line = v;
    }
    if let Some(v) = vars.width("--timeline-content-max") {
        p.width = Some(v);
    }
    if let Some(v) = vars.width("--composer-content-max") {
        p.composer_width = Some(v);
    }
    for (slot, style) in [
        ("timeline-user-bubble", &mut p.bubble_style),
        ("composer-shell", &mut p.composer_style),
    ] {
        let mut scoped = Variables::parse(source, dark, classes, Some(slot));
        if scoped.0.is_empty() {
            continue;
        }
        // Element-local values precede inherited root custom properties.
        for (key, val) in &vars.0 {
            scoped.0.entry(key.clone()).or_insert(*val);
        }
        let px = |s: &str| {
            s.strip_suffix("px")
                .unwrap_or(s)
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|n| n.is_finite())
        };
        style.radius = scoped
            .get("border-radius")
            .and_then(px)
            .map(|n| n.clamp(0., 255.).round() as u8);
        style.fill = scoped
            .get("background-color")
            .or_else(|| scoped.get("background"))
            .and_then(|s| scoped.color(s, p.accent, 0));
        if let Some(v) = scoped.get("border") {
            if v == "none" || v == "0" {
                style.border_width = Some(0.);
            } else if let Some((width, rest)) = v.split_once(char::is_whitespace) {
                style.border_width = px(width);
                if let Some(color) = rest.trim().strip_prefix("solid ") {
                    style.border_color = scoped.color(color, p.accent, 0);
                }
            }
        }
        if let Some(c) = scoped
            .get("border-color")
            .and_then(|s| scoped.color(s, p.accent, 0))
        {
            style.border_color = Some(c);
        }
        if let Some(w) = scoped.get("border-width").and_then(px) {
            style.border_width = Some(w.max(0.));
        }
    }
}
