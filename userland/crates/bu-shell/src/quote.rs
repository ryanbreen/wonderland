//! Quoting that the shell reads back as the same text.
use bu_bytes::{Charset, Unit};
use bu_locale::Class;

/// Characters that a shell treats specially anywhere in a word.
const SPECIAL: &[u8] = b" \t\n'\"\\|&;()<>!{}*[?]^$`";

pub fn is_plain(text: &[u8]) -> bool {
    !text.is_empty()
        && text[0] != b'#'
        && !text.iter().any(|b| SPECIAL.contains(b))
        && !text
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'~' && (i == 0 || matches!(text[i - 1], b'=' | b':')))
}

/// Single quotes where the text needs them.
pub fn word(text: &[u8]) -> Vec<u8> {
    if is_plain(text) {
        text.to_vec()
    } else {
        single(text)
    }
}

pub fn single(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &b in text {
        if b == b'\'' {
            out.extend(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}

/// Double quotes, as `export -p` writes them.
pub fn double(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'"'];
    for &b in text {
        if b"\"\\$`".contains(&b) {
            out.push(b'\\');
        }
        out.push(b);
    }
    out.push(b'"');
    out
}

fn is_printable(unit: Unit) -> bool {
    matches!(unit, Unit::Scalar(c) if Class::Print.matches(c))
}

/// Whether text has a character that only `$'...'` can show.
pub fn has_controls(text: &[u8], charset: Charset) -> bool {
    let ascii = text.iter().all(|b| matches!(b, b' '..=b'~'));
    !ascii && !charset.units(text).all(is_printable)
}

/// `$'...'`, with an escape for each character that is not printable.
pub fn ansi(text: &[u8], charset: Charset) -> Vec<u8> {
    let mut out = b"$'".to_vec();
    for (i, unit) in charset.unit_indices(text) {
        let bytes = &text[i..i + unit.width()];
        let letter = match bytes {
            b"\x07" => b'a',
            b"\x08" => b'b',
            b"\t" => b't',
            b"\n" => b'n',
            b"\x0b" => b'v',
            b"\x0c" => b'f',
            b"\r" => b'r',
            b"\x1b" => b'E',
            b"\\" | b"'" => bytes[0],
            _ if is_printable(unit) => {
                out.extend(bytes);
                continue;
            }
            _ => {
                for b in bytes {
                    out.extend(format!("\\{b:03o}").bytes());
                }
                continue;
            }
        };
        out.extend([b'\\', letter]);
    }
    out.push(b'\'');
    out
}

/// The value of a variable, as `declare -p` writes it.
pub fn value(text: &[u8], charset: Charset) -> Vec<u8> {
    if has_controls(text, charset) {
        ansi(text, charset)
    } else {
        double(text)
    }
}

/// The key of an associative array, which needs quotes less often.
pub fn key(text: &[u8], charset: Charset) -> Vec<u8> {
    if text != b"@" && is_plain(text) && !has_controls(text, charset) {
        text.to_vec()
    } else {
        value(text, charset)
    }
}

/// Quotes that are always there, as `${name@Q}` writes them.
pub fn always(text: &[u8], charset: Charset) -> Vec<u8> {
    if has_controls(text, charset) {
        ansi(text, charset)
    } else {
        single(text)
    }
}
