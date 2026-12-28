//! Text of commands and options. Bytes that are no UTF-8 stay in it as characters of a private
//! plane, so that what a script hands over comes out again as it was.

/// The characters for the bytes 0x80 to 0xff begin 0x80 after this one.
const BYTES: u32 = 0x10_ff00;

pub fn from_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes
            .utf8_chunks()
            .flat_map(|chunk| {
                let strange = chunk.invalid().iter();
                chunk.valid().chars().chain(strange.filter_map(|&byte| char::from_u32(BYTES + u32::from(byte))))
            })
            .collect(),
    }
}

fn byte(c: char) -> Option<u8> {
    u32::from(c).checked_sub(BYTES + 0x80).and_then(|n| u8::try_from(n + 0x80).ok())
}

pub fn to_bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    for c in text.chars() {
        match byte(c) {
            Some(byte) => bytes.push(byte),
            None => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    bytes
}

/// How many columns a character takes.
pub fn columns(c: char) -> usize {
    if byte(c).is_some() { 1 } else { bu_locale::wcwidth(c).max(0) as usize }
}

pub fn width(text: &str) -> usize {
    text.chars().map(columns).sum()
}

/// The start of a text that fits in so many columns.
pub fn first_columns(text: &str, most: usize) -> &str {
    let mut used = 0;
    let end = text.char_indices().find(|&(_, c)| {
        used += columns(c);
        used > most
    });
    end.map_or(text, |(at, _)| &text[..at])
}

/// The end of a text that fits in so many columns.
pub fn last_columns(text: &str, most: usize) -> &str {
    let mut used = 0;
    let before = text.char_indices().rev().find(|&(_, c)| {
        used += columns(c);
        used > most
    });
    before.map_or(text, |(at, c)| &text[at + c.len_utf8()..])
}

/// Text from a program or a user for a name: controls are shown, and do nothing.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => escape_control(c, &mut out),
            c => out.push(c),
        }
    }
    out
}

pub fn escape_control(c: char, out: &mut String) {
    match c {
        '\t' => out.push_str("\\t"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        c => {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() { out.push_str(&format!("\\{byte:03o}")); }
        }
    }
}

/// A text for the output of a client. Control characters and strange bytes are octal numbers there, and
/// without UTF-8 any other character that is not ASCII is an underscore for each of its columns.
pub fn printable(text: &str, utf8: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match byte(c) {
            Some(byte) => out.extend(format!("\\{byte:03o}").bytes()),
            None if c.is_ascii_control() && !matches!(c, '\t' | '\n') => out.extend(format!("\\{:03o}", c as u32).bytes()),
            None if c == '\t' && !utf8 => out.push(b'_'),
            None if c.is_ascii() || utf8 => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            None => out.extend(std::iter::repeat_n(b'_', columns(c))),
        }
    }
    out
}

/// The same for an error, in which control characters are underscores too.
pub fn printable_error(text: &str, utf8: bool) -> Vec<u8> {
    if utf8 { return to_bytes(text); }
    let plain: String = text.chars().map(|c| if c.is_ascii_control() { '_' } else { c }).collect();
    printable(&plain, false)
}

/// A text in the form in which the command language reads it back.
pub fn quoted(text: &str) -> String {
    let mut one = text.chars();
    match (one.next(), one.next()) {
        (None, _) => return "''".to_owned(),
        (Some(c), None) if "\"#$%';\\{}~".contains(c) => return format!("\\{c}"),
        _ => {}
    }
    let quote = if text.contains(|c| " #';$%{}".contains(c)) {
        "\""
    } else if text.contains('"') {
        "'"
    } else {
        ""
    };
    let mut out = quote.to_owned();
    if text.starts_with('~') && quote.is_empty() { out.push('\\'); }
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' if quote == "\"" => out.push_str("\\\""),
            '$' if quote == "\"" && rest.peek().is_some_and(|&c| c == '{' || c == '_' || c.is_ascii_alphabetic()) => out.push_str("\\$"),
            c if c.is_ascii_control() => escape_control(c, &mut out),
            c => out.push(c),
        }
    }
    out + quote
}
