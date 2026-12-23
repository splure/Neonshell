//! Translates keyboard and mouse input into the bytes terminal programs expect.

use alacritty_terminal::term::TermMode;
use eframe::egui::{Key, Modifiers};

/// Returns None for keys that arrive as text instead.
pub fn key(key: Key, mods: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let modifier = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
    let letter = |c: char| {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{c}")
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        }
    };
    let tilde = |n: u8| {
        if modifier > 1 { format!("\x1b[{n};{modifier}~") } else { format!("\x1b[{n}~") }
    };
    let function = |c: char| {
        if modifier > 1 { format!("\x1b[1;{modifier}{c}") } else { format!("\x1bO{c}") }
    };
    let alt = |s: &str| if mods.alt { format!("\x1b{s}") } else { s.to_string() };

    let sequence = match key {
        Key::Enter => alt("\r"),
        Key::Backspace => alt(if mods.ctrl { "\x08" } else { "\x7f" }),
        Key::Tab if mods.shift => "\x1b[Z".into(),
        Key::Tab => "\t".into(),
        Key::Escape => "\x1b".into(),
        Key::ArrowUp => letter('A'),
        Key::ArrowDown => letter('B'),
        Key::ArrowRight => letter('C'),
        Key::ArrowLeft => letter('D'),
        Key::Home => letter('H'),
        Key::End => letter('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => function('P'),
        Key::F2 => function('Q'),
        Key::F3 => function('R'),
        Key::F4 => function('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        // Ctrl+Alt is AltGr, which types characters.
        _ if mods.ctrl && !mods.alt => return control(key).map(|byte| vec![byte]),
        _ => return None,
    };
    Some(sequence.into_bytes())
}

fn control(key: Key) -> Option<u8> {
    match key {
        Key::Space => Some(0),
        Key::OpenBracket => Some(0x1b),
        Key::Backslash => Some(0x1c),
        Key::CloseBracket => Some(0x1d),
        _ => match key.name().as_bytes() {
            [letter @ b'A'..=b'Z'] => Some(letter & 0x1f),
            _ => None,
        },
    }
}

pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // Without escapes, pasted text cannot end the paste early and run as typed input.
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.into_bytes()
    }
}

/// An SGR mouse report. `button` is the protocol's code; `col` and `row` count from zero.
pub fn mouse(button: u8, col: usize, row: usize, pressed: bool) -> Vec<u8> {
    let end = if pressed { 'M' } else { 'm' };
    format!("\x1b[<{button};{};{}{end}", col + 1, row + 1).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(k: Key, mods: Modifiers, mode: TermMode) -> Option<String> {
        key(k, mods, mode).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn keys() {
        let none = TermMode::NONE;
        assert_eq!(text(Key::ArrowUp, Modifiers::NONE, none).unwrap(), "\x1b[A");
        assert_eq!(text(Key::ArrowUp, Modifiers::NONE, TermMode::APP_CURSOR).unwrap(), "\x1bOA");
        assert_eq!(text(Key::ArrowRight, Modifiers::CTRL, none).unwrap(), "\x1b[1;5C");
        assert_eq!(text(Key::Delete, Modifiers::NONE, none).unwrap(), "\x1b[3~");
        assert_eq!(text(Key::Tab, Modifiers::SHIFT, none).unwrap(), "\x1b[Z");
        assert_eq!(text(Key::D, Modifiers::CTRL, none).unwrap(), "\x04");
        assert_eq!(text(Key::D, Modifiers::NONE, none), None);
        assert_eq!(text(Key::Q, Modifiers::CTRL | Modifiers::ALT, none), None);
    }

    #[test]
    fn pasted_text_cannot_escape_the_brackets() {
        assert_eq!(paste("a\r\nb\n", TermMode::NONE), b"a\rb\r");
        assert_eq!(
            paste("a\x1b[201~b", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a[201~b\x1b[201~"
        );
    }
}
