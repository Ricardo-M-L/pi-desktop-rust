use crate::theme::Palette;
use cssparser::{Delimiter, ParseError, Parser, ParserInput, Token};
use eframe::egui::{Color32, Theme};
use std::collections::BTreeMap;

// A native widget tree has no browser stylesheet. Mirror root custom properties into the
// palette and leave selectors for other components intact in the portable theme pack.
fn specificity(selector: &str, dark: bool) -> Option<u8> {
    match selector.trim() {
        "*" => Some(0),
        "html" => Some(1),
        ":root" => Some(10),
        ".dark" if dark => Some(10),
        ".light" if !dark => Some(10),
        "html.dark" if dark => Some(11),
        "html.light" | "html:not(.dark)" if !dark => Some(11),
        ":root.dark" if dark => Some(20),
        ":root.light" | ":root:not(.dark)" if !dark => Some(20),
        _ => None,
    }
}

#[derive(Default)]
struct Variables<'a>(BTreeMap<String, ((bool, u8), &'a str)>);

impl<'a> Variables<'a> {
    fn parse(source: &'a str, dark: bool) -> Self {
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
                        .filter_map(|s| specificity(s, dark))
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
                                        if name.starts_with("--") {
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

pub fn apply(p: &mut Palette, mode: Theme, source: &str) {
    let vars = Variables::parse(source, mode == Theme::Dark);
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
}
