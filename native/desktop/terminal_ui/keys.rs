use crate::terminal::Terminal;
use eframe::egui::{self, Event, Key, Modifiers};
use std::io::Write;

/// xterm scrolls a screenful minus one row locally, including after the child exits.
pub(super) fn scroll_pages(ctx: &egui::Context, terminal: &mut Terminal) {
    let mut scrolled = false;
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            if !modifiers.shift || !matches!(key, Key::PageUp | Key::PageDown) {
                return true;
            }
            let rows = terminal.view().size.0.saturating_sub(1) as isize;
            terminal.scroll(if *key == Key::PageUp { rows } else { -rows });
            scrolled = true;
            false
        });
    });
    if scrolled {
        ctx.request_repaint();
    }
}

fn modifiers(m: Modifiers) -> u8 {
    u8::from(m.shift)
        | (u8::from(m.alt) << 1)
        | (u8::from(m.ctrl) << 2)
        | (u8::from(m.mac_cmd) << 3)
}

/// VT cursor keys and F1–F4 use an SS3 or CSI prefix. Modifiers always use CSI.
fn cursor_key(last: u8, ss3: bool, flags: u8) -> Vec<u8> {
    if flags == 0 {
        return vec![0x1b, if ss3 { b'O' } else { b'[' }, last];
    }
    let mut bytes = Vec::with_capacity(9);
    write!(bytes, "\x1b[1;{}", flags + 1).unwrap();
    bytes.push(last);
    bytes
}

fn tilde_key(number: u8, flags: u8) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(9);
    write!(bytes, "\x1b[{number}").unwrap();
    if flags != 0 {
        write!(bytes, ";{}", flags + 1).unwrap();
    }
    bytes.push(b'~');
    bytes
}

fn with_escape(byte: u8, alt: bool) -> Vec<u8> {
    if alt { vec![0x1b, byte] } else { vec![byte] }
}

fn control_key(key: Key) -> Option<u8> {
    match key {
        Key::Space => Some(0),
        Key::Num3 | Key::OpenBracket => Some(27),
        Key::Num4 | Key::Backslash => Some(28),
        Key::Num5 | Key::CloseBracket => Some(29),
        Key::Num6 => Some(30),
        Key::Num7 => Some(31),
        Key::Num8 => Some(127),
        _ => match key.name().as_bytes() {
            [letter] if letter.is_ascii_alphabetic() => Some(letter.to_ascii_uppercase() - 64),
            _ => None,
        },
    }
}

pub(super) fn bytes(
    event: Event,
    application_cursor: bool,
    bracketed_paste: bool,
) -> Option<Vec<u8>> {
    let (key, m) = match event {
        Event::Text(text) => return Some(text.into_bytes()),
        Event::Paste(text) if !text.is_empty() => {
            let text = text.replace("\r\n", "\n");
            return Some(if bracketed_paste {
                format!("\x1b[200~{}\x1b[201~", text.replace("\x1b[201~", "")).into_bytes()
            } else {
                text.replace('\n', "\r").into_bytes()
            });
        }
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => (key, modifiers),
        _ => return None,
    };
    let flags = modifiers(m);
    let data = match key {
        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight if m.mac_cmd => {
            return None;
        }
        Key::ArrowUp => cursor_key(b'A', application_cursor, flags),
        Key::ArrowDown => cursor_key(b'B', application_cursor, flags),
        Key::ArrowRight => cursor_key(b'C', application_cursor, flags),
        Key::ArrowLeft => cursor_key(b'D', application_cursor, flags),
        Key::Home => cursor_key(b'H', application_cursor, flags),
        Key::End => cursor_key(b'F', application_cursor, flags),
        Key::F1 => cursor_key(b'P', true, flags),
        Key::F2 => cursor_key(b'Q', true, flags),
        Key::F3 => cursor_key(b'R', true, flags),
        Key::F4 => cursor_key(b'S', true, flags),
        Key::F5 => tilde_key(15, flags),
        Key::F6 => tilde_key(17, flags),
        Key::F7 => tilde_key(18, flags),
        Key::F8 => tilde_key(19, flags),
        Key::F9 => tilde_key(20, flags),
        Key::F10 => tilde_key(21, flags),
        Key::F11 => tilde_key(23, flags),
        Key::F12 => tilde_key(24, flags),
        Key::Delete => tilde_key(3, flags),
        Key::Insert if !m.shift && !m.ctrl => tilde_key(2, 0),
        Key::PageUp | Key::PageDown if !m.shift => tilde_key(
            if key == Key::PageUp { 5 } else { 6 },
            if m.ctrl { flags } else { 0 },
        ),
        Key::Backspace => with_escape(if m.ctrl { 8 } else { 127 }, m.alt),
        Key::Enter => with_escape(b'\r', m.alt),
        Key::Escape => with_escape(0x1b, m.alt),
        Key::Tab if m.shift => b"\x1b[Z".to_vec(),
        Key::Tab => vec![b'\t'],
        Key::Minus if m.ctrl && m.shift && !m.alt && !m.mac_cmd => vec![31],
        Key::Num2 if m.ctrl && m.shift && !m.alt && !m.mac_cmd => vec![0],
        _ if m.ctrl && !m.shift && !m.alt && !m.mac_cmd => vec![control_key(key)?],
        _ => return None,
    };
    Some(data)
}
