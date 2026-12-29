//! Text of commands and options. Bytes that are no UTF-8 stay in it as characters of a private
//! plane, so that what a script hands over comes out again as it was.

/// The characters for the bytes 0x80 to 0xff begin 0x80 after this one.
const BYTES: u32 = 0x10_ff00;

pub fn from_bytes(bytes: &[u8]) -> String {
    if let Some(text) = std::str::from_utf8(bytes).ok().filter(|text| !text.contains(|c| byte(c).is_some())) { return text.to_owned(); }
    let mut out = String::with_capacity(bytes.len());
    let keep = |bytes: &[u8], out: &mut String| out.extend(bytes.iter().filter_map(|&byte| char::from_u32(BYTES + u32::from(byte))));
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            // One of these characters itself stays as its bytes, and so never becomes one byte.
            if byte(c).is_some() { keep(c.encode_utf8(&mut [0; 4]).as_bytes(), &mut out); } else { out.push(c); }
        }
        keep(chunk.invalid(), &mut out);
    }
    out
}

/// A character of a program for a screen. The one that would stand for a byte is not there.
pub fn seen(c: char) -> char { if byte(c).is_some() { char::REPLACEMENT_CHARACTER } else { c } }

/// The address or the name of a link. It has nothing in it that a terminal or a shell acts on.
pub fn address(bytes: &[u8]) -> String { from_bytes(bytes).chars().filter(|&c| !c.is_control() && byte(c).is_none()).collect() }

/// The byte that a character of the private plane stands for.
pub fn byte(c: char) -> Option<u8> {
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
    if c.is_ascii() || byte(c).is_some() || c == '\u{ad}' { 1 } else if libvt::is_regional(c) { 2 } else { bu_locale::wcwidth(c).max(0) as usize }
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

/// Text from a program or a user for a name: controls and strange bytes are shown, and do nothing.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\0' if !rest.peek().is_some_and(|next| matches!(next, '0'..='7')) => out.push_str("\\0"),
            c if c.is_control() => escape_control(c, &mut out),
            c => match byte(c) { Some(byte) => out.push_str(&format!("\\{byte:03o}")), None => out.push(c) },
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
