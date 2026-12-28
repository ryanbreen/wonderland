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

/// The parts of a text with styles in it: what each is, and how wide it shows. A `#` that is written twice shows once.
fn styled_parts(text: &str) -> Option<Vec<(&str, usize)>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c != '#' {
            let (one, after) = rest.split_at(c.len_utf8());
            out.push((one, columns(c)));
            rest = after;
            continue;
        }
        let marks = rest.len() - rest.trim_start_matches('#').len();
        let begins = rest[marks..].starts_with('[');
        let pairs = if begins { marks / 2 } else { marks.div_ceil(2) };
        out.extend(std::iter::repeat_n(if marks == 1 { "#" } else { "##" }, pairs).map(|pair| (pair, 1)));
        rest = &rest[marks..];
        if begins && marks % 2 == 1 {
            let end = rest.find(']')? + 1;
            // The style with the mark before it.
            let at = text.len() - rest.len() - 1;
            out.push((&text[at..at + end + 1], 0));
            rest = &rest[end..];
        }
    }
    Some(out)
}

/// How many columns a text takes without its styles.
pub fn styled_width(text: &str) -> usize {
    styled_parts(text).map_or(0, |parts| parts.iter().map(|part| part.1).sum())
}

/// The start of a text that shows in so many columns.
pub fn styled_start(text: &str, most: usize) -> String {
    let Some(parts) = styled_parts(text) else { return styled_start(&text[..text.rfind("#[").unwrap_or(0)], most) };
    let (mut used, mut out) = (0, String::new());
    let mut after_mark = false;
    for (part, width) in parts {
        let styles = width == 0 && part.len() > 1;
        // A style and the marks right before it stay together.
        if used + width > most || used >= most && !(styles && after_mark) { break; }
        after_mark = part == "##";
        used += width;
        out.push_str(part);
    }
    out
}

/// The end of a text that shows in so many columns, and all styles before it.
pub fn styled_end(text: &str, most: usize) -> String {
    let skip = styled_width(text).saturating_sub(most);
    let Some(parts) = styled_parts(text).filter(|_| skip > 0) else { return text.to_owned() };
    let mut before = 0;
    let mut out = String::new();
    for (part, width) in parts {
        if width == 0 && part.len() > 1 || before >= skip { out.push_str(part); }
        before += width;
    }
    out
}

/// Text from a program or a user for a name: controls are shown, and do nothing.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\0' if !rest.peek().is_some_and(|next| matches!(next, '0'..='7')) => out.push_str("\\0"),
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
