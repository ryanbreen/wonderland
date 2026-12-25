//! How a line of an init file and `bind` write the keys of a sequence.

pub const ESCAPE: u8 = 0x1b;
pub const DELETE: u8 = 0x7f;

/// What a terminal sends around a paste.
pub const PASTE: &[u8] = b"\x1b[200~";
pub const PASTE_END: &[u8] = b"\x1b[201~";

/// Text that cannot control the terminal: `^X` for a control character, and
/// octal numbers for the ones above 127.
pub fn visible(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (c, own) in bu_locale::units(text) {
        match own {
            [b @ (..=0x1f | DELETE)] => out.extend([b'^', b ^ 0x40]),
            _ if matches!(c, '\u{80}'..='\u{9f}') || matches!(own, [0x80..=0x9f]) => {
                out.extend(own.iter().flat_map(|b| format!("\\{b:03o}").into_bytes()));
            }
            _ => out.extend(own),
        }
    }
    out
}

/// The byte that a key sends with Control.
pub fn control(key: u8) -> u8 {
    match key {
        b'?' => DELETE,
        _ => key.to_ascii_uppercase() & 0x1f,
    }
}

/// Add a key with Meta: with `convert-meta` it is an Escape before the key,
/// and otherwise the highest bit.
fn push(out: &mut Vec<u8>, key: u8, with_meta: bool, convert: bool) {
    if with_meta && convert {
        out.push(ESCAPE);
    }
    out.push(if with_meta && !convert {
        key | 0x80
    } else {
        key
    });
}

/// The bytes of a sequence such as `\C-x\M-a\e`, without its quotes.
pub fn parse(text: &[u8], convert: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((&first, after)) = rest.split_first() {
        rest = after;
        if first != b'\\' {
            out.push(first);
            continue;
        }
        let (mut with_control, mut with_meta) = (false, false);
        // The letters after the backslash, whose prefixes can repeat.
        loop {
            match rest {
                [b'C', b'-', after @ ..] => (with_control, rest) = (true, after),
                [b'M', b'-', after @ ..] => (with_meta, rest) = (true, after),
                _ => break,
            }
            match rest {
                [b'\\', b'C' | b'M', b'-', ..] => rest = &rest[1..],
                _ => break,
            }
        }
        let prefixed = with_control || with_meta;
        let Some((&letter, after)) = rest.split_first() else {
            if with_meta {
                out.push(ESCAPE);
            }
            if !prefixed {
                out.push(b'\\');
            }
            break;
        };
        rest = after;
        // After a prefix, the key itself can have a backslash.
        let escaped = match (prefixed, letter, rest.first()) {
            (false, ..) => Some(letter),
            (true, b'\\', Some(&next)) => {
                rest = &rest[1..];
                Some(next)
            }
            _ => None,
        };
        let key = match escaped {
            None => letter,
            Some(b'e') => ESCAPE,
            Some(b'a') => 7,
            Some(b'b') => 8,
            Some(b'd') => DELETE,
            Some(b'f') => 12,
            Some(b'n') => b'\n',
            Some(b'r') => b'\r',
            Some(b't') => b'\t',
            Some(b'v') => 11,
            Some(digit @ b'0'..=b'7') => {
                let mut value = u32::from(digit - b'0');
                for _ in 0..2 {
                    let Some(next @ b'0'..=b'7') = rest.first() else {
                        break;
                    };
                    value = value * 8 + u32::from(next - b'0');
                    rest = &rest[1..];
                }
                value as u8
            }
            Some(b'x') => {
                let mut value = None;
                for _ in 0..2 {
                    let digit = rest.first().and_then(|&b| char::from(b).to_digit(16));
                    let Some(digit) = digit else { break };
                    value = Some(value.unwrap_or(0) * 16 + digit);
                    rest = &rest[1..];
                }
                value.map_or(b'x', |value| value as u8)
            }
            Some(other) => other,
        };
        let key = if with_control { control(key) } else { key };
        push(&mut out, key, with_meta, convert);
    }
    out
}

/// The byte sequence of a key by its name, such as `Control-u` or
/// `Meta-Rubout`. There is none if nothing before a hyphen is a modifier.
pub fn named(text: &[u8], convert: bool) -> Option<Vec<u8>> {
    let hyphen = text.iter().rposition(|&b| b == b'-').filter(|&at| at > 0);
    let (before, rest) = text.split_at(hyphen.map_or(0, |at| at + 1));
    let has = |names: &[&str]| {
        let mut parts = before.split(|&b| b == b'-');
        parts.any(|part| {
            let same = |name: &&str| part.eq_ignore_ascii_case(name.as_bytes());
            names.iter().any(same)
        })
    };
    let with_control = has(&["control", "ctrl", "c", "\\c"]);
    let with_meta = has(&["meta", "m", "\\m"]);
    if !before.is_empty() && !with_control && !with_meta {
        return None;
    }
    const NAMES: [(&str, u8); 10] = [
        ("del", DELETE),
        ("esc", ESCAPE),
        ("escape", ESCAPE),
        ("lfd", b'\n'),
        ("newline", b'\n'),
        ("ret", b'\r'),
        ("return", b'\r'),
        ("rubout", DELETE),
        ("space", b' '),
        ("spc", b' '),
    ];
    let own = |name: &str| name.as_bytes().eq_ignore_ascii_case(rest);
    let key = NAMES
        .iter()
        .find(|(name, _)| own(name))
        .map(|(_, key)| *key);
    let key = key.or(own("tab").then_some(b'\t'));
    let mut out = Vec::new();
    if let Some(key) = key.or(rest.first().copied()) {
        let key = if with_control { control(key) } else { key };
        push(&mut out, key, with_meta, convert);
    }
    Some(out)
}

/// Write a sequence as `parse` reads it. An Escape before another key is
/// that key with Meta if `meta` says so.
pub fn show(keys: &[u8], meta: bool) -> String {
    let mut out = String::new();
    for (i, &key) in keys.iter().enumerate() {
        match key {
            ESCAPE if meta && i + 1 < keys.len() && !out.ends_with("\\M-") => out += "\\M-",
            ESCAPE => out += "\\e",
            DELETE => out += "\\C-?",
            0..=31 => {
                let letter = (key | 0x40).to_ascii_lowercase();
                out += "\\C-";
                if letter == b'\\' {
                    out.push('\\');
                }
                out.push(letter.into());
            }
            b'"' | b'\\' => out.extend(['\\', key.into()]),
            32..=126 => out.push(key.into()),
            _ => out += &format!("\\{key:03o}"),
        }
    }
    out
}

/// Write the text of a macro.
pub fn show_macro(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in text {
        let b = byte & 0x7f;
        out.extend((byte > 0x7f).then_some(b"\\M-").into_iter().flatten());
        match b {
            ESCAPE => out.extend(b"\\e"),
            DELETE => out.extend(b"\\C-?"),
            0..=31 => out.extend([b'\\', b'C', b'-', (b | 0x40).to_ascii_lowercase()]),
            b'"' | b'\\' => out.extend([b'\\', b]),
            _ => out.push(b),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_have_the_bytes_that_the_keys_send() {
        let cases: [(&str, &[u8]); 9] = [
            ("\\C-x\\C-r", b"\x18\x12"),
            ("\\e[11~", b"\x1b[11~"),
            ("\\M-x", b"\x1bx"),
            ("\\C-\\M-a", b"\x1b\x01"),
            ("\\M-\\C-?", b"\x1b\x7f"),
            ("\\\"\\\\", b"\"\\"),
            ("\\033a\\x41\\d", b"\x1baA\x7f"),
            ("\\C-\\\\", b"\x1c"),
            ("\\t\\q", b"\tq"),
        ];
        for (text, bytes) in cases {
            assert_eq!(parse(text.as_bytes(), true), bytes, "{text}");
        }
        assert_eq!(parse(b"\\M-p", false), b"\xf0");
        let names: [(&str, Option<&[u8]>); 5] = [
            ("Control-Meta-h", Some(b"\x1b\x08")),
            ("M-Rubout", Some(b"\x1b\x7f")),
            ("TAB", Some(b"\t")),
            ("Control--", Some(b"")),
            ("Shift-a", None),
        ];
        for (name, bytes) in names {
            assert_eq!(named(name.as_bytes(), true).as_deref(), bytes, "{name}");
        }
        assert_eq!(show(b"\x1b\x08", true), "\\M-\\C-h");
        assert_eq!(show(b"\x18\x1b", true), "\\C-x\\e");
    }
}
